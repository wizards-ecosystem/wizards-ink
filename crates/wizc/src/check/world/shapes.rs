//! What a value of a type can hold, solved once per declaration as a formula over its type parameters.

mod formula;

use std::collections::HashMap;

use crate::check::linear::written_empty;
use crate::check::types::Ty;
use crate::check::types::materialize::{Controlled, Materializer, Producer};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use wizir::ids::{Close, EnumId, FnId, ModuleId, StructId};

use super::World;
use formula::Formula;
use wizir::prelude::{DELEGATED, holds_authority};

/// What a value is asked to hold, looking through every collection, tuple and nominal field.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::check) enum Reach {
    Resource,
    /// A capability outside `Delegated`.
    Capability,
    /// A capability, or a function value that may exercise authority or whose signature names a capability, and so may hold one or hand one over.
    Function,
    /// Any number of values, as the module sees it: another module's opaque type shows no representation.
    /// `None` is a module that owns no opaque declaration, which sees every one that way.
    Unbounded(Option<ModuleId>),
}

impl Reach {
    /// What every instance of a struct answers whatever its arguments, where it is not read through its fields.
    fn struct_leaf(self, world: &World, id: StructId) -> Option<bool> {
        let info = world.struct_info(id);
        match self {
            Self::Resource => info.resource.then_some(true),
            Self::Capability | Self::Function if id == DELEGATED => Some(false),
            Self::Capability | Self::Function => holds_authority(id).then_some(true),
            Self::Unbounded(from) => (info.opaque && Some(info.module) != from).then_some(false),
        }
    }

    fn enum_leaf(self, world: &World, id: EnumId) -> Option<bool> {
        let info = world.enum_info(id);
        match self {
            Self::Unbounded(from) => (info.opaque && Some(info.module) != from).then_some(false),
            Self::Resource | Self::Capability | Self::Function => None,
        }
    }
}

type Declaration = (bool, u32);

#[derive(Debug)]
pub(super) struct Shapes {
    reach: Reach,
    /// The resource leaves use their registered closers' cleanup parameters.
    close_params: bool,
    structs: Vec<Formula>,
    enums: Vec<Formula>,
}

