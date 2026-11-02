use super::*;

use std::rc::Rc;

use crate::ast::{self, PatId};
use crate::check::infer::resources::{self, TableStorage};
use crate::check::infer::tests::{append_expr, mutate, with_pair};
use crate::check::infer::{CallReceiver, CheckerInput};
use crate::check::world::World;
use crate::check::{CallTarget, ModuleTables, PatRes};
use crate::compiler_control::{CompilerControl, CompilerProfile};

fn nested_probe(walk: &mut Walk<'_>, depth: usize) {
    if depth == 0 {
        walk.next(|checker, _| {
            checker.mark_used(0, 0).unwrap();
            checker
                .probes
                .test_candidate_mut()
                .as_mut()
                .unwrap()
                .missing = true;

            Ok(())
        })
        .unwrap();
    } else {
        walk.probe(
            move |walk| {
                nested_probe(walk, depth - 1);
                Ok(())
            },
            move |checker, _, outcome| {
                assert_eq!(outcome.missing, depth == 1);
                assert_eq!(outcome.is_possible(), depth != 1);
                assert!(!checker.body().locals[0].used);
                Ok(())
            },
        )
        .unwrap();
    }
}

fn append_pattern(ast: &mut ast::Module, kind: ast::PatKind) -> PatId {
    let pat = PatId(ast.pats.len() as u32);
    ast.pats.push(ast::Pat {
        kind,
        span: Span::new(pat.0, pat.0 + 1),
    });
    pat
}

fn binding_pattern(ast: &mut ast::Module, name: &str) -> PatId {
    append_pattern(
        ast,
        ast::PatKind::Path {
            segments: vec![ast::Name {
                text: name.to_owned(),
                span: Span::new(0, 1),
            }],
            args: None,
        },
    )
}

#[test]
fn suspended_transactions_restore_all_state_after_early_completion_and_unwind() {
    for unwind in [false, true] {
        for after in 0..6 {
            with_pair(|checker, untouched| {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    Walk::run_empty(checker, |walk| {
                        walk.next(move |checker, walk| {
                            walk.transaction(checker, true).unwrap();
                            if unwind {
                                walk.probe(
                                    |walk| {
                                        walk.next(|_, _| panic!("suspended candidate")).unwrap();
                                        Ok(())
                                    },
                                    |_, _, _| panic!("an unwound probe cannot finish"),
                                )
                                .unwrap();
                            }
                            for step in (0..=after).rev() {
                                walk.next(move |checker, walk| {
                                    let inner = walk.transaction(checker, true).unwrap();
                                    mutate(checker, step);
                                    walk.commit(checker, inner).unwrap();

                                    Ok(())
                                })
                                .unwrap();
                            }

                            Ok(())
                        })
                        .unwrap();

                        Ok(())
                    })
                    .unwrap();
                }));
                assert_eq!(result.is_err(), unwind);
                checker.assert_same(untouched);
            });
        }
    }
}

#[test]
fn deep_suspended_candidate_scopes_restore_history_on_a_default_thread() {
    std::thread::spawn(|| {
        with_pair(|checker, untouched| {
            Walk::run_empty(checker, |walk| {
                walk.probe(
                    |walk| {
                        walk.next(|checker, walk| {
                            let probe = checker.probes.test_candidate_mut().as_mut().unwrap();
                            probe.tainted_audit.extend(0..4096);
                            probe.tainted_expr_tys.extend(0..4096);
                            let audit = probe.tainted_audit.as_ptr();
                            let types = probe.tainted_expr_tys.as_ptr();
                            walk.next(move |checker, _| {
                                let probe = checker.probes.test_candidate().unwrap();
                                assert_eq!(probe.tainted_audit.as_ptr(), audit);
                                assert_eq!(probe.tainted_expr_tys.as_ptr(), types);
                                assert!(!probe.missing);

                                Ok(())
                            })
                            .unwrap();
                            nested_probe(walk, 8_192);

                            Ok(())
                        })
                        .unwrap();

                        Ok(())
                    },
                    |_, _, outcome| {
                        assert!(outcome.is_possible());
                        Ok(())
                    },
                )
                .unwrap();

                Ok(())
            })
            .unwrap();
            checker.assert_same(untouched);
        });
    })
    .join()
    .unwrap();
}

