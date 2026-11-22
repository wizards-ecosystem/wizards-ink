mod diagnostics;
pub(crate) mod scan;
mod storage;
mod text;

use std::cell::Cell;
use std::marker::PhantomData;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::compiler_control::budget::{Budget, SpeculationDepth};
use crate::compiler_control::{CompilerControl, CompilerError, CompilerUsage};
use crate::level::Level;

use super::Db;
use super::accounting::{
    CompletedPhase, ModuleHandle, ModuleTexts, PhaseAccount, PhaseDependencies, PhaseKey,
    PhaseValue, RoleHandle, SourceHandle,
};
use super::operation::{self, Active, Bound, Request};

/// Admitted before a phase's work: the result's shell and retirement, the reference, revalidation.
const PUBLICATION_WORK: u64 = 1 + 1 + 1 + 1;
const PUBLICATION_NODES: u64 = 1;

pub(crate) struct PhaseMeter<'db> {
    request: Request,
    bound: Bound,
    role: RoleHandle,
    key: PhaseKey,
    account: PhaseAccount,
    // What this phase charged since its ledger entry last recorded it.
    unsettled: Cell<CompilerUsage>,
    database: PhantomData<&'db dyn Db>,
}

impl<'db> PhaseMeter<'db> {
    /// Begins `key`'s phase and admits its publication before any work.
    pub(super) fn begin(db: &'db dyn Db, key: PhaseKey) -> Result<Self, CompilerError> {
        let active = operation::context(db);
        let meter = Self::begin_with(active, key)?;
        meter.work(PUBLICATION_WORK)?;
        meter.nodes(PUBLICATION_NODES)?;
        Ok(meter)
    }

    pub(crate) fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control().charge(usage)?;
        self.record(usage)
    }

    pub(crate) fn work(&self, work: u64) -> Result<(), CompilerError> {
        self.control().charge_work(work)?;
        self.record(CompilerUsage {
            work,
            ..CompilerUsage::default()
        })
    }

    pub(crate) fn storage(&self, storage: u64) -> Result<(), CompilerError> {
        self.control().charge_storage(storage)?;
        self.record(CompilerUsage {
            storage,
            ..CompilerUsage::default()
        })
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
        self.control().poll()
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

    pub(super) fn source_level(&self, source: SourceHandle) -> Result<Level, CompilerError> {
        self.bound.store().source_level(self, source)
    }

    /// Publishes the result, then admits it as a hit: a refusal fails the request, not the publication.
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
        self.control().overflow_error()
    }

    pub(crate) fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control().stop(error.clone());
        self.control().stop_reason().unwrap_or(error)
    }

    fn begin_with(active: Active, key: PhaseKey) -> Result<Self, CompilerError> {
        let account = active.bound.ledger()?.begin(active.role, key)?;
        Ok(Self {
            request: active.request,
            bound: active.bound,
            role: active.role,
            key,
            account,
            unsettled: Cell::new(CompilerUsage::default()),
            database: PhantomData,
        })
    }

    fn control(&self) -> &CompilerControl {
        self.request.control()
    }

    #[inline]
    fn record(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        let unsettled = self
            .unsettled
            .get()
            .checked_add(usage)
            .ok_or_else(|| self.overflow_error())?;
        self.unsettled.set(unsettled);
        Ok(())
    }

    fn exclusive(&self) -> Result<CompilerUsage, CompilerError> {
        self.bound
            .ledger()?
            .settle_with(self.control(), &self.account, self.unsettled.take())
    }
}

impl Drop for PhaseMeter<'_> {
    fn drop(&mut self) {
        let unsettled = self.unsettled.take();
        if unsettled == CompilerUsage::default() || std::thread::panicking() {
            return;
        }
        if let Ok(mut ledger) = self.bound.ledger() {
            ledger.settle_open(&self.account, unsettled);
        }
    }
}

impl Budget for PhaseMeter<'_> {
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

    fn speculation(&self) -> Option<&SpeculationDepth> {
        self.control().speculation()
    }
}

/// `key`'s result: the request's own, the one the database published, or one computed here.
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
