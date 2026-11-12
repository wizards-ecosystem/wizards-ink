use crate::check::types::materialize::{Materializer, Producer};
use crate::check::types::{ModuleId, Ty};
use crate::check::world::{
    CHILD, DELEGATED, EnumInfo, FILE, LISTENER, PIPE, SECRET, SOCKET, StructInfo, World,
};

use super::formula::Formula;
use super::{Trait, TraitSet};

pub(super) struct Table {
    pub(super) wanted: Trait,
    pub(super) from: ModuleId,
    structs: Vec<Formula>,
    enums: Vec<Formula>,
}

impl Table {
    pub(super) fn solve<M: Producer>(
        world: &World,
        wanted: Trait,
        from: ModuleId,
        meter: &M,
    ) -> Result<Self, M::Error> {
        meter.work(1)?;
        meter.nodes(1)?;
        meter.prepay_retirement(5)?;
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
                let next = table.struct_formula(
                    index,
                    &world.structs[index],
                    index == world.fault.0 as usize,
                    meter,
                )?;
                changed |= replace(&mut table.structs[index], next, meter)?;
            }
            for index in 0..table.enums.len() {
                meter.work(1)?;
                let next = table.enum_formula(&world.enums[index], meter)?;
                changed |= replace(&mut table.enums[index], next, meter)?;
            }
            meter.poll()?;
            if !changed {
                return Ok(table);
            }
        }
    }

    pub(super) fn holds<M: Producer>(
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

    pub(super) fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(4)?;
        for formula in &self.structs {
            formula.prepare_drop(meter)?;
        }
        meter.work(1)?;
        for formula in &self.enums {
            formula.prepare_drop(meter)?;
        }
        meter.poll()
    }

    fn struct_formula<M: Producer>(
        &self,
        index: usize,
        info: &StructInfo,
        is_fault: bool,
        meter: &M,
    ) -> Result<Formula, M::Error> {
        if is_fault && self.wanted == Trait::Transfer {
            return Formula::new(false, meter);
        }
        if info.opaque && info.module != self.from {
            let (file, delegated) = (FILE.0 as usize, DELEGATED.0 as usize);
            if (self.wanted == Trait::Transfer
                && [PIPE, CHILD, LISTENER, SOCKET]
                    .iter()
                    .any(|resource| index == resource.0 as usize))
                || (index == SECRET.0 as usize
                    && matches!(self.wanted, Trait::Transfer | Trait::Show))
            {
                return Formula::new(false, meter);
            }
            if self.wanted == Trait::Transfer && (index == file || index == delegated) {
                return Formula::new(false, meter);
            }
            if self.wanted == Trait::Copy && index == delegated {
                return Formula::new(true, meter);
            }
            if self.wanted == Trait::Copy && !info.resource {
                return every_param(info.generics, meter);
            }
            return Formula::new(true, meter);
        }
        if info.task_bound && self.wanted == Trait::Transfer {
            return Formula::new(true, meter);
        }
        if info.resource && self.wanted != Trait::Transfer {
            return Formula::new(true, meter);
        }
        let mut next = Formula::new(false, meter)?;
        for (_, ty) in &info.fields {
            meter.work(1)?;
            next = next.and(self.of(ty, meter)?, meter)?;
        }
        Ok(next)
    }

    fn enum_formula<M: Producer>(&self, info: &EnumInfo, meter: &M) -> Result<Formula, M::Error> {
        if info.opaque && info.module != self.from {
            if self.wanted == Trait::Copy {
                return every_param(info.generics, meter);
            }
            return Formula::new(true, meter);
        }
        let mut next = Formula::new(false, meter)?;
        for (_, payload) in &info.variants {
            meter.work(1)?;
            for ty in payload {
                meter.work(1)?;
                next = next.and(self.of(ty, meter)?, meter)?;
            }
        }
        Ok(next)
    }

    fn of<M: Producer>(&self, ty: &Ty, meter: &M) -> Result<Formula, M::Error> {
        meter.work(1)?;
        meter.nodes(1)?;
        meter.prepay_retirement(5)?;
        let mut walk = Walk {
            steps: Vec::new(),
            step_capacity: 0,
            values: Vec::new(),
            value_capacity: 0,
        };
        walk.step(Step::Visit(ty), meter)?;
        while !walk.steps.is_empty() {
            meter.work(3)?;
            let step = walk.steps.pop().expect("a pending trait step");
            meter.work(step.retirement_work())?;
            match step {
                Step::Merge(count) => walk.merge(count, meter)?,
                Step::Visit(ty) => self.visit(ty, &mut walk, meter)?,
            }
        }
        meter.work(5)?;
        meter.poll()?;
        let formula = walk.values.pop().expect("a complete trait formula");
        walk.prepare_drop(meter)?;
        Ok(formula)
    }

    fn visit<'ty, M: Producer>(
        &self,
        ty: &'ty Ty,
        walk: &mut Walk<'ty>,
        meter: &M,
    ) -> Result<(), M::Error> {
        meter.work(1)?;
        match ty {
            Ty::Error
            | Ty::Never
            | Ty::Var(_)
            | Ty::Int
            | Ty::Bool
            | Ty::Str
            | Ty::Bytes
            | Ty::Fixed(_) => {
                walk.value(Formula::new(false, meter)?, meter)?;
            }
            Ty::Float => {
                walk.value(Formula::new(self.wanted == Trait::Hash, meter)?, meter)?;
            }
            // IEEE comparison is not an equivalence or a total order ([ADR-0134]).
            Ty::Raw(_) => {
                let lacks = matches!(self.wanted, Trait::Eq | Trait::Ord | Trait::Hash);
                walk.value(Formula::new(lacks, meter)?, meter)?;
            }
            Ty::Task(inner) if self.wanted == Trait::Copy => {
                walk.step(Step::Visit(inner), meter)?;
            }
            Ty::Fn(..) | Ty::Task(_) | Ty::Chan(_) => {
                walk.value(Formula::new(self.wanted != Trait::Copy, meter)?, meter)?;
            }
            Ty::Map(_, _) | Ty::Set(_) if self.wanted == Trait::Ord => {
                walk.value(Formula::new(true, meter)?, meter)?;
            }
            Ty::Map(key, value) => {
                walk.step(Step::Merge(2), meter)?;
                walk.step(Step::Visit(value), meter)?;
                walk.step(Step::Visit(key), meter)?;
            }
            Ty::Heap(_) if matches!(self.wanted, Trait::Ord | Trait::Hash) => {
                walk.value(Formula::new(true, meter)?, meter)?;
            }
            Ty::Set(inner) | Ty::List(inner) | Ty::Deque(inner) | Ty::Heap(inner) => {
                walk.step(Step::Visit(inner), meter)?;
            }
            Ty::Tuple(parts) => {
                walk.step(Step::Merge(parts.len()), meter)?;
                for part in parts.iter().rev() {
                    meter.work(1)?;
                    walk.step(Step::Visit(part), meter)?;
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
        Ok(())
    }
}

enum Step<'ty> {
    Visit(&'ty Ty),
    Merge(usize),
}

impl Step<'_> {
    fn retirement_work(&self) -> usize {
        match self {
            Self::Visit(_) => 1,
            Self::Merge(_) => 2,
        }
    }
}

struct Walk<'steps> {
    steps: Vec<Step<'steps>>,
    step_capacity: u64,
    values: Vec<Formula>,
    value_capacity: u64,
}

