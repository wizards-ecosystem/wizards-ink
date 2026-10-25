use super::summary::OrderedSet;
use super::walker::{Outcome, Position, Walker};
use super::{EffectAnalysis, FnEffects, SlotEffects, module_ast, tables_mut, tables_of, verify};
use crate::ast;
use crate::check::ModuleTables;
use crate::check::infer::TableStorage;
use crate::check::transaction::retire::{Retirement, Transferred};
use crate::check::types::materialize::{Controlled, Producer};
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
    check_reusing(budget, world, modules, tables, storage, report, None)
}

#[allow(clippy::too_many_arguments)]
pub(in crate::check) fn check_reusing(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
    report: bool,
    mut pass: Option<&mut crate::check::definitions::globals::EffectPass<'_>>,
) -> Result<EffectAnalysis, CompilerError> {
    use crate::check::definitions::globals::EffectReuse;
    use crate::check::linear::Definition;
    use crate::check::transaction::retire::{self, admit};
    validate(budget, world, modules, tables, storage)?;
    let count = world.fns.len();
    let mut progress = Progress::new(
        budget,
        count
            .checked_add(world.tests.len())
            .ok_or_else(|| budget.overflow_error())?,
        pass.as_ref().map(|pass| pass.counters),
    )?;
    let mut candidates = sequence::<Option<EffectReuse>>(budget, count)?;
    let mut graph = sequence::<OrderedSet<FnId>>(budget, count)?;
    let mut seed = new_analysis(budget, count, world.tests.len())?;
    for index in 0..count {
        budget.work(1)?;
        budget.nodes(1)?;
        let owner = crate::compiler_control::materialize::RetirementPermit::new(budget, 1)?;
        let candidate = if report {
            match &pass {
                Some(pass) => {
                    pass.load(budget, Definition::Function(function_id(budget, index)?))?
                }
                None => None,
            }
        } else {
            None
        };
        let mut edges = OrderedSet::<FnId>::new_in(budget)?;
        if let Some(previous) = &candidate {
            for callee in previous.result.calls.iter() {
                budget.work(1)?;
                edges.insert_in(budget, *callee)?;
            }
            replace_summary(
                budget,
                &mut seed.fns[index],
                previous.result.summary.copy_in(budget)?,
            )?;
        }
        graph.push(edges);
        candidates.push(owner.create(|| candidate).into_inner());
    }
    for index in 0..count {
        if candidates[index].is_some() {
            continue;
        }
        let mut slots = SlotEffects::new_in(budget)?;
        loop {
            let outcome = walk_function(
                budget,
                world,
                modules,
                tables,
                &seed,
                index,
                slots,
                false,
                &mut progress,
            )?;
            let grew = outcome.slots_grew;
            let Outcome {
                effects,
                slots: next_slots,
                calls,
                diagnostics,
                erased: _,
                slots_grew: _,
            } = outcome;
            for callee in calls.iter() {
                graph[index].insert_in(budget, *callee)?;
            }
            slots = next_slots;
            retire::finish(budget, effects, Ok(()))?;
            retire::finish(budget, calls, Ok(()))?;
            diagnostics.finish_in(budget, Ok(()))?;
            if !grew {
                break;
            }
        }
        retire::finish(budget, slots, Ok(()))?;
    }
    let (mut analysis, mut bodies) = loop {
        let components = components(budget, &graph, |id| id.0 as usize)?;
        let mut analysis = new_analysis(budget, count, world.tests.len())?;
        for (index, candidate) in candidates.iter().enumerate() {
            if let Some(candidate) = candidate {
                replace_summary(
                    budget,
                    &mut analysis.fns[index],
                    candidate.result.summary.copy_in(budget)?,
                )?;
            }
        }
        let mut bodies = sequence::<Option<super::BodyEffects>>(budget, count)?;
        let mut slots = sequence::<Option<SlotEffects>>(budget, count)?;
        let mut queued = sequence::<bool>(budget, count)?;
        for _ in 0..count {
            budget.nodes(3)?;
            bodies.push(admit(budget, 1, || None)?);
            slots.push(admit(budget, 1, || None)?);
            queued.push(admit(budget, 1, || false)?);
        }
        let mut graph_changed = false;
        for group in components.members.iter().rev() {
            let mut valid = true;
            for &index in group {
                budget.work(1)?;
                valid &= match &candidates[index] {
                    Some(candidate) => {
                        dependencies_match(budget, &candidate.dependencies, &analysis)?
                    }
                    None => false,
                };
            }
            if valid {
                continue;
            }
            if let Some(counters) = progress.counters {
                counters
                    .effect_component_solves
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            let mut queue = sequence(budget, 0)?;
            let mut queue_capacity = 0;
            for &index in group {
                replace_summary(budget, &mut analysis.fns[index], FnEffects::new_in(budget)?)?;
                slots[index] = Some(SlotEffects::new_in(budget)?);
                wake(budget, index, &mut queue, &mut queue_capacity, &mut queued)?;
            }
            while let Some(index) = pop_index(budget, &mut queue)? {
                budget.work(2)?;
                queued[index] = false;
                let carried = slots[index]
                    .take()
                    .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                let outcome = walk_function(
                    budget,
                    world,
                    modules,
                    tables,
                    &analysis,
                    index,
                    carried,
                    false,
                    &mut progress,
                )?;
                let Outcome {
                    effects,
                    slots: next_slots,
                    slots_grew,
                    calls,
                    diagnostics,
                    erased: _,
                } = outcome;
                for callee in calls.iter() {
                    budget.work(1)?;
                    graph_changed |= graph[index].insert_in(budget, *callee)?;
                }
                slots[index] = Some(next_slots);
                let grew = analysis.fns[index].absorb_in(budget, &effects)?;
                retire::finish(budget, effects, Ok(()))?;
                retire::finish(budget, calls, Ok(()))?;
                diagnostics.finish_in(budget, Ok(()))?;
                if graph_changed {
                    break;
                }
                if slots_grew {
                    wake(budget, index, &mut queue, &mut queue_capacity, &mut queued)?;
                }
                if grew {
                    for &caller in &components.callers[index] {
                        budget.work(1)?;
                        if components.owners[caller] == components.owners[index] {
                            wake(budget, caller, &mut queue, &mut queue_capacity, &mut queued)?;
                        }
                    }
                }
            }
            retire::finish(budget, queue, Ok(()))?;
            if graph_changed {
                break;
            }
            if report {
                for &index in group {
                    let carried = slots[index]
                        .take()
                        .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                    let outcome = walk_function(
                        budget,
                        world,
                        modules,
                        tables,
                        &analysis,
                        index,
                        carried,
                        true,
                        &mut progress,
                    )?;
                    let body = own_outcome(budget, outcome)?;
                    if !same_calls(budget, &graph[index], &body.calls)? {
                        let next = copy_calls(budget, &body.calls)?;
                        retire::finish(budget, std::mem::replace(&mut graph[index], next), Ok(()))?;
                        graph_changed = true;
                    }
                    bodies[index] = Some(body);
                }
            }
            if graph_changed {
                break;
            }
        }
        retire::finish(budget, components, Ok(()))?;
        retire::finish(budget, slots, Ok(()))?;
        retire::finish(budget, queued, Ok(()))?;
        if graph_changed {
            retire::finish(budget, analysis, Ok(()))?;
            retire::finish(budget, bodies, Ok(()))?;
            continue;
        }
        break (analysis, bodies);
    };
    retire::finish(budget, seed, Ok(()))?;
    retire::finish(budget, graph, Ok(()))?;
    if !report {
        retire::finish(budget, candidates, Ok(()))?;
        retire::finish(budget, bodies, Ok(()))?;
        retire::finish(budget, progress, Ok(()))?;
        budget.poll()?;
        return Ok(analysis);
    }
    let mut effects_erased = false;
    for index in 0..count {
        budget.work(1)?;
        budget.poll()?;
        let definition = Definition::Function(function_id(budget, index)?);
        let body = match bodies[index].take() {
            Some(body) => match &mut pass {
                Some(pass) => {
                    let dependencies = copy_dependencies(budget, &body.calls, &analysis)?;
                    pass.store(budget, definition, body, dependencies)?
                }
                None => body,
            },
            None => {
                let candidate = candidates[index]
                    .take()
                    .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                pass.as_mut()
                    .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?
                    .reuse(budget, definition, candidate)?
            }
        };
        effects_erased |= publish_body(budget, body, world.fns[index].module, tables, storage)?;
    }
    retire::finish(budget, candidates, Ok(()))?;
    retire::finish(budget, bodies, Ok(()))?;
    for (index, info) in world.tests.iter().enumerate() {
        budget.work(1)?;
        let definition = Definition::Test(index);
        let candidate = match &pass {
            Some(pass) => pass.load(budget, definition)?,
            None => None,
        };
        let (body, reused) = if let Some(candidate) = candidate {
            if dependencies_match(budget, &candidate.dependencies, &analysis)? {
                (
                    pass.as_mut()
                        .expect("retained test pass")
                        .reuse(budget, definition, candidate)?,
                    true,
                )
            } else {
                retire::finish(budget, candidate, Ok(()))?;
                (
                    check_test_body(
                        budget,
                        world,
                        modules,
                        tables,
                        &mut analysis,
                        index,
                        &mut progress,
                    )?,
                    false,
                )
            }
        } else {
            (
                check_test_body(
                    budget,
                    world,
                    modules,
                    tables,
                    &mut analysis,
                    index,
                    &mut progress,
                )?,
                false,
            )
        };
        replace_summary(
            budget,
            &mut analysis.tests[index],
            body.summary.copy_in(budget)?,
        )?;
        let body = if reused {
            body
        } else {
            match &mut pass {
                Some(pass) => {
                    let dependencies = copy_dependencies(budget, &body.calls, &analysis)?;
                    pass.store(budget, definition, body, dependencies)?
                }
                None => body,
            }
        };
        effects_erased |= publish_body(budget, body, info.module, tables, storage)?;
    }
    effects_erased |= check_initializers(budget, world, modules, tables, storage, &analysis)?;
    verify::clauses(budget, world, &analysis, tables, storage, effects_erased)?;
    verify::ceilings(budget, world, &analysis, tables, storage)?;
    retire::finish(budget, progress, Ok(()))?;
    budget.poll()?;
    Ok(analysis)
}

#[allow(clippy::too_many_arguments)]
fn walk_function(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &[ModuleTables],
    analysis: &EffectAnalysis,
    index: usize,
    slots: SlotEffects,
    report: bool,
    progress: &mut Progress<'_>,
) -> Result<Outcome, CompilerError> {
    let info = &world.fns[index];
    let mut walker = Walker::new(
        budget,
        report,
        world,
        module_ast(modules, info.module),
        analysis,
        tables_of(tables, info.module),
        slots,
    )?;
    progress.enter(budget, index)?;
    walker.enter_fn(function_id(budget, index)?)?;
    walker.expr(info.body, Position::Value)?;
    walker.finish()
}

/// Holds the function values each constant and default argument builds to
/// the rows of the positions they flow into. Neither exercises authority: a
/// call through what it built is charged where the call is written.
fn check_initializers(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
    analysis: &EffectAnalysis,
) -> Result<bool, CompilerError> {
    let mut erased = false;
    for info in &world.consts {
        budget.work(1)?;
        erased |= check_initializer(
            budget,
            world,
            modules,
            tables,
            storage,
            analysis,
            (info.module, info.value),
            Position::Constant,
        )?;
    }
    for info in &world.fns {
        for param in &info.params {
            budget.work(1)?;
            if let Some(default) = param.default {
                erased |= check_initializer(
                    budget,
                    world,
                    modules,
                    tables,
                    storage,
                    analysis,
                    (info.module, default),
                    Position::Value,
                )?;
            }
        }
    }
    Ok(erased)
}

#[allow(clippy::too_many_arguments)]
fn check_initializer(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
    analysis: &EffectAnalysis,
    (module, value): (ModuleId, ast::ExprId),
    position: Position,
) -> Result<bool, CompilerError> {
    use crate::check::transaction::retire;
    let mut walker = Walker::new(
        budget,
        true,
        world,
        module_ast(modules, module),
        analysis,
        tables_of(tables, module),
        SlotEffects::new_in(budget)?,
    )?;
    walker.enter_test()?;
    walker.expr(value, position)?;
    let Outcome {
        effects,
        slots,
        calls,
        diagnostics,
        erased,
        slots_grew: _,
    } = walker.finish()?;
    retire::finish(budget, effects, Ok(()))?;
    retire::finish(budget, slots, Ok(()))?;
    retire::finish(budget, calls, Ok(()))?;
    append_diagnostics(budget, diagnostics, module, tables, storage)?;
    Ok(erased)
}

#[allow(clippy::too_many_arguments)]
fn check_test_body(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &[ModuleTables],
    analysis: &mut EffectAnalysis,
    index: usize,
    progress: &mut Progress<'_>,
) -> Result<super::BodyEffects, CompilerError> {
    use crate::check::transaction::retire;
    let info = &world.tests[index];
    let mut slots = SlotEffects::new_in(budget)?;
    loop {
        let mut walker = Walker::new(
            budget,
            false,
            world,
            module_ast(modules, info.module),
            analysis,
            tables_of(tables, info.module),
            slots,
        )?;
        progress.enter(budget, world.fns.len() + index)?;
        walker.enter_test()?;
        walker.expr(info.body, Position::Value)?;
        let Outcome {
            effects,
            slots: next_slots,
            slots_grew,
            calls,
            diagnostics,
            erased: _,
        } = walker.finish()?;
        replace_summary(budget, &mut analysis.tests[index], effects)?;
        slots = next_slots;
        retire::finish(budget, calls, Ok(()))?;
        diagnostics.finish_in(budget, Ok(()))?;
        if !slots_grew {
            break;
        }
    }
    let mut walker = Walker::new(
        budget,
        true,
        world,
        module_ast(modules, info.module),
        analysis,
        tables_of(tables, info.module),
        slots,
    )?;
    progress.enter(budget, world.fns.len() + index)?;
    walker.enter_test()?;
    walker.expr(info.body, Position::Value)?;
    own_outcome(budget, walker.finish()?)
}

struct Progress<'a> {
    counters: Option<&'a crate::check::definitions::InferenceCounters>,
    observed: Vec<bool>,
}

