use super::*;

use crate::compiler_control::{CompilerError, CompilerLimits, CompilerProfile, CompilerUsage};
use crate::diagnostics::{Applicability, Diagnostic};
use crate::span::Span;

fn diagnostic(with_empty_fix: bool) -> Vec<FileDiagnostic> {
    let mut diagnostic = Diagnostic::error("not-iterable", Span::new(0, 0), "cannot iterate");
    if with_empty_fix {
        diagnostic = diagnostic.with_fixit(
            "no replacement",
            Vec::new(),
            Applicability::MachineApplicable,
        );
    }
    vec![FileDiagnostic {
        file: "main.wzi".to_owned(),
        start: At { line: 0, column: 0 },
        end: At { line: 0, column: 0 },
        diagnostic,
    }]
}

fn diagnostic_with_edit() -> Vec<FileDiagnostic> {
    let edit = crate::diagnostics::TextEdit {
        span: Span::new(0, 1),
        replacement: "y".to_owned(),
    };
    vec![FileDiagnostic {
        file: "main.wzi".to_owned(),
        start: At { line: 0, column: 0 },
        end: At { line: 0, column: 1 },
        diagnostic: Diagnostic::error("replace-value", Span::new(0, 1), "replace value")
            .with_fixit(
                "replace value",
                vec![edit],
                Applicability::MachineApplicable,
            ),
    }]
}

