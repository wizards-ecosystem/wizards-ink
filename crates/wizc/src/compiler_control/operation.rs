use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};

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
    stopped: AtomicBool,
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

#[derive(Clone)]
pub struct CancellationHandle {
    operation: Weak<Operation>,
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
                stopped: AtomicBool::new(false),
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
        self.precharge_admitted(|current| update(current).filter(|usage| usage.fits(self.limits())))
    }

    fn precharge_admitted(
        &self,
        update: impl FnOnce(CompilerUsage) -> Option<CompilerUsage>,
    ) -> Result<(), CompilerError> {
        let error = {
            let mut state = self.operation.state.lock().unwrap();
            match &state.progress {
                Progress::Stopped(error) => Arc::clone(error),
                Progress::Publishing => return Err(CompilerError::Invalidated),
                Progress::Running => {
                    if let Some(next) = update(state.usage) {
                        state.usage = next;
                        return Ok(());
                    }
                    let error = Arc::clone(&self.operation.budget_error);
                    state.progress = Progress::Stopped(Arc::clone(&error));
                    self.operation.stopped.store(true, Ordering::Release);
                    error
                }
            }
        };
        Err(error.as_ref().clone())
    }

    pub(crate) fn check_source_bytes(&self, bytes: u64) -> Result<(), CompilerError> {
        self.precharge(|usage| (bytes <= self.limits().source_bytes).then_some(usage))
    }

    pub(crate) fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.precharge(|current| current.checked_add(usage))
    }

    pub(crate) fn charge_work(&self, work: u64) -> Result<(), CompilerError> {
        self.precharge_admitted(|mut current| {
            current.work = current.work.checked_add(work)?;
            (current.work <= self.limits().work).then_some(current)
        })
    }

    pub(crate) fn charge_storage(&self, storage: u64) -> Result<(), CompilerError> {
        self.precharge_admitted(|mut current| {
            current.storage = current.storage.checked_add(storage)?;
            (current.storage <= self.limits().storage).then_some(current)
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
}

impl super::materialize::Budget for CompilerControl {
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
        self.stop_error(self.budget_error())
    }
}

impl Operation {
    fn stop_reason(&self) -> Option<Arc<CompilerError>> {
        if !self.stopped.load(Ordering::Acquire) && !self.state.is_poisoned() {
            return None;
        }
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
        self.stopped.store(true, Ordering::Release);
        drop(state);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polling_keeps_poisoned_state_visible_before_and_after_a_stop() {
        for stopped in [false, true] {
            let control = CompilerControl::new(CompilerProfile::default());
            if stopped {
                assert!(control.stop(CompilerError::Cancelled));
            }
            let poisoning = control.clone();
            assert!(
                std::thread::spawn(move || {
                    let _state = poisoning.operation.state.lock().unwrap();
                    panic!("poison the compiler state");
                })
                .join()
                .is_err()
            );
            assert!(std::panic::catch_unwind(|| control.poll()).is_err());
            assert!(std::panic::catch_unwind(|| control.charge_work(0)).is_err());
            assert!(std::panic::catch_unwind(|| control.charge_storage(0)).is_err());
        }
    }
}
