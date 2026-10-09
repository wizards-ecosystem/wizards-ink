mod diagnostics;
pub(crate) mod scan;
mod storage;
mod text;

use std::marker::PhantomData;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::compiler_control::materialize::Budget;
use crate::compiler_control::{CompilerControl, CompilerError, CompilerUsage};

use super::Db;
use super::accounting::{
    CompletedPhase, ModuleHandle, ModuleTexts, PhaseAccount, PhaseDependencies, PhaseKey,
    PhaseValue, RoleHandle, SourceHandle,
};
use super::operation::{self, Active, Bound, Request};

/// Admitted before a phase's work: the result's shell and its retirement, the
/// cell's reference, and revalidation of its record and canonical account.
const PUBLICATION_WORK: u64 = 1 + 1 + 1 + 1;
const PUBLICATION_NODES: u64 = 1;

/// `key`'s result in this operation: the request's own, the one the database
/// published, or one computed and published here.
pub(super) fn phase(
    db: &dyn Db,
    key: PhaseKey,
    compute: impl FnOnce(&PhaseMeter<'_>) -> Result<(PhaseValue, PhaseDependencies), CompilerError>,
) -> Result<Arc<CompletedPhase>, CompilerError> {
    let active = operation::context(db);
    if let Some(node) = active.bound.ledger()?.lookup(active.role, key)? {
        return Ok(node);
    }
    if let Some(node) = active
        .bound
        .store()
        .published(active.request.control(), key)?
    {
        return active.bound.ledger()?.admit(active.role, node);
    }
    if !active.speculative {
        count(db, key);
    }
    let meter = PhaseMeter::begin(db, key)?;
    let (value, dependencies) = compute(&meter)?;
    meter.finish(value, dependencies)
}

fn count(db: &dyn Db, key: PhaseKey) {
    let counters = db.query_counters();
    let counter = match key {
        PhaseKey::Lex(_) => &counters.lex,
        PhaseKey::Parse(_) => &counters.parse,
        PhaseKey::Lower(_) => &counters.lower,
        PhaseKey::Analyze { .. } => &counters.analyze,
    };
    counter.fetch_add(1, Ordering::Relaxed);
}

pub(crate) struct PhaseMeter<'db> {
    request: Request,
    bound: Bound,
    role: RoleHandle,
    key: PhaseKey,
    account: PhaseAccount,
    phase_control: CompilerControl,
    database: PhantomData<&'db dyn Db>,
}

impl<'db> PhaseMeter<'db> {
    /// Begins `key`'s phase and admits its publication before any work.
    pub(super) fn begin(db: &'db dyn Db, key: PhaseKey) -> Result<Self, CompilerError> {
        let active = operation::context(db);
        let phase_control = active.request.control().clone();
        let meter = Self::begin_with_control(active, key, phase_control)?;
        meter.work(PUBLICATION_WORK)?;
        meter.nodes(PUBLICATION_NODES)?;
        Ok(meter)
    }

    fn begin_with_control(
        active: Active,
        key: PhaseKey,
        phase_control: CompilerControl,
    ) -> Result<Self, CompilerError> {
        let account = active.bound.ledger()?.begin(active.role, key)?;
        Ok(Self {
            request: active.request,
            bound: active.bound,
            role: active.role,
            key,
            account,
            phase_control,
            database: PhantomData,
        })
    }

    pub(crate) fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.bound
            .ledger()?
            .precharge_with(&self.phase_control, &self.account, usage)
    }

    fn exclusive(&self) -> Result<CompilerUsage, CompilerError> {
        self.bound
            .ledger()?
            .charged_with(&self.phase_control, &self.account)
    }

    pub(crate) fn work(&self, work: u64) -> Result<(), CompilerError> {
        self.bound
            .ledger()?
            .precharge_work_with(&self.phase_control, &self.account, work)
    }

    pub(crate) fn storage(&self, storage: u64) -> Result<(), CompilerError> {
        self.bound
            .ledger()?
            .precharge_storage_with(&self.phase_control, &self.account, storage)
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
        self.request.control().poll()
    }

    pub(super) fn resolve_module(
        &self,
        module: ModuleHandle,
    ) -> Result<ModuleTexts, CompilerError> {
        self.bound.store().resolve_module(self, module)
    }

    pub(super) fn source_text(&self, source: SourceHandle) -> Result<Arc<str>, CompilerError> {
        self.bound.store().source_text(self, source)
    }

    /// Publishes the paid-for result into its revalidated cell, then admits it
    /// to the request's ledger as a hit would be: a refusal there fails the
    /// request but leaves the complete result published.
    pub(super) fn finish(
        self,
        value: PhaseValue,
        dependencies: PhaseDependencies,
    ) -> Result<Arc<CompletedPhase>, CompilerError> {
        self.poll()?;
        let exclusive = self.exclusive()?;
        let node = CompletedPhase::new(self.key, value, exclusive, dependencies);
        self.bound
            .store()
            .prepare_cell(&self, self.key)?
            .publish(Arc::clone(&node));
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

    fn work(&self, work: u64) -> Result<(), CompilerError> {
        self.work(work)
    }

    fn storage(&self, storage: u64) -> Result<(), CompilerError> {
        self.storage(storage)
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
    use super::accounting::{AnalysisPurpose, AnalysisRole};

    let profile = match limits.validate() {
        Ok(profile) => profile,
        Err(error) => return (Err(error), CompilerUsage::default()),
    };
    let db = super::Database::default();
    let request = Request::new(crate::compiler_control::CompilerProfile::INTERNAL_UNBOUNDED);
    let phase_control = CompilerControl::new(profile);
    let role = AnalysisRole {
        root: "fixture.wzi".into(),
        purpose: AnalysisPurpose::Check,
    };
    let text: Arc<str> = Arc::from(source);
    let result = operation::run(&db, &request, &role, || {
        let active = operation::context(&db);
        let source = active.bound.store().retain_source(
            active.request.control(),
            active.bound.root(),
            &role.root,
            &text,
        )?;
        let meter =
            PhaseMeter::begin_with_control(active, PhaseKey::Parse(source), phase_control.clone())?;
        let value = work(&meter, &phase_control)?;
        phase_control.poll()?;
        Ok(value)
    });
    (result, phase_control.usage())
}
