use super::*;

fn open_transaction_probe_unifier() -> Unifier {
    Unifier {
        bindings: vec![Some(Ty::List(Box::new(Ty::Int))), None]
            .into_iter()
            .map(crate::check::types::unifier::Slot::Variable)
            .collect(),
        trail: vec![(0, None)],
        row_trail: Vec::new(),
        transactions: 1,
        term_heads: std::collections::HashMap::new(),
    }
}

#[test]
fn probe_preserves_an_open_transaction_on_success_mismatch_and_abnormal_exit() {
    let cases = [(Ty::Var(1), Ty::Bool, true), (Ty::Var(0), Ty::Bool, false)];

    for (left, right, expected) in cases {
        let unifier = open_transaction_probe_unifier();
        let before = snapshot(&unifier);
        let success = StopBudget::new(None);
        assert_eq!(
            unifier.probe_with(&left, &right, &Controlled(&success)),
            Ok(expected)
        );
        assert_eq!(unifier, before);
        let admissions = success.admitted.borrow().clone();
        let polls = success.polls.get();
        let usage = success.control.usage();
        assert!(!admissions.is_empty());
        assert!(polls > 0);

        for target in lifecycle_targets(admissions.len(), polls) {
            for stop in [
                InjectedStop::Error,
                InjectedStop::Cancel,
                InjectedStop::Panic,
            ] {
                let unifier = open_transaction_probe_unifier();
                let before = snapshot(&unifier);
                let budget = StopBudget::new(Some((target, stop)));
                assert_stopped(&budget, stop, || {
                    unifier.probe_with(&left, &right, &Controlled(&budget))
                });
                assert_admitted_prefix(&budget, &admissions);
                assert_eq!(unifier, before);
            }
        }

        for (work, storage) in [
            (usage.work - 1, usage.storage),
            (usage.work, usage.storage - 1),
        ] {
            let unifier = open_transaction_probe_unifier();
            let before = snapshot(&unifier);
            let budget = limited(work, storage);
            assert!(matches!(
                unifier.probe_with(&left, &right, &Controlled(&budget)),
                Err(CompilerError::BudgetExceeded { .. })
            ));
            assert_eq!(unifier, before);
        }
    }
}

#[test]
fn compatibility_terminal_preserves_nonbinding_open_state_and_caller_storage() {
    let cases = [(Ty::Int, Ty::Int, true), (Ty::Int, Ty::Bool, false)];

    for (left, right, expected) in cases {
        let success = StopBudget::new(None);
        let mut unifier = open_transaction_probe_unifier();
        let before = snapshot(&unifier);
        let storage = UnifierStorage {
            bindings: Cell::new(4),
            trail: Cell::new(4),
            row_trail: Cell::new(0),
            term_heads: Cell::new(0),
        };
        assert_eq!(
            unifier.is_compatible_in(&left, &right, &success, &storage),
            Ok(expected)
        );
        assert_eq!(unifier, before);
        assert_eq!((storage.bindings.get(), storage.trail.get()), (4, 4));
        let admissions = success.admitted.borrow().clone();
        let polls = success.polls.get();

        for target in lifecycle_targets(admissions.len(), polls) {
            for stop in [
                InjectedStop::Error,
                InjectedStop::Cancel,
                InjectedStop::Panic,
            ] {
                let budget = StopBudget::new(Some((target, stop)));
                let mut unifier = open_transaction_probe_unifier();
                let before = snapshot(&unifier);
                let storage = UnifierStorage {
                    bindings: Cell::new(4),
                    trail: Cell::new(4),
                    row_trail: Cell::new(0),
                    term_heads: Cell::new(0),
                };
                assert_stopped(&budget, stop, || {
                    unifier.is_compatible_in(&left, &right, &budget, &storage)
                });
                assert_admitted_prefix(&budget, &admissions);
                assert_eq!(unifier, before);
                assert_eq!((storage.bindings.get(), storage.trail.get()), (4, 4));
            }
        }
    }
}

#[test]
fn trail_capacity_refusal_precedes_the_binding_change() {
    for storage_limit in [543, 544] {
        let budget = limited(22, storage_limit);
        let mut unifier = Unifier::default();
        let storage = UnifierStorage::new(&unifier);
        let variable = unifier.fresh_in(&budget, &storage).unwrap();
        let checkpoint = unifier.checkpoint();
        let result = unifier.unify_in(&variable, &Ty::Int, &budget, &storage);
        if storage_limit == 543 {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert!(unifier.bindings[0].variable().is_none());
            assert!(unifier.trail.is_empty());
            assert_eq!(storage.trail.get(), 0);
        } else {
            assert_eq!(result, Ok(Ok(())));
            assert_eq!(unifier.bindings[0].variable(), Some(Ty::Int).as_ref());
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
    let budget = limited(44, 1024);
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    for (work, bytes) in [(22, 544), (44, 1024)] {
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
fn cancellation_after_trail_reservation_keeps_the_before_image_owner_unchanged() {
    struct CancelOnTrail(CompilerControl);

    impl Budget for CancelOnTrail {
        fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
            self.0.charge(usage)?;
            if self.0.usage().storage == 544 {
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

        fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
            self.0.speculation()
        }
    }

    let budget = CancelOnTrail(limited(22, 544));
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    let variable = unifier.fresh_in(&budget, &storage).unwrap();
    let checkpoint = unifier.checkpoint();
    assert_eq!(
        unifier.unify_in(&variable, &Ty::Int, &budget, &storage),
        Err(CompilerError::Cancelled)
    );
    assert!(unifier.bindings[0].variable().is_none());
    assert!(unifier.trail.is_empty());
    assert_eq!(storage.trail.get(), 4);
    assert_eq!(budget.0.stop_reason(), Some(CompilerError::Cancelled));
    let usage = budget.0.usage();
    unifier.rollback(checkpoint);
    assert_eq!(budget.0.usage(), usage);
    assert!(!unifier.has_open_transaction());
}
