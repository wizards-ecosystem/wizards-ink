use std::sync::{Arc, Condvar, Mutex, Weak};

use super::{ACCOUNTING_VERSION, CompilerError, CompilerLimits, CompilerProfile, CompilerUsage};
#[cfg(test)]
use super::{LOGICAL_NODE_BYTES, LOGICAL_SLOT_BYTES, canonical_sort_work, logical_capacity_growth};

#[derive(Clone)]
pub(crate) struct CompilerControl {
    operation: Arc<Operation>,
}

struct Operation {
    profile: CompilerProfile,
    budget_error: Arc<CompilerError>,
    state: Mutex<State>,
}

struct State {
    progress: Progress,
    usage: CompilerUsage,
    signal: Weak<Signal>,
}

enum Progress {
    Running,
    Stopped(Arc<CompilerError>),
    Publishing,
}

struct Signal {
    state: Mutex<SignalState>,
    quiet: Condvar,
}

struct SignalState {
    callback: Option<Arc<dyn Fn() + Send + Sync>>,
    firing: bool,
}

#[derive(Clone)]
pub struct CancellationHandle {
    operation: Weak<Operation>,
}

#[must_use]
pub(crate) struct StopRegistration {
    operation: Weak<Operation>,
    signal: Arc<Signal>,
}

