pub(super) mod cleanup;
mod formula;

use std::collections::BTreeSet;
use std::fmt;

use crate::check::infer::TableStorage;
use crate::check::traits::{self, Trait, TraitSet};
use crate::check::types::materialize::{Controlled, Materializer, Ordinary, Producer, ordinary};
use crate::check::types::{FnId, ModuleId, StructId, Ty};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::diagnostics::{Applicability, Diagnostic};

use super::materialize;
use super::policy::{DeclarationPolicy, with_diagnostic_batch};
use super::{FnInfo, STD_MODULES, StructInfo, ValueDef, World};
use formula::Formula;

#[derive(Default, Debug)]
pub(super) struct ResourceShapes {
    structs: Vec<Formula>,
    enums: Vec<Formula>,
}

impl ResourceShapes {
    pub(super) fn empty<M: Producer>(meter: &M) -> Result<Self, M::Error> {
        meter.nodes(1)?;
        meter.prepay_retirement(3)?;
        let shapes = Self::default();
        meter.poll()?;
        Ok(shapes)
    }

    pub(super) fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(3)?;
        for formula in self.structs.iter().chain(&self.enums) {
            formula.prepare_drop(meter)?;
        }
        meter.poll()
    }

    fn solve<M: Producer>(world: &World, meter: &M) -> Result<Self, M::Error> {
        meter.work(1)?;
        let mut shapes = Self::empty(meter)?;
        meter.grow(&mut shapes.structs, &mut 0, world.structs.len())?;
        for _ in &world.structs {
            meter.work(1)?;
            shapes.structs.push(Formula::new(false, meter)?);
        }
        meter.grow(&mut shapes.enums, &mut 0, world.enums.len())?;
        for _ in &world.enums {
            meter.work(1)?;
            shapes.enums.push(Formula::new(false, meter)?);
        }
        loop {
            meter.work(1)?;
            let mut changed = false;
            for index in 0..shapes.structs.len() {
                meter.work(1)?;
                let info = &world.structs[index];
                let mut next = Formula::new(info.resource, meter)?;
                if !info.resource {
                    for (_, ty) in &info.fields {
                        meter.work(1)?;
                        next.union(shapes.of(world, ty, meter)?, meter)?;
                    }
                }
                changed |= settle(&mut shapes.structs[index], next, meter)?;
            }
            for index in 0..shapes.enums.len() {
                meter.work(1)?;
                let mut next = Formula::new(false, meter)?;
                for (_, payload) in &world.enums[index].variants {
                    meter.work(1)?;
                    for ty in payload {
                        meter.work(1)?;
                        next.union(shapes.of(world, ty, meter)?, meter)?;
                    }
                }
                changed |= settle(&mut shapes.enums[index], next, meter)?;
            }
            meter.poll()?;
            if !changed {
                return Ok(shapes);
            }
        }
    }

    fn of<M: Producer>(&self, world: &World, ty: &Ty, meter: &M) -> Result<Formula, M::Error> {
        meter.work(1)?;
        meter.nodes(1)?;
        meter.prepay_retirement(3)?;
        let mut walk = Walk::default();
        meter.poll()?;
        walk.step(meter, || Step::Visit(ty))?;
        while let Some(step) = walk.steps.pop() {
            meter.work(2)?;
            meter.poll()?;
            meter.work(1)?;
            match step {
                Step::Merge { count, direct } => {
                    let count = meter.add(count, usize::from(direct))?;
                    assert!(count <= walk.values.len(), "complete resource operands");
                    let mut merged = Formula::new(false, meter)?;
                    meter.work(1)?;
                    for _ in 0..count {
                        meter.work(1)?;
                        meter.poll()?;
                        let formula = walk.values.pop().expect("a completed resource formula");
                        merged.union(formula, meter)?;
                    }
                    walk.value(meter, merged)?;
                }
                Step::Visit(ty) => match ty {
                    Ty::Error
                    | Ty::Never
                    | Ty::Int
                    | Ty::Float
                    | Ty::Fixed(_)
                    | Ty::Raw(_)
                    | Ty::Bool
                    | Ty::Str
                    | Ty::Bytes
                    | Ty::Var(_)
                    | Ty::Chan(_)
                    | Ty::Fn(..) => {
                        walk.value(meter, Formula::new(false, meter)?)?;
                    }
                    Ty::Param(index) => {
                        walk.value(meter, Formula::param(*index, meter)?)?;
                    }
                    Ty::Task(inner)
                    | Ty::List(inner)
                    | Ty::Set(inner)
                    | Ty::Deque(inner)
                    | Ty::Heap(inner) => {
                        walk.step(meter, || Step::Visit(inner))?;
                    }
                    Ty::Map(key, item) => {
                        walk.step(meter, || Step::Merge {
                            count: 2,
                            direct: false,
                        })?;
                        walk.step(meter, || Step::Visit(item))?;
                        walk.step(meter, || Step::Visit(key))?;
                    }
                    Ty::Tuple(parts) => {
                        walk.step(meter, || Step::Merge {
                            count: parts.len(),
                            direct: false,
                        })?;
                        for part in parts.iter().rev() {
                            walk.step(meter, || Step::Visit(part))?;
                        }
                    }
                    Ty::Struct(id, args) => {
                        if world.struct_info(*id).resource {
                            walk.value(meter, Formula::new(true, meter)?)?;
                        } else {
                            walk.expand(&self.structs[id.0 as usize], args, meter)?;
                        }
                    }
                    Ty::Enum(id, args) => {
                        walk.expand(&self.enums[id.0 as usize], args, meter)?;
                    }
                },
            }
        }
        meter.work(3)?;
        meter.poll()?;
        assert_eq!(walk.values.len(), 1, "one formula per resource walk");
        let formula = walk.values.pop().expect("a complete resource formula");
        walk.prepare_drop(meter)?;
        Ok(formula)
    }
}

