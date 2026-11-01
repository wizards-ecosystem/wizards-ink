mod dependencies;

use crate::ast;
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::diagnostics::new_edits;
use crate::compiler_control::materialize::{format_text, reserve_next, reserve_vec};
use crate::diagnostics::{Applicability, Severity};
use crate::span::Span;

use super::ModuleTables;
use super::infer::TableStorage;
use super::transaction::retire::{
    FixedRetirement, Retirement, add, admit, admit_fixed, prepare_diagnostic,
    push_diagnostic_fixit, scalars,
};
use super::types::ConstId;
use super::world::{STD_MODULES, World};

const OWNER_RETIREMENT: u64 = 1;
const EMPTY_DFS_RETIREMENT: u64 = 5;

#[derive(Debug)]
pub(super) struct ConstGraph {
    pub(super) dependencies: Vec<Vec<ConstId>>,
    pub(super) order: Vec<ConstId>,
}

impl Retirement for ConstGraph {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(OWNER_RETIREMENT)?;
        let work = add(
            budget,
            OWNER_RETIREMENT,
            self.dependencies.retirement_work_in(budget)?,
        )?;
        add(budget, work, self.order.retirement_work_in(budget)?)
    }
}

#[derive(Clone, Copy)]
enum VisitState {
    Unvisited,
    Visiting,
    Finished,
}

scalars!(VisitState);

struct Dfs {
    state: Vec<VisitState>,
    cycle_roots: Vec<bool>,
    order: Vec<ConstId>,
    order_capacity: u64,
    pending: Vec<(usize, usize)>,
    pending_capacity: u64,
}

impl Dfs {
    fn new(budget: &dyn Budget, count: usize) -> Result<Self, CompilerError> {
        budget.work(1)?;
        let mut dfs = admit(budget, EMPTY_DFS_RETIREMENT, || Self {
            state: Vec::new(),
            cycle_roots: Vec::new(),
            order: Vec::new(),
            order_capacity: 0,
            pending: Vec::new(),
            pending_capacity: 0,
        })?;
        reserve_vec(budget, &mut dfs.state, &mut 0, count)?;
        reserve_vec(budget, &mut dfs.cycle_roots, &mut 0, count)?;
        reserve_vec(budget, &mut dfs.order, &mut dfs.order_capacity, count)?;
        for _ in 0..count {
            budget.work(2)?;
            budget.nodes(2)?;
            let state = admit_fixed(budget, || VisitState::Unvisited)?;
            let cycle_root = admit_fixed(budget, || false)?;
            dfs.state.push(state);
            dfs.cycle_roots.push(cycle_root);
        }
        Ok(dfs)
    }

    fn visit(
        &mut self,
        budget: &dyn Budget,
        dependencies: &[Vec<ConstId>],
        node: usize,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        if !matches!(self.state[node], VisitState::Unvisited) {
            return Ok(());
        }
        budget.work(1)?;
        self.state[node] = VisitState::Visiting;
        push_scalar(
            budget,
            &mut self.pending,
            &mut self.pending_capacity,
            || (node, 0),
        )?;
        while !self.pending.is_empty() {
            budget.work(1)?;
            let (current, next) = *self.pending.last().expect("a constant graph frame");
            budget.work(1)?;
            if let Some(dependency) = dependencies[current].get(next) {
                let dependency = dependency.0 as usize;
                budget.work(1)?;
                match self.state[dependency] {
                    VisitState::Unvisited => {
                        budget.work(2)?;
                        self.pending.last_mut().expect("a parent constant frame").1 += 1;
                        self.state[dependency] = VisitState::Visiting;
                        push_scalar(
                            budget,
                            &mut self.pending,
                            &mut self.pending_capacity,
                            || (dependency, 0),
                        )?;
                    }
                    VisitState::Visiting => {
                        budget.work(2)?;
                        self.pending.last_mut().expect("a parent constant frame").1 += 1;
                        self.cycle_roots[dependency] = true;
                    }
                    VisitState::Finished => {
                        budget.work(1)?;
                        self.pending.last_mut().expect("a parent constant frame").1 += 1;
                    }
                }
                continue;
            }
            budget.work(1)?;
            let id = u32::try_from(current).map_err(|_| budget.overflow_error())?;
            let retirement = self
                .pending
                .last()
                .expect("a constant graph frame")
                .retirement_work_in(budget)?;
            budget.work(retirement)?;
            budget.work(1)?;
            self.pending.pop();
            self.state[current] = VisitState::Finished;
            push_scalar(budget, &mut self.order, &mut self.order_capacity, || {
                ConstId(id)
            })?;
        }
        Ok(())
    }

