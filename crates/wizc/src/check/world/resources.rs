mod formula;

use std::collections::{BTreeSet, HashSet};

use crate::check::traits::{Trait, TraitSet};
use crate::check::types::Ty;
use crate::check::types::materialize::{Controlled, Materializer, Ordinary, ordinary};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

use super::World;
use formula::Formula;

#[derive(Debug, Default)]
pub(super) struct ResourceShapes {
    structs: Vec<Formula>,
    enums: Vec<Formula>,
}

enum Step<'a> {
    Visit(&'a Ty),
    Merge { count: usize, direct: bool },
}

#[derive(Default)]
struct Walk<'a> {
    steps: Vec<Step<'a>>,
    step_capacity: u64,
    values: Vec<Formula>,
    value_capacity: u64,
}

impl ResourceShapes {
    fn solve<M: Materializer>(world: &World, meter: &M) -> Result<Self, M::Error> {
        meter.work(1)?;
        meter.nodes(1)?;
        let mut shapes = Self::default();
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
                let mut next = Formula::new(info.is_resource, meter)?;
                if !info.is_resource {
                    for (_, ty) in &info.fields {
                        meter.work(1)?;
                        next.union(shapes.of(world, ty, meter)?, meter)?;
                    }
                }
                if !shapes.structs[index].equal(&next, meter)? {
                    shapes.structs[index].prepare_drop(meter)?;
                    meter.work(1)?;
                    shapes.structs[index] = next;
                    changed = true;
                } else {
                    next.prepare_drop(meter)?;
                }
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
                if !shapes.enums[index].equal(&next, meter)? {
                    shapes.enums[index].prepare_drop(meter)?;
                    meter.work(1)?;
                    shapes.enums[index] = next;
                    changed = true;
                } else {
                    next.prepare_drop(meter)?;
                }
            }
            meter.poll()?;
            if !changed {
                return Ok(shapes);
            }
        }
    }

    fn of<M: Materializer>(&self, world: &World, ty: &Ty, meter: &M) -> Result<Formula, M::Error> {
        meter.work(1)?;
        let mut walk = Walk::default();
        walk.step(meter, Step::Visit(ty))?;
        while !walk.steps.is_empty() {
            meter.work(2)?;
            match walk.steps.pop().expect("a pending resource step") {
                Step::Merge { count, direct } => {
                    let start = walk.values.len() - count - usize::from(direct);
                    let tail = meter.split(&mut walk.values, start)?;
                    let mut merged = Formula::new(false, meter)?;
                    meter.work(1)?;
                    for formula in tail {
                        meter.work(1)?;
                        merged.union(formula, meter)?;
                    }
                    walk.value(meter, merged)?;
                }
                Step::Visit(ty) => match ty {
                    Ty::Error
                    | Ty::Never
                    | Ty::Int
                    | Ty::Float
                    | Ty::Bool
                    | Ty::Str
                    | Ty::Var(_)
                    | Ty::Task(_)
                    | Ty::Chan(_)
                    | Ty::Fn(..) => {
                        walk.value(meter, Formula::new(false, meter)?)?;
                    }
                    Ty::Param(index) => {
                        walk.value(meter, Formula::param(*index, meter)?)?;
                    }
                    Ty::List(inner) | Ty::Set(inner) | Ty::Deque(inner) | Ty::Heap(inner) => {
                        walk.step(meter, Step::Visit(inner))?;
                    }
                    Ty::Map(key, item) => {
                        walk.step(
                            meter,
                            Step::Merge {
                                count: 2,
                                direct: false,
                            },
                        )?;
                        walk.step(meter, Step::Visit(item))?;
                        walk.step(meter, Step::Visit(key))?;
                    }
                    Ty::Tuple(parts) => {
                        walk.step(
                            meter,
                            Step::Merge {
                                count: parts.len(),
                                direct: false,
                            },
                        )?;
                        for part in parts.iter().rev() {
                            walk.step(meter, Step::Visit(part))?;
                        }
                    }
                    Ty::Struct(id, args) => {
                        if world.struct_info(*id).is_resource {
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
        assert_eq!(walk.values.len(), 1);
        Ok(walk.values.pop().expect("a complete resource formula"))
    }

    fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(3)?;
        for formula in self.structs.iter().chain(&self.enums) {
            meter.work(1)?;
            formula.prepare_drop(meter)?;
        }
        meter.poll()
    }
}

impl<'a> Walk<'a> {
    fn step<M: Materializer>(&mut self, meter: &M, step: Step<'a>) -> Result<(), M::Error> {
        meter.work(1)?;
        meter.frame(&mut self.steps, &mut self.step_capacity, || step)
    }

    fn value<M: Materializer>(&mut self, meter: &M, formula: Formula) -> Result<(), M::Error> {
        meter.work(1)?;
        meter.push(&mut self.values, &mut self.value_capacity, formula)
    }

    fn expand<M: Materializer>(
        &mut self,
        formula: &Formula,
        args: &'a [Ty],
        meter: &M,
    ) -> Result<(), M::Error> {
        meter.work(1)?;
        let mut selected = Vec::new();
        let mut capacity = 0;
        for index in &formula.params {
            meter.work(2)?;
            if let Some(ty) = args.get(*index as usize) {
                meter.frame(&mut selected, &mut capacity, || ty)?;
            }
        }
        self.step(
            meter,
            Step::Merge {
                count: selected.len(),
                direct: formula.always,
            },
        )?;
        meter.work(1)?;
        meter.work(selected.len())?;
        for ty in selected.into_iter().rev() {
            self.step(meter, Step::Visit(ty))?;
        }
        if formula.always {
            self.value(meter, Formula::new(true, meter)?)?;
        }
        Ok(())
    }
}

impl World {
    pub(crate) fn refresh_resource_shapes_in(
        &mut self,
        budget: &dyn Budget,
    ) -> Result<(), CompilerError> {
        self.refresh_resource_shapes_with(&Controlled(budget))
    }

    pub(super) fn refresh_resource_shapes_with<M: Materializer>(
        &mut self,
        meter: &M,
    ) -> Result<(), M::Error> {
        let next = ResourceShapes::solve(self, meter)?;
        self.resource_shapes.prepare_drop(meter)?;
        meter.work(1)?;
        meter.poll()?;
        self.resource_shapes = next;
        let mut owners = HashSet::new();
        let mut capacity = 0;
        for (module, opaque) in self
            .structs
            .iter()
            .map(|info| (info.module, info.is_opaque))
            .chain(self.enums.iter().map(|info| (info.module, info.is_opaque)))
        {
            meter.work(1)?;
            if opaque {
                meter.grow_set(&mut owners, &mut capacity, 1)?;
                owners.insert(module);
            }
        }
        meter.poll()?;
        self.trait_tables.settle(owners);
        Ok(())
    }

    /// Whether a nominal resource may occur anywhere in this type.
    pub fn holds_resource(&self, ty: &Ty) -> bool {
        self.holds_resource_with_bounds(ty, &[])
    }

    pub(crate) fn holds_resource_in(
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

    pub(crate) fn holds_resource_with_bounds_in(
        &self,
        budget: &dyn Budget,
        ty: &Ty,
        bounds: &[TraitSet],
    ) -> Result<bool, CompilerError> {
        self.holds_resource_with(ty, bounds, &Controlled(budget))
    }

    fn holds_resource_with<M: Materializer>(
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
                    copy = bounds.contains_with(&Trait::Copy, meter)?;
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

    pub fn cleanup_params(&self, ty: &Ty) -> BTreeSet<u32> {
        ordinary(self.cleanup_params_with(ty, &Ordinary))
            .into_iter()
            .collect()
    }

    pub(crate) fn cleanup_params_in(
        &self,
        budget: &dyn Budget,
        ty: &Ty,
    ) -> Result<Vec<u32>, CompilerError> {
        self.cleanup_params_with(ty, &Controlled(budget))
    }

    fn cleanup_params_with<M: Materializer>(
        &self,
        ty: &Ty,
        meter: &M,
    ) -> Result<Vec<u32>, M::Error> {
        let formula = self.resource_shapes.of(self, ty, meter)?;
        meter.work(1)?;
        meter.poll()?;
        Ok(formula.params)
    }
}

#[cfg(test)]
mod tests;
