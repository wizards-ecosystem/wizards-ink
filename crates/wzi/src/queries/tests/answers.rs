use super::*;

use std::fmt;

use wizc::api::RetireWithRequest;
use wizc::compiler_control::CompilerUsage;

fn one_code_answer(
    request: &CompilerRequest,
    prepare: impl FnOnce(&QueryAnswer<'_>) -> Result<(), QueryError>,
) -> Result<(), QueryError> {
    admit_scalar_collection_owner(request)?;
    let mut codes = Vec::new();
    let mut capacity = 0;
    admit_scalar_owner(request)?;
    request.push_vec(&mut codes, &mut capacity, "code")?;
    prepare_query_answer(request, QueryAnswer::Explained(codes), prepare)
}

fn one_explain_answer(
    request: &CompilerRequest,
    prepare: impl FnOnce(&QueryAnswer<'_>) -> Result<(), QueryError>,
) -> Result<(), QueryError> {
    admit_scalar_owner(request)?;
    let code = request.copy_text("not-iterable")?;
    prepare_query_answer(
        request,
        QueryAnswer::Explain {
            code,
            explanation: Some("explanation"),
        },
        prepare,
    )
}

#[test]
fn query_owned_text_has_exact_and_partial_cancellation_boundaries() {
    struct CancelAfterText<'request>(&'request CompilerRequest);
    impl fmt::Display for CancelAfterText<'_> {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("partial")?;
            assert!(self.0.cancel_handle().cancel());
            Ok(())
        }
    }
    let measured = CompilerRequest::new(CompilerProfile::default());
    let error = request_error(&measured, format_args!("unknown request"));
    assert_eq!(error, QueryError::Request("unknown request".to_string()));
    let construction = measured.usage();
    assert!(construction.work > 0);
    assert!(construction.storage > 0);
    error.retire_with_request(&measured).unwrap();
    let complete = measured.usage();
    assert_eq!(complete.work, construction.work + 1);
    assert_eq!(complete.storage, construction.storage);
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(
        wizc::compiler_control::CompilerLimits {
            work: complete.work,
            storage: complete.storage,
            ..wizc::compiler_control::CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let error = request_error(&exact, format_args!("unknown request"));
    assert_eq!(error, QueryError::Request("unknown request".to_string()));
    assert_eq!(exact.usage(), construction);
    error.retire_with_request(&exact).unwrap();
    assert_eq!(exact.usage(), complete);
    exact.try_publish().unwrap();

    let one_under = CompilerRequest::new(
        wizc::compiler_control::CompilerLimits {
            work: complete.work - 1,
            storage: complete.storage,
            ..wizc::compiler_control::CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let error = request_error(&one_under, format_args!("unknown request"));
    assert_eq!(one_under.usage(), construction);
    let refusal = error.retire_with_request(&one_under).unwrap_err();
    assert!(matches!(refusal, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.try_publish(), Err(refusal));

    let no_owner = CompilerRequest::new(
        wizc::compiler_control::CompilerLimits {
            work: 0,
            ..wizc::compiler_control::CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let QueryError::Compiler(error) = request_error(&no_owner, format_args!("unknown request"))
    else {
        panic!("an unadmitted query-owned String was constructed")
    };
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(
        no_owner.usage(),
        wizc::compiler_control::CompilerUsage::default()
    );
    assert_eq!(no_owner.try_publish(), Err(error));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        request_error(&cancelled, format_args!("{}", CancelAfterText(&cancelled))),
        QueryError::Compiler(CompilerError::Cancelled)
    );
    assert!(cancelled.usage().work > "partial".len() as u64);
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn query_error_preparation_retires_on_success_and_stops_on_abnormal_exit() {
    let success = CompilerRequest::new(CompilerProfile::default());
    let error = request_error(&success, format_args!("invalid request"));
    let construction = success.usage();
    assert_eq!(
        prepare_query_error(&success, error, |error| Ok(error.to_string())).unwrap(),
        "invalid request"
    );
    assert_eq!(success.usage().work, construction.work + 1);
    success.try_publish().unwrap();

    let refused = CompilerRequest::new(CompilerProfile::default());
    let error = request_error(&refused, format_args!("invalid request"));
    let before = refused.usage();
    let result: Result<(), QueryError> = prepare_query_error(&refused, error, |_| {
        Err(QueryError::Compiler(
            refused.fail(CompilerError::AllocationFailed),
        ))
    });
    assert_eq!(
        result,
        Err(QueryError::Compiler(CompilerError::AllocationFailed))
    );
    assert_eq!(refused.usage(), before);
    assert_eq!(refused.try_publish(), Err(CompilerError::AllocationFailed));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    let error = request_error(&cancelled, format_args!("invalid request"));
    let before = cancelled.usage();
    let cancel = cancelled.cancel_handle();
    let result = prepare_query_error(&cancelled, error, |_| {
        assert!(cancel.cancel());
        Ok(())
    });
    assert_eq!(result, Err(QueryError::Compiler(CompilerError::Cancelled)));
    assert_eq!(cancelled.usage(), before);
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));

    let panicked = CompilerRequest::new(CompilerProfile::default());
    let error = request_error(&panicked, format_args!("invalid request"));
    let before = panicked.usage();
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        prepare_query_error(&panicked, error, |_| -> Result<(), QueryError> {
            panic!("error renderer panic")
        })
    }));
    assert!(panic.is_err());
    assert_eq!(panicked.usage(), before);
    assert_eq!(panicked.try_publish(), Err(CompilerError::Invalidated));
}

#[test]
fn recoverable_load_error_has_exact_and_abnormal_retirement_boundaries() {
    let load_error = |request: &CompilerRequest| {
        QueryError::Compiler(CompilerError::Load(
            wizc::project::LoadError::missing_buffer_with_request(request, "main.wzi").unwrap(),
        ))
    };

    let measured = CompilerRequest::new(CompilerProfile::default());
    let error = load_error(&measured);
    let construction = measured.usage();
    prepare_query_error(&measured, error, |_| Ok(())).unwrap();
    let complete = measured.usage();
    assert_eq!(complete.work, construction.work + 3);
    assert_eq!(complete.storage, construction.storage);
    measured.try_publish().unwrap();

    let profile = |work| {
        wizc::compiler_control::CompilerLimits {
            work,
            storage: complete.storage,
            ..wizc::compiler_control::CompilerLimits::V1
        }
        .validate()
        .unwrap()
    };
    let exact = CompilerRequest::new(profile(complete.work));
    let error = load_error(&exact);
    assert_eq!(exact.usage(), construction);
    prepare_query_error(&exact, error, |_| Ok(())).unwrap();
    assert_eq!(exact.usage(), complete);
    exact.try_publish().unwrap();

    let one_under = CompilerRequest::new(profile(complete.work - 1));
    let error = load_error(&one_under);
    assert_eq!(one_under.usage(), construction);
    let refusal = prepare_query_error(&one_under, error, |_| Ok(())).unwrap_err();
    let QueryError::Compiler(refusal) = refusal else {
        panic!("load-error retirement must fail through the compiler boundary")
    };
    assert!(matches!(refusal, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.try_publish(), Err(refusal));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    let error = load_error(&cancelled);
    let before = cancelled.usage();
    let cancel = cancelled.cancel_handle();
    assert_eq!(
        prepare_query_error(&cancelled, error, |_| {
            assert!(cancel.cancel());
            Ok(())
        }),
        Err(QueryError::Compiler(CompilerError::Cancelled))
    );
    assert_eq!(cancelled.usage(), before);
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));

    let panicked = CompilerRequest::new(CompilerProfile::default());
    let error = load_error(&panicked);
    let before = panicked.usage();
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        prepare_query_error(&panicked, error, |_| -> Result<(), QueryError> {
            panic!("load-error renderer panic")
        })
    }));
    assert!(panic.is_err());
    assert_eq!(panicked.usage(), before);
    assert_eq!(panicked.try_publish(), Err(CompilerError::Invalidated));
}

