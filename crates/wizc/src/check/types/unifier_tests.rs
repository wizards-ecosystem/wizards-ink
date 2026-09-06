use super::*;
use crate::check::types::materialize::Controlled;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};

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

fn boundary<T>(
    work: u64,
    storage: u64,
    run: impl Fn(&dyn Budget) -> Result<T, CompilerError>,
    check: impl Fn(T),
) {
    for (w, s) in [(work, storage), (work + 1, storage + 1)] {
        let budget = limited(w, s);
        check(run(&budget).unwrap());
        assert_eq!(
            budget.usage(),
            CompilerUsage {
                work,
                storage,
                ..CompilerUsage::default()
            }
        );
    }
    for (w, s) in [(work - 1, storage), (work, storage - 1)] {
        let budget = limited(w, s);
        let result = run(&budget);
        assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        assert!(matches!(
            budget.stop_reason(),
            Some(CompilerError::BudgetExceeded { .. })
        ));
    }
}

#[test]
fn fresh_variables_charge_owned_bindings_and_results_before_publication() {
    boundary(
        1,
        160,
        |budget| {
            let mut unifier = Unifier::default();
            let storage = UnifierStorage::new(&unifier);
            unifier.fresh_in(budget, &storage)
        },
        |ty| assert_eq!(ty, Ty::Var(0)),
    );
    boundary(
        4,
        320,
        |budget| {
            let mut unifier = Unifier::default();
            let storage = UnifierStorage::new(&unifier);
            unifier.fresh_many_in(2, budget, &storage)
        },
        |types| assert_eq!(types, [Ty::Var(0), Ty::Var(1)]),
    );
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    assert!(unifier.fresh_in(&limited(1, 159), &storage).is_err());
    assert!(unifier.bindings.is_empty());
    assert_eq!(storage.bindings.get(), 0);
}

#[test]
fn read_primitives_have_finite_leaf_and_binding_hop_bills() {
    let unifier = Unifier::default();
    boundary(
        2,
        64,
        |b| unifier.shallow_in(&Ty::Int, b),
        |t| assert_eq!(t, Ty::Int),
    );
    boundary(
        2,
        64,
        |b| unifier.resolve_in(&Ty::Int, b),
        |t| assert_eq!(t, Ty::Int),
    );
    boundary(
        2,
        64,
        |b| unifier.known_in(&Ty::Int, b),
        |t| assert_eq!(t, Ty::Int),
    );
    boundary(
        2,
        64,
        |b| unifier.join_in(&Ty::Never, &Ty::Bool, b),
        |t| assert_eq!(t, Ty::Bool),
    );
    boundary(
        2,
        96,
        |b| unifier.size_exceeds_in(&Ty::Int, 1, b),
        |v| assert!(!v),
    );
    boundary(
        1,
        96,
        |b| unifier.size_exceeds_in(&Ty::Int, 0, b),
        |v| assert!(v),
    );
    boundary(
        2,
        96,
        |b| unifier.is_resolved_in(&Ty::Int, b),
        |v| assert!(v),
    );
    boundary(
        2,
        96,
        |b| unifier.occurs_with(0, &Ty::Int, &Controlled(b)),
        |v| assert!(!v),
    );

    let mut bound = Unifier::default();
    let variable = bound.fresh();
    bound.unify(&variable, &Ty::Int).unwrap();
    boundary(
        3,
        64,
        |b| bound.shallow_in(&variable, b),
        |t| assert_eq!(t, Ty::Int),
    );
}

#[test]
fn semantic_mismatch_and_probe_results_stay_inside_the_control_result() {
    boundary(
        6,
        128,
        |budget| {
            let mut unifier = Unifier::default();
            let storage = UnifierStorage::new(&unifier);
            unifier.unify_in(&Ty::Int, &Ty::Int, budget, &storage)
        },
        |result| assert_eq!(result, Ok(())),
    );
    boundary(
        11,
        352,
        |budget| {
            let mut unifier = Unifier::default();
            let storage = UnifierStorage::new(&unifier);
            unifier.unify_in(&Ty::Int, &Ty::Bool, budget, &storage)
        },
        |result| assert_eq!(result, Err((Ty::Int, Ty::Bool))),
    );
    boundary(
        6,
        192,
        |b| Unifier::default().probe_with(&Ty::Int, &Ty::Int, &Controlled(b)),
        |v| assert!(v),
    );
    boundary(
        11,
        416,
        |b| Unifier::default().probe_with(&Ty::Int, &Ty::Bool, &Controlled(b)),
        |v| assert!(!v),
    );
}

#[test]
fn trail_capacity_refusal_precedes_the_binding_change() {
    for storage_limit in [479, 480] {
        let budget = limited(10, storage_limit);
        let mut unifier = Unifier::default();
        let storage = UnifierStorage::new(&unifier);
        let variable = unifier.fresh_in(&budget, &storage).unwrap();
        let checkpoint = unifier.checkpoint();
        let result = unifier.unify_in(&variable, &Ty::Int, &budget, &storage);
        if storage_limit == 479 {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert!(unifier.bindings[0].is_none());
            assert!(unifier.trail.is_empty());
            assert_eq!(storage.trail.get(), 0);
        } else {
            assert_eq!(result, Ok(Ok(())));
            assert_eq!(unifier.bindings[0], Some(Ty::Int));
            assert_eq!(unifier.trail.len(), 1);
            assert_eq!(storage.trail.get(), 4);
        }
        let usage = budget.usage();
        unifier.rollback(checkpoint);
        assert_eq!(budget.usage(), usage);
        assert!(!unifier.has_open_transaction());
    }
}

