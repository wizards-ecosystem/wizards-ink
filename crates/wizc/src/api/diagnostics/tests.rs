use super::*;
use crate::api::Session;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};
use crate::diagnostics::{Applicability, Label, TextEdit};
use std::collections::HashSet;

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
    assert_eq!(
        found.values,
        [
            original.clone(),
            label,
            replacement,
            applicability,
            position,
            original.clone()
        ]
    );
    assert_eq!(found.values[0].file, "./a.wzi");
    assert_eq!(
        fingerprint(&meter, "p\0a.wzi", &original).unwrap(),
        fingerprint(&meter, "p\0a.wzi", &alias).unwrap()
    );
    assert_eq!(meter.usage().diagnostics, 0);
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
        for found in session.diagnostics() {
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
        sessions[0].diagnostics().len() + sessions[2].diagnostics().len()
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
    let request = CompilerRequest::new(
        CompilerLimits {
            diagnostics: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    assert_eq!(
        workspace_diagnostics_with_request(&request, sessions.iter().map(Session::view)).unwrap(),
        expected
    );
    assert_eq!(request.control().usage().diagnostics, 0);
    assert_eq!(sessions.each_ref().map(Session::query_counts), before);
    request.try_publish().unwrap();
    assert_eq!(
        workspace_diagnostics_with_request(&request, sessions.iter().map(Session::view)),
        Err(CompilerError::Invalidated)
    );
}
