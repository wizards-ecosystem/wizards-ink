use super::*;

fn append_expr(ast: &mut ast::Module, kind: ExprKind) -> ExprId {
    let expr = ExprId(ast.exprs.len() as u32);
    ast.exprs.push(ast::Expr {
        kind,
        span: Span::new(expr.0, expr.0 + 1),
    });
    expr
}

#[test]
fn deep_expression_continuations_restore_context_on_a_default_thread() {
    std::thread::spawn(|| {
        let world = World::new();
        let mut ast = ast::Module::default();
        let literal = append_expr(&mut ast, ExprKind::Bool(true));
        let mut root = literal;
        let mut visits = 1;
        for depth in 0..20_000 {
            let kind = match depth % 4 {
                0 => ExprKind::Unary {
                    op: UnOp::Not,
                    operand: root,
                },
                1 => ExprKind::Block(ast::Block {
                    stmts: Vec::new(),
                    tail: Some(root),
                }),
                2 => {
                    visits += 2;
                    ExprKind::If {
                        cond: literal,
                        then_branch: root,
                        else_branch: Some(literal),
                    }
                }
                _ => ExprKind::Scope {
                    body: root,
                    deterministic: false,
                },
            };
            root = append_expr(&mut ast, kind);
            visits += 1;
        }
        let mut tables = ModuleTables::default();
        let mut checker = Checker::new(&world, ModuleId(0), &ast, &[], &mut tables, vec![], vec![]);
        checker.push_body(root, Ty::Bool, false);
        let span_hint = checker.span_hint;
        assert_eq!(checker.infer_expr(root, Some(&Ty::Bool)), Ty::Bool);
        assert_eq!(checker.audit.len(), visits);
        assert_eq!(checker.expr_tys.len(), visits);
        assert_eq!(checker.span_hint, span_hint);
        assert_eq!(checker.scope_depth, 0);
        assert_eq!(checker.body().scopes.len(), 1);
        assert_eq!(checker.scope_spans.len(), 1);
        assert!(checker.tables.diagnostics.is_empty());
        checker.pop_body();
        checker.finish();
        assert_eq!(tables.expr_tys.len(), ast.exprs.len());
    })
    .join()
    .unwrap();
}

#[test]
fn nested_closure_bodies_use_the_expression_worklist_on_a_default_thread() {
    std::thread::spawn(|| {
        let world = World::new();
        let mut ast = ast::Module::default();
        let literal = append_expr(&mut ast, ExprKind::Int(1));
        let mut previous = None;
        for _ in 0..8_192 {
            let stmts = previous
                .into_iter()
                .map(|expr| ast::Stmt {
                    kind: ast::StmtKind::Expr(expr),
                    span: ast.expr(expr).span,
                })
                .collect();
            let body = append_expr(
                &mut ast,
                ExprKind::Block(ast::Block {
                    stmts,
                    tail: Some(literal),
                }),
            );
            previous = Some(append_expr(
                &mut ast,
                ExprKind::Closure {
                    params: Vec::new(),
                    ret: None,
                    body,
                },
            ));
        }
        let mut tables = ModuleTables::default();
        let mut checker = Checker::new(&world, ModuleId(0), &ast, &[], &mut tables, vec![], vec![]);
        checker.push_body(literal, Ty::Int, false);
        checker.scope_depth = 3;
        let ty = checker.infer_expr(previous.unwrap(), None);
        assert_eq!(
            checker.u.resolve(&ty),
            Ty::Fn(Vec::new(), Box::new(Ty::Int))
        );
        assert_eq!(checker.tables.closures.len(), 8_192);
        assert_eq!(checker.tables.bodies.len(), 8_192);
        assert_eq!(checker.bodies.len(), 1);
        assert_eq!(checker.body().scopes.len(), 1);
        assert_eq!(checker.scope_spans.len(), 1);
        assert_eq!(checker.scope_depth, 3);
        assert!(checker.tables.diagnostics.is_empty());
        checker.assert_settled();
    })
    .join()
    .unwrap();
}