impl<'a> Progress<'a> {
    fn new(
        budget: &dyn Budget,
        count: usize,
        counters: Option<&'a crate::check::definitions::InferenceCounters>,
    ) -> Result<Self, CompilerError> {
        use crate::check::transaction::retire;
        budget.nodes(1)?;
        let owner = crate::compiler_control::materialize::RetirementPermit::new(budget, 1)?;
        let mut observed = sequence(budget, count)?;
        for _ in 0..count {
            budget.nodes(1)?;
            observed.push(retire::admit(budget, 1, || false)?);
        }
        Ok(owner.create(|| Self { counters, observed }).into_inner())
    }

    fn enter(&mut self, budget: &dyn Budget, index: usize) -> Result<(), CompilerError> {
        budget.work(1)?;
        budget.poll()?;
        if let Some(counters) = self.counters {
            use std::sync::atomic::Ordering;
            if !self.observed[index] {
                counters.effect_executions.fetch_add(1, Ordering::Relaxed);
            }
            counters.effect_iterations.fetch_add(1, Ordering::Relaxed);
        }
        self.observed[index] = true;
        Ok(())
    }
}

impl Retirement for Progress<'_> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        crate::check::transaction::retire::record(budget, [&self.observed])
    }
}

fn replace_summary(
    budget: &dyn Budget,
    target: &mut FnEffects,
    next: FnEffects,
) -> Result<(), CompilerError> {
    let work = target.retirement_work_in(budget)?;
    budget.work(work)?;
    budget.work(1)?;
    budget.poll()?;
    *target = next;
    Ok(())
}

