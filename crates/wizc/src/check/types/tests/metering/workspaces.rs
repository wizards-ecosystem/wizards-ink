use super::*;

#[test]
fn workspace_shell_stops_before_construction_at_storage_and_retirement_admission() {
    let refused = control(1, 63);
    assert!(matches!(
        Ty::unit().retirement_work_in(&refused),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(refused.usage(), CompilerUsage::default());
    let stopped = refused.stop_reason().expect("storage refusal");
    assert_eq!(Ty::unit().retirement_work_in(&refused), Err(stopped));
    assert_eq!(refused.usage(), CompilerUsage::default());

    for stop in [
        AdmissionStop::Error,
        AdmissionStop::Cancel,
        AdmissionStop::Panic,
    ] {
        let budget = StorageStopBudget::new(64, stop);
        let run = || Ty::unit().retirement_work_in(&budget);
        match stop {
            AdmissionStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
            AdmissionStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
            AdmissionStop::Panic => {
                assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err())
            }
        }
        assert_eq!(budget.admissions.get(), 0);
        assert_eq!(
            budget.usage_at_stop.get(),
            Some(CompilerUsage {
                storage: 64,
                ..CompilerUsage::default()
            })
        );
        assert_eq!(
            budget.control.usage(),
            budget.usage_at_stop.get().expect("shell storage stop")
        );
    }

    for stop in [
        AdmissionStop::Error,
        AdmissionStop::Cancel,
        AdmissionStop::Panic,
    ] {
        let budget = AdmissionBudget::new(Some((1, stop)));
        let run = || Ty::unit().retirement_work_in(&budget);
        match stop {
            AdmissionStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
            AdmissionStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
            AdmissionStop::Panic => {
                assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err())
            }
        }
        budget.assert_unit_admissions(1);
        assert_eq!(
            budget.usage_at_stop.get(),
            Some(CompilerUsage {
                work: 1,
                storage: 64,
                ..CompilerUsage::default()
            })
        );
        assert_eq!(
            budget.control.usage(),
            budget.usage_at_stop.get().expect("shell retirement stop")
        );
    }
}

#[test]
fn workspace_push_with_constructs_after_the_exact_entry_bill() {
    let budget = AdmissionBudget::new(None);
    let meter = Controlled(&budget);
    let mut workspace = PrepaidWorkspace::new_for(&meter).unwrap();
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 1,
            storage: 64,
            ..CompilerUsage::default()
        }
    );
    budget.assert_unit_admissions(1);
    assert_eq!(budget.polls.get(), 1);

    let made = Cell::new(false);
    workspace
        .push_with(&meter, || {
            assert_eq!(
                budget.control.usage(),
                CompilerUsage {
                    work: 2,
                    storage: 96,
                    ..CompilerUsage::default()
                }
            );
            budget.assert_unit_admissions(2);
            assert_eq!(budget.polls.get(), 3);
            made.set(true);
            7_u32
        })
        .unwrap();
    assert!(made.get());
    assert_eq!(workspace.pop(&meter).unwrap(), Some(7));
    workspace
        .finish(&meter, Ok::<(), CompilerError>(()))
        .unwrap();
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 4,
            storage: 96,
            ..CompilerUsage::default()
        }
    );
    budget.assert_unit_admissions(2);
    assert_eq!(budget.polls.get(), 6);
}

