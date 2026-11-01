use crate::ast;
use crate::check::ModuleTables;
use crate::check::definitions::InferenceCounters;
use crate::check::definitions::globals::{EffectPass, EffectReuse};
use crate::check::infer::TableStorage;
use crate::check::linear::Definition;
use crate::check::transaction::retire::{
    self, Retirement, Transferred, TransferredVec, admit, record,
};
use crate::check::types::materialize::{Controlled, Producer};
use crate::check::types::{FnId, ModuleId};
use crate::check::world::{self, World};
use crate::compiler_control::materialize::{Budget, RetirementPermit, reserve_vec};
use crate::compiler_control::{CompilerError, logical_capacity_growth};
use crate::diagnostics::Diagnostic;

use super::summary::OrderedSet;
use super::walker::{Outcome, Position, WalkInputs, Walker};
use super::{
    BodyEffects, EffectAnalysis, FnEffects, SlotEffects, module_ast, tables_mut, tables_of, verify,
};

struct Progress<'counters> {
    counters: Option<&'counters InferenceCounters>,
    observed: Vec<bool>,
}

impl<'counters> Progress<'counters> {
    fn new(
        budget: &dyn Budget,
        count: usize,
        counters: Option<&'counters InferenceCounters>,
    ) -> Result<Self, CompilerError> {
        budget.nodes(1)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let mut observed = sequence(budget, count)?;
        for _ in 0..count {
            budget.nodes(1)?;
            observed.push(admit(budget, 1, || false)?);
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
        record(budget, [&self.observed])
    }
}

pub(in crate::check) struct Components {
    pub(in crate::check) members: Vec<Vec<usize>>,
    pub(in crate::check) owners: Vec<usize>,
    pub(in crate::check) callers: Vec<Vec<usize>>,
}

impl Retirement for Components {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        record(budget, [&self.members, &self.owners, &self.callers])
    }
}

#[derive(Clone, Copy)]
struct Inputs<'input> {
    budget: &'input dyn Budget,
    world: &'input World,
    modules: &'input [(String, &'input ast::Module)],
}

impl<'input> Inputs<'input> {
    fn walker(
        self,
        tables: &'input [ModuleTables],
        module: ModuleId,
        analysis: &'input EffectAnalysis,
        report: bool,
        slots: SlotEffects,
    ) -> Result<Walker<'input>, CompilerError> {
        Walker::new(
            WalkInputs {
                budget: self.budget,
                world: self.world,
                module: module_ast(self.modules, module),
                analysis,
                tables: tables_of(tables, module),
                program: tables,
            },
            report,
            slots,
        )
    }
}

struct Solving<'round, 'counters> {
    inputs: Inputs<'round>,
    tables: &'round [ModuleTables],
    components: &'round Components,
    graph: &'round mut [OrderedSet<FnId>],
    analysis: &'round mut EffectAnalysis,
    bodies: &'round mut [Option<BodyEffects>],
    slots: &'round mut [Option<SlotEffects>],
    queued: &'round mut [bool],
    progress: &'round mut Progress<'counters>,
}

