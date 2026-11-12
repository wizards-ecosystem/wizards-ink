use super::*;
use crate::compiler_control::materialize::doubles::sampled_stops;

#[test]
fn unifier_retirement_uses_the_exact_root_binding_and_trail_formula() {
    for (unifier, expected) in [
        (Unifier::default(), 4),
        (
            Unifier {
                bindings: vec![None]
                    .into_iter()
                    .map(crate::check::types::unifier::Slot::Variable)
                    .collect(),
                trail: Vec::new(),
                row_trail: Vec::new(),
                transactions: 0,
                term_heads: std::collections::HashMap::new(),
            },
            5,
        ),
        (
            Unifier {
                bindings: vec![Some(Ty::Int)]
                    .into_iter()
                    .map(crate::check::types::unifier::Slot::Variable)
                    .collect(),
                trail: Vec::new(),
                row_trail: Vec::new(),
                transactions: 0,
                term_heads: std::collections::HashMap::new(),
            },
            6,
        ),
        (
            Unifier {
                bindings: vec![Some(Ty::List(Box::new(Ty::Int)))]
                    .into_iter()
                    .map(crate::check::types::unifier::Slot::Variable)
                    .collect(),
                trail: vec![(0, None)],
                row_trail: Vec::new(),
                transactions: 1,
                term_heads: std::collections::HashMap::new(),
            },
            11,
        ),
    ] {
        assert_eq!(ordinary(unifier.retirement_work_with(&Ordinary)), expected);
    }

    let populated = || Unifier {
        bindings: vec![Some(Ty::Bool)]
            .into_iter()
            .map(crate::check::types::unifier::Slot::Variable)
            .collect(),
        trail: vec![(0, Some(Ty::Int))],
        row_trail: Vec::new(),
        transactions: 1,
        term_heads: std::collections::HashMap::new(),
    };
    for work in [10, 11] {
        let budget = limited(work, 0);
        assert_eq!(populated().retirement_work_in(&budget), Ok(10));
        assert_eq!(
            budget.usage(),
            CompilerUsage {
                work: 10,
                ..CompilerUsage::default()
            }
        );
    }
    let refused = limited(9, 0);
    assert!(matches!(
        populated().retirement_work_in(&refused),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert!(matches!(
        refused.stop_reason(),
        Some(CompilerError::BudgetExceeded { .. })
    ));
    let cancelled = CompilerControl::new(CompilerProfile::default());
    cancelled.cancel_handle().cancel();
    assert_eq!(
        populated().retirement_work_in(&cancelled),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());

    let success = StopBudget::new(None);
    assert_eq!(populated().retirement_work_in(&success), Ok(10));
    success.assert_admissions(&[]);
    let final_poll = success.polls.get();

    for target in 1..=final_poll {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = StopBudget::new(Some((StopAt::Poll(target), stop)));
            let unifier = populated();
            assert_stopped(&budget, stop, || unifier.retirement_work_in(&budget));
            assert_eq!(
                unifier.bindings,
                [Some(Ty::Bool)].map(crate::check::types::unifier::Slot::Variable)
            );
            assert_eq!(unifier.trail, [(0, Some(Ty::Int))]);
        }
    }
}

#[test]
fn unifier_composite_retirement_has_exact_workspace_boundaries() {
    let populated = || Unifier {
        bindings: vec![Some(Ty::Tuple(Vec::new()))]
            .into_iter()
            .map(crate::check::types::unifier::Slot::Variable)
            .collect(),
        trail: vec![(0, Some(Ty::Tuple(Vec::new())))],
        row_trail: Vec::new(),
        transactions: 1,
        term_heads: std::collections::HashMap::new(),
    };
    boundary(
        16,
        320,
        |budget| populated().retirement_work_in(budget),
        |work| assert_eq!(work, 12),
    );

    let success = StopBudget::new(None);
    assert_eq!(populated().retirement_work_in(&success), Ok(12));
    success.assert_admissions(&[1, 1, 1, 1]);
    let final_poll = success.polls.get();

    for target in 1..=4 {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = StopBudget::new(Some((StopAt::Admission(target), stop)));
            let unifier = populated();
            assert_stopped(&budget, stop, || unifier.retirement_work_in(&budget));
            assert_eq!(
                unifier.bindings,
                [Some(Ty::Tuple(Vec::new()))].map(crate::check::types::unifier::Slot::Variable)
            );
            assert_eq!(unifier.trail, [(0, Some(Ty::Tuple(Vec::new())))]);
        }
    }

    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = StopBudget::new(Some((StopAt::Poll(final_poll), stop)));
        let unifier = populated();
        assert_stopped(&budget, stop, || unifier.retirement_work_in(&budget));
        assert_eq!(
            unifier.bindings,
            [Some(Ty::Tuple(Vec::new()))].map(crate::check::types::unifier::Slot::Variable)
        );
        assert_eq!(unifier.trail, [(0, Some(Ty::Tuple(Vec::new())))]);
    }
}

