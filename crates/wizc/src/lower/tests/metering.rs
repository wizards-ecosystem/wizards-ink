use crate::ast::{BinOp, ClosureId, ExprId, ExprKind, Item, ItemId};
use crate::compiler_control::{ACCOUNTING_VERSION, CompilerError, CompilerLimits, CompilerUsage};
use crate::db::phase::with_test_meter;
use crate::lower::build::push;
use crate::lower::{Lowerer, lower_with_meter, text, walk};
use crate::span::Span;
use crate::syntax::tree::Child;

fn budget(limits: CompilerLimits) -> CompilerError {
    CompilerError::BudgetExceeded {
        accounting_version: ACCOUNTING_VERSION,
        limits,
    }
}

fn seed_finished_children(
    lowerer: &mut Lowerer<'_, '_, '_>,
    count: usize,
) -> Result<(), CompilerError> {
    lowerer.meter.nodes(1)?;
    push(
        lowerer.meter,
        &mut lowerer.completed,
        &mut lowerer.capacity.completed,
        walk::Built::Expr(ExprId(91)),
    )?;
    for _ in 0..count {
        lowerer.meter.nodes(1)?;
        push(
            lowerer.meter,
            &mut lowerer.completed,
            &mut lowerer.capacity.completed,
            walk::Built::Stmt(None),
        )?;
    }
    Ok(())
}

