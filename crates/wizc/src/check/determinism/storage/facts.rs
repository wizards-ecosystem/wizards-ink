use std::cmp::Ordering;

use crate::ast::ExprId;
use crate::check::determinism::{LoopAt, ScopeFacts, Site, TaskOwner};
use crate::check::types::ModuleId;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

use super::{
    CanonicalCandidates, CarriedFact, ChannelFact, ChannelId, ChannelRole, ContextId, DriverFact,
    EnvId, RetirementFact, Segment, Stack, UnknownFact, UnknownKind, ValueId, Workspace,
};

impl Workspace<'_> {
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
            (
                &mut facts.carried,
                mark.carried,
                self.carried_facts.values.len(),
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
        self.carried_facts
            .values
            .truncate(facts.carried.end(budget)?);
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

    /// Whether a channel is allocated inside the loop: directly, or by a call the loop makes.
    pub(super) fn loop_fresh(
        &self,
        budget: &dyn Budget,
        channel: ChannelId,
        of: LoopAt,
    ) -> Result<bool, CompilerError> {
        budget.work(1)?;
        let ChannelId::Created { site, context } = channel else {
            return Ok(false);
        };
        let Some(anchor) = self.site_within(budget, site, context, of.context)? else {
            return Ok(false);
        };
        let body = of.body;
        Ok(anchor.module == body.module && body.start <= anchor.start && anchor.end <= body.end)
    }

    pub(in crate::check::determinism) fn fact_carried(
        &mut self,
        budget: &dyn Budget,
        facts: &mut ScopeFacts,
        entry: EnvId,
        head: EnvId,
        first_bound: Option<u32>,
        of: LoopAt,
    ) -> Result<(), CompilerError> {
        let mut held = Stack::new(budget)?;
        let collected = self.collect_carried(budget, entry, head, first_bound, of, &mut held);
        let result = collected.and_then(|()| {
            while let Some(channel) = held.pop(budget)? {
                let end = facts.carried.end(budget)?;
                if end != self.carried_facts.values.len() {
                    return Err(budget.stop_error(CompilerError::Invalidated));
                }
                self.carried_facts
                    .push_tail_segment(budget, &mut facts.carried, || CarriedFact {
                        channel,
                        body: of.body,
                    })?;
            }
            Ok(())
        });
        held.finish(budget, result)
    }

    /// Whether each repeat of the plural `owner` gets its own `channel`.
    pub(in crate::check::determinism) fn fresh_per_task(
        &self,
        budget: &dyn Budget,
        facts: ScopeFacts,
        channel: ChannelId,
        owner: TaskOwner,
    ) -> Result<bool, CompilerError> {
        let TaskOwner::SpawnMany { of, activation, .. } = owner else {
            return Ok(true);
        };
        if let Some(of) = of
            && (!self.loop_fresh(budget, channel, of)?
                || self.carried(budget, facts, channel, of)?)
        {
            return Ok(false);
        }
        if activation.is_none() {
            return Ok(true);
        }
        let ChannelId::Created { context, .. } = channel else {
            return Ok(false);
        };
        self.context_extends(budget, context, activation)
    }

    fn carried(
        &self,
        budget: &dyn Budget,
        facts: ScopeFacts,
        channel: ChannelId,
        of: LoopAt,
    ) -> Result<bool, CompilerError> {
        for index in 0..facts.carried.len {
            budget.work(1)?;
            let fact = self.carried_facts.values[facts.carried.start + index];
            if fact.body == of.body
                && self.channel_cmp(budget, fact.channel, channel)? == Ordering::Equal
            {
                return Ok(true);
            }
        }
        Ok(false)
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
            carried: Segment {
                start: self.carried_facts.values.len(),
                len: 0,
            },
        }
    }

    pub(in crate::check::determinism) fn fact_driver(
        &mut self,
        budget: &dyn Budget,
        facts: &mut ScopeFacts,
        owner: TaskOwner,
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
        owner: TaskOwner,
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
            candidates.dedup_by(budget, |left, right| {
                Ok(self.owner_cmp(budget, left.owner, right.owner)? == Ordering::Equal)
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

    pub(in crate::check::determinism) fn owner_cmp(
        &self,
        budget: &dyn Budget,
        left: TaskOwner,
        right: TaskOwner,
    ) -> Result<Ordering, CompilerError> {
        budget.work(1)?;
        let (left_rank, left_site, left_of, left_context) = owner_key(left);
        let (right_rank, right_site, right_of, right_context) = owner_key(right);
        match (left_rank, left_site, left_of).cmp(&(right_rank, right_site, right_of)) {
            Ordering::Equal => self.context_cmp(budget, left_context, right_context),
            ordering => Ok(ordering),
        }
    }
}

fn owner_key(owner: TaskOwner) -> (u8, Site, Option<Site>, ContextId) {
    match owner {
        TaskOwner::Scope(site) => (0, site, None, None),
        TaskOwner::Spawn { site, context } => (1, site, None, context),
        TaskOwner::SpawnMany {
            site, of, context, ..
        } => (2, site, of.map(|of| of.body), context),
    }
}
