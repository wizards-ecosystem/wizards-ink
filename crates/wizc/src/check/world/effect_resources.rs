use std::cmp::Ordering;
use std::collections::HashSet;

use crate::check::types::materialize::{Controlled, Materializer, Ordinary, ordinary};
use crate::check::types::{FnId, Ty};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

use super::{DeterminismRequirement, World, builtin_determinism, builtin_effects};

impl World {
    /// Every nominal resource leaf a value of this type may contain.
    pub fn cleanup_fns(&self, ty: &Ty) -> Vec<FnId> {
        ordinary(self.cleanup_fns_for(&Ordinary, ty))
    }

    pub(crate) fn cleanup_fns_in(
        &self,
        budget: &dyn Budget,
        ty: &Ty,
    ) -> Result<Vec<FnId>, CompilerError> {
        self.cleanup_fns_for(&Controlled(budget), ty)
    }

    fn cleanup_fns_for<M: Materializer>(&self, meter: &M, ty: &Ty) -> Result<Vec<FnId>, M::Error> {
        meter.work(1)?;
        meter.nodes(4)?;
        let mut found = Vec::new();
        let mut found_capacity = 0;
        let mut seen_structs = HashSet::new();
        let mut struct_capacity = 0;
        let mut seen_enums = HashSet::new();
        let mut enum_capacity = 0;
        let mut pending = Vec::new();
        let mut pending_capacity = 0;
        push_type(meter, &mut pending, &mut pending_capacity, || {
            ty.copy_for(meter)
        })?;
        while !pending.is_empty() {
            meter.work(1)?;
            let mut ty = pending.pop().expect("a pending cleanup type");
            match &mut ty {
                Ty::Tuple(parts) => {
                    meter.work(2)?;
                    meter.grow(&mut pending, &mut pending_capacity, parts.len())?;
                    meter.work(parts.len())?;
                    pending.append(parts);
                }
                Ty::List(inner) | Ty::Set(inner) | Ty::Deque(inner) | Ty::Heap(inner) => {
                    meter.work(2)?;
                    push_type(meter, &mut pending, &mut pending_capacity, || {
                        Ok(inner.take())
                    })?;
                }
                Ty::Map(key, value) => {
                    meter.work(3)?;
                    push_type(
                        meter,
                        &mut pending,
                        &mut pending_capacity,
                        || Ok(key.take()),
                    )?;
                    push_type(meter, &mut pending, &mut pending_capacity, || {
                        Ok(value.take())
                    })?;
                }
                Ty::Struct(id, args) => {
                    for arg in args.iter() {
                        push_type(meter, &mut pending, &mut pending_capacity, || {
                            arg.copy_for(meter)
                        })?;
                    }
                    meter.work(1)?;
                    let info = self.struct_info(*id);
                    if info.is_resource {
                        if let Some(close) = info.close {
                            insert_found(meter, &mut found, &mut found_capacity, close)?;
                        }
                    } else if remember(meter, &mut seen_structs, &mut struct_capacity, id.0)? {
                        for index in 0..info.fields.len() {
                            push_type(meter, &mut pending, &mut pending_capacity, || {
                                info.fields[index].1.instantiate_for(meter, args)
                            })?;
                        }
                    }
                    retire_type(meter, &ty)?;
                }
                Ty::Enum(id, args) => {
                    for arg in args.iter() {
                        push_type(meter, &mut pending, &mut pending_capacity, || {
                            arg.copy_for(meter)
                        })?;
                    }
                    if remember(meter, &mut seen_enums, &mut enum_capacity, id.0)? {
                        meter.work(1)?;
                        let info = self.enum_info(*id);
                        for variant in 0..info.variants.len() {
                            meter.work(1)?;
                            let payload = &info.variants[variant].1;
                            for part in payload {
                                push_type(meter, &mut pending, &mut pending_capacity, || {
                                    part.instantiate_for(meter, args)
                                })?;
                            }
                        }
                    }
                    retire_type(meter, &ty)?;
                }
                Ty::Int
                | Ty::Float
                | Ty::Bool
                | Ty::Str
                | Ty::Never
                | Ty::Error
                | Ty::Fn(..)
                | Ty::Task(_)
                | Ty::Chan(_)
                | Ty::Param(_)
                | Ty::Var(_) => retire_type(meter, &ty)?,
            }
        }
        retire_sequence(meter, seen_structs.len())?;
        retire_sequence(meter, seen_enums.len())?;
        retire_sequence(meter, pending.len())?;
        meter.poll()?;
        Ok(found)
    }