#[test]
fn body_inference_retains_shared_terms_until_final_tables() {
    let module = crate::project::analyze_source(
        "main",
        "main.wzi",
        "fn main() {\nlet a = (1, 2)\nlet b = (a, a)\nlet c = (b, b)\nlet _ = c\n}".to_owned(),
    )
    .unwrap();
    assert!(module.syntax_diagnostics().is_empty());
    let checked =
        crate::check::check_program(&[("main".to_owned(), &module.lowered.module)], 0).unwrap();
    assert!(!checked.has_errors());
    let root = checked
        .world
        .fns
        .iter()
        .find(|info| info.name == "main")
        .unwrap()
        .body;
    let budget = CompilerControl::new(CompilerProfile::default());
    let storage = TableStorage::default();
    let mut checker = Checker::new(CheckerInput {
        budget: &budget,
        world: &checked.world,
        module_id: checked.entry,
        ast: &module.lowered.module,
        const_tys: &checked.const_tys,
        tables: ModuleTables::default(),
        table_storage: &storage,
        generic_names: vec![],
        param_bounds: vec![],
    })
    .unwrap();
    checker.push_body(root, Ty::unit(), false).unwrap();
    checker.infer_expr(root, None).unwrap();
    assert_eq!(checker.unifier.shared_term_count(), 4);
    assert!(
        checker
            .expr_tys
            .iter()
            .all(|(_, ty)| !matches!(ty, Ty::Tuple(_) | Ty::List(_)))
    );
    assert!(checker.expr_tys.iter().any(|(_, ty)| {
        let shallow = checker.shallow(ty).unwrap();
        matches!(&shallow, Ty::Tuple(children) if matches!(&children[..], [Ty::Var(a), Ty::Var(b)] if a == b))
    }));
    checker.pop_body().unwrap();
    let tables = checker.finish().unwrap();
    assert_eq!(tables, *checked.tables(checked.entry));
}

#[test]
fn deep_nominal_constructors_and_payload_patterns_use_continuations() {
    std::thread::spawn(|| {
        let module = crate::project::analyze_source(
            "main",
            "main.wzi",
            "enum Chain {\nEnd\nNext(Link)\n}\nstruct Link { value: Chain }\nfn main() {}"
                .to_owned(),
        )
        .unwrap();
        assert!(
            module.syntax_diagnostics().is_empty(),
            "{:?}",
            module.syntax_diagnostics()
        );
        let checked =
            crate::check::check_program(&[("main".to_owned(), &module.lowered.module)], 0).unwrap();
        assert!(
            checked.tables(checked.entry).diagnostics.is_empty(),
            "{:?}",
            checked.tables(checked.entry).diagnostics
        );
        let mut ast = module.lowered.module.clone();
        let chain = append_expr(&mut ast, ExprKind::Name("Chain".to_owned()));
        let link = append_expr(&mut ast, ExprKind::Name("Link".to_owned()));
        let name = |text: &str| ast::Name {
            text: text.to_owned(),
            span: Span::new(0, 1),
        };
        let mut root = append_expr(
            &mut ast,
            ExprKind::Field {
                base: chain,
                name: name("End"),
                optional: false,
            },
        );
        let mut pattern = append_pattern(
            &mut ast,
            ast::PatKind::Path {
                segments: vec![name("Chain"), name("End")],
                args: None,
            },
        );
        for _ in 0..8_192 {
            root = append_expr(
                &mut ast,
                ExprKind::Call {
                    callee: link,
                    type_args: vec![],
                    args: vec![ast::Arg {
                        label: Some(name("value")),
                        value: root,
                        by_ref: false,
                        base: false,
                    }],
                },
            );
            root = append_expr(
                &mut ast,
                ExprKind::MethodCall {
                    base: chain,
                    name: name("Next"),
                    type_args: vec![],
                    args: vec![ast::Arg {
                        label: None,
                        value: root,
                        by_ref: false,
                        base: false,
                    }],
                    optional: false,
                    access_span: None,
                    open_paren_span: None,
                },
            );
            pattern = append_pattern(
                &mut ast,
                ast::PatKind::Path {
                    segments: vec![name("Link")],
                    args: Some(ast::PatArgs {
                        args: vec![ast::PatArg {
                            label: Some(name("value")),
                            pat: pattern,
                        }],
                        rest: false,
                    }),
                },
            );
            pattern = append_pattern(
                &mut ast,
                ast::PatKind::Path {
                    segments: vec![name("Chain"), name("Next")],
                    args: Some(ast::PatArgs {
                        args: vec![ast::PatArg {
                            label: None,
                            pat: pattern,
                        }],
                        rest: false,
                    }),
                },
            );
        }
        let budget = CompilerControl::new(CompilerProfile::default());
        let table_storage = TableStorage::default();
        let tables = ModuleTables::default();
        let mut checker = Checker::new(CheckerInput {
            budget: &budget,
            world: &checked.world,
            module_id: checked.entry,
            ast: &ast,
            const_tys: &checked.const_tys,
            tables,
            table_storage: &table_storage,
            generic_names: vec![],
            param_bounds: vec![],
        })
        .unwrap();
        checker.push_body(root, Ty::unit(), false).unwrap();
        let ty = checker.infer_expr(root, None).unwrap();
        assert!(matches!(checker.shallow(&ty).unwrap(), Ty::Enum(..)));
        assert_eq!(checker.tables.call_resolutions.len(), 16_384);
        checker.bind_pattern(pattern, &ty, None).unwrap();
        assert_eq!(checker.tables.pattern_resolutions.len(), 16_385);
        assert_eq!(checker.pat_tys.len(), 16_385);
        assert!(
            checker.tables.diagnostics.is_empty(),
            "{:?}",
            checker.tables.diagnostics
        );
        checker.assert_settled();
    })
    .join()
    .unwrap();
}

