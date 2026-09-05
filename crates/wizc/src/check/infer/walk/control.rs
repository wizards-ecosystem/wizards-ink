use super::*;

impl<'a> Walk<'a> {
    pub(super) fn block(
        &mut self,
        checker: &mut Checker<'a>,
        block: ast::Block,
        expected: Option<Ty>,
        over: Span,
    ) {
        checker.push_scope(over);
        self.next(|checker, _| checker.pop_scope());
        self.statements(block.stmts.into_iter(), block.tail, expected, false);
    }

    fn statements(
        &mut self,
        mut stmts: std::vec::IntoIter<ast::Stmt>,
        tail: Option<ExprId>,
        expected: Option<Ty>,
        diverged: bool,
    ) {
        if let Some(stmt) = stmts.next() {
            self.next(move |checker, walk| {
                let ty = walk.take();
                let diverged = diverged || matches!(checker.u.shallow(&ty), Ty::Never);
                walk.statements(stmts, tail, expected, diverged);
            });
            self.statement(stmt);
        } else if let Some(tail) = tail {
            self.infer(tail, expected);
        } else {
            self.result(if diverged { Ty::Never } else { Ty::unit() });
        }
    }

    pub(in super::super) fn statement(&mut self, stmt: ast::Stmt) {
        self.next(move |checker, walk| match stmt.kind {
            ast::StmtKind::Let {
                mutable,
                target,
                ty,
                value,
            } => {
                let annotation = ty.map(|ty| checker.lower_type(ty));
                let expected = annotation.clone();
                walk.next(move |checker, walk| {
                    let value_ty = walk.take();
                    let bind_ty = annotation.unwrap_or_else(|| value_ty.clone());
                    let bind_ty = checker.bounded_binding_type(bind_ty, stmt.span);
                    checker.visible_from = Some(stmt.span.end);
                    checker.bind_binder_pattern(target, &bind_ty, mutable, false, None);
                    checker.visible_from = None;
                    walk.result(if matches!(checker.u.shallow(&value_ty), Ty::Never) {
                        Ty::Never
                    } else {
                        Ty::unit()
                    });
                });
                walk.infer(value, expected);
            }
            ast::StmtKind::Assign { target, op, value } => {
                walk.next(move |checker, walk| {
                    let target_ty = walk.take();
                    if op.is_some() {
                        match checker.u.shallow(&target_ty) {
                            Ty::Int | Ty::Float | Ty::Error | Ty::Never => {}
                            other => {
                                let shown = display(&checker.u.resolve(&other), checker.world);
                                checker.error(
                                    "numeric-op",
                                    stmt.span,
                                    format!(
                                        "compound assignment is numeric — this target is {shown}"
                                    ),
                                );
                            }
                        }
                    }
                    walk.next(|_, walk| {
                        walk.take();
                        walk.result(Ty::unit());
                    });
                    walk.infer(value, Some(target_ty));
                });
                walk.assignment_target(target, op.is_some());
            }
            ast::StmtKind::Expr(expr) => {
                walk.next(move |checker, walk| {
                    let ty = walk.take();
                    if !checker.ast.cut_short(expr) {
                        checker.obligations.push(
                            ty.clone(),
                            checker.ast.expr(expr).span,
                            Requirement::Discarded,
                        );
                    }
                    walk.result(if matches!(checker.u.shallow(&ty), Ty::Never) {
                        Ty::Never
                    } else {
                        Ty::unit()
                    });
                });
                walk.infer(expr, None);
            }
            ast::StmtKind::Loop(loop_kind) => walk.loop_statement(loop_kind),
            ast::StmtKind::Assert { cond, message } => {
                walk.next(move |checker, walk| {
                    let ty = walk.take();
                    checker.unify_at(
                        &ty,
                        &Ty::Bool,
                        checker.ast.expr(cond).span,
                        "an `assert` condition",
                    );
                    if let Some(message) = message {
                        walk.next(|_, walk| {
                            walk.take();
                            walk.result(Ty::unit());
                        });
                        walk.infer(message, Some(Ty::Str));
                    } else {
                        walk.result(Ty::unit());
                    }
                });
                walk.infer(cond, None);
            }
        });
    }

    fn loop_statement(&mut self, kind: ast::LoopKind) {
        match kind {
            ast::LoopKind::Iter {
                inout,
                pat,
                iterable,
                body,
            } => {
                self.next(move |checker, walk| {
                    let ty = walk.take();
                    let held = checker.begin_iteration(inout, pat, iterable, body, ty);
                    walk.next(move |checker, _| {
                        checker.pop_scope();
                        if let Some(held) = held {
                            checker.check_no_read(
                                body,
                                std::slice::from_ref(&held),
                                None,
                                checker.ast.expr(body).span,
                                ExclusiveContext::Loop,
                            );
                        }
                    });
                    walk.loop_body(body);
                });
                if inout {
                    self.place(iterable, true);
                } else {
                    self.infer(iterable, None);
                }
            }
            ast::LoopKind::While { condition, body } => {
                self.next(move |checker, walk| {
                    let ty = walk.take();
                    checker.unify_at(
                        &ty,
                        &Ty::Bool,
                        checker.ast.expr(condition).span,
                        "a `while` condition",
                    );
                    walk.loop_body(body);
                });
                self.infer(condition, None);
            }
            ast::LoopKind::Infinite { body } => self.loop_body(body),
        }
    }

