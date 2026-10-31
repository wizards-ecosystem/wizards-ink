use super::*;

#[test]
fn prepaid_type_drain_leaves_its_range_on_work_refusal_and_abnormal_poll() {
    let limited = control(3, 160);
    let meter = Controlled(&limited);
    let mut workspace = PrepaidWorkspace::new_for(&meter).unwrap();
    let value = Ty::Int.copy_prepaid_in(&limited).unwrap();
    workspace.push_prepaid_ty(&meter, value).unwrap();
    assert!(matches!(
        workspace.drain_from(&meter, 0),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(workspace.len(), 1);
    let expected = CompilerUsage {
        work: 3,
        storage: 160,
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
        let value = Ty::Int.copy_prepaid_in(&budget).unwrap();
        workspace.push_prepaid_ty(&meter, value).unwrap();
        let mut run = || workspace.drain_from(&meter, 0).map(drop);
        match stop {
            AdmissionStop::Error => {
                assert!(matches!(run(), Err(CompilerError::Invalidated)))
            }
            AdmissionStop::Cancel => {
                assert!(matches!(run(), Err(CompilerError::Cancelled)))
            }
            AdmissionStop::Panic => {
                assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err())
            }
        }
        assert_eq!(workspace.len(), 1);
        budget.assert_unit_admissions(2);
        assert_eq!(budget.polls.get(), 4);
        let expected = CompilerUsage {
            work: 4,
            storage: 160,
            ..CompilerUsage::default()
        };
        assert_eq!(budget.usage_at_stop.get(), Some(expected));
        assert_eq!(budget.control.usage(), expected);
        match stop {
            AdmissionStop::Error => {
                assert_eq!(
                    budget.control.stop_reason(),
                    Some(CompilerError::Invalidated)
                )
            }
            AdmissionStop::Cancel => {
                assert_eq!(budget.control.stop_reason(), Some(CompilerError::Cancelled))
            }
            AdmissionStop::Panic => assert_eq!(budget.control.stop_reason(), None),
        }
        drop(workspace);
        assert_eq!(budget.control.usage(), expected);
    }
}

#[test]
fn prepaid_type_stack_and_box_transfers_keep_their_exact_additive_bills() {
    let budget = AdmissionBudget::new(None);
    let meter = Controlled(&budget);
    let mut completed = PrepaidWorkspace::new_for(&meter).unwrap();
    let value = Ty::Int.copy_prepaid_in(&budget).unwrap();
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 3,
            storage: 128,
            ..CompilerUsage::default()
        }
    );
    budget.assert_unit_admissions(2);
    assert_eq!(budget.polls.get(), 2);

    completed.push_prepaid_ty(&meter, value).unwrap();
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 3,
            storage: 160,
            ..CompilerUsage::default()
        }
    );
    budget.assert_unit_admissions(2);
    assert_eq!(budget.polls.get(), 3);

    let value = completed.pop(&meter).unwrap().expect("completed type");
    let boxed = meter.box_prepaid_ty(value).unwrap();
    assert_eq!(*boxed, Ty::Int);
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 5,
            storage: 168,
            ..CompilerUsage::default()
        }
    );
    budget.assert_unit_admissions(3);
    assert_eq!(budget.polls.get(), 7);

    completed
        .finish(&meter, Ok::<(), CompilerError>(()))
        .unwrap();
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 6,
            storage: 168,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(budget.polls.get(), 9);

    let budget = control(3, 159);
    let meter = Controlled(&budget);
    let mut completed = PrepaidWorkspace::new_for(&meter).unwrap();
    let value = Ty::Int.copy_prepaid_in(&budget).unwrap();
    assert!(matches!(
        completed.push_prepaid_ty(&meter, value),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert!(completed.is_empty());
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work: 3,
            storage: 128,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn prepaid_type_box_transfer_has_exact_success_and_one_under_boundaries() {
    let budget = AdmissionBudget::new(None);
    let value = Ty::Int.copy_prepaid_in(&budget).unwrap();
    let boxed = Controlled(&budget).box_prepaid_ty(value).unwrap();
    assert_eq!(*boxed, Ty::Int);
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 3,
            storage: 72,
            ..CompilerUsage::default()
        }
    );
    budget.assert_unit_admissions(2);
    assert_eq!(budget.polls.get(), 4);

    for (work, storage, expected) in [
        (
            2,
            72,
            CompilerUsage {
                work: 2,
                storage: 64,
                ..CompilerUsage::default()
            },
        ),
        (
            3,
            71,
            CompilerUsage {
                work: 3,
                storage: 64,
                ..CompilerUsage::default()
            },
        ),
    ] {
        let budget = control(work, storage);
        let value = Ty::Int.copy_prepaid_in(&budget).unwrap();
        assert!(matches!(
            Controlled(&budget).box_prepaid_ty(value),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(budget.usage(), expected);
    }
}

#[test]
fn prepaid_type_box_transfer_preserves_post_allocation_stops() {
    for stop in [
        AdmissionStop::Error,
        AdmissionStop::Cancel,
        AdmissionStop::Panic,
    ] {
        let budget = PollStopBudget::new(4, stop);
        let value = Ty::Int.copy_prepaid_in(&budget).unwrap();
        let run = || Controlled(&budget).box_prepaid_ty(value);
        match stop {
            AdmissionStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
            AdmissionStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
            AdmissionStop::Panic => {
                assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err())
            }
        }
        budget.assert_unit_admissions(2);
        assert_eq!(budget.polls.get(), 4);
        let expected = CompilerUsage {
            work: 3,
            storage: 72,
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
        assert_eq!(budget.control.usage(), expected);
    }
}

#[test]
fn prepaid_type_transfers_drop_safely_on_error_cancellation_and_panic() {
    for stop in [
        AdmissionStop::Error,
        AdmissionStop::Cancel,
        AdmissionStop::Panic,
    ] {
        let budget = StorageStopBudget::new(160, stop);
        let meter = Controlled(&budget);
        let mut completed = PrepaidWorkspace::new_for(&meter).unwrap();
        let value = Ty::Int.copy_prepaid_in(&budget).unwrap();
        let run = || completed.push_prepaid_ty(&meter, value);
        match stop {
            AdmissionStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
            AdmissionStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
            AdmissionStop::Panic => {
                assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err())
            }
        }
        assert!(completed.is_empty());
        assert_eq!(budget.admissions.get(), 2);
        assert_eq!(
            budget.usage_at_stop.get(),
            Some(CompilerUsage {
                work: 3,
                storage: 160,
                ..CompilerUsage::default()
            })
        );
        assert_eq!(
            budget.control.usage(),
            budget.usage_at_stop.get().expect("completed push stop")
        );
    }

    for stop in [
        AdmissionStop::Error,
        AdmissionStop::Cancel,
        AdmissionStop::Panic,
    ] {
        let budget = AdmissionBudget::new(Some((2, stop)));
        let value = Ty::Int.copy_prepaid_in(&budget).unwrap();
        let run = || Controlled(&budget).box_prepaid_ty(value);
        match stop {
            AdmissionStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
            AdmissionStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
            AdmissionStop::Panic => {
                assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err())
            }
        }
        budget.assert_unit_admissions(2);
        assert_eq!(
            budget.usage_at_stop.get(),
            Some(CompilerUsage {
                work: 3,
                storage: 64,
                ..CompilerUsage::default()
            })
        );
        assert_eq!(
            budget.control.usage(),
            budget.usage_at_stop.get().expect("box admission stop")
        );
    }

    for stop in [
        AdmissionStop::Error,
        AdmissionStop::Cancel,
        AdmissionStop::Panic,
    ] {
        let budget = StorageStopBudget::new(72, stop);
        let value = Ty::Int.copy_prepaid_in(&budget).unwrap();
        let run = || Controlled(&budget).box_prepaid_ty(value);
        match stop {
            AdmissionStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
            AdmissionStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
            AdmissionStop::Panic => {
                assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err())
            }
        }
        assert_eq!(budget.admissions.get(), 2);
        assert_eq!(
            budget.usage_at_stop.get(),
            Some(CompilerUsage {
                work: 3,
                storage: 72,
                ..CompilerUsage::default()
            })
        );
        assert_eq!(
            budget.control.usage(),
            budget.usage_at_stop.get().expect("box storage stop")
        );
    }
}
