use std::cmp::Ordering;
use std::collections::HashSet;

use crate::ast;
use crate::check::effects::{self, EffectSet};
use crate::check::transaction::TransferredVec;
use crate::check::types::ModuleId;
use crate::check::types::materialize::{
    Controlled, Materializer, Ordinary, Producer, finish_owner, ordinary,
};
use crate::check::types::{EnumId, FnId, StructId, Ty};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;
use crate::diagnostics::Diagnostic;

use super::type_lowering::report_error;
use super::{DeterminismRequirement, World, builtin_determinism, builtin_effects};
use super::{STD_MODULES, bootstrap, dotted_text, joined_text};

struct PrepaidSequence<T> {
    values: Vec<T>,
    capacity: u64,
}

impl<T> PrepaidSequence<T> {
    fn new_with<M: Producer>(meter: &M) -> Result<Self, M::Error> {
        meter.prepay_retirement(1)?;
        Ok(Self {
            values: Vec::new(),
            capacity: 0,
        })
    }

    fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    fn len(&self) -> usize {
        self.values.len()
    }

    fn pop_with<M: Producer>(&mut self, meter: &M) -> Result<PrepaidOption<T>, M::Error> {
        meter.prepay_retirement(1)?;
        meter.work(1)?;
        meter.poll()?;
        Ok(PrepaidOption(self.values.pop()))
    }

    fn finish<M: Materializer, R>(
        self,
        meter: &M,
        result: Result<R, M::Error>,
    ) -> Result<R, M::Error> {
        finish_owner(meter, self, result, |owner| {
            retire_sequence(meter, owner.values.len())
        })
    }

    fn into_inner(self) -> Vec<T> {
        self.values
    }
}

#[must_use]
struct PrepaidOption<T>(Option<T>);

impl<T> PrepaidOption<T> {
    fn into_inner(self) -> Option<T> {
        self.0
    }
}

struct PrepaidSet {
    values: HashSet<u32>,
    capacity: u64,
}

impl PrepaidSet {
    fn new_with<M: Producer>(meter: &M) -> Result<Self, M::Error> {
        meter.prepay_retirement(1)?;
        Ok(Self {
            values: HashSet::new(),
            capacity: 0,
        })
    }

    fn finish<M: Materializer, R>(
        self,
        meter: &M,
        result: Result<R, M::Error>,
    ) -> Result<R, M::Error> {
        finish_owner(meter, self, result, |owner| {
            retire_sequence(meter, owner.values.len())
        })
    }
}

struct PendingTy(Ty);

impl World {
    /// Every nominal resource leaf a value of this type may contain.
    pub fn cleanup_fns(&self, ty: &Ty) -> Vec<FnId> {
        ordinary(self.cleanup_fns_with(&Ordinary, ty))
    }

    pub(in crate::check) fn cleanup_fns_in(
        &self,
        budget: &dyn Budget,
        ty: &Ty,
    ) -> Result<Vec<FnId>, CompilerError> {
        self.cleanup_fns_with(&Controlled(budget), ty)
    }