fn copy_calls(
    budget: &dyn Budget,
    calls: &OrderedSet<FnId>,
) -> Result<OrderedSet<FnId>, CompilerError> {
    let mut output = OrderedSet::<FnId>::new_in(budget)?;
    for callee in calls.iter() {
        budget.work(1)?;
        output.insert_in(budget, *callee)?;
    }
    Ok(output)
}

fn same_calls(
    budget: &dyn Budget,
    left: &OrderedSet<FnId>,
    right: &OrderedSet<FnId>,
) -> Result<bool, CompilerError> {
    budget.work(1)?;
    if left.len() != right.len() {
        return Ok(false);
    }
    for (left, right) in left.iter().zip(right.iter()) {
        budget.work(1)?;
        if left != right {
            return Ok(false);
        }
    }
    budget.poll()?;
    Ok(true)
}

fn dependencies_match(
    budget: &dyn Budget,
    dependencies: &[(FnId, FnEffects)],
    analysis: &EffectAnalysis,
) -> Result<bool, CompilerError> {
    for (callee, expected) in dependencies {
        budget.work(1)?;
        let found = analysis
            .fns
            .get(callee.0 as usize)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        if !expected.equal_for(&Controlled(budget), found)? {
            return Ok(false);
        }
    }
    budget.poll()?;
    Ok(true)
}

