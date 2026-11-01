use super::*;

#[test]
fn inferred_terms_share_actual_owners_and_preserve_expanded_size() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut unifier = Unifier::new_in(&budget).unwrap();
    let storage = UnifierStorage::new(&unifier);
    let list = Ty::List(Box::new(Ty::Int));
    let written = Ty::Tuple(vec![list.clone(), list]);
    let first = unifier.intern_in(&written, &budget, &storage).unwrap();
    let second = unifier.intern_in(&written, &budget, &storage).unwrap();
    assert_eq!(first, second);
    assert_eq!(unifier.bindings.len(), 2);
    let Ty::Var(root) = first else {
        panic!("a shared term reference")
    };
    let crate::check::types::unifier::Slot::Term {
        ty: Ty::Tuple(children),
        ..
    } = &unifier.bindings[root as usize]
    else {
        panic!("an immutable product")
    };
    assert_eq!(children, &[Ty::Var(0), Ty::Var(0)]);
    assert!(!unifier.size_exceeds_in(&second, 5, &budget).unwrap());
    assert!(unifier.size_exceeds_in(&second, 4, &budget).unwrap());
    assert_eq!(unifier.resolve_in(&second, &budget).unwrap(), written);
    let checkpoint = unifier.checkpoint();
    let additional = Ty::Map(Box::new(Ty::Str), Box::new(second.clone()));
    unifier.intern_in(&additional, &budget, &storage).unwrap();
    assert_eq!(unifier.bindings.len(), 3);
    unifier.rollback(checkpoint);
    assert_eq!(unifier.bindings.len(), 2);
    assert_eq!(unifier.term_heads.len(), 2);
    assert_eq!(
        unifier.intern_in(&written, &budget, &storage).unwrap(),
        second
    );
}

#[test]
fn canonical_term_publication_and_rollback_observe_every_stop() {
    fn operation(budget: &dyn Budget) -> Result<(), CompilerError> {
        let mut unifier = Unifier::new_in(budget)?;
        let storage = UnifierStorage::new(&unifier);
        let checkpoint = unifier.prepare_checkpoint_in(budget)?;
        let checkpoint = unifier.open_checkpoint(checkpoint);
        let shape = Ty::Tuple(vec![
            Ty::List(Box::new(Ty::Int)),
            Ty::List(Box::new(Ty::Int)),
        ]);
        let prepared = catch_unwind(AssertUnwindSafe(|| {
            let reference = unifier.intern_in(&shape, budget, &storage)?;
            assert!(!unifier.size_exceeds_in(&reference, 5, budget)?);
            let retirement = reference.retirement_work_in(budget)?;
            budget.work(retirement)?;
            budget.poll()?;
            drop(reference);
            let work = unifier.settlement_work_in(&checkpoint, true, budget)?;
            budget.work(work)?;
            budget.poll()
        }));
        unifier.rollback(checkpoint);
        assert!(unifier.bindings.is_empty());
        assert!(unifier.term_heads.is_empty());
        match prepared {
            Ok(result) => result,
            Err(payload) => std::panic::resume_unwind(payload),
        }
    }
    let measured = StopBudget::new(None);
    operation(&measured).unwrap();
    let usage = measured.control.usage();
    boundary(usage.work, usage.storage, operation, |()| {});
    for target in lifecycle_targets(measured.admissions.get(), measured.polls.get()) {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = StopBudget::new(Some((target, stop)));
            assert_stopped(&budget, stop, || operation(&budget));
        }
    }
}

#[test]
fn canonical_term_collisions_probe_and_repeated_rollback_preserve_owners() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let meter = Controlled(&budget);
    let mut unifier = Unifier::new_in(&budget).unwrap();
    let storage = UnifierStorage::new(&unifier);
    let insert = |unifier: &mut Unifier, ty: &Ty| {
        let value = ty.copy_prepaid_in(&budget).unwrap();
        unifier
            .intern_fingerprint(value, 7, &meter, &storage)
            .unwrap()
            .transfer()
    };
    let first = insert(&mut unifier, &Ty::Tuple(vec![Ty::Int]));
    let second = insert(&mut unifier, &Ty::Tuple(vec![Ty::Str]));
    assert_ne!(first, second);
    assert_eq!(insert(&mut unifier, &Ty::Tuple(vec![Ty::Int])), first);
    let expected = snapshot(&unifier);
    assert!(!unifier.probe_with(&first, &second, &meter).unwrap());
    assert_eq!(unifier, expected);
    for _ in 0..256 {
        let checkpoint = unifier.checkpoint();
        let reference = insert(&mut unifier, &Ty::Tuple(vec![Ty::Bool]));
        assert_eq!(unifier.shared_term_count(), 3);
        assert_eq!(
            unifier.resolve_in(&reference, &budget).unwrap(),
            Ty::Tuple(vec![Ty::Bool])
        );
        let work = unifier
            .settlement_work_in(&checkpoint, true, &budget)
            .unwrap();
        budget.work(work).unwrap();
        unifier.rollback(checkpoint);
        assert_eq!(unifier, expected);
        assert_eq!(storage.bindings.get(), 4);
        assert_eq!(storage.term_heads.get(), 4);
    }
}

#[test]
fn shared_terms_keep_substitution_variables_and_occurs_checks_distinct() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut unifier = Unifier::new_in(&budget).unwrap();
    let storage = UnifierStorage::new(&unifier);
    let variable = unifier.fresh_in(&budget, &storage).unwrap();
    let written = Ty::Tuple(vec![Ty::Param(0), Ty::Param(0)]);
    let instantiated = written
        .instantiate_in(std::slice::from_ref(&variable), &budget)
        .unwrap();
    let shared = unifier.intern_in(&instantiated, &budget, &storage).unwrap();
    assert_eq!(unifier.shared_term_count(), 1);
    assert!(
        unifier
            .unify_in(&variable, &shared, &budget, &storage)
            .unwrap()
            .is_err()
    );
    assert_eq!(unifier.shallow_in(&variable, &budget).unwrap(), variable);
    let checkpoint = unifier.checkpoint();
    unifier.mark_in(&shared, &budget, &storage).unwrap();
    assert_eq!(
        unifier.resolve_in(&shared, &budget).unwrap(),
        Ty::Tuple(vec![Ty::Error, Ty::Error])
    );
    unifier.rollback(checkpoint);
    assert_eq!(unifier.shallow_in(&variable, &budget).unwrap(), variable);
    assert!(
        unifier
            .unify_in(&variable, &Ty::Int, &budget, &storage)
            .unwrap()
            .is_ok()
    );
    assert_eq!(
        unifier.resolve_in(&shared, &budget).unwrap(),
        Ty::Tuple(vec![Ty::Int, Ty::Int])
    );
    let again = written.instantiate_in(&[variable], &budget).unwrap();
    assert_eq!(
        unifier.intern_in(&again, &budget, &storage).unwrap(),
        shared
    );
    assert_eq!(unifier.shared_term_count(), 1);
}