#[test]
fn deep_pattern_alternatives_share_bindings_and_marked_paths_keep_order() {
    std::thread::spawn(|| {
        let mut world = World::new();
        let mut ast = ast::Module::default();
        let body = append_expr(&mut ast, ExprKind::Int(crate::numeric::Exact::from_i64(1)));
        let first = binding_pattern(&mut ast, "first");
        let mut root = first;
        for _ in 0..8_192 {
            let alternative = binding_pattern(&mut ast, "first");
            root = append_pattern(&mut ast, ast::PatKind::Or(vec![root, alternative]));
        }
        let second = binding_pattern(&mut ast, "second");
        let third = binding_pattern(&mut ast, "third");
        let mut marked = append_pattern(&mut ast, ast::PatKind::Tuple(vec![second, third]));
        for _ in 0..20_000 {
            marked = append_pattern(&mut ast, ast::PatKind::Tuple(vec![marked]));
        }
        let module = world.register_module("main", &ast, &mut Vec::new());
        let budget = CompilerControl::new(CompilerProfile::default());
        let table_storage = TableStorage::default();
        let tables = ModuleTables::default();
        let mut checker = Checker::new(CheckerInput {
            budget: &budget,
            world: &world,
            module_id: module,
            ast: &ast,
            const_tys: &[],
            tables,
            table_storage: &table_storage,
            generic_names: vec![],
            param_bounds: vec![],
        })
        .unwrap();
        checker.push_body(body, Ty::Int, false).unwrap();
        checker.bind_pattern(root, &Ty::Int, None).unwrap();
        assert_eq!(checker.body().locals.len(), 1);
        assert_eq!(checker.pat_tys.len(), 16_385);
        assert!(
            checker
                .tables
                .pattern_resolutions
                .values()
                .all(|value| *value == PatRes::Binding(0))
        );
        checker.mark_pattern(marked, None).unwrap();
        assert_eq!(
            checker.current_scope_bindings().unwrap(),
            [
                ("first".to_owned(), resources::ScopeBinding::Local(0)),
                ("second".to_owned(), resources::ScopeBinding::Local(1)),
                ("third".to_owned(), resources::ScopeBinding::Local(2))
            ]
        );
        assert!(checker.tables.diagnostics.is_empty());
        checker.assert_settled();
    })
    .join()
    .unwrap();
}