    fn finish(self, budget: &dyn Budget) -> Result<Vec<ConstId>, CompilerError> {
        budget.work(OWNER_RETIREMENT)?;
        let retirement = add(
            budget,
            OWNER_RETIREMENT,
            self.state.retirement_work_in(budget)?,
        )?;
        let retirement = add(
            budget,
            retirement,
            self.cycle_roots.retirement_work_in(budget)?,
        )?;
        let retirement = add(budget, retirement, self.pending.retirement_work_in(budget)?)?;
        budget.work(retirement)?;
        budget.poll()?;
        Ok(self.order)
    }
}

pub(super) fn check(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
) -> Result<ConstGraph, CompilerError> {
    budget.work(1)?;
    budget.nodes(1)?;
    let mut dependencies = owned_vec(budget)?;
    reserve_vec(budget, &mut dependencies, &mut 0, world.consts.len())?;
    for info in &world.consts {
        budget.work(1)?;
        let module = modules[info.module.0 as usize - STD_MODULES].1;
        dependencies.push(dependencies::collect(
            budget,
            world,
            info.module,
            module,
            info.value,
        )?);
    }
    let mut dfs = Dfs::new(budget, dependencies.len())?;
    for start in 0..dependencies.len() {
        budget.work(1)?;
        dfs.visit(budget, &dependencies, start)?;
    }
    for (index, cyclic) in dfs.cycle_roots.iter().enumerate() {
        budget.work(1)?;
        if !cyclic {
            continue;
        }
        budget.work(1)?;
        let info = &world.consts[index];
        let table = info.module.0 as usize - STD_MODULES;
        let producer = prepare_diagnostic(budget, Severity::Error, "const-cycle", info.span)?;
        let prepared = storage[table].prepare_diagnostic(budget, &mut tables[table].diagnostics)?;
        prepared.try_publish(producer, || {
            format_text(
                budget,
                format_args!("`{}` depends on itself through other constants", info.name),
            )
        })?;
    }
    let order = dfs.finish(budget)?;
    let graph = admit(budget, OWNER_RETIREMENT, || ConstGraph {
        dependencies,
        order,
    })?;
    budget.poll()?;
    Ok(graph)
}

pub(super) fn push_scalar<T: FixedRetirement>(
    budget: &dyn Budget,
    values: &mut Vec<T>,
    capacity: &mut u64,
    make: impl FnOnce() -> T,
) -> Result<(), CompilerError> {
    budget.work(1)?;
    budget.nodes(1)?;
    reserve_next(budget, values, capacity)?;
    values.push(admit_fixed(budget, make)?);
    Ok(())
}

fn owned_vec<T>(budget: &dyn Budget) -> Result<Vec<T>, CompilerError> {
    admit(budget, OWNER_RETIREMENT, Vec::new)
}

pub(super) fn linear_constant(
    budget: &dyn Budget,
    span: Span,
    name: &str,
    tables: &mut ModuleTables,
    storage: &TableStorage,
) -> Result<(), CompilerError> {
    let producer = prepare_diagnostic(budget, Severity::Error, "linear-constant", span)?;
    let prepared = storage.prepare_diagnostic(budget, &mut tables.diagnostics)?;
    let edits = new_edits(budget)?;
    let mut diagnostic = producer.create(format_args!(
        "`{name}` is a module-level binding, so its value must have `Copy`"
    ))?;
    if let Err(error) = push_diagnostic_fixit(
        budget,
        &mut diagnostic,
        &mut 0,
        format_args!("make it inside the function that consumes it"),
        edits,
        Applicability::MaybeIncorrect,
    ) {
        return diagnostic.finish_in(budget, Err(error));
    }
    prepared.publish(diagnostic)?;
    budget.poll()
}

#[cfg(test)]
mod tests;
