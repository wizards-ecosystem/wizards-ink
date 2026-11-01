use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::compiler_control::{CompilerControl, CompilerError, CompilerProfile, CompilerUsage};

use super::Budget;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum InjectedStop {
    Error,
    Cancel,
    Panic,
}

pub(crate) struct CancelAtBudget {
    pub(crate) control: CompilerControl,
    pub(crate) work: u64,
}

impl Budget for CancelAtBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)?;
        if self.control.usage().work == self.work {
            self.control.cancel_handle().cancel();
        }
        Ok(())
    }

    fn poll(&self) -> Result<(), CompilerError> {
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }
}

pub(crate) struct AdmissionBudget {
    control: CompilerControl,
    target: Option<(usize, InjectedStop)>,
    admissions: Cell<usize>,
    pub(crate) admitted: RefCell<Vec<u64>>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl AdmissionBudget {
    pub(crate) fn new(target: Option<(usize, InjectedStop)>) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            admissions: Cell::new(0),
            admitted: RefCell::new(Vec::new()),
            usage_at_stop: Cell::new(None),
        }
    }

    pub(crate) fn assert_stopped(&self, target: usize, expected: &[u64]) {
        assert_eq!(self.admissions.get(), target);
        assert_eq!(self.admitted.borrow().as_slice(), &expected[..target]);
        assert_eq!(
            self.control.usage(),
            self.usage_at_stop.get().expect("stop usage")
        );
    }
}

impl Budget for AdmissionBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }

    fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
        self.control.admit_retirement(work)?;
        self.admitted.borrow_mut().push(work);
        let admission = self.admissions.get() + 1;
        self.admissions.set(admission);
        let Some((target, stop)) = self.target else {
            return Ok(());
        };
        if admission != target {
            return Ok(());
        }
        self.usage_at_stop.set(Some(self.control.usage()));
        match stop {
            InjectedStop::Error => Err(CompilerError::Invalidated),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                Ok(())
            }
            InjectedStop::Panic => panic!("retirement admission {target}"),
        }
    }
}

pub(crate) struct PollBudget {
    control: CompilerControl,
    target: Option<(usize, InjectedStop)>,
    pub(crate) polls: Cell<usize>,
    pub(crate) triggered: Cell<bool>,
}

impl PollBudget {
    pub(crate) fn new(target: Option<(usize, InjectedStop)>) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            polls: Cell::new(0),
            triggered: Cell::new(false),
        }
    }
}

impl Budget for PollBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        let Some((target, stop)) = self.target else {
            return self.control.poll();
        };
        if poll != target {
            return self.control.poll();
        }
        self.triggered.set(true);
        match stop {
            InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                self.control.poll()
            }
            InjectedStop::Panic => panic!("injected poll {target}"),
        }
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }
}

pub(crate) struct WorkAdmissionBudget {
    control: CompilerControl,
    target: usize,
    stop: InjectedStop,
    pub(crate) seen: Cell<usize>,
    pub(crate) triggered: Cell<bool>,
}

impl WorkAdmissionBudget {
    pub(crate) fn new(target: usize, stop: InjectedStop) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            stop,
            seen: Cell::new(0),
            triggered: Cell::new(false),
        }
    }
}

impl Budget for WorkAdmissionBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }

    fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
        self.control.work(work)?;
        let seen = self.seen.get() + 1;
        self.seen.set(seen);
        if seen != self.target {
            return Ok(());
        }
        self.triggered.set(true);
        match self.stop {
            InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                self.control.poll()
            }
            InjectedStop::Panic => panic!("injected retirement admission"),
        }
    }
}

pub(crate) struct StopAtPollBudget {
    pub(crate) control: CompilerControl,
    stop_at: usize,
    stop: InjectedStop,
    pub(crate) polls: Cell<usize>,
}

impl StopAtPollBudget {
    pub(crate) fn new(stop_at: usize, stop: InjectedStop) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            stop_at,
            stop,
            polls: Cell::new(0),
        }
    }
}

impl Budget for StopAtPollBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        if poll == self.stop_at {
            return match self.stop {
                InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
                InjectedStop::Cancel => {
                    self.control.cancel_handle().cancel();
                    self.control.poll()
                }
                InjectedStop::Panic => panic!("injected diagnostic publication panic"),
            };
        }
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }
}

pub(crate) fn assert_stopped<R>(
    stop: InjectedStop,
    run: impl FnOnce() -> Result<R, CompilerError>,
) {
    match stop {
        InjectedStop::Error => assert!(matches!(run(), Err(CompilerError::Invalidated))),
        InjectedStop::Cancel => assert!(matches!(run(), Err(CompilerError::Cancelled))),
        InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
    }
}