#[test]
fn workspace_push_with_refuses_one_under_before_running_the_producer() {
    for (work, storage, expected) in [
        (
            1,
            96,
            CompilerUsage {
                work: 1,
                storage: 96,
                ..CompilerUsage::default()
            },
        ),
        (
            2,
            95,
            CompilerUsage {
                work: 1,
                storage: 64,
                ..CompilerUsage::default()
            },
        ),
    ] {
        let budget = control(work, storage);
        let meter = Controlled(&budget);
        let mut workspace = PrepaidWorkspace::new_for(&meter).unwrap();
        let made = Cell::new(false);
        assert!(matches!(
            workspace.push_with(&meter, || {
                made.set(true);
                7_u32
            }),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert!(!made.get());
        assert!(workspace.is_empty());
        assert_eq!(budget.usage(), expected);
    }
}

#[test]
fn workspace_push_with_keeps_error_cancellation_and_panic_before_the_producer() {
    for stop in [
        AdmissionStop::Error,
        AdmissionStop::Cancel,
        AdmissionStop::Panic,
    ] {
        let budget = AdmissionBudget::new(Some((2, stop)));
        let meter = Controlled(&budget);
        let mut workspace = PrepaidWorkspace::new_for(&meter).unwrap();
        let made = Cell::new(false);
        let mut run = || {
            workspace.push_with(&meter, || {
                made.set(true);
                7_u32
            })
        };
        match stop {
            AdmissionStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
            AdmissionStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
            AdmissionStop::Panic => {
                assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err())
            }
        }
        assert!(!made.get());
        assert!(workspace.is_empty());
        budget.assert_unit_admissions(2);
        assert_eq!(
            budget.usage_at_stop.get(),
            Some(CompilerUsage {
                work: 2,
                storage: 96,
                ..CompilerUsage::default()
            })
        );
        assert_eq!(
            budget.control.usage(),
            budget.usage_at_stop.get().expect("workspace push stop")
        );
        assert_eq!(
            budget.polls.get(),
            match stop {
                AdmissionStop::Cancel => 3,
                AdmissionStop::Error | AdmissionStop::Panic => 2,
            }
        );
    }
}

#[test]
fn workspace_push_with_prepays_an_entry_before_a_panicking_producer() {
    let budget = AdmissionBudget::new(None);
    let meter = Controlled(&budget);
    let mut workspace = PrepaidWorkspace::<u32>::new_for(&meter).unwrap();
    let usage_at_panic = Cell::new(None);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        workspace.push_with(&meter, || {
            usage_at_panic.set(Some(budget.control.usage()));
            panic!("entry producer panic")
        })
    }));
    assert!(result.is_err());
    assert!(workspace.is_empty());
    budget.assert_unit_admissions(2);
    assert_eq!(budget.polls.get(), 3);
    assert_eq!(
        budget.control.usage(),
        usage_at_panic.get().expect("producer panic usage")
    );
    workspace
        .finish(&meter, Ok::<(), CompilerError>(()))
        .unwrap();
}

#[test]
fn workspace_pop_leaves_its_entry_on_work_refusal_and_abnormal_poll() {
    let limited = control(2, 96);
    let meter = Controlled(&limited);
    let mut workspace = PrepaidWorkspace::new_for(&meter).unwrap();
    workspace.push_with(&meter, || 7_u32).unwrap();
    assert!(matches!(
        workspace.pop(&meter),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(workspace.len(), 1);
    let expected = CompilerUsage {
        work: 2,
        storage: 96,
        ..CompilerUsage::default()
    };
    assert_eq!(limited.usage(), expected);
    drop(workspace);
    assert_eq!(limited.usage(), expected);

    for stop in [
        AdmissionStop::Error,
        AdmissionStop::Cancel,
        AdmissionStop::Panic,
    ] {
        let budget = PollStopBudget::new(4, stop);
        let meter = Controlled(&budget);
        let mut workspace = PrepaidWorkspace::new_for(&meter).unwrap();
        workspace.push_with(&meter, || 7_u32).unwrap();
        let mut run = || workspace.pop(&meter);
        match stop {
            AdmissionStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
            AdmissionStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
            AdmissionStop::Panic => {
                assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err())
            }
        }
        assert_eq!(workspace.len(), 1);
        budget.assert_unit_admissions(2);
        assert_eq!(budget.polls.get(), 4);
        let expected = CompilerUsage {
            work: 3,
            storage: 96,
            ..CompilerUsage::default()
        };
        assert_eq!(budget.usage_at_stop.get(), Some(expected));
        assert_eq!(budget.control.usage(), expected);
        match stop {
            AdmissionStop::Error => {
                assert_eq!(
                    budget.control.stop_reason(),
                    Some(CompilerError::Invalidated)
                );
                assert_eq!(budget.control.poll(), Err(CompilerError::Invalidated));
            }
            AdmissionStop::Cancel => {
                assert_eq!(budget.control.stop_reason(), Some(CompilerError::Cancelled));
                assert_eq!(budget.control.poll(), Err(CompilerError::Cancelled));
            }
            AdmissionStop::Panic => {
                assert_eq!(budget.control.stop_reason(), None);
                assert_eq!(budget.control.poll(), Ok(()));
            }
        }
        drop(workspace);
        assert_eq!(budget.control.usage(), expected);
    }
}