#[test]
fn deep_function_value_and_method_calls_use_one_driver_on_a_default_thread() {
    std::thread::spawn(|| {
        let module = crate::project::analyze_source(
            "main",
            "main.wzi",
            "fn identity(value: Int) -> Int { value }\nfn main() {}".to_owned(),
        )
        .unwrap();
        assert!(module.syntax_diagnostics().is_empty());
        let checked =
            crate::check::check_program(&[("main".to_owned(), &module.lowered.module)], 0).unwrap();
        assert!(checked.tables(checked.entry).diagnostics.is_empty());
        let target = checked.world.module(checked.entry).values["identity"].fns()[0];
        let mut ast = module.lowered.module.clone();
        let function = append_expr(&mut ast, ExprKind::Name("identity".to_owned()));
        let value = append_expr(&mut ast, ExprKind::Name("stored".to_owned()));
        let mut root = append_expr(&mut ast, ExprKind::Int(crate::numeric::Exact::from_i64(1)));
        for depth in 0..12_000 {
            root = append_expr(
                &mut ast,
                if depth % 3 == 2 {
                    ExprKind::MethodCall {
                        base: root,
                        name: ast::Name {
                            text: "identity".to_owned(),
                            span: Span::new(0, 1),
                        },
                        type_args: vec![],
                        args: vec![],
                        optional: false,
                        access_span: None,
                        open_paren_span: None,
                    }
                } else {
                    ExprKind::Call {
                        callee: if depth % 3 == 0 { function } else { value },
                        type_args: vec![],
                        args: vec![ast::Arg {
                            label: None,
                            value: root,
                            by_ref: false,
                            base: false,
                        }],
                    }
                },
            );
        }
        let budget = CompilerControl::new(CompilerProfile::default());
        let table_storage = TableStorage::default();
        let tables = ModuleTables::default();
        let mut checker = Checker::new(CheckerInput {
            budget: &budget,
            world: &checked.world,
            module_id: checked.entry,
            ast: &ast,
            const_tys: &checked.const_tys,
            tables,
            table_storage: &table_storage,
            generic_names: vec![],
            param_bounds: vec![],
        })
        .unwrap();
        checker.push_body(root, Ty::Int, false).unwrap();
        checker
            .declare(
                "stored",
                false,
                false,
                Ty::Fn(
                    vec![Ty::Int],
                    Box::new(Ty::Int),
                    crate::check::types::Row::free(),
                ),
                Span::new(0, 1),
            )
            .unwrap();
        assert_eq!(checker.infer_expr(root, None).unwrap(), Ty::Int);
        assert_eq!(checker.tables.call_resolutions.len(), 12_000);
        assert_eq!(
            checker
                .tables
                .call_resolutions
                .values()
                .filter(|call| call.target == CallTarget::Fn(target))
                .count(),
            8_000
        );
        assert_eq!(
            checker
                .tables
                .call_resolutions
                .values()
                .filter(|call| call.target == CallTarget::Value)
                .count(),
            4_000
        );
        assert!(
            checker.tables.diagnostics.is_empty(),
            "{:?}",
            checker.tables.diagnostics
        );
        assert_eq!(checker.bodies.len(), 1);
        assert_eq!(checker.body().scopes.len(), 1);
        checker.assert_settled();
    })
    .join()
    .unwrap();
}