fn copy_dependencies(
    budget: &dyn Budget,
    calls: &OrderedSet<FnId>,
    analysis: &EffectAnalysis,
) -> Result<Vec<(FnId, FnEffects)>, CompilerError> {
    let mut output = sequence(budget, calls.len())?;
    for &callee in calls.iter() {
        budget.work(1)?;
        budget.nodes(2)?;
        let summary = analysis
            .fns
            .get(callee.0 as usize)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?
            .copy_in(budget)?;
        let record = crate::compiler_control::materialize::RetirementPermit::new(budget, 2)?;
        output.push(record.create(|| (callee, summary)).into_inner());
    }
    budget.poll()?;
    Ok(output)
}

fn sequence<T>(budget: &dyn Budget, count: usize) -> Result<Vec<T>, CompilerError> {
    budget.nodes(1)?;
    let mut values = crate::check::transaction::retire::admit(budget, 1, Vec::new)?;
    reserve_vec(budget, &mut values, &mut 0, count)?;
    Ok(values)
}

fn push_index(
    budget: &dyn Budget,
    values: &mut Vec<usize>,
    capacity: &mut u64,
    value: usize,
) -> Result<(), CompilerError> {
    let needed = values
        .len()
        .checked_add(1)
        .ok_or_else(|| budget.overflow_error())?;
    reserve_vec(budget, values, capacity, needed)?;
    budget.nodes(1)?;
    let value = crate::check::transaction::retire::admit(budget, 1, || value)?;
    budget.work(1)?;
    budget.poll()?;
    values.push(value);
    Ok(())
}

