use super::*;

use std::sync::Arc;

use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerRequest};

#[test]
fn owned_module_copies_bill_text_and_references_and_preserve_the_assembly() {
    let original = crate::project::analyze_source("a", "a.wzi", String::new()).unwrap();
    for (work, storage, succeeds) in [(7, 105, true), (6, 105, false), (7, 104, false)] {
        let control = CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let copied = original.copy_with_meter(&control);
        if succeeds {
            let copied = copied.unwrap();
            assert_eq!(copied.name, "a");
            assert_eq!(copied.path, "a.wzi");
            assert!(copied.source.is_empty());
            assert!(Arc::ptr_eq(
                &copied.execution_identity,
                &original.execution_identity
            ));
            assert!(Arc::ptr_eq(&copied.lowered, &original.lowered));
            assert_eq!(control.usage().work, 7);
            assert_eq!(control.usage().storage, 105);
        } else {
            assert!(matches!(copied, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
}

#[test]
fn module_collection_copy_has_exact_owner_boundaries() {
    let modules = [
        crate::project::analyze_source("a", "a.wzi", String::new()).unwrap(),
        crate::project::analyze_source("b", "b.wzi", String::new()).unwrap(),
    ];
    let measured = CompilerRequest::new(CompilerProfile::default());
    let expected = copy_modules(&measured, &modules).unwrap();
    let usage = measured.usage();
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(
        CompilerLimits {
            work: usage.work,
            storage: usage.storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let copied = copy_modules(&exact, &modules).unwrap();
    assert_eq!(
        copied
            .iter()
            .map(|module| (&module.name, &module.path, &module.source))
            .collect::<Vec<_>>(),
        expected
            .iter()
            .map(|module| (&module.name, &module.path, &module.source))
            .collect::<Vec<_>>()
    );
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    for limits in [
        CompilerLimits {
            work: usage.work - 1,
            storage: usage.storage,
            ..CompilerLimits::V1
        },
        CompilerLimits {
            work: usage.work,
            storage: usage.storage - 1,
            ..CompilerLimits::V1
        },
    ] {
        let request = CompilerRequest::new(limits.validate().unwrap());
        let error = copy_modules(&request, &modules).err().unwrap();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(request.poll(), Err(error));
    }

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        copy_modules(&cancelled, &modules).err().unwrap(),
        CompilerError::Cancelled
    );
}

#[test]
fn controlled_syntax_projection_preserves_lower_suppression_and_retracted_holes() {
    use crate::diagnostics::Severity;
    use crate::span::Span;

    let mut module =
        crate::project::analyze_source("a", "a.wzi", "fn main() {}\n".to_string()).unwrap();
    let early = Diagnostic::error("lower-early", Span::new(0, 1), "early");
    let late = Diagnostic::error("lower-late", Span::new(8, 9), "late");
    module.lowered = Arc::new(crate::lower::Lowered {
        module: module.ast().clone(),
        diagnostics: vec![late.clone(), early.clone()],
    });
    Arc::make_mut(&mut module.lexed).diagnostics =
        vec![Diagnostic::error("retracted", Span::new(4, 5), "hidden")];
    Arc::make_mut(&mut module.parsed).unparsed_holes = vec![Span::new(3, 6)];
    let warning = Diagnostic {
        severity: Severity::Warning,
        ..Diagnostic::error("visible-warning", Span::new(6, 7), "visible")
    };
    for (visible, expected) in [
        (vec![warning.clone()], vec![warning]),
        (Vec::new(), vec![early, late]),
    ] {
        Arc::make_mut(&mut module.parsed).diagnostics = visible;
        let meter = CompilerControl::new(
            CompilerLimits {
                diagnostics: 0,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        assert_eq!(module.syntax_diagnostics(), expected);
        assert_eq!(
            module.syntax_diagnostics_with_budget(&meter).unwrap(),
            expected
        );
        assert_eq!(meter.usage().diagnostics, 0);
    }
}

#[test]
fn lower_diagnostic_projection_has_exact_copy_limits_and_sticky_refusal() {
    let mut module = crate::project::analyze_source("a", "a.wzi", String::new()).unwrap();
    let diagnostic = Diagnostic::error("lower", crate::span::Span::new(0, 0), "");
    module.lowered = Arc::new(crate::lower::Lowered {
        module: module.ast().clone(),
        diagnostics: vec![diagnostic.clone()],
    });
    for (work, storage, succeeds) in [(11, 96, true), (10, 96, false), (11, 95, false)] {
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
        let result = module.syntax_diagnostics_with_budget(&meter);
        if succeeds {
            assert_eq!(result.unwrap(), std::slice::from_ref(&diagnostic));
            assert_eq!(
                meter.usage(),
                CompilerUsage {
                    work: 11,
                    storage: 96,
                    ..CompilerUsage::default()
                }
            );
        } else {
            let error = result.expect_err("complete diagnostic required");
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(meter.try_publish(), Err(error.clone()));
            assert_eq!(module.syntax_diagnostics_with_budget(&meter), Err(error));
        }
        assert_eq!(meter.usage().diagnostics, 0);
    }
}