#[test]
fn seeded_candidate_orders_match_a_checker_that_never_probed() {
    let source = include_str!("../../../../tests/fixtures/inference-transactions.wzi");
    let module = crate::project::analyze_source("main", "main.wzi", source.to_owned()).unwrap();
    assert!(
        module.syntax_diagnostics().is_empty(),
        "{:?}",
        module.syntax_diagnostics()
    );
    let ast = &module.lowered.module;
    let checked = crate::check::check_program(&[("main".to_owned(), ast)], 0).unwrap();
    assert!(
        checked.tables(checked.entry).diagnostics.is_empty(),
        "{:?}",
        checked.tables(checked.entry).diagnostics
    );
    let main = checked.main_entry().unwrap().function;
    let info = checked.world.fn_info(main);
    let ExprKind::Block(block) = &ast.expr(info.body).kind else {
        panic!("main block")
    };
    let ast::StmtKind::Let { value, .. } = block.statements[2].kind else {
        panic!("call binding")
    };
    let ExprKind::MethodCall { base, args, .. } = &ast.expr(value).kind else {
        panic!("method call")
    };
    let targets: Vec<_> = ["integer", "text", "flag", "extra"]
        .iter()
        .map(|name| {
            let id = checked.world.module(checked.entry).values[*name].fns()[0];
            CallTarget::Fn(id)
        })
        .collect();
    for seed in 1..=64u64 {
        let probed_budget = CompilerControl::new(CompilerProfile::default());
        let fresh_budget = CompilerControl::new(CompilerProfile::default());
        let probed_storage = TableStorage::default();
        let fresh_storage = TableStorage::default();
        let make = |probed, tables| {
            let budget = if probed {
                &probed_budget
            } else {
                &fresh_budget
            };
            let table_storage = if probed {
                &probed_storage
            } else {
                &fresh_storage
            };
            let mut checker = Checker::new(CheckerInput {
                budget,
                world: &checked.world,
                module_id: checked.entry,
                ast,
                const_tys: &checked.const_tys,
                tables,
                table_storage,
                generic_names: vec![],
                param_bounds: vec![],
            })
            .unwrap();
            checker.push_body(info.body, Ty::unit(), false).unwrap();
            checker.push_scope(ast.expr(info.body).span).unwrap();
            for statement in &block.statements[..2] {
                Walk::run(&mut checker, |walk| {
                    walk.statement(statement.clone()).unwrap();
                    Ok(())
                })
                .unwrap();
            }
            checker.infer_expr(*base, None).unwrap();
            checker
        };
        let mut checker = make(true, ModuleTables::default());
        let mut fresh = make(false, ModuleTables::default());
        let receiver_ty = checker.expr_tys.last().unwrap().1.clone();
        let mut order = targets.clone();
        let mut random = seed;
        for index in (1..order.len()).rev() {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            order.swap(index, random as usize % (index + 1));
        }
        let mut viable = Vec::new();
        for target in order.iter().copied() {
            let outcome = checker
                .probe_call(|candidate| {
                    candidate
                        .check_fn_call(
                            value,
                            target,
                            args,
                            Some(CallReceiver::Known(*base, receiver_ty.clone())),
                            ast.expr(value).span,
                        )
                        .unwrap();

                    Ok(())
                })
                .unwrap();
            checker.assert_same(&fresh);
            if outcome.is_possible() {
                viable.push(target);
            }
        }
        let outcomes = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let observed = Rc::clone(&outcomes);
        Walk::run_empty(&mut checker, |walk| {
            walk.candidates(
                super::probes::CandidateInput {
                    call: super::probes::CallInput {
                        expr: value,
                        args: args.clone().into(),
                        span: ast.expr(value).span,
                    },
                    receiver: super::probes::ProbeReceiver::Method {
                        expr: *base,
                        ty: receiver_ty.clone(),
                        optional: false,
                    },
                },
                order,
                false,
                move |_, _, results| {
                    *observed.borrow_mut() = results;
                    Ok(())
                },
            )
            .unwrap();

            Ok(())
        })
        .unwrap();
        checker.assert_same(&fresh);
        let scheduled_viable: Vec<_> = outcomes
            .borrow()
            .iter()
            .filter(|(_, outcome)| outcome.is_possible())
            .map(|(target, _)| *target)
            .collect();
        assert_eq!(scheduled_viable, viable, "scheduled probes for seed {seed}");
        assert_eq!(viable, vec![targets[0]], "seed {seed}");
        for current in [&mut checker, &mut fresh] {
            current
                .check_fn_call(
                    value,
                    targets[0],
                    args,
                    Some(CallReceiver::Known(*base, receiver_ty.clone())),
                    ast.expr(value).span,
                )
                .unwrap();
        }
        checker.assert_same(&fresh);
        assert!(!checker.tables.iter_slots.is_empty());
        checker.assert_settled();
        fresh.assert_settled();
        checker.pop_scope().unwrap();
        checker.pop_body().unwrap();
        let probed_tables = checker.finish().unwrap();
        fresh.pop_scope().unwrap();
        fresh.pop_body().unwrap();
        let fresh_tables = fresh.finish().unwrap();
        assert_eq!(probed_tables, fresh_tables, "final tables for seed {seed}");
    }
}
