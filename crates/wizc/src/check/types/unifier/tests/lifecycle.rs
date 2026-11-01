use super::*;

fn checkpoint_unifier() -> Unifier {
    Unifier {
        bindings: vec![Some(Ty::Int)]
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
fn controlled_constructor_admits_the_unifier_before_publication() {
    boundary(5, 64, Unifier::new_in, |unifier| {
        assert_eq!(unifier, Unifier::default());
    });

    let success = StopBudget::new(None);
    Unifier::new_in(&success).unwrap();
    success.assert_admissions(&[4]);
    let final_poll = success.polls.get();

    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = StopBudget::new(Some((StopAt::Admission(1), stop)));
        assert_stopped(&budget, stop, || Unifier::new_in(&budget));
        budget.assert_admissions(&[4]);

        let budget = StopBudget::new(Some((StopAt::Poll(final_poll), stop)));
        assert_stopped(&budget, stop, || Unifier::new_in(&budget));
        budget.assert_admissions(&[4]);
    }
}

#[test]
fn scoped_temporary_unifier_retires_success_and_every_failure_exit() {
    const ADMISSIONS: &[u64] = &[4, 1, 1];

    boundary(
        18,
        224,
        |budget| {
            Unifier::with_temporary_in(budget, |temporary, storage| {
                temporary.fresh_in(budget, storage)?;
                Ok(17_u32)
            })
        },
        |value| assert_eq!(value, 17),
    );

    let success = StopBudget::new(None);
    assert_eq!(
        Unifier::with_temporary_in(&success, |temporary, storage| {
            temporary.fresh_in(&success, storage)?;
            Ok(17_u32)
        }),
        Ok(17)
    );
    success.assert_admissions(ADMISSIONS);
    assert_eq!(success.polls.get(), 8);
    assert_eq!(
        success.control.usage(),
        CompilerUsage {
            work: 18,
            storage: 224,
            ..CompilerUsage::default()
        }
    );

    let failed = StopBudget::new(None);
    assert_eq!(
        Unifier::with_temporary_in(&failed, |temporary, storage| {
            temporary.fresh_in(&failed, storage)?;
            Err::<u32, _>(CompilerError::AllocationFailed)
        }),
        Err(CompilerError::AllocationFailed)
    );
    failed.assert_admissions(ADMISSIONS);
    assert_eq!(failed.polls.get(), 7);
    assert_eq!(
        failed.control.usage(),
        CompilerUsage {
            work: 8,
            storage: 224,
            ..CompilerUsage::default()
        }
    );

    let cancelled = StopBudget::new(None);
    assert_eq!(
        Unifier::with_temporary_in(&cancelled, |temporary, storage| {
            temporary.fresh_in(&cancelled, storage)?;
            cancelled.control.cancel_handle().cancel();
            cancelled.poll()?;
            Ok(17_u32)
        }),
        Err(CompilerError::Cancelled)
    );
    cancelled.assert_admissions(ADMISSIONS);
    assert_eq!(cancelled.polls.get(), 8);
    assert_eq!(
        cancelled.control.usage(),
        CompilerUsage {
            work: 8,
            storage: 224,
            ..CompilerUsage::default()
        }
    );

    let panicked = StopBudget::new(None);
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            Unifier::with_temporary_in(&panicked, |temporary, storage| -> Result<u32, _> {
                temporary.fresh_in(&panicked, storage)?;
                panic!("injected temporary operation panic")
            })
        }))
        .is_err()
    );
    panicked.assert_admissions(ADMISSIONS);
    assert_eq!(panicked.polls.get(), 6);
    assert_eq!(
        panicked.control.usage(),
        CompilerUsage {
            work: 8,
            storage: 224,
            ..CompilerUsage::default()
        }
    );

    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = StopBudget::new(Some((StopAt::Poll(7), stop)));
        assert_stopped(&budget, stop, || {
            Unifier::with_temporary_in(&budget, |temporary, storage| {
                temporary.fresh_in(&budget, storage)?;
                Err::<u32, _>(CompilerError::AllocationFailed)
            })
        });
        budget.assert_admissions(ADMISSIONS);
    }

    for target in lifecycle_targets(ADMISSIONS.len(), 8) {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = StopBudget::new(Some((target, stop)));
            assert_stopped(&budget, stop, || {
                Unifier::with_temporary_in(&budget, |temporary, storage| {
                    temporary.fresh_in(&budget, storage)?;
                    Ok(17_u32)
                })
            });
            assert_admitted_prefix(&budget, ADMISSIONS);
        }
    }
}