#[test]
fn nontransactional_set_retires_only_the_displaced_child_before_mutation() {
    for work in 0..=4 {
        let budget = limited(work, 0);
        let mut unifier = unifier_bound_to(Ty::Int);
        let result = unifier.set_with(
            0,
            Some(Ty::Bool),
            &Controlled(&budget),
            &UnifierStorage::empty(),
        );
        if work >= 3 {
            assert_eq!(result, Ok(()));
            assert_eq!(
                budget.usage(),
                CompilerUsage {
                    work: 3,
                    ..CompilerUsage::default()
                }
            );
            assert_eq!(
                unifier.bindings,
                [Some(Ty::Bool)].map(crate::check::types::unifier::Slot::Variable)
            );
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert!(matches!(
                budget.stop_reason(),
                Some(CompilerError::BudgetExceeded { .. })
            ));
            assert_eq!(
                unifier.bindings,
                [Some(Ty::Int)].map(crate::check::types::unifier::Slot::Variable)
            );
        }
        assert!(unifier.trail.is_empty());
    }
    let success = StopBudget::new(None);
    let mut unifier = unifier_bound_to(Ty::Int);
    unifier
        .set_with(
            0,
            Some(Ty::Bool),
            &Controlled(&success),
            &UnifierStorage::empty(),
        )
        .unwrap();
    success.assert_admissions(&[]);
    assert_eq!(success.polls.get(), 2);
    for target in sampled_stops(success.polls.get()) {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = StopBudget::new(Some((StopAt::Poll(target), stop)));
            let mut unifier = unifier_bound_to(Ty::Int);
            assert_stopped(&budget, stop, || {
                unifier.set_with(
                    0,
                    Some(Ty::Bool),
                    &Controlled(&budget),
                    &UnifierStorage::empty(),
                )
            });
            assert_eq!(
                unifier.bindings,
                [Some(Ty::Int)].map(crate::check::types::unifier::Slot::Variable)
            );
            assert!(unifier.trail.is_empty());
        }
    }
    let cancelled = CompilerControl::new(CompilerProfile::default());
    cancelled.cancel_handle().cancel();
    let mut unifier = unifier_bound_to(Ty::Int);
    assert_eq!(
        unifier.set_with(
            0,
            Some(Ty::Bool),
            &Controlled(&cancelled),
            &UnifierStorage::empty()
        ),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());
    assert!(unifier.trail.is_empty());
    assert_eq!(
        unifier.bindings,
        [Some(Ty::Int)].map(crate::check::types::unifier::Slot::Variable)
    );
}