enum Step<'ty> {
    Visit(&'ty Ty),
    Merge { count: usize, direct: bool },
}

#[derive(Default)]
struct Walk<'steps> {
    steps: Vec<Step<'steps>>,
    step_capacity: u64,
    values: Vec<Formula>,
    value_capacity: u64,
}

impl<'steps> Walk<'steps> {
    fn step<M: Producer>(
        &mut self,
        meter: &M,
        make: impl FnOnce() -> Step<'steps>,
    ) -> Result<(), M::Error> {
        meter.work(1)?;
        meter.nodes(1)?;
        meter.grow(&mut self.steps, &mut self.step_capacity, 1)?;
        meter.prepay_retirement(1)?;
        let step = make();
        meter.poll()?;
        self.steps.push(step);
        Ok(())
    }

    fn value<M: Producer>(&mut self, meter: &M, formula: Formula) -> Result<(), M::Error> {
        meter.work(1)?;
        meter.grow(&mut self.values, &mut self.value_capacity, 1)?;
        self.values.push(formula);
        Ok(())
    }

    fn expand<M: Producer>(
        &mut self,
        formula: &Formula,
        args: &'steps [Ty],
        meter: &M,
    ) -> Result<(), M::Error> {
        meter.work(1)?;
        let mut selected = 0;
        for index in &formula.params {
            meter.work(2)?;
            if args.get(*index as usize).is_some() {
                selected += 1;
            }
        }
        self.step(meter, || Step::Merge {
            count: selected,
            direct: formula.always,
        })?;
        meter.work(1)?;
        for index in formula.params.iter().rev() {
            meter.work(1)?;
            if let Some(ty) = args.get(*index as usize) {
                self.step(meter, || Step::Visit(ty))?;
            }
        }
        if formula.always {
            self.value(meter, Formula::new(true, meter)?)?;
        }
        Ok(())
    }

    fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(3)?;
        for _ in &self.steps {
            meter.work(1)?;
        }
        for formula in &self.values {
            formula.prepare_drop(meter)?;
        }
        meter.poll()
    }
}

impl World {
    pub(in crate::check) fn refresh_shapes_and_trait_tables_in(
        &mut self,
        budget: &dyn Budget,
    ) -> Result<(), CompilerError> {
        self.refresh_shapes_and_trait_tables_with(&Controlled(budget))
    }

    pub(super) fn refresh_shapes_and_trait_tables_with<M: Producer>(
        &mut self,
        meter: &M,
    ) -> Result<(), M::Error> {
        let next = ResourceShapes::solve(self, meter)?;
        let mut owners = traits::OpaqueOwners::new(meter)?;
        for (module, opaque) in self
            .structs
            .iter()
            .map(|info| (info.module, info.opaque))
            .chain(self.enums.iter().map(|info| (info.module, info.opaque)))
        {
            meter.work(1)?;
            if opaque {
                owners.insert(module, meter)?;
            }
        }
        let mut trait_tables = traits::TableCache::settled(owners, meter)?;
        self.resource_shapes.prepare_drop(meter)?;
        self.trait_tables.prepare_drop(meter)?;
        meter.poll()?;
        self.resource_shapes = next;
        std::mem::swap(&mut self.trait_tables, &mut trait_tables);
        Ok(())
    }

    /// Whether a nominal resource may occur anywhere in this type.
    pub fn holds_resource(&self, ty: &Ty) -> bool {
        self.holds_resource_with_bounds(ty, &[])
    }

    pub(in crate::check) fn holds_resource_in(
        &self,
        budget: &dyn Budget,
        ty: &Ty,
    ) -> Result<bool, CompilerError> {
        self.holds_resource_with_bounds_in(budget, ty, &[])
    }

    /// Uses the closed bounds of the type's lexical owner.
    pub fn holds_resource_with_bounds(&self, ty: &Ty, bounds: &[TraitSet]) -> bool {
        ordinary(self.holds_resource_with(ty, bounds, &Ordinary))
    }

    pub fn cleanup_params(&self, ty: &Ty) -> BTreeSet<u32> {
        ordinary(self.cleanup_params_with(ty, &Ordinary))
            .into_iter()
            .collect()
    }

    pub(in crate::check) fn cleanup_params_in(
        &self,
        budget: &dyn Budget,
        ty: &Ty,
    ) -> Result<Vec<u32>, CompilerError> {
        self.cleanup_params_with(ty, &Controlled(budget))
    }

    /// Every resource needs a `close(r: T)` in its module: what a `return`, a failing `try` or a `break` abandons the value to.
    pub fn resolve_resource_cleanups(&mut self, diagnostics: &mut [Vec<Diagnostic>]) {
        for (slot, diagnostics) in diagnostics.iter_mut().enumerate() {
            let module_id = ModuleId((slot + STD_MODULES) as u32);
            ordinary(self.resolve_resource_cleanups_with(&Ordinary, module_id, diagnostics, &()));
        }
    }

    pub(in crate::check) fn resolve_resource_cleanups_in(
        &mut self,
        budget: &dyn Budget,
        module_id: ModuleId,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &TableStorage,
    ) -> Result<(), CompilerError> {
        self.resolve_resource_cleanups_with(&Controlled(budget), module_id, diagnostics, storage)
    }

    fn holds_resource_with_bounds_in(
        &self,
        budget: &dyn Budget,
        ty: &Ty,
        bounds: &[TraitSet],
    ) -> Result<bool, CompilerError> {
        self.holds_resource_with(ty, bounds, &Controlled(budget))
    }