#[test]
fn deep_recovery_and_access_walks_keep_source_order_on_a_default_thread() {
    std::thread::spawn(|| {
        let world = World::new();
        let mut ast = ast::Module::default();
        let first_hole = append_expr(&mut ast, ExprKind::Hole);
        let name = append_expr(&mut ast, ExprKind::Name("outer".to_owned()));
        let missing = append_expr(&mut ast, ExprKind::Missing);
        let last_hole = append_expr(&mut ast, ExprKind::Hole);
        let mut root = append_expr(
            &mut ast,
            ExprKind::Tuple(vec![first_hole, name, missing, last_hole]),
        );
        for _ in 0..20_000 {
            root = append_expr(
                &mut ast,
                ExprKind::Block(ast::Block {
                    stmts: Vec::new(),
                    tail: Some(root),
                }),
            );
        }
        let mut holes = Vec::new();
        let mut saw_missing = false;
        collect_recovery_marks(&ast, root, &mut holes, &mut saw_missing);
        assert_eq!(holes, [first_hole, last_hole]);
        assert!(saw_missing);
        let storage = StorageRoot {
            body: root,
            slot: 0,
        };
        let mut tables = ModuleTables::default();
        tables.storage_roots.insert(name, storage);
        let mut accesses = Vec::new();
        collect_accesses(&ast, &tables, root, &mut |root, name, segs| {
            accesses.push((root, name.to_owned(), segs.to_vec()))
        });
        assert_eq!(accesses.len(), 1);
        assert_eq!(accesses[0].0, storage);
        assert_eq!(accesses[0].1, "outer");
        assert!(accesses[0].2.is_empty());
        let declaration = Span::new(100, 105);
        let mut bindings = RecoveryBindings::default();
        bindings.push_scope();
        bindings.bind("outer".to_owned(), vec![declaration]);
        let mut uses = HashSet::new();
        let mut checker = Checker::new(&world, ModuleId(0), &ast, &[], &mut tables, vec![], vec![]);
        assert!(checker.recover_input_expr(root, &mut bindings, &mut uses));
        assert_eq!(uses, HashSet::from([declaration]));
        assert_eq!(bindings.resolve("outer"), Some([declaration].as_slice()));
        assert_eq!(bindings.scopes.len(), 1);
    })
    .join()
    .unwrap();
}

fn with_pair(test: impl for<'a> FnOnce(&mut Checker<'a>, &mut Checker<'a>)) {
    let world = World::new();
    let mut ast = ast::Module::default();
    ast.exprs.push(ast::Expr {
        kind: ExprKind::Tuple(Vec::new()),
        span: Span::new(0, 30),
    });
    let mut left_tables = ModuleTables::default();
    let mut right_tables = ModuleTables::default();
    let make = |tables| {
        let mut checker = Checker::new(&world, ModuleId(0), &ast, &[], tables, vec![], vec![]);
        checker.push_body(ExprId(0), Ty::unit(), false);
        let ty = checker.u.fresh();
        checker.declare("outer", true, false, ty, Span::new(1, 6));
        checker
    };
    let mut left = make(&mut left_tables);
    let mut right = make(&mut right_tables);
    test(&mut left, &mut right);
    left.assert_settled();
    right.assert_settled();
}

fn mutate(checker: &mut Checker<'_>, step: usize) {
    let span = Span::new(10, 20);
    match step {
        0 => {
            checker.u.unify(&Ty::Var(0), &Ty::Str).unwrap();
            checker.u.fresh();
            checker.mark_used(0, 0);
            checker.insert_cell(0, 0);
            checker.insert_capture_cell(0, 0);
        }
        1 => {
            checker.push_scope(span);
            checker.declare("temporary", false, false, Ty::Int, span);
            checker
                .bodies
                .update(|bodies| &mut bodies[0].loop_depth, |depth| *depth += 1);
        }
        2 => {
            checker.push_body(ExprId(0), Ty::unit(), false);
            checker.lookup_local("outer").unwrap();
            let param = checker.reserve_param(false, Ty::Bool);
            checker.attach_param_name(param, "argument", span);
        }
        3 => {
            checker.insert_name_res(ExprId(0), NameRes::Local(0));
            checker.insert_call_res(
                ExprId(0),
                CallRes {
                    target: CallTarget::Value,
                    args: vec![ArgSource::Given(0)],
                },
            );
            checker.insert_field_res(ExprId(0), 3);
            checker.insert_index_kind(ExprId(0), IndexKind::MapKey);
            checker.insert_pat_res(PatId(0), PatRes::Binding(0));
            checker.insert_opt_flatten(ExprId(0), true);
            checker
                .tables
                .insert(|tables| &mut tables.iter_slots, ExprId(0), 9);
            checker.pop_body();
        }
        4 => {
            checker.error("injected", span, "speculative diagnostic");
            checker.tables.push(
                |tables| &mut tables.holes,
                crate::check::Hole {
                    expr: ExprId(0),
                    span,
                    ty: Ty::Int,
                },
            );
            checker.bound_checks.push(BoundCheck {
                ty: Ty::Bool,
                wanted: Trait::Hash,
                span,
                why: "candidate".to_owned(),
            });
            checker.audit.push((span, Ty::Bool));
            checker.expr_tys.push((ExprId(0), Ty::Bool));
            checker.pat_tys.push((PatId(0), Ty::Bool));
            checker.holes_found.push((ExprId(0), Ty::Bool));
            checker.holes.push(HoleCheck {
                ty: Ty::Bool,
                format: None,
                span,
            });
            checker.stmt_results.push((span, Ty::Bool));
            checker
                .hash_members
                .push((HashMember::SetElement, span, Ty::Bool));
            checker.call_type_args.push((ExprId(0), vec![Ty::Bool]));
        }
        5 => {
            checker
                .recovered_inputs
                .insert(|inputs| inputs, ExprId(0), true);
            checker
                .recovered_binding_uses
                .include(|uses| uses, Span::new(1, 6));
            checker.candidate_probe = Some(CandidateProbe {
                potential: true,
                potential_events: 2,
                missing: true,
                tainted_audit: vec![0],
                tainted_expr_tys: vec![0],
            });
            checker.module_id = ModuleId(1);
            checker.generic_names.push("T".to_owned());
            checker.param_bounds.push(BTreeSet::from([Trait::Hash]));
            checker.span_hint = span;
            checker.reported_type_size = true;
            checker.visible_from = Some(20);
            checker.bindings_start = 1;
            checker.const_mode = true;
            checker.allow_fn_param = true;
            checker.scope_depth = 1;
            checker.binder = Some((true, true));
        }
        _ => unreachable!(),
    }
}

