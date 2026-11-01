use super::*;

fn representative_compatible_structures() -> [(Ty, Ty); 2] {
    [
        (
            Ty::Map(Box::new(Ty::Int), Box::new(Ty::Bool)),
            Ty::Map(Box::new(Ty::Int), Box::new(Ty::Bool)),
        ),
        (
            Ty::Fn(
                vec![Ty::Int, Ty::List(Box::new(Ty::Str))],
                Box::new(Ty::Map(Box::new(Ty::Str), Box::new(Ty::Bool))),
                crate::check::types::Row::free(),
            ),
            Ty::Fn(
                vec![Ty::Int, Ty::List(Box::new(Ty::Str))],
                Box::new(Ty::Map(Box::new(Ty::Str), Box::new(Ty::Bool))),
                crate::check::types::Row::free(),
            ),
        ),
    ]
}

fn nested_bound_mismatch_unifier() -> Unifier {
    Unifier {
        bindings: vec![Some(Ty::Int)]
            .into_iter()
            .map(crate::check::types::unifier::Slot::Variable)
            .collect(),
        trail: Vec::new(),
        row_trail: Vec::new(),
        transactions: 0,
        term_heads: std::collections::HashMap::new(),
    }
}

fn occurs_mismatch_unifier() -> Unifier {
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

#[test]
fn compatible_structural_unification_extracts_every_owned_container_form() {
    let cases = [
        ("tuple", Ty::Tuple(vec![Ty::Int, Ty::Str])),
        ("list", Ty::List(Box::new(Ty::Int))),
        ("map", Ty::Map(Box::new(Ty::Int), Box::new(Ty::Bool))),
        ("set", Ty::Set(Box::new(Ty::Int))),
        ("deque", Ty::Deque(Box::new(Ty::Int))),
        ("heap", Ty::Heap(Box::new(Ty::Int))),
        (
            "function",
            Ty::Fn(
                vec![Ty::Int, Ty::Bool],
                Box::new(Ty::Str),
                crate::check::types::Row::free(),
            ),
        ),
        ("task", Ty::Task(Box::new(Ty::Int))),
        ("channel", Ty::Chan(Box::new(Ty::Int))),
        ("struct", Ty::Struct(StructId(7), vec![Ty::Int, Ty::Bool])),
        ("enum", Ty::Enum(EnumId(9), vec![Ty::Str])),
    ];

    for (name, left) in cases {
        let right = left.clone();
        let success = StopBudget::new(None);
        let mut unifier = Unifier::default();
        let storage = UnifierStorage::new(&unifier);
        assert_eq!(
            unifier.unify_in(&left, &right, &success, &storage),
            Ok(Ok(())),
            "{name}"
        );
        assert!(!success.admitted.borrow().is_empty(), "{name}");
        assert!(success.polls.get() > 0, "{name}");
        assert_eq!(unifier, Unifier::default(), "{name}");
        assert_eq!(
            (storage.bindings.get(), storage.trail.get()),
            (0, 0),
            "{name}"
        );
    }
}

#[test]
fn map_compatibility_and_early_tuple_mismatch_have_pinned_structural_bills() {
    const MAP_ADMISSIONS: &[u64] = &[1; 52];
    const TUPLE_ADMISSIONS: &[u64] = &[1; 41];

    let map = || Ty::Map(Box::new(Ty::Int), Box::new(Ty::Bool));
    boundary(
        157,
        3232,
        |budget| {
            let mut unifier = Unifier::default();
            let storage = UnifierStorage::new(&unifier);
            unifier.unify_in(&map(), &map(), budget, &storage)
        },
        |result| assert_eq!(result, Ok(())),
    );

    let success = StopBudget::new(None);
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    assert_eq!(
        unifier.unify_in(&map(), &map(), &success, &storage),
        Ok(Ok(()))
    );
    success.assert_admissions(MAP_ADMISSIONS);
    assert_eq!(success.polls.get(), 171);
    assert_eq!(
        success.control.usage(),
        CompilerUsage {
            work: 157,
            storage: 3232,
            ..CompilerUsage::default()
        }
    );

    let tuple_left = || Ty::Tuple(vec![Ty::Int, Ty::Int]);
    let tuple_right = || Ty::Tuple(vec![Ty::Bool, Ty::Int]);
    boundary(
        127,
        2784,
        |budget| {
            let mut unifier = Unifier::default();
            let storage = UnifierStorage::new(&unifier);
            unifier.unify_in(&tuple_left(), &tuple_right(), budget, &storage)
        },
        |result| assert_eq!(result, Err((tuple_left(), tuple_right()))),
    );

    let success = StopBudget::new(None);
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    assert_eq!(
        unifier.unify_in(&tuple_left(), &tuple_right(), &success, &storage),
        Ok(Err((tuple_left(), tuple_right())))
    );
    success.assert_admissions(TUPLE_ADMISSIONS);
    assert_eq!(success.polls.get(), 133);
    assert_eq!(
        success.control.usage(),
        CompilerUsage {
            work: 127,
            storage: 2784,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn compatible_map_and_function_extraction_clean_up_at_every_boundary() {
    for (left, right) in representative_compatible_structures() {
        let success = StopBudget::new(None);
        let mut unifier = Unifier::default();
        let storage = UnifierStorage::new(&unifier);
        assert_eq!(
            unifier.unify_in(&left, &right, &success, &storage),
            Ok(Ok(()))
        );
        let admissions = success.admitted.borrow().clone();
        let polls = success.polls.get();
        assert_eq!(unifier, Unifier::default());
        assert_eq!((storage.bindings.get(), storage.trail.get()), (0, 0));

        for target in lifecycle_targets(admissions.len(), polls) {
            for stop in [
                InjectedStop::Error,
                InjectedStop::Cancel,
                InjectedStop::Panic,
            ] {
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
}

#[test]
fn structural_unification_resolves_owned_variables_without_overwriting_the_source_binding() {
    let left = Ty::Tuple(vec![Ty::Var(0)]);
    let right = Ty::Tuple(vec![Ty::Bool]);
    let success = StopBudget::new(None);
    let mut unifier = nested_bound_mismatch_unifier();
    let before = snapshot(&unifier);
    assert_eq!(
        unifier.unify_in(&left, &right, &success, &UnifierStorage::empty(),),
        Ok(Err((left, right)))
    );
    assert_eq!(unifier, before);
    let admissions = success.admitted.borrow().clone();
    let polls = success.polls.get();

    for target in lifecycle_targets(admissions.len(), polls) {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let left = Ty::Tuple(vec![Ty::Var(0)]);
            let right = Ty::Tuple(vec![Ty::Bool]);
            let mut unifier = nested_bound_mismatch_unifier();
            let before = snapshot(&unifier);
            let budget = StopBudget::new(Some((target, stop)));
            assert_stopped(&budget, stop, || {
                unifier.unify_in(&left, &right, &budget, &UnifierStorage::empty())
            });
            assert_admitted_prefix(&budget, &admissions);
            assert_eq!(unifier, before);
        }
    }
}

#[test]
fn occurs_mismatch_preserves_the_original_owned_pair_and_free_source() {
    const ADMISSIONS: &[u64] = &[1; 12];
    let cyclic = || Ty::List(Box::new(Ty::Var(0)));

    boundary(
        35,
        808,
        |budget| {
            let mut unifier = occurs_mismatch_unifier();
            let result =
                unifier.unify_in(&Ty::Var(0), &cyclic(), budget, &UnifierStorage::empty())?;
            Ok((result, unifier))
        },
        |(result, unifier)| {
            assert_eq!(result, Err((Ty::Var(0), cyclic())));
            assert_eq!(unifier, occurs_mismatch_unifier());
        },
    );

    let success = StopBudget::new(None);
    let mut unifier = occurs_mismatch_unifier();
    assert_eq!(
        unifier.unify_in(&Ty::Var(0), &cyclic(), &success, &UnifierStorage::empty(),),
        Ok(Err((Ty::Var(0), cyclic())))
    );
    success.assert_admissions(ADMISSIONS);
    assert_eq!(success.polls.get(), 36);
    assert_eq!(unifier, occurs_mismatch_unifier());

    let success = StopBudget::new(None);
    let mut unifier = occurs_mismatch_unifier();
    assert_eq!(
        unifier.unify_in(&cyclic(), &Ty::Var(0), &success, &UnifierStorage::empty(),),
        Ok(Err((cyclic(), Ty::Var(0))))
    );
    success.assert_admissions(ADMISSIONS);
    assert_eq!(success.polls.get(), 36);
    assert_eq!(unifier, occurs_mismatch_unifier());

    for target in lifecycle_targets(ADMISSIONS.len(), 36) {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let mut unifier = occurs_mismatch_unifier();
            let before = snapshot(&unifier);
            let budget = StopBudget::new(Some((target, stop)));
            assert_stopped(&budget, stop, || {
                unifier.unify_in(&Ty::Var(0), &cyclic(), &budget, &UnifierStorage::empty())
            });
            assert_admitted_prefix(&budget, ADMISSIONS);
            assert_eq!(unifier, before);
        }
    }

    let unifier = occurs_mismatch_unifier();
    let before = snapshot(&unifier);
    let budget = CompilerControl::new(CompilerProfile::default());
    assert_eq!(
        unifier.probe_with(&Ty::Var(0), &cyclic(), &Controlled(&budget)),
        Ok(false)
    );
    assert_eq!(unifier, before);
}