    pub fn carriable_effects(&self) -> Vec<&'static str> {
        ordinary(self.carriable_effects_with(&Ordinary))
    }

    pub(in crate::check) fn carriable_effects_in(
        &self,
        budget: &dyn Budget,
    ) -> Result<Vec<&'static str>, CompilerError> {
        self.carriable_effects_with(&Controlled(budget))
    }

    /// Whether an effect belongs to a builtin deterministic scopes forbid.
    pub fn deterministically_forbidden(&self, path: &str) -> bool {
        ordinary(self.deterministically_forbidden_with(&Ordinary, path))
    }

    pub(in crate::check) fn deterministically_forbidden_in(
        &self,
        budget: &dyn Budget,
        path: &str,
    ) -> Result<bool, CompilerError> {
        self.deterministically_forbidden_with(&Controlled(budget), path)
    }

    /// A written `uses` clause, resolved against the declared effect forest.
    pub(super) fn resolve_uses_with(
        &self,
        meter: &Controlled<'_>,
        module_id: ModuleId,
        clause: Option<&ast::UsesClause>,
        diagnostics: &mut TransferredVec<Diagnostic>,
    ) -> Result<EffectSet, CompilerError> {
        let mut set = EffectSet::new_with(meter)?;
        let Some(clause) = clause else { return Ok(set) };
        for path in &clause.effects {
            meter.work(1)?;
            let mut segments = bootstrap::materialize::vector(meter)?;
            let mut capacity = 0;
            meter.grow(&mut segments, &mut capacity, path.segments.len())?;
            for segment in &path.segments {
                segments.push(bootstrap::materialize::text_record(meter, &segment.text)?);
            }
            let text = dotted_text(meter, &segments)?;
            match self.resolve_effect_with(meter, module_id, &segments)? {
                Some(id) if !self.effects.visible_with(meter, id, module_id)? => {
                    let owner = self
                        .effects
                        .owner(id)
                        .map(|module| self.module(module).name.as_str())
                        .unwrap_or_default();
                    let declared_path = self.effects.path(id);
                    report_error(
                        meter,
                        diagnostics,
                        "private-effect",
                        path.span,
                        format_args!(
                            "effect `{text}` is private to module `{owner}`: mark it \
                             `pub effect {declared_path}` there to use it here"
                        ),
                    )?;
                }
                Some(id) => {
                    set.insert_with(meter, id)?;
                }
                None => report_error(
                    meter,
                    diagnostics,
                    "unknown-effect",
                    path.span,
                    format_args!(
                        "no effect `{text}` is declared: an effect is declared by the module \
                         that owns its primitives, with `effect {text}`"
                    ),
                )?,
            }
        }
        meter.poll()?;
        Ok(set)
    }

    pub fn resolve_effect(
        &self,
        module: ModuleId,
        segments: &[String],
    ) -> Option<effects::EffectId> {
        ordinary(self.resolve_effect_with(&Ordinary, module, segments))
    }

    fn cleanup_fns_with<M: Producer>(&self, meter: &M, ty: &Ty) -> Result<Vec<FnId>, M::Error> {
        meter.work(1)?;
        meter.nodes(4)?;
        let mut found = PrepaidSequence::new_with(meter)?;
        let mut seen_structs = PrepaidSet::new_with(meter)?;
        let mut seen_enums = PrepaidSet::new_with(meter)?;
        let mut pending: PrepaidSequence<PendingTy> = PrepaidSequence::new_with(meter)?;
        let result = (|| {
            push_type(meter, &mut pending, || ty.copy_with(meter))?;
            while let Some(PendingTy(mut ty)) = pending.pop_with(meter)?.into_inner() {
                match &mut ty {
                    Ty::Tuple(parts) => {
                        append_types(meter, &mut pending, parts)?;
                    }
                    Ty::List(inner)
                    | Ty::Set(inner)
                    | Ty::Deque(inner)
                    | Ty::Heap(inner)
                    | Ty::Task(inner) => {
                        push_boxed_type(meter, &mut pending, inner)?;
                    }
                    Ty::Map(key, value) => {
                        push_boxed_types(meter, &mut pending, key, value)?;
                    }
                    Ty::Struct(id, args) => {
                        self.scan_struct(
                            meter,
                            &mut found,
                            &mut seen_structs,
                            &mut pending,
                            *id,
                            args,
                        )?;
                        retire_type(meter, &ty)?;
                    }
                    Ty::Enum(id, args) => {
                        self.scan_enum(meter, &mut seen_enums, &mut pending, *id, args)?;
                        retire_type(meter, &ty)?;
                    }
                    Ty::Int
                    | Ty::Float
                    | Ty::Fixed(_)
                    | Ty::Raw(_)
                    | Ty::Bool
                    | Ty::Str
                    | Ty::Bytes
                    | Ty::Never
                    | Ty::Error
                    | Ty::Fn(..)
                    | Ty::Chan(_)
                    | Ty::Param(_)
                    | Ty::Var(_) => retire_type(meter, &ty)?,
                }
            }
            meter.poll()?;
            Ok(found)
        })();
        let result = seen_structs.finish(meter, result);
        let result = seen_enums.finish(meter, result);
        pending
            .finish(meter, result)
            .map(PrepaidSequence::into_inner)
    }

    fn carriable_effects_with<M: Producer>(
        &self,
        meter: &M,
    ) -> Result<Vec<&'static str>, M::Error> {
        meter.work(1)?;
        meter.nodes(1)?;
        let mut output = PrepaidSequence::new_with(meter)?;
        let mut key_bytes = 0;
        for index in 0..self.builtins.len() {
            meter.work(1)?;
            let effects = builtin_effects(self.builtins[index].kind);
            for &path in effects {
                meter.work(1)?;
                meter.grow(&mut output.values, &mut output.capacity, 1)?;
                meter.prepay_retirement(1)?;
                key_bytes = meter.add(key_bytes, path.len())?;
                meter.poll()?;
                output.values.push(path);
            }
        }
        meter.sort(output.len(), key_bytes)?;
        meter.poll()?;
        output.values.sort_unstable();
        meter.work(1)?;
        if !output.is_empty() {
            let mut retained = 1;
            for index in 1..output.len() {
                meter.work(2)?;
                if !meter.text_eq(output.values[retained - 1], output.values[index])? {
                    meter.work(3)?;
                    meter.poll()?;
                    output.values.swap(retained, index);
                    retained += 1;
                }
            }
            meter.work(output.len() - retained)?;
            meter.poll()?;
            output.values.truncate(retained);
        }
        meter.poll()?;
        Ok(output.into_inner())
    }

    fn deterministically_forbidden_with<M: Materializer>(
        &self,
        meter: &M,
        path: &str,
    ) -> Result<bool, M::Error> {
        meter.work(1)?;
        for index in 0..self.builtins.len() {
            meter.work(2)?;
            let kind = self.builtins[index].kind;
            if builtin_determinism(kind) != DeterminismRequirement::Forbidden {
                continue;
            }
            let effects = builtin_effects(kind);
            for &owned in effects {
                meter.work(1)?;
                if meter.text_eq(path, owned)? || descendant(meter, path, owned)? {
                    meter.poll()?;
                    return Ok(true);
                }
            }
        }
        meter.poll()?;
        Ok(false)
    }

    fn resolve_effect_with<M: Producer>(
        &self,
        meter: &M,
        module: ModuleId,
        segments: &[String],
    ) -> Result<Option<effects::EffectId>, M::Error> {
        let text = dotted_text(meter, segments)?;
        if let Some(local) = self.effects.lookup_with(meter, Some(module), &text)? {
            return Ok(Some(local));
        }
        if let Some((binding, rest)) = segments.split_first()
            && !rest.is_empty()
        {
            meter.work(meter.add(binding.len(), 1)?)?;
            if let Some(target) = self.module(module).imports.get(binding) {
                let rest = dotted_text(meter, rest)?;
                if target.0 < STD_MODULES as u32 {
                    let std_path = joined_text(meter, &[&self.module(*target).name, ".", &rest])?;
                    if let Some(effect) = self.effects.lookup_with(meter, None, &std_path)? {
                        return Ok(Some(effect));
                    }
                } else if let Some(effect) =
                    self.effects.lookup_with(meter, Some(*target), &rest)?
                {
                    return Ok(Some(effect));
                }
            }
        }
        self.effects.lookup_with(meter, None, &text)
    }

    fn scan_struct<M: Producer>(
        &self,
        meter: &M,
        found: &mut PrepaidSequence<FnId>,
        seen: &mut PrepaidSet,
        pending: &mut PrepaidSequence<PendingTy>,
        id: StructId,
        args: &[Ty],
    ) -> Result<(), M::Error> {
        for arg in args {
            push_type(meter, pending, || arg.copy_with(meter))?;
        }
        meter.work(1)?;
        let info = self.struct_info(id);
        if info.resource {
            if let Some(close) = info.close {
                insert_found(meter, found, close)?;
            }
        } else if remember(meter, seen, id.0)? {
            for index in 0..info.fields.len() {
                push_type(meter, pending, || {
                    info.fields[index].1.instantiate_with(args, meter)
                })?;
            }
        }
        Ok(())
    }

    fn scan_enum<M: Producer>(
        &self,
        meter: &M,
        seen: &mut PrepaidSet,
        pending: &mut PrepaidSequence<PendingTy>,
        id: EnumId,
        args: &[Ty],
    ) -> Result<(), M::Error> {
        for arg in args {
            push_type(meter, pending, || arg.copy_with(meter))?;
        }
        if remember(meter, seen, id.0)? {
            meter.work(1)?;
            let info = self.enum_info(id);
            for variant in 0..info.variants.len() {
                meter.work(1)?;
                let payload = &info.variants[variant].1;
                for part in payload {
                    push_type(meter, pending, || part.instantiate_with(args, meter))?;
                }
            }
        }
        Ok(())
    }
}

