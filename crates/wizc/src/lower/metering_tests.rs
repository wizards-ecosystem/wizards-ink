use super::*;
use crate::compiler_control::{ACCOUNTING_VERSION, CompilerLimits, CompilerUsage};
use crate::db::phase::with_test_meter;

fn budget(limits: CompilerLimits) -> CompilerError {
    CompilerError::BudgetExceeded {
        accounting_version: ACCOUNTING_VERSION,
        limits,
    }
}

#[test]
fn empty_lowering_charges_its_root_visit_eof_child_and_result_owners() {
    let lexed = crate::syntax::lex("").unwrap();
    let parsed = crate::syntax::parse("").unwrap();
    assert_eq!(
        parsed.tree.node(parsed.tree.root).children,
        [Child::Token(0)]
    );
    for extra in [0, 1] {
        let limits = CompilerLimits {
            work: 2 + extra,
            storage: 128 + extra,
            ..CompilerLimits::V1
        };
        let (result, usage) = with_test_meter(limits, "", |meter, _| {
            lower_with_meter("", &lexed, &parsed.tree, meter)
        });
        let result = result.unwrap();
        assert!(result.module.items.is_empty());
        assert!(result.module.exprs.is_empty());
        assert!(result.module.pats.is_empty());
        assert!(result.module.types.is_empty());
        assert!(result.diagnostics.is_empty());
        assert_eq!(
            usage,
            CompilerUsage {
                work: 2,
                storage: 128,
                ..CompilerUsage::default()
            }
        );
    }
    for limits in [
        CompilerLimits {
            work: 1,
            storage: 128,
            ..CompilerLimits::V1
        },
        CompilerLimits {
            work: 2,
            storage: 127,
            ..CompilerLimits::V1
        },
    ] {
        let (result, _) = with_test_meter(limits, "", |meter, _| {
            lower_with_meter("", &lexed, &parsed.tree, meter)
        });
        assert_eq!(result.unwrap_err(), budget(limits));
    }
}

/// An interface, a conformance and its function lower under one exact budget;
/// a unit less of either work or storage stops the lowering.
#[test]
fn interface_and_conformance_lowering_has_exact_boundaries() {
    let source = "interface Describe<Item: Show> {\n    fn describe(value: Self, item: Item) -> String uses io\n}\n\nconform Pair<T: Show + Iterator<Int>> to Describe<T> {\n    fn describe(pair: Pair<T>, item: T) -> String uses io {\n        \"{item}\"\n    }\n}\n";
    let lexed = crate::syntax::lex(source).unwrap();
    let parsed = crate::syntax::parse(source).unwrap();
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let (result, usage) = with_test_meter(CompilerLimits::V1, source, |meter, _| {
        lower_with_meter(source, &lexed, &parsed.tree, meter)
    });
    let lowered = result.unwrap();
    assert!(matches!(
        lowered.module.items.as_slice(),
        [Item::Interface(_), Item::Conform(_), Item::Fn(_)]
    ));
    for (work, storage, success) in [
        (usage.work, usage.storage, true),
        (usage.work - 1, usage.storage, false),
        (usage.work, usage.storage - 1, false),
    ] {
        let limits = CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        };
        let (result, exact) = with_test_meter(limits, source, |meter, _| {
            lower_with_meter(source, &lexed, &parsed.tree, meter)
        });
        if success {
            result.unwrap();
            assert_eq!(exact, usage);
        } else {
            assert_eq!(result.unwrap_err(), budget(limits));
        }
    }
}

#[test]
fn first_closure_reserves_both_private_indexes_and_the_expression_arena() {
    let lexed = crate::syntax::lex("").unwrap();
    let parsed = crate::syntax::parse("").unwrap();
    for (work, storage) in [(16, 352), (17, 353), (15, 352), (16, 351)] {
        let limits = CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        };
        let (result, usage) = with_test_meter(limits, "", |meter, _| {
            let mut lowerer = Lowerer::new("", &lexed, &parsed.tree, meter)?;
            let result = lowerer.alloc_expr(
                ExprKind::Closure {
                    params: Vec::new(),
                    ret: None,
                    body: ExprId(0),
                },
                Span::new(0, 0),
            );
            match result {
                Ok(expr) => {
                    assert_eq!(expr, ExprId(0));
                    let id = ClosureId::new(ItemId::Item(0), 0);
                    assert_eq!(lowerer.module.closure_id(expr), id);
                    assert_eq!(lowerer.module.closure_expr(id), expr);
                    assert_eq!(lowerer.next_closure, 1);
                    Ok(())
                }
                Err(error) => {
                    assert!(lowerer.module.exprs.is_empty());
                    assert_eq!(lowerer.next_closure, 0);
                    Err(error)
                }
            }
        });
        if work >= 16 && storage >= 352 {
            result.unwrap();
            assert_eq!(
                usage,
                CompilerUsage {
                    work: 16,
                    storage: 352,
                    ..CompilerUsage::default()
                }
            );
        } else {
            assert_eq!(result.unwrap_err(), budget(limits));
        }
    }
}