    fn holds_resource_with<M: Producer>(
        &self,
        ty: &Ty,
        bounds: &[TraitSet],
        meter: &M,
    ) -> Result<bool, M::Error> {
        let formula = self.resource_shapes.of(self, ty, meter)?;
        meter.work(1)?;
        let mut holds = formula.always;
        if !holds {
            for index in &formula.params {
                meter.work(2)?;
                let mut copy = false;
                if let Some(bounds) = bounds.get(*index as usize) {
                    copy = bounds.contains_with(Trait::Copy, meter)?;
                }
                if !copy {
                    holds = true;
                    break;
                }
            }
        }
        formula.prepare_drop(meter)?;
        meter.poll()?;
        Ok(holds)
    }

    fn cleanup_params_with<M: Producer>(&self, ty: &Ty, meter: &M) -> Result<Vec<u32>, M::Error> {
        let formula = self.resource_shapes.of(self, ty, meter)?;
        meter.work(1)?;
        meter.poll()?;
        formula.into_params(meter)
    }

    fn resolve_resource_cleanups_with<M: DeclarationPolicy>(
        &mut self,
        meter: &M,
        module_id: ModuleId,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &M::Diagnostics,
    ) -> Result<(), M::Error> {
        let assignments = with_diagnostic_batch(meter, diagnostics, storage, |staged| {
            let mut assignments = materialize::vector(meter)?;
            let mut assignment_capacity = 0;
            for (index, info) in self.structs.iter().enumerate() {
                meter.work(1)?;
                let bootstrap =
                    self.prelude_module == Some(module_id) && info.module.0 < STD_MODULES as u32;
                if !info.resource || (info.module != module_id && !bootstrap) {
                    continue;
                }
                let id = StructId(index as u32);
                meter.work(6)?;
                let candidates = self
                    .module(module_id)
                    .values
                    .get("close")
                    .map(ValueDef::fns)
                    .unwrap_or_default();
                let named = self.named_close(meter, candidates, id)?;
                let assignment = materialize::record(meter, || Ok((index, named)))?;
                meter.grow(&mut assignments, &mut assignment_capacity, 1)?;
                assignments.push(assignment);
                if let Some(close) = named {
                    report_close_contract(meter, staged, info, self.fn_info(close))?;
                } else {
                    report_missing_close(meter, staged, info, candidates.is_empty())?;
                }
            }
            meter.poll()?;
            Ok(assignments)
        })?;
        for (index, close) in assignments {
            self.structs[index].close = close;
        }
        Ok(())
    }

    fn named_close<M: Materializer>(
        &self,
        meter: &M,
        candidates: &[FnId],
        id: StructId,
    ) -> Result<Option<FnId>, M::Error> {
        for &fn_id in candidates {
            meter.work(1)?;
            let close = self.fn_info(fn_id);
            if close.params.len() == 1
                && !close.params[0].inout
                && !close.params[0].read
                && matches!(close.params[0].ty, Ty::Struct(owner, _) if owner == id)
            {
                return Ok(Some(fn_id));
            }
        }
        Ok(None)
    }
}

fn settle<M: Producer>(slot: &mut Formula, next: Formula, meter: &M) -> Result<bool, M::Error> {
    if slot.equal(&next, meter)? {
        next.prepare_drop(meter)?;
        return Ok(false);
    }
    slot.prepare_drop(meter)?;
    meter.work(1)?;
    meter.poll()?;
    *slot = next;
    Ok(true)
}

fn copyable_at(bounds: &[TraitSet], at: usize) -> bool {
    bounds.get(at).is_some_and(|set| set.contains(&Trait::Copy))
}

/// Whether `close` takes its resource over exactly its own parameters, distinct, each bounded by no more than the resource's parameter at that position.
fn takes_every_instance(close: &FnInfo, info: &StructInfo, args: &[Ty]) -> bool {
    close.generic_names.len() == args.len()
        && args.iter().enumerate().all(|(field, arg)| {
            let Ty::Param(index) = arg else {
                return false;
            };
            let repeated = args[..field]
                .iter()
                .any(|earlier| matches!(earlier, Ty::Param(other) if other == index));
            let allowed = info.bounds.get(field);
            let demanded = close.bounds.get(*index as usize);
            !repeated
                && demanded.is_none_or(|demanded| {
                    demanded
                        .iter()
                        .all(|bound| allowed.is_some_and(|allowed| allowed.contains(bound)))
                })
        })
}

