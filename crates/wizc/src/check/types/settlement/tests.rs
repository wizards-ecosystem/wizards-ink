use super::*;

use std::cell::{Cell, RefCell};
use std::fmt::Debug;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::materialize::doubles::sampled_stops;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum StopAt {
    Admission(usize),
    Poll(usize),
}

struct StopBudget {
    control: CompilerControl,
    target: Option<(StopAt, InjectedStop)>,
    admissions: Cell<usize>,
    polls: Cell<usize>,
    admitted: RefCell<Vec<u64>>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl StopBudget {
    fn new(target: Option<(StopAt, InjectedStop)>) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            admissions: Cell::new(0),
            polls: Cell::new(0),
            admitted: RefCell::new(Vec::new()),
            usage_at_stop: Cell::new(None),
        }
    }

    fn stop(&self, at: StopAt) -> Result<(), CompilerError> {
        let Some((target, stop)) = self.target else {
            return Ok(());
        };
        if at != target {
            return Ok(());
        }
        self.usage_at_stop.set(Some(self.control.usage()));
        match stop {
            InjectedStop::Error => Err(CompilerError::Invalidated),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                self.control.poll()
            }
            InjectedStop::Panic => panic!("injected settlement stop"),
        }
    }
}

impl Budget for StopBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        self.stop(StopAt::Poll(poll))?;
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
        self.stop(StopAt::Admission(admission))
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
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

fn snapshot(unifier: &Unifier) -> Unifier {
    Unifier {
        bindings: unifier.bindings.clone(),
        trail: unifier.trail.clone(),
        row_trail: unifier.row_trail.clone(),
        transactions: unifier.transactions,
        term_heads: unifier.term_heads.clone(),
    }
}

fn assert_stopped<T: Debug>(
    budget: &StopBudget,
    stop: InjectedStop,
    run: impl FnOnce() -> Result<T, CompilerError>,
) {
    match stop {
        InjectedStop::Error | InjectedStop::Cancel => {
            let expected = match stop {
                InjectedStop::Error => CompilerError::Invalidated,
                InjectedStop::Cancel => CompilerError::Cancelled,
                InjectedStop::Panic => unreachable!(),
            };
            match run() {
                Err(error) => assert_eq!(error, expected),
                Ok(value) => panic!("settlement succeeded with {value:?}"),
            }
        }
        InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
    }
    assert_eq!(
        budget.control.usage(),
        budget.usage_at_stop.get().expect("injected stop usage")
    );
}

fn repeated() -> (Unifier, UnifierCheckpoint) {
    let mut unifier = Unifier::default();
    let _ = unifier.fresh();
    unifier.set(0, Some(Ty::List(Box::new(Ty::Int))));
    let checkpoint = unifier.checkpoint();
    unifier.set(0, Some(Ty::Tuple(vec![Ty::Bool, Ty::Str])));
    unifier.set(
        0,
        Some(Ty::Map(
            Box::new(Ty::Int),
            Box::new(Ty::List(Box::new(Ty::Float))),
        )),
    );
    let _ = unifier.fresh();
    unifier.set(
        1,
        Some(Ty::Fn(
            vec![Ty::Str],
            Box::new(Ty::Bool),
            crate::check::types::Row::free(),
        )),
    );
    (unifier, checkpoint)
}

fn nested() -> (Unifier, UnifierCheckpoint, UnifierCheckpoint) {
    let mut unifier = Unifier::default();
    let _ = unifier.fresh();
    unifier.set(0, Some(Ty::List(Box::new(Ty::Int))));
    let outer = unifier.checkpoint();
    unifier.set(0, Some(Ty::Tuple(vec![Ty::Bool, Ty::Str])));
    let inner = unifier.checkpoint();
    unifier.set(
        0,
        Some(Ty::Fn(
            Vec::new(),
            Box::new(Ty::unit()),
            crate::check::types::Row::free(),
        )),
    );
    let _ = unifier.fresh();
    unifier.set(1, Some(Ty::List(Box::new(Ty::Str))));
    (unifier, outer, inner)
}

