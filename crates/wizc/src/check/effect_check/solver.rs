use super::summary::OrderedSet;
use super::walker::{Outcome, Position, Walker};
use super::{EffectAnalysis, FnEffects, SlotEffects, module_ast, tables_mut, tables_of, verify};
use crate::ast;
use crate::check::ModuleTables;
use crate::check::infer::TableStorage;
use crate::check::transaction::retire::{Retirement, add};
use crate::check::types::{FnId, ModuleId};
use crate::check::world::{self, World};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{Budget, reserve_vec};
use crate::diagnostics::Diagnostic;

#[cfg(test)]
mod tests;

pub(crate) fn check(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
    report: bool,
) -> Result<EffectAnalysis, CompilerError> {
    validate(budget, world, modules, tables, storage)?;
    let mut analysis = new_analysis(budget, world.fns.len(), world.tests.len())?;
    let mut pending = Worklist::new(budget, world.fns.len())?;
    while let Some(index) = pending.pop(budget)? {
        budget.work(1)?;
        let info = &world.fns[index];
        let mut walker = Walker::new(
            budget,
            false,
            world,
            module_ast(modules, info.module),
            &analysis,
            tables_of(tables, info.module),
            pending.take_slots(budget, index)?,
        )?;
        walker.enter_fn(function_id(budget, index)?)?;
        walker.expr(info.body, Position::Value)?;
        let outcome = walker.finish()?;
        budget.work(2)?;
        let Outcome {
            effects,
            slots,
            slots_grew,
            calls,
            diagnostics,
            erased: _,
        } = outcome;
        for callee in calls.iter() {
            budget.work(1)?;
            let callers = pending
                .callers
                .get_mut(callee.0 as usize)
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            callers.insert_in(budget, index)?;
        }
        budget.work(1)?;
        pending.slots[index] = Some(slots);
        let grew = analysis.fns[index].absorb_in(budget, &effects)?;
        retire_effects(budget, effects)?;
        budget.work(calls.retirement_work_in(budget)?)?;
        drop(calls);
        budget.work(diagnostics.retirement_work_in(budget)?)?;
        drop(diagnostics);
        if slots_grew {
            pending.wake(budget, index)?;
        }
        if grew {
            for caller in pending.callers[index].iter() {
                budget.work(1)?;
                wake(
                    budget,
                    *caller,
                    &mut pending.queue,
                    &mut pending.queue_capacity,
                    &mut pending.queued,
                )?;
            }
        }
    }

    if !report {
        pending.finish(budget)?;
        budget.poll()?;
        return Ok(analysis);
    }

    let mut effects_erased = false;
    for (index, info) in world.fns.iter().enumerate() {
        budget.work(1)?;
        let mut walker = Walker::new(
            budget,
            true,
            world,
            module_ast(modules, info.module),
            &analysis,
            tables_of(tables, info.module),
            pending.take_slots(budget, index)?,
        )?;
        walker.enter_fn(function_id(budget, index)?)?;
        walker.expr(info.body, Position::Value)?;
        let outcome = walker.finish()?;
        effects_erased |= report_outcome(budget, outcome, info.module, tables, storage)?;
    }
    pending.finish(budget)?;

    for (index, info) in world.tests.iter().enumerate() {
        budget.work(1)?;
        let module = module_ast(modules, info.module);
        let mut carried = SlotEffects::new_in(budget)?;
        loop {
            budget.work(1)?;
            let mut walker = Walker::new(
                budget,
                false,
                world,
                module,
                &analysis,
                tables_of(tables, info.module),
                carried,
            )?;
            walker.enter_test()?;
            walker.expr(info.body, Position::Value)?;
            let outcome = walker.finish()?;
            budget.work(2)?;
            let Outcome {
                effects,
                slots,
                slots_grew,
                calls,
                diagnostics,
                erased,
            } = outcome;
            effects_erased |= erased;
            budget.work(analysis.tests[index].retirement_work_in(budget)?)?;
            budget.work(1)?;
            analysis.tests[index] = effects;
            carried = slots;
            budget.work(calls.retirement_work_in(budget)?)?;
            drop(calls);
            budget.work(diagnostics.retirement_work_in(budget)?)?;
            drop(diagnostics);
            if !slots_grew {
                break;
            }
        }
        let mut walker = Walker::new(
            budget,
            true,
            world,
            module,
            &analysis,
            tables_of(tables, info.module),
            carried,
        )?;
        walker.enter_test()?;
        walker.expr(info.body, Position::Value)?;
        effects_erased |= report_outcome(budget, walker.finish()?, info.module, tables, storage)?;
    }
    verify::clauses(budget, world, &analysis, tables, storage, effects_erased)?;
    budget.poll()?;
    Ok(analysis)
}

