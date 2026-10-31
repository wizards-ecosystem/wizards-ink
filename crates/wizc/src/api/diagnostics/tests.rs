use super::*;

use std::collections::HashSet;

use crate::api::{RetireWithRequest, Session};
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};
use crate::diagnostics::{Applicability, Label, TextEdit};

fn diagnostic() -> FileDiagnostic {
    FileDiagnostic {
        file: "./a.wzi".to_string(),
        start: At { line: 0, column: 0 },
        end: At { line: 0, column: 1 },
        diagnostic: Diagnostic {
            labels: vec![Label {
                span: Span::new(0, 1),
                message: "label".to_string(),
            }],
            ..Diagnostic::error("fixture", Span::new(0, 1), "message")
        }
        .with_fixit(
            "fix",
            vec![TextEdit {
                span: Span::new(0, 1),
                replacement: "fixed".to_string(),
            }],
            Applicability::MachineApplicable,
        ),
    }
}

#[test]
fn colliding_buckets_compare_the_complete_identity_and_keep_first_spelling() {
    let original = diagnostic();
    let mut alias = original.clone();
    alias.file = "a.wzi".to_string();
    let mut label = original.clone();
    label.diagnostic.labels[0].message = "another label".to_string();
    let mut replacement = original.clone();
    replacement.diagnostic.fixits[0].edits[0].replacement = "other".to_string();
    let mut applicability = original.clone();
    applicability.diagnostic.fixits[0].applicability = Applicability::MaybeIncorrect;
    let mut position = original.clone();
    position.end.column = 2;
    let meter = CompilerControl::new(CompilerProfile::default());
    let mut found = Diagnostics::default();
    for value in [
        original.clone(),
        alias.clone(),
        label.clone(),
        replacement.clone(),
        applicability.clone(),
        position.clone(),
        original.clone(),
    ] {
        found
            .insert(&meter, 7, "p\0a.wzi".to_string(), value)
            .unwrap();
    }
    found
        .insert(&meter, 7, "p\0other.wzi".to_string(), original.clone())
        .unwrap();
    let values = found.finish(&meter).unwrap();
    assert_eq!(
        values,
        [
            original.clone(),
            label,
            replacement,
            applicability,
            position,
            original.clone()
        ]
    );
    assert_eq!(values[0].file, "./a.wzi");
    assert_eq!(
        fingerprint(&meter, "p\0a.wzi", &original).unwrap(),
        fingerprint(&meter, "p\0a.wzi", &alias).unwrap()
    );
    assert_eq!(meter.usage().diagnostics, 0);
}

