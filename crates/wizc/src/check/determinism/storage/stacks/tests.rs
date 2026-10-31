use crate::check::determinism::driver::Frame;
use crate::check::determinism::storage::Stack;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;
use std::cell::Cell;

use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};

fn unlimited() -> CompilerControl {
    CompilerControl::new(CompilerProfile::default())
}

fn limited(work: u64, storage: u64) -> CompilerControl {
    CompilerControl::new(
        CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

fn frame_stack_lifecycle(budget: &dyn Budget) -> Result<(), CompilerError> {
    let mut stack = Stack::<Frame<'static>>::new(budget)?;
    let result = (|| {
        stack.push(budget, Frame::SetUnit)?;
        assert!(matches!(stack.pop(budget)?, Some(Frame::SetUnit)));
        assert!(stack.pop(budget)?.is_none());
        Ok(())
    })();
    stack.finish(budget, result)
}

#[test]
fn frame_stack_lifecycle_has_exact_and_one_under_resource_boundaries() {
    let measured = unlimited();
    frame_stack_lifecycle(&measured).unwrap();
    let usage = measured.usage();
    assert!(usage.work > 0 && usage.storage > 0);

    let exact = limited(usage.work, usage.storage);
    frame_stack_lifecycle(&exact).unwrap();
    assert_eq!(exact.usage(), usage);

    for budget in [
        limited(usage.work - 1, usage.storage),
        limited(usage.work, usage.storage - 1),
    ] {
        assert!(matches!(
            frame_stack_lifecycle(&budget),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
}

#[derive(Clone, Copy)]
enum InjectedStop {
    Error,
    Cancel,
    Panic,
}

struct PollBudget {
    control: CompilerControl,
    target: Option<(usize, InjectedStop)>,
    polls: Cell<usize>,
    triggered: Cell<bool>,
}

impl PollBudget {
    fn new(target: Option<(usize, InjectedStop)>) -> Self {
        Self {
            control: unlimited(),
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
            InjectedStop::Panic => panic!("injected frame-stack poll {target}"),
        }
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }
}

struct AdmissionBudget {
    control: CompilerControl,
    target: usize,
    stop: InjectedStop,
    seen: Cell<usize>,
    triggered: Cell<bool>,
}

impl AdmissionBudget {
    fn new(target: usize, stop: InjectedStop) -> Self {
        Self {
            control: unlimited(),
            target,
            stop,
            seen: Cell::new(0),
            triggered: Cell::new(false),
        }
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
            InjectedStop::Panic => panic!("injected frame-stack retirement admission"),
        }
    }
}

fn assert_stopped(stop: InjectedStop, run: impl FnOnce() -> Result<(), CompilerError>) {
    match stop {
        InjectedStop::Error => assert!(matches!(run(), Err(CompilerError::Invalidated))),
        InjectedStop::Cancel => assert!(matches!(run(), Err(CompilerError::Cancelled))),
        InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
    }
}

#[test]
fn frame_stack_lifecycle_handles_every_abnormal_poll() {
    let success = PollBudget::new(None);
    frame_stack_lifecycle(&success).unwrap();
    let polls = success.polls.get();
    assert!(polls > 0);

    for target in 1..=polls {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new(Some((target, stop)));
            assert_stopped(stop, || frame_stack_lifecycle(&budget));
            assert!(budget.triggered.get());
        }
    }
}

#[test]
fn frame_stack_lifecycle_handles_every_abnormal_admission() {
    let success = AdmissionBudget::new(usize::MAX, InjectedStop::Error);
    frame_stack_lifecycle(&success).unwrap();
    let admissions = success.seen.get();
    assert_eq!(admissions, 2);

    for target in 1..=admissions {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = AdmissionBudget::new(target, stop);
            assert_stopped(stop, || frame_stack_lifecycle(&budget));
            assert!(budget.triggered.get());
        }
    }
}
