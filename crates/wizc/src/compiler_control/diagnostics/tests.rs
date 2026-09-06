use super::*;
use crate::compiler_control::{CompilerControl, CompilerLimits};
use crate::diagnostics::Applicability;

#[test]
fn copies_preserve_every_field_without_producing_another_source_diagnostic() {
    let original = Diagnostic {
        code: "fixture",
        severity: Severity::Warning,
        span: Span::new(0, 1),
        message: "bad".into(),
        labels: vec![Label {
            span: Span::new(2, 3),
            message: "here".into(),
        }],
        fixits: vec![FixIt {
            message: "fix".into(),
            applicability: Applicability::MaybeIncorrect,
            edits: vec![TextEdit {
                span: Span::new(0, 1),
                replacement: "ok".into(),
            }],
        }],
    };
    for (work, storage, succeeds) in [(16, 368, true), (15, 368, false), (16, 367, false)] {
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
        let result = copy(&meter, &original);
        if succeeds {
            assert_eq!(result.unwrap(), original);
            assert_eq!(meter.usage().work, 16);
            assert_eq!(meter.usage().storage, 368);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
        assert_eq!(meter.usage().diagnostics, 0);
    }
}

#[test]
fn new_source_diagnostics_have_a_distinct_exact_admission() {
    for diagnostics in [0, 1] {
        let meter = CompilerControl::new(
            CompilerLimits {
                work: 4,
                storage: 68,
                diagnostics,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let result = new(
            &meter,
            Severity::Error,
            "fixture",
            Span::new(0, 1),
            format_args!("bad"),
        );
        if diagnostics == 1 {
            assert_eq!(
                result.unwrap(),
                Diagnostic::error("fixture", Span::new(0, 1), "bad")
            );
            assert_eq!(meter.usage().work, 4);
            assert_eq!(meter.usage().storage, 68);
            assert_eq!(meter.usage().diagnostics, 1);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert_eq!(meter.usage(), CompilerUsage::default());
        }
    }
}

#[test]
fn numeric_builders_follow_admission_and_precharge_conversion_before_display() {
    use std::cell::Cell;

    struct Number<'a>(usize, &'a Cell<usize>);
    impl std::fmt::Display for Number<'_> {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            self.1.set(self.1.get() + 1);
            std::fmt::Display::fmt(&self.0, formatter)
        }
    }

    for (diagnostics, work, storage, succeeds) in [
        (0, 11, 72, false),
        (1, 2, 72, false),
        (1, 11, 72, true),
        (1, 10, 72, false),
        (1, 11, 71, false),
    ] {
        let meter = CompilerControl::new(
            CompilerLimits {
                diagnostics,
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let built = Cell::new(false);
        let rendered = Cell::new(0);
        let left = Number(12, &rendered);
        let right = Number(34, &rendered);
        let result = new_with(&meter, Severity::Error, "arity", Span::new(0, 1), || {
            built.set(true);
            meter.work(2)?;
            format_text(&meter, format_args!("{left}/{right}"))
        });
        if succeeds {
            assert_eq!(
                result.unwrap(),
                Diagnostic::error("arity", Span::new(0, 1), "12/34")
            );
            assert_eq!(rendered.get(), 2);
            assert_eq!(meter.usage().work, 11);
            assert_eq!(meter.usage().storage, 72);
        } else {
            let error = result.unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(meter.poll(), Err(error));
        }
        assert_eq!(built.get(), diagnostics == 1);
        assert_eq!(meter.usage().diagnostics, diagnostics);
        if diagnostics == 0 || work == 2 {
            assert_eq!(rendered.get(), 0);
            assert_eq!(meter.usage().work, diagnostics);
            assert_eq!(meter.usage().storage, diagnostics * LOGICAL_NODE_BYTES);
        }
    }
}

#[test]
fn lazy_builder_cancellation_never_returns_a_diagnostic() {
    for before in [true, false] {
        let meter = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
        let cancel = meter.cancel_handle();
        if before {
            assert!(cancel.cancel());
        }
        let result = new_with(&meter, Severity::Error, "arity", Span::new(0, 1), || {
            assert!(!before);
            assert!(cancel.cancel());
            Ok(String::new())
        });
        let error = result.unwrap_err();
        assert_eq!(error, CompilerError::Cancelled);
        assert_eq!(meter.poll(), Err(error));
        assert_eq!(meter.usage().diagnostics, u64::from(!before));
    }
}

#[test]
fn text_edits_preserve_utf8_with_exact_record_and_text_admission() {
    for (work, storage, succeeds) in [(3, 68, true), (2, 68, false), (3, 67, false)] {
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
        let result = text_edit(&meter, Span::new(2, 4), format_args!("λ"));
        if succeeds {
            assert_eq!(
                result.unwrap(),
                TextEdit {
                    span: Span::new(2, 4),
                    replacement: "λ".to_owned()
                }
            );
            assert_eq!(meter.usage().work, 3);
            assert_eq!(meter.usage().storage, 68);
        } else {
            let error = result.unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(meter.poll(), Err(error));
        }
        assert_eq!(meter.usage().diagnostics, 0);
    }
}

#[test]
fn fixit_growth_preserves_owned_edits_and_leaves_no_partial_fixit_on_refusal() {
    for (work, storage, succeeds) in [(8, 168, true), (7, 168, false), (8, 167, false)] {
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
        let edit = TextEdit {
            span: Span::new(2, 4),
            replacement: "λ".to_owned(),
        };
        let mut diagnostic = Diagnostic::error("fixture", Span::new(1, 5), "bad");
        let mut capacity = 0;
        push_fixit(
            &meter,
            &mut diagnostic,
            &mut capacity,
            format_args!("one"),
            vec![edit.clone()],
            Applicability::MachineApplicable,
        )
        .unwrap();
        assert_eq!(meter.usage().work, 4);
        assert_eq!(meter.usage().storage, 100);
        assert_eq!(capacity, 4);
        let first = diagnostic.clone();
        let result = push_fixit(
            &meter,
            &mut diagnostic,
            &mut capacity,
            format_args!("two"),
            vec![edit.clone()],
            Applicability::MaybeIncorrect,
        );
        if succeeds {
            assert_eq!(
                diagnostic.fixits,
                vec![
                    FixIt {
                        message: "one".to_owned(),
                        edits: vec![edit.clone()],
                        applicability: Applicability::MachineApplicable
                    },
                    FixIt {
                        message: "two".to_owned(),
                        edits: vec![edit],
                        applicability: Applicability::MaybeIncorrect
                    },
                ]
            );
            assert_eq!(result, Ok(()));
            assert_eq!(meter.usage().work, 8);
            assert_eq!(meter.usage().storage, 168);
        } else {
            let error = result.unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(meter.poll(), Err(error));
            assert_eq!(diagnostic, first);
        }
        assert_eq!(capacity, 4);
        assert_eq!(meter.usage().diagnostics, 0);
    }
}