#[test]
fn scratch_owners_have_exact_retirement_and_abnormal_exit_boundaries() {
    const INSERT_WORK: u64 = 44;
    const SCRATCH_RETIREMENT_WORK: u64 = 7;
    const STORAGE: u64 = 192;
    const TOTAL_WORK: u64 = INSERT_WORK + SCRATCH_RETIREMENT_WORK;

    for (work, storage, succeeds) in [
        (TOTAL_WORK, STORAGE, true),
        (TOTAL_WORK - 1, STORAGE, false),
        (TOTAL_WORK, STORAGE - 1, false),
    ] {
        let meter = CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                diagnostics: 0,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let mut found = Diagnostics::default();
        let insertion = found.insert(&meter, 7, "p\0a.wzi".to_string(), diagnostic());
        if storage < STORAGE {
            let error = insertion.expect_err("the final scratch shell needs storage");
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(meter.try_publish(), Err(error));
            continue;
        }
        insertion.unwrap();
        assert_eq!(
            meter.usage(),
            CompilerUsage {
                work: INSERT_WORK,
                storage: STORAGE,
                ..CompilerUsage::default()
            }
        );
        let result = found.finish(&meter);
        if succeeds {
            assert_eq!(result.unwrap(), [diagnostic()]);
            assert_eq!(
                meter.usage(),
                CompilerUsage {
                    work: TOTAL_WORK,
                    storage: STORAGE,
                    ..CompilerUsage::default()
                }
            );
            meter.try_publish().unwrap();
        } else {
            let error = result.expect_err("the last scratch slot needs retirement work");
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(meter.usage().work, TOTAL_WORK - 1);
            assert_eq!(meter.try_publish(), Err(error));
        }
    }

    let meter = CompilerControl::new(CompilerProfile::default());
    let mut found = Diagnostics::default();
    found
        .insert(&meter, 7, "p\0a.wzi".to_string(), diagnostic())
        .unwrap();
    let before = meter.usage();
    assert!(meter.cancel_handle().cancel());
    assert_eq!(found.finish(&meter), Err(CompilerError::Cancelled));
    assert_eq!(meter.usage(), before);
    assert_eq!(meter.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn discarded_file_diagnostics_retire_every_nested_owner() {
    const RETIREMENT_WORK: u64 = 13;
    for (work, succeeds) in [(RETIREMENT_WORK, true), (RETIREMENT_WORK - 1, false)] {
        let meter = CompilerControl::new(
            CompilerLimits {
                work,
                diagnostics: 0,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let diagnostic = diagnostic();
        let result = retire_file_diagnostic(&meter, &diagnostic);
        drop(diagnostic);
        if succeeds {
            result.unwrap();
            assert_eq!(meter.usage().work, RETIREMENT_WORK);
            meter.try_publish().unwrap();
        } else {
            let error = result.expect_err("the nested edit text still needs retirement");
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(meter.usage().work, RETIREMENT_WORK - 1);
            assert_eq!(meter.try_publish(), Err(error));
        }
    }

    let meter = CompilerControl::new(CompilerProfile::default());
    assert!(meter.cancel_handle().cancel());
    assert_eq!(
        retire_file_diagnostic(&meter, &diagnostic()),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(meter.usage(), CompilerUsage::default());
}

#[test]
fn fingerprint_refuses_at_the_next_byte_chunk_without_finishing_the_identity() {
    let mut found = diagnostic();
    found.diagnostic.message = "a".repeat(65);
    let meter = CompilerControl::new(
        CompilerLimits {
            work: 85,
            storage: 0,
            diagnostics: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let error = fingerprint(&meter, "p\0a", &found).expect_err("second message chunk refused");
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(
        meter.usage(),
        CompilerUsage {
            work: 85,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(meter.try_publish(), Err(error.clone()));
    assert_eq!(fingerprint(&meter, "p\0a", &found), Err(error));
    let fresh = CompilerControl::new(CompilerProfile::default());
    fingerprint(&fresh, "p\0a", &found).unwrap();
}

#[test]
fn workspace_aggregation_matches_complete_existing_dedup_and_obeys_one_request() {
    const OUTPUT_SHELL_AND_SLOTS: u64 = 3;
    const OUTPUT_FILE_AND_DIAGNOSTICS: u64 = 8;
    const OUTPUT_RETIREMENT_WORK: u64 = OUTPUT_SHELL_AND_SLOTS + OUTPUT_FILE_AND_DIAGNOSTICS;
    let sessions = ["./a.wzi", "a.wzi", "b.wzi"].map(|path| {
        Session::from_modules(
            vec![
                project::analyze_source("main", path, "fn main() { unknown }\n".to_string())
                    .unwrap(),
            ],
            0,
        )
        .unwrap()
    });
    let mut seen = HashSet::new();
    let mut expected = Vec::new();
    for session in &sessions {
        for found in session.diagnostics().unwrap() {
            if seen.insert((
                project::file_key(&found.file),
                found.start,
                found.end,
                found.diagnostic.clone(),
            )) {
                expected.push(found);
            }
        }
    }
    assert_eq!(
        expected.len(),
        sessions[0].diagnostics().unwrap().len() + sessions[2].diagnostics().unwrap().len()
    );
    for cancelled in [false, true] {
        let request = CompilerRequest::new(
            CompilerLimits {
                work: 0,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        if cancelled {
            assert!(request.cancel_handle().cancel());
        }
        let error =
            workspace_diagnostics_with_request(&request, sessions.iter().map(Session::view))
                .expect_err("whole workspace refused");
        if cancelled {
            assert_eq!(error, CompilerError::Cancelled);
        } else {
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        }
        assert_eq!(request.control().usage(), CompilerUsage::default());
        assert_eq!(request.try_publish(), Err(error));
    }
    let before = sessions.each_ref().map(Session::query_counts);
    let measured = CompilerRequest::new(
        CompilerLimits {
            diagnostics: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let actual =
        workspace_diagnostics_with_request(&measured, sessions.iter().map(Session::view)).unwrap();
    assert_eq!(actual, expected);
    let construction = measured.control().usage();
    assert_eq!(construction.diagnostics, 0);
    actual.retire_with_request(&measured).unwrap();
    let complete = measured.control().usage();
    assert_eq!(complete.work - construction.work, OUTPUT_RETIREMENT_WORK);
    assert_eq!(complete.storage, construction.storage);
    assert_eq!(sessions.each_ref().map(Session::query_counts), before);
    measured.try_publish().unwrap();
    assert_eq!(
        workspace_diagnostics_with_request(&measured, sessions.iter().map(Session::view)),
        Err(CompilerError::Invalidated)
    );

    let exact = CompilerRequest::new(
        CompilerLimits {
            work: complete.work,
            storage: complete.storage,
            diagnostics: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let actual =
        workspace_diagnostics_with_request(&exact, sessions.iter().map(Session::view)).unwrap();
    assert_eq!(actual, expected);
    assert_eq!(exact.control().usage(), construction);
    actual.retire_with_request(&exact).unwrap();
    assert_eq!(exact.control().usage(), complete);
    exact.try_publish().unwrap();

    let one_under = CompilerRequest::new(
        CompilerLimits {
            work: complete.work - 1,
            storage: complete.storage,
            diagnostics: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let actual =
        workspace_diagnostics_with_request(&one_under, sessions.iter().map(Session::view)).unwrap();
    assert_eq!(one_under.control().usage(), construction);
    let error = actual
        .retire_with_request(&one_under)
        .expect_err("the last diagnostic owner needs one more retirement unit");
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.control().usage().work, complete.work - 1);
    assert_eq!(one_under.try_publish(), Err(error));

    let no_storage = CompilerRequest::new(
        CompilerLimits {
            work: complete.work,
            storage: complete.storage - 1,
            diagnostics: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let error = workspace_diagnostics_with_request(&no_storage, sessions.iter().map(Session::view))
        .expect_err("the last logical byte needs storage admission");
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(no_storage.try_publish(), Err(error));
}