fn pop_index(budget: &dyn Budget, values: &mut Vec<usize>) -> Result<Option<usize>, CompilerError> {
    budget.work(1 + u64::from(!values.is_empty()))?;
    budget.poll()?;
    Ok(values.pop())
}

pub(in crate::check) struct Components {
    pub(in crate::check) members: Vec<Vec<usize>>,
    pub(in crate::check) owners: Vec<usize>,
    pub(in crate::check) callers: Vec<Vec<usize>>,
}

impl Retirement for Components {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        crate::check::transaction::retire::record(
            budget,
            [&self.members, &self.owners, &self.callers],
        )
    }
}

pub(in crate::check) fn components<T: Copy>(
    budget: &dyn Budget,
    graph: &[OrderedSet<T>],
    index: impl Fn(T) -> usize,
) -> Result<Components, CompilerError> {
    use crate::check::transaction::retire::{self, admit};
    let count = graph.len();
    let mut callers = sequence(budget, count)?;
    let mut capacities = sequence(budget, count)?;
    let mut visited = sequence(budget, count)?;
    let mut positions = sequence(budget, count)?;
    let mut owners = sequence(budget, count)?;
    for _ in 0..count {
        budget.work(1)?;
        budget.nodes(4)?;
        callers.push(sequence::<usize>(budget, 0)?);
        capacities.push(admit(budget, 1, || 0_u64)?);
        visited.push(admit(budget, 1, || false)?);
        positions.push(admit(budget, 1, || 0_usize)?);
        owners.push(admit(budget, 1, || usize::MAX)?);
    }
    for (caller, edges) in graph.iter().enumerate() {
        for callee in edges.iter() {
            budget.work(1)?;
            let callee = index(*callee);
            if callee >= count {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
            push_index(
                budget,
                &mut callers[callee],
                &mut capacities[callee],
                caller,
            )?;
        }
    }
    let mut stack = sequence(budget, count)?;
    let mut stack_capacity = crate::compiler_control::logical_capacity_growth(0, count as u64)
        .ok_or_else(|| budget.overflow_error())?;
    let mut order = sequence(budget, count)?;
    let mut order_capacity = stack_capacity;
    for root in 0..count {
        budget.work(1)?;
        if visited[root] {
            continue;
        }
        visited[root] = true;
        push_index(budget, &mut stack, &mut stack_capacity, root)?;
        while let Some(&node) = stack.last() {
            budget.work(1)?;
            if let Some(callee) = graph[node].as_slice().get(positions[node]) {
                budget.work(2)?;
                positions[node] += 1;
                let next = index(*callee);
                if !visited[next] {
                    visited[next] = true;
                    push_index(budget, &mut stack, &mut stack_capacity, next)?;
                }
            } else {
                pop_index(budget, &mut stack)?;
                push_index(budget, &mut order, &mut order_capacity, node)?;
            }
        }
    }
    let mut members = sequence::<Vec<usize>>(budget, 0)?;
    let mut member_capacity = 0;
    while let Some(root) = pop_index(budget, &mut order)? {
        if owners[root] != usize::MAX {
            continue;
        }
        let component = members.len();
        let mut group = sequence(budget, 0)?;
        let mut group_capacity = 0;
        owners[root] = component;
        push_index(budget, &mut stack, &mut stack_capacity, root)?;
        while let Some(node) = pop_index(budget, &mut stack)? {
            push_index(budget, &mut group, &mut group_capacity, node)?;
            for &caller in &callers[node] {
                budget.work(1)?;
                if owners[caller] == usize::MAX {
                    owners[caller] = component;
                    push_index(budget, &mut stack, &mut stack_capacity, caller)?;
                }
            }
        }
        let needed = members
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut members, &mut member_capacity, needed)?;
        budget.work(1)?;
        budget.poll()?;
        members.push(group);
    }
    retire::finish(budget, capacities, Ok(()))?;
    retire::finish(budget, visited, Ok(()))?;
    retire::finish(budget, positions, Ok(()))?;
    retire::finish(budget, stack, Ok(()))?;
    retire::finish(budget, order, Ok(()))?;
    budget.nodes(1)?;
    let owner = crate::compiler_control::materialize::RetirementPermit::new(budget, 1)?;
    budget.poll()?;
    Ok(owner
        .create(|| Components {
            members,
            owners,
            callers,
        })
        .into_inner())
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
        .chain(world.consts.iter().map(|info| info.module))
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
    Controlled(budget).prepay_retirement(3)?;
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

fn wake(
    budget: &dyn Budget,
    index: usize,
    queue: &mut Vec<usize>,
    capacity: &mut u64,
    queued: &mut [bool],
) -> Result<(), CompilerError> {
    budget.work(1)?;
    let Some(&is_queued) = queued.get(index) else {
        return Err(budget.stop_error(CompilerError::Invalidated));
    };
    if !is_queued {
        let required = queue
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, queue, capacity, required)?;
        budget.work(2)?;
        budget.nodes(1)?;
        Controlled(budget).prepay_retirement(1)?;
        budget.poll()?;
        queue.push(index);
        queued[index] = true;
    } else {
        budget.poll()?;
    }
    Ok(())
}

