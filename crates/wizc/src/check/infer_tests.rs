use super::resources::TableStorage;
use super::*;
use crate::compiler_control::{CompilerControl, CompilerProfile};

pub(super) fn append_expr(ast: &mut ast::Module, kind: ExprKind) -> ExprId {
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
        let control = CompilerControl::new(CompilerProfile::default());
        let storage = TableStorage::default();
        let mut checker = Checker::new(
            &control,
            &world,
            ModuleId(0),
            &ast,
            &[],
            ModuleTables::default(),
            &storage,
            vec![],
            vec![],
        )
        .unwrap();
        checker.push_body(root, Ty::Bool, false).unwrap();
        let span_hint = checker.span_hint;
        assert_eq!(checker.infer_expr(root, Some(&Ty::Bool)).unwrap(), Ty::Bool);
        assert_eq!(checker.audit.len(), visits);
        assert_eq!(checker.expr_tys.len(), visits);
        assert_eq!(checker.span_hint, span_hint);
        assert_eq!(checker.scope_depth, 0);
        assert_eq!(checker.body().scopes.len(), 1);
        assert_eq!(checker.scope_spans.len(), 1);
        assert!(checker.tables.diagnostics.is_empty());
        checker.pop_body().unwrap();
        let tables = checker.finish().unwrap();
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
        let control = CompilerControl::new(CompilerProfile::default());
        let storage = TableStorage::default();
        let mut checker = Checker::new(
            &control,
            &world,
            ModuleId(0),
            &ast,
            &[],
            ModuleTables::default(),
            &storage,
            vec![],
            vec![],
        )
        .unwrap();
        checker.push_body(literal, Ty::Int, false).unwrap();
        checker.scope_depth = 3;
        let ty = checker.infer_expr(previous.unwrap(), None).unwrap();
        assert_eq!(
            checker.resolve(&ty).unwrap(),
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

pub(super) fn with_pair(test: impl for<'a> FnOnce(&mut Checker<'a>, &mut Checker<'a>)) {
    let world = World::new();
    let mut ast = ast::Module::default();
    ast.exprs.push(ast::Expr {
        kind: ExprKind::Tuple(Vec::new()),
        span: Span::new(0, 30),
    });
    let control = CompilerControl::new(CompilerProfile::default());
    let left_storage = TableStorage::default();
    let right_storage = TableStorage::default();
    let make = |storage| {
        let mut checker = Checker::new(
            &control,
            &world,
            ModuleId(0),
            &ast,
            &[],
            ModuleTables::default(),
            storage,
            vec![],
            vec![],
        )
        .unwrap();
        checker.push_body(ExprId(0), Ty::unit(), false).unwrap();
        let ty = checker.fresh().unwrap();
        checker
            .declare("outer", true, false, ty, Span::new(1, 6))
            .unwrap();
        checker
    };
    let mut left = make(&left_storage);
    let mut right = make(&right_storage);
    test(&mut left, &mut right);
    left.assert_settled();
    right.assert_settled();
}

pub(super) fn mutate(checker: &mut Checker<'_>, step: usize) {
    let span = Span::new(10, 20);
    match step {
        0 => {
            checker.unify(&Ty::Var(0), &Ty::Str).unwrap().unwrap();
            checker.fresh().unwrap();
            checker.mark_used(0, 0).unwrap();
            checker.insert_cell(0, 0).unwrap();
            checker.insert_capture_cell(0, 0).unwrap();
        }
        1 => {
            checker.push_scope(span).unwrap();
            checker
                .declare("temporary", false, false, Ty::Int, span)
                .unwrap();
            checker
                .bodies
                .update_in(
                    |bodies| &mut bodies[0].loop_depth,
                    |depth| {
                        *depth += 1;
                        Ok(())
                    },
                    checker.budget,
                    &mut checker.resources.bodies,
                )
                .unwrap();
        }
        2 => {
            checker.push_body(ExprId(0), Ty::unit(), false).unwrap();
            checker.lookup_local("outer").unwrap().unwrap();
            let param = checker.reserve_param(false, Ty::Bool).unwrap();
            checker.attach_param_name(param, "argument", span).unwrap();
        }
        3 => {
            checker
                .insert_name_res(ExprId(0), NameRes::Local(0))
                .unwrap();
            checker
                .insert_call_res(
                    ExprId(0),
                    CallRes {
                        target: CallTarget::Value,
                        args: vec![ArgSource::Given(0)],
                    },
                )
                .unwrap();
            checker.insert_field_res(ExprId(0), 3).unwrap();
            checker
                .insert_index_kind(ExprId(0), IndexKind::MapKey)
                .unwrap();
            checker
                .insert_pat_res(PatId(0), PatRes::Binding(0))
                .unwrap();
            checker.insert_opt_flatten(ExprId(0), true).unwrap();
            checker
                .tables
                .insert_in(
                    |tables| &mut tables.iter_slots,
                    ExprId(0),
                    9,
                    checker.budget,
                    &mut checker.resources.tables,
                    &checker.table_storage.iter_slots,
                )
                .unwrap();
            checker.pop_body().unwrap();
        }
        4 => {
            checker
                .error("injected", span, "speculative diagnostic")
                .unwrap();
            resources::capacity(&checker.table_storage.holes, |capacity| {
                checker.tables.push_in(
                    |tables| &mut tables.holes,
                    crate::check::Hole {
                        expr: ExprId(0),
                        span,
                        ty: Ty::Int,
                    },
                    checker.budget,
                    &mut checker.resources.tables,
                    capacity,
                )
            })
            .unwrap();
            checker
                .push_obligation(
                    Ty::Bool,
                    span,
                    Requirement::Bound {
                        wanted: Trait::Hash,
                        why: "candidate".to_owned(),
                    },
                )
                .unwrap();
            checker.push_audit(span, Ty::Bool).unwrap();
            checker.push_expr_ty(ExprId(0), Ty::Bool).unwrap();
            checker.push_pat_ty(PatId(0), Ty::Bool).unwrap();
            checker.push_hole(ExprId(0), Ty::Bool).unwrap();
            checker
                .push_obligation(Ty::Bool, span, Requirement::Interpolation(None))
                .unwrap();
            checker
                .push_obligation(Ty::Bool, span, Requirement::Discarded)
                .unwrap();
            checker
                .push_obligation(Ty::Bool, span, Requirement::SetElement)
                .unwrap();
            checker
                .push_call_type_args(ExprId(0), vec![Ty::Bool])
                .unwrap();
        }
        5 => {
            checker
                .probes
                .recover(
                    recovery::Recovered {
                        missing: true,
                        inputs: vec![(ExprId(0), true)],
                        uses: HashSet::from([Span::new(1, 6)]),
                    },
                    checker.budget,
                    &mut checker.resources.probes,
                )
                .unwrap();
            if !checker.probes.active() {
                let prepared = checker
                    .probes
                    .prepare_candidate(checker.budget, &mut checker.resources.probes)
                    .unwrap();
                checker.probes.enter_candidate(prepared);
            }
            checker.probes.potential(checker.budget).unwrap();
            checker.probes.potential(checker.budget).unwrap();
            checker.probes.missing(checker.budget).unwrap();
            checker
                .probes
                .record(0, 0, 0, checker.budget, &mut checker.resources.probes)
                .unwrap();
            checker.module_id = ModuleId(1);
            checker.generic_names.push("T".to_owned());
            checker.param_bounds.push(TraitSet::from([Trait::Hash]));
            checker.span_hint = span;
            checker.reported_type_size = true;
            checker.visible_from = Some(20);
            checker.bindings_start = 1;
            checker.const_mode = true;
            checker.allow_fn_param = true;
            checker.scope_depth = 1;
        }
        _ => unreachable!(),
    }
}

fn leave_early(checker: &mut Checker<'_>, after: usize) -> Result<(), ()> {
    let mut transaction = InferenceTxn::new(checker, true).unwrap();
    for step in 0..6 {
        mutate(&mut transaction, step);
        if step == after {
            return Err(());
        }
    }
    transaction.commit().unwrap();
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
                let mut transaction = InferenceTxn::new(checker, true).unwrap();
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
            let mut outer = InferenceTxn::new(checker, true).unwrap();
            mutate(&mut outer, 0);
            for step in 1..6 {
                let mut inner = InferenceTxn::new(&mut outer, true).unwrap();
                mutate(&mut inner, step);
                inner.commit().unwrap();
            }
        }
        checker.assert_same(untouched);
    });
}

