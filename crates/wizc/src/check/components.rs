use crate::check::effects::OrderedSet;
use crate::check::transaction::retire::{self, Retirement, admit, record};
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{RetirementPermit, reserve_next, reserve_vec};
use crate::compiler_control::{CompilerError, logical_capacity_growth};

pub(super) struct Components {
    pub(super) members: Vec<Vec<usize>>,
    pub(super) owners: Vec<usize>,
    pub(super) callers: Vec<Vec<usize>>,
}

impl Retirement for Components {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        record(budget, [&self.members, &self.owners, &self.callers])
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

pub(super) fn strongly_connected<T: Copy>(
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

pub(super) fn sequence<T>(budget: &dyn Budget, count: usize) -> Result<Vec<T>, CompilerError> {
    budget.nodes(1)?;
    let mut values = admit(budget, 1, Vec::new)?;
    reserve_vec(budget, &mut values, &mut 0, count)?;
    Ok(values)
}

pub(super) fn pop_index(
    budget: &dyn Budget,
    values: &mut Vec<usize>,
) -> Result<Option<usize>, CompilerError> {
    budget.work(1 + u64::from(!values.is_empty()))?;
    budget.poll()?;
    Ok(values.pop())
}

fn push_index(
    budget: &dyn Budget,
    values: &mut Vec<usize>,
    capacity: &mut u64,
    value: usize,
) -> Result<(), CompilerError> {
    reserve_next(budget, values, capacity)?;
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
        reserve_next(budget, &mut members, &mut member_capacity)?;
        budget.work(1)?;
        budget.poll()?;
        members.push(group.values);
    }
    Ok(members)
}