fn nested_inner() -> (Unifier, UnifierCheckpoint) {
    let (unifier, _, inner) = nested();
    (unifier, inner)
}

fn outer_after_inner_rollback() -> (Unifier, UnifierCheckpoint) {
    let (mut unifier, outer, inner) = nested();
    unifier.rollback(inner);
    (unifier, outer)
}

fn outer_after_inner_commit() -> (Unifier, UnifierCheckpoint) {
    let (mut unifier, outer, inner) = nested();
    unifier.commit(inner);
    (unifier, outer)
}

fn scratch_only() -> (Unifier, UnifierCheckpoint) {
    (
        Unifier {
            bindings: vec![None, None]
                .into_iter()
                .map(crate::check::types::unifier::Slot::Variable)
                .collect(),
            trail: vec![(0, None), (0, None), (1, None)],
            row_trail: Vec::new(),
            transactions: 1,
            term_heads: std::collections::HashMap::new(),
        },
        UnifierCheckpoint {
            bindings: 0,
            trail: 0,
            row_trail: 0,
            depth: 1,
        },
    )
}

fn assert_exact_settlement(
    build: fn() -> (Unifier, UnifierCheckpoint),
    rollback: bool,
    future: u64,
    work: u64,
    storage: u64,
) {
    let mut limits = vec![(work, storage, true), (work - 1, storage, false)];
    if storage != 0 {
        limits.push((work, storage - 1, false));
    }
    for (work_limit, storage_limit, succeeds) in limits {
        let (unifier, checkpoint) = build();
        let before = snapshot(&unifier);
        let budget = control(work_limit, storage_limit);
        let result = unifier.settlement_work_in(&checkpoint, rollback, &budget);
        if succeeds {
            assert_eq!(result, Ok(future));
            assert_eq!(
                budget.usage(),
                CompilerUsage {
                    work,
                    storage,
                    ..CompilerUsage::default()
                }
            );
        } else {
            let error = result.unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(budget.poll(), Err(error));
        }
        assert_eq!(unifier, before);
    }
}

#[test]
fn settlement_inspection_has_exact_success_and_one_under_bills() {
    assert_exact_settlement(repeated, true, 28, 94, 1152);
    assert_exact_settlement(repeated, false, 18, 24, 512);
    assert_exact_settlement(nested_inner, false, 2, 1, 0);
    assert_exact_settlement(nested_inner, true, 17, 62, 672);
    assert_exact_settlement(outer_after_inner_rollback, false, 8, 10, 224);
    assert_exact_settlement(outer_after_inner_commit, true, 24, 85, 960);
}

