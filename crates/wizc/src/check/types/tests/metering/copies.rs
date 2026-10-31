use super::*;

#[test]
fn copy_admits_the_exact_owned_type_formula() {
    for (ty, owners) in [
        (Ty::Int, 1),
        (Ty::unit(), 5),
        (Ty::List(Box::new(Ty::Int)), 7),
        (Ty::Tuple(vec![Ty::Int, Ty::Bool]), 9),
        (Ty::Map(Box::new(Ty::Int), Box::new(Ty::Int)), 10),
        (
            Ty::Fn(
                Vec::new(),
                Box::new(Ty::unit()),
                crate::check::types::Row::free(),
            ),
            10,
        ),
    ] {
        let budget = AdmissionBudget::new(None);
        let copied = ty.copy_in(&budget).unwrap();
        assert_eq!(copied, ty);
        budget.assert_unit_admissions(owners);
        let usage = budget.control.usage();
        drop(copied);
        assert_eq!(budget.control.usage(), usage);
    }
}

#[test]
fn every_owned_type_admission_is_safe_on_failure_cancellation_and_panic() {
    let ty = Ty::Map(Box::new(Ty::Int), Box::new(Ty::Int));
    const OWNERS: usize = 10;
    for target in 1..=OWNERS {
        for stop in [AdmissionStop::Error, AdmissionStop::Cancel] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            let result = ty.copy_in(&budget);
            match stop {
                AdmissionStop::Error => assert_eq!(result, Err(CompilerError::Invalidated)),
                AdmissionStop::Cancel => assert_eq!(result, Err(CompilerError::Cancelled)),
                AdmissionStop::Panic => unreachable!(),
            }
            assert_eq!(budget.admissions.get(), target);
            assert_eq!(
                budget.control.usage(),
                budget.usage_at_stop.get().expect("stop usage")
            );
        }

        let budget = AdmissionBudget::new(Some((target, AdmissionStop::Panic)));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ty.copy_in(&budget)));
        assert!(result.is_err());
        assert_eq!(budget.admissions.get(), target);
        assert_eq!(
            budget.control.usage(),
            budget.usage_at_stop.get().expect("panic usage")
        );
    }
}

#[test]
fn retirement_metadata_prepays_its_inspection_workspace_not_the_future_type() {
    let scalar = control(1, 0);
    assert_eq!(Ty::Int.retirement_work_in(&scalar), Ok(1));
    assert_eq!(
        scalar.usage(),
        CompilerUsage {
            work: 1,
            ..CompilerUsage::default()
        }
    );
    let scalar = AdmissionBudget::new(None);
    assert_eq!(Ty::Int.retirement_work_in(&scalar), Ok(1));
    scalar.assert_unit_admissions(0);
    for (ty, inspection, storage, retirement, workspace_owners) in [
        (Ty::unit(), 4, 160, 2, 2),
        (Ty::List(Box::new(Ty::Int)), 7, 224, 3, 3),
        (Ty::Tuple(vec![Ty::Int, Ty::Bool]), 10, 288, 4, 4),
        (
            Ty::Fn(
                Vec::new(),
                Box::new(Ty::unit()),
                crate::check::types::Row::free(),
            ),
            7,
            224,
            5,
            3,
        ),
    ] {
        boundary(
            inspection,
            storage,
            |budget| ty.retirement_work_in(budget),
            |work| assert_eq!(work, retirement),
        );
        let budget = AdmissionBudget::new(None);
        assert_eq!(ty.retirement_work_in(&budget).unwrap(), retirement);
        budget.assert_unit_admissions(workspace_owners);
    }
    let budget = CompilerControl::new(CompilerProfile::default());
    assert!(budget.cancel_handle().cancel());
    assert_eq!(
        Ty::Int.retirement_work_in(&budget),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(budget.usage(), CompilerUsage::default());
}

#[test]
fn scalar_retirement_inspection_preserves_full_payload_charging_without_scratch_owners() {
    for source in [
        Ty::Int,
        Ty::Float,
        Ty::Bool,
        Ty::Str,
        Ty::Never,
        Ty::Error,
        Ty::Param(u32::MAX),
        Ty::Var(u32::MAX),
    ] {
        let scalar = control(1, 0);
        let work = source.retirement_work_in(&scalar).unwrap();
        assert_eq!(work, 1);
        assert_eq!(scalar.usage().work, 1);
        let scalar = control(2, 0);
        assert_eq!(
            crate::check::transaction::retire::finish(&scalar, source.clone(), Ok(())),
            Ok(())
        );
        assert_eq!(
            scalar.usage(),
            CompilerUsage {
                work: 2,
                ..CompilerUsage::default()
            }
        );
        scalar.try_publish().unwrap();

        let composite = control(7, 224);
        let contained = Ty::List(Box::new(source.clone()));
        assert_eq!(contained.retirement_work_in(&composite), Ok(2 + work));
        assert_eq!(
            composite.usage(),
            CompilerUsage {
                work: 7,
                storage: 224,
                ..CompilerUsage::default()
            }
        );

        let inspected = AdmissionBudget::new(None);
        assert_eq!(source.retirement_work_in(&inspected), Ok(work));
        inspected.assert_unit_admissions(0);
        assert_eq!(inspected.polls.get(), 1);

        let refused = control(0, 0);
        let error = source.retirement_work_in(&refused).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(refused.usage(), CompilerUsage::default());
        assert_eq!(refused.try_publish(), Err(error));

        let refused = control(1, 0);
        let error = crate::check::transaction::retire::finish(&refused, source.clone(), Ok(()))
            .unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(refused.usage().work, 1);
        assert_eq!(refused.try_publish(), Err(error));

        let cancelled = control(2, 0);
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            source.retirement_work_in(&cancelled),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(cancelled.usage(), CompilerUsage::default());
        assert_eq!(contained, Ty::List(Box::new(source)));
    }
}

#[test]
fn scalar_retirement_preserves_source_at_charge_and_poll_abnormal_exits() {
    for source in [
        Ty::Int,
        Ty::Float,
        Ty::Bool,
        Ty::Str,
        Ty::Never,
        Ty::Error,
        Ty::Param(u32::MAX),
        Ty::Var(u32::MAX),
    ] {
        let original = source.clone();
        for stop in [
            AdmissionStop::Error,
            AdmissionStop::Cancel,
            AdmissionStop::Panic,
        ] {
            let charged = StorageStopBudget::new(0, stop);
            let run = || source.retirement_work_in(&charged);
            match stop {
                AdmissionStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
                AdmissionStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
                AdmissionStop::Panic => {
                    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err());
                }
            }
            assert_eq!(charged.admissions.get(), 0);
            assert_eq!(charged.control.usage().work, 1);
            assert_eq!(charged.control.usage().storage, 0);
            assert_eq!(source, original);

            let polled = PollStopBudget::new(1, stop);
            let run = || source.retirement_work_in(&polled);
            match stop {
                AdmissionStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
                AdmissionStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
                AdmissionStop::Panic => {
                    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err());
                }
            }
            polled.assert_unit_admissions(0);
            assert_eq!(polled.polls.get(), 1);
            assert_eq!(polled.control.usage().work, 1);
            assert_eq!(polled.control.usage().storage, 0);
            assert_eq!(source, original);
        }
    }
}

