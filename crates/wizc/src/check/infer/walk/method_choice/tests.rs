use super::*;

use std::fmt;

use crate::ast::{self, ExprKind};
use crate::check::infer::CheckerInput;
use crate::check::infer::primitives::{ordinal_in, plural_in};
use crate::check::infer::probes::ProbeViability;
use crate::check::infer::resources::TableStorage;
use crate::check::infer::tests::append_expr;
use crate::check::infer::walk::methods::MethodInput;
use crate::check::infer::walk::probes::CallInput;
use crate::check::world::{TypeDef, World};
use crate::check::{ModuleId, ModuleTables};
use crate::compiler_control::{CompilerControl, CompilerError, CompilerLimits};

#[test]
fn diagnostic_rendering_waits_for_suppression_and_admission() {
    struct MustNotRender;
    impl fmt::Display for MustNotRender {
        fn fmt(&self, _: &mut fmt::Formatter<'_>) -> fmt::Result {
            panic!("suppressed or refused diagnostic text must not render");
        }
    }
    let world = World::new();
    let mut ast = ast::Module::default();
    let missing = append_expr(&mut ast, ExprKind::Missing(Vec::new()));
    for diagnostics in [0, 1] {
        let budget = CompilerControl::new(
            CompilerLimits {
                diagnostics,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let storage = TableStorage::default();
        let mut checker = Checker::new(CheckerInput {
            budget: &budget,
            world: &world,
            module_id: ModuleId(0),
            ast: &ast,
            const_tys: &[],
            tables: ModuleTables::default(),
            table_storage: &storage,
            generic_names: vec![],
            param_bounds: vec![],
        })
        .unwrap();
        checker.push_body(missing, Ty::Int, false).unwrap();
        checker
            .error(
                "cannot-infer",
                ast.expr(missing).span,
                format_args!("{MustNotRender}"),
            )
            .unwrap();
        assert!(checker.tables.diagnostics.is_empty());
        assert_eq!(budget.usage().diagnostics, 0);
        checker
            .error_with("cannot-infer", ast.expr(missing).span, |_| {
                panic!("suppressed diagnostic builders must not run")
            })
            .unwrap();
        if diagnostics == 0 {
            let error = checker
                .error(
                    "fixture",
                    ast.expr(missing).span,
                    format_args!("{MustNotRender}"),
                )
                .unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(budget.poll(), Err(error));
            assert!(checker.tables.diagnostics.is_empty());
        } else {
            checker
                .error("fixture", ast.expr(missing).span, format_args!("λ {}", 3))
                .unwrap();
            assert_eq!(checker.tables.diagnostics.len(), 1);
            assert_eq!(checker.tables.diagnostics[0].message, "λ 3");
        }
        assert_eq!(budget.usage().diagnostics, diagnostics);
        checker.assert_settled();
    }
}

#[test]
fn scalar_message_helpers_separate_conversion_from_copied_digits() {
    for (ordinal, work, storage, expected) in [(false, 11, 8, "2 pieces"), (true, 6, 4, "11th")] {
        for (work_limit, storage_limit, succeeds) in [
            (work, storage, true),
            (work - 1, storage, false),
            (work, storage - 1, false),
        ] {
            let meter = CompilerControl::new(
                CompilerLimits {
                    work: work_limit,
                    storage: storage_limit,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            let result = if ordinal {
                ordinal_in(&meter, 11)
            } else {
                plural_in(&meter, 2, "piece")
            };
            if succeeds {
                assert_eq!(result.unwrap(), expected);
                assert_eq!(meter.usage().work, work);
                assert_eq!(meter.usage().storage, storage);
            } else {
                let error = result.unwrap_err();
                assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
                assert_eq!(meter.poll(), Err(error));
            }
            assert_eq!(meter.usage().diagnostics, 0);
        }
    }
}

#[test]
fn parameter_and_missing_field_messages_keep_declaration_order() {
    let module = crate::project::analyze_source(
        "main",
        "main.wzi",
        "struct Pair { left: Int, right: Int }\nfn combine(left: Int, right: Int) -> Int { left + right }\nfn main() { let _ = combine(wrong: 1)\nlet _ = Pair(left: 2) }".to_owned(),
    ).unwrap();
    assert!(module.syntax_diagnostics().is_empty());
    let checked =
        crate::check::check_program(&[("main".to_owned(), &module.lowered.module)], 0).unwrap();
    let messages: Vec<_> = checked
        .tables(checked.entry)
        .diagnostics
        .iter()
        .filter(|diagnostic| {
            matches!(
                diagnostic.code,
                "unknown-label" | "missing-arg" | "missing-fields"
            )
        })
        .map(|diagnostic| (diagnostic.code, diagnostic.message.as_str()))
        .collect();
    assert_eq!(
        messages,
        vec![
            (
                "unknown-label",
                "no parameter named `wrong`. Parameters are: left, right"
            ),
            ("missing-arg", "missing argument `left`"),
            ("missing-arg", "missing argument `right`"),
            ("missing-fields", "`Pair` is missing: right"),
        ]
    );
}

#[test]
fn ambiguous_method_projection_preserves_fixit_order_and_diagnostic_quota() {
    let module = crate::project::analyze_source(
        "main", "main.wzi",
        "struct Holder { act: fn(Int) -> Int }\nfn act(_holder: Holder, value: Int) -> Int { value }\nfn main() {}".to_owned(),
    ).unwrap();
    let checked =
        crate::check::check_program(&[("main".to_owned(), &module.lowered.module)], 0).unwrap();
    assert!(!checked.has_errors());
    let target = checked.world.module(checked.entry).values["act"].fns()[0];
    let Some(TypeDef::Struct(holder)) = checked.world.declared_type(checked.entry, "Holder") else {
        panic!("the fixture declares Holder");
    };
    let mut ast = module.lowered.module.clone();
    let base = append_expr(&mut ast, ExprKind::Name("h".to_owned()));
    ast.exprs[base.0 as usize].span = Span::new(0, 1);
    let arg = append_expr(&mut ast, ExprKind::Int(crate::numeric::Exact::from_i64(1)));
    ast.exprs[arg.0 as usize].span = Span::new(6, 7);
    let expr = append_expr(&mut ast, ExprKind::Missing(Vec::new()));
    ast.exprs[expr.0 as usize].span = Span::new(0, 8);

    for optional in [false, true] {
        for diagnostics in [0, 1] {
            let budget = CompilerControl::new(
                CompilerLimits {
                    diagnostics,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            let storage = TableStorage::default();
            let mut checker = Checker::new(CheckerInput {
                budget: &budget,
                world: &checked.world,
                module_id: checked.entry,
                ast: &ast,
                const_tys: &checked.const_tys,
                tables: ModuleTables::default(),
                table_storage: &storage,
                generic_names: vec![],
                param_bounds: vec![],
            })
            .unwrap();
            checker.push_body(expr, Ty::Int, false).unwrap();
            let result = Walk::run(&mut checker, |walk| {
                walk.next(move |checker, walk| {
                    let scope = walk.transaction(checker, false)?;
                    let state = Method {
                        input: MethodInput {
                            call: CallInput {
                                expr,
                                args: std::rc::Rc::from(vec![ast::Arg {
                                    label: None,
                                    value: arg,
                                    by_ref: false,
                                    base: false,
                                }]),
                                span: Span::new(0, 8),
                            },
                            base,
                            name: ast::Name {
                                text: "act".to_owned(),
                                span: Span::new(2, 5),
                            },
                            syntax: MethodSyntax {
                                optional,
                                access_span: Some(Span::new(1, 2)),
                                open_paren_span: Some(Span::new(5, 6)),
                            },
                            expected: None,
                        },
                        map_place: None,
                        scope,
                        base_diagnostics: 0,
                        receiver_ty: Ty::Struct(holder, vec![]),
                        field_allowed: true,
                        candidates: vec![CallTarget::Fn(target)],
                    };
                    let viable = || ProbeOutcome {
                        viability: ProbeViability::Viable,
                        missing: false,
                        used: vec![],
                    };
                    walk.method_choice(
                        checker,
                        state,
                        Some((
                            0,
                            Ty::Fn(
                                vec![Ty::Int],
                                Box::new(Ty::Int),
                                crate::check::types::Row::free(),
                            ),
                        )),
                        Some(&viable()),
                        &[(CallTarget::Fn(target), viable())],
                    )
                })
            });
            if diagnostics == 0 {
                let error = result.unwrap_err();
                assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
                assert_eq!(budget.poll(), Err(error));
                assert!(checker.tables.diagnostics.is_empty());
            } else {
                assert_eq!(result.unwrap(), Ty::Error);
                assert_eq!(checker.tables.diagnostics.len(), 1);
                let diagnostic = &checker.tables.diagnostics[0];
                assert_eq!(diagnostic.code, "ambiguous-call");
                assert_eq!(diagnostic.span, Span::new(2, 5));
                let mut expected = "`act` is both a field of Holder holding `fn(Int) -> Int` and an in-scope function taking Holder first".to_owned();
                if optional {
                    expected
                        .push_str(". Choose one inside a `match` so `None` still short-circuits");
                    assert!(diagnostic.fixits.is_empty());
                } else {
                    assert_eq!(diagnostic.fixits.len(), 2);
                    assert_eq!(diagnostic.fixits[0].message, "call the field");
                    assert_eq!(diagnostic.fixits[1].message, "call the function");
                    assert_eq!(diagnostic.fixits[0].edits.len(), 2);
                    assert_eq!(diagnostic.fixits[1].edits.len(), 4);
                    assert!(
                        diagnostic
                            .fixits
                            .iter()
                            .all(|fixit| fixit.applicability == Applicability::MaybeIncorrect)
                    );
                    assert_eq!(
                        crate::diagnostics::apply("h.act(1)", &diagnostic.fixits[0].edits)
                            .unwrap()
                            .as_deref(),
                        Some("(h.act)(1)")
                    );
                    assert_eq!(
                        crate::diagnostics::apply("h.act(1)", &diagnostic.fixits[1].edits)
                            .unwrap()
                            .as_deref(),
                        Some("act(h, 1)")
                    );
                }
                assert_eq!(diagnostic.message, expected);
            }
            assert_eq!(budget.usage().diagnostics, diagnostics);
            checker.assert_settled();
        }
    }
}