#[test]
fn restored_bindings_cover_every_owner_and_atomic_boundary() {
    let (unifier, checkpoint) = scratch_only();
    let before = snapshot(&unifier);
    let success = StopBudget::new(None);
    assert_eq!(
        unifier.settlement_work_in(&checkpoint, true, &success),
        Ok(13)
    );
    assert_eq!(success.admitted.borrow().as_slice(), [1, 3, 3]);
    assert_eq!(success.polls.get(), 11);
    assert_eq!(
        success.control.usage(),
        CompilerUsage {
            work: 68,
            storage: 224,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(unifier, before);

    for target in [
        StopAt::Admission(1),
        StopAt::Admission(2),
        StopAt::Admission(3),
    ]
    .into_iter()
    .chain(sampled_stops(success.polls.get()).map(StopAt::Poll))
    {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = StopBudget::new(Some((target, stop)));
            assert_stopped(&budget, stop, || {
                unifier.settlement_work_in(&checkpoint, true, &budget)
            });
            let admitted = match target {
                StopAt::Admission(1) | StopAt::Poll(1 | 2) => &[1][..],
                StopAt::Admission(2) | StopAt::Poll(3..=5) => &[1, 3][..],
                _ => &[1, 3, 3][..],
            };
            assert_eq!(budget.admitted.borrow().as_slice(), admitted);
            assert_eq!(unifier, before);
        }
    }

    for (work, storage) in [(17, 224), (67, 224), (68, 223)] {
        let budget = control(work, storage);
        assert!(matches!(
            unifier.settlement_work_in(&checkpoint, true, &budget),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(unifier, before);
    }
}

#[test]
fn malformed_trail_retires_populated_scratch_without_changing_the_unifier() {
    let unifier = Unifier {
        bindings: vec![None]
            .into_iter()
            .map(crate::check::types::unifier::Slot::Variable)
            .collect(),
        trail: vec![(99, None), (0, None)],
        row_trail: Vec::new(),
        transactions: 1,
        term_heads: std::collections::HashMap::new(),
    };
    let checkpoint = UnifierCheckpoint {
        bindings: 0,
        trail: 0,
        row_trail: 0,
        depth: 1,
    };
    let before = snapshot(&unifier);
    let budget = StopBudget::new(None);
    assert_eq!(
        unifier.settlement_work_in(&checkpoint, true, &budget),
        Err(CompilerError::Invalidated)
    );
    assert_eq!(budget.admitted.borrow().as_slice(), [1, 3]);
    assert_eq!(budget.polls.get(), 5);
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 24,
            storage: 160,
            ..CompilerUsage::default()
        }
    );
    let stopped = budget.control.usage();
    assert_eq!(budget.poll(), Err(CompilerError::Invalidated));
    assert_eq!(budget.control.usage(), stopped);
    assert_eq!(unifier, before);
}

#[test]
fn reverse_overwrites_count_current_and_intermediate_values_once() {
    let (mut unifier, checkpoint) = repeated();
    let before = snapshot(&unifier);
    let budget = CompilerControl::new(CompilerProfile::default());
    let rollback = unifier
        .settlement_work_in(&checkpoint, true, &budget)
        .unwrap();
    let commit = unifier
        .settlement_work_in(&checkpoint, false, &budget)
        .unwrap();
    // Rollback: dispatch 2, three trail triples, discarded types 7+4+5, one empty binding.
    assert_eq!(rollback, 28);
    // Commit: dispatch/checkpoint 2, three trail tuples, and old types 3+4.
    assert_eq!(commit, 18);
    assert_eq!(unifier, before);
    let inspected = budget.usage();
    budget.work(rollback).unwrap();
    assert_eq!(budget.usage().work, inspected.work + rollback);
    unifier.rollback(checkpoint);
    assert_eq!(
        unifier.bindings,
        [Some(Ty::List(Box::new(Ty::Int)))].map(crate::check::types::unifier::Slot::Variable)
    );
    assert!(unifier.trail.is_empty());
    assert_eq!(unifier.transactions, 0);
}

#[test]
fn nested_commit_retains_trail_until_the_selected_parent_settlement() {
    for rollback_inner in [false, true] {
        let mut unifier = Unifier::default();
        let _ = unifier.fresh();
        unifier.set(0, Some(Ty::List(Box::new(Ty::Int))));
        let outer = unifier.checkpoint();
        unifier.set(0, Some(Ty::Tuple(vec![Ty::Bool, Ty::Str])));
        let inner = unifier.checkpoint();
        unifier.set(
            0,
            Some(Ty::Fn(
                Vec::new(),
                Box::new(Ty::unit()),
                crate::check::types::Row::free(),
            )),
        );
        let _ = unifier.fresh();
        unifier.set(1, Some(Ty::List(Box::new(Ty::Str))));
        let before = snapshot(&unifier);
        let budget = CompilerControl::new(CompilerProfile::default());
        assert_eq!(
            unifier.settlement_work_in(&inner, false, &budget).unwrap(),
            2
        );
        assert_eq!(
            budget.usage(),
            CompilerUsage {
                work: 1,
                ..CompilerUsage::default()
            }
        );
        assert_eq!(
            unifier.settlement_work_in(&inner, true, &budget).unwrap(),
            17
        );
        assert_eq!(unifier, before);
        if rollback_inner {
            budget.work(17).unwrap();
            unifier.rollback(inner);
            assert_eq!(unifier.trail.len(), 1);
            assert_eq!(unifier.bindings.len(), 1);
            assert_eq!(
                unifier.settlement_work_in(&outer, false, &budget).unwrap(),
                8
            );
            budget.work(8).unwrap();
            unifier.commit(outer);
            assert_eq!(
                unifier.bindings,
                [Some(Ty::Tuple(vec![Ty::Bool, Ty::Str]))]
                    .map(crate::check::types::unifier::Slot::Variable)
            );
        } else {
            budget.work(2).unwrap();
            unifier.commit(inner);
            assert_eq!(unifier.trail.len(), 3);
            assert_eq!(unifier.bindings.len(), 2);
            assert_eq!(
                unifier.settlement_work_in(&outer, true, &budget).unwrap(),
                24
            );
            budget.work(24).unwrap();
            unifier.rollback(outer);
            assert_eq!(
                unifier.bindings,
                [Some(Ty::List(Box::new(Ty::Int)))]
                    .map(crate::check::types::unifier::Slot::Variable)
            );
        }
        assert!(unifier.trail.is_empty());
        assert_eq!(unifier.transactions, 0);
    }
}

#[test]
fn refusal_and_cancellation_leave_the_checkpoint_and_unifier_untouched() {
    let (mut unifier, checkpoint) = repeated();
    let before = snapshot(&unifier);
    for budget in [
        control(0, CompilerLimits::V1.storage),
        control(CompilerLimits::V1.work, 0),
    ] {
        assert!(matches!(
            unifier.settlement_work_in(&checkpoint, true, &budget),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(unifier, before);
        assert!(matches!(
            budget.poll(),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
    let cancelled = CompilerControl::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        unifier.settlement_work_in(&checkpoint, true, &cancelled),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());
    assert_eq!(unifier, before);
    unifier.rollback(checkpoint);
    assert_eq!(
        unifier.bindings,
        [Some(Ty::List(Box::new(Ty::Int)))].map(crate::check::types::unifier::Slot::Variable)
    );
}

#[test]
fn future_disposal_is_refused_only_when_the_caller_charges_its_selected_branch() {
    let (mut unifier, checkpoint) = repeated();
    let before = snapshot(&unifier);
    let probe = CompilerControl::new(CompilerProfile::default());
    let future = unifier
        .settlement_work_in(&checkpoint, true, &probe)
        .unwrap();
    let inspection = probe.usage();
    let limited = control(inspection.work + future - 1, inspection.storage);
    assert_eq!(
        unifier
            .settlement_work_in(&checkpoint, true, &limited)
            .unwrap(),
        future
    );
    assert_eq!(limited.usage(), inspection);
    assert!(matches!(
        limited.work(future),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(unifier, before);
    unifier.rollback(checkpoint);
    assert_eq!(
        unifier.bindings,
        [Some(Ty::List(Box::new(Ty::Int)))].map(crate::check::types::unifier::Slot::Variable)
    );
}

#[test]
fn settlement_rejects_an_outer_checkpoint_while_its_child_is_open() {
    let mut unifier = Unifier::default();
    let outer = unifier.checkpoint();
    let inner = unifier.checkpoint();
    let before = snapshot(&unifier);
    let budget = CompilerControl::new(CompilerProfile::default());
    assert_eq!(
        unifier.settlement_work_in(&outer, true, &budget),
        Err(CompilerError::Invalidated)
    );
    assert_eq!(unifier, before);
    assert_eq!(budget.poll(), Err(CompilerError::Invalidated));
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work: 1,
            ..CompilerUsage::default()
        }
    );
    unifier.commit(inner);
    unifier.rollback(outer);
    assert!(!unifier.has_open_transaction());
}