fn retire_sequence<M: Materializer>(meter: &M, count: usize) -> Result<(), M::Error> {
    meter.work(2)?;
    meter.work(count)?;
    meter.work(count)?;
    meter.poll()
}

fn push_type<M: Producer>(
    meter: &M,
    pending: &mut PrepaidSequence<PendingTy>,
    make: impl FnOnce() -> Result<Ty, M::Error>,
) -> Result<(), M::Error> {
    meter.work(1)?;
    meter.grow(&mut pending.values, &mut pending.capacity, 1)?;
    meter.prepay_retirement(1)?;
    let ty = make()?;
    meter.poll()?;
    pending.values.push(PendingTy(ty));
    Ok(())
}

fn insert_found<M: Producer>(
    meter: &M,
    found: &mut PrepaidSequence<FnId>,
    id: FnId,
) -> Result<(), M::Error> {
    let (mut low, mut high) = (0, found.len());
    while low < high {
        meter.work(2)?;
        let middle = low + (high - low) / 2;
        match found.values[middle].cmp(&id) {
            Ordering::Less => low = middle + 1,
            Ordering::Equal => {
                meter.poll()?;
                return Ok(());
            }
            Ordering::Greater => high = middle,
        }
    }
    meter.work(1)?;
    meter.nodes(1)?;
    meter.grow(&mut found.values, &mut found.capacity, 1)?;
    meter.prepay_retirement(1)?;
    meter.work(found.len() - low)?;
    meter.poll()?;
    found.values.insert(low, id);
    Ok(())
}