#[test]
fn prepared_query_adapter_avoids_republication_and_publishes_recoverable_errors() {
    let published = CompilerRequest::new(CompilerProfile::default());
    published.try_publish().unwrap();
    assert_eq!(publish_prepared_query(&published, Ok(7)), Ok(7));

    let recoverable = CompilerRequest::new(CompilerProfile::default());
    let error = QueryError::Compiler(CompilerError::Load(
        wizc::project::LoadError::missing_buffer_with_request(&recoverable, "main.wzi").unwrap(),
    ));
    assert!(matches!(
        publish_prepared_query::<()>(&recoverable, Err(error)),
        Err(QueryError::Compiler(CompilerError::Load(error)))
            if error.code == "missing-buffer"
    ));
    assert_eq!(recoverable.try_publish(), Err(CompilerError::Invalidated));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        publish_prepared_query::<()>(
            &cancelled,
            Err(QueryError::Compiler(CompilerError::AllocationFailed)),
        ),
        Err(QueryError::Compiler(CompilerError::Cancelled))
    );
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn semantic_rename_rejection_has_exact_and_abnormal_retirement_boundaries() {
    let rename_error = || {
        wizc::api::RenameError::Rejected(wizc::api::RenameFailure {
            code: "invalid-rename",
            message: "the requested name is reserved".to_string(),
        })
    };
    let mapped = |request: &CompilerRequest| rename_query_error(request, rename_error());

    let measured = CompilerRequest::new(CompilerProfile::default());
    let error = mapped(&measured);
    assert!(matches!(&error, QueryError::Request(message) if message ==
            "invalid-rename: the requested name is reserved"));
    let construction = measured.usage();
    prepare_query_error(&measured, error, |_| Ok(())).unwrap();
    let complete = measured.usage();
    assert_eq!(complete.work, construction.work + 1);
    assert_eq!(complete.storage, construction.storage);
    measured.try_publish().unwrap();

    let profile = |work| {
        wizc::compiler_control::CompilerLimits {
            work,
            storage: complete.storage,
            ..wizc::compiler_control::CompilerLimits::V1
        }
        .validate()
        .unwrap()
    };
    let exact = CompilerRequest::new(profile(complete.work));
    let error = mapped(&exact);
    assert_eq!(exact.usage(), construction);
    prepare_query_error(&exact, error, |_| Ok(())).unwrap();
    assert_eq!(exact.usage(), complete);
    exact.try_publish().unwrap();

    let one_under = CompilerRequest::new(profile(complete.work - 1));
    let error = mapped(&one_under);
    assert_eq!(one_under.usage(), construction);
    let refusal = prepare_query_error(&one_under, error, |_| Ok(())).unwrap_err();
    let QueryError::Compiler(refusal) = refusal else {
        panic!("rename-error retirement must fail through the compiler boundary")
    };
    assert!(matches!(refusal, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.try_publish(), Err(refusal));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    let error = mapped(&cancelled);
    let before = cancelled.usage();
    let cancel = cancelled.cancel_handle();
    assert_eq!(
        prepare_query_error(&cancelled, error, |_| {
            assert!(cancel.cancel());
            Ok(())
        }),
        Err(QueryError::Compiler(CompilerError::Cancelled))
    );
    assert_eq!(cancelled.usage(), before);
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));

    let panicked = CompilerRequest::new(CompilerProfile::default());
    let error = mapped(&panicked);
    let before = panicked.usage();
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        prepare_query_error(&panicked, error, |_| -> Result<(), QueryError> {
            panic!("rename-error renderer panic")
        })
    }));
    assert!(panic.is_err());
    assert_eq!(panicked.usage(), before);
    assert_eq!(panicked.try_publish(), Err(CompilerError::Invalidated));
}

