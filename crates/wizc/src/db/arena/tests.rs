use super::*;

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage, LOGICAL_SLOT_BYTES};

#[derive(Clone, Copy)]
pub(in crate::db) enum Fault {
    None,
    CancelAfterCharge(usize),
    CancelBeforePoll(usize),
    PanicAfterCharge(usize),
}

pub(in crate::db) struct ProbeBudget {
    pub(in crate::db) control: CompilerControl,
    fault: Fault,
    lock: Option<Box<dyn Fn() -> bool>>,
    pub(in crate::db) charges: Cell<usize>,
    pub(in crate::db) polls: Cell<usize>,
    pub(in crate::db) charged: RefCell<Vec<CompilerUsage>>,
    /// The charges, polls and stops a watching probe saw, and how many of
    /// them found the watched lock held.
    pub(in crate::db) watched: Cell<usize>,
    pub(in crate::db) held: Cell<usize>,
}

impl ProbeBudget {
    pub(in crate::db) fn new(control: CompilerControl, fault: Fault) -> Self {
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

    /// Asks `available` at every charge, poll and stop whether the lock it
    /// watches is free.
    #[must_use]
    pub(in crate::db) fn watching(self, available: impl Fn() -> bool + 'static) -> Self {
        Self {
            lock: Some(Box::new(available)),
            ..self
        }
    }

    /// Every fault that lands on one of the boundaries a probe run crossed.
    pub(in crate::db) fn faults(charges: usize, polls: usize) -> impl Iterator<Item = Fault> {
        (1..=charges)
            .map(Fault::CancelAfterCharge)
            .chain((1..=polls).map(Fault::CancelBeforePoll))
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
        self.control.stop_error(self.control.budget_error())
    }
}

fn control(work: u64, storage: u64) -> CompilerControl {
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

fn generous() -> CompilerControl {
    control(1_000_000, 1_000_000)
}

fn push<T>(arena: &mut Arena<T>, budget: &dyn Budget, value: T) -> Handle<T> {
    let reserved = arena.reserve(budget).unwrap();
    arena.insert(reserved, value)
}

/// Live records, free slots, and the record and free-list slots reserved alike.
fn snapshot<T>(arena: &Arena<T>) -> (usize, usize, u64) {
    (arena.live(), arena.free_slots(), arena.logical_capacity())
}

fn insertion_usage() -> CompilerUsage {
    let budget = generous();
    let mut arena = Arena::default();
    push(&mut arena, &budget, 1);
    budget.usage()
}

fn retain_usage() -> CompilerUsage {
    let setup = generous();
    let mut arena = Arena::default();
    let handle = push(&mut arena, &setup, 1);
    let budget = generous();
    arena.retain(&budget, handle).unwrap();
    budget.usage()
}

fn insertion_boundaries() -> (usize, usize) {
    let probe = ProbeBudget::new(generous(), Fault::None);
    let mut arena = Arena::default();
    push(&mut arena, &probe, 1);
    (probe.charges.get(), probe.polls.get())
}

#[test]
fn handles_compare_and_hash_by_slot_and_generation_only() {
    let budget = generous();
    let mut arena = Arena::default();
    let a = push(&mut arena, &budget, "a");
    let same = a;
    assert_eq!(a, same);
    assert_eq!(format!("{a:?}"), "Handle(0@1)");
    assert_eq!(arena.release(a), Some("a"));
    let reused = push(&mut arena, &budget, "b");
    assert_ne!(a, reused);
    assert_eq!(format!("{reused:?}"), "Handle(0@2)");
    let mut set = std::collections::HashSet::new();
    set.insert(a);
    assert!(!set.contains(&reused));
    assert!(set.contains(&same));
}

#[test]
fn insertion_prefers_a_freed_slot_and_keeps_the_capacity() {
    let budget = generous();
    let mut arena = Arena::default();
    let a = push(&mut arena, &budget, "a");
    let b = push(&mut arena, &budget, "b");
    assert_eq!(snapshot(&arena), (2, 0, 8));
    assert_eq!(arena.release(a), Some("a"));
    assert_eq!(snapshot(&arena), (1, 1, 8));
    let c = push(&mut arena, &budget, "c");
    assert_eq!(snapshot(&arena), (2, 0, 8));
    assert_eq!(arena.resolve(&budget, b).unwrap(), &"b");
    assert_eq!(arena.resolve(&budget, c).unwrap(), &"c");
    for value in ["d", "e", "f", "g"] {
        push(&mut arena, &budget, value);
    }
    assert_eq!(snapshot(&arena), (6, 0, 16));
}

#[test]
fn a_stale_generation_refuses_resolve_and_retain_with_invalidated() {
    let mut arena = Arena::default();
    let setup = generous();
    let stale = push(&mut arena, &setup, 1);
    assert_eq!(arena.release(stale), Some(1));
    let fresh = push(&mut arena, &setup, 2);

    let resolving = generous();
    assert_eq!(
        arena.resolve(&resolving, stale),
        Err(CompilerError::Invalidated)
    );
    assert_eq!(resolving.stop_reason(), Some(CompilerError::Invalidated));
    let retaining = generous();
    assert_eq!(
        arena.retain(&retaining, stale),
        Err(CompilerError::Invalidated)
    );
    assert_eq!(retaining.stop_reason(), Some(CompilerError::Invalidated));
    assert_eq!(arena.release(stale), None);
    assert_eq!(arena.resolve(&generous(), fresh), Ok(&2));
    assert_eq!(snapshot(&arena), (1, 0, 8));
}

#[test]
fn every_owner_releases_once_and_the_last_release_returns_the_value() {
    let budget = generous();
    let mut arena = Arena::default();
    let handle = push(&mut arena, &budget, "shared");
    arena.retain(&budget, handle).unwrap();
    arena.retain(&budget, handle).unwrap();
    assert_eq!(arena.release(handle), None);
    assert_eq!(arena.release(handle), None);
    assert_eq!(arena.live(), 1);
    assert_eq!(arena.release(handle), Some("shared"));
    assert_eq!(snapshot(&arena), (0, 1, 8));
    assert_eq!(arena.release(handle), None);
    assert_eq!(snapshot(&arena), (0, 1, 8));
}

#[test]
fn insertion_charges_records_and_the_free_list_before_reserving() {
    let usage = insertion_usage();
    assert_eq!(usage.storage, 2 * 4 * LOGICAL_SLOT_BYTES);
    assert_eq!(usage.work, 1);
    for (work, storage) in [
        (usage.work, usage.storage),
        (usage.work - 1, usage.storage),
        (usage.work, usage.storage - 1),
    ] {
        let budget = control(work, storage);
        let mut arena = Arena::<u8>::default();
        let result = arena.reserve(&budget);
        if (work, storage) == (usage.work, usage.storage) {
            let reserved = result.unwrap();
            arena.insert(reserved, 1);
            assert_eq!(snapshot(&arena), (1, 0, 8));
        } else {
            let error = result.err().unwrap();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!((arena.live(), arena.free_slots()), (0, 0));
            assert_eq!(budget.stop_reason(), Some(error));
        }
    }
}

#[test]
fn growth_charges_relocation_work_for_the_records_that_move() {
    let budget = generous();
    let mut arena = Arena::default();
    for value in 0..5 {
        push(&mut arena, &budget, value);
    }
    let usage = budget.usage();
    assert_eq!(usage.storage, 2 * 8 * LOGICAL_SLOT_BYTES);
    assert_eq!(usage.work, 5 + 4);
    assert_eq!(arena.logical_capacity(), 2 * 8);
}

#[test]
fn retention_is_constant_scalar_work_with_an_exact_boundary() {
    let usage = retain_usage();
    assert_eq!(
        usage,
        CompilerUsage {
            work: 2,
            ..CompilerUsage::default()
        }
    );
    let setup = generous();
    let mut arena = Arena::default();
    let handle = push(&mut arena, &setup, 1);
    let one_under = control(usage.work - 1, 0);
    assert!(matches!(
        arena.retain(&one_under, handle),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(arena.release(handle), Some(1));
}

#[test]
fn cancellation_at_each_insertion_boundary_leaves_no_record() {
    let (charges, polls) = insertion_boundaries();
    assert!(charges > 0 && polls > 0);
    for fault in ProbeBudget::faults(charges, polls) {
        let probe = ProbeBudget::new(generous(), fault);
        let mut arena = Arena::<u8>::default();
        assert_eq!(
            arena.reserve(&probe).err().unwrap(),
            CompilerError::Cancelled
        );
        assert_eq!((arena.live(), arena.free_slots()), (0, 0));
    }
}

#[test]
fn a_panic_after_a_charge_leaves_no_record() {
    let (charges, _) = insertion_boundaries();
    for target in 1..=charges {
        let probe = ProbeBudget::new(generous(), Fault::PanicAfterCharge(target));
        let mut arena = Arena::<u8>::default();
        let result = catch_unwind(AssertUnwindSafe(|| {
            let _ = arena.reserve(&probe);
        }));
        assert!(result.is_err());
        assert_eq!((arena.live(), arena.free_slots()), (0, 0));
    }
}

#[test]
fn releases_charge_nothing() {
    let budget = generous();
    let mut arena = Arena::default();
    let handles: Vec<_> = (0..5)
        .map(|value| push(&mut arena, &budget, value))
        .collect();
    let before = budget.usage();
    for handle in handles {
        arena.release(handle);
    }
    assert_eq!(budget.usage(), before);
    assert_eq!(snapshot(&arena), (0, 5, 16));
}
