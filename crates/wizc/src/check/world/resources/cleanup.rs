use std::cmp::Ordering;
use std::collections::HashSet;

use crate::check::types::materialize::{
    Controlled, Materializer, Ordinary, Producer, finish_owner, ordinary,
};
use crate::check::types::{EnumId, FnId, StructId, Ty};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

use crate::check::world::World;

pub(in crate::check::world) struct PrepaidSequence<T> {
    pub(in crate::check::world) values: Vec<T>,
    pub(in crate::check::world) capacity: u64,
}

impl<T> PrepaidSequence<T> {
    pub(in crate::check::world) fn new_with<M: Producer>(meter: &M) -> Result<Self, M::Error> {
        meter.prepay_retirement(1)?;
        Ok(Self {
            values: Vec::new(),
            capacity: 0,
        })
    }

    pub(in crate::check::world) fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub(in crate::check::world) fn len(&self) -> usize {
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

    pub(in crate::check::world) fn into_inner(self) -> Vec<T> {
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

#[cfg(test)]
pub(in crate::check::world) mod tests;
