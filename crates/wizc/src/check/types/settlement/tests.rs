use super::*;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};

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
        transactions: unifier.transactions,
    }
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
    unifier.set(1, Some(Ty::Fn(vec![Ty::Str], Box::new(Ty::Bool))));
    (unifier, checkpoint)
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
    // Rollback: dispatch/checkpoint 2, three trail/assignment/Option triples,
    // discarded types 7+4+5, and one truncated empty binding.
    assert_eq!(rollback, 28);
    // Commit: dispatch/checkpoint 2, three trail/Option pairs, old types 3+4.
    assert_eq!(commit, 15);
    assert_eq!(unifier, before);
    let inspected = budget.usage();
    budget.work(rollback).unwrap();
    assert_eq!(budget.usage().work, inspected.work + rollback);
    unifier.rollback(checkpoint);
    assert_eq!(unifier.bindings, [Some(Ty::List(Box::new(Ty::Int)))]);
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
        unifier.set(0, Some(Ty::Fn(Vec::new(), Box::new(Ty::unit()))));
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
                7
            );
            budget.work(7).unwrap();
            unifier.commit(outer);
            assert_eq!(unifier.bindings, [Some(Ty::Tuple(vec![Ty::Bool, Ty::Str]))]);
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
            assert_eq!(unifier.bindings, [Some(Ty::List(Box::new(Ty::Int)))]);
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
    assert_eq!(unifier.bindings, [Some(Ty::List(Box::new(Ty::Int)))]);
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
    assert_eq!(unifier.bindings, [Some(Ty::List(Box::new(Ty::Int)))]);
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
    unifier.commit(inner);
    unifier.rollback(outer);
    assert!(!unifier.has_open_transaction());
}
