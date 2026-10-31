mod dependencies;

use crate::ast;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{Budget, format_text, reserve_vec};
use crate::diagnostics::Severity;

use super::ModuleTables;
use super::infer::TableStorage;
use super::transaction::retire::{
    FixedRetirement, Retirement, add, admit, admit_fixed, prepare_diagnostic,
};
use super::types::ConstId;
use super::world::{STD_MODULES, World};

const OWNER_RETIREMENT: u64 = 1;
const EMPTY_DFS_RETIREMENT: u64 = 5;

#[derive(Debug)]
pub(super) struct ConstGraph {
    pub(super) deps: Vec<Vec<ConstId>>,
    pub(super) order: Vec<ConstId>,
}

impl Retirement for ConstGraph {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(OWNER_RETIREMENT)?;
        let work = add(
            budget,
            OWNER_RETIREMENT,
            self.deps.retirement_work_in(budget)?,
        )?;
        add(budget, work, self.order.retirement_work_in(budget)?)
    }
}

struct Dfs {
    state: Vec<u8>,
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
            let state = admit_fixed(budget, || 0_u8)?;
            let cycle_root = admit_fixed(budget, || false)?;
            dfs.state.push(state);
            dfs.cycle_roots.push(cycle_root);
        }
        Ok(dfs)
    }

    fn visit(
        &mut self,
        budget: &dyn Budget,
        deps: &[Vec<ConstId>],
        node: usize,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        if self.state[node] != 0 {
            return Ok(());
        }
        budget.work(1)?;
        self.state[node] = 1;
        push(
            budget,
            &mut self.pending,
            &mut self.pending_capacity,
            || (node, 0),
        )?;
        while !self.pending.is_empty() {
            budget.work(1)?;
            let (current, next) = *self.pending.last().expect("a constant graph frame");
            budget.work(1)?;
            if let Some(dep) = deps[current].get(next) {
                let dep = dep.0 as usize;
                budget.work(1)?;
                match self.state[dep] {
                    0 => {
                        budget.work(2)?;
                        self.pending.last_mut().expect("a parent constant frame").1 += 1;
                        self.state[dep] = 1;
                        push(
                            budget,
                            &mut self.pending,
                            &mut self.pending_capacity,
                            || (dep, 0),
                        )?;
                    }
                    1 => {
                        budget.work(2)?;
                        self.pending.last_mut().expect("a parent constant frame").1 += 1;
                        self.cycle_roots[dep] = true;
                    }
                    2 => {
                        budget.work(1)?;
                        self.pending.last_mut().expect("a parent constant frame").1 += 1;
                    }
                    _ => unreachable!("a constant visit state"),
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
            self.state[current] = 2;
            push(budget, &mut self.order, &mut self.order_capacity, || {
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
    let mut deps = vector(budget)?;
    reserve_vec(budget, &mut deps, &mut 0, world.consts.len())?;
    for info in &world.consts {
        budget.work(1)?;
        let module = modules[info.module.0 as usize - STD_MODULES].1;
        deps.push(dependencies::collect(
            budget,
            world,
            info.module,
            module,
            info.value,
        )?);
    }
    let mut dfs = Dfs::new(budget, deps.len())?;
    for start in 0..deps.len() {
        budget.work(1)?;
        dfs.visit(budget, &deps, start)?;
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
    let graph = admit(budget, OWNER_RETIREMENT, || ConstGraph { deps, order })?;
    budget.poll()?;
    Ok(graph)
}

pub(super) fn push<T: FixedRetirement>(
    budget: &dyn Budget,
    values: &mut Vec<T>,
    capacity: &mut u64,
    make: impl FnOnce() -> T,
) -> Result<(), CompilerError> {
    budget.work(1)?;
    budget.nodes(1)?;
    let required = values
        .len()
        .checked_add(1)
        .ok_or_else(|| budget.overflow_error())?;
    reserve_vec(budget, values, capacity, required)?;
    values.push(admit_fixed(budget, make)?);
    Ok(())
}

fn vector<T>(budget: &dyn Budget) -> Result<Vec<T>, CompilerError> {
    admit(budget, OWNER_RETIREMENT, Vec::new)
}

#[cfg(test)]
mod tests;
