use crate::ast::ExprId;
use crate::check::types::{FnId, ModuleId};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

use super::{ReachEdge, ReachStep, Segment, Stack, Workspace};

impl Workspace<'_> {
    pub(in crate::check::determinism) fn reach_init(
        &mut self,
        budget: &dyn Budget,
        count: usize,
    ) -> Result<(), CompilerError> {
        for _ in 0..count {
            budget.work(1)?;
            self.reaches.push_shallow(budget, || false)?;
        }
        budget.poll()
    }

    pub(in crate::check::determinism) fn reach_mark(
        &mut self,
        budget: &dyn Budget,
        function: usize,
    ) -> Result<bool, CompilerError> {
        budget.work(1)?;
        budget.poll()?;
        let value = self
            .reaches
            .values
            .get_mut(function)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let changed = !*value;
        *value = true;
        Ok(changed)
    }

    pub(in crate::check::determinism) fn reaches(&self, function: FnId) -> bool {
        self.reaches.values[function.0 as usize]
    }

    pub(in crate::check::determinism) fn reach_edge(
        &mut self,
        budget: &dyn Budget,
        caller: usize,
        callee: FnId,
    ) -> Result<(), CompilerError> {
        self.reach_edges
            .push_shallow(budget, || ReachEdge { caller, callee })?;
        Ok(())
    }

    pub(in crate::check::determinism) fn propagate_reach(
        &mut self,
        budget: &dyn Budget,
    ) -> Result<(), CompilerError> {
        let count =
            u64::try_from(self.reach_edges.values.len()).map_err(|_| budget.overflow_error())?;
        budget.sort(count, 12)?;
        budget.poll()?;
        self.reach_edges
            .values
            .sort_unstable_by_key(|edge| (edge.callee.0, edge.caller));

        let before = self.reach_edges.values.len();
        let mut retained = 0usize;
        for index in 0..before {
            budget.work(1)?;
            if index == 0
                || (
                    self.reach_edges.values[index - 1].callee.0,
                    self.reach_edges.values[index - 1].caller,
                ) != (
                    self.reach_edges.values[index].callee.0,
                    self.reach_edges.values[index].caller,
                )
            {
                retained = retained
                    .checked_add(1)
                    .ok_or_else(|| budget.overflow_error())?;
            }
        }
        let removed = before
            .checked_sub(retained)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        budget.work(u64::try_from(removed).map_err(|_| budget.overflow_error())?)?;
        budget.poll()?;
        self.reach_edges
            .values
            .dedup_by_key(|edge| (edge.callee.0, edge.caller));
        debug_assert_eq!(self.reach_edges.values.len(), retained);

        let mut pending = Stack::new(budget)?;
        let result = (|| {
            for function in 0..self.reaches.values.len() {
                budget.work(1)?;
                if self.reaches.values[function] {
                    pending.push(budget, function)?;
                }
            }
            while let Some(callee) = pending.pop(budget)? {
                let range = self.reach_edge_range(budget, callee)?;
                for index in range.start..range.end(budget)? {
                    budget.work(1)?;
                    let edge = self.reach_edges.values[index];
                    if edge.callee.0 as usize != callee || edge.caller >= self.reaches.values.len()
                    {
                        return Err(budget.stop_error(CompilerError::Invalidated));
                    }
                    if !self.reaches.values[edge.caller] {
                        self.reaches.values[edge.caller] = true;
                        pending.push(budget, edge.caller)?;
                    }
                }
            }
            budget.poll()
        })();
        pending.finish(budget, result)
    }

    pub(in crate::check::determinism) fn reach_push(
        &mut self,
        budget: &dyn Budget,
        module: ModuleId,
        expr: ExprId,
    ) -> Result<(), CompilerError> {
        self.reach_pending
            .push_shallow(budget, || ReachStep { module, expr })?;
        Ok(())
    }

    pub(in crate::check::determinism) fn reach_pop(
        &mut self,
        budget: &dyn Budget,
    ) -> Result<Option<(ModuleId, ExprId)>, CompilerError> {
        self.reach_pending
            .pop_shallow(budget)
            .map(|step| step.map(|step| (step.module, step.expr)))
    }

    fn reach_edge_range(
        &self,
        budget: &dyn Budget,
        callee: usize,
    ) -> Result<Segment, CompilerError> {
        let callee = u32::try_from(callee).map_err(|_| budget.overflow_error())?;
        let bound = |upper: bool| -> Result<usize, CompilerError> {
            let mut low = 0usize;
            let mut high = self.reach_edges.values.len();
            while low < high {
                budget.work(1)?;
                let middle = low + (high - low) / 2;
                let found = self.reach_edges.values[middle].callee.0;
                if found < callee || (upper && found == callee) {
                    low = middle + 1;
                } else {
                    high = middle;
                }
            }
            Ok(low)
        };
        let start = bound(false)?;
        let end = bound(true)?;
        budget.poll()?;
        Ok(Segment {
            start,
            len: end
                .checked_sub(start)
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?,
        })
    }
}
