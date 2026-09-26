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
    CompletedPhase, ModuleHandle, ModuleTexts, PhaseAccount, PhaseDependencies, PhaseKey,
    PhaseValue, RoleHandle,
};
use super::operation::{self, Active, Bound, Request};

pub(super) fn retained(db: &dyn Db, key: &PhaseKey) -> Option<Arc<CompletedPhase>> {
    let active = operation::context(db);
    let result = active
        .bound
        .ledger()
        .and_then(|ledger| ledger.lookup(active.role, *key));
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
    let active = operation::context(db);
    operation::outcome(db, active.request.control().poll());
    if node.key() != key {
        return operation::outcome(db, Err(CompilerError::Invalidated));
    }
    let result = active
        .bound
        .ledger()
        .and_then(|mut ledger| ledger.admit(active.role, node));
    operation::outcome(db, result)
}

pub(crate) struct PhaseMeter<'db> {
    db: &'db dyn Db,
    request: Request,
    bound: Bound,
    role: RoleHandle,
    key: PhaseKey,
    account: PhaseAccount,
    exclusive: Cell<CompilerUsage>,
    phase_control: CompilerControl,
}

impl<'db> PhaseMeter<'db> {
    pub(super) fn begin(db: &'db dyn Db, key: PhaseKey) -> Result<Self, CompilerError> {
        let active = operation::context(db);
        let phase_control = active.request.control().clone();
        Self::begin_with_control(db, active, key, phase_control)
    }

    fn begin_with_control(
        db: &'db dyn Db,
        active: Active,
        key: PhaseKey,
        phase_control: CompilerControl,
    ) -> Result<Self, CompilerError> {
        let account = active.bound.ledger()?.begin(active.role, key)?;
        Ok(Self {
            db,
            request: active.request,
            bound: active.bound,
            role: active.role,
            key,
            account,
            exclusive: Cell::new(CompilerUsage::default()),
            phase_control,
        })
    }

    pub(crate) fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.charge_recorded(usage)?;
        self.db.unwind_if_revision_cancelled();
        Ok(())
    }

    fn charge_recorded(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        let exclusive =
            self.bound
                .ledger()?
                .precharge_with(&self.phase_control, &self.account, usage)?;
        self.exclusive.set(exclusive);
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
        self.poll_controls()?;
        self.db.unwind_if_revision_cancelled();
        Ok(())
    }

    fn poll_controls(&self) -> Result<(), CompilerError> {
        self.phase_control.poll()?;
        self.request.control().poll()
    }

    pub(super) fn resolve_module(
        &self,
        module: ModuleHandle,
    ) -> Result<ModuleTexts, CompilerError> {
        let texts = self.bound.store().resolve_module(&Recorded(self), module)?;
        self.db.unwind_if_revision_cancelled();
        Ok(texts)
    }

    pub(super) fn finish(
        self,
        value: PhaseValue,
        dependencies: PhaseDependencies,
    ) -> Result<Arc<CompletedPhase>, CompilerError> {
        self.poll()?;
        let owner = self
            .bound
            .store()
            .retain_phase(&Recorded(&self), self.key)?;
        self.db.unwind_if_revision_cancelled();
        let node = CompletedPhase::new(owner, value, self.exclusive.get(), dependencies);
        self.bound.ledger()?.admit(self.role, node)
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

/// The meter as the budget of a store operation: it records and polls but never
/// unwinds, so a revision cancellation surfaces only after the lease returns.
struct Recorded<'a, 'db>(&'a PhaseMeter<'db>);

impl Budget for Recorded<'_, '_> {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.0.charge_recorded(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        self.0.poll_controls()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.0.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.0.overflow_error()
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
    use super::accounting::{AnalysisPurpose, AnalysisRole};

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
    let text: Arc<str> = Arc::from(source);
    let result = operation::run(&db, &request, &role, || {
        let active = operation::context(&db);
        let source = operation::outcome(
            &db,
            active.bound.store().retain_source(
                active.request.control(),
                active.bound.root(),
                &role.root,
                &text,
            ),
        );
        let meter = operation::outcome(
            &db,
            PhaseMeter::begin_with_control(
                &db,
                active,
                PhaseKey::Parse(source),
                phase_control.clone(),
            ),
        );
        let value = operation::outcome(&db, work(&meter, &phase_control));
        operation::outcome(&db, phase_control.poll());
        value
    });
    (result, phase_control.usage())
}