fn validate(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &[ModuleTables],
    storage: &[TableStorage],
) -> Result<(), CompilerError> {
    budget.work(1)?;
    let end = world::STD_MODULES
        .checked_add(modules.len())
        .ok_or_else(|| budget.overflow_error())?;
    if modules.len() != tables.len() || modules.len() != storage.len() || world.modules.len() != end
    {
        return Err(budget.stop_error(CompilerError::Invalidated));
    }
    for module in world
        .fns
        .iter()
        .map(|info| info.module)
        .chain(world.tests.iter().map(|info| info.module))
    {
        budget.work(1)?;
        let module = usize::try_from(module.0).map_err(|_| budget.overflow_error())?;
        if !(world::STD_MODULES..end).contains(&module) {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
    }
    budget.poll()
}

fn function_id(budget: &dyn Budget, index: usize) -> Result<FnId, CompilerError> {
    budget.work(1)?;
    Ok(FnId(
        u32::try_from(index).map_err(|_| budget.overflow_error())?,
    ))
}

fn new_analysis(
    budget: &dyn Budget,
    functions: usize,
    tests: usize,
) -> Result<EffectAnalysis, CompilerError> {
    budget.work(1)?;
    budget.nodes(3)?;
    let mut analysis = EffectAnalysis {
        fns: Vec::new(),
        tests: Vec::new(),
    };
    reserve_vec(budget, &mut analysis.fns, &mut 0, functions)?;
    reserve_vec(budget, &mut analysis.tests, &mut 0, tests)?;
    for _ in 0..functions {
        budget.work(1)?;
        analysis.fns.push(FnEffects::new_in(budget)?);
    }
    for _ in 0..tests {
        budget.work(1)?;
        analysis.tests.push(FnEffects::new_in(budget)?);
    }
    budget.poll()?;
    Ok(analysis)
}

struct Worklist {
    slots: Vec<Option<SlotEffects>>,
    callers: Vec<OrderedSet<usize>>,
    queue: Vec<usize>,
    queue_capacity: u64,
    queued: Vec<bool>,
}

impl Worklist {
    fn new(budget: &dyn Budget, count: usize) -> Result<Self, CompilerError> {
        budget.work(1)?;
        budget.nodes(5)?;
        let mut result = Self {
            slots: Vec::new(),
            callers: Vec::new(),
            queue: Vec::new(),
            queue_capacity: 0,
            queued: Vec::new(),
        };
        reserve_vec(budget, &mut result.slots, &mut 0, count)?;
        reserve_vec(budget, &mut result.callers, &mut 0, count)?;
        reserve_vec(budget, &mut result.queue, &mut result.queue_capacity, count)?;
        reserve_vec(budget, &mut result.queued, &mut 0, count)?;
        for index in 0..count {
            budget.work(1)?;
            result.slots.push(Some(SlotEffects::new_in(budget)?));
            result.callers.push(OrderedSet::new_in(budget)?);
            budget.work(2)?;
            budget.nodes(2)?;
            result.queue.push(index);
            result.queued.push(true);
        }
        budget.poll()?;
        Ok(result)
    }

    fn pop(&mut self, budget: &dyn Budget) -> Result<Option<usize>, CompilerError> {
        budget.work(1)?;
        let Some(&index) = self.queue.last() else {
            return Ok(None);
        };
        budget.work(3)?;
        self.queue.pop();
        self.queued[index] = false;
        Ok(Some(index))
    }

    fn take_slots(
        &mut self,
        budget: &dyn Budget,
        index: usize,
    ) -> Result<SlotEffects, CompilerError> {
        budget.work(1)?;
        self.slots[index]
            .take()
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))
    }

    fn wake(&mut self, budget: &dyn Budget, index: usize) -> Result<(), CompilerError> {
        wake(
            budget,
            index,
            &mut self.queue,
            &mut self.queue_capacity,
            &mut self.queued,
        )
    }

    fn finish(self, budget: &dyn Budget) -> Result<(), CompilerError> {
        budget.work(3)?;
        let mut work = 3;
        for slots in &self.slots {
            budget.work(1)?;
            if let Some(slots) = slots {
                work = add(budget, work, slots.retirement_work_in(budget)?)?;
            }
        }
        for callers in &self.callers {
            work = add(budget, work, callers.retirement_work_in(budget)?)?;
        }
        work = add(budget, work, self.queue.retirement_work_in(budget)?)?;
        work = add(budget, work, self.queued.retirement_work_in(budget)?)?;
        budget.work(work)?;
        drop(self);
        budget.poll()
    }
}

fn wake(
    budget: &dyn Budget,
    index: usize,
    queue: &mut Vec<usize>,
    capacity: &mut u64,
    queued: &mut [bool],
) -> Result<(), CompilerError> {
    budget.work(1)?;
    if !queued[index] {
        let required = queue
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, queue, capacity, required)?;
        budget.work(2)?;
        budget.nodes(1)?;
        queue.push(index);
        queued[index] = true;
    }
    Ok(())
}

fn retire_effects(budget: &dyn Budget, effects: FnEffects) -> Result<(), CompilerError> {
    budget.work(effects.retirement_work_in(budget)?)?;
    Ok(())
}

fn report_outcome(
    budget: &dyn Budget,
    outcome: Outcome,
    module: ModuleId,
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
) -> Result<bool, CompilerError> {
    budget.work(2)?;
    let Outcome {
        effects,
        slots,
        slots_grew: _,
        calls,
        diagnostics,
        erased,
    } = outcome;
    retire_effects(budget, effects)?;
    budget.work(slots.retirement_work_in(budget)?)?;
    drop(slots);
    budget.work(calls.retirement_work_in(budget)?)?;
    drop(calls);
    append_diagnostics(budget, diagnostics, module, tables, storage)?;
    Ok(erased)
}

fn append_diagnostics(
    budget: &dyn Budget,
    diagnostics: Vec<Diagnostic>,
    module: ModuleId,
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
) -> Result<(), CompilerError> {
    budget.work(2)?;
    for diagnostic in diagnostics {
        budget.work(1)?;
        storage[module.0 as usize - world::STD_MODULES].append_diagnostic(
            budget,
            &mut tables_mut(tables, module).diagnostics,
            diagnostic,
        )?;
    }
    budget.poll()
}
