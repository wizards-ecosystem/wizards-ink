use crate::check::types::materialize::Materializer;
use crate::check::types::{ModuleId, Ty};
use crate::check::world::World;

use super::formula::Formula;
use super::{Trait, TraitSet};

pub(super) struct Table {
    pub(super) wanted: Trait,
    pub(super) from: ModuleId,
    structs: Vec<Formula>,
    enums: Vec<Formula>,
}

enum Step<'a> {
    Visit(&'a Ty),
    Merge(usize),
}

struct Walk<'a> {
    steps: Vec<Step<'a>>,
    step_capacity: u64,
    values: Vec<Formula>,
    value_capacity: u64,
}

impl Table {
    pub(super) fn solve<M: Materializer>(
        world: &World,
        wanted: Trait,
        from: ModuleId,
        meter: &M,
    ) -> Result<Self, M::Error> {
        meter.work(1)?;
        meter.nodes(1)?;
        let mut table = Self {
            wanted,
            from,
            structs: Vec::new(),
            enums: Vec::new(),
        };
        meter.grow(&mut table.structs, &mut 0, world.structs.len())?;
        for _ in &world.structs {
            meter.work(1)?;
            table.structs.push(Formula::new(false, meter)?);
        }
        meter.grow(&mut table.enums, &mut 0, world.enums.len())?;
        for _ in &world.enums {
            meter.work(1)?;
            table.enums.push(Formula::new(false, meter)?);
        }
        loop {
            meter.work(1)?;
            let mut changed = false;
            for index in 0..table.structs.len() {
                meter.work(1)?;
                let info = &world.structs[index];
                let next = if info.is_opaque && info.module != from {
                    Formula::new(wanted != Trait::Copy || info.is_resource, meter)?
                } else if info.is_resource {
                    Formula::new(true, meter)?
                } else {
                    let mut next = Formula::new(false, meter)?;
                    for (_, ty) in &info.fields {
                        meter.work(1)?;
                        next = next.and(table.of(ty, meter)?, meter)?;
                    }
                    next
                };
                changed |= replace(&mut table.structs[index], next, meter)?;
            }
            for index in 0..table.enums.len() {
                meter.work(1)?;
                let info = &world.enums[index];
                let next = if info.is_opaque && info.module != from {
                    Formula::new(wanted != Trait::Copy, meter)?
                } else {
                    let mut next = Formula::new(false, meter)?;
                    for (_, payload) in &info.variants {
                        meter.work(1)?;
                        for ty in payload {
                            meter.work(1)?;
                            next = next.and(table.of(ty, meter)?, meter)?;
                        }
                    }
                    next
                };
                changed |= replace(&mut table.enums[index], next, meter)?;
            }
            meter.poll()?;
            if !changed {
                return Ok(table);
            }
        }
    }

    pub(super) fn holds<M: Materializer>(
        &self,
        ty: &Ty,
        bounds: &[TraitSet],
        meter: &M,
    ) -> Result<bool, M::Error> {
        let formula = self.of(ty, meter)?;
        let result = formula.holds(self.wanted, bounds, meter)?;
        formula.prepare_drop(meter)?;
        Ok(result)
    }

