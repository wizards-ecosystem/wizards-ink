use std::cmp::Ordering;
use std::collections::HashSet;

use crate::check::types::Ty;
use crate::check::types::materialize::{Controlled, Materializer, Producer, finish_owner};
use crate::check::world::World;
use crate::check::world::shapes::Shapes;
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use wizir::ids::Close;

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

    pub(in crate::check::world) fn len(&self) -> usize {
        self.values.len()
    }

    pub(in crate::check::world) fn into_inner(self) -> Vec<T> {
        self.values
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

impl World {
    pub(in crate::check::world) fn cleanup_reaches_in(
        &self,
        budget: &dyn Budget,
        ty: &Ty,
        shapes: &Shapes,
    ) -> Result<(Vec<u32>, Vec<Close>), CompilerError> {
        self.cleanup_reaches_with(&Controlled(budget), ty, shapes)
    }

    fn cleanup_reaches_with<'ty, M: Producer>(
        &'ty self,
        meter: &M,
        ty: &'ty Ty,
        shapes: &Shapes,
    ) -> Result<(Vec<u32>, Vec<Close>), M::Error> {
        meter.work(1)?;
        meter.nodes(5)?;
        let mut params = PrepaidSequence::new_with(meter)?;
        let mut closes = PrepaidSequence::new_with(meter)?;
        let mut seen_structs = PrepaidSet::new_with(meter)?;
        let mut seen_enums = PrepaidSet::new_with(meter)?;
        let mut pending = PrepaidSequence::new_with(meter)?;
        let result = (|| {
            push_type(meter, &mut pending, ty, true)?;
            while let Some((ty, caller)) = pending.pop_with(meter)?.into_inner() {
                match ty {
                    Ty::Param(param) if caller => insert_found(meter, &mut params, *param)?,
                    Ty::Struct(id, args) => {
                        let info = self.struct_info(*id);
                        follow_arguments(
                            meter,
                            &mut pending,
                            shapes.struct_params(*id),
                            args,
                            caller,
                        )?;
                        if info.resource {
                            if let Some(close) = info.close {
                                insert_found(meter, &mut closes, close)?;
                            }
                        } else if remember(meter, &mut seen_structs, id.0)? {
                            for (_, field) in &info.fields {
                                push_type(meter, &mut pending, field, false)?;
                            }
                        }
                    }
                    Ty::Enum(id, args) => {
                        follow_arguments(
                            meter,
                            &mut pending,
                            shapes.enum_params(*id),
                            args,
                            caller,
                        )?;
                        if remember(meter, &mut seen_enums, id.0)? {
                            for (_, payload) in &self.enum_info(*id).variants {
                                meter.work(1)?;
                                for field in payload {
                                    push_type(meter, &mut pending, field, false)?;
                                }
                            }
                        }
                    }
                    Ty::Tuple(_)
                    | Ty::List(_)
                    | Ty::Set(_)
                    | Ty::Deque(_)
                    | Ty::Heap(_)
                    | Ty::Task(_)
                    | Ty::Map(..) => {
                        for part in ty.children() {
                            push_type(meter, &mut pending, part, caller)?;
                        }
                    }
                    _ => {}
                }
            }
            meter.poll()?;
            Ok((params.into_inner(), closes.into_inner()))
        })();
        let result = seen_structs.finish(meter, result);
        let result = seen_enums.finish(meter, result);
        pending.finish(meter, result)
    }
}

// The formula follows the instantiated arguments. Each declaration supplies its concrete
// leaves once, in its own type vocabulary, so recursion never expands a substitution.
fn follow_arguments<'ty, M: Producer>(
    meter: &M,
    pending: &mut PrepaidSequence<(&'ty Ty, bool)>,
    params: &[u32],
    args: &'ty [Ty],
    caller: bool,
) -> Result<(), M::Error> {
    for &param in params {
        meter.work(1)?;
        if let Some(arg) = args.get(param as usize) {
            push_type(meter, pending, arg, caller)?;
        }
    }
    Ok(())
}

fn push_type<'ty, M: Producer>(
    meter: &M,
    pending: &mut PrepaidSequence<(&'ty Ty, bool)>,
    ty: &'ty Ty,
    caller: bool,
) -> Result<(), M::Error> {
    meter.work(1)?;
    meter.grow(&mut pending.values, &mut pending.capacity, 1)?;
    meter.prepay_retirement(1)?;
    meter.poll()?;
    pending.values.push((ty, caller));
    Ok(())
}

fn retire_sequence<M: Materializer>(meter: &M, count: usize) -> Result<(), M::Error> {
    meter.work(2)?;
    meter.work(count)?;
    meter.work(count)?;
    meter.poll()
}

fn insert_found<T: Ord, M: Producer>(
    meter: &M,
    found: &mut PrepaidSequence<T>,
    id: T,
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
