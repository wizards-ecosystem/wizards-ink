use crate::compiler_control::materialize::Budget;

use super::{CheckResult, Checker, Checkpoint, PreparedCheckpoint, probes};

pub(super) struct PreparedTransaction<'checkpoint> {
    checkpoint: Option<PreparedCheckpoint<'checkpoint>>,
    candidate: Option<probes::PreparedCandidate>,
}

impl<'checkpoint> PreparedTransaction<'checkpoint> {
    pub(super) fn prepare_in(
        checker: &Checker<'checkpoint>,
        budget: &dyn Budget,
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
        checker: &mut Checker<'checkpoint>,
        budget: &dyn Budget,
    ) -> CheckResult<Self> {
        let mut prepared = Self::prepare_in(checker, budget, true)?;
        prepared.candidate = Some(
            checker
                .probes
                .prepare_candidate(budget, &mut checker.resources.probes)?,
        );
        Ok(prepared)
    }

    pub(super) fn open(self, checker: &mut Checker<'checkpoint>) -> Transaction<'checkpoint> {
        let checkpoint = self
            .checkpoint
            .map(|prepared| checker.open_checkpoint(prepared));
        let enclosing_candidate = self
            .candidate
            .map(|candidate| checker.probes.enter_candidate(candidate));
        Transaction {
            checkpoint,
            enclosing_candidate,
        }
    }
}

pub(super) struct Transaction<'checkpoint> {
    checkpoint: Option<Checkpoint<'checkpoint>>,
    enclosing_candidate: Option<probes::SuspendedCandidate>,
}

impl<'checkpoint> Transaction<'checkpoint> {
    #[cfg(test)]
    pub(super) fn new(checker: &mut Checker<'checkpoint>, enabled: bool) -> CheckResult<Self> {
        let prepared = PreparedTransaction::prepare_in(checker, checker.budget, enabled)?;
        Ok(prepared.open(checker))
    }

    #[cfg(test)]
    pub(super) fn candidate(checker: &mut Checker<'checkpoint>) -> CheckResult<Self> {
        let prepared = PreparedTransaction::candidate_in(checker, checker.budget)?;
        Ok(prepared.open(checker))
    }

    pub(super) fn is_open(&self) -> bool {
        self.checkpoint.is_some()
    }

    pub(super) fn restore_after_stop(&mut self, checker: &mut Checker<'checkpoint>) {
        if let Some(checkpoint) = self.checkpoint.take() {
            if let Some(candidate) = self.enclosing_candidate.take() {
                checker.probes.restore_candidate(candidate);
            }
            checker.restore(checkpoint);
        }
    }

    pub(super) fn rollback(&mut self, checker: &mut Checker<'checkpoint>) -> CheckResult<()> {
        self.prepare_settlement(checker, true)?;
        self.restore_after_stop(checker);
        Ok(())
    }

    pub(super) fn commit(&mut self, checker: &mut Checker<'checkpoint>) -> CheckResult<()> {
        self.prepare_settlement(checker, false)?;
        if let Some(checkpoint) = self.checkpoint.take() {
            if let Some(candidate) = self.enclosing_candidate.take() {
                checker.probes.restore_candidate(candidate);
            }
            checker.commit(checkpoint);
            checker.probes.committed(checker.tables.active());
        }
        Ok(())
    }

    fn prepare_settlement(
        &self,
        checker: &Checker<'checkpoint>,
        rollback: bool,
    ) -> CheckResult<()> {
        if let Some(checkpoint) = &self.checkpoint {
            let work =
                checker.settlement_work(checkpoint, rollback, self.enclosing_candidate.as_ref())?;
            checker.budget.work(work)?;
        }
        Ok(())
    }
}

#[cfg(test)]
pub(super) struct InferenceTxn<'checker, 'input> {
    checker: &'checker mut Checker<'input>,
    transaction: Transaction<'input>,
}

#[cfg(test)]
impl<'checker, 'input> InferenceTxn<'checker, 'input> {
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
impl<'input> std::ops::Deref for InferenceTxn<'_, 'input> {
    type Target = Checker<'input>;
    fn deref(&self) -> &Self::Target {
        self.checker
    }
}

#[cfg(test)]
impl std::ops::DerefMut for InferenceTxn<'_, '_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.checker
    }
}

#[cfg(test)]
impl Drop for InferenceTxn<'_, '_> {
    fn drop(&mut self) {
        self.transaction.restore_after_stop(self.checker);
    }
}

#[cfg(test)]
mod tests;