#[test]
fn an_inner_rollback_preserves_the_committed_parent() {
    with_pair(|checker, expected| {
        {
            let mut outer = InferenceTxn::new(checker, true).unwrap();
            mutate(&mut outer, 0);
            {
                let mut inner = InferenceTxn::new(&mut outer, true).unwrap();
                for step in 1..6 {
                    mutate(&mut inner, step);
                }
            }
            outer.commit().unwrap();
        }
        mutate(expected, 0);
        checker.assert_same(expected);
    });
}

#[test]
fn a_rejected_probe_cannot_suppress_the_real_type_size_diagnostic() {
    with_pair(|checker, expected| {
        let oversized = Ty::Tuple(vec![Ty::Int; MAX_TYPE_NODES]);
        checker
            .probe_call(|checker| {
                let copied = checker.copy_ty(&oversized)?;
                checker.bounded_binding_type(copied, Span::new(10, 20))?;
                Ok(())
            })
            .unwrap();
        checker.assert_same(expected);
        for current in [checker, expected] {
            current
                .bounded_binding_type(current.copy_ty(&oversized).unwrap(), Span::new(10, 20))
                .unwrap();
            assert_eq!(current.tables.diagnostics.len(), 1);
            assert_eq!(current.tables.diagnostics[0].code, "type-size-limit");
        }
    });
}