#[test]
fn variable_rewriting_uses_the_shared_walk_and_retains_callback_failures() {
    let input = Ty::Var(2);
    boundary(
        3,
        64,
        |budget| input.rewrite_vars_in(budget, |index| Ty::Param(index).copy_prepaid_in(budget)),
        |output| assert_eq!(output, Ty::Param(2)),
    );
    assert_eq!(input, Ty::Var(2));
    let budget = CompilerControl::new(CompilerProfile::default());
    assert_eq!(
        input.rewrite_vars_in(&budget, |_| {
            let value = Ty::Error.copy_prepaid_in(&budget)?;
            assert!(budget.cancel_handle().cancel());
            Ok(value)
        }),
        Err(CompilerError::Cancelled)
    );
    let fresh = CompilerControl::new(CompilerProfile::default());
    let mut calls = 0;
    assert_eq!(
        Ty::Param(4)
            .rewrite_vars_in(&fresh, |_| {
                calls += 1;
                Ty::Error.copy_prepaid_in(&fresh)
            })
            .unwrap(),
        Ty::Param(4)
    );
    assert_eq!(calls, 0);
}

#[test]
fn rebuild_polls_leaf_and_replacement_before_disarming_cleanup() {
    struct CancelAtWork {
        control: CompilerControl,
        work: u64,
    }

    impl Budget for CancelAtWork {
        fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
            self.control.charge(usage)?;
            if self.control.usage().work == self.work {
                self.control.cancel_handle().cancel();
            }
            Ok(())
        }

        fn poll(&self) -> Result<(), CompilerError> {
            self.control.poll()
        }

        fn stop_error(&self, error: CompilerError) -> CompilerError {
            self.control.stop_error(error)
        }

        fn overflow_error(&self) -> CompilerError {
            self.control.overflow_error()
        }
    }

    let leaf = CancelAtWork {
        control: control(2, 64),
        work: 2,
    };
    assert_eq!(Ty::Int.copy_in(&leaf), Err(CompilerError::Cancelled));
    assert_eq!(
        leaf.control.usage(),
        CompilerUsage {
            work: 2,
            storage: 64,
            ..CompilerUsage::default()
        }
    );

    let replacement = CancelAtWork {
        control: control(2, 64),
        work: 2,
    };
    assert_eq!(
        walk::rebuild_with(&Ty::Var(0), &Controlled(&replacement), |_| {
            replacement.nodes(1)?;
            walk::Rewrite::materialized_error(&Controlled(&replacement))
        }),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        replacement.control.usage(),
        CompilerUsage {
            work: 2,
            storage: 64,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn copy_charges_nodes_frames_vector_slots_and_box_ownership() {
    boundary(
        2,
        64,
        |budget| Ty::Int.copy_in(budget),
        |ty| assert_eq!(ty, Ty::Int),
    );
    let list = Ty::List(Box::new(Ty::Int));
    // Construction and every temporary owner fit this exact combined bill.
    boundary(
        17,
        456,
        |budget| list.copy_in(budget),
        |ty| assert_eq!(ty, list),
    );
    let tuple = Ty::Tuple(vec![Ty::Int, Ty::Bool]);
    // Moving two completed children into the tuple adds two work.
    boundary(
        23,
        608,
        |budget| tuple.copy_in(budget),
        |ty| assert_eq!(ty, tuple),
    );
    boundary(
        11,
        320,
        |budget| Ty::unit().copy_in(budget),
        |ty| assert!(ty.is_unit()),
    );
}

#[test]
fn workspace_growth_and_box_materialization_stop_without_post_hoc_cleanup() {
    let list = Ty::List(Box::new(Ty::Int));
    for (storage, work) in [(448, 9), (456, 14)] {
        let budget = StorageStopBudget::new(storage, AdmissionStop::Cancel);
        assert_eq!(list.copy_in(&budget), Err(CompilerError::Cancelled));
        let usage = CompilerUsage {
            work,
            storage,
            ..CompilerUsage::default()
        };
        assert_eq!(budget.control.usage(), usage);
        assert_eq!(budget.usage_at_stop.get(), Some(usage));
        assert_eq!(budget.poll(), Err(CompilerError::Cancelled));
        assert_eq!(budget.control.usage(), usage);
    }
}

#[test]
fn rewrite_failure_drops_only_prepaid_workspace_owners() {
    let input = Ty::Tuple(vec![Ty::Int, Ty::Var(0)]);
    let budget = AdmissionBudget::new(None);
    let mut usage_at_failure = None;
    assert_eq!(
        input.rewrite_vars_in(&budget, |_| {
            usage_at_failure = Some(budget.control.usage());
            Err(CompilerError::Invalidated)
        }),
        Err(CompilerError::Invalidated)
    );
    assert_eq!(budget.admissions.get(), 6);
    assert_eq!(
        budget.control.usage(),
        usage_at_failure.expect("failure usage")
    );
    assert_eq!(budget.control.stop_reason(), None);
}

#[test]
fn cancellation_precedes_a_recoverable_rewrite_error_without_a_cleanup_charge() {
    let input = Ty::Tuple(vec![Ty::Int, Ty::Var(0)]);
    let budget = AdmissionBudget::new(None);
    let mut usage_at_cancel = None;
    assert_eq!(
        input.rewrite_vars_in(&budget, |_| {
            usage_at_cancel = Some(budget.control.usage());
            assert!(budget.control.cancel_handle().cancel());
            Err(CompilerError::Invalidated)
        }),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(budget.admissions.get(), 6);
    assert_eq!(
        budget.control.usage(),
        usage_at_cancel.expect("callback usage")
    );
}

#[test]
fn panic_unwind_drops_exactly_prepaid_rebuild_workspaces() {
    let input = Ty::Tuple(vec![Ty::Int, Ty::Var(0)]);
    let budget = AdmissionBudget::new(None);
    let mut usage_at_panic = None;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        input.rewrite_vars_in(&budget, |_| {
            usage_at_panic = Some(budget.control.usage());
            panic!("rewrite panic")
        })
    }));
    assert!(result.is_err());
    assert_eq!(budget.admissions.get(), 6);
    assert_eq!(budget.control.usage(), usage_at_panic.expect("panic usage"));
    assert_eq!(budget.control.stop_reason(), None);
}