/// The `close` signature cleanup can run for every instance of `info`.
struct CloseShape<'info>(&'info StructInfo);

impl fmt::Display for CloseShape<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let info = self.0;
        f.write_str("fn close<")?;
        for (index, name) in info.generic_names.iter().enumerate() {
            if index > 0 {
                f.write_str(", ")?;
            }
            let bounds = info.bounds.get(index);
            if !copyable_at(&info.bounds, index) {
                f.write_str("resource ")?;
            }
            f.write_str(name)?;
            let mut joint = ": ";
            for bound in bounds.into_iter().flatten() {
                let implied = *bound == Trait::Copy
                    || bounds
                        .into_iter()
                        .flatten()
                        .any(|source| source.implied().contains(bound));
                if !implied {
                    write!(f, "{joint}{}", bound.name())?;
                    joint = " + ";
                }
            }
        }
        write!(f, ">(value: {}<", info.name)?;
        for (index, name) in info.generic_names.iter().enumerate() {
            if index > 0 {
                f.write_str(", ")?;
            }
            f.write_str(name)?;
        }
        f.write_str(">)")
    }
}

fn report_close_contract<M: DeclarationPolicy>(
    meter: &M,
    staged: &mut M::DiagnosticStaging,
    info: &StructInfo,
    close: &FnInfo,
) -> Result<(), M::Error> {
    if !close.witnesses.is_empty() {
        meter.staged_diagnostic(
            staged,
            "bounded-close",
            close.span,
            format_args!(
                "this `close` for `{}` has an interface bound, and cleanup runs it where no call chooses a conformance: a resource's `close` takes no interface bound",
                info.name
            ),
        )?;
    }
    if let Some(Ty::Struct(_, args)) = close.params.first().map(|param| &param.ty) {
        meter.work(meter.add(args.len(), 1)?)?;
        if !takes_every_instance(close, info, args) {
            meter.staged_diagnostic_with_fixit(
                staged,
                "close-signature",
                close.name_span,
                format_args!(
                    "cleanup runs this `close` for every `{}`, whatever its type arguments hold, so it takes the resource over exactly the resource's parameters, each its own and used once, asking no more than the resource's do",
                    info.name
                ),
                format_args!("write `{}`", CloseShape(info)),
                Applicability::MaybeIncorrect,
            )?;
        }
    }
    if info.public && !close.public {
        meter.staged_diagnostic_with_fixit(
            staged,
            "resource-close-private",
            close.span,
            format_args!("`{}` is `pub`, so its `close` has to be too", info.name),
            format_args!("another module can hold this resource, and needs a way to end it"),
            Applicability::MaybeIncorrect,
        )?;
    }
    Ok(())
}

fn report_missing_close<M: DeclarationPolicy>(
    meter: &M,
    staged: &mut M::DiagnosticStaging,
    info: &StructInfo,
    no_candidates: bool,
) -> Result<(), M::Error> {
    if no_candidates {
        meter.staged_diagnostic_with_fixit(
            staged,
            "resource-without-close",
            info.span,
            format_args!(
                "`{}` is a resource, so this module needs a `close`",
                info.name
            ),
            format_args!(
                "write `fn close(r: {})`: a `return` or a failing `try` abandons the value to it",
                info.name
            ),
            Applicability::MaybeIncorrect,
        )
    } else {
        meter.staged_diagnostic_with_fixit(
            staged,
            "resource-without-close",
            info.span,
            format_args!("no `close` in this module takes a `{}`", info.name),
            format_args!(
                "write `fn close(r: {})`: one parameter, by value; a name carries one `close` per resource",
                info.name
            ),
            Applicability::MaybeIncorrect,
        )
    }
}

#[cfg(test)]
mod tests;
