//! What a value of each struct and enum holds that orders its release ([ADR-0209]), solved once per world.

use crate::check::types::Ty;
use crate::check::types::materialize::{Materializer, Producer};

use super::{CleanupHold, World};

/// Each nominal's hold over its fields, a type parameter counted as holding nothing: a use adds its arguments.
#[derive(Debug, Default)]
pub(super) struct Holds {
    structs: Vec<CleanupHold>,
    enums: Vec<CleanupHold>,
}

impl Holds {
    pub(super) fn solve<M: Producer>(world: &World, meter: &M) -> Result<Self, M::Error> {
        let structs = world.structs.len();
        let count = meter.add(structs, world.enums.len())?;
        let mut held = Vec::new();
        meter.grow(&mut held, &mut 0, count)?;
        let mut callers: Vec<Vec<usize>> = Vec::new();
        meter.grow(&mut callers, &mut 0, count)?;
        for _ in 0..count {
            meter.work(1)?;
            meter.nodes(2)?;
            meter.prepay_retirement(2)?;
            held.push(CleanupHold::None);
            callers.push(Vec::new());
        }
        let fields = world
            .structs
            .iter()
            .map(|info| {
                info.fields
                    .iter()
                    .map(|(_, field)| field)
                    .collect::<Vec<_>>()
            })
            .chain(world.enums.iter().map(|info| {
                info.variants
                    .iter()
                    .flat_map(|(_, payload)| payload)
                    .collect::<Vec<_>>()
            }));
        for (nominal, fields) in fields.enumerate() {
            meter.work(1)?;
            for field in fields {
                let local = scan(meter, field, CleanupHold::None, structs, |reached| {
                    meter.work(1)?;
                    meter.nodes(1)?;
                    meter.prepay_retirement(1)?;
                    callers[reached].push(nominal);
                    Ok(CleanupHold::None)
                })?;
                held[nominal] = held[nominal].max(local);
            }
        }
        let mut pending: Vec<usize> = Vec::new();
        let mut capacity = 0;
        for (nominal, hold) in held.iter().enumerate() {
            meter.work(1)?;
            if *hold != CleanupHold::None {
                meter.grow(&mut pending, &mut capacity, 1)?;
                pending.push(nominal);
            }
        }
        // A nominal's hold only rises, at most twice, so each edge is followed at most three times.
        while let Some(nominal) = pending.pop() {
            for &caller in &callers[nominal] {
                meter.work(1)?;
                if held[caller] < held[nominal] {
                    held[caller] = held[nominal];
                    meter.grow(&mut pending, &mut capacity, 1)?;
                    pending.push(caller);
                }
            }
        }
        meter.poll()?;
        let enums = held.split_off(structs);
        Ok(Self {
            structs: held,
            enums,
        })
    }

    pub(super) fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(2)?;
        meter.work(self.structs.len())?;
        meter.work(self.enums.len())?;
        meter.poll()
    }

    pub(super) fn of<M: Materializer>(&self, meter: &M, ty: &Ty) -> Result<CleanupHold, M::Error> {
        let structs = self.structs.len();
        scan(meter, ty, CleanupHold::Tested, structs, |reached| {
            meter.work(1)?;
            // The table is solved with the world's nominals, so every id this world hands out has an entry.
            Ok(match reached.checked_sub(structs) {
                None => self.structs[reached],
                Some(index) => self.enums[index],
            })
        })
    }
}

/// The hold of `ty`'s own structure: each struct or enum it names gives `nominal` of its index, structs first.
fn scan<M: Materializer>(
    meter: &M,
    ty: &Ty,
    param: CleanupHold,
    structs: usize,
    mut nominal: impl FnMut(usize) -> Result<CleanupHold, M::Error>,
) -> Result<CleanupHold, M::Error> {
    let mut held = CleanupHold::None;
    let mut pending = vec![ty];
    while let Some(ty) = pending.pop() {
        meter.work(1)?;
        let found = match ty {
            Ty::Chan(_) => CleanupHold::Lexical,
            Ty::Fn(..) | Ty::Var(_) => CleanupHold::Tested,
            Ty::Param(_) => param,
            Ty::Struct(id, args) => {
                pending.extend(args);
                nominal(id.0 as usize)?
            }
            Ty::Enum(id, args) => {
                pending.extend(args);
                nominal(meter.add(structs, id.0 as usize)?)?
            }
            Ty::Tuple(_) | Ty::List(_) | Ty::Set(_) | Ty::Deque(_) | Ty::Heap(_) | Ty::Map(..) => {
                pending.extend(ty.children());
                CleanupHold::None
            }
            Ty::Task(_)
            | Ty::Int
            | Ty::Float
            | Ty::Fixed(_)
            | Ty::Raw(_)
            | Ty::Bool
            | Ty::Str
            | Ty::Bytes
            | Ty::Never
            | Ty::Error => CleanupHold::None,
        };
        held = held.max(found);
    }
    meter.poll()?;
    Ok(held)
}