fn leave_early(checker: &mut Checker<'_>, after: usize) -> Result<(), ()> {
    let mut transaction = InferenceTxn::new(checker, true);
    for step in 0..6 {
        mutate(&mut transaction, step);
        if step == after {
            return Err(());
        }
    }
    transaction.commit();
    Ok(())
}

#[test]
fn every_early_exit_restores_every_checker_field() {
    with_pair(|checker, untouched| {
        for after in 0..6 {
            assert_eq!(leave_early(checker, after), Err(()));
            checker.assert_same(untouched);
        }
    });
}

#[test]
fn unwinding_a_transaction_restores_open_bodies_and_scopes() {
    with_pair(|checker, untouched| {
        for after in 0..6 {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut transaction = InferenceTxn::new(checker, true);
                for step in 0..=after {
                    mutate(&mut transaction, step);
                }
                panic!("injected inference exit");
            }));
            assert!(result.is_err());
            checker.assert_same(untouched);
        }
    });
}

#[test]
fn nested_commits_remain_owned_by_the_outer_transaction() {
    with_pair(|checker, untouched| {
        {
            let mut outer = InferenceTxn::new(checker, true);
            mutate(&mut outer, 0);
            for step in 1..6 {
                let mut inner = InferenceTxn::new(&mut outer, true);
                mutate(&mut inner, step);
                inner.commit();
            }
        }
        checker.assert_same(untouched);
    });
}

#[test]
fn an_inner_rollback_preserves_the_committed_parent() {
    with_pair(|checker, expected| {
        {
            let mut outer = InferenceTxn::new(checker, true);
            mutate(&mut outer, 0);
            {
                let mut inner = InferenceTxn::new(&mut outer, true);
                for step in 1..6 {
                    mutate(&mut inner, step);
                }
            }
            outer.commit();
        }
        mutate(expected, 0);
        checker.assert_same(expected);
    });
}

#[test]
fn a_rejected_probe_cannot_suppress_the_real_type_size_diagnostic() {
    with_pair(|checker, expected| {
        let oversized = Ty::Tuple(vec![Ty::Int; MAX_TYPE_NODES]);
        checker.probe_call(|checker| {
            checker.bounded_binding_type(oversized.clone(), Span::new(10, 20));
        });
        checker.assert_same(expected);
        for current in [checker, expected] {
            current.bounded_binding_type(oversized.clone(), Span::new(10, 20));
            assert_eq!(current.tables.diagnostics.len(), 1);
            assert_eq!(current.tables.diagnostics[0].code, "type-size-limit");
        }
    });
}

#[test]
fn nested_candidate_probes_restore_the_enclosing_probe() {
    with_pair(|checker, untouched| {
        checker.probe_call(|outer| {
            let before = outer.candidate_probe.clone();
            outer.probe_call(|inner| {
                inner.candidate_probe.as_mut().unwrap().missing = true;
                inner.push_scope(Span::new(10, 20));
                inner.mark_used(0, 0);
            });
            assert_eq!(outer.candidate_probe, before);
        });
        checker.assert_same(untouched);
    });
}

#[test]
fn nested_transactions_retain_the_enclosing_candidate_history_without_copying() {
    with_pair(|checker, untouched| {
        checker.probe_call(|outer| {
            let probe = outer.candidate_probe.as_mut().unwrap();
            probe.tainted_audit.extend(0..4096);
            probe.tainted_expr_tys.extend(0..4096);
            let audit = probe.tainted_audit.as_ptr();
            let types = probe.tainted_expr_tys.as_ptr();
            for _ in 0..64 {
                {
                    let mut inner = InferenceTxn::new(outer, true);
                    inner.candidate_probe.as_mut().unwrap().potential = true;
                }
                outer.probe_call(|inner| {
                    inner.candidate_probe.as_mut().unwrap().missing = true;
                });
                let probe = outer.candidate_probe.as_ref().unwrap();
                assert_eq!(probe.tainted_audit.as_ptr(), audit);
                assert_eq!(probe.tainted_expr_tys.as_ptr(), types);
            }
        });
        checker.assert_same(untouched);
    });
}

#[test]
fn seeded_candidate_orders_match_a_checker_that_never_probed() {
    let source = include_str!("../../tests/fixtures/inference-transactions.wzi");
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
                walk::Walk::run(&mut checker, |walk| walk.statement(stmt.clone()));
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
        for target in order {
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
