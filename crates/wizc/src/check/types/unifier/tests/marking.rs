use crate::compiler_control::materialize::doubles::sampled_stops;
use super::*;

fn free_mark_unifier(transactional: bool) -> Unifier {
    Unifier {
        bindings: vec![None]
            .into_iter()
            .map(crate::check::types::unifier::Slot::Variable)
            .collect(),
        trail: Vec::new(),
        row_trail: Vec::new(),
        transactions: u32::from(transactional),
        term_heads: std::collections::HashMap::new(),
    }
}

fn duplicate_mark_unifier() -> (Unifier, Ty) {
    (
        Unifier {
            bindings: vec![None, None]
                .into_iter()
                .map(crate::check::types::unifier::Slot::Variable)
                .collect(),
            trail: Vec::new(),
            row_trail: Vec::new(),
            transactions: 1,
            term_heads: std::collections::HashMap::new(),
        },
        Ty::Tuple(vec![Ty::Var(1), Ty::Var(0), Ty::Var(1)]),
    )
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
fn marking_has_exact_resolved_free_and_duplicate_bills() {
    boundary(
        8,
        224,
        |budget| {
            let mut unifier = Unifier::default();
            unifier.mark_in(&Ty::Int, budget, &UnifierStorage::empty())?;
            Ok(unifier)
        },
        |unifier| assert_eq!(unifier, Unifier::default()),
    );
    boundary(
        14,
        384,
        |budget| {
            let mut unifier = free_mark_unifier(false);
            unifier.mark_in(&Ty::Var(0), budget, &UnifierStorage::empty())?;
            Ok(unifier)
        },
        |unifier| {
            assert_eq!(
                unifier.bindings,
                [Some(Ty::Error)].map(crate::check::types::unifier::Slot::Variable)
            );
            assert!(unifier.trail.is_empty());
        },
    );
    boundary(
        17,
        480,
        |budget| {
            let mut unifier = free_mark_unifier(true);
            unifier.mark_in(&Ty::Var(0), budget, &UnifierStorage::empty())?;
            Ok(unifier)
        },
        |unifier| {
            assert_eq!(
                unifier.bindings,
                [Some(Ty::Error)].map(crate::check::types::unifier::Slot::Variable)
            );
            assert_eq!(unifier.trail, [(0, None)]);
        },
    );
    boundary(
        43,
        864,
        |budget| {
            let (mut unifier, ty) = duplicate_mark_unifier();
            unifier.mark_in(&ty, budget, &UnifierStorage::empty())?;
            Ok(unifier)
        },
        |unifier| {
            assert_eq!(
                unifier.bindings,
                [Some(Ty::Error), Some(Ty::Error)]
                    .map(crate::check::types::unifier::Slot::Variable)
            );
            assert_eq!(unifier.trail, [(1, None), (0, None)]);
        },
    );
}

#[test]
fn marking_is_atomic_at_every_workspace_and_publication_boundary() {
    const ADMISSIONS: &[u64] = &[1, 1, 1, 1, 1, 1, 1, 1, 1, 3, 1, 3];
    let (mut unifier, ty) = duplicate_mark_unifier();
    let success = StopBudget::new(None);
    unifier
        .mark_in(&ty, &success, &UnifierStorage::empty())
        .unwrap();
    success.assert_admissions(ADMISSIONS);
    assert_eq!(success.polls.get(), 28);
    assert_eq!(
        success.control.usage(),
        CompilerUsage {
            work: 43,
            storage: 864,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(
        unifier.bindings,
        [Some(Ty::Error), Some(Ty::Error)].map(crate::check::types::unifier::Slot::Variable)
    );
    assert_eq!(unifier.trail, [(1, None), (0, None)]);

    for target in (1..=ADMISSIONS.len())
        .map(StopAt::Admission)
        .chain(sampled_stops(success.polls.get()).map(StopAt::Poll))
    {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let (mut unifier, ty) = duplicate_mark_unifier();
            let before = Unifier {
                bindings: unifier.bindings.clone(),
                trail: unifier.trail.clone(),
                row_trail: unifier.row_trail.clone(),
                transactions: unifier.transactions,
                term_heads: unifier.term_heads.clone(),
            };
            let budget = StopBudget::new(Some((target, stop)));
            assert_stopped(&budget, stop, || {
                unifier.mark_in(&ty, &budget, &UnifierStorage::empty())
            });
            let admitted = budget.admitted.borrow();
            assert_eq!(admitted.as_slice(), &ADMISSIONS[..admitted.len()]);
            assert_eq!(unifier, before);
        }
    }

    for (transactional, work, storage) in [
        (false, 13, 384),
        (false, 14, 383),
        (true, 42, 864),
        (true, 43, 863),
    ] {
        let (mut unifier, ty) = if transactional {
            duplicate_mark_unifier()
        } else {
            (free_mark_unifier(false), Ty::Var(0))
        };
        let before = Unifier {
            bindings: unifier.bindings.clone(),
            trail: unifier.trail.clone(),
            row_trail: unifier.row_trail.clone(),
            transactions: unifier.transactions,
            term_heads: unifier.term_heads.clone(),
        };
        let budget = limited(work, storage);
        assert!(matches!(
            unifier.mark_in(&ty, &budget, &UnifierStorage::empty()),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(unifier, before);
    }
}
