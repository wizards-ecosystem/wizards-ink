use super::*;

pub(super) struct Transaction<'a> {
    checkpoint: Option<Checkpoint<'a>>,
    enclosing_candidate: Option<probes::SuspendedCandidate>,
}

impl<'a> Transaction<'a> {
    pub(super) fn new(checker: &mut Checker<'a>, enabled: bool) -> Self {
        Self {
            checkpoint: enabled.then(|| checker.checkpoint()),
            enclosing_candidate: None,
        }
    }

    pub(super) fn candidate(checker: &mut Checker<'a>) -> Self {
        let mut transaction = Self::new(checker, true);
        transaction.enclosing_candidate = Some(checker.probes.enter_candidate());
        transaction
    }

    pub(super) fn is_open(&self) -> bool {
        self.checkpoint.is_some()
    }

    pub(super) fn rollback(&mut self, checker: &mut Checker<'a>) {
        if let Some(checkpoint) = self.checkpoint.take() {
            if let Some(candidate) = self.enclosing_candidate.take() {
                checker.probes.restore_candidate(candidate);
            }
            checker.restore(checkpoint);
        }
    }

    pub(super) fn commit(&mut self, checker: &mut Checker<'a>) {
        if let Some(checkpoint) = self.checkpoint.take() {
            if let Some(candidate) = self.enclosing_candidate.take() {
                checker.probes.restore_candidate(candidate);
            }
            checker.commit(checkpoint);
            checker.probes.committed(checker.tables.active());
        }
    }
}

#[cfg(test)]
pub(super) struct InferenceTxn<'c, 'a> {
    checker: &'c mut Checker<'a>,
    transaction: Transaction<'a>,
}

#[cfg(test)]
impl<'c, 'a> InferenceTxn<'c, 'a> {
    pub(super) fn new(checker: &'c mut Checker<'a>, enabled: bool) -> Self {
        let transaction = Transaction::new(checker, enabled);
        Self {
            checker,
            transaction,
        }
    }

    pub(super) fn candidate(checker: &'c mut Checker<'a>) -> Self {
        let transaction = Transaction::candidate(checker);
        Self {
            checker,
            transaction,
        }
    }

    pub(super) fn rollback(&mut self) {
        self.transaction.rollback(self.checker);
    }
    pub(super) fn commit(&mut self) {
        self.transaction.commit(self.checker);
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
        self.rollback();
    }
}
