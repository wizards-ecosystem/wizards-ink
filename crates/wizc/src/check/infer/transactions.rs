use super::*;
#[cfg(test)]
use std::ops::{Deref, DerefMut};

#[cfg(test)]
mod tests;

pub(super) struct PreparedTransaction<'a> {
    checkpoint: Option<PreparedCheckpoint<'a>>,
    candidate: Option<probes::PreparedCandidate>,
}

impl<'a> PreparedTransaction<'a> {
    pub(super) fn prepare_in(
        checker: &Checker<'a>,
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
        checker: &mut Checker<'a>,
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

    pub(super) fn open(self, checker: &mut Checker<'a>) -> Transaction<'a> {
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

pub(super) struct Transaction<'a> {
    checkpoint: Option<Checkpoint<'a>>,
    enclosing_candidate: Option<probes::SuspendedCandidate>,
}

impl<'a> Transaction<'a> {
    #[cfg(test)]
    pub(super) fn new(checker: &mut Checker<'a>, enabled: bool) -> CheckResult<Self> {
        let prepared = PreparedTransaction::prepare_in(checker, checker.budget, enabled)?;
        Ok(prepared.open(checker))
    }

    #[cfg(test)]
    pub(super) fn candidate(checker: &mut Checker<'a>) -> CheckResult<Self> {
        let prepared = PreparedTransaction::candidate_in(checker, checker.budget)?;
        Ok(prepared.open(checker))
    }

    pub(super) fn is_open(&self) -> bool {
        self.checkpoint.is_some()
    }

    fn prepare_settlement(&self, checker: &Checker<'a>, rollback: bool) -> CheckResult<()> {
        if let Some(checkpoint) = &self.checkpoint {
            let work =
                checker.settlement_work(checkpoint, rollback, self.enclosing_candidate.as_ref())?;
            checker.budget.work(work)?;
        }
        Ok(())
    }

    pub(super) fn restore_after_stop(&mut self, checker: &mut Checker<'a>) {
        if let Some(checkpoint) = self.checkpoint.take() {
            if let Some(candidate) = self.enclosing_candidate.take() {
                checker.probes.restore_candidate(candidate);
            }
            checker.restore(checkpoint);
        }
    }

    pub(super) fn rollback(&mut self, checker: &mut Checker<'a>) -> CheckResult<()> {
        self.prepare_settlement(checker, true)?;
        self.restore_after_stop(checker);
        Ok(())
    }

    pub(super) fn commit(&mut self, checker: &mut Checker<'a>) -> CheckResult<()> {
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
}

#[cfg(test)]
pub(super) struct InferenceTxn<'c, 'a> {
    checker: &'c mut Checker<'a>,
    transaction: Transaction<'a>,
}

#[cfg(test)]
impl<'c, 'a> InferenceTxn<'c, 'a> {
    pub(super) fn new(checker: &'c mut Checker<'a>, enabled: bool) -> CheckResult<Self> {
        let transaction = Transaction::new(checker, enabled)?;
        Ok(Self {
            checker,
            transaction,
        })
    }
    pub(super) fn candidate(checker: &'c mut Checker<'a>) -> CheckResult<Self> {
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
impl<'a> Deref for InferenceTxn<'_, 'a> {
    type Target = Checker<'a>;
    fn deref(&self) -> &Self::Target {
        self.checker
    }
}
#[cfg(test)]
impl DerefMut for InferenceTxn<'_, '_> {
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
