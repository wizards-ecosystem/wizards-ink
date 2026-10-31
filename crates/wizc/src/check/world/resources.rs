mod formula;

use std::collections::BTreeSet;

use crate::check::infer::TableStorage;
use crate::check::traits::{self, Trait, TraitSet};
use crate::check::types::materialize::{Controlled, Materializer, Ordinary, Producer, ordinary};
use crate::check::types::{ModuleId, StructId, Ty};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;
use crate::diagnostics::{Applicability, Diagnostic};

use super::policy::{Policy, with_diagnostic_batch};
use super::{STD_MODULES, World, bootstrap};
use formula::Formula;

pub(super) struct PreparedTraitTableUnsettle(Option<traits::TableCache>);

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
                    meter.poll()?;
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
                    meter.poll()?;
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

    fn of<M: Producer>(&self, world: &World, ty: &Ty, meter: &M) -> Result<Formula, M::Error> {
        meter.work(1)?;
        meter.nodes(1)?;
        meter.prepay_retirement(3)?;
        let mut walk = Walk::default();
        meter.poll()?;
        walk.step(meter, || Step::Visit(ty))?;
        while !walk.steps.is_empty() {
            meter.work(2)?;
            meter.poll()?;
            let step = walk.steps.pop().expect("a pending resource step");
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
                    Ty::Task(inner) => {
                        walk.step(meter, || Step::Visit(inner))?;
                    }
                    Ty::Param(index) => {
                        walk.value(meter, Formula::param(*index, meter)?)?;
                    }
                    Ty::List(inner) | Ty::Set(inner) | Ty::Deque(inner) | Ty::Heap(inner) => {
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
    pub(super) fn prepare_unsettle_trait_tables_with<M: Producer>(
        &mut self,
        meter: &M,
    ) -> Result<PreparedTraitTableUnsettle, M::Error> {
        if !self.trait_tables.is_settled() {
            meter.poll()?;
            return Ok(PreparedTraitTableUnsettle(None));
        }
        let trait_tables = traits::TableCache::unsettled(meter)?;
        self.trait_tables.prepare_drop(meter)?;
        meter.poll()?;
        Ok(PreparedTraitTableUnsettle(Some(trait_tables)))
    }

    pub(super) fn commit_unsettle_trait_tables(&mut self, prepared: PreparedTraitTableUnsettle) {
        if let Some(trait_tables) = prepared.0 {
            self.trait_tables = trait_tables;
        }
    }

    pub(crate) fn refresh_resource_shapes_in(
        &mut self,
        budget: &dyn Budget,
    ) -> Result<(), CompilerError> {
        self.refresh_resource_shapes_with(&Controlled(budget))
    }

    pub(super) fn refresh_resource_shapes_with<M: Producer>(
        &mut self,
        meter: &M,
    ) -> Result<(), M::Error> {
        let next = ResourceShapes::solve(self, meter)?;
        let mut owners = traits::OpaqueOwners::new(meter)?;
        for (module, opaque) in self
            .structs
            .iter()
            .map(|info| (info.module, info.is_opaque))
            .chain(self.enums.iter().map(|info| (info.module, info.is_opaque)))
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

    fn cleanup_params_with<M: Producer>(&self, ty: &Ty, meter: &M) -> Result<Vec<u32>, M::Error> {
        let formula = self.resource_shapes.of(self, ty, meter)?;
        meter.work(1)?;
        meter.poll()?;
        formula.into_params(meter)
    }
}

impl World {
    /// Lowers signatures (pass 3): field types, variant payloads, fn params and returns.
    /// Every resource needs a `close(r: T)` in the module that declares it:
    /// it is what a `return`, a failing `try`, or a `break` abandons the value
    /// to, and there is no sensible default for a thing the world holds once.
    ///
    /// One name is one function per module, so `close` also means one resource
    /// per module. That is a real restriction, and the diagnostic says so
    /// rather than suggesting a definition the language would reject.
    pub fn resolve_resource_cleanups(&mut self, diagnostics: &mut [Vec<Diagnostic>]) {
        for (slot, diagnostics) in diagnostics.iter_mut().enumerate() {
            let module_id = ModuleId((slot + STD_MODULES) as u32);
            ordinary(self.resolve_resource_cleanups_with(&Ordinary, module_id, diagnostics, &()));
        }
    }

    pub(crate) fn resolve_resource_cleanups_in(
        &mut self,
        budget: &dyn Budget,
        module_id: ModuleId,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &TableStorage,
    ) -> Result<(), CompilerError> {
        self.resolve_resource_cleanups_with(&Controlled(budget), module_id, diagnostics, storage)
    }

    fn resolve_resource_cleanups_with<M: Policy>(
        &mut self,
        meter: &M,
        module_id: ModuleId,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &M::Diagnostics,
    ) -> Result<(), M::Error> {
        let assignments = with_diagnostic_batch(meter, diagnostics, storage, |staged| {
            let mut assignments = bootstrap::materialize::vector(meter)?;
            let mut assignment_capacity = 0;
            for (index, info) in self.structs.iter().enumerate() {
                meter.work(1)?;
                if !info.is_resource || info.module != module_id {
                    continue;
                }
                let id = StructId(index as u32);
                meter.work(6)?;
                let candidates = self
                    .module(module_id)
                    .values
                    .get("close")
                    .map(|def| def.fns())
                    .unwrap_or_default();
                let mut named = None;
                for &fn_id in candidates {
                    meter.work(1)?;
                    let close = self.fn_info(fn_id);
                    if close.params.len() == 1
                        && !close.params[0].inout
                        && !close.params[0].read
                        && matches!(close.params[0].ty, Ty::Struct(got, _) if got == id)
                    {
                        named = Some(fn_id);
                        break;
                    }
                }
                let assignment = bootstrap::materialize::record(meter, || Ok((index, named)))?;
                meter.grow(&mut assignments, &mut assignment_capacity, 1)?;
                assignments.push(assignment);
                if let Some(close) = named {
                    if !self.fn_info(close).witnesses.is_empty() {
                        meter.staged_diagnostic(
                            staged,
                            "bounded-close",
                            self.fn_info(close).span,
                            format_args!(
                                "this `close` for `{}` has an interface bound, and cleanup runs it where no call chooses a conformance: a resource's `close` takes no interface bound",
                                info.name
                            ),
                        )?;
                    }
                    if info.is_pub && !self.fn_info(close).is_pub {
                        meter.staged_diagnostic_with_fixit(
                            staged,
                            "resource-close-private",
                            self.fn_info(close).span,
                            format_args!("`{}` is `pub`, so its `close` has to be too", info.name),
                            format_args!(
                                "another module can hold this resource, and needs a way to end it"
                            ),
                            Applicability::MaybeIncorrect,
                        )?;
                    }
                    continue;
                }
                if candidates.is_empty() {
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
                    )?;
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
                    )?;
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
}

#[cfg(test)]
mod tests;