    fn of<M: Materializer>(&self, ty: &Ty, meter: &M) -> Result<Formula, M::Error> {
        meter.work(1)?;
        let mut walk = Walk {
            steps: Vec::new(),
            step_capacity: 0,
            values: Vec::new(),
            value_capacity: 0,
        };
        walk.step(|| Step::Visit(ty), meter)?;
        while !walk.steps.is_empty() {
            meter.work(3)?;
            match walk.steps.pop().expect("a pending trait step") {
                Step::Merge(count) => {
                    meter.work(1)?;
                    let start = walk.values.len() - count;
                    let tail = meter.split(&mut walk.values, start)?;
                    let mut merged = Formula::new(false, meter)?;
                    meter.work(2)?;
                    let mut tail = tail.into_iter();
                    while tail.len() != 0 {
                        meter.work(1)?;
                        merged = merged.and(tail.next().expect("a trait formula"), meter)?;
                    }
                    walk.value(merged, meter)?;
                }
                Step::Visit(ty) => {
                    meter.work(1)?;
                    match ty {
                        Ty::Error | Ty::Never | Ty::Var(_) | Ty::Int | Ty::Bool | Ty::Str => {
                            walk.value(Formula::new(false, meter)?, meter)?;
                        }
                        Ty::Float => {
                            walk.value(Formula::new(self.wanted == Trait::Hash, meter)?, meter)?;
                        }
                        Ty::Fn(..) | Ty::Task(_) | Ty::Chan(_) => {
                            walk.value(Formula::new(self.wanted != Trait::Copy, meter)?, meter)?;
                        }
                        Ty::Map(_, _) if self.wanted == Trait::Ord => {
                            walk.value(Formula::new(true, meter)?, meter)?;
                        }
                        Ty::Map(key, value) => {
                            walk.step(|| Step::Merge(2), meter)?;
                            walk.step(|| Step::Visit(value), meter)?;
                            walk.step(|| Step::Visit(key), meter)?;
                        }
                        Ty::Set(_) if self.wanted == Trait::Ord => {
                            walk.value(Formula::new(true, meter)?, meter)?;
                        }
                        Ty::Heap(_) if matches!(self.wanted, Trait::Ord | Trait::Hash) => {
                            walk.value(Formula::new(true, meter)?, meter)?;
                        }
                        Ty::Set(inner) | Ty::List(inner) | Ty::Deque(inner) | Ty::Heap(inner) => {
                            walk.step(|| Step::Visit(inner), meter)?;
                        }
                        Ty::Tuple(parts) => {
                            walk.step(|| Step::Merge(parts.len()), meter)?;
                            for part in parts.iter().rev() {
                                meter.work(1)?;
                                walk.step(|| Step::Visit(part), meter)?;
                            }
                        }
                        Ty::Struct(id, args) => {
                            meter.work(1)?;
                            walk.expand(&self.structs[id.0 as usize], args, meter)?;
                        }
                        Ty::Enum(id, args) => {
                            meter.work(1)?;
                            walk.expand(&self.enums[id.0 as usize], args, meter)?;
                        }
                        Ty::Param(index) => {
                            walk.value(Formula::param(*index, meter)?, meter)?;
                        }
                    }
                }
            }
        }
        meter.work(5)?;
        meter.poll()?;
        Ok(walk.values.pop().expect("a complete trait formula"))
    }

    pub(super) fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(6)?;
        for formula in self.structs.iter().chain(&self.enums) {
            meter.work(1)?;
            formula.prepare_drop(meter)?;
        }
        meter.poll()
    }
}

impl<'a> Walk<'a> {
    fn step<M: Materializer>(
        &mut self,
        make: impl FnOnce() -> Step<'a>,
        meter: &M,
    ) -> Result<(), M::Error> {
        meter.work(1)?;
        meter.frame(&mut self.steps, &mut self.step_capacity, make)
    }

    fn value<M: Materializer>(&mut self, value: Formula, meter: &M) -> Result<(), M::Error> {
        meter.work(1)?;
        meter.push(&mut self.values, &mut self.value_capacity, value)
    }

    fn expand<M: Materializer>(
        &mut self,
        formula: &Formula,
        args: &'a [Ty],
        meter: &M,
    ) -> Result<(), M::Error> {
        meter.work(1)?;
        if formula.never {
            return self.value(Formula::new(true, meter)?, meter);
        }
        let mut selected = Vec::new();
        let mut capacity = 0;
        for index in &formula.params.items {
            meter.work(2)?;
            if let Some(ty) = args.get(*index as usize) {
                meter.frame(&mut selected, &mut capacity, || ty)?;
            }
        }
        self.step(|| Step::Merge(selected.len()), meter)?;
        meter.work(2)?;
        let mut selected = selected.into_iter().rev();
        while selected.len() != 0 {
            meter.work(2)?;
            let ty = selected.next().expect("a selected trait argument");
            self.step(|| Step::Visit(ty), meter)?;
        }
        Ok(())
    }
}

fn replace<M: Materializer>(
    slot: &mut Formula,
    next: Formula,
    meter: &M,
) -> Result<bool, M::Error> {
    let changed = !slot.equal(&next, meter)?;
    slot.prepare_drop(meter)?;
    meter.work(1)?;
    *slot = next;
    Ok(changed)
}