#[test]
fn checkpoint_preparation_admits_the_owner_before_publication() {
    let unifier = checkpoint_unifier();
    boundary(
        2,
        64,
        |budget| unifier.prepare_checkpoint_in(budget),
        |checkpoint| {
            assert_eq!(checkpoint.bindings, 1);
            assert_eq!(checkpoint.trail, 1);
            assert_eq!(checkpoint.depth, 2);
        },
    );
    assert_eq!(unifier, checkpoint_unifier());

    let success = StopBudget::new(None);
    let checkpoint = unifier.prepare_checkpoint_in(&success).unwrap();
    assert_eq!(checkpoint.bindings, 1);
    assert_eq!(checkpoint.trail, 1);
    assert_eq!(checkpoint.depth, 2);
    success.assert_admissions(&[1]);
    let final_poll = success.polls.get();
    assert_eq!(final_poll, 2);
    assert_eq!(
        success.control.usage(),
        CompilerUsage {
            work: 2,
            storage: 64,
            ..CompilerUsage::default()
        }
    );

    for target in [
        StopAt::Admission(1),
        StopAt::Poll(1),
        StopAt::Poll(final_poll),
    ] {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = StopBudget::new(Some((target, stop)));
            assert_stopped(&budget, stop, || {
                unifier
                    .prepare_checkpoint_in(&budget)
                    .map(|checkpoint| checkpoint.depth)
            });
            budget.assert_admissions(&[1]);
            assert_eq!(unifier, checkpoint_unifier());
            assert_eq!(
                budget.usage_at_stop.get(),
                Some(CompilerUsage {
                    work: 2,
                    storage: 64,
                    ..CompilerUsage::default()
                })
            );
        }
    }
}

#[test]
fn checkpoint_depth_overflow_is_rejected_before_charging() {
    let unifier = Unifier {
        transactions: u32::MAX,
        term_heads: std::collections::HashMap::new(),
        ..checkpoint_unifier()
    };
    let budget = StopBudget::new(None);
    assert!(matches!(
        unifier.prepare_checkpoint_in(&budget),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(budget.control.usage(), CompilerUsage::default());
    budget.assert_admissions(&[]);
    assert_eq!(budget.polls.get(), 0);
    assert_eq!(unifier.transactions, u32::MAX);
    assert_eq!(
        unifier.bindings,
        [Some(Ty::Int)].map(crate::check::types::unifier::Slot::Variable)
    );
    assert_eq!(unifier.trail, [(0, None)]);
}

#[test]
fn fresh_is_atomic_at_every_owner_admission_and_final_poll() {
    boundary(
        3,
        160,
        |budget| {
            let mut unifier = Unifier::default();
            let storage = UnifierStorage::new(&unifier);
            unifier.fresh_in(budget, &storage)
        },
        |ty| assert_eq!(ty, Ty::Var(0)),
    );

    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    assert!(unifier.fresh_in(&limited(3, 159), &storage).is_err());
    assert!(unifier.bindings.is_empty());
    assert_eq!(storage.bindings.get(), 0);

    let success = StopBudget::new(None);
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    assert_eq!(unifier.fresh_in(&success, &storage), Ok(Ty::Var(0)));
    success.assert_admissions(&[1, 1]);
    let final_poll = success.polls.get();

    for target in 1..=2 {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = StopBudget::new(Some((StopAt::Admission(target), stop)));
            let mut unifier = Unifier::default();
            let storage = UnifierStorage::new(&unifier);
            assert_stopped(&budget, stop, || unifier.fresh_in(&budget, &storage));
            assert!(unifier.bindings.is_empty());
            assert_eq!(storage.bindings.get(), 4);
        }
    }

    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = StopBudget::new(Some((StopAt::Poll(final_poll), stop)));
        let mut unifier = Unifier::default();
        let storage = UnifierStorage::new(&unifier);
        assert_stopped(&budget, stop, || unifier.fresh_in(&budget, &storage));
        assert!(unifier.bindings.is_empty());
        assert_eq!(storage.bindings.get(), 4);
    }
}

#[test]
fn fresh_many_admits_its_vec_shell_and_commits_the_whole_batch_once() {
    for (count, work, storage) in [(0, 2, 64), (1, 6, 256), (2, 10, 384)] {
        boundary(
            work,
            storage,
            |budget| {
                let mut unifier = Unifier::default();
                let tracked = UnifierStorage::new(&unifier);
                unifier.fresh_many_in(count, budget, &tracked)
            },
            |types| {
                assert_eq!(
                    types,
                    (0..count)
                        .map(|index| Ty::Var(index as u32))
                        .collect::<Vec<_>>()
                );
            },
        );
    }

    let success = StopBudget::new(None);
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    assert_eq!(
        unifier.fresh_many_in(2, &success, &storage),
        Ok(vec![Ty::Var(0), Ty::Var(1)])
    );
    success.assert_admissions(&[1, 1, 1, 1, 1]);
    let final_poll = success.polls.get();

    for target in 1..=5 {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = StopBudget::new(Some((StopAt::Admission(target), stop)));
            let mut unifier = Unifier::default();
            let storage = UnifierStorage::new(&unifier);
            assert_stopped(&budget, stop, || {
                unifier.fresh_many_in(2, &budget, &storage)
            });
            assert!(unifier.bindings.is_empty());
            assert_eq!(storage.bindings.get(), if target == 1 { 0 } else { 4 });
        }
    }

    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = StopBudget::new(Some((StopAt::Poll(final_poll), stop)));
        let mut unifier = Unifier::default();
        let storage = UnifierStorage::new(&unifier);
        assert_stopped(&budget, stop, || {
            unifier.fresh_many_in(2, &budget, &storage)
        });
        assert!(unifier.bindings.is_empty());
        assert_eq!(storage.bindings.get(), 4);
    }

    let budget = StopBudget::new(Some((StopAt::Admission(4), InjectedStop::Error)));
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    assert_stopped(&budget, InjectedStop::Error, || {
        unifier.fresh_many_in(2, &budget, &storage)
    });
    assert!(unifier.bindings.is_empty());
    assert_eq!(storage.bindings.get(), 4);
}
