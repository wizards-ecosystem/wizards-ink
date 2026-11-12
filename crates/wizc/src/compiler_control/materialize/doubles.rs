use std::cell::{Cell, RefCell};

use crate::compiler_control::{CompilerControl, CompilerError, CompilerProfile, CompilerUsage};

use super::Budget;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum InjectedStop {
    Error,
    Cancel,
    Panic,
}

/// The stops a boundary test injects: all `count` with `WIZZY_EVERY_STOP` set, else the first, the last and eight between.
pub(crate) fn sampled_stops(count: usize) -> impl Iterator<Item = usize> {
    let stride = if std::env::var_os("WIZZY_EVERY_STOP").is_some() {
        1
    } else {
        count.div_ceil(8).max(1)
    };
    (1..=count)
        .step_by(stride)
        .chain((count > 1 && !(count - 1).is_multiple_of(stride)).then_some(count))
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

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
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

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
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

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}
