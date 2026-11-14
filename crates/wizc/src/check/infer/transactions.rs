use crate::compiler_control::CompilerUsage;
use crate::compiler_control::budget::Budget;

use super::{CheckResult, Checker, Checkpoint, PreparedCheckpoint, probes};

pub(super) struct PreparedTransaction<'input> {
    checkpoint: Option<PreparedCheckpoint<'input>>,
    candidate: Option<probes::PreparedCandidate>,
}

impl<'input> PreparedTransaction<'input> {
    pub(super) fn prepare_in(
        budget: &dyn Budget,
        checker: &Checker<'input>,
        enabled: bool,
    ) -> CheckResult<Self> {
        budget.work(1)?;
        budget.nodes(1)?;
        Ok(Self {
            checkpoint: enabled
                .then(|| checker.prepare_checkpoint_in(budget))
                .transpose()?,
            candidate: None,
        })
    }

    pub(super) fn candidate_in(
        budget: &dyn Budget,
        checker: &mut Checker<'input>,
    ) -> CheckResult<Self> {
        let mut prepared = Self::prepare_in(budget, checker, true)?;
        prepared.candidate = Some(probes::Probes::prepare_candidate(
            budget,
            &mut checker.resources.probes,
        )?);
        Ok(prepared)
    }

    pub(super) fn open(self, checker: &mut Checker<'input>) -> Transaction<'input> {
        let checkpoint = self
            .checkpoint
            .map(|prepared| checker.open_checkpoint(prepared));
        if checkpoint.is_some() {
            checker.budget.enter_speculation();
        }
        let enclosing_candidate = self
            .candidate
            .map(|candidate| checker.probes.enter_candidate(candidate));
        Transaction {
            checkpoint,
            enclosing_candidate,
            diagnostics_before: checker.tables.diagnostics.len(),
        }
    }
}

pub(super) struct Transaction<'input> {
    checkpoint: Option<Checkpoint<'input>>,
    enclosing_candidate: Option<probes::SuspendedCandidate>,
    diagnostics_before: usize,
}

impl<'input> Transaction<'input> {
    pub(super) fn is_open(&self) -> bool {
        self.checkpoint.is_some()
    }

    pub(super) fn restore(&mut self, checker: &mut Checker<'input>) {
        if let Some(checkpoint) = self.checkpoint.take() {
            if let Some(candidate) = self.enclosing_candidate.take() {
                checker.probes.restore_candidate(candidate);
            }
            checker.restore(checkpoint);
            checker.budget.leave_speculation();
        }
    }

    pub(super) fn rollback(&mut self, checker: &mut Checker<'input>) -> CheckResult<()> {
        self.prepare_settlement(checker, true)?;
        self.restore(checker);
        Ok(())
    }

    pub(super) fn commit(&mut self, checker: &mut Checker<'input>) -> CheckResult<()> {
        self.prepare_settlement(checker, false)?;
        if let Some(checkpoint) = self.checkpoint.take() {
            if let Some(candidate) = self.enclosing_candidate.take() {
                checker.probes.restore_candidate(candidate);
            }
            checker.commit(checkpoint);
            checker.probes.committed(checker.tables.active());
            checker.budget.leave_speculation();
        }
        Ok(())
    }

    fn prepare_settlement(&self, checker: &Checker<'input>, rollback: bool) -> CheckResult<()> {
        if let Some(checkpoint) = &self.checkpoint {
            let work =
                checker.settlement_work(checkpoint, rollback, self.enclosing_candidate.as_ref())?;
            checker.budget.work(work)?;
            let kept = checker.tables.diagnostics.len() - self.diagnostics_before;
            if !rollback && !checker.budget.encloses_speculation() && kept != 0 {
                checker.budget.charge(CompilerUsage {
                    diagnostics: u64::try_from(kept)
                        .map_err(|_| checker.budget.overflow_error())?,
                    ..CompilerUsage::default()
                })?;
            }
        }
        Ok(())
    }
}