impl Shapes {
    pub(super) fn empty<M: Producer>(reach: Reach, meter: &M) -> Result<Self, M::Error> {
        meter.nodes(1)?;
        meter.prepay_retirement(3)?;
        let shapes = Self {
            reach,
            close_params: false,
            structs: Vec::new(),
            enums: Vec::new(),
        };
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

    pub(super) fn solve<M: Producer>(
        world: &World,
        reach: Reach,
        meter: &M,
    ) -> Result<Self, M::Error> {
        let domain = Self::domain(world, meter)?;
        let shapes = Self::solve_over(world, reach, &domain, meter);
        meter.work(domain.len())?;
        shapes
    }

    fn domain<M: Producer>(world: &World, meter: &M) -> Result<Vec<Declaration>, M::Error> {
        let mut domain = Vec::new();
        let total = meter.add(world.structs.len(), world.enums.len())?;
        meter.grow(&mut domain, &mut 0, total)?;
        for index in 0..world.structs.len() {
            meter.work(1)?;
            domain.push((true, meter.index(index)?));
        }
        for index in 0..world.enums.len() {
            meter.work(1)?;
            domain.push((false, meter.index(index)?));
        }
        Ok(domain)
    }

    pub(super) fn struct_params(&self, id: StructId) -> &[u32] {
        &self.structs[id.0 as usize].params
    }

    pub(super) fn enum_params(&self, id: EnumId) -> &[u32] {
        &self.enums[id.0 as usize].params
    }

    /// The least fixed point over `domain`, every declaration; recursion through a declaration is unbounded, the greatest point of that question.
    fn solve_over<M: Producer>(
        world: &World,
        reach: Reach,
        domain: &[Declaration],
        meter: &M,
    ) -> Result<Self, M::Error> {
        meter.work(1)?;
        let mut shapes = Self::allocated(world, reach, meter)?;
        shapes.settle_over(world, domain, meter)?;
        if matches!(reach, Reach::Unbounded(_)) {
            for &(is_struct, index) in domain {
                meter.work(1)?;
                if shapes.leaf(world, is_struct, index).is_none() {
                    shapes.slot(is_struct, index).always = true;
                }
            }
            shapes.settle_over(world, domain, meter)?;
        }
        Ok(shapes)
    }

    fn allocated<M: Producer>(world: &World, reach: Reach, meter: &M) -> Result<Self, M::Error> {
        let mut shapes = Self::empty(reach, meter)?;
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
        Ok(shapes)
    }

    fn settle_over<M: Producer>(
        &mut self,
        world: &World,
        domain: &[Declaration],
        meter: &M,
    ) -> Result<(), M::Error> {
        let readers = self.readers(world, domain, meter)?;
        let mut work = Work::new(domain.len(), meter)?;
        work.all(meter)?;
        self.settle_pending(world, domain, &readers, &mut work, meter)
    }

    fn readers<M: Producer>(
        &self,
        world: &World,
        domain: &[Declaration],
        meter: &M,
    ) -> Result<Vec<Vec<usize>>, M::Error> {
        let structs = world.structs.len();
        let position = |is_struct: bool, index: u32| {
            if is_struct {
                index as usize
            } else {
                structs + index as usize
            }
        };
        let mut readers: Vec<Vec<usize>> = Vec::new();
        meter.grow(&mut readers, &mut 0, domain.len())?;
        for _ in domain {
            meter.work(1)?;
            meter.nodes(1)?;
            meter.prepay_retirement(1)?;
            readers.push(Vec::new());
        }
        for (at, &(is_struct, index)) in domain.iter().enumerate() {
            meter.work(1)?;
            if self.fixed_resource(world, is_struct, index) {
                continue;
            }
            let mut pending: Vec<&Ty> = if is_struct {
                world.structs[index as usize]
                    .fields
                    .iter()
                    .map(|(_, ty)| ty)
                    .collect()
            } else {
                world.enums[index as usize]
                    .variants
                    .iter()
                    .flat_map(|(_, payload)| payload)
                    .collect()
            };
            while let Some(ty) = pending.pop() {
                meter.work(1)?;
                if self.close_params && matches!(ty, Ty::Fn(..) | Ty::Chan(_)) {
                    continue;
                }
                let named = match ty {
                    Ty::Struct(id, _) => Some(position(true, id.0)),
                    Ty::Enum(id, _) => Some(position(false, id.0)),
                    _ => None,
                };
                if let Some(reader) = named.and_then(|named| readers.get_mut(named)) {
                    meter.nodes(1)?;
                    meter.prepay_retirement(1)?;
                    reader.push(at);
                }
                pending.extend(ty.children());
            }
        }
        Ok(readers)
    }

    fn settle_pending<M: Producer>(
        &mut self,
        world: &World,
        domain: &[Declaration],
        readers: &[Vec<usize>],
        work: &mut Work,
        meter: &M,
    ) -> Result<(), M::Error> {
        while let Some(at) = work.pop(meter)? {
            let (is_struct, index) = domain[at];
            if self.fixed_resource(world, is_struct, index) {
                continue;
            }
            let next = self.declared(world, is_struct, index, meter)?;
            if settle(self.slot(is_struct, index), next, meter)? {
                for &reader in &readers[at] {
                    work.wake(reader, meter)?;
                }
            }
        }
        meter.poll()
    }

    fn fixed_resource(&self, world: &World, is_struct: bool, index: u32) -> bool {
        self.close_params && is_struct && world.structs[index as usize].resource
    }

    fn leaf(&self, world: &World, is_struct: bool, index: u32) -> Option<bool> {
        if is_struct {
            self.reach.struct_leaf(world, StructId(index))
        } else {
            self.reach.enum_leaf(world, EnumId(index))
        }
    }

    fn slot(&mut self, is_struct: bool, index: u32) -> &mut Formula {
        if is_struct {
            &mut self.structs[index as usize]
        } else {
            &mut self.enums[index as usize]
        }
    }

    fn declared<M: Producer>(
        &self,
        world: &World,
        is_struct: bool,
        index: u32,
        meter: &M,
    ) -> Result<Formula, M::Error> {
        if let Some(always) = self.leaf(world, is_struct, index) {
            return Formula::new(always, meter);
        }
        let mut next = Formula::new(false, meter)?;
        if is_struct {
            for (_, ty) in &world.structs[index as usize].fields {
                meter.work(1)?;
                next.union(self.of(world, ty, meter)?, meter)?;
            }
        } else {
            for (_, payload) in &world.enums[index as usize].variants {
                meter.work(1)?;
                for ty in payload {
                    meter.work(1)?;
                    next.union(self.of(world, ty, meter)?, meter)?;
                }
            }
        }
        Ok(next)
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
                    assert!(count <= walk.values.len(), "complete shape operands");
                    let mut merged = Formula::new(false, meter)?;
                    meter.work(1)?;
                    for _ in 0..count {
                        meter.work(1)?;
                        meter.poll()?;
                        let formula = walk.values.pop().expect("a completed shape formula");
                        merged.union(formula, meter)?;
                    }
                    walk.value(meter, merged)?;
                }
                Step::Visit(ty) => self.visit(world, ty, &mut walk, meter)?,
            }
        }
        meter.work(3)?;
        meter.poll()?;
        assert_eq!(walk.values.len(), 1, "one formula per shape walk");
        let formula = walk.values.pop().expect("a complete shape formula");
        walk.prepare_drop(meter)?;
        Ok(formula)
    }

    fn visit<'ty, M: Producer>(
        &self,
        world: &World,
        ty: &'ty Ty,
        walk: &mut Walk<'ty>,
        meter: &M,
    ) -> Result<(), M::Error> {
        let unbounded = matches!(self.reach, Reach::Unbounded(_));
        match ty {
            Ty::Bytes => walk.value(meter, Formula::new(unbounded, meter)?),
            Ty::List(_) | Ty::Set(_) | Ty::Deque(_) | Ty::Heap(_) | Ty::Map(..) if unbounded => {
                walk.value(meter, Formula::new(true, meter)?)
            }
            Ty::Fn(params, result, row) if self.reach == Reach::Function => {
                if !written_empty(row) {
                    return walk.value(meter, Formula::new(true, meter)?);
                }
                walk.step(meter, || Step::Merge {
                    count: params.len() + 1,
                    direct: false,
                })?;
                walk.step(meter, || Step::Visit(result))?;
                for param in params.iter().rev() {
                    walk.step(meter, || Step::Visit(param))?;
                }
                Ok(())
            }
            Ty::Task(inner) if self.reach == Reach::Resource => {
                walk.step(meter, || Step::Visit(inner))
            }
            Ty::Error
            | Ty::Never
            | Ty::Int
            | Ty::Float
            | Ty::Fixed(_)
            | Ty::Raw(_)
            | Ty::Bool
            | Ty::Str
            | Ty::Var(_)
            | Ty::Chan(_)
            | Ty::Fn(..)
            | Ty::Task(_) => walk.value(meter, Formula::new(false, meter)?),
            Ty::Param(index) => walk.value(meter, Formula::param(*index, meter)?),
            Ty::List(inner) | Ty::Set(inner) | Ty::Deque(inner) | Ty::Heap(inner) => {
                walk.step(meter, || Step::Visit(inner))
            }
            Ty::Map(key, item) => {
                walk.step(meter, || Step::Merge {
                    count: 2,
                    direct: false,
                })?;
                walk.step(meter, || Step::Visit(item))?;
                walk.step(meter, || Step::Visit(key))
            }
            Ty::Tuple(parts) => {
                walk.step(meter, || Step::Merge {
                    count: parts.len(),
                    direct: false,
                })?;
                for part in parts.iter().rev() {
                    walk.step(meter, || Step::Visit(part))?;
                }
                Ok(())
            }
            Ty::Struct(id, args) if self.close_params => {
                walk.expand(&self.structs[id.0 as usize], args, meter)
            }
            Ty::Struct(id, args) => match self.reach.struct_leaf(world, *id) {
                Some(always) => walk.value(meter, Formula::new(always, meter)?),
                None => walk.expand(&self.structs[id.0 as usize], args, meter),
            },
            Ty::Enum(id, args) => match self.reach.enum_leaf(world, *id) {
                Some(always) => walk.value(meter, Formula::new(always, meter)?),
                None => walk.expand(&self.enums[id.0 as usize], args, meter),
            },
        }
    }
}

