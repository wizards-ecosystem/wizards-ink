use std::cmp::Ordering;

use crate::ast::ExprId;
use crate::check::determinism::{Owner, ScopeFacts, Site};
use crate::check::types::{FnId, ModuleId};
use crate::compiler_control::materialize::{Budget, RetirementPermit};
use crate::compiler_control::{CompilerError, materialize};

use super::{
    CanonicalCandidates, ChannelFact, ChannelFormula, ChannelId, ChannelRole, CleanupLeaf,
    DriverFact, ReachEdge, ReachStep, RetirementFact, Segment, Stack, UnknownFact, UnknownKind,
    ValueId, Workspace,
};

impl<'paths> Workspace<'paths> {
    /// Cuts the facts back to the lengths of `mark`, dropping what an unsettled loop turn recorded.
    pub(in crate::check::determinism) fn facts_rewind(
        &mut self,
        budget: &dyn Budget,
        facts: &mut ScopeFacts,
        mark: ScopeFacts,
    ) -> Result<(), CompilerError> {
        for (segment, kept, len) in [
            (
                &mut facts.drivers,
                mark.drivers,
                self.driver_facts.values.len(),
            ),
            (
                &mut facts.channels,
                mark.channels,
                self.channel_facts.values.len(),
            ),
            (
                &mut facts.retirements,
                mark.retirements,
                self.retirement_facts.values.len(),
            ),
            (
                &mut facts.unknown,
                mark.unknown,
                self.unknown_facts.values.len(),
            ),
        ] {
            budget.work(1)?;
            if segment.start != kept.start || segment.end(budget)? != len || kept.len > segment.len
            {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
            segment.len = kept.len;
        }
        self.driver_facts
            .values
            .truncate(facts.drivers.end(budget)?);
        self.channel_facts
            .values
            .truncate(facts.channels.end(budget)?);
        self.retirement_facts
            .values
            .truncate(facts.retirements.end(budget)?);
        self.unknown_facts
            .values
            .truncate(facts.unknown.end(budget)?);
        budget.poll()
    }

    pub(in crate::check::determinism) fn diagnostic_logged(
        &mut self,
        budget: &dyn Budget,
        module: ModuleId,
    ) -> Result<(), CompilerError> {
        self.diagnostic_log
            .push_shallow(budget, || module)
            .map(|_| ())
    }

    pub(in crate::check::determinism) fn diagnostic_log_len(&self) -> usize {
        self.diagnostic_log.values.len()
    }

    pub(in crate::check::determinism) fn diagnostic_log_pop(
        &mut self,
        budget: &dyn Budget,
    ) -> Result<Option<ModuleId>, CompilerError> {
        self.diagnostic_log.pop_shallow(budget)
    }

    pub(in crate::check::determinism) fn formula(&self, id: usize) -> ChannelFormula {
        self.formulas.values[id]
    }

    pub(in crate::check::determinism) fn formula_params(&self, formula: ChannelFormula) -> &[u32] {
        &self.formula_params.values[formula.params.start..formula.params.start + formula.params.len]
    }

    #[cfg(test)]
    pub(in crate::check::determinism) fn emit_canonical_formula(
        &mut self,
        budget: &dyn Budget,
        always: bool,
        params: &[u32],
    ) -> Result<usize, CompilerError> {
        for pair in params.windows(2) {
            budget.work(1)?;
            if pair[0] >= pair[1] {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
        }
        budget.poll()?;
        let start = self.formula_params.values.len();
        for param in params.iter().copied() {
            budget.work(1)?;
            self.formula_params.push_shallow(budget, || param)?;
        }
        let stored = self.formula_params.segment_from(budget, start)?;
        self.formulas.push_shallow(budget, || ChannelFormula {
            always,
            params: stored,
        })
    }

    pub(in crate::check::determinism) fn publish_channel_shapes(
        &mut self,
        budget: &dyn Budget,
        params: &[u32],
        formulas: &[ChannelFormula],
        struct_count: usize,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        if !self.formula_params.values.is_empty()
            || !self.formulas.values.is_empty()
            || !self.struct_shapes.values.is_empty()
            || !self.enum_shapes.values.is_empty()
            || struct_count > formulas.len()
        {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }

        let mut cursor = 0usize;
        for formula in formulas {
            budget.work(1)?;
            if formula.params.start != cursor {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
            let end = formula.params.end(budget)?;
            if end > params.len() {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
            for pair in params[formula.params.start..end].windows(2) {
                budget.work(1)?;
                if pair[0] >= pair[1] {
                    return Err(budget.stop_error(CompilerError::Invalidated));
                }
            }
            cursor = end;
        }
        if cursor != params.len() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        budget.poll()?;

        let mut param_capacity = self.formula_params.capacity;
        materialize::reserve_vec(
            budget,
            &mut self.formula_params.values,
            &mut param_capacity,
            params.len(),
        )?;
        let mut formula_capacity = self.formulas.capacity;
        materialize::reserve_vec(
            budget,
            &mut self.formulas.values,
            &mut formula_capacity,
            formulas.len(),
        )?;
        let mut struct_capacity = self.struct_shapes.capacity;
        materialize::reserve_vec(
            budget,
            &mut self.struct_shapes.values,
            &mut struct_capacity,
            struct_count,
        )?;
        let enum_count = formulas
            .len()
            .checked_sub(struct_count)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let mut enum_capacity = self.enum_shapes.capacity;
        materialize::reserve_vec(
            budget,
            &mut self.enum_shapes.values,
            &mut enum_capacity,
            enum_count,
        )?;

        let param_count = u64::try_from(params.len()).map_err(|_| budget.overflow_error())?;
        let formula_count = u64::try_from(formulas.len()).map_err(|_| budget.overflow_error())?;
        let nodes = formula_count
            .checked_mul(2)
            .and_then(|count| count.checked_add(param_count))
            .ok_or_else(|| budget.overflow_error())?;
        budget.nodes(nodes)?;
        let permit = RetirementPermit::new(budget, nodes)?;
        budget.work(nodes)?;
        budget.poll()?;

        permit
            .create(|| {
                self.formula_params.values.extend_from_slice(params);
                self.formulas.values.extend_from_slice(formulas);
                self.struct_shapes.values.extend(0..struct_count);
                self.enum_shapes.values.extend(struct_count..formulas.len());
                self.formula_params.capacity = param_capacity;
                self.formulas.capacity = formula_capacity;
                self.struct_shapes.capacity = struct_capacity;
                self.enum_shapes.capacity = enum_capacity;
            })
            .into_inner();
        Ok(())
    }

    pub(in crate::check::determinism) fn cleanup_start(&self) -> usize {
        self.cleanup_leaves.values.len()
    }

    pub(in crate::check::determinism) fn push_cleanup_leaf(
        &mut self,
        budget: &dyn Budget,
        leaf: CleanupLeaf<'paths>,
    ) -> Result<(), CompilerError> {
        self.cleanup_leaves.push_shallow(budget, || leaf)?;
        Ok(())
    }

    pub(in crate::check::determinism) fn cleanup_segment(
        &self,
        budget: &dyn Budget,
        start: usize,
    ) -> Result<Segment, CompilerError> {
        self.cleanup_leaves.segment_from(budget, start)
    }

    pub(in crate::check::determinism) fn cleanup_leaf(
        &self,
        segment: Segment,
        index: usize,
    ) -> CleanupLeaf<'paths> {
        self.cleanup_leaves.values[segment.start + index]
    }

    pub(in crate::check::determinism) fn loop_fresh(
        &self,
        budget: &dyn Budget,
        channel: ChannelId,
        of: Site,
    ) -> Result<bool, CompilerError> {
        budget.work(1)?;
        let ChannelId::Created { site, context } = channel else {
            return Ok(false);
        };
        let anchor = self.context_anchor(context).unwrap_or(site);
        Ok(anchor.module == of.module && of.start <= anchor.start && anchor.end <= of.end)
    }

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

    pub(in crate::check::determinism) fn facts_start(
        &self,
        module: ModuleId,
        scope: Site,
        body: ExprId,
    ) -> ScopeFacts {
        ScopeFacts {
            module,
            scope,
            body,
            drivers: Segment {
                start: self.driver_facts.values.len(),
                len: 0,
            },
            channels: Segment {
                start: self.channel_facts.values.len(),
                len: 0,
            },
            retirements: Segment {
                start: self.retirement_facts.values.len(),
                len: 0,
            },
            unknown: Segment {
                start: self.unknown_facts.values.len(),
                len: 0,
            },
        }
    }

    pub(in crate::check::determinism) fn fact_driver(
        &mut self,
        budget: &dyn Budget,
        facts: &mut ScopeFacts,
        owner: Owner,
        operation: Site,
    ) -> Result<(), CompilerError> {
        let end = facts.drivers.end(budget)?;
        if end != self.driver_facts.values.len() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        self.driver_facts
            .push_tail_segment(budget, &mut facts.drivers, || DriverFact {
                owner,
                operation,
            })
    }

    pub(in crate::check::determinism) fn fact_channel(
        &mut self,
        budget: &dyn Budget,
        facts: &mut ScopeFacts,
        value: ValueId,
        owner: Owner,
        operation: Site,
        role: ChannelRole,
    ) -> Result<(), CompilerError> {
        let (direct, unknown) = self.value_direct(budget, value)?;
        if unknown || direct.len == 0 {
            self.fact_unknown(budget, facts, UnknownKind::Channel, operation)?;
        }
        for index in 0..direct.len {
            budget.work(1)?;
            let candidate = ChannelFact {
                channel: self.direct_channel(direct, index),
                owner,
                operation,
                role,
            };
            let end = facts.channels.end(budget)?;
            if end != self.channel_facts.values.len() {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
            self.channel_facts
                .push_tail_segment(budget, &mut facts.channels, || candidate)?;
        }
        Ok(())
    }

    pub(in crate::check::determinism) fn fact_retirement(
        &mut self,
        budget: &dyn Budget,
        facts: &mut ScopeFacts,
        fact: RetirementFact,
    ) -> Result<(), CompilerError> {
        self.retirement_facts
            .push_tail_segment(budget, &mut facts.retirements, || fact)
    }

    pub(in crate::check::determinism) fn fact_unknown(
        &mut self,
        budget: &dyn Budget,
        facts: &mut ScopeFacts,
        kind: UnknownKind,
        site: Site,
    ) -> Result<(), CompilerError> {
        let candidate = UnknownFact { kind, site };
        let end = facts.unknown.end(budget)?;
        if end != self.unknown_facts.values.len() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        self.unknown_facts
            .push_tail_segment(budget, &mut facts.unknown, || candidate)
    }

    pub(in crate::check::determinism) fn canonicalize_facts(
        &mut self,
        budget: &dyn Budget,
        facts: &mut ScopeFacts,
    ) -> Result<(), CompilerError> {
        self.canonicalize_driver_facts(budget, facts)?;
        self.canonicalize_channel_facts(budget, facts)?;
        self.canonicalize_unknown_facts(budget, facts)
    }

    pub(in crate::check::determinism) fn driver_fact(
        &self,
        facts: ScopeFacts,
        index: usize,
    ) -> DriverFact {
        self.driver_facts.values[facts.drivers.start + index]
    }

    pub(in crate::check::determinism) fn channel_fact(
        &self,
        facts: ScopeFacts,
        index: usize,
    ) -> ChannelFact {
        self.channel_facts.values[facts.channels.start + index]
    }

    pub(in crate::check::determinism) fn retirement_fact(
        &self,
        facts: ScopeFacts,
        index: usize,
    ) -> RetirementFact {
        self.retirement_facts.values[facts.retirements.start + index]
    }

    pub(in crate::check::determinism) fn unknown_fact(
        &self,
        facts: ScopeFacts,
        index: usize,
    ) -> UnknownFact {
        self.unknown_facts.values[facts.unknown.start + index]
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

    fn canonicalize_driver_facts(
        &mut self,
        budget: &dyn Budget,
        facts: &mut ScopeFacts,
    ) -> Result<(), CompilerError> {
        if facts.drivers.end(budget)? != self.driver_facts.values.len() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        let mut candidates = CanonicalCandidates::new(budget)?;
        let result = (|| {
            for index in 0..facts.drivers.len {
                budget.work(1)?;
                candidates.push(
                    budget,
                    self.driver_facts.values[facts.drivers.start + index],
                )?;
            }
            candidates.sort_by(budget, |left, right| {
                self.owner_cmp(budget, left.owner, right.owner)
            })?;
            candidates.dedup_by(budget, |left, right| Ok(left.owner == right.owner))?;
            candidates.retirement_work(budget)
        })();
        let retirement = match result {
            Ok(retirement) => retirement,
            Err(error) => return candidates.finish(budget, Err(error)),
        };
        if let Err(error) = budget.work(retirement).and_then(|()| budget.poll()) {
            return candidates.finish(budget, Err(error));
        }
        for index in 0..candidates.len() {
            self.driver_facts.values[facts.drivers.start + index] =
                candidates.get(index).expect("canonical driver fact");
        }
        self.driver_facts
            .values
            .truncate(facts.drivers.start + candidates.len());
        facts.drivers.len = candidates.len();
        drop(candidates);
        Ok(())
    }

    fn canonicalize_channel_facts(
        &mut self,
        budget: &dyn Budget,
        facts: &mut ScopeFacts,
    ) -> Result<(), CompilerError> {
        if facts.channels.end(budget)? != self.channel_facts.values.len() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        let mut candidates = CanonicalCandidates::new(budget)?;
        let result = (|| {
            for index in 0..facts.channels.len {
                budget.work(1)?;
                candidates.push(
                    budget,
                    self.channel_facts.values[facts.channels.start + index],
                )?;
            }
            candidates.sort_by(budget, |left, right| {
                self.channel_fact_cmp(budget, left, right)
            })?;
            candidates.dedup_by(budget, |left, right| {
                Ok(self.channel_fact_cmp(budget, left, right)? == Ordering::Equal)
            })?;
            candidates.retirement_work(budget)
        })();
        let retirement = match result {
            Ok(retirement) => retirement,
            Err(error) => return candidates.finish(budget, Err(error)),
        };
        if let Err(error) = budget.work(retirement).and_then(|()| budget.poll()) {
            return candidates.finish(budget, Err(error));
        }
        for index in 0..candidates.len() {
            self.channel_facts.values[facts.channels.start + index] =
                candidates.get(index).expect("canonical channel fact");
        }
        self.channel_facts
            .values
            .truncate(facts.channels.start + candidates.len());
        facts.channels.len = candidates.len();
        drop(candidates);
        Ok(())
    }

    fn canonicalize_unknown_facts(
        &mut self,
        budget: &dyn Budget,
        facts: &mut ScopeFacts,
    ) -> Result<(), CompilerError> {
        if facts.unknown.end(budget)? != self.unknown_facts.values.len() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        let mut candidates = CanonicalCandidates::new(budget)?;
        let result = (|| {
            for index in 0..facts.unknown.len {
                budget.work(1)?;
                candidates.push(
                    budget,
                    self.unknown_facts.values[facts.unknown.start + index],
                )?;
            }
            candidates.sort_by(budget, |left, right| {
                budget.work(1)?;
                Ok((left.kind as u8, left.site).cmp(&(right.kind as u8, right.site)))
            })?;
            candidates.dedup_by(budget, |left, right| {
                budget.work(1)?;
                Ok(left.kind == right.kind && left.site == right.site)
            })?;
            candidates.retirement_work(budget)
        })();
        let retirement = match result {
            Ok(retirement) => retirement,
            Err(error) => return candidates.finish(budget, Err(error)),
        };
        if let Err(error) = budget.work(retirement).and_then(|()| budget.poll()) {
            return candidates.finish(budget, Err(error));
        }
        for index in 0..candidates.len() {
            self.unknown_facts.values[facts.unknown.start + index] =
                candidates.get(index).expect("canonical unknown fact");
        }
        self.unknown_facts
            .values
            .truncate(facts.unknown.start + candidates.len());
        facts.unknown.len = candidates.len();
        drop(candidates);
        Ok(())
    }

    fn owner_cmp(
        &self,
        budget: &dyn Budget,
        left: Owner,
        right: Owner,
    ) -> Result<Ordering, CompilerError> {
        budget.work(1)?;
        Ok(left.cmp(&right))
    }

    fn channel_fact_cmp(
        &self,
        budget: &dyn Budget,
        left: ChannelFact,
        right: ChannelFact,
    ) -> Result<Ordering, CompilerError> {
        match self.channel_cmp(budget, left.channel, right.channel)? {
            Ordering::Equal => match left.role.cmp(&right.role) {
                Ordering::Equal => self.owner_cmp(budget, left.owner, right.owner),
                ordering => Ok(ordering),
            },
            ordering => Ok(ordering),
        }
    }
}
