use super::*;

#[test]
fn display_charges_text_growth_and_retains_unit_return_elision() {
    boundary(
        10,
        164,
        |budget| {
            with_display_in(&Ty::Int, &Names, budget, |text| {
                assert_eq!(text, "Int");
                Ok(())
            })
        },
        |_| {},
    );
    let list = Ty::List(Box::new(Ty::Int));
    boundary(
        26,
        298,
        |budget| {
            with_display_in(&list, &Names, budget, |text| {
                assert_eq!(text, "List<Int>");
                Ok(())
            })
        },
        |_| {},
    );
    let function = Ty::Fn(
        Vec::new(),
        Box::new(Ty::unit()),
        crate::check::types::Row::free(),
    );
    boundary(
        14,
        228,
        |budget| {
            with_display_in(&function, &Names, budget, |text| {
                assert_eq!(text, "fn()");
                Ok(())
            })
        },
        |_| {},
    );
    boundary(
        13,
        168,
        |budget| {
            with_display_in(&Ty::Param(0), &Names, budget, |text| {
                assert_eq!(text, "T");
                Ok(())
            })
        },
        |_| {},
    );
}

#[test]
fn display_admits_returned_workspace_and_anonymous_text_owners() {
    for (ty, expected, owners) in [
        (Ty::Int, "Int", 3),
        (Ty::List(Box::new(Ty::Int)), "List<Int>", 5),
        (
            Ty::Fn(
                Vec::new(),
                Box::new(Ty::unit()),
                crate::check::types::Row::free(),
            ),
            "fn()",
            4,
        ),
        (Ty::Param(0), "T", 4),
        (Ty::Param(2), "Elem", 3),
        (Ty::Param(7), "T7", 4),
    ] {
        let budget = AdmissionBudget::new(None);
        with_display_in(&ty, &Names, &budget, |output| {
            assert_eq!(output, expected);
            Ok(())
        })
        .unwrap();
        budget.assert_unit_admissions(owners);
    }
}

#[test]
fn displayed_text_drops_under_its_permit_on_callback_error_cancellation_and_panic() {
    for stop in [
        AdmissionStop::Error,
        AdmissionStop::Cancel,
        AdmissionStop::Panic,
    ] {
        let budget = AdmissionBudget::new(None);
        let usage_at_callback = Cell::new(None);
        let run = || {
            with_display_in(
                &Ty::Int,
                &Names,
                &budget,
                |_| -> Result<(), CompilerError> {
                    usage_at_callback.set(Some(budget.control.usage()));
                    match stop {
                        AdmissionStop::Error => Err(CompilerError::Invalidated),
                        AdmissionStop::Cancel => {
                            assert!(budget.control.cancel_handle().cancel());
                            Err(CompilerError::Cancelled)
                        }
                        AdmissionStop::Panic => panic!("display callback"),
                    }
                },
            )
        };
        match stop {
            AdmissionStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
            AdmissionStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
            AdmissionStop::Panic => {
                assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err())
            }
        }
        budget.assert_unit_admissions(3);
        assert_eq!(
            budget.control.usage(),
            usage_at_callback.get().expect("display callback usage")
        );
    }
}

#[test]
fn anonymous_text_append_stops_without_post_hoc_retirement() {
    for stop in [AdmissionStop::Error, AdmissionStop::Cancel] {
        let budget = StorageStopBudget::new(168, stop);
        let result = with_display_in(&Ty::Param(0), &Names, &budget, |_| Ok(()));
        match stop {
            AdmissionStop::Error => assert_eq!(result, Err(CompilerError::Invalidated)),
            AdmissionStop::Cancel => assert_eq!(result, Err(CompilerError::Cancelled)),
            AdmissionStop::Panic => unreachable!(),
        }
        assert_eq!(
            budget.control.usage(),
            budget.usage_at_stop.get().expect("append stop usage")
        );
    }

    let budget = StorageStopBudget::new(168, AdmissionStop::Panic);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        with_display_in(&Ty::Param(0), &Names, &budget, |_| Ok(()))
    }));
    assert!(result.is_err());
    assert_eq!(
        budget.control.usage(),
        budget.usage_at_stop.get().expect("append panic usage")
    );
}