struct Work {
    pending: Vec<usize>,
    queued: Vec<bool>,
}

impl Work {
    fn new<M: Producer>(count: usize, meter: &M) -> Result<Self, M::Error> {
        meter.nodes(1)?;
        meter.prepay_retirement(3)?;
        let mut pending = Vec::new();
        meter.grow(&mut pending, &mut 0, count)?;
        let mut queued = Vec::new();
        meter.grow(&mut queued, &mut 0, count)?;
        meter.work(count)?;
        queued.resize(count, false);
        Ok(Self { pending, queued })
    }

    fn all<M: Producer>(&mut self, meter: &M) -> Result<(), M::Error> {
        meter.work(self.queued.len())?;
        self.pending.clear();
        self.pending.extend((0..self.queued.len()).rev());
        self.queued.fill(true);
        Ok(())
    }

    fn wake<M: Producer>(&mut self, at: usize, meter: &M) -> Result<(), M::Error> {
        meter.work(1)?;
        if !self.queued[at] {
            self.queued[at] = true;
            self.pending.push(at);
        }
        Ok(())
    }

    fn pop<M: Materializer>(&mut self, meter: &M) -> Result<Option<usize>, M::Error> {
        meter.work(1)?;
        if let Some(at) = self.pending.pop() {
            self.queued[at] = false;
            Ok(Some(at))
        } else {
            Ok(None)
        }
    }
}