#[test]
fn escape_decoding_charges_lookahead_scalar_conversion_and_utf8_output() {
    for (source, expected, work, storage) in [
        ("a\\nb", "a\nb", 10, 4),
        ("é", "é", 5, 4),
        ("\\u{41}", "A", 19, 8),
    ] {
        let limits = CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        };
        let (result, usage) =
            with_test_meter(limits, source, |meter, _| text::unescape(meter, source));
        assert_eq!(result.unwrap(), expected);
        assert_eq!(
            usage,
            CompilerUsage {
                work,
                storage,
                ..CompilerUsage::default()
            }
        );
        for limits in [
            CompilerLimits {
                work: work - 1,
                ..limits
            },
            CompilerLimits {
                storage: storage - 1,
                ..limits
            },
        ] {
            let (result, _) =
                with_test_meter(limits, source, |meter, _| text::unescape(meter, source));
            assert_eq!(result.unwrap_err(), budget(limits));
        }
    }
}

#[test]
fn multiline_lowering_pays_for_repeated_prefix_scans_before_copying() {
    let source = "  x\r\n";
    let limits = CompilerLimits {
        work: 19,
        storage: 4,
        ..CompilerLimits::V1
    };
    let (result, usage) = with_test_meter(limits, source, |meter, _| {
        let mut at_line_start = true;
        let value = text::strip_multiline_indent(meter, source, "  ", &mut at_line_start)?;
        assert!(at_line_start);
        Ok(value)
    });
    assert_eq!(result.unwrap(), "x\n");
    assert_eq!(
        usage,
        CompilerUsage {
            work: 19,
            storage: 4,
            ..CompilerUsage::default()
        }
    );
    let limited = CompilerLimits { work: 18, ..limits };
    let (result, _) = with_test_meter(limited, source, |meter, _| {
        text::strip_multiline_indent(meter, source, "  ", &mut true)
    });
    assert_eq!(result.unwrap_err(), budget(limited));
}

#[test]
fn a_lowering_diagnostic_never_turns_a_quota_stop_into_source_recovery() {
    let source = "import app.data";
    let lexed = crate::syntax::lex(source).unwrap();
    let parsed = crate::syntax::parse(source).unwrap();
    let limits = CompilerLimits {
        diagnostics: 0,
        ..CompilerLimits::V1
    };
    let (result, usage) = with_test_meter(limits, source, |meter, _| {
        lower_with_meter(source, &lexed, &parsed.tree, meter)
    });
    assert_eq!(result.unwrap_err(), budget(limits));
    assert_eq!(usage.diagnostics, 0);
    let limits = CompilerLimits {
        diagnostics: 1,
        ..limits
    };
    let (result, usage) = with_test_meter(limits, source, |meter, _| {
        lower_with_meter(source, &lexed, &parsed.tree, meter)
    });
    let result = result.unwrap();
    assert_eq!(usage.diagnostics, 1);
    let diagnostic = &result.diagnostics[0];
    assert_eq!(diagnostic.code, "missing-import-alias");
    assert_eq!(diagnostic.fixits[0].edits[0].replacement, " as data");
    assert_eq!(
        diagnostic.fixits[0].edits[0].span,
        Span::new(source.len() as u32, source.len() as u32)
    );
}

#[test]
fn cancellation_between_arena_insertions_preserves_the_completed_prefix() {
    let lexed = crate::syntax::lex("").unwrap();
    let parsed = crate::syntax::parse("").unwrap();
    let (result, usage) = with_test_meter(CompilerLimits::V1, "", |meter, control| {
        let mut lowerer = Lowerer::new("", &lexed, &parsed.tree, meter)?;
        let expr = lowerer.alloc_expr(ExprKind::Int(7), Span::new(0, 0))?;
        control.cancel_handle().cancel();
        let error = lowerer
            .alloc_expr(ExprKind::Int(8), Span::new(0, 0))
            .unwrap_err();
        assert_eq!(lowerer.module.exprs.len(), 1);
        assert!(matches!(lowerer.module.expr(expr).kind, ExprKind::Int(7)));
        assert!(lowerer.diagnostics.is_empty());
        Err::<(), _>(error)
    });
    assert_eq!(result.unwrap_err(), CompilerError::Cancelled);
    assert_eq!(
        usage,
        CompilerUsage {
            work: 1,
            storage: 160,
            ..CompilerUsage::default()
        }
    );
}
