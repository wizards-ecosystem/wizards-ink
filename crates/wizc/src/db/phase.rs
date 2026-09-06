mod diagnostics;
pub(crate) mod scan;
mod storage;
mod text;

use std::cell::Cell;
use std::sync::Arc;

use crate::compiler_control::materialize::Budget;
use crate::compiler_control::{CompilerError, CompilerUsage};

use super::Db;
use super::accounting::{AnalysisRole, CompletedPhase, PhaseAccount, PhaseKey, PhaseValue};
use super::operation::{self, Request};

pub(super) fn retained(db: &dyn Db, key: &PhaseKey) -> Option<Arc<CompletedPhase>> {
    let (request, role) = operation::context(db);
    let result = request.ledger().lookup(&role, key);
    operation::outcome(db, result)
}

pub(super) fn get_or_memo(
    db: &dyn Db,
    key: PhaseKey,
    memo: impl FnOnce() -> Arc<CompletedPhase>,
) -> Arc<CompletedPhase> {
    if let Some(node) = retained(db, &key) {
        return node;
    }
    let node = memo();
    let (request, role) = operation::context(db);
    operation::outcome(db, request.control().poll());
    if node.key != key {
        return operation::outcome(db, Err(CompilerError::Invalidated));
    }
    let result = request.ledger().admit(&role, node);
    operation::outcome(db, result)
}

pub(crate) struct PhaseMeter<'db> {
    db: &'db dyn Db,
    request: Request,
    role: AnalysisRole,
    key: PhaseKey,
    account: PhaseAccount,
    exclusive: Cell<CompilerUsage>,
}

impl<'db> PhaseMeter<'db> {
    pub(super) fn begin(db: &'db dyn Db, key: PhaseKey) -> Result<Self, CompilerError> {
        let (request, role) = operation::context(db);
        let account = request.ledger().begin(&role, &key)?;
        Ok(Self {
            db,
            request,
            role,
            key,
            account,
            exclusive: Cell::new(CompilerUsage::default()),
        })
    }

    pub(crate) fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        let exclusive = self.request.ledger().precharge(&self.account, usage)?;
        self.exclusive.set(exclusive);
        self.db.unwind_if_revision_cancelled();
        Ok(())
    }

    pub(crate) fn work(&self, work: u64) -> Result<(), CompilerError> {
        Budget::work(self, work)
    }

    pub(crate) fn storage(&self, storage: u64) -> Result<(), CompilerError> {
        Budget::storage(self, storage)
    }

    pub(crate) fn nodes(&self, count: u64) -> Result<(), CompilerError> {
        Budget::nodes(self, count)
    }

    pub(crate) fn lookup(&self, key_bytes: u64) -> Result<(), CompilerError> {
        Budget::lookup(self, key_bytes)
    }

    pub(crate) fn sort(&self, items: u64, key_bytes: u64) -> Result<(), CompilerError> {
        Budget::sort(self, items, key_bytes)
    }

    pub(crate) fn poll(&self) -> Result<(), CompilerError> {
        self.request.control().poll()?;
        self.db.unwind_if_revision_cancelled();
        Ok(())
    }

    pub(super) fn finish(
        self,
        value: PhaseValue,
        children: impl IntoIterator<Item = Arc<CompletedPhase>>,
    ) -> Result<Arc<CompletedPhase>, CompilerError> {
        self.poll()?;
        let mut dependencies = Vec::new();
        for child in children {
            self.poll()?;
            dependencies
                .len()
                .checked_add(1)
                .ok_or_else(|| self.overflow_error())?;
            dependencies
                .try_reserve(1)
                .map_err(|_| self.stop_error(CompilerError::AllocationFailed))?;
            self.poll()?;
            dependencies.push(child);
        }
        self.poll()?;
        let node = Arc::new(CompletedPhase {
            key: self.key,
            value,
            exclusive: self.exclusive.get(),
            dependencies,
        });
        self.request.ledger().admit(&self.role, node)
    }

    pub(crate) fn overflow_error(&self) -> CompilerError {
        self.stop_error(self.request.control().budget_error())
    }

    pub(crate) fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.request.control().stop(error.clone());
        self.request.control().stop_reason().unwrap_or(error)
    }
}

impl crate::compiler_control::materialize::Budget for PhaseMeter<'_> {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        self.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.overflow_error()
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) fn with_test_meter<T>(
    limits: crate::compiler_control::CompilerLimits,
    source: &str,
    work: impl FnOnce(
        &PhaseMeter<'_>,
        &crate::compiler_control::CompilerControl,
    ) -> Result<T, CompilerError>,
) -> (Result<T, CompilerError>, CompilerUsage) {
    use super::accounting::{AnalysisPurpose, SourceKey};

    let profile = match limits.validate() {
        Ok(profile) => profile,
        Err(error) => return (Err(error), CompilerUsage::default()),
    };
    let db = super::RootDatabase::default();
    let request = Request::new(profile);
    let role = AnalysisRole {
        root: "fixture.wzi".into(),
        purpose: AnalysisPurpose::Check,
    };
    let key = PhaseKey::Parse(SourceKey {
        file: role.root.clone(),
        text: source.into(),
    });
    let result = operation::run(&db, &request, &role, || {
        let meter = operation::outcome(&db, PhaseMeter::begin(&db, key));
        operation::outcome(&db, work(&meter, request.control()))
    });
    (result, request.control().usage())
}