fn request_for(usage: CompilerUsage) -> CompilerRequest {
    CompilerRequest::new(
        CompilerLimits {
            work: usage.work,
            storage: usage.storage,
            answer_bytes: usage.answer_bytes,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

fn recover_after_first_result(
    request: &CompilerRequest,
    boundary: &std::cell::Cell<CompilerUsage>,
) -> Result<PreparedReport, CompilerError> {
    let found = diagnostic_with_edit();
    prepare_parts_with_hook(
        request,
        &found,
        SarifSources::BorrowedPairs(&[("main.wzi", "x\n")]),
        &mut |event| {
            if event == PreparationEvent::Result {
                boundary.set(request.usage());
                return Err(CompilerError::Invalidated);
            }
            Ok(())
        },
    )
}

#[test]
fn serialized_report_retires_every_prepared_owner_before_publication() {
    let found = diagnostic(true);
    let sources = vec![("main.wzi".to_owned(), String::new())];

    let retirement = CompilerRequest::new(CompilerProfile::default());
    let report = prepare_report(&retirement, &found, SarifSources::OwnedPairs(&sources))
        .expect("report prepares");
    let mut answer = retirement.answer().unwrap();
    answer.push_json_pretty(&report).unwrap();
    let rendered = answer.finish().unwrap();
    let before_retirement = retirement.usage();
    report.retire_with_request().unwrap();
    assert!(retirement.usage().work > before_retirement.work);
    retirement.try_publish().unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&rendered).unwrap()["runs"][0]["results"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let measured = CompilerRequest::new(CompilerProfile::default());
    let rendered = sarif_with_request(&measured, &found, &sources).unwrap();
    let usage = measured.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    assert_eq!(usage.answer_bytes, rendered.len() as u64);
    measured.try_publish().unwrap();

    let exact = request_for(usage);
    assert_eq!(
        sarif_with_request(&exact, &found, &sources).unwrap(),
        rendered
    );
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    for available in [
        CompilerUsage {
            work: usage.work - 1,
            ..usage
        },
        CompilerUsage {
            storage: usage.storage - 1,
            ..usage
        },
        CompilerUsage {
            answer_bytes: usage.answer_bytes - 1,
            ..usage
        },
    ] {
        let refused = request_for(available);
        let error = sarif_with_request(&refused, &found, &sources).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(refused.try_publish(), Err(error));
    }
}

#[test]
fn failure_sarif_has_a_controlled_exact_answer_boundary() {
    let measured = CompilerRequest::new(CompilerProfile::default());
    let rendered =
        sarif_failure_with_request(&measured, "compiler-cancelled", "cancelled").unwrap();
    let usage = measured.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    assert_eq!(usage.answer_bytes, rendered.len() as u64);
    measured.try_publish().unwrap();

    let parsed: serde_json::Value = serde_json::from_str(&rendered).unwrap();
    let invocation = &parsed["runs"][0]["invocations"][0];
    assert_eq!(invocation["executionSuccessful"], false);
    assert_eq!(
        invocation["toolExecutionNotifications"][0]["descriptor"]["id"],
        "compiler-cancelled"
    );

    let exact = request_for(usage);
    assert_eq!(
        sarif_failure_with_request(&exact, "compiler-cancelled", "cancelled").unwrap(),
        rendered
    );
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    let refused = request_for(CompilerUsage {
        answer_bytes: usage.answer_bytes - 1,
        ..usage
    });
    let error =
        sarif_failure_with_request(&refused, "compiler-cancelled", "cancelled").unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(refused.try_publish(), Err(error));
}

#[test]
fn file_uri_text_has_exact_empty_and_one_under_boundaries() {
    let empty = CompilerRequest::new(CompilerProfile::default());
    let uri = file_uri_with_request(&empty, "").unwrap();
    assert!(uri.is_empty());
    assert_eq!(empty.usage(), CompilerUsage::default());
    retire_owned_text(empty.control(), uri).unwrap();
    assert_eq!(empty.usage(), CompilerUsage::default());
    empty.try_publish().unwrap();

    let exact_usage = CompilerUsage {
        work: 4,
        storage: 4,
        ..CompilerUsage::default()
    };
    let exact = request_for(exact_usage);
    let uri = file_uri_with_request(&exact, "x").unwrap();
    assert_eq!(uri, "x");
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 3,
            storage: 4,
            ..CompilerUsage::default()
        }
    );
    retire_owned_text(exact.control(), uri).unwrap();
    assert_eq!(exact.usage(), exact_usage);
    exact.try_publish().unwrap();

    for limits in [
        CompilerUsage {
            work: 2,
            storage: 4,
            ..CompilerUsage::default()
        },
        CompilerUsage {
            work: 3,
            storage: 3,
            ..CompilerUsage::default()
        },
    ] {
        let refused = request_for(limits);
        let error = file_uri_with_request(&refused, "x").unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(
            refused.usage(),
            CompilerUsage {
                work: 1,
                ..CompilerUsage::default()
            }
        );
        assert_eq!(refused.try_publish(), Err(error));
    }
}

#[test]
fn rule_and_empty_fix_preparation_have_exact_work_boundaries() {
    let plain = CompilerRequest::new(CompilerProfile::default());
    let plain_report =
        owned_sarif_report_with_request(&plain, diagnostic(false), &[("main.wzi", "")]).unwrap();
    let plain_usage = plain.usage();
    plain_report.retire_with_request().unwrap();
    plain.try_publish().unwrap();

    let baseline = CompilerRequest::new(CompilerProfile::default());
    let baseline_report =
        owned_sarif_report_with_request(&baseline, diagnostic(true), &[("main.wzi", "")]).unwrap();
    let required = baseline.usage();
    assert_eq!(required.work, plain_usage.work + 1);
    assert_eq!(required.storage, plain_usage.storage);
    let rendered = serde_json::to_value(&baseline_report).unwrap();
    assert_eq!(baseline.usage(), required);
    let rule = &rendered["runs"][0]["tool"]["driver"]["rules"][0];
    assert_eq!(rule["shortDescription"]["text"], "`for` cannot walk this.");
    assert_eq!(
        rule["fullDescription"]["text"],
        crate::explain::explain("not-iterable").unwrap()
    );
    assert_eq!(
        rendered["runs"][0]["results"][0]["fixes"],
        serde_json::json!([])
    );
    baseline_report.retire_with_request().unwrap();
    baseline.try_publish().unwrap();

    let exact = CompilerRequest::new(
        CompilerLimits {
            work: required.work,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let exact_report =
        owned_sarif_report_with_request(&exact, diagnostic(true), &[("main.wzi", "")]).unwrap();
    assert_eq!(exact.usage(), required);
    serde_json::to_value(&exact_report).unwrap();
    assert_eq!(exact.usage(), required);
    assert!(exact.cancel_handle().cancel());
    drop(exact_report);
    assert_eq!(exact.try_publish(), Err(CompilerError::Cancelled));

    let limits = CompilerLimits {
        work: required.work - 1,
        ..CompilerLimits::V1
    };
    let refused = CompilerRequest::new(limits.validate().unwrap());
    let error = owned_sarif_report_with_request(&refused, diagnostic(true), &[("main.wzi", "")])
        .err()
        .unwrap();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    let stopped = refused.usage();
    assert_eq!(
        owned_sarif_report_with_request(&refused, diagnostic(true), &[("main.wzi", "")],).err(),
        Some(error.clone())
    );
    assert_eq!(refused.usage(), stopped);
    assert_eq!(refused.try_publish(), Err(error));
}

#[test]
fn owned_report_lifecycle_has_exact_one_under_and_cancelled_boundaries() {
    let measured = CompilerRequest::new(CompilerProfile::default());
    let report =
        owned_sarif_report_with_request(&measured, diagnostic(true), &[("main.wzi", "")]).unwrap();
    let construction = measured.usage();
    report.retire_with_request().unwrap();
    let complete = measured.usage();
    assert!(complete.work > construction.work);
    assert!(complete.storage > 0);
    measured.try_publish().unwrap();

    let exact = request_for(complete);
    let report =
        owned_sarif_report_with_request(&exact, diagnostic(true), &[("main.wzi", "")]).unwrap();
    assert_eq!(exact.usage(), construction);
    report.retire_with_request().unwrap();
    assert_eq!(exact.usage(), complete);
    exact.try_publish().unwrap();

    let one_under = request_for(CompilerUsage {
        work: complete.work - 1,
        ..complete
    });
    let report =
        owned_sarif_report_with_request(&one_under, diagnostic(true), &[("main.wzi", "")]).unwrap();
    assert_eq!(one_under.usage(), construction);
    let error = report
        .retire_with_request()
        .expect_err("the final report owner needs one more unit");
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.usage().work, complete.work - 1);
    assert_eq!(one_under.try_publish(), Err(error));

    let no_storage = request_for(CompilerUsage {
        storage: construction.storage - 1,
        ..complete
    });
    let error = owned_sarif_report_with_request(&no_storage, diagnostic(true), &[("main.wzi", "")])
        .expect_err("one-under report storage is refused");
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(no_storage.try_publish(), Err(error));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    let report =
        owned_sarif_report_with_request(&cancelled, diagnostic(true), &[("main.wzi", "")]).unwrap();
    let before = cancelled.usage();
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(report.retire_with_request(), Err(CompilerError::Cancelled));
    assert_eq!(cancelled.usage(), before);
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn successful_preparation_retires_temporary_sources_and_positions() {
    let request = CompilerRequest::new(CompilerProfile::default());
    let found = diagnostic_with_edit();
    let boundary = std::cell::Cell::new(CompilerUsage::default());
    let report = prepare_parts_with_hook(
        &request,
        &found,
        SarifSources::BorrowedPairs(&[("main.wzi", "x\n")]),
        &mut |event| {
            if event == PreparationEvent::Result {
                boundary.set(request.usage());
            }
            Ok(())
        },
    )
    .unwrap();
    assert!(request.usage().work > boundary.get().work);
    assert!(request.usage().storage > boundary.get().storage);
    request.try_publish().unwrap();
    drop(report);
}

#[test]
fn recoverable_partial_preparation_retires_every_admitted_owner() {
    let measured = CompilerRequest::new(CompilerProfile::default());
    let boundary = std::cell::Cell::new(CompilerUsage::default());
    let error = recover_after_first_result(&measured, &boundary)
        .err()
        .expect("the test hook refuses the prepared result");
    assert_eq!(error, CompilerError::Invalidated);
    let boundary = boundary.get();
    let complete = measured.usage();
    assert!(complete.work > boundary.work);
    assert_eq!(complete.storage, boundary.storage);
    measured.try_publish().unwrap();

    let exact = request_for(complete);
    let exact_boundary = std::cell::Cell::new(CompilerUsage::default());
    assert_eq!(
        recover_after_first_result(&exact, &exact_boundary).err(),
        Some(CompilerError::Invalidated)
    );
    assert_eq!(exact_boundary.get(), boundary);
    assert_eq!(exact.usage(), complete);
    exact.try_publish().unwrap();

    let refused = request_for(CompilerUsage {
        work: complete.work - 1,
        ..complete
    });
    let refused_boundary = std::cell::Cell::new(CompilerUsage::default());
    let error = recover_after_first_result(&refused, &refused_boundary)
        .err()
        .expect("one-under cleanup is refused");
    assert_eq!(refused_boundary.get(), boundary);
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(refused.usage().work, complete.work - 1);
    assert_eq!(refused.try_publish(), Err(error));
}

#[test]
fn cancellation_after_partial_preparation_does_not_start_retirement_work() {
    let request = CompilerRequest::new(CompilerProfile::default());
    let found = diagnostic_with_edit();
    let boundary = std::cell::Cell::new(CompilerUsage::default());
    let error = prepare_parts_with_hook(
        &request,
        &found,
        SarifSources::BorrowedPairs(&[("main.wzi", "x\n")]),
        &mut |event| {
            if event == PreparationEvent::Result {
                boundary.set(request.usage());
                assert!(request.cancel_handle().cancel());
                return Err(CompilerError::Cancelled);
            }
            Ok(())
        },
    )
    .err()
    .expect("the test hook cancels preparation");
    assert_eq!(error, CompilerError::Cancelled);
    assert_eq!(request.usage(), boundary.get());
    assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn panic_after_partial_preparation_unwinds_prepaid_owners() {
    let request = CompilerRequest::new(CompilerProfile::default());
    let found = diagnostic_with_edit();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = prepare_parts_with_hook(
            &request,
            &found,
            SarifSources::BorrowedPairs(&[("main.wzi", "x\n")]),
            &mut |event| {
                assert!(
                    event != PreparationEvent::Result,
                    "prepared result callback panic"
                );
                Ok(())
            },
        );
    }));

    assert!(result.is_err());
    request.poll().unwrap();
    request.try_publish().unwrap();
}

#[test]
fn first_line_scan_has_exact_and_zero_boundaries() {
    let baseline = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        first_line_with_request(&baseline, "first\nsecond"),
        Ok(Some("first"))
    );
    let usage = CompilerUsage {
        work: 6,
        ..CompilerUsage::default()
    };
    assert_eq!(baseline.usage(), usage);

    let exact = CompilerRequest::new(
        CompilerLimits {
            work: usage.work,
            storage: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    assert_eq!(
        first_line_with_request(&exact, "first\nsecond"),
        Ok(Some("first"))
    );
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    let limits = CompilerLimits {
        work: usage.work - 1,
        storage: 0,
        ..CompilerLimits::V1
    };
    let refused = CompilerRequest::new(limits.validate().unwrap());
    let error = first_line_with_request(&refused, "first\nsecond")
        .err()
        .unwrap();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    let stopped = refused.usage();
    assert_eq!(
        first_line_with_request(&refused, "first\nsecond").err(),
        Some(error.clone())
    );
    assert_eq!(refused.usage(), stopped);
    assert_eq!(refused.try_publish(), Err(error));

    let zero = CompilerRequest::new(
        CompilerLimits {
            work: 0,
            storage: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    assert_eq!(first_line_with_request(&zero, ""), Ok(None));
    assert_eq!(zero.usage(), CompilerUsage::default());
    zero.try_publish().unwrap();
}

#[test]
fn file_uri_reads_verbatim_prefixes_and_only_real_drives() {
    let request = CompilerRequest::new(CompilerProfile::default());
    for (path, expected) in [
        (r"\\?\C:\a.wzi", "file:///C:/a.wzi"),
        (r"\\?\UNC\host\share\a.wzi", "file:////host/share/a.wzi"),
        (r"C:\a.wzi", "file:///C:/a.wzi"),
        ("C:/a.wzi", "file:///C:/a.wzi"),
        ("a:b.wzi", "a%3Ab.wzi"),
        ("1:/b.wzi", "1%3A/b.wzi"),
        ("src/a:b.wzi", "src/a:b.wzi"),
        ("/src/a:b.wzi", "file:///src/a:b.wzi"),
    ] {
        assert_eq!(file_uri_with_request(&request, path).unwrap(), expected);
    }
}
