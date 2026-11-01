use super::*;

fn free_probe_unifier() -> Unifier {
    Unifier {
        bindings: vec![None]
            .into_iter()
            .map(crate::check::types::unifier::Slot::Variable)
            .collect(),
        trail: Vec::new(),
        row_trail: Vec::new(),
        transactions: 0,
        term_heads: std::collections::HashMap::new(),
    }
}

fn live_sibling_mismatch_types() -> (Ty, Ty) {
    (
        Ty::Tuple(vec![Ty::Int, Ty::List(Box::new(Ty::Str))]),
        Ty::Tuple(vec![Ty::Bool, Ty::List(Box::new(Ty::Bool))]),
    )
}

#[test]
fn semantic_mismatch_and_probe_results_stay_inside_the_control_result() {
    const PUBLIC_MATCH_ADMISSIONS: &[u64] = &[1, 1];
    const PUBLIC_MISMATCH_ADMISSIONS: &[u64] = &[1; 7];
    const PROBE_MATCH_ADMISSIONS: &[u64] = &[4, 1, 1];
    const PROBE_MISMATCH_ADMISSIONS: &[u64] = &[4, 1, 1, 1, 1, 1, 1, 1];

    boundary(
        10,
        128,
        |budget| {
            let mut unifier = Unifier::default();
            let storage = UnifierStorage::new(&unifier);
            unifier.unify_in(&Ty::Int, &Ty::Int, budget, &storage)
        },
        |result| assert_eq!(result, Ok(())),
    );
    boundary(
        24,
        480,
        |budget| {
            let mut unifier = Unifier::default();
            let storage = UnifierStorage::new(&unifier);
            unifier.unify_in(&Ty::Int, &Ty::Bool, budget, &storage)
        },
        |result| assert_eq!(result, Err((Ty::Int, Ty::Bool))),
    );
    boundary(
        23,
        192,
        |budget| Unifier::default().probe_with(&Ty::Int, &Ty::Int, &Controlled(budget)),
        |value| assert!(value),
    );
    boundary(
        42,
        544,
        |budget| Unifier::default().probe_with(&Ty::Int, &Ty::Bool, &Controlled(budget)),
        |value| assert!(!value),
    );

    let success = StopBudget::new(None);
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    assert_eq!(
        unifier.unify_in(&Ty::Int, &Ty::Int, &success, &storage),
        Ok(Ok(()))
    );
    success.assert_admissions(PUBLIC_MATCH_ADMISSIONS);
    assert_eq!(success.polls.get(), 6);
    assert_eq!(
        success.control.usage(),
        CompilerUsage {
            work: 10,
            storage: 128,
            ..CompilerUsage::default()
        }
    );

    let success = StopBudget::new(None);
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    assert_eq!(
        unifier.unify_in(&Ty::Int, &Ty::Bool, &success, &storage),
        Ok(Err((Ty::Int, Ty::Bool)))
    );
    success.assert_admissions(PUBLIC_MISMATCH_ADMISSIONS);
    assert_eq!(success.polls.get(), 19);
    assert_eq!(
        success.control.usage(),
        CompilerUsage {
            work: 24,
            storage: 480,
            ..CompilerUsage::default()
        }
    );

    let success = StopBudget::new(None);
    assert_eq!(
        Unifier::default().probe_with(&Ty::Int, &Ty::Int, &Controlled(&success)),
        Ok(true)
    );
    success.assert_admissions(PROBE_MATCH_ADMISSIONS);
    assert_eq!(success.polls.get(), 11);
    assert_eq!(
        success.control.usage(),
        CompilerUsage {
            work: 23,
            storage: 192,
            ..CompilerUsage::default()
        }
    );

    let success = StopBudget::new(None);
    assert_eq!(
        Unifier::default().probe_with(&Ty::Int, &Ty::Bool, &Controlled(&success)),
        Ok(false)
    );
    success.assert_admissions(PROBE_MISMATCH_ADMISSIONS);
    assert_eq!(success.polls.get(), 27);
    assert_eq!(
        success.control.usage(),
        CompilerUsage {
            work: 42,
            storage: 544,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn scalar_mismatch_probe_cleans_up_at_every_admission_and_poll() {
    const ADMISSIONS: &[u64] = &[4, 1, 1, 1, 1, 1, 1, 1];
    const POLLS: usize = 27;

    for target in lifecycle_targets(ADMISSIONS.len(), POLLS) {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let unifier = Unifier::default();
            let before = snapshot(&unifier);
            let budget = StopBudget::new(Some((target, stop)));
            assert_stopped(&budget, stop, || {
                unifier.probe_with(&Ty::Int, &Ty::Bool, &Controlled(&budget))
            });
            assert_admitted_prefix(&budget, ADMISSIONS);
            assert_eq!(unifier, before);
        }
    }
}

#[test]
fn probes_copy_bound_and_free_bindings_with_exact_bills() {
    const BOUND_ADMISSIONS: &[u64] = &[4, 1, 1, 1, 1];
    const FREE_ADMISSIONS: &[u64] = &[4, 1, 1, 1, 1, 1];

    boundary(
        32,
        352,
        |budget| unifier_bound_to(Ty::Int).probe_with(&Ty::Var(0), &Ty::Int, &Controlled(budget)),
        |compatible| assert!(compatible),
    );
    boundary(
        35,
        448,
        |budget| free_probe_unifier().probe_with(&Ty::Var(0), &Ty::Int, &Controlled(budget)),
        |compatible| assert!(compatible),
    );

    let success = StopBudget::new(None);
    let bound = unifier_bound_to(Ty::Int);
    let before = snapshot(&bound);
    assert_eq!(
        bound.probe_with(&Ty::Var(0), &Ty::Int, &Controlled(&success)),
        Ok(true)
    );
    success.assert_admissions(BOUND_ADMISSIONS);
    assert_eq!(success.polls.get(), 16);
    assert_eq!(bound, before);

    let success = StopBudget::new(None);
    let free = free_probe_unifier();
    let before = snapshot(&free);
    assert_eq!(
        free.probe_with(&Ty::Var(0), &Ty::Int, &Controlled(&success)),
        Ok(true)
    );
    success.assert_admissions(FREE_ADMISSIONS);
    assert_eq!(success.polls.get(), 21);
    assert_eq!(free, before);

    for target in lifecycle_targets(FREE_ADMISSIONS.len(), 21) {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let unifier = free_probe_unifier();
            let before = snapshot(&unifier);
            let budget = StopBudget::new(Some((target, stop)));
            assert_stopped(&budget, stop, || {
                unifier.probe_with(&Ty::Var(0), &Ty::Int, &Controlled(&budget))
            });
            assert_admitted_prefix(&budget, FREE_ADMISSIONS);
            assert_eq!(unifier, before);
        }
    }
}

#[test]
fn nested_mismatch_retires_the_unvisited_composite_sibling_at_every_boundary() {
    let (left, right) = live_sibling_mismatch_types();
    let success = StopBudget::new(None);
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    assert_eq!(
        unifier.unify_in(&left, &right, &success, &storage),
        Ok(Err((left, right)))
    );
    let admissions = success.admitted.borrow().clone();
    let polls = success.polls.get();
    assert!(!admissions.is_empty());
    assert!(polls > admissions.len());
    assert_eq!(unifier, Unifier::default());
    assert_eq!((storage.bindings.get(), storage.trail.get()), (0, 0));

    for target in lifecycle_targets(admissions.len(), polls) {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let (left, right) = live_sibling_mismatch_types();
            let mut unifier = Unifier::default();
            let before = snapshot(&unifier);
            let storage = UnifierStorage::new(&unifier);
            let budget = StopBudget::new(Some((target, stop)));
            assert_stopped(&budget, stop, || {
                unifier.unify_in(&left, &right, &budget, &storage)
            });
            assert_admitted_prefix(&budget, &admissions);
            assert_eq!(unifier, before);
            assert_eq!((storage.bindings.get(), storage.trail.get()), (0, 0));
        }
    }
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
