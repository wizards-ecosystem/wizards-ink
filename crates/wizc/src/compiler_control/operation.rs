use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};

use super::budget::{Budget, SpeculationDepth};

use super::{
    ACCOUNTING_VERSION, CompilerError, CompilerLimits, CompilerProfile, CompilerUsage, LimitField,
};

#[derive(Clone)]
pub(crate) struct CompilerControl {
    operation: Arc<Operation>,
}

impl CompilerControl {
    pub(crate) fn new(profile: CompilerProfile) -> Self {
        Self {
            operation: Arc::new(Operation {
                profile,
                stopped: AtomicBool::new(false),
                speculations: SpeculationDepth::default(),
                state: Mutex::new(State {
                    progress: Progress::Running,
                    usage: CompilerUsage::default(),
                }),
            }),
        }
    }

    pub(crate) fn limits(&self) -> CompilerLimits {
        self.operation.profile.limits()
    }

    pub(crate) fn cancel_handle(&self) -> CancellationHandle {
        CancellationHandle {
            operation: Arc::downgrade(&self.operation),
        }
    }

    pub(crate) fn usage(&self) -> CompilerUsage {
        self.operation
            .state
            .lock()
            .expect("an unpoisoned operation state")
            .usage
    }

    pub(crate) fn stop_reason(&self) -> Option<CompilerError> {
        self.operation
            .stop_reason()
            .map(|error| error.as_ref().clone())
    }

    pub(crate) fn poll(&self) -> Result<(), CompilerError> {
        self.stop_reason().map_or(Ok(()), Err)
    }

    pub(crate) fn try_publish(&self) -> Result<(), CompilerError> {
        let error = {
            let mut state = self
                .operation
                .state
                .lock()
                .expect("an unpoisoned operation state");
            match &state.progress {
                Progress::Running => {
                    state.progress = Progress::Publishing;
                    return Ok(());
                }
                Progress::Stopped(error) => Arc::clone(error),
                Progress::Publishing => return Err(CompilerError::Invalidated),
            }
        };
        Err(error.as_ref().clone())
    }

    pub(crate) fn stop(&self, error: CompilerError) -> bool {
        self.operation.stop(error)
    }

    pub(crate) fn stop_error(&self, error: CompilerError) -> CompilerError {
        let error = Arc::new(error);
        self.operation.stop_shared(Arc::clone(&error));
        self.operation
            .stop_reason()
            .unwrap_or(error)
            .as_ref()
            .clone()
    }

    pub(crate) fn reserve_vec<T>(
        &self,
        values: &mut Vec<T>,
        logical_capacity: &mut u64,
        required: usize,
    ) -> Result<(), CompilerError> {
        super::materialize::reserve_vec(self, values, logical_capacity, required)
    }

    pub(crate) fn copy_text(&self, text: &str) -> Result<String, CompilerError> {
        super::materialize::copy_text(self, text)
    }

    pub(crate) fn format_text(
        &self,
        arguments: std::fmt::Arguments<'_>,
    ) -> Result<String, CompilerError> {
        super::materialize::format_text(self, arguments)
    }

    /// Runs an attempt whose answer is not given, so it is charged no answer limit.
    pub(crate) fn speculate<R>(&self, attempt: impl FnOnce() -> R) -> R {
        self.enter_speculation();
        let result = attempt();
        self.leave_speculation();
        result
    }

    /// Starts the count of one program's answer: each check a request runs holds only its own diagnostics.
    /// A speculation keeps none, so it leaves the count of the answer around it alone.
    pub(crate) fn restart_diagnostics(&self) {
        if self.speculating() {
            return;
        }
        self.operation
            .state
            .lock()
            .expect("an unpoisoned operation state")
            .usage
            .diagnostics = 0;
    }

    pub(crate) fn check_source_bytes(&self, bytes: u64) -> Result<(), CompilerError> {
        self.check_limit(LimitField::SourceBytes, bytes)
    }

    pub(crate) fn check_modules(&self, modules: u64) -> Result<(), CompilerError> {
        self.check_limit(LimitField::Modules, modules)
    }

    pub(crate) fn check_import_edges(&self, edges: u64) -> Result<(), CompilerError> {
        self.check_limit(LimitField::ImportEdges, edges)
    }

    fn check_limit(&self, field: LimitField, value: u64) -> Result<(), CompilerError> {
        self.precharge(|current| {
            if value <= self.limits().get(field) {
                Ok(current)
            } else {
                Err(field)
            }
        })
    }