#[test]
fn explain_answer_carrier_has_exact_and_abnormal_retirement_boundaries() {
    let measured = CompilerRequest::new(CompilerProfile::default());
    one_explain_answer(&measured, |_| Ok(())).unwrap();
    let usage = measured.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    measured.try_publish().unwrap();

    let profile = |work, storage| {
        wizc::compiler_control::CompilerLimits {
            work,
            storage,
            ..wizc::compiler_control::CompilerLimits::V1
        }
        .validate()
        .unwrap()
    };
    let exact = CompilerRequest::new(profile(usage.work, usage.storage));
    one_explain_answer(&exact, |_| Ok(())).unwrap();
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    for (work, storage) in [
        (usage.work - 1, usage.storage),
        (usage.work, usage.storage - 1),
    ] {
        let refused = CompilerRequest::new(profile(work, storage));
        let QueryError::Compiler(error) = one_explain_answer(&refused, |_| Ok(())).unwrap_err()
        else {
            panic!("one-under explain cleanup did not return a compiler refusal")
        };
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(refused.try_publish(), Err(error));
    }

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    admit_scalar_owner(&cancelled).unwrap();
    let code = cancelled.copy_text("not-iterable").unwrap();
    let before = cancelled.usage();
    let cancel = cancelled.cancel_handle();
    assert_eq!(
        prepare_query_answer(
            &cancelled,
            QueryAnswer::Explain {
                code,
                explanation: Some("explanation"),
            },
            |_| {
                assert!(cancel.cancel());
                Ok(())
            },
        ),
        Err(QueryError::Compiler(CompilerError::Cancelled))
    );
    assert_eq!(cancelled.usage(), before);
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn query_answer_cleanup_has_exact_empty_error_and_one_under_boundaries() {
    let empty = CompilerRequest::new(CompilerProfile::default());
    prepare_query_answer(&empty, QueryAnswer::Explained(Vec::new()), |_| Ok(())).unwrap();
    assert_eq!(empty.usage(), CompilerUsage::default());
    empty.try_publish().unwrap();

    let measured = CompilerRequest::new(CompilerProfile::default());
    one_code_answer(&measured, |_| Ok(())).unwrap();
    let usage = measured.usage();
    assert_eq!(usage.work, 5);
    assert!(usage.storage > 0);
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(
        wizc::compiler_control::CompilerLimits {
            work: usage.work,
            storage: usage.storage,
            ..wizc::compiler_control::CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    one_code_answer(&exact, |_| {
        Err(QueryError::Request("renderer refused".to_string()))
    })
    .unwrap_err();
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    let one_under = CompilerRequest::new(
        wizc::compiler_control::CompilerLimits {
            work: usage.work - 1,
            storage: usage.storage,
            ..wizc::compiler_control::CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let QueryError::Compiler(error) = one_code_answer(&one_under, |_| Ok(())).unwrap_err() else {
        panic!("one-under cleanup did not return a compiler refusal")
    };
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.usage().work, usage.work - 1);
    assert_eq!(one_under.try_publish(), Err(error));
}