impl<'steps> Walk<'steps> {
    fn step<M: Producer>(&mut self, step: Step<'steps>, meter: &M) -> Result<(), M::Error> {
        meter.work(1)?;
        meter.prepay_retirement(step.retirement_work())?;
        meter.nodes(1)?;
        meter.grow(&mut self.steps, &mut self.step_capacity, 1)?;
        self.steps.push(step);
        Ok(())
    }

    fn value<M: Producer>(&mut self, value: Formula, meter: &M) -> Result<(), M::Error> {
        meter.work(1)?;
        meter.grow(&mut self.values, &mut self.value_capacity, 1)?;
        self.values.push(value);
        Ok(())
    }

    fn merge<M: Producer>(&mut self, count: usize, meter: &M) -> Result<(), M::Error> {
        meter.work(1)?;
        let start = self.values.len() - count;
        let mut merged = Formula::new(false, meter)?;
        meter.work(2)?;
        let mut tail = self.values.drain(start..);
        while tail.len() != 0 {
            meter.work(1)?;
            merged = merged.and(tail.next().expect("a trait formula"), meter)?;
        }
        drop(tail);
        self.value(merged, meter)
    }

    fn expand<M: Producer>(
        &mut self,
        formula: &Formula,
        args: &'steps [Ty],
        meter: &M,
    ) -> Result<(), M::Error> {
        meter.work(1)?;
        if formula.never {
            return self.value(Formula::new(true, meter)?, meter);
        }
        let mut selected = 0;
        for index in &formula.params.items {
            meter.work(2)?;
            if args.get(*index as usize).is_some() {
                selected += 1;
            }
        }
        self.step(Step::Merge(selected), meter)?;
        meter.work(2)?;
        for index in formula.params.items.iter().rev() {
            meter.work(2)?;
            if let Some(ty) = args.get(*index as usize) {
                self.step(Step::Visit(ty), meter)?;
            }
        }
        Ok(())
    }

    fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(4)?;
        for step in &self.steps {
            meter.work(step.retirement_work())?;
        }
        meter.work(1)?;
        for formula in &self.values {
            formula.prepare_drop(meter)?;
        }
        meter.poll()
    }
}

fn replace<M: Producer>(slot: &mut Formula, next: Formula, meter: &M) -> Result<bool, M::Error> {
    let changed = !slot.equal(&next, meter)?;
    slot.prepare_drop(meter)?;
    meter.work(1)?;
    *slot = next;
    Ok(changed)
}

/// What an opaque type shows outside its module: copyable exactly when its arguments are.
fn every_param<M: Producer>(generics: u32, meter: &M) -> Result<Formula, M::Error> {
    let mut formula = Formula::new(false, meter)?;
    for index in 0..generics {
        formula = formula.and(Formula::param(index, meter)?, meter)?;
    }
    Ok(formula)
}
