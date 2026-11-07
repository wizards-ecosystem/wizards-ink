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
    #[cfg(test)]
    pub(super) fn new(checker: &mut Checker<'input>, enabled: bool) -> CheckResult<Self> {
        let prepared = PreparedTransaction::prepare_in(checker.budget, checker, enabled)?;
        Ok(prepared.open(checker))
    }

    #[cfg(test)]
    pub(super) fn candidate(checker: &mut Checker<'input>) -> CheckResult<Self> {
        let prepared = PreparedTransaction::candidate_in(checker.budget, checker)?;
        Ok(prepared.open(checker))
    }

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

#[cfg(test)]
pub(super) struct InferenceTransaction<'checker, 'input> {
    checker: &'checker mut Checker<'input>,
    transaction: Transaction<'input>,
}

#[cfg(test)]
impl<'checker, 'input> InferenceTransaction<'checker, 'input> {
    pub(super) fn new(checker: &'checker mut Checker<'input>, enabled: bool) -> CheckResult<Self> {
        let transaction = Transaction::new(checker, enabled)?;
        Ok(Self {
            checker,
            transaction,
        })
    }
    pub(super) fn candidate(checker: &'checker mut Checker<'input>) -> CheckResult<Self> {
        let transaction = Transaction::candidate(checker)?;
        Ok(Self {
            checker,
            transaction,
        })
    }
    pub(super) fn rollback(&mut self) -> CheckResult<()> {
        self.transaction.rollback(self.checker)
    }
    pub(super) fn commit(&mut self) -> CheckResult<()> {
        self.transaction.commit(self.checker)
    }
}

#[cfg(test)]
impl<'input> std::ops::Deref for InferenceTransaction<'_, 'input> {
    type Target = Checker<'input>;
    fn deref(&self) -> &Self::Target {
        self.checker
    }
}

#[cfg(test)]
impl std::ops::DerefMut for InferenceTransaction<'_, '_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.checker
    }
}

#[cfg(test)]
impl Drop for InferenceTransaction<'_, '_> {
    fn drop(&mut self) {
        self.transaction.restore(self.checker);
    }
}

#[cfg(test)]
mod tests;