    fn loop_body(&mut self, body: ExprId) {
        self.next(move |checker, walk| {
            checker.bodies.update(
                |bodies| &mut bodies.last_mut().expect("body").loop_depth,
                |depth| *depth += 1,
            );
            walk.next(move |checker, walk| {
                let ty = walk.take();
                if let ExprKind::Block(block) = &checker.ast.expr(body).kind
                    && let Some(tail) = block.tail
                    && !checker.ast.cut_short(tail)
                {
                    let resolved = checker.u.shallow(&ty);
                    if !obligations::may_discard(&resolved) {
                        checker.obligations.push(
                            ty,
                            checker.ast.expr(tail).span,
                            Requirement::Discarded,
                        );
                    }
                }
                checker.bodies.update(
                    |bodies| &mut bodies.last_mut().expect("body").loop_depth,
                    |depth| *depth -= 1,
                );
                walk.result(Ty::unit());
            });
            walk.infer(body, None);
        });
    }

    pub(super) fn match_expr(
        &mut self,
        scrutinee: ExprId,
        arms: Vec<ast::MatchArm>,
        expected: Option<Ty>,
        span: Span,
    ) {
        self.next(move |checker, walk| {
            let scrut_ty = walk.take();
            let resolved = checker.u.resolve(&scrut_ty);
            let finished_arms = arms.clone();
            walk.next(move |checker, walk| {
                if finished_arms.is_empty() {
                    walk.take();
                    checker.error("empty-match", span, "match needs at least one arm");
                    walk.result(Ty::Error);
                } else if !matches!(resolved, Ty::Error) {
                    let mut diagnostics = Vec::new();
                    exhaust::check_match(
                        checker.world,
                        checker.module_id,
                        checker.ast,
                        &checker.tables.pat_res,
                        exhaust::MatchInput {
                            scrutinee: &resolved,
                            arms: &finished_arms,
                            span,
                        },
                        &mut diagnostics,
                    );
                    checker
                        .tables
                        .extend(|tables| &mut tables.diagnostics, diagnostics);
                }
            });
            walk.match_arms(arms.into_iter(), scrut_ty, expected, Ty::Never, true);
        });
        self.infer(scrutinee, None);
    }

    fn match_arms(
        &mut self,
        mut arms: std::vec::IntoIter<ast::MatchArm>,
        scrutinee: Ty,
        expected: Option<Ty>,
        result: Ty,
        first: bool,
    ) {
        let Some(arm) = arms.next() else {
            self.result(result);
            return;
        };
        self.next(move |checker, walk| {
            checker.push_scope(checker.ast.expr(arm.body).span);
            checker.bind_pattern(arm.pat, &scrutinee, None);
            let body_expected = expected.clone();
            walk.next(move |checker, walk| {
                let body_ty = walk.take();
                let result = if first {
                    body_ty
                } else {
                    checker.unify_at(
                        &body_ty,
                        &result,
                        checker.ast.expr(arm.body).span,
                        "this arm",
                    );
                    checker.u.join(&result, &body_ty)
                };
                checker.pop_scope();
                walk.match_arms(arms, scrutinee, expected, result, false);
            });
            walk.infer(arm.body, body_expected);
            if let Some(guard) = arm.guard {
                walk.next(move |checker, walk| {
                    let ty = walk.take();
                    checker.unify_at(
                        &ty,
                        &Ty::Bool,
                        checker.ast.expr(guard).span,
                        "a match guard",
                    );
                });
                walk.infer(guard, None);
            }
        });
    }
    pub(super) fn closure(&mut self, expr: ExprId, expected: Option<Ty>, escaping: bool) {
        self.next(move |checker, walk| {
            let ExprKind::Closure { params, ret, body } = checker.ast.expr(expr).kind.clone()
            else {
                walk.result(Ty::Error);
                return;
            };
            let span = checker.ast.expr(expr).span;

            let expected_sig = expected.as_ref().map(|e| checker.u.shallow(e));
            let (expected_params, expected_ret) = match &expected_sig {
                Some(Ty::Fn(ps, r)) => (Some(ps.clone()), Some((**r).clone())),
                _ => (None, None),
            };
            if let Some(ps) = &expected_params
                && ps.len() != params.len()
            {
                checker.error(
                    "arity",
                    span,
                    format!(
                        "this closure takes {} parameter{}, but {} expected here",
                        params.len(),
                        if params.len() == 1 { "" } else { "s" },
                        ps.len()
                    ),
                );
            }

            let param_tys: Vec<Ty> = params
                .iter()
                .enumerate()
                .map(|(i, p)| match p.ty {
                    Some(t) => checker.lower_type(t),
                    None => match expected_params.as_ref().and_then(|ps| ps.get(i)) {
                        Some(t) => t.clone(),
                        None => checker.u.fresh(),
                    },
                })
                .collect();
            let ret_ty = match ret {
                Some(t) => checker.lower_type(t),
                None => expected_ret.unwrap_or_else(|| checker.u.fresh()),
            };

            checker.push_body(expr, ret_ty.clone(), escaping);
            let roots: Vec<u32> = param_tys
                .iter()
                .map(|ty| checker.reserve_param(false, ty.clone()))
                .collect();
            for ((p, ty), root) in params.iter().zip(&param_tys).zip(roots) {
                checker.bind_binder_pattern(p.pattern, ty, false, true, Some(root));
            }
            // A closure body is its own place to run: the scopes around where it
            // was written say nothing about where it is called.
            let outer_scopes = std::mem::take(&mut checker.scope_depth);
            walk.next(move |checker, walk| {
                let body_ty = walk.take();
                checker.scope_depth = outer_scopes;
                let body_span = checker.ast.expr(body).span;
                checker.unify_at(&body_ty, &ret_ty.clone(), body_span, "this closure's body");
                checker.pop_body();

                walk.result(Ty::Fn(param_tys, Box::new(ret_ty)));
            });
            walk.infer(body, None);
        });
    }
}