    pub fn carriable_effects(&self) -> Vec<&'static str> {
        ordinary(self.carriable_effects_for(&Ordinary))
    }

    pub(crate) fn carriable_effects_in(
        &self,
        budget: &dyn Budget,
    ) -> Result<Vec<&'static str>, CompilerError> {
        self.carriable_effects_for(&Controlled(budget))
    }

    fn carriable_effects_for<M: Materializer>(
        &self,
        meter: &M,
    ) -> Result<Vec<&'static str>, M::Error> {
        meter.work(1)?;
        meter.nodes(1)?;
        let mut output = Vec::new();
        let mut capacity = 0;
        let mut key_bytes = 0;
        for index in 0..self.builtins.len() {
            meter.work(1)?;
            let effects = builtin_effects(self.builtins[index].kind);
            for &path in effects {
                meter.work(1)?;
                meter.grow(&mut output, &mut capacity, 1)?;
                key_bytes = meter.add(key_bytes, path.len())?;
                output.push(path);
            }
        }
        meter.sort(output.len(), key_bytes)?;
        output.sort_unstable();
        meter.work(1)?;
        if !output.is_empty() {
            let mut retained = 1;
            for index in 1..output.len() {
                meter.work(2)?;
                if !meter.text_eq(output[retained - 1], output[index])? {
                    meter.work(3)?;
                    output.swap(retained, index);
                    retained += 1;
                }
            }
            meter.work(output.len() - retained)?;
            output.truncate(retained);
        }
        meter.poll()?;
        Ok(output)
    }

    /// Whether an effect belongs to a builtin deterministic scopes forbid.
    pub fn deterministically_forbidden(&self, path: &str) -> bool {
        ordinary(self.deterministically_forbidden_for(&Ordinary, path))
    }

    pub(crate) fn deterministically_forbidden_in(
        &self,
        budget: &dyn Budget,
        path: &str,
    ) -> Result<bool, CompilerError> {
        self.deterministically_forbidden_for(&Controlled(budget), path)
    }

    fn deterministically_forbidden_for<M: Materializer>(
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

fn push_type<M: Materializer>(
    meter: &M,
    pending: &mut Vec<Ty>,
    capacity: &mut u64,
    make: impl FnOnce() -> Result<Ty, M::Error>,
) -> Result<(), M::Error> {
    meter.work(1)?;
    meter.grow(pending, capacity, 1)?;
    pending.push(make()?);
    Ok(())
}

fn remember<M: Materializer>(
    meter: &M,
    seen: &mut HashSet<u32>,
    capacity: &mut u64,
    id: u32,
) -> Result<bool, M::Error> {
    meter.work(5)?;
    if seen.contains(&id) {
        return Ok(false);
    }
    let required = meter.add(seen.len(), 1)?;
    if required as u128 > u128::from(*capacity) {
        let twice = meter.add(seen.len(), seen.len())?;
        meter.work(meter.add(twice, twice)?)?;
    }
    meter.nodes(1)?;
    meter.grow_set(seen, capacity, 1)?;
    meter.work(6)?;
    seen.insert(id);
    Ok(true)
}

fn insert_found<M: Materializer>(
    meter: &M,
    found: &mut Vec<FnId>,
    capacity: &mut u64,
    id: FnId,
) -> Result<(), M::Error> {
    let (mut low, mut high) = (0, found.len());
    while low < high {
        meter.work(2)?;
        let middle = low + (high - low) / 2;
        match found[middle].cmp(&id) {
            Ordering::Less => low = middle + 1,
            Ordering::Equal => return Ok(()),
            Ordering::Greater => high = middle,
        }
    }
    meter.work(1)?;
    meter.nodes(1)?;
    meter.grow(found, capacity, 1)?;
    meter.work(found.len() - low)?;
    found.insert(low, id);
    Ok(())
}

fn retire_type<M: Materializer>(meter: &M, ty: &Ty) -> Result<(), M::Error> {
    meter.work(ty.retirement_work_for(meter)?)
}

fn retire_sequence<M: Materializer>(meter: &M, count: usize) -> Result<(), M::Error> {
    meter.work(2)?;
    meter.work(count)?;
    meter.work(count)
}

#[cfg(test)]
mod tests;