fn remember<M: Producer>(meter: &M, seen: &mut PrepaidSet, id: u32) -> Result<bool, M::Error> {
    meter.work(5)?;
    if seen.values.contains(&id) {
        meter.poll()?;
        return Ok(false);
    }
    let required = meter.add(seen.values.len(), 1)?;
    if required as u128 > u128::from(seen.capacity) {
        let twice = meter.add(seen.values.len(), seen.values.len())?;
        meter.work(meter.add(twice, twice)?)?;
    }
    meter.nodes(1)?;
    meter.grow_set(&mut seen.values, &mut seen.capacity, 1)?;
    meter.prepay_retirement(1)?;
    meter.work(6)?;
    meter.poll()?;
    seen.values.insert(id);
    Ok(true)
}

fn append_types<M: Producer>(
    meter: &M,
    pending: &mut PrepaidSequence<PendingTy>,
    values: &mut Vec<Ty>,
) -> Result<(), M::Error> {
    meter.grow(&mut pending.values, &mut pending.capacity, values.len())?;
    for _ in 0..values.len() {
        meter.prepay_retirement(1)?;
    }
    meter.work(2)?;
    meter.work(values.len())?;
    meter.poll()?;
    for value in values.drain(..) {
        pending.values.push(PendingTy(value));
    }
    Ok(())
}

fn push_boxed_type<M: Producer>(
    meter: &M,
    pending: &mut PrepaidSequence<PendingTy>,
    value: &mut Box<Ty>,
) -> Result<(), M::Error> {
    meter.grow(&mut pending.values, &mut pending.capacity, 1)?;
    meter.prepay_retirement(1)?;
    meter.prepay_retirement(1)?;
    meter.work(4)?;
    meter.poll()?;
    pending.values.push(PendingTy(value.take()));
    Ok(())
}

fn push_boxed_types<M: Producer>(
    meter: &M,
    pending: &mut PrepaidSequence<PendingTy>,
    key: &mut Box<Ty>,
    value: &mut Box<Ty>,
) -> Result<(), M::Error> {
    meter.grow(&mut pending.values, &mut pending.capacity, 2)?;
    meter.prepay_retirement(1)?;
    meter.prepay_retirement(1)?;
    meter.prepay_retirement(1)?;
    meter.prepay_retirement(1)?;
    meter.work(7)?;
    meter.poll()?;
    pending.values.push(PendingTy(key.take()));
    pending.values.push(PendingTy(value.take()));
    Ok(())
}

fn retire_type<M: Producer>(meter: &M, ty: &Ty) -> Result<(), M::Error> {
    meter.work(ty.retirement_work_with(meter)?)?;
    meter.poll()
}

fn descendant<M: Materializer>(meter: &M, path: &str, owned: &str) -> Result<bool, M::Error> {
    meter.work(1)?;
    let Some(prefix) = path.get(..owned.len()) else {
        return Ok(false);
    };
    if !meter.text_eq(prefix, owned)? {
        return Ok(false);
    }
    meter.work(2)?;
    Ok(path.as_bytes().get(owned.len()) == Some(&b'.'))
}

#[cfg(test)]
mod tests;
