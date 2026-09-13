mod diagnostics;
pub(crate) mod scan;
mod storage;
mod text;

use std::cell::Cell;
use std::sync::Arc;

use crate::compiler_control::materialize::Budget;
use crate::compiler_control::{CompilerControl, CompilerError, CompilerUsage};

use super::Db;
use super::accounting::{
    AnalysisRole, CompletedPhase, PhaseAccount, PhaseDependencies, PhaseKey, PhaseValue,
};
use super::operation::{self, Request};

pub(super) fn retained(db: &dyn Db, key: &PhaseKey) -> Option<Arc<CompletedPhase>> {
    let (request, role) = operation::context(db);
    let result = request
        .ledger()
        .and_then(|ledger| ledger.lookup(&role, key));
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
    let result = request
        .ledger()
        .and_then(|mut ledger| ledger.admit(&role, node));
    operation::outcome(db, result)
}

pub(crate) struct PhaseMeter<'db> {
    db: &'db dyn Db,
    request: Request,
    role: AnalysisRole,
    key: PhaseKey,
    account: PhaseAccount,
    exclusive: Cell<CompilerUsage>,
    phase_control: CompilerControl,
}

impl<'db> PhaseMeter<'db> {
    pub(super) fn begin(db: &'db dyn Db, key: PhaseKey) -> Result<Self, CompilerError> {
        let (request, role) = operation::context(db);
        let phase_control = request.control().clone();
        Self::begin_with_control(db, request, role, key, phase_control)
    }

    fn begin_with_control(
        db: &'db dyn Db,
        request: Request,
        role: AnalysisRole,
        key: PhaseKey,
        phase_control: CompilerControl,
    ) -> Result<Self, CompilerError> {
        let account = request.ledger()?.begin(&role, &key)?;
        Ok(Self {
            db,
            request,
            role,
            key,
            account,
            exclusive: Cell::new(CompilerUsage::default()),
            phase_control,
        })
    }

    pub(crate) fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        let exclusive =
            self.request
                .ledger()?
                .precharge_with(&self.phase_control, &self.account, usage)?;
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
        self.phase_control.poll()?;
        self.request.control().poll()?;
        self.db.unwind_if_revision_cancelled();
        Ok(())
    }

    pub(super) fn finish(
        self,
        value: PhaseValue,
        dependencies: PhaseDependencies,
    ) -> Result<Arc<CompletedPhase>, CompilerError> {
        self.poll()?;
        let node = Arc::new(CompletedPhase {
            key: self.key,
            value,
            exclusive: self.exclusive.get(),
            dependencies,
        });
        self.request.ledger()?.admit(&self.role, node)
    }

    pub(crate) fn overflow_error(&self) -> CompilerError {
        self.stop_error(self.phase_control.budget_error())
    }

    pub(crate) fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.phase_control.stop(error.clone());
        self.phase_control.stop_reason().unwrap_or(error)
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
    let db = super::SalsaDatabase::default();
    let request = Request::new(crate::compiler_control::CompilerProfile::INTERNAL_UNBOUNDED);
    let phase_control = CompilerControl::new(profile);
    let role = AnalysisRole {
        root: "fixture.wzi".into(),
        purpose: AnalysisPurpose::Check,
    };
    let key = PhaseKey::Parse(SourceKey {
        file: role.root.clone(),
        text: source.into(),
    });
    let result = operation::run(&db, &request, &role, || {
        let meter = operation::outcome(
            &db,
            PhaseMeter::begin_with_control(
                &db,
                request.clone(),
                role.clone(),
                key,
                phase_control.clone(),
            ),
        );
        let value = operation::outcome(&db, work(&meter, &phase_control));
        operation::outcome(&db, phase_control.poll());
        value
    });
    (result, phase_control.usage())
}