impl CompilerControl {
    pub(crate) fn new(profile: CompilerProfile) -> Self {
        let budget_error = Arc::new(CompilerError::BudgetExceeded {
            accounting_version: ACCOUNTING_VERSION,
            limits: profile.limits(),
        });
        Self {
            operation: Arc::new(Operation {
                profile,
                budget_error,
                state: Mutex::new(State {
                    progress: Progress::Running,
                    usage: CompilerUsage::default(),
                    signal: Weak::new(),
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
        self.operation.state.lock().unwrap().usage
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
            let mut state = self.operation.state.lock().unwrap();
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

    pub(crate) fn budget_error(&self) -> CompilerError {
        self.operation.budget_error.as_ref().clone()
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

    fn precharge(
        &self,
        update: impl FnOnce(CompilerUsage) -> Option<CompilerUsage>,
    ) -> Result<(), CompilerError> {
        let (error, signal) = {
            let mut state = self.operation.state.lock().unwrap();
            match &state.progress {
                Progress::Stopped(error) => (Arc::clone(error), None),
                Progress::Publishing => return Err(CompilerError::Invalidated),
                Progress::Running => {
                    if let Some(next) =
                        update(state.usage).filter(|usage| usage.fits(self.limits()))
                    {
                        state.usage = next;
                        return Ok(());
                    }
                    let error = Arc::clone(&self.operation.budget_error);
                    state.progress = Progress::Stopped(Arc::clone(&error));
                    let signal = state.signal.upgrade();
                    (error, signal)
                }
            }
        };
        if let Some(signal) = signal {
            signal.fire();
        }
        Err(error.as_ref().clone())
    }

    pub(crate) fn check_source_bytes(&self, bytes: u64) -> Result<(), CompilerError> {
        self.precharge(|usage| (bytes <= self.limits().source_bytes).then_some(usage))
    }

    pub(crate) fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.precharge(|current| current.checked_add(usage))
    }

    pub(crate) fn charge_work(&self, work: u64) -> Result<(), CompilerError> {
        self.charge(CompilerUsage {
            work,
            ..CompilerUsage::default()
        })
    }

    pub(crate) fn charge_storage(&self, storage: u64) -> Result<(), CompilerError> {
        self.charge(CompilerUsage {
            storage,
            ..CompilerUsage::default()
        })
    }

    #[cfg(test)]
    pub(crate) fn charge_sort(&self, items: u64, key_bytes: u64) -> Result<(), CompilerError> {
        self.precharge(|current| {
            current.checked_add(CompilerUsage {
                work: canonical_sort_work(items, key_bytes)?,
                ..CompilerUsage::default()
            })
        })
    }

    #[cfg(test)]
    pub(crate) fn reserve_nodes(&self, count: u64) -> Result<(), CompilerError> {
        self.precharge(|current| {
            current.checked_add(CompilerUsage {
                storage: count.checked_mul(LOGICAL_NODE_BYTES)?,
                ..CompilerUsage::default()
            })
        })
    }

    #[cfg(test)]
    pub(crate) fn reserve_slots(
        &self,
        logical_capacity: &mut u64,
        required: u64,
    ) -> Result<(), CompilerError> {
        let mut admitted = *logical_capacity;
        self.precharge(|current| {
            let next = logical_capacity_growth(*logical_capacity, required)?;
            let storage = (next - *logical_capacity).checked_mul(LOGICAL_SLOT_BYTES)?;
            let usage = current.checked_add(CompilerUsage {
                storage,
                ..CompilerUsage::default()
            })?;
            admitted = next;
            Some(usage)
        })?;
        *logical_capacity = admitted;
        Ok(())
    }

    /// The callback runs with no compiler lock held; it must not drop its own
    /// registration, which is the one wait it would be waiting on itself.
    pub(crate) fn register_signal(
        &self,
        callback: impl Fn() + Send + Sync + 'static,
    ) -> Result<StopRegistration, CompilerError> {
        let signal = Arc::new(Signal {
            state: Mutex::new(SignalState {
                callback: Some(Arc::new(callback)),
                firing: false,
            }),
            quiet: Condvar::new(),
        });
        let admitted = {
            let mut state = self.operation.state.lock().unwrap();
            match &state.progress {
                Progress::Stopped(error) => Err(Some(Arc::clone(error))),
                Progress::Publishing => Err(None),
                Progress::Running if state.signal.upgrade().is_some() => Err(None),
                Progress::Running => {
                    state.signal = Arc::downgrade(&signal);
                    Ok(())
                }
            }
        };
        match admitted {
            Ok(()) => Ok(StopRegistration {
                operation: Arc::downgrade(&self.operation),
                signal,
            }),
            Err(error) => {
                drop(signal);
                Err(error.map_or(CompilerError::Invalidated, |error| error.as_ref().clone()))
            }
        }
    }

    #[cfg(test)]
    pub(super) fn operation_lock_is_available(&self) -> bool {
        self.operation.state.try_lock().is_ok()
    }
}

impl super::materialize::Budget for CompilerControl {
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
        self.stop_error(self.budget_error())
    }
}

impl Operation {
    fn stop_reason(&self) -> Option<Arc<CompilerError>> {
        let state = self.state.lock().unwrap();
        match &state.progress {
            Progress::Stopped(error) => Some(Arc::clone(error)),
            Progress::Running | Progress::Publishing => None,
        }
    }

    fn stop(&self, error: CompilerError) -> bool {
        self.stop_shared(Arc::new(error))
    }

    fn stop_shared(&self, error: Arc<CompilerError>) -> bool {
        let mut state = self.state.lock().unwrap();
        if !matches!(state.progress, Progress::Running) {
            drop(state);
            return false;
        }
        state.progress = Progress::Stopped(error);
        let signal = state.signal.upgrade();
        drop(state);
        if let Some(signal) = signal {
            signal.fire();
        }
        true
    }
}

impl CancellationHandle {
    pub fn cancel(&self) -> bool {
        self.operation
            .upgrade()
            .is_some_and(|operation| operation.stop(CompilerError::Cancelled))
    }
}

impl Signal {
    fn fire(&self) {
        let callback = {
            let mut state = self.state.lock().unwrap();
            let Some(callback) = state.callback.clone() else {
                return;
            };
            state.firing = true;
            callback
        };
        let _quiet = Quiet(self);
        callback();
    }
}

/// A callback that panics still has to leave the signal quiet, or the
/// registration waiting on it would wait forever.
struct Quiet<'a>(&'a Signal);

impl Drop for Quiet<'_> {
    fn drop(&mut self) {
        let mut state = self
            .0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.firing = false;
        drop(state);
        self.0.quiet.notify_all();
    }
}

impl Drop for StopRegistration {
    fn drop(&mut self) {
        let callback = {
            let mut state = self
                .signal
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let callback = state.callback.take();
            while state.firing {
                state = self
                    .signal
                    .quiet
                    .wait(state)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
            drop(state);
            callback
        };
        if let Some(operation) = self.operation.upgrade() {
            let mut state = operation.state.lock().unwrap();
            if state.signal.ptr_eq(&Arc::downgrade(&self.signal)) {
                state.signal = Weak::new();
            }
        }
        drop(callback);
    }
}

#[cfg(test)]
impl StopRegistration {
    pub(super) fn signal_lock_probe(&self) -> Arc<dyn Fn() -> bool + Send + Sync> {
        let signal = Arc::downgrade(&self.signal);
        Arc::new(move || {
            let Some(signal) = signal.upgrade() else {
                return true;
            };
            signal.state.try_lock().is_ok()
        })
    }
}