#[test]
fn successful_copy_retires_workspaces_before_returning_the_prepaid_type() {
    let list = Ty::List(Box::new(Ty::Int));
    let budget = control(17, 456);
    let copied = list.copy_in(&budget).unwrap();
    let usage = budget.usage();
    assert_eq!(usage.work, 17);
    drop(copied);
    assert_eq!(budget.usage(), usage);
}

#[test]
fn equality_bills_both_nodes_and_stops_at_the_first_mismatch() {
    boundary(
        6,
        160,
        |budget| walk::equal(&Ty::Int, &Ty::Int, &Controlled(budget)),
        |same| assert!(same),
    );
    boundary(
        6,
        160,
        |budget| walk::equal(&Ty::Int, &Ty::Bool, &Controlled(budget)),
        |same| assert!(!same),
    );
    let left = Ty::Tuple(vec![Ty::Int, Ty::List(Box::new(Ty::Str))]);
    let right = Ty::Tuple(vec![Ty::Bool, Ty::List(Box::new(Ty::Bool))]);
    boundary(
        16,
        288,
        |budget| walk::equal(&left, &right, &Controlled(budget)),
        |same| assert!(!same),
    );
}

#[test]
fn instantiation_copies_replacements_without_rewriting_their_parameters() {
    let argument = Ty::List(Box::new(Ty::Param(1)));
    let args = [argument.clone(), Ty::Int];
    boundary(
        19,
        456,
        |budget| Ty::Param(0).instantiate_in(&args, budget),
        |ty| {
            assert_eq!(ty, argument);
            assert_eq!(ty, Ty::Param(0).instantiate(&args));
        },
    );
    boundary(
        3,
        64,
        |budget| Ty::Param(1).instantiate_in(&[], budget),
        |ty| assert_eq!(ty, Ty::Error),
    );
}