#[test]
fn nested_candidate_probes_restore_the_enclosing_probe() {
    with_pair(|checker, untouched| {
        checker
            .probe_call(|outer| {
                let before = outer.probes.test_candidate().clone();
                outer.probe_call(|inner| {
                    inner.probes.missing(inner.budget)?;
                    inner.push_scope(Span::new(10, 20))?;
                    inner.mark_used(0, 0)?;
                    Ok(())
                })?;
                assert_eq!(*outer.probes.test_candidate(), before);
                Ok(())
            })
            .unwrap();
        checker.assert_same(untouched);
    });
}

#[test]
fn nested_transactions_retain_the_enclosing_candidate_history_without_copying() {
    with_pair(|checker, untouched| {
        checker
            .probe_call(|outer| {
                outer.probes.potential(outer.budget)?;
                for index in 0..4096 {
                    outer.probes.record(
                        index,
                        index,
                        0,
                        outer.budget,
                        &mut outer.resources.probes,
                    )?;
                }
                let probe = outer.probes.test_candidate_mut().as_mut().unwrap();
                probe.potential = false;
                probe.potential_events = 0;
                let audit = probe.tainted_audit.as_ptr();
                let types = probe.tainted_expr_tys.as_ptr();
                for _ in 0..64 {
                    {
                        let mut inner = InferenceTxn::new(outer, true).unwrap();
                        let budget = inner.budget;
                        inner.probes.potential(budget)?;
                    }
                    outer.probe_call(|inner| {
                        inner.probes.missing(inner.budget)?;
                        Ok(())
                    })?;
                    let probe = outer.probes.test_candidate().as_ref().unwrap();
                    assert_eq!(probe.tainted_audit.as_ptr(), audit);
                    assert_eq!(probe.tainted_expr_tys.as_ptr(), types);
                }
                Ok(())
            })
            .unwrap();
        checker.assert_same(untouched);
    });
}