    pub(crate) fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        let limits = self.limits();
        self.precharge(|current| {
            current
                .checked_add(usage)
                .filter(|next| next.fits(limits))
                .ok_or_else(|| current.refused_by(usage, limits))
        })
    }

    pub(crate) fn charge_work(&self, work: u64) -> Result<(), CompilerError> {
        self.precharge(|mut current| {
            current.work = current
                .work
                .checked_add(work)
                .filter(|total| *total <= self.limits().work)
                .ok_or(LimitField::Work)?;
            Ok(current)
        })
    }

    pub(crate) fn charge_storage(&self, storage: u64) -> Result<(), CompilerError> {
        self.precharge(|mut current| {
            current.storage = current
                .storage
                .checked_add(storage)
                .filter(|total| *total <= self.limits().storage)
                .ok_or(LimitField::Storage)?;
            Ok(current)
        })
    }

    #[cfg(test)]
    pub(crate) fn charge_sort(&self, items: u64, key_bytes: u64) -> Result<(), CompilerError> {
        self.charge(CompilerUsage {
            work: super::canonical_sort_work(items, key_bytes)
                .ok_or_else(|| self.overflow_error())?,
            ..CompilerUsage::default()
        })
    }

    fn precharge(
        &self,
        update: impl FnOnce(CompilerUsage) -> Result<CompilerUsage, LimitField>,
    ) -> Result<(), CompilerError> {
        let error = {
            let mut state = self
                .operation
                .state
                .lock()
                .expect("an unpoisoned operation state");
            match &state.progress {
                Progress::Stopped(error) => Arc::clone(error),
                Progress::Publishing => return Err(CompilerError::Invalidated),
                Progress::Running => match update(state.usage) {
                    Ok(next) => {
                        state.usage = next;
                        return Ok(());
                    }
                    Err(field) => {
                        let error = Arc::new(CompilerError::BudgetExceeded {
                            accounting_version: ACCOUNTING_VERSION,
                            limits: self.limits(),
                            field,
                        });
                        state.progress = Progress::Stopped(Arc::clone(&error));
                        self.operation.stopped.store(true, Ordering::Release);
                        error
                    }
                },
            }
        };
        Err(error.as_ref().clone())
    }
}

impl Budget for CompilerControl {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.charge(usage)
    }

    fn work(&self, work: u64) -> Result<(), CompilerError> {
        self.charge_work(work)
    }

    fn storage(&self, storage: u64) -> Result<(), CompilerError> {
        self.charge_storage(storage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        self.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.stop_error(CompilerError::MeterOverflow {
            accounting_version: ACCOUNTING_VERSION,
            limits: self.limits(),
        })
    }

    fn speculation(&self) -> Option<&SpeculationDepth> {
        Some(&self.operation.speculations)
    }
}

/// One program's modules and import edges so far, counted in program order, so a program over both
/// limits is refused for the one passed first.
#[derive(Default)]
pub(crate) struct ProgramSize {
    modules: u64,
    import_edges: u64,
}

impl ProgramSize {
    pub(crate) fn count_module(&mut self, control: &CompilerControl) -> Result<(), CompilerError> {
        self.modules = self
            .modules
            .checked_add(1)
            .ok_or_else(|| control.overflow_error())?;
        control.check_modules(self.modules)
    }

    pub(crate) fn count_import_edges(
        &mut self,
        control: &CompilerControl,
        edges: u64,
    ) -> Result<(), CompilerError> {
        self.import_edges = self
            .import_edges
            .checked_add(edges)
            .ok_or_else(|| control.overflow_error())?;
        control.check_import_edges(self.import_edges)
    }
}

struct Operation {
    profile: CompilerProfile,
    state: Mutex<State>,
    stopped: AtomicBool,
    // One depth per request: a request never runs on two threads, and `RequestLease` refuses a second binding.
    speculations: SpeculationDepth,
}

impl Operation {
    fn stop_reason(&self) -> Option<Arc<CompilerError>> {
        if !self.stopped.load(Ordering::Acquire) && !self.state.is_poisoned() {
            return None;
        }
        let state = self.state.lock().expect("an unpoisoned operation state");
        match &state.progress {
            Progress::Stopped(error) => Some(Arc::clone(error)),
            Progress::Running | Progress::Publishing => None,
        }
    }

    fn stop(&self, error: CompilerError) -> bool {
        self.stop_shared(Arc::new(error))
    }

    fn stop_shared(&self, error: Arc<CompilerError>) -> bool {
        let mut state = self.state.lock().expect("an unpoisoned operation state");
        if !matches!(state.progress, Progress::Running) {
            drop(state);
            return false;
        }
        state.progress = Progress::Stopped(error);
        self.stopped.store(true, Ordering::Release);
        drop(state);
        true
    }
}

struct State {
    progress: Progress,
    usage: CompilerUsage,
}

enum Progress {
    Running,
    Stopped(Arc<CompilerError>),
    Publishing,
}

#[derive(Clone, Debug)]
pub struct CancellationHandle {
    operation: Weak<Operation>,
}

impl CancellationHandle {
    pub fn cancel(&self) -> bool {
        self.operation
            .upgrade()
            .is_some_and(|operation| operation.stop(CompilerError::Cancelled))
    }
}

#[cfg(test)]
mod tests;
