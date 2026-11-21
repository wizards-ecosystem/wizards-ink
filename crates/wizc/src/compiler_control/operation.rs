use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use super::budget::{Budget, SpeculationDepth};

use super::{
    ACCOUNTING_VERSION, CompilerError, CompilerLimits, CompilerProfile, CompilerUsage,
    LOGICAL_NODE_BYTES, LimitField,
};

/// The most `work` a thread spends between visits to its operation's meter (ADR-0219).
const WORK_BATCH: u64 = 1_024;
/// The most `storage` a thread spends between visits to its operation's meter: as many nodes as `WORK_BATCH` is units.
const STORAGE_BATCH: u64 = WORK_BATCH * LOGICAL_NODE_BYTES;

thread_local! {
    #[cfg_attr(all(windows, target_env = "gnu"), expect(clippy::missing_const_for_thread_local, reason = "the initializer is already const; GNU Windows TLS expansion triggers this lint"))]
    static LEASE: Cell<Lease> = const { Cell::new(Lease::NONE) };
    #[cfg_attr(all(windows, target_env = "gnu"), expect(clippy::missing_const_for_thread_local, reason = "the initializer is already const; GNU Windows TLS expansion triggers this lint"))]
    static HOLDER: Holder = const { Holder(RefCell::new(Weak::new())) };
}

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
                publishing: AtomicBool::new(false),
                speculations: SpeculationDepth::default(),
                state: Mutex::new(State {
                    progress: Progress::Running,
                    usage: CompilerUsage::default(),
                    lent: Meters::default(),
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
        self.settle();
        self.operation
            .state
            .lock()
            .expect("an unpoisoned operation state")
            .usage
    }

    pub(crate) fn stop_reason(&self) -> Option<CompilerError> {
        let error = self.operation.stop_reason()?;
        self.settle();
        Some(error.as_ref().clone())
    }

    pub(crate) fn poll(&self) -> Result<(), CompilerError> {
        self.stop_reason().map_or(Ok(()), Err)
    }

    /// The stop, or `Invalidated` once publishing: what a charge of nothing answers, read without the lock.
    fn check(&self) -> Result<(), CompilerError> {
        self.poll()?;
        if self.operation.publishing.load(Ordering::Acquire) {
            return Err(CompilerError::Invalidated);
        }
        Ok(())
    }

    /// Returns this thread's unspent allowance, so the meter holds exactly what was charged.
    pub(crate) fn settle(&self) {
        if let Some(returned) = self.take_allowance() {
            self.operation
                .state
                .lock()
                .expect("an unpoisoned operation state")
                .settle(returned);
        }
    }

    pub(crate) fn try_publish(&self) -> Result<(), CompilerError> {
        let returned = self.take_allowance();
        let error = {
            let mut state = self
                .operation
                .state
                .lock()
                .expect("an unpoisoned operation state");
            if let Some(returned) = returned {
                state.settle(returned);
            }
            match &state.progress {
                Progress::Running => {
                    state.progress = Progress::Publishing;
                    self.operation.publishing.store(true, Ordering::Release);
                    return Ok(());
                }
                Progress::Stopped(error) => Arc::clone(error),
                Progress::Publishing => return Err(CompilerError::Invalidated),
            }
        };
        Err(error.as_ref().clone())
    }

    pub(crate) fn stop(&self, error: CompilerError) -> bool {
        self.settle();
        self.operation.stop(error)
    }

    pub(crate) fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.settle();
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
        if usage == CompilerUsage::default() {
            return self.check();
        }
        let metered = CompilerUsage {
            work: usage.work,
            storage: usage.storage,
            ..CompilerUsage::default()
        };
        if usage == metered
            && self.spend(Meters {
                work: usage.work,
                storage: usage.storage,
            })
        {
            return Ok(());
        }
        let limits = self.limits();
        self.precharge(|current| {
            current
                .checked_add(usage)
                .filter(|next| next.fits(limits))
                .ok_or_else(|| current.refused_by(usage, limits))
        })
    }

    #[inline]
    pub(crate) fn charge_work(&self, work: u64) -> Result<(), CompilerError> {
        if self.spend(Meters { work, storage: 0 }) {
            return Ok(());
        }
        self.precharge(|mut current| {
            current.work = current
                .work
                .checked_add(work)
                .filter(|total| *total <= self.limits().work)
                .ok_or(LimitField::Work)?;
            Ok(current)
        })
    }

    #[inline]
    pub(crate) fn charge_storage(&self, storage: u64) -> Result<(), CompilerError> {
        if self.spend(Meters { work: 0, storage }) {
            return Ok(());
        }
        self.precharge(|mut current| {
            current.storage = current
                .storage
                .checked_add(storage)
                .filter(|total| *total <= self.limits().storage)
                .ok_or(LimitField::Storage)?;
            Ok(current)
        })
    }

    #[inline]
    fn spend(&self, amount: Meters) -> bool {
        let operation = self.address();
        LEASE.with(|lease| {
            let mut held = lease.get();
            if held.operation != operation
                || amount.work > held.left.work
                || amount.storage > held.left.storage
            {
                return false;
            }
            held.left.work -= amount.work;
            held.left.storage -= amount.storage;
            lease.set(held);
            true
        })
    }

    fn address(&self) -> usize {
        Arc::as_ptr(&self.operation).addr()
    }

    /// This thread's allowance if it is this operation's; another operation's is settled first.
    fn take_allowance(&self) -> Option<Returned> {
        let held = LEASE.with(|lease| lease.replace(Lease::NONE));
        if held.operation == self.address() {
            return Some(held.returned());
        }
        held.settle();
        None
    }

    fn hold(&self, lent: Meters) {
        if lent == Meters::default() {
            return;
        }
        let operation = self.address();
        let held = HOLDER
            .try_with(|holder| {
                let Ok(mut weak) = holder.0.try_borrow_mut() else {
                    return false;
                };
                if weak.as_ptr().addr() != operation {
                    *weak = Arc::downgrade(&self.operation);
                }
                true
            })
            .unwrap_or(false);
        if held {
            LEASE.with(|lease| {
                lease.set(Lease {
                    operation,
                    lent,
                    left: lent,
                });
            });
        } else {
            self.operation
                .state
                .lock()
                .expect("an unpoisoned operation state")
                .settle(Returned {
                    spent: Meters::default(),
                    left: lent,
                });
        }
    }

    /// The exact charge, made with this thread's allowance returned; a running operation lends the next one.
    fn precharge(
        &self,
        update: impl FnOnce(CompilerUsage) -> Result<CompilerUsage, LimitField>,
    ) -> Result<(), CompilerError> {
        let returned = self.take_allowance();
        let error = {
            let mut state = self
                .operation
                .state
                .lock()
                .expect("an unpoisoned operation state");
            if let Some(returned) = returned {
                state.settle(returned);
            }
            match &state.progress {
                Progress::Stopped(error) => Arc::clone(error),
                Progress::Publishing => return Err(CompilerError::Invalidated),
                Progress::Running => match update(state.usage) {
                    Ok(next) => {
                        state.usage = next;
                        let lent = state.lend(self.limits());
                        drop(state);
                        self.hold(lent);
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
    publishing: AtomicBool,
    // One depth per request: a request never runs on two threads, and `RequestLease` refuses a second binding.
    speculations: SpeculationDepth,
}

impl Operation {
    fn stop_reason(&self) -> Option<Arc<CompilerError>> {
        // The lock orders what the flag only announces; a poisoned state panics at the next lock.
        if !self.stopped.load(Ordering::Relaxed) {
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
    lent: Meters,
}

impl State {
    fn settle(&mut self, returned: Returned) {
        let Returned { spent, left } = returned;
        self.usage.work += spent.work;
        self.usage.storage += spent.storage;
        self.lent.work -= spent.work + left.work;
        self.lent.storage -= spent.storage + left.storage;
    }

    /// The next batch, never past a limit: a thread's charges within it are exactly the charges the limit admits.
    fn lend(&mut self, limits: CompilerLimits) -> Meters {
        let lent = Meters {
            work: limits
                .work
                .saturating_sub(self.usage.work)
                .saturating_sub(self.lent.work)
                .min(WORK_BATCH),
            storage: limits
                .storage
                .saturating_sub(self.usage.storage)
                .saturating_sub(self.lent.storage)
                .min(STORAGE_BATCH),
        };
        self.lent.work += lent.work;
        self.lent.storage += lent.storage;
        lent
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
struct Meters {
    work: u64,
    storage: u64,
}

#[derive(Clone, Copy)]
struct Returned {
    spent: Meters,
    left: Meters,
}

/// One thread's batch of one operation's `work` and `storage`, spent without the operation's lock.
/// `HOLDER` keeps the operation's allocation, so its address names it while the lease is held.
#[derive(Clone, Copy)]
struct Lease {
    operation: usize,
    lent: Meters,
    left: Meters,
}

impl Lease {
    const NONE: Self = Self {
        operation: 0,
        lent: Meters {
            work: 0,
            storage: 0,
        },
        left: Meters {
            work: 0,
            storage: 0,
        },
    };

    fn returned(self) -> Returned {
        Returned {
            spent: Meters {
                work: self.lent.work - self.left.work,
                storage: self.lent.storage - self.left.storage,
            },
            left: self.left,
        }
    }

    /// Returns a lease to the operation that lent it, wherever that operation is charged now.
    fn settle(self) {
        if self.operation == 0 {
            return;
        }
        let _ = HOLDER.try_with(|holder| {
            if let Ok(weak) = holder.0.try_borrow() {
                self.settle_into(&weak);
            }
        });
    }

    fn settle_into(self, weak: &Weak<Operation>) {
        if self.operation == 0 || weak.as_ptr().addr() != self.operation {
            return;
        }
        if let Some(operation) = weak.upgrade() {
            operation
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .settle(self.returned());
        }
    }
}

struct Holder(RefCell<Weak<Operation>>);

impl Drop for Holder {
    fn drop(&mut self) {
        LEASE
            .with(|lease| lease.replace(Lease::NONE))
            .settle_into(self.0.get_mut());
    }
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
