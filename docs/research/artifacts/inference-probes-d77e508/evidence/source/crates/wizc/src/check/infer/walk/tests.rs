use super::super::tests::{append_expr, mutate, with_pair};
use super::*;

#[test]
fn suspended_transactions_restore_all_state_after_early_completion_and_unwind() {
    for unwind in [false, true] {
        for after in 0..6 {
            with_pair(|checker, untouched| {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    Walk::run_empty(checker, |walk| {
                        walk.next(move |checker, walk| {
                            walk.transaction(checker, true);
                            if unwind {
                                walk.probe(
                                    |walk| walk.next(|_, _| panic!("suspended candidate")),
                                    |_, _, _| panic!("an unwound probe cannot finish"),
                                );
                            }
                            for step in (0..=after).rev() {
                                walk.next(move |checker, walk| {
                                    let inner = walk.transaction(checker, true);
                                    mutate(checker, step);
                                    walk.commit(checker, inner);
                                });
                            }
                        });
                    });
                }));
                assert_eq!(result.is_err(), unwind);
                checker.assert_same(untouched);
            });
        }
    }
}

fn nested_probe<'a>(walk: &mut Walk<'a>, depth: usize) {
    if depth == 0 {
        walk.next(|checker, _| {
            checker.mark_used(0, 0);
            checker
                .probes
                .test_candidate_mut()
                .as_mut()
                .unwrap()
                .missing = true;
        });
    } else {
        walk.probe(
            move |walk| nested_probe(walk, depth - 1),
            move |checker, _, outcome| {
                assert_eq!(outcome.missing, depth == 1);
                assert_eq!(outcome.is_possible(), depth != 1);
                assert!(!checker.body().locals[0].used);
            },
        );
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
                                let probe = checker.probes.test_candidate().as_ref().unwrap();
                                assert_eq!(probe.tainted_audit.as_ptr(), audit);
                                assert_eq!(probe.tainted_expr_tys.as_ptr(), types);
                                assert!(!probe.missing);
                            });
                            nested_probe(walk, 8_192);
                        });
                    },
                    |_, _, outcome| assert!(outcome.is_possible()),
                );
            });
            checker.assert_same(untouched);
        });
    })
    .join()
    .unwrap();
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
fn deep_nominal_constructors_and_payload_patterns_use_continuations() {
    std::thread::spawn(|| {
        let module = crate::project::analyze_source(
            "main",
            "main.wzi",
            "enum Chain {\nEnd\nNext(Link)\n}\nstruct Link { value: Chain }\nfn main() {}"
                .to_owned(),
        );
        assert!(
            module.syntax_diagnostics().is_empty(),
            "{:?}",
            module.syntax_diagnostics()
        );
        let checked =
            crate::check::check_program(&[("main".to_owned(), &module.lowered.module)], 0);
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
                        is_ref: false,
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
                        is_ref: false,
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
                        has_rest: false,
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
                        has_rest: false,
                    }),
                },
            );
        }
        let mut tables = ModuleTables::default();
        let mut checker = Checker::new(
            &checked.world,
            checked.entry,
            &ast,
            &checked.const_tys,
            &mut tables,
            vec![],
            vec![],
        );
        checker.push_body(root, Ty::unit(), false);
        let ty = checker.infer_expr(root, None);
        assert!(matches!(ty, Ty::Enum(..)));
        assert_eq!(checker.tables.call_res.len(), 16_384);
        checker.bind_pattern(pattern, &ty, None);
        assert_eq!(checker.tables.pat_res.len(), 16_385);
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
        let body = append_expr(&mut ast, ExprKind::Int(1));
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
        let mut tables = ModuleTables::default();
        let mut checker = Checker::new(&world, module, &ast, &[], &mut tables, vec![], vec![]);
        checker.push_body(body, Ty::Int, false);
        checker.bind_pattern(root, &Ty::Int, None);
        assert_eq!(checker.body().locals.len(), 1);
        assert_eq!(checker.pat_tys.len(), 16_385);
        assert!(
            checker
                .tables
                .pat_res
                .values()
                .all(|value| *value == PatRes::Binding(0))
        );
        checker.mark_pattern(marked, None);
        assert_eq!(
            checker.current_scope_bindings(),
            [
                ("first".to_owned(), 0),
                ("second".to_owned(), 1),
                ("third".to_owned(), 2)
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
        );
        assert!(module.syntax_diagnostics().is_empty());
        let checked =
            crate::check::check_program(&[("main".to_owned(), &module.lowered.module)], 0);
        assert!(checked.tables(checked.entry).diagnostics.is_empty());
        let target = checked.world.module(checked.entry).values["identity"].fns()[0];
        let mut ast = module.lowered.module.clone();
        let function = append_expr(&mut ast, ExprKind::Name("identity".to_owned()));
        let value = append_expr(&mut ast, ExprKind::Name("stored".to_owned()));
        let mut root = append_expr(&mut ast, ExprKind::Int(1));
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
                            is_ref: false,
                        }],
                    }
                },
            );
        }
        let mut tables = ModuleTables::default();
        let mut checker = Checker::new(
            &checked.world,
            checked.entry,
            &ast,
            &checked.const_tys,
            &mut tables,
            vec![],
            vec![],
        );
        checker.push_body(root, Ty::Int, false);
        checker.declare(
            "stored",
            false,
            false,
            Ty::Fn(vec![Ty::Int], Box::new(Ty::Int)),
            Span::new(0, 1),
        );
        assert_eq!(checker.infer_expr(root, None), Ty::Int);
        assert_eq!(checker.tables.call_res.len(), 12_000);
        assert_eq!(
            checker
                .tables
                .call_res
                .values()
                .filter(|call| call.target == CallTarget::Fn(target))
                .count(),
            8_000
        );
        assert_eq!(
            checker
                .tables
                .call_res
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
    let module = crate::project::analyze_source("main", "main.wzi", source.to_owned());
    assert!(
        module.syntax_diagnostics().is_empty(),
        "{:?}",
        module.syntax_diagnostics()
    );
    let ast = &module.lowered.module;
    let checked = crate::check::check_program(&[("main".to_owned(), ast)], 0);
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
    let ast::StmtKind::Let { value, .. } = block.stmts[2].kind else {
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
        let mut probed_tables = ModuleTables::default();
        let mut fresh_tables = ModuleTables::default();
        let make = |tables| {
            let mut checker = Checker::new(
                &checked.world,
                checked.entry,
                ast,
                &checked.const_tys,
                tables,
                vec![],
                vec![],
            );
            checker.push_body(info.body, Ty::unit(), false);
            checker.push_scope(ast.expr(info.body).span);
            for stmt in &block.stmts[..2] {
                Walk::run(&mut checker, |walk| walk.statement(stmt.clone()));
            }
            checker.infer_expr(*base, None);
            checker
        };
        let mut checker = make(&mut probed_tables);
        let mut fresh = make(&mut fresh_tables);
        let receiver_ty = checker.expr_tys.last().unwrap().1.clone();
        let mut order = targets.clone();
        let mut random = seed;
        for i in (1..order.len()).rev() {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            order.swap(i, random as usize % (i + 1));
        }
        let mut viable = Vec::new();
        for target in order.iter().copied() {
            let outcome = checker.probe_call(|candidate| {
                candidate.check_fn_call(
                    value,
                    target,
                    args,
                    Some(CallReceiver::Known(*base, receiver_ty.clone())),
                    ast.expr(value).span,
                );
            });
            checker.assert_same(&fresh);
            if outcome.is_possible() {
                viable.push(target);
            }
        }
        let outcomes = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let observed = outcomes.clone();
        Walk::run_empty(&mut checker, |walk| {
            walk.candidates(
                super::probes::CandidateInput {
                    call: super::probes::CallInput {
                        expr: value,
                        args: args.clone().into(),
                        span: ast.expr(value).span,
                    },
                    receiver: super::probes::ProbeReceiver::Direct(Some((
                        *base,
                        receiver_ty.clone(),
                    ))),
                },
                order,
                false,
                move |_, _, results| *observed.borrow_mut() = results,
            );
        });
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
            current.check_fn_call(
                value,
                targets[0],
                args,
                Some(CallReceiver::Known(*base, receiver_ty.clone())),
                ast.expr(value).span,
            );
        }
        checker.assert_same(&fresh);
        assert!(!checker.tables.iter_slots.is_empty());
        checker.assert_settled();
        fresh.assert_settled();
        checker.pop_scope();
        checker.pop_body();
        checker.finish();
        fresh.pop_scope();
        fresh.pop_body();
        fresh.finish();
        assert_eq!(probed_tables, fresh_tables, "final tables for seed {seed}");
    }
}