impl Solving<'_, '_> {
    /// Whether a call edge appeared, which ends the round: the components no longer hold.
    fn solve(
        &mut self,
        candidates: &[Option<EffectReuse>],
        report: bool,
    ) -> Result<bool, CompilerError> {
        let budget = self.inputs.budget;
        let components = self.components;
        for group in components.members.iter().rev() {
            if component_is_reusable(budget, group, candidates, self.analysis)? {
                continue;
            }
            if let Some(counters) = self.progress.counters {
                counters
                    .effect_component_solves
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            if self.iterate(group)? || (report && self.report_group(group)?) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn iterate(&mut self, group: &[usize]) -> Result<bool, CompilerError> {
        let budget = self.inputs.budget;
        let mut queue = sequence(budget, 0)?;
        let mut queue_capacity = 0;
        for &index in group {
            replace_summary(
                budget,
                &mut self.analysis.fns[index],
                FnEffects::new_in(budget)?,
            )?;
            self.slots[index] = Some(SlotEffects::new_in(budget)?);
            wake(budget, index, &mut queue, &mut queue_capacity, self.queued)?;
        }
        let mut graph_changed = false;
        while let Some(index) = pop_index(budget, &mut queue)? {
            budget.work(2)?;
            self.queued[index] = false;
            let Outcome {
                effects,
                slots: next_slots,
                slots_grew,
                calls,
                diagnostics,
                erased: _,
            } = self.walk(index, false)?;
            for callee in &calls {
                budget.work(1)?;
                graph_changed |= self.graph[index].insert_in(budget, *callee)?;
            }
            self.slots[index] = Some(next_slots);
            let grew = self.analysis.fns[index].absorb_in(budget, &effects)?;
            retire::finish(budget, effects, Ok(()))?;
            discard_walk(budget, calls, diagnostics)?;
            if graph_changed {
                break;
            }
            if slots_grew {
                wake(budget, index, &mut queue, &mut queue_capacity, self.queued)?;
            }
            if grew {
                for &caller in &self.components.callers[index] {
                    budget.work(1)?;
                    if self.components.owners[caller] == self.components.owners[index] {
                        wake(budget, caller, &mut queue, &mut queue_capacity, self.queued)?;
                    }
                }
            }
        }
        retire::finish(budget, queue, Ok(()))?;
        Ok(graph_changed)
    }

    fn report_group(&mut self, group: &[usize]) -> Result<bool, CompilerError> {
        let budget = self.inputs.budget;
        let mut graph_changed = false;
        for &index in group {
            let outcome = self.walk(index, true)?;
            let body = own_outcome(budget, outcome)?;
            if !same_calls(budget, &self.graph[index], &body.calls)? {
                let next = copy_calls(budget, &body.calls)?;
                retire::finish(
                    budget,
                    std::mem::replace(&mut self.graph[index], next),
                    Ok(()),
                )?;
                graph_changed = true;
            }
            self.bodies[index] = Some(body);
        }
        Ok(graph_changed)
    }

    fn walk(&mut self, index: usize, report: bool) -> Result<Outcome, CompilerError> {
        let carried = self.slots[index]
            .take()
            .ok_or_else(|| self.inputs.budget.stop_error(CompilerError::Invalidated))?;
        walk_function(
            self.inputs,
            self.tables,
            self.analysis,
            index,
            carried,
            report,
            self.progress,
        )
    }
}

struct IndexStack {
    values: Vec<usize>,
    capacity: u64,
}

impl IndexStack {
    fn push(&mut self, budget: &dyn Budget, value: usize) -> Result<(), CompilerError> {
        push_index(budget, &mut self.values, &mut self.capacity, value)
    }
}

pub(in crate::check) fn components<T: Copy>(
    budget: &dyn Budget,
    graph: &[OrderedSet<T>],
    index: impl Fn(T) -> usize,
) -> Result<Components, CompilerError> {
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
    record_callers(budget, graph, &index, &mut callers, &mut capacities)?;
    let capacity =
        logical_capacity_growth(0, count as u64).ok_or_else(|| budget.overflow_error())?;
    let mut stack = IndexStack {
        values: sequence(budget, count)?,
        capacity,
    };
    let mut order = IndexStack {
        values: sequence(budget, count)?,
        capacity,
    };
    finish_order(
        budget,
        graph,
        &index,
        &mut visited,
        &mut positions,
        &mut stack,
        &mut order,
    )?;
    let members = group_members(budget, &callers, &mut owners, &mut stack, &mut order)?;
    retire::finish(budget, capacities, Ok(()))?;
    retire::finish(budget, visited, Ok(()))?;
    retire::finish(budget, positions, Ok(()))?;
    retire::finish(budget, stack.values, Ok(()))?;
    retire::finish(budget, order.values, Ok(()))?;
    budget.nodes(1)?;
    let owner = RetirementPermit::new(budget, 1)?;
    budget.poll()?;
    Ok(owner
        .create(|| Components {
            members,
            owners,
            callers,
        })
        .into_inner())
}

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

pub(in crate::check) fn check_reusing(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
    report: bool,
    mut pass: Option<&mut EffectPass<'_>>,
) -> Result<EffectAnalysis, CompilerError> {
    validate(budget, world, modules, tables, storage)?;
    let inputs = Inputs {
        budget,
        world,
        modules,
    };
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
    load_candidates(
        budget,
        count,
        pass.as_deref().filter(|_| report),
        &mut candidates,
        &mut graph,
        &mut seed,
    )?;
    discover_edges(
        inputs,
        tables,
        &seed,
        &candidates,
        &mut graph,
        &mut progress,
    )?;
    let (mut analysis, mut bodies) = settle(
        inputs,
        tables,
        &candidates,
        &mut graph,
        report,
        &mut progress,
    )?;
    retire::finish(budget, seed, Ok(()))?;
    retire::finish(budget, graph, Ok(()))?;
    if !report {
        retire::finish(budget, candidates, Ok(()))?;
        retire::finish(budget, bodies, Ok(()))?;
        retire::finish(budget, progress, Ok(()))?;
        budget.poll()?;
        return Ok(analysis);
    }
    let mut effects_erased = publish_functions(
        inputs,
        tables,
        storage,
        &analysis,
        &mut bodies,
        &mut candidates,
        pass.as_deref_mut(),
    )?;
    retire::finish(budget, candidates, Ok(()))?;
    retire::finish(budget, bodies, Ok(()))?;
    effects_erased |= publish_tests(inputs, tables, storage, &mut analysis, &mut progress, pass)?;
    effects_erased |= check_initializers(inputs, tables, storage, &analysis)?;
    verify::clauses(budget, world, &analysis, tables, storage, effects_erased)?;
    verify::ceilings(budget, world, &analysis, tables, storage)?;
    retire::finish(budget, progress, Ok(()))?;
    budget.poll()?;
    Ok(analysis)
}

fn sequence<T>(budget: &dyn Budget, count: usize) -> Result<Vec<T>, CompilerError> {
    budget.nodes(1)?;
    let mut values = admit(budget, 1, Vec::new)?;
    reserve_vec(budget, &mut values, &mut 0, count)?;
    Ok(values)
}

fn component_is_reusable(
    budget: &dyn Budget,
    group: &[usize],
    candidates: &[Option<EffectReuse>],
    analysis: &EffectAnalysis,
) -> Result<bool, CompilerError> {
    let mut valid = true;
    for &index in group {
        budget.work(1)?;
        valid &= match &candidates[index] {
            Some(candidate) => dependencies_match(budget, &candidate.dependencies, analysis)?,
            None => false,
        };
    }
    Ok(valid)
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

fn pop_index(budget: &dyn Budget, values: &mut Vec<usize>) -> Result<Option<usize>, CompilerError> {
    budget.work(1 + u64::from(!values.is_empty()))?;
    budget.poll()?;
    Ok(values.pop())
}

fn discard_walk(
    budget: &dyn Budget,
    calls: OrderedSet<FnId>,
    diagnostics: Transferred<Vec<Diagnostic>>,
) -> Result<(), CompilerError> {
    retire::finish(budget, calls, Ok(()))?;
    diagnostics.finish_in(budget, Ok(()))
}

fn own_outcome(budget: &dyn Budget, outcome: Outcome) -> Result<BodyEffects, CompilerError> {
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
    let owner = RetirementPermit::new(budget, 1)?;
    budget.poll()?;
    Ok(owner
        .create(|| BodyEffects {
            summary: effects,
            slots,
            calls,
            diagnostics: owned_diagnostics,
            erased,
        })
        .into_inner())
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

fn copy_calls(
    budget: &dyn Budget,
    calls: &OrderedSet<FnId>,
) -> Result<OrderedSet<FnId>, CompilerError> {
    let mut output = OrderedSet::<FnId>::new_in(budget)?;
    for callee in calls {
        budget.work(1)?;
        output.insert_in(budget, *callee)?;
    }
    Ok(output)
}

fn walk_function(
    inputs: Inputs<'_>,
    tables: &[ModuleTables],
    analysis: &EffectAnalysis,
    index: usize,
    slots: SlotEffects,
    report: bool,
    progress: &mut Progress<'_>,
) -> Result<Outcome, CompilerError> {
    let info = &inputs.world.fns[index];
    let mut walker = inputs.walker(tables, info.module, analysis, report, slots)?;
    progress.enter(inputs.budget, index)?;
    walker.enter_fn(function_id(inputs.budget, index)?)?;
    walker.expr(info.body, Position::Value)?;
    walker.finish()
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
    let value = admit(budget, 1, || value)?;
    budget.work(1)?;
    budget.poll()?;
    values.push(value);
    Ok(())
}

fn record_callers<T: Copy>(
    budget: &dyn Budget,
    graph: &[OrderedSet<T>],
    index: &impl Fn(T) -> usize,
    callers: &mut [Vec<usize>],
    capacities: &mut [u64],
) -> Result<(), CompilerError> {
    for (caller, edges) in graph.iter().enumerate() {
        for callee in edges {
            budget.work(1)?;
            let callee = index(*callee);
            if callee >= graph.len() {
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
    Ok(())
}

fn finish_order<T: Copy>(
    budget: &dyn Budget,
    graph: &[OrderedSet<T>],
    index: &impl Fn(T) -> usize,
    visited: &mut [bool],
    positions: &mut [usize],
    stack: &mut IndexStack,
    order: &mut IndexStack,
) -> Result<(), CompilerError> {
    for root in 0..graph.len() {
        budget.work(1)?;
        if visited[root] {
            continue;
        }
        visited[root] = true;
        stack.push(budget, root)?;
        while let Some(&node) = stack.values.last() {
            budget.work(1)?;
            if let Some(callee) = graph[node].as_slice().get(positions[node]) {
                budget.work(2)?;
                positions[node] += 1;
                let next = index(*callee);
                if !visited[next] {
                    visited[next] = true;
                    stack.push(budget, next)?;
                }
            } else {
                pop_index(budget, &mut stack.values)?;
                order.push(budget, node)?;
            }
        }
    }
    Ok(())
}

fn group_members(
    budget: &dyn Budget,
    callers: &[Vec<usize>],
    owners: &mut [usize],
    stack: &mut IndexStack,
    order: &mut IndexStack,
) -> Result<Vec<Vec<usize>>, CompilerError> {
    let mut members = sequence::<Vec<usize>>(budget, 0)?;
    let mut member_capacity = 0;
    while let Some(root) = pop_index(budget, &mut order.values)? {
        if owners[root] != usize::MAX {
            continue;
        }
        let component = members.len();
        let mut group = IndexStack {
            values: sequence(budget, 0)?,
            capacity: 0,
        };
        owners[root] = component;
        stack.push(budget, root)?;
        while let Some(node) = pop_index(budget, &mut stack.values)? {
            group.push(budget, node)?;
            for &caller in &callers[node] {
                budget.work(1)?;
                if owners[caller] == usize::MAX {
                    owners[caller] = component;
                    stack.push(budget, caller)?;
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
        members.push(group.values);
    }
    Ok(members)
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

fn load_candidates(
    budget: &dyn Budget,
    count: usize,
    pass: Option<&EffectPass<'_>>,
    candidates: &mut Vec<Option<EffectReuse>>,
    graph: &mut Vec<OrderedSet<FnId>>,
    seed: &mut EffectAnalysis,
) -> Result<(), CompilerError> {
    for index in 0..count {
        budget.work(1)?;
        budget.nodes(1)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let candidate = match pass {
            Some(pass) => pass.load(budget, Definition::Function(function_id(budget, index)?))?,
            None => None,
        };
        let mut edges = OrderedSet::<FnId>::new_in(budget)?;
        if let Some(previous) = &candidate {
            for callee in &previous.result.calls {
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
    Ok(())
}

fn discover_edges(
    inputs: Inputs<'_>,
    tables: &[ModuleTables],
    seed: &EffectAnalysis,
    candidates: &[Option<EffectReuse>],
    graph: &mut [OrderedSet<FnId>],
    progress: &mut Progress<'_>,
) -> Result<(), CompilerError> {
    let budget = inputs.budget;
    for index in 0..candidates.len() {
        if candidates[index].is_some() {
            continue;
        }
        let mut slots = SlotEffects::new_in(budget)?;
        loop {
            let Outcome {
                effects,
                slots: next_slots,
                slots_grew,
                calls,
                diagnostics,
                erased: _,
            } = walk_function(inputs, tables, seed, index, slots, false, progress)?;
            for callee in &calls {
                graph[index].insert_in(budget, *callee)?;
            }
            slots = next_slots;
            retire::finish(budget, effects, Ok(()))?;
            discard_walk(budget, calls, diagnostics)?;
            if !slots_grew {
                break;
            }
        }
        retire::finish(budget, slots, Ok(()))?;
    }
    Ok(())
}

fn settle(
    inputs: Inputs<'_>,
    tables: &[ModuleTables],
    candidates: &[Option<EffectReuse>],
    graph: &mut [OrderedSet<FnId>],
    report: bool,
    progress: &mut Progress<'_>,
) -> Result<(EffectAnalysis, Vec<Option<BodyEffects>>), CompilerError> {
    let budget = inputs.budget;
    let count = inputs.world.fns.len();
    loop {
        let components = components(budget, graph, |id| id.0 as usize)?;
        let mut analysis = new_analysis(budget, count, inputs.world.tests.len())?;
        for (index, candidate) in candidates.iter().enumerate() {
            if let Some(candidate) = candidate {
                replace_summary(
                    budget,
                    &mut analysis.fns[index],
                    candidate.result.summary.copy_in(budget)?,
                )?;
            }
        }
        let mut bodies = sequence::<Option<BodyEffects>>(budget, count)?;
        let mut slots = sequence::<Option<SlotEffects>>(budget, count)?;
        let mut queued = sequence::<bool>(budget, count)?;
        for _ in 0..count {
            budget.nodes(3)?;
            bodies.push(admit(budget, 1, || None)?);
            slots.push(admit(budget, 1, || None)?);
            queued.push(admit(budget, 1, || false)?);
        }
        let graph_changed = Solving {
            inputs,
            tables,
            components: &components,
            graph: &mut *graph,
            analysis: &mut analysis,
            bodies: &mut bodies,
            slots: &mut slots,
            queued: &mut queued,
            progress: &mut *progress,
        }
        .solve(candidates, report)?;
        retire::finish(budget, components, Ok(()))?;
        retire::finish(budget, slots, Ok(()))?;
        retire::finish(budget, queued, Ok(()))?;
        if !graph_changed {
            return Ok((analysis, bodies));
        }
        retire::finish(budget, analysis, Ok(()))?;
        retire::finish(budget, bodies, Ok(()))?;
    }
}

fn publish_functions(
    inputs: Inputs<'_>,
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
    analysis: &EffectAnalysis,
    bodies: &mut [Option<BodyEffects>],
    candidates: &mut [Option<EffectReuse>],
    mut pass: Option<&mut EffectPass<'_>>,
) -> Result<bool, CompilerError> {
    let budget = inputs.budget;
    let mut erased = false;
    for index in 0..inputs.world.fns.len() {
        budget.work(1)?;
        budget.poll()?;
        let definition = Definition::Function(function_id(budget, index)?);
        let body = match bodies[index].take() {
            Some(body) => retain_body(budget, pass.as_deref_mut(), definition, body, analysis)?,
            None => {
                let candidate = candidates[index]
                    .take()
                    .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                pass.as_deref_mut()
                    .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?
                    .reuse(budget, definition, candidate)?
            }
        };
        erased |= publish_body(
            budget,
            body,
            inputs.world.fns[index].module,
            tables,
            storage,
        )?;
    }
    Ok(erased)
}

fn publish_tests(
    inputs: Inputs<'_>,
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
    analysis: &mut EffectAnalysis,
    progress: &mut Progress<'_>,
    mut pass: Option<&mut EffectPass<'_>>,
) -> Result<bool, CompilerError> {
    let budget = inputs.budget;
    let mut erased = false;
    for (index, info) in inputs.world.tests.iter().enumerate() {
        budget.work(1)?;
        let definition = Definition::Test(index);
        let candidate = match pass.as_deref() {
            Some(pass) => pass.load(budget, definition)?,
            None => None,
        };
        let retained = match candidate {
            Some(candidate) if dependencies_match(budget, &candidate.dependencies, analysis)? => {
                Some(candidate)
            }
            Some(candidate) => {
                retire::finish(budget, candidate, Ok(()))?;
                None
            }
            None => None,
        };
        let (body, reused) = match retained {
            Some(candidate) => (
                pass.as_deref_mut()
                    .expect("retained test pass")
                    .reuse(budget, definition, candidate)?,
                true,
            ),
            None => (
                check_test_body(inputs, tables, analysis, index, progress)?,
                false,
            ),
        };
        replace_summary(
            budget,
            &mut analysis.tests[index],
            body.summary.copy_in(budget)?,
        )?;
        let body = if reused {
            body
        } else {
            retain_body(budget, pass.as_deref_mut(), definition, body, analysis)?
        };
        erased |= publish_body(budget, body, info.module, tables, storage)?;
    }
    Ok(erased)
}

/// Holds the function values each constant and default argument builds to
/// the rows of the positions they flow into. Neither exercises authority: a
/// call through what it built is charged where the call is written.
fn check_initializers(
    inputs: Inputs<'_>,
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
    analysis: &EffectAnalysis,
) -> Result<bool, CompilerError> {
    let budget = inputs.budget;
    let constants = inputs
        .world
        .consts
        .iter()
        .map(|info| (info.module, info.value, Position::Constant));
    let defaults = inputs.world.fns.iter().flat_map(|info| {
        info.params
            .iter()
            .filter_map(move |param| Some((info.module, param.default?, Position::Value)))
    });
    let mut erased = false;
    for (module, value, position) in constants.chain(defaults) {
        budget.work(1)?;
        let slots = SlotEffects::new_in(budget)?;
        let mut walker = inputs.walker(tables, module, analysis, true, slots)?;
        walker.enter_test()?;
        walker.expr(value, position)?;
        let Outcome {
            effects,
            slots,
            calls,
            diagnostics,
            erased: walked,
            slots_grew: _,
        } = walker.finish()?;
        retire::finish(budget, effects, Ok(()))?;
        retire::finish(budget, slots, Ok(()))?;
        retire::finish(budget, calls, Ok(()))?;
        append_diagnostics(budget, diagnostics, module, tables, storage)?;
        erased |= walked;
    }
    Ok(erased)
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

fn function_id(budget: &dyn Budget, index: usize) -> Result<FnId, CompilerError> {
    budget.work(1)?;
    Ok(FnId(
        u32::try_from(index).map_err(|_| budget.overflow_error())?,
    ))
}

fn retain_body(
    budget: &dyn Budget,
    pass: Option<&mut EffectPass<'_>>,
    definition: Definition,
    body: BodyEffects,
    analysis: &EffectAnalysis,
) -> Result<BodyEffects, CompilerError> {
    match pass {
        Some(pass) => {
            let dependencies = copy_dependencies(budget, &body.calls, analysis)?;
            pass.store(budget, definition, body, dependencies)
        }
        None => Ok(body),
    }
}

fn publish_body(
    budget: &dyn Budget,
    body: BodyEffects,
    module: ModuleId,
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
) -> Result<bool, CompilerError> {
    budget.work(1)?;
    budget.poll()?;
    let BodyEffects {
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

fn check_test_body(
    inputs: Inputs<'_>,
    tables: &[ModuleTables],
    analysis: &mut EffectAnalysis,
    index: usize,
    progress: &mut Progress<'_>,
) -> Result<BodyEffects, CompilerError> {
    let budget = inputs.budget;
    let mut slots = SlotEffects::new_in(budget)?;
    loop {
        let Outcome {
            effects,
            slots: next_slots,
            slots_grew,
            calls,
            diagnostics,
            erased: _,
        } = walk_test(inputs, tables, analysis, index, slots, false, progress)?;
        replace_summary(budget, &mut analysis.tests[index], effects)?;
        slots = next_slots;
        discard_walk(budget, calls, diagnostics)?;
        if !slots_grew {
            break;
        }
    }
    let outcome = walk_test(inputs, tables, analysis, index, slots, true, progress)?;
    own_outcome(budget, outcome)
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

fn copy_dependencies(
    budget: &dyn Budget,
    calls: &OrderedSet<FnId>,
    analysis: &EffectAnalysis,
) -> Result<Vec<(FnId, FnEffects)>, CompilerError> {
    let mut output = sequence(budget, calls.len())?;
    for &callee in calls {
        budget.work(1)?;
        budget.nodes(2)?;
        let summary = analysis
            .fns
            .get(callee.0 as usize)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?
            .copy_in(budget)?;
        let record = RetirementPermit::new(budget, 2)?;
        output.push(record.create(|| (callee, summary)).into_inner());
    }
    budget.poll()?;
    Ok(output)
}

fn retire_effects(budget: &dyn Budget, effects: FnEffects) -> Result<(), CompilerError> {
    budget.work(effects.retirement_work_in(budget)?)?;
    Ok(())
}

fn walk_test(
    inputs: Inputs<'_>,
    tables: &[ModuleTables],
    analysis: &EffectAnalysis,
    index: usize,
    slots: SlotEffects,
    report: bool,
    progress: &mut Progress<'_>,
) -> Result<Outcome, CompilerError> {
    let info = &inputs.world.tests[index];
    let mut walker = inputs.walker(tables, info.module, analysis, report, slots)?;
    progress.enter(inputs.budget, inputs.world.fns.len() + index)?;
    walker.enter_test()?;
    walker.expr(info.body, Position::Value)?;
    walker.finish()
}

#[cfg(test)]
mod tests;