/// One cleanup shape table for an effects check. Only readers of a changed `close` need settling.
pub(in crate::check) struct CleanupShapes {
    shapes: Shapes,
    domain: Vec<Declaration>,
    readers: Vec<Vec<usize>>,
    work: Work,
    settled: bool,
}

impl CleanupShapes {
    pub(in crate::check) fn new_in(
        world: &World,
        budget: &dyn Budget,
    ) -> Result<Self, CompilerError> {
        let meter = &Controlled(budget);
        let domain = Shapes::domain(world, meter)?;
        let mut shapes = Shapes::allocated(world, Reach::Resource, meter)?;
        shapes.close_params = true;
        let readers = shapes.readers(world, &domain, meter)?;
        let work = Work::new(domain.len(), meter)?;
        meter.nodes(1)?;
        meter.prepay_retirement(5)?;
        Ok(Self {
            shapes,
            domain,
            readers,
            work,
            settled: false,
        })
    }

    pub(in crate::check) fn reset_in<'effects>(
        &mut self,
        world: &World,
        budget: &dyn Budget,
        demands: impl Fn(FnId) -> &'effects [u32],
    ) -> Result<(), CompilerError> {
        let meter = &Controlled(budget);
        for (index, info) in world.structs.iter().enumerate() {
            meter.work(1)?;
            if info.resource {
                let next = resource_formula(world, info.close, &demands, meter)?;
                if settle(&mut self.shapes.structs[index], next, meter)? && self.settled {
                    for &reader in &self.readers[index] {
                        self.work.wake(reader, meter)?;
                    }
                }
            }
        }
        if self.settled {
            self.clear_readers(meter)?;
        } else {
            self.work.all(meter)?;
        }
        self.settle_pending(world, meter)?;
        self.settled = true;
        Ok(())
    }

    /// Effect iteration unions summaries. Restarting an SCC can also clear a seeded summary.
    pub(in crate::check) fn update_in(
        &mut self,
        world: &World,
        budget: &dyn Budget,
        close: FnId,
        demanded: &[u32],
    ) -> Result<(), CompilerError> {
        let meter = &Controlled(budget);
        if !world.is_own_close(close) {
            return Ok(());
        }
        let Ty::Struct(resource, _) = &world.fn_info(close).params[0].ty else {
            return Err(budget.stop_error(CompilerError::Invalidated));
        };
        let at = resource.0 as usize;
        let next = resource_formula(world, Some(Close::Fn(close)), |_| demanded, meter)?;
        if !settle(&mut self.shapes.structs[at], next, meter)? {
            return Ok(());
        }
        for &reader in &self.readers[at] {
            self.work.wake(reader, meter)?;
        }
        if demanded.is_empty() {
            self.clear_readers(meter)?;
        }
        self.settle_pending(world, meter)
    }

    // Clear affected cycles before re-solving after a seed is withdrawn.
    fn clear_readers<M: Producer>(&mut self, meter: &M) -> Result<(), M::Error> {
        let mut next = 0;
        while let Some(&at) = self.work.pending.get(next) {
            meter.work(1)?;
            let (is_struct, index) = self.domain[at];
            settle(
                self.shapes.slot(is_struct, index),
                Formula::new(false, meter)?,
                meter,
            )?;
            for &reader in &self.readers[at] {
                self.work.wake(reader, meter)?;
            }
            next += 1;
        }
        Ok(())
    }

    fn settle_pending<M: Producer>(&mut self, world: &World, meter: &M) -> Result<(), M::Error> {
        self.shapes
            .settle_pending(world, &self.domain, &self.readers, &mut self.work, meter)
    }

    pub(in crate::check) fn for_type_in(
        &self,
        world: &World,
        budget: &dyn Budget,
        ty: &Ty,
    ) -> Result<(Vec<u32>, Vec<Close>), CompilerError> {
        world.cleanup_reaches_in(budget, ty, &self.shapes)
    }

    pub(in crate::check) fn prepare_drop_in(
        &self,
        budget: &dyn Budget,
    ) -> Result<(), CompilerError> {
        let meter = &Controlled(budget);
        self.shapes.prepare_drop(meter)?;
        meter.work(self.domain.len())?;
        meter.work(self.work.queued.len())?;
        meter.work(self.work.pending.len())?;
        for readers in &self.readers {
            meter.work(1)?;
            meter.work(readers.len())?;
        }
        meter.poll()
    }
}