#[test]
fn empty_lowering_charges_its_root_visit_eof_child_and_result_owners() {
    let work = 2 + u64::from(cfg!(debug_assertions));
    let lexed = crate::syntax::lex("").unwrap();
    let parsed = crate::syntax::parse("").unwrap();
    assert_eq!(
        parsed.tree.node(parsed.tree.root).children,
        [Child::Token(0)]
    );
    for extra in [0, 1] {
        let limits = CompilerLimits {
            work: work + extra,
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
                work,
                storage: 128,
                ..CompilerUsage::default()
            }
        );
    }
    for limits in [
        CompilerLimits {
            work: work - 1,
            storage: 128,
            ..CompilerLimits::V1
        },
        CompilerLimits {
            work,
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
                    return_type: None,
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
    let source = "fn f() {\n    let x = (1,)\n}\n";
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
    assert_eq!(diagnostic.code, "one-tuple");
    assert_eq!(diagnostic.span.text(source), "(1,)");
}

#[test]
fn cancellation_between_arena_insertions_preserves_the_completed_prefix() {
    let lexed = crate::syntax::lex("").unwrap();
    let parsed = crate::syntax::parse("").unwrap();
    let (result, usage) = with_test_meter(CompilerLimits::V1, "", |meter, control| {
        let mut lowerer = Lowerer::new("", &lexed, &parsed.tree, meter)?;
        let expr = lowerer.alloc_expr(
            ExprKind::Int(crate::numeric::Exact::from_i64(7)),
            Span::new(0, 0),
        )?;
        control.cancel_handle().cancel();
        let error = lowerer
            .alloc_expr(
                ExprKind::Int(crate::numeric::Exact::from_i64(8)),
                Span::new(0, 0),
            )
            .unwrap_err();
        assert_eq!(lowerer.module.exprs.len(), 1);
        assert!(
            matches!(lowerer.module.expr(expr).kind, ExprKind::Int(value) if value == crate::numeric::Exact::from_i64(7))
        );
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

#[test]
fn draining_children_matches_copied_lowering_and_removes_only_temporary_storage() {
    for (source, valid) in [
        ("", true),
        ("fn f() { 1 + (2 * 3) }", true),
        ("fn f() {\nlet (a,b) = (1,2)\n[a,b,3,4,5]\n}", true),
        (
            "fn f() {\nlet g = fn(x: Int) -> Int { x + 1 }\n\"value {g(2)}\"\n}",
            true,
        ),
        ("fn f() { match 1 { 1 => 2, _ => 3 } }", true),
        ("fn f() { let x = ; f(1, @) }", false),
    ] {
        let lexed = crate::syntax::lex(source).unwrap();
        let parsed = crate::syntax::parse(source).unwrap();
        if valid {
            assert!(
                lexed.diagnostics.is_empty(),
                "{source}: {:?}",
                lexed.diagnostics
            );
            assert!(
                parsed.diagnostics.is_empty(),
                "{source}: {:?}",
                parsed.diagnostics
            );
        } else {
            assert!(!lexed.diagnostics.is_empty() || !parsed.diagnostics.is_empty());
        }
        let run = |copied: bool| {
            with_test_meter(CompilerLimits::V1, source, |meter, _| {
                let mut lowerer = Lowerer::new(source, &lexed, &parsed.tree, meter)?;
                lowerer.copied_children_storage = copied.then_some(0);
                lowerer.module_from(parsed.tree.root, 0)?;
                let removed = lowerer.copied_children_storage.unwrap_or(0);
                Ok((lowerer.module, lowerer.diagnostics, removed))
            })
        };
        let (new, new_usage) = run(false);
        let (old, old_usage) = run(true);
        let (new, new_diagnostics, _) = new.unwrap();
        let (old, old_diagnostics, removed) = old.unwrap();
        assert_eq!(format!("{:?}", new.items), format!("{:?}", old.items));
        assert_eq!(format!("{:?}", new.exprs), format!("{:?}", old.exprs));
        assert_eq!(format!("{:?}", new.pats), format!("{:?}", old.pats));
        assert_eq!(format!("{:?}", new.types), format!("{:?}", old.types));
        assert_eq!(new_diagnostics, old_diagnostics);
        if source.contains("let g") {
            assert!(
                new.exprs
                    .iter()
                    .any(|expr| matches!(expr.kind, ExprKind::Closure { .. }))
            );
        }
        for (index, expr) in new.exprs.iter().enumerate() {
            let id = ExprId(index as u32);
            assert_eq!(new.cut_short(id), old.cut_short(id));
            if matches!(expr.kind, ExprKind::Closure { .. }) {
                let closure = new.closure_id(id);
                assert_eq!(closure, old.closure_id(id));
                assert_eq!(new.closure_expr(closure), old.closure_expr(closure));
            }
        }
        assert_eq!(new_usage.work, old_usage.work);
        assert_eq!(new_usage.storage + removed, old_usage.storage);
        let mut adjusted = old_usage;
        adjusted.storage -= removed;
        assert_eq!(new_usage, adjusted);
    }
}

#[test]
fn detached_children_restore_prefix_and_capacity_on_success_error_and_cancellation() {
    use walk::{Built, FinishFault, Input, Role};
    let lexed = crate::syntax::lex("").unwrap();
    let parsed = crate::syntax::parse("").unwrap();
    for count in [0, 1, 3, 64] {
        let (_, setup) = with_test_meter(CompilerLimits::V1, "", |meter, _| {
            let mut lowerer = Lowerer::new("", &lexed, &parsed.tree, meter)?;
            seed_finished_children(&mut lowerer, count)
        });
        for fault in 0..3 {
            let limits = CompilerLimits {
                work: if fault == 1 {
                    setup.work + count as u64
                } else {
                    10000
                },
                ..CompilerLimits::V1
            };
            let (result, _) = with_test_meter(limits, "", |meter, control| {
                let mut lowerer = Lowerer::new("", &lexed, &parsed.tree, meter)?;
                seed_finished_children(&mut lowerer, count)?;
                let logical_capacity = lowerer.capacity.completed;
                let capacity = lowerer.completed.capacity();
                let pointer = lowerer.completed.as_ptr();
                if fault == 2 {
                    lowerer.finish_fault = Some(FinishFault::Cancel(control.cancel_handle()));
                }
                let result = lowerer.finish_completed(
                    Input {
                        role: Role::Block,
                        node: Some(parsed.tree.root),
                        span: Span::new(0, 0),
                    },
                    1,
                );
                assert_eq!(lowerer.completed.len(), 1);
                assert!(matches!(lowerer.completed[0], Built::Expr(ExprId(91))));
                assert_eq!(lowerer.completed.capacity(), capacity);
                assert_eq!(lowerer.completed.as_ptr(), pointer);
                assert_eq!(lowerer.capacity.completed, logical_capacity);
                match (fault, result) {
                    (0, Ok(Built::Block(block))) => assert!(block.statements.is_empty()),
                    (1, Err(error)) => assert_eq!(error, budget(limits)),
                    (2, Err(error)) => assert_eq!(error, CompilerError::Cancelled),
                    _ => panic!("unexpected finish result"),
                }
                Ok(())
            });
            if fault == 0 {
                result.unwrap();
            } else {
                assert!(result.is_err());
            }
        }
    }
}

#[test]
fn invalid_tail_and_panic_discard_the_unpublished_lowerer() {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use walk::{FinishFault, Input, Role};
    let lexed = crate::syntax::lex("").unwrap();
    let parsed = crate::syntax::parse("").unwrap();
    let input = Input {
        role: Role::Block,
        node: Some(parsed.tree.root),
        span: Span::new(0, 0),
    };
    let (result, _) = with_test_meter(CompilerLimits::V1, "", |meter, _| {
        let mut lowerer = Lowerer::new("", &lexed, &parsed.tree, meter)?;
        assert!(matches!(
            lowerer.finish_completed(input, 1),
            Err(CompilerError::Invalidated)
        ));
        assert!(lowerer.completed.is_empty());
        Ok(())
    });
    assert!(matches!(result, Err(CompilerError::Invalidated)));
    let panic = catch_unwind(AssertUnwindSafe(|| {
        with_test_meter(CompilerLimits::V1, "", |meter, _| {
            let mut lowerer = Lowerer::new("", &lexed, &parsed.tree, meter)?;
            seed_finished_children(&mut lowerer, 64)?;
            lowerer.finish_fault = Some(FinishFault::Panic);
            lowerer.finish_completed(input, 1).map(|_| ())
        })
    }));
    assert!(panic.is_err());
    assert!(crate::lower::lower("fn f() { 1 }").is_ok());
}

#[test]
fn nonempty_dependency_lowering_has_exact_work_and_storage_boundaries() {
    for source in [
        "fn f() {\nlet x = 1\nlet g = fn(y: Int) { y + x }\ng(second: 2, first: 1)\n}",
        "fn f() { let x = ; f(1, @) }",
    ] {
        let lexed = crate::syntax::lex(source).unwrap();
        let parsed = crate::syntax::parse(source).unwrap();
        let run = |limits| {
            with_test_meter(limits, source, |meter, _| {
                lower_with_meter(source, &lexed, &parsed.tree, meter)
            })
        };
        let (result, usage) = run(CompilerLimits::V1);
        let expected = result.unwrap();
        for limits in [
            CompilerLimits {
                work: usage.work,
                storage: usage.storage,
                ..CompilerLimits::V1
            },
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
            let (result, actual) = run(limits);
            if limits.work == usage.work && limits.storage == usage.storage {
                let actual_result = result.unwrap();
                assert_eq!(
                    format!("{:?}", actual_result.module),
                    format!("{:?}", expected.module)
                );
                assert_eq!(actual_result.diagnostics, expected.diagnostics);
                assert_eq!(actual, usage);
            } else {
                assert_eq!(result.unwrap_err(), budget(limits));
            }
        }
        if source.contains("second:") {
            let args = expected
                .module
                .exprs
                .iter()
                .find_map(|expr| match &expr.kind {
                    ExprKind::Call { args, .. } if args.len() == 2 => Some(args),
                    _ => None,
                })
                .unwrap();
            assert_eq!(
                args.iter()
                    .map(|arg| arg.label.as_ref().unwrap().text.as_str())
                    .collect::<Vec<_>>(),
                ["second", "first"]
            );
            assert!(matches!(
                expected.module.expr(args[0].value).kind,
                ExprKind::Int(value) if value == crate::numeric::Exact::from_i64(2)
            ));
            assert!(matches!(
                expected.module.expr(args[1].value).kind,
                ExprKind::Int(value) if value == crate::numeric::Exact::from_i64(1)
            ));
        }
    }
}

#[test]
fn refused_operands_are_retained_with_exact_lowering_budget_boundaries() {
    let cases = [
        (
            include_str!(
                "../../../tests/fixtures/embedded/syntax-errors/faucet/recovery_operands-01.wzi"
            ),
            (10, 14),
        ),
        (
            include_str!(
                "../../../tests/fixtures/embedded/syntax-errors/faucet/recovery_linearity-01.wzi"
            ),
            (2, 2),
        ),
        (
            include_str!(
                "../../../tests/fixtures/embedded/syntax-errors/faucet/recovery_determinism-01.wzi"
            ),
            (1, 1),
        ),
        (
            include_str!(
                "../../../tests/fixtures/embedded/syntax-errors/faucet/recovery_tasks-01.wzi"
            ),
            (1, 1),
        ),
        (
            include_str!(
                "../../../tests/fixtures/embedded/syntax-errors/faucet/bit_assignment-01.wzi"
            ),
            (13, 18),
        ),
    ];
    for (source, expected) in cases {
        let lexed = crate::syntax::lex(source).unwrap();
        let parsed = crate::syntax::parse(source).unwrap();
        let run = |limits| {
            with_test_meter(limits, source, |meter, _| {
                lower_with_meter(source, &lexed, &parsed.tree, meter)
            })
        };
        let (result, usage) = run(CompilerLimits::V1);
        let module = result.unwrap().module;
        let marks: Vec<_> = module
            .exprs
            .iter()
            .filter_map(|expr| match &expr.kind {
                ExprKind::Missing(children) => Some(children.len()),
                _ => None,
            })
            .collect();
        assert_eq!((marks.len(), marks.iter().sum::<usize>()), expected);
        if source.contains("fn comparison_and") {
            let operators: Vec<_> = module
                .exprs
                .iter()
                .filter_map(|expr| match expr.kind {
                    ExprKind::Binary { op, .. } => {
                        let written = expr.span.text(source);
                        assert!(!written.contains("&=") && !written.contains("|="));
                        Some(op)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(
                operators,
                [
                    BinOp::BitAnd,
                    BinOp::BitOr,
                    BinOp::Eq,
                    BinOp::BitAnd,
                    BinOp::Eq,
                    BinOp::BitOr
                ]
            );
        }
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
            let (result, actual) = run(limits);
            if success {
                assert_eq!(result.unwrap().module.exprs.len(), module.exprs.len());
                assert_eq!(actual, usage);
            } else {
                assert_eq!(result.unwrap_err(), budget(limits));
            }
        }
        let (result, _) = with_test_meter(CompilerLimits::V1, source, |meter, control| {
            control.cancel_handle().cancel();
            lower_with_meter(source, &lexed, &parsed.tree, meter)
        });
        assert_eq!(result.unwrap_err(), CompilerError::Cancelled);
    }
}