#[test]
fn controlled_and_ordinary_operations_preserve_every_type_shape() {
    let cases = [
        (Ty::Int, "Int"),
        (Ty::Float, "Float"),
        (Ty::Bool, "Bool"),
        (Ty::Str, "String"),
        (Ty::Never, "Never"),
        (Ty::Error, "{error}"),
        (Ty::unit(), "()"),
        (Ty::Tuple(vec![Ty::Int, Ty::Str]), "(Int, String)"),
        (Ty::List(Box::new(Ty::Bool)), "List<Bool>"),
        (
            Ty::Map(Box::new(Ty::Str), Box::new(Ty::Int)),
            "Map<String, Int>",
        ),
        (Ty::Set(Box::new(Ty::Bool)), "Set<Bool>"),
        (Ty::Deque(Box::new(Ty::Int)), "Deque<Int>"),
        (Ty::Heap(Box::new(Ty::Int)), "Heap<Int>"),
        (Ty::Task(Box::new(Ty::Str)), "Task<String>"),
        (Ty::Chan(Box::new(Ty::Int)), "Channel<Int>"),
        (
            Ty::Fn(
                vec![Ty::Int, Ty::Bool],
                Box::new(Ty::Str),
                crate::check::types::Row::free(),
            ),
            "fn(Int, Bool) -> String",
        ),
        (
            Ty::Fn(
                vec![Ty::Int],
                Box::new(Ty::unit()),
                crate::check::types::Row::free(),
            ),
            "fn(Int)",
        ),
        (Ty::Struct(StructId(0), vec![Ty::Int]), "Record<Int>"),
        (Ty::Enum(EnumId(0), Vec::new()), "Choice"),
        (Ty::Param(0), "T"),
        (Ty::Param(2), "Elem"),
        (Ty::Param(7), "T7"),
        (Ty::Param(u32::MAX), "T4294967295"),
        (Ty::Var(3), "_"),
    ];
    for (ty, expected) in cases {
        let budget = CompilerControl::new(CompilerProfile::default());
        let copied = ty.copy_in(&budget).unwrap();
        assert_eq!(copied, ty.clone());
        assert!(walk::equal(&ty, &copied, &Controlled(&budget)).unwrap());
        with_display_in(&ty, &Names, &budget, |shown| {
            assert_eq!(shown, expected);
            Ok(())
        })
        .unwrap();
        assert_eq!(display(&ty, &Names), expected);
    }
    for (left, right) in [
        (
            Ty::Struct(StructId(0), Vec::new()),
            Ty::Struct(StructId(1), Vec::new()),
        ),
        (
            Ty::Enum(EnumId(0), Vec::new()),
            Ty::Enum(EnumId(1), Vec::new()),
        ),
        (Ty::Tuple(Vec::new()), Ty::Tuple(vec![Ty::Int])),
        (Ty::Param(0), Ty::Param(1)),
        (Ty::Var(0), Ty::Var(1)),
        (Ty::List(Box::new(Ty::Int)), Ty::Set(Box::new(Ty::Int))),
    ] {
        let budget = CompilerControl::new(CompilerProfile::default());
        assert!(!walk::equal(&left, &right, &Controlled(&budget)).unwrap());
        assert_ne!(left, right);
    }
}

#[test]
fn cancelled_control_refuses_even_leaf_operations() {
    let budget = CompilerControl::new(CompilerProfile::default());
    assert!(budget.cancel_handle().cancel());
    assert_eq!(Ty::Int.copy_in(&budget), Err(CompilerError::Cancelled));
    assert_eq!(
        walk::equal(&Ty::Int, &Ty::Int, &Controlled(&budget)),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        Ty::Param(0).instantiate_in(&[Ty::Int], &budget),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        with_display_in(&Ty::Int, &Names, &budget, |_| Ok(())),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(budget.usage(), CompilerUsage::default());
}