fn resource_formula<'effects, M: Producer>(
    world: &World,
    close: Option<Close>,
    demands: impl Fn(FnId) -> &'effects [u32],
    meter: &M,
) -> Result<Formula, M::Error> {
    let mut shape = Formula::new(true, meter)?;
    let (signature, demanded, sorted) = match close {
        Some(Close::Fn(id)) => (
            world.fn_info(id).params.first().map(|param| &param.ty),
            demands(id),
            true,
        ),
        Some(Close::Builtin(id)) => {
            let close = world.builtin(id);
            (close.params.first(), close.cleanup.as_slice(), false)
        }
        None => return Ok(shape),
    };
    let Some(Ty::Struct(_, args)) = signature else {
        return Ok(shape);
    };
    let Some(log) = demanded.len().checked_ilog2() else {
        return Ok(shape);
    };
    let search_work = if sorted {
        log as usize + 2
    } else {
        demanded.len()
    };
    for (position, arg) in args.iter().enumerate() {
        meter.work(search_work)?;
        let Ty::Param(param) = arg else {
            continue;
        };
        let forwards = if sorted {
            demanded.binary_search(param).is_ok()
        } else {
            demanded.contains(param)
        };
        if forwards {
            shape.insert(meter.index(position)?, meter)?;
        }
    }
    Ok(shape)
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

impl World {
    /// Whether a value of `ty` holds what `reach` asks, where `free` says whether a type parameter the type leaves open may.
    pub(in crate::check) fn reaches_in(
        &self,
        budget: &dyn Budget,
        reach: Reach,
        ty: &Ty,
        free: impl FnMut(u32) -> Result<bool, CompilerError>,
    ) -> Result<bool, CompilerError> {
        self.reaches_with(reach, ty, &Controlled(budget), free)
    }

    pub(super) fn reaches_with<M: Producer>(
        &self,
        reach: Reach,
        ty: &Ty,
        meter: &M,
        mut free: impl FnMut(u32) -> Result<bool, M::Error>,
    ) -> Result<bool, M::Error> {
        let formula = self.shape_of(reach, ty, meter)?;
        meter.work(1)?;
        let mut holds = formula.always;
        if !holds {
            for index in &formula.params {
                meter.work(1)?;
                if free(*index)? {
                    holds = true;
                    break;
                }
            }
        }
        formula.prepare_drop(meter)?;
        meter.poll()?;
        Ok(holds)
    }

    /// The type parameters a value of `ty` may hold a resource through.
    pub(super) fn resource_params_with<M: Producer>(
        &self,
        ty: &Ty,
        meter: &M,
    ) -> Result<Vec<u32>, M::Error> {
        let formula = self.shape_of(Reach::Resource, ty, meter)?;
        meter.work(1)?;
        meter.poll()?;
        formula.into_params(meter)
    }

    fn shape_of<M: Producer>(&self, reach: Reach, ty: &Ty, meter: &M) -> Result<Formula, M::Error> {
        let solved = match reach {
            Reach::Resource => &self.resource_shapes,
            Reach::Capability => &self.capability_shapes,
            Reach::Function => &self.function_shapes,
            Reach::Unbounded(from) => self.unbounded_shapes.of(from),
        };
        solved.of(self, ty, meter)
    }
}

/// The unbounded reach as each module sees it, solved with the other reaches: it depends on the module only
/// through the opaque declarations the module owns, so every module that owns none shares one.
#[derive(Debug)]
pub(super) struct UnboundedShapes {
    shared: Shapes,
    owned: HashMap<ModuleId, Shapes>,
}

impl UnboundedShapes {
    pub(super) fn empty<M: Producer>(meter: &M) -> Result<Self, M::Error> {
        Ok(Self {
            shared: Shapes::empty(Reach::Unbounded(None), meter)?,
            owned: HashMap::new(),
        })
    }

    pub(super) fn solve<M: Producer>(world: &World, meter: &M) -> Result<Self, M::Error> {
        let mut owned = HashMap::new();
        let mut capacity = 0;
        let opaque = world
            .structs
            .iter()
            .map(|info| (info.module, info.opaque))
            .chain(world.enums.iter().map(|info| (info.module, info.opaque)));
        for (module, opaque) in opaque {
            meter.work(1)?;
            if opaque && !owned.contains_key(&module) {
                let shapes = Shapes::solve(world, Reach::Unbounded(Some(module)), meter)?;
                meter.grow_map(&mut owned, &mut capacity, 1)?;
                meter.prepay_retirement(1)?;
                owned.insert(module, shapes);
            }
        }
        let shared = Shapes::solve(world, Reach::Unbounded(None), meter)?;
        meter.poll()?;
        Ok(Self { shared, owned })
    }

    pub(super) fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(2)?;
        meter.work(self.owned.len())?;
        self.shared.prepare_drop(meter)?;
        for shapes in self.owned.values() {
            shapes.prepare_drop(meter)?;
        }
        meter.poll()
    }

    fn of(&self, from: Option<ModuleId>) -> &Shapes {
        from.and_then(|module| self.owned.get(&module))
            .unwrap_or(&self.shared)
    }
}