#[test]
fn rollback_retains_logical_capacities_without_refunding_usage() {
    let budget = limited(20, 896);
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    for (work, bytes) in [(10, 480), (20, 896)] {
        let checkpoint = unifier.checkpoint();
        let variable = unifier.fresh_in(&budget, &storage).unwrap();
        assert_eq!(variable, Ty::Var(0));
        assert_eq!(
            unifier.unify_in(&variable, &Ty::Int, &budget, &storage),
            Ok(Ok(()))
        );
        let before = budget.usage();
        assert_eq!(before.work, work);
        assert_eq!(before.storage, bytes);
        unifier.rollback(checkpoint);
        assert!(unifier.bindings.is_empty());
        assert!(unifier.trail.is_empty());
        assert_eq!((storage.bindings.get(), storage.trail.get()), (4, 4));
        assert_eq!(budget.usage(), before);
    }
}

#[test]
fn controlled_unification_preserves_left_to_right_parent_mismatch_and_probe_isolation() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    let first = unifier.fresh_in(&budget, &storage).unwrap();
    let later = unifier.fresh_in(&budget, &storage).unwrap();
    let left = Ty::Fn(
        vec![first.clone(), Ty::Int, later.clone()],
        Box::new(Ty::Bool),
    );
    let right = Ty::Fn(vec![Ty::Str, Ty::Bool, Ty::Float], Box::new(Ty::Str));
    let checkpoint = unifier.checkpoint();
    assert_eq!(
        unifier.unify_in(&left, &right, &budget, &storage),
        Ok(Err((left, right)))
    );
    assert_eq!(unifier.known_in(&first, &budget), Ok(Ty::Str));
    assert_eq!(unifier.is_resolved_in(&later, &budget), Ok(false));
    assert_eq!(
        unifier.probe_with(&later, &Ty::Float, &Controlled(&budget)),
        Ok(true)
    );
    assert_eq!(unifier.is_resolved_in(&later, &budget), Ok(false));
    assert_eq!(unifier.trail.len(), 1);
    unifier.rollback(checkpoint);
    assert_eq!(unifier.known_in(&first, &budget), Ok(first));
}

#[test]
fn marking_counts_shared_occurrences_and_only_changes_a_free_variable_once() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    let variable = unifier.fresh_in(&budget, &storage).unwrap();
    let shared = unifier.fresh_in(&budget, &storage).unwrap();
    let binding = Ty::List(Box::new(variable.clone()));
    assert_eq!(
        unifier.unify_in(&shared, &binding, &budget, &storage),
        Ok(Ok(()))
    );
    let ty = Ty::Tuple(vec![shared.clone(), shared]);
    assert_eq!(unifier.size_exceeds_in(&ty, 4, &budget), Ok(true));
    assert_eq!(unifier.size_exceeds_in(&ty, 5, &budget), Ok(false));
    assert_eq!(unifier.resolve_in(&variable, &budget), Ok(Ty::Error));
    let checkpoint = unifier.checkpoint();
    unifier.mark_in(&ty, &budget, &storage).unwrap();
    assert_eq!(unifier.trail.len(), 1);
    assert_eq!(unifier.known_in(&variable, &budget), Ok(Ty::Error));
    assert_eq!(unifier.is_resolved_in(&ty, &budget), Ok(true));
    unifier.rollback(checkpoint);
    assert_eq!(unifier.known_in(&variable, &budget), Ok(variable));
}

#[test]
fn cancellation_is_never_reported_as_incompatible_types() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    budget.cancel_handle().cancel();
    assert_eq!(
        unifier.fresh_in(&budget, &storage),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        unifier.shallow_in(&Ty::Int, &budget),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        unifier.resolve_in(&Ty::Int, &budget),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        unifier.known_in(&Ty::Int, &budget),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        unifier.size_exceeds_in(&Ty::Int, 0, &budget),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        unifier.is_resolved_in(&Ty::Int, &budget),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        unifier.occurs_with(0, &Ty::Int, &Controlled(&budget)),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        unifier.mark_in(&Ty::Int, &budget, &storage),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        unifier.unify_in(&Ty::Int, &Ty::Bool, &budget, &storage),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        unifier.probe_with(&Ty::Int, &Ty::Bool, &Controlled(&budget)),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        unifier.join_in(&Ty::Never, &Ty::Bool, &budget),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(budget.usage(), CompilerUsage::default());
    assert!(unifier.bindings.is_empty());
}

#[test]
fn cancellation_after_trail_reservation_keeps_the_before_image_owner_unchanged() {
    struct CancelOnTrail(CompilerControl);

    impl Budget for CancelOnTrail {
        fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
            self.0.charge(usage)?;
            if self.0.usage().storage == 480 {
                self.0.cancel_handle().cancel();
            }
            Ok(())
        }

        fn poll(&self) -> Result<(), CompilerError> {
            self.0.poll()
        }

        fn stop_error(&self, error: CompilerError) -> CompilerError {
            self.0.stop_error(error)
        }

        fn overflow_error(&self) -> CompilerError {
            self.0.overflow_error()
        }
    }

    let budget = CancelOnTrail(limited(10, 480));
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    let variable = unifier.fresh_in(&budget, &storage).unwrap();
    let checkpoint = unifier.checkpoint();
    assert_eq!(
        unifier.unify_in(&variable, &Ty::Int, &budget, &storage),
        Err(CompilerError::Cancelled)
    );
    assert!(unifier.bindings[0].is_none());
    assert!(unifier.trail.is_empty());
    assert_eq!(storage.trail.get(), 4);
    assert_eq!(budget.0.stop_reason(), Some(CompilerError::Cancelled));
    let usage = budget.0.usage();
    unifier.rollback(checkpoint);
    assert_eq!(budget.0.usage(), usage);
    assert!(!unifier.has_open_transaction());
}
