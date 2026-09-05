use super::*;

impl<'a> Walk<'a> {
    pub(super) fn expression(
        &mut self,
        checker: &mut Checker<'a>,
        expr: ExprId,
        expected: Option<Ty>,
    ) {
        let span = checker.ast.expr(expr).span;
        let kind = checker.ast.expr(expr).kind.clone();
        if checker.const_mode && !const_allowed(&kind) {
            checker.error("const-expr", span, "this must be compile-time evaluable: literals, constants, constructors, arithmetic, and collections of those");
            self.result(Ty::Error);
            return;
        }
        match kind {
            ExprKind::Missing => {
                if let Some(probe) = &mut checker.candidate_probe {
                    probe.missing = true;
                }
                self.result(Ty::Error);
            }
            ExprKind::Break | ExprKind::Continue => {
                if checker.body().loop_depth == 0 {
                    let what = if matches!(kind, ExprKind::Break) {
                        "break"
                    } else {
                        "continue"
                    };
                    checker.error(
                        "outside-loop",
                        span,
                        format!("`{what}` only makes sense inside a loop"),
                    );
                }
                self.result(Ty::Never);
            }
            ExprKind::Return(value) => {
                let ret = checker.bodies.last().expect("body").ret.clone();
                if let Some(value) = value {
                    self.next(|_, walk| {
                        walk.take();
                        walk.result(Ty::Never);
                    });
                    self.infer(value, Some(ret));
                } else {
                    checker.unify_at(&Ty::unit(), &ret, span, "a bare `return`");
                    self.result(Ty::Never);
                }
            }
            ExprKind::Hole => {
                let ty = expected.unwrap_or_else(|| checker.u.fresh());
                checker.holes_found.push((expr, ty.clone()));
                self.result(ty);
            }
            ExprKind::Int(_) => self.result(Ty::Int),
            ExprKind::Float(_) => self.result(Ty::Float),
            ExprKind::Bool(_) => self.result(Ty::Bool),
            ExprKind::Name(name) => {
                self.result(checker.infer_name(expr, &name, span, expected.as_ref()))
            }
            ExprKind::Field {
                base,
                name,
                optional,
            } => {
                if let Some(ty) = checker.field_prefix(expr, base, &name, optional, span) {
                    self.result(ty);
                } else {
                    self.next(move |checker, walk| {
                        let base_ty = walk.take();
                        walk.result(
                            checker.field_result(expr, base, base_ty, &name, optional, span),
                        );
                    });
                    self.infer(base, None);
                }
            }
            ExprKind::MethodCall {
                base,
                name,
                type_args: _,
                args,
                optional,
                access_span,
                open_paren_span,
            } => {
                self.method(super::methods::MethodInput {
                    call: super::probes::CallInput {
                        expr,
                        args: args.into(),
                        span,
                    },
                    base,
                    name,
                    syntax: MethodSyntax {
                        optional,
                        access_span,
                        open_paren_span,
                    },
                });
            }
            ExprKind::Call {
                callee,
                type_args: _,
                args,
            } => self.call(expr, callee, args, span),
            ExprKind::Index { base, index } => {
                self.next(move |checker, walk| {
                    let base_ty = walk.take();
                    walk.index(checker, expr, base_ty, index, false, span);
                });
                self.infer(base, None);
            }
            ExprKind::Str(parts) => {
                self.next(|_, walk| walk.result(Ty::Str));
                for part in parts.into_iter().rev() {
                    if let StrPart::Hole { expr, format, .. } = part {
                        self.next(move |checker, walk| {
                            let ty = walk.take();
                            checker.obligations.push(
                                ty,
                                checker.ast.expr(expr).span,
                                Requirement::Interpolation(format),
                            );
                        });
                        self.infer(expr, None);
                    }
                }
            }
            ExprKind::Range { start, end, .. } => {
                self.next(|checker, walk| walk.result(Ty::Struct(checker.world.range, Vec::new())));
                for bound in [end, start] {
                    self.next(move |checker, walk| {
                        let ty = walk.take();
                        checker.unify_at(
                            &ty,
                            &Ty::Int,
                            checker.ast.expr(bound).span,
                            "a range bound",
                        );
                    });
                    self.infer(bound, None);
                }
            }
            ExprKind::Unary { op, operand } => {
                self.next(move |checker, walk| {
                    let ty = walk.take();
                    let result = match op {
                        UnOp::Not => {
                            checker.unify_at(&ty, &Ty::Bool, span, "the operand of `!`");
                            Ty::Bool
                        }
                        UnOp::Neg => match checker.u.shallow(&ty) {
                            Ty::Int => Ty::Int,
                            Ty::Float => Ty::Float,
                            Ty::Error | Ty::Never => Ty::Error,
                            other => {
                                let shown = display(&checker.u.resolve(&other), checker.world);
                                checker.error(
                                    "numeric-op",
                                    span,
                                    format!("`-` negates Int or Float, not {shown}"),
                                );
                                Ty::Error
                            }
                        },
                    };
                    walk.result(result);
                });
                self.infer(operand, None);
            }
            ExprKind::Binary { op, lhs, rhs } => self.binary(checker, op, lhs, rhs, span),
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                self.next(move |checker, walk| {
                    let cond_ty = walk.take();
                    checker.unify_at(
                        &cond_ty,
                        &Ty::Bool,
                        checker.ast.expr(cond).span,
                        "an `if` condition",
                    );
                    let then_expected = expected.clone();
                    walk.next(move |checker, walk| {
                        let then_ty = walk.take();
                        if let Some(other) = else_branch {
                            walk.next(move |checker, walk| {
                                let else_ty = walk.take();
                                checker.unify_at(
                                    &else_ty,
                                    &then_ty,
                                    checker.ast.expr(other).span,
                                    "the `else` branch",
                                );
                                walk.result(checker.u.join(&then_ty, &else_ty));
                            });
                            walk.infer(other, expected);
                        } else {
                            checker.unify_at(
                                &then_ty,
                                &Ty::unit(),
                                checker.ast.expr(then_branch).span,
                                "an `if` without `else` produces no value, so its body",
                            );
                            walk.result(Ty::unit());
                        }
                    });
                    walk.infer(then_branch, then_expected);
                });
                self.infer(cond, None);
            }
            ExprKind::Match { scrutinee, arms } => self.match_expr(scrutinee, arms, expected, span),
            ExprKind::Block(block) => self.block(checker, block, expected, span),
            ExprKind::Closure { .. } => self.closure(expr, expected, true),
            ExprKind::Spawn(thunk) => {
                if checker.scope_depth == 0 {
                    checker.error(
                        "spawn-outside-scope",
                        span,
                        "`spawn` needs an enclosing `scope`".to_string(),
                    );
                }
                self.next(move |checker, walk| {
                    let ty = walk.take();
                    let result = match &mut checker.u.shallow(&ty) {
                        Ty::Fn(_, ret) => {
                            checker.require(
                                ret,
                                Trait::Data,
                                span,
                                "a spawned task owns its result",
                            );
                            Ty::Task(Box::new(ret.take()))
                        }
                        _ => Ty::Error,
                    };
                    walk.result(result);
                });
                self.closure(thunk, None, true);
            }
            ExprKind::Scope { body, .. } => {
                checker.scope_depth += 1;
                self.next(|checker, _| checker.scope_depth -= 1);
                self.infer(body, expected);
            }
            ExprKind::Try(operand) => {
                self.next(move |checker, walk| {
                    let operand_ty = walk.take();
                    let ok = checker.u.fresh();
                    let err = checker.u.fresh();
                    let result_ty = checker.world.result_of(ok.clone(), err.clone());
                    if checker.u.unify(&operand_ty, &result_ty).is_err() {
                        let shown = checker.show(&operand_ty);
                        checker.error("try-operand", checker.ast.expr(operand).span, format!("`try` unwraps a Result, but this has type {shown}"));
                        walk.result(Ty::Error);
                        return;
                    }
                    let ret = checker.bodies.last().expect("body").ret.clone();
                    let ret_ok = checker.u.fresh();
                    let fn_result = checker.world.result_of(ret_ok, err);
                    if checker.u.unify(&ret, &fn_result).is_err() {
                        checker.error("try-needs-result", span, "`try` propagates the error, so the enclosing function must return Result with the same error type");
                    }
                    walk.result(ok);
                });
                self.infer(operand, None);
            }
            ExprKind::List(elems) => {
                let elem = checker.u.fresh();
                let ty = Ty::List(Box::new(elem.clone()));
                if let Some(exp) = expected {
                    let _ = checker.u.unify(&ty, &exp);
                }
                self.next(move |_, walk| walk.result(ty));
                for expr in elems.into_iter().rev() {
                    self.discard();
                    self.infer(expr, Some(elem.clone()));
                }
            }
            ExprKind::MapLit(entries) => {
                let key = checker.u.fresh();
                let value = checker.u.fresh();
                let ty = Ty::Map(Box::new(key.clone()), Box::new(value.clone()));
                if let Some(exp) = expected {
                    let _ = checker.u.unify(&ty, &exp);
                }
                let written = !entries.is_empty();
                let result_key = key.clone();
                self.next(move |checker, walk| {
                    if written {
                        checker
                            .obligations
                            .push(result_key, span, Requirement::MapKey);
                    }
                    walk.result(ty);
                });
                for (k, v) in entries.into_iter().rev() {
                    self.discard();
                    self.infer(v, Some(value.clone()));
                    self.discard();
                    self.infer(k, Some(key.clone()));
                }
            }
            ExprKind::Tuple(elems) => {
                let expects = match &mut expected.map(|e| checker.u.shallow(&e)) {
                    Some(Ty::Tuple(exps)) if exps.len() == elems.len() => {
                        std::mem::take(exps).into_iter().map(Some).collect()
                    }
                    _ => vec![None; elems.len()],
                };
                let start = self.values.len();
                self.next(move |_, walk| {
                    let elems = walk.values.split_off(start);
                    walk.result(Ty::Tuple(elems));
                });
                for (expr, expected) in elems.into_iter().zip(expects).rev() {
                    self.infer(expr, expected);
                }
            }
        }
    }

    fn binary(
        &mut self,
        checker: &mut Checker<'a>,
        op: BinOp,
        lhs: ExprId,
        rhs: ExprId,
        span: Span,
    ) {
        let otherwise = (op == BinOp::OrElse).then(|| {
            let inner = checker.u.fresh();
            let opt = checker.world.option_of(inner.clone());
            (inner, opt)
        });
        self.next(move |checker, walk| {
            let left = walk.take();
            let expected = match op {
                BinOp::And | BinOp::Or => {
                    checker.unify_at(
                        &left,
                        &Ty::Bool,
                        checker.ast.expr(lhs).span,
                        "the left side",
                    );
                    None
                }
                BinOp::OrElse => {
                    let (inner, opt) = otherwise.as_ref().expect("coalescing types");
                    checker.unify_at(
                        &left,
                        opt,
                        checker.ast.expr(lhs).span,
                        "`??` unwraps an Option, and this",
                    );
                    Some(inner.clone())
                }
                _ => Some(left.clone()),
            };
            walk.next(move |checker, walk| {
                let right = walk.take();
                let ty = match op {
                    BinOp::And | BinOp::Or => {
                        checker.unify_at(
                            &right,
                            &Ty::Bool,
                            checker.ast.expr(rhs).span,
                            "the right side",
                        );
                        Ty::Bool
                    }
                    BinOp::OrElse => otherwise.expect("coalescing types").0,
                    _ => checker.binary_result(op, &left, span),
                };
                walk.result(ty);
            });
            walk.infer(rhs, expected);
        });
        self.infer(lhs, None);
    }
}
