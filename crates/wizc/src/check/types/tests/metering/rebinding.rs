use super::*;

#[test]
fn nominal_rebinding_uses_the_controlled_iterative_type_copier() {
    let source = Ty::Struct(
        StructId(3),
        vec![Ty::Enum(EnumId(5), vec![Ty::List(Box::new(Ty::Param(1)))])],
    );
    let budget = CompilerControl::new(CompilerProfile::default());
    let copied = source
        .copy_rebinding_in(
            &budget,
            |id| Ok(StructId(id.0 + 7)),
            |id| Ok(EnumId(id.0 + 11)),
            Ok,
        )
        .unwrap();
    assert_eq!(
        copied,
        Ty::Struct(
            StructId(10),
            vec![Ty::Enum(EnumId(16), vec![Ty::List(Box::new(Ty::Param(1)))])]
        )
    );
    assert_eq!(
        source,
        Ty::Struct(
            StructId(3),
            vec![Ty::Enum(EnumId(5), vec![Ty::List(Box::new(Ty::Param(1)))])]
        )
    );
}

#[test]
fn nominal_rebinding_keeps_the_source_on_callback_error_cancellation_and_panic() {
    let source = Ty::Struct(StructId(3), vec![Ty::Enum(EnumId(5), vec![Ty::Int])]);
    for stop in [
        AdmissionStop::Error,
        AdmissionStop::Cancel,
        AdmissionStop::Panic,
    ] {
        let budget = AdmissionBudget::new(None);
        let run = || {
            source.copy_rebinding_in(
                &budget,
                |_| match stop {
                    AdmissionStop::Error => Err(CompilerError::Invalidated),
                    AdmissionStop::Cancel => {
                        budget.control.cancel_handle().cancel();
                        Err(CompilerError::Cancelled)
                    }
                    AdmissionStop::Panic => panic!("nominal rebinding callback"),
                },
                Ok,
                Ok,
            )
        };
        match stop {
            AdmissionStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
            AdmissionStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
            AdmissionStop::Panic => {
                assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err());
            }
        }
        assert!(budget.admissions.get() > 0);
        assert_eq!(
            source,
            Ty::Struct(StructId(3), vec![Ty::Enum(EnumId(5), vec![Ty::Int])])
        );
    }
}
