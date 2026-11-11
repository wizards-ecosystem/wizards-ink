use crate::compiler_control::materialize::doubles::sampled_stops;
use std::cell::{Cell, RefCell};
use std::hash::Hasher;

use crate::compiler_control::budget::Budget;
use crate::compiler_control::{CompilerControl, CompilerError, CompilerUsage};

/// A phase call on a seeded input: the seed's and ledger's lookups, a visit, the result.
pub(super) const KNOWN_PHASE_WORK: u64 = (8 + 1) + (8 + 1) + (8 + 1) + 1 + 1;

#[derive(Clone, Copy)]
pub(super) enum Fault {
    None,
    CancelAfterCharge(usize),
    CancelBeforePoll(usize),
    PanicAfterCharge(usize),
}

pub(super) struct ProbeBudget {
    pub(super) control: CompilerControl,
    fault: Fault,
    lock: Option<Box<dyn Fn() -> bool>>,
    pub(super) charges: Cell<usize>,
    pub(super) polls: Cell<usize>,
    pub(super) charged: RefCell<Vec<CompilerUsage>>,
    /// The charges, polls and stops a watching probe saw, and how many found the lock held.
    pub(super) watched: Cell<usize>,
    pub(super) held: Cell<usize>,
}

impl ProbeBudget {
    pub(super) fn new(control: CompilerControl, fault: Fault) -> Self {
        Self {
            control,
            fault,
            lock: None,
            charges: Cell::new(0),
            polls: Cell::new(0),
            charged: RefCell::new(Vec::new()),
            watched: Cell::new(0),
            held: Cell::new(0),
        }
    }

    /// A probe asking `available` at every charge, poll and stop whether the lock is free.
    #[must_use]
    pub(super) fn watching(self, available: impl Fn() -> bool + 'static) -> Self {
        Self {
            lock: Some(Box::new(available)),
            ..self
        }
    }

    /// Every fault that lands on one of the boundaries a probe run crossed.
    pub(super) fn faults(charges: usize, polls: usize) -> impl Iterator<Item = Fault> {
        (1..=charges)
            .map(Fault::CancelAfterCharge)
            .chain(sampled_stops(polls).map(Fault::CancelBeforePoll))
    }

    fn watch(&self) {
        if let Some(available) = &self.lock {
            self.watched.set(self.watched.get() + 1);
            if !available() {
                self.held.set(self.held.get() + 1);
            }
        }
    }
}

impl Budget for ProbeBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.watch();
        self.control.charge(usage)?;
        let count = self.charges.get() + 1;
        self.charges.set(count);
        self.charged.borrow_mut().push(usage);
        match self.fault {
            Fault::CancelAfterCharge(target) if target == count => {
                assert!(self.control.cancel_handle().cancel());
            }
            Fault::PanicAfterCharge(target) if target == count => {
                panic!("injected panic after a charge")
            }
            Fault::None
            | Fault::CancelAfterCharge(_)
            | Fault::CancelBeforePoll(_)
            | Fault::PanicAfterCharge(_) => {}
        }
        Ok(())
    }

    fn poll(&self) -> Result<(), CompilerError> {
        self.watch();
        let count = self.polls.get() + 1;
        self.polls.set(count);
        if matches!(self.fault, Fault::CancelBeforePoll(target) if target == count) {
            assert!(self.control.cancel_handle().cancel());
        }
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.watch();
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.watch();
        self.control.overflow_error()
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

#[derive(Default)]
pub(super) struct Collision;

impl Hasher for Collision {
    fn finish(&self) -> u64 {
        0
    }

    fn write(&mut self, _: &[u8]) {}
}

/// A role's warm retention over a held root of `root` bytes: find, lookup, retention, membership.
pub(super) fn warm_role_work(root: u64) -> u64 {
    (root + 2) + 9 + 1 + 1 + (1 + 2 * root) + 1 + 9 + 2 + (1 + 9)
}