#[test]
fn nontransactional_composite_set_preserves_actual_workspace_before_mutation() {
    boundary(
        7,
        160,
        |budget| {
            let mut unifier = unifier_bound_to(Ty::Tuple(Vec::new()));
            let storage = UnifierStorage::empty();
            unifier.set_with(0, Some(Ty::Bool), &Controlled(budget), &storage)?;
            Ok(unifier)
        },
        |unifier| {
            assert_eq!(
                unifier.bindings,
                [Some(Ty::Bool)].map(crate::check::types::unifier::Slot::Variable)
            );
            assert!(unifier.trail.is_empty());
        },
    );

    let success = StopBudget::new(None);
    let mut unifier = unifier_bound_to(Ty::Tuple(Vec::new()));
    unifier
        .set_with(
            0,
            Some(Ty::Bool),
            &Controlled(&success),
            &UnifierStorage::empty(),
        )
        .unwrap();
    success.assert_admissions(&[1, 1]);
    let final_poll = success.polls.get();
    assert_eq!(final_poll, 8);

    for target in 1..=2 {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = StopBudget::new(Some((StopAt::Admission(target), stop)));
            let mut unifier = unifier_bound_to(Ty::Tuple(Vec::new()));
            assert_stopped(&budget, stop, || {
                unifier.set_with(
                    0,
                    Some(Ty::Bool),
                    &Controlled(&budget),
                    &UnifierStorage::empty(),
                )
            });
            assert_eq!(
                unifier.bindings,
                [Some(Ty::Tuple(Vec::new()))].map(crate::check::types::unifier::Slot::Variable)
            );
            assert!(unifier.trail.is_empty());
        }
    }

    for target in 1..=final_poll {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = StopBudget::new(Some((StopAt::Poll(target), stop)));
            let mut unifier = unifier_bound_to(Ty::Tuple(Vec::new()));
            assert_stopped(&budget, stop, || {
                unifier.set_with(
                    0,
                    Some(Ty::Bool),
                    &Controlled(&budget),
                    &UnifierStorage::empty(),
                )
            });
            assert_eq!(
                unifier.bindings,
                [Some(Ty::Tuple(Vec::new()))].map(crate::check::types::unifier::Slot::Variable)
            );
            assert!(unifier.trail.is_empty());
        }
    }
}

#[test]
fn transactional_set_admits_the_trail_base_and_transfers_the_old_child() {
    boundary(
        4,
        96,
        |budget| {
            let mut unifier = unifier_bound_to(Ty::Int);
            unifier.transactions = 1;
            let storage = UnifierStorage::empty();
            unifier.set_with(0, Some(Ty::Bool), &Controlled(budget), &storage)?;
            Ok(unifier)
        },
        |unifier| {
            assert_eq!(
                unifier.bindings,
                [Some(Ty::Bool)].map(crate::check::types::unifier::Slot::Variable)
            );
            assert_eq!(unifier.trail, [(0, Some(Ty::Int))]);
        },
    );

    let success = StopBudget::new(None);
    let mut unifier = unifier_bound_to(Ty::Int);
    unifier.transactions = 1;
    let storage = UnifierStorage::empty();
    unifier
        .set_with(0, Some(Ty::Bool), &Controlled(&success), &storage)
        .unwrap();
    success.assert_admissions(&[3]);
    let final_poll = success.polls.get();

    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = StopBudget::new(Some((StopAt::Admission(1), stop)));
        let mut unifier = unifier_bound_to(Ty::Int);
        unifier.transactions = 1;
        let storage = UnifierStorage::empty();
        assert_stopped(&budget, stop, || {
            unifier.set_with(0, Some(Ty::Bool), &Controlled(&budget), &storage)
        });
        assert_eq!(
            unifier.bindings,
            [Some(Ty::Int)].map(crate::check::types::unifier::Slot::Variable)
        );
        assert!(unifier.trail.is_empty());
        assert_eq!(storage.trail.get(), 4);

        let budget = StopBudget::new(Some((StopAt::Poll(final_poll), stop)));
        let mut unifier = unifier_bound_to(Ty::Int);
        unifier.transactions = 1;
        let storage = UnifierStorage::empty();
        assert_stopped(&budget, stop, || {
            unifier.set_with(0, Some(Ty::Bool), &Controlled(&budget), &storage)
        });
        assert_eq!(
            unifier.bindings,
            [Some(Ty::Int)].map(crate::check::types::unifier::Slot::Variable)
        );
        assert!(unifier.trail.is_empty());
        assert_eq!(storage.trail.get(), 4);
    }

    let mut unifier = Unifier {
        bindings: vec![None]
            .into_iter()
            .map(crate::check::types::unifier::Slot::Variable)
            .collect(),
        trail: Vec::new(),
        row_trail: Vec::new(),
        transactions: 1,
        term_heads: std::collections::HashMap::new(),
    };
    let storage = UnifierStorage::empty();
    unifier
        .set_with(0, Some(Ty::Bool), &Ordinary, &storage)
        .unwrap();
    assert_eq!(
        unifier.bindings,
        [Some(Ty::Bool)].map(crate::check::types::unifier::Slot::Variable)
    );
    assert_eq!(unifier.trail, [(0, None)]);
}