fn retire_effects(budget: &dyn Budget, effects: FnEffects) -> Result<(), CompilerError> {
    budget.work(effects.retirement_work_in(budget)?)?;
    Ok(())
}

fn own_outcome(budget: &dyn Budget, outcome: Outcome) -> Result<super::BodyEffects, CompilerError> {
    use crate::check::transaction::retire::TransferredVec;
    budget.work(2)?;
    let Outcome {
        effects,
        slots,
        calls,
        diagnostics,
        erased,
        slots_grew: _,
    } = outcome;
    let mut owned_diagnostics = TransferredVec::new(budget)?;
    owned_diagnostics.extend(budget, diagnostics)?;
    budget.nodes(1)?;
    let owner = crate::compiler_control::materialize::RetirementPermit::new(budget, 1)?;
    budget.poll()?;
    Ok(owner
        .create(|| super::BodyEffects {
            summary: effects,
            slots,
            calls,
            diagnostics: owned_diagnostics,
            erased,
        })
        .into_inner())
}

fn publish_body(
    budget: &dyn Budget,
    body: super::BodyEffects,
    module: ModuleId,
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
) -> Result<bool, CompilerError> {
    budget.work(1)?;
    budget.poll()?;
    let super::BodyEffects {
        summary: effects,
        slots,
        calls,
        diagnostics,
        erased,
    } = body;
    let diagnostics = diagnostics.finish();
    let processed = (|| {
        retire_effects(budget, effects)?;
        budget.work(slots.retirement_work_in(budget)?)?;
        drop(slots);
        budget.work(calls.retirement_work_in(budget)?)?;
        drop(calls);
        Ok(())
    })();
    if let Err(error) = processed {
        return diagnostics.finish_in(budget, Err(error));
    }
    append_diagnostics(budget, diagnostics, module, tables, storage)?;
    Ok(erased)
}

fn append_diagnostics(
    budget: &dyn Budget,
    diagnostics: Transferred<Vec<Diagnostic>>,
    module: ModuleId,
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
) -> Result<(), CompilerError> {
    if let Err(error) = budget.work(2) {
        return diagnostics.finish_in(budget, Err(error));
    }
    storage[module.0 as usize - world::STD_MODULES]
        .prepare_diagnostic_batch(
            budget,
            &mut tables_mut(tables, module).diagnostics,
            diagnostics,
        )?
        .commit()?;
    Ok(())
}
