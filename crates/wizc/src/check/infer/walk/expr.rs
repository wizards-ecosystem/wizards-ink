use super::*;

impl<'a> Walk<'a> {
    pub(super) fn expression(
        &mut self,
        checker: &mut Checker<'a>,
        expr: ExprId,
        expected: Option<Ty>,
    ) -> CheckResult<()> {
        let span = checker.ast.expr(expr).span;
        let kind = materialize::copy_expr_kind(checker.budget, &checker.ast.expr(expr).kind)?;
        if checker.const_mode && !const_allowed(&kind) {
            checker.error("const-expr", span, "this must be compile-time evaluable: literals, constants, constructors, arithmetic, and collections of those")?;
            self.result(materialize::scalar_type(self.budget, Ty::Error)?)?;
            return Ok(());
        }
        match kind {
            ExprKind::Missing => {
                checker.probes.missing(checker.budget)?;
                self.result(materialize::scalar_type(self.budget, Ty::Error)?)?;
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
                        format_args!("`{what}` only makes sense inside a loop"),
                    )?;
                }
                self.result(materialize::scalar_type(self.budget, Ty::Never)?)?;
            }
            ExprKind::Return(value) => {
                let ret = checker.copy_ty(&checker.body().ret)?;
                if let Some(value) = value {
                    self.next(|_, walk| {
                        walk.take()?;
                        walk.result(materialize::scalar_type(walk.budget, Ty::Never)?)?;

                        Ok(())
                    })?;
                    self.infer(value, Some(ret))?;
                } else {
                    checker.unify_at(&Ty::unit(), &ret, span, "a bare `return`")?;
                    self.result(materialize::scalar_type(self.budget, Ty::Never)?)?;
                }
            }
            ExprKind::Hole => {
                let ty = match expected {
                    Some(ty) => ty,
                    None => checker.fresh()?,
                };
                checker.push_hole(expr, checker.copy_ty(&ty)?)?;
                self.result(ty)?;
            }
            ExprKind::Int(_) => self.result(materialize::scalar_type(self.budget, Ty::Int)?)?,
            ExprKind::Float(_) => self.result(materialize::scalar_type(self.budget, Ty::Float)?)?,
            ExprKind::Bool(_) => self.result(materialize::scalar_type(self.budget, Ty::Bool)?)?,
            ExprKind::Name(name) => {
                self.result(checker.infer_name(expr, &name, span, expected.as_ref())?)?
            }
            ExprKind::Field {
                base,
                name,
                optional,
            } => {
                if let Some(ty) = checker.field_prefix(expr, base, &name, optional, span)? {
                    self.result(ty)?;
                } else {
                    self.next(move |checker, walk| {
                        let base_ty = walk.take()?;
                        walk.result(
                            checker.field_result(expr, base, base_ty, &name, optional, span)?,
                        )?;

                        Ok(())
                    })?;
                    self.infer(base, None)?;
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
                checker.budget.work(1)?;
                checker.budget.nodes(1)?;
                self.method(super::methods::MethodInput {
                    call: super::probes::CallInput::new(checker.budget, expr, args, span)?,
                    base,
                    name,
                    syntax: MethodSyntax {
                        optional,
                        access_span,
                        open_paren_span,
                    },
                })?;
            }
            ExprKind::Call {
                callee,
                type_args: _,
                args,
            } => self.call(expr, callee, args, span)?,
            ExprKind::Index { base, index } => {
                self.next(move |checker, walk| {
                    let base_ty = walk.take()?;
                    walk.index(checker, expr, base_ty, index, false, span)?;

                    Ok(())
                })?;
                self.infer(base, None)?;
            }
            ExprKind::Str(parts) => {
                self.next(|_, walk| {
                    walk.result(materialize::scalar_type(walk.budget, Ty::Str)?)?;
                    Ok(())
                })?;
                for part in parts.into_iter().rev() {
                    if let StrPart::Hole { expr, format, .. } = part {
                        self.next(move |checker, walk| {
                            let ty = walk.take()?;
                            checker.push_obligation(
                                ty,
                                checker.ast.expr(expr).span,
                                Requirement::Interpolation(format),
                            )?;

                            Ok(())
                        })?;
                        self.infer(expr, None)?;
                    }
                }
            }
            ExprKind::Range { start, end, .. } => {
                self.next(|checker, walk| {
                    walk.result(materialize::struct_type(
                        checker.budget,
                        checker.world.range,
                        Vec::new(),
                    )?)?;
                    Ok(())
                })?;
                for bound in [end, start] {
                    self.next(move |checker, walk| {
                        let ty = walk.take()?;
                        checker.unify_at(
                            &ty,
                            &Ty::Int,
                            checker.ast.expr(bound).span,
                            "a range bound",
                        )?;

                        Ok(())
                    })?;
                    self.infer(bound, None)?;
                }
            }
            ExprKind::Unary { op, operand } => {
                self.next(move |checker, walk| {
                    let ty = walk.take()?;
                    let result = match op {
                        UnOp::Not => {
                            checker.unify_at(&ty, &Ty::Bool, span, "the operand of `!`")?;
                            materialize::scalar_type(checker.budget, Ty::Bool)?
                        }
                        UnOp::Neg => match checker.shallow(&ty)? {
                            Ty::Int => materialize::scalar_type(checker.budget, Ty::Int)?,
                            Ty::Float => materialize::scalar_type(checker.budget, Ty::Float)?,
                            Ty::Error | Ty::Never => {
                                materialize::scalar_type(checker.budget, Ty::Error)?
                            }
                            other => {
                                let shown = checker.show(&other)?;
                                checker.error(
                                    "numeric-op",
                                    span,
                                    format_args!("`-` negates Int or Float, not {shown}"),
                                )?;
                                checker.budget.work(1)?;
                                drop(shown);
                                materialize::scalar_type(checker.budget, Ty::Error)?
                            }
                        },
                    };
                    walk.result(result)?;

                    Ok(())
                })?;
                self.infer(operand, None)?;
            }
            ExprKind::Binary { op, lhs, rhs } => self.binary(checker, op, lhs, rhs, span)?,
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                self.next(move |checker, walk| {
                    let cond_ty = walk.take()?;
                    checker.unify_at(
                        &cond_ty,
                        &Ty::Bool,
                        checker.ast.expr(cond).span,
                        "an `if` condition",
                    )?;
                    let then_expected = checker.copy_optional_ty(expected.as_ref())?;
                    walk.next(move |checker, walk| {
                        let then_ty = walk.take()?;
                        if let Some(other) = else_branch {
                            walk.next(move |checker, walk| {
                                let else_ty = walk.take()?;
                                checker.unify_at(
                                    &else_ty,
                                    &then_ty,
                                    checker.ast.expr(other).span,
                                    "the `else` branch",
                                )?;
                                walk.result(checker.join(&then_ty, &else_ty)?)?;

                                Ok(())
                            })?;
                            walk.infer(other, expected)?;
                        } else {
                            checker.unify_at(
                                &then_ty,
                                &Ty::unit(),
                                checker.ast.expr(then_branch).span,
                                "an `if` without `else` produces no value, so its body",
                            )?;
                            walk.result(materialize::tuple_type(walk.budget, Vec::new())?)?;
                        }

                        Ok(())
                    })?;
                    walk.infer(then_branch, then_expected)?;

                    Ok(())
                })?;
                self.infer(cond, None)?;
            }
            ExprKind::Match { scrutinee, arms } => {
                self.match_expr(scrutinee, arms, expected, span)?
            }
            ExprKind::Block(block) => self.block(checker, block, expected, span)?,
            ExprKind::Closure { .. } => self.closure(expr, expected, true)?,
            ExprKind::Spawn(thunk) => {
                if checker.scope_depth == 0 {
                    checker.error(
                        "spawn-outside-scope",
                        span,
                        "`spawn` needs an enclosing `scope`",
                    )?;
                }
                self.next(move |checker, walk| {
                    let ty = walk.take()?;
                    let result = match &mut checker.shallow(&ty)? {
                        Ty::Fn(_, ret) => {
                            checker.require(
                                ret,
                                Trait::Data,
                                span,
                                "a spawned task owns its result",
                            )?;
                            checker.task_of(ret.take())?
                        }
                        _ => materialize::scalar_type(checker.budget, Ty::Error)?,
                    };
                    walk.result(result)?;

                    Ok(())
                })?;
                self.closure(thunk, None, true)?;
            }
            ExprKind::Scope { body, .. } => {
                checker.scope_depth += 1;
                self.next(|checker, _| {
                    checker.scope_depth -= 1;
                    Ok(())
                })?;
                self.infer(body, expected)?;
            }
            ExprKind::Try(operand) => {
                self.next(move |checker, walk| {
                    let operand_ty = walk.take()?;
                    let ok = checker.fresh()?;
                    let err = checker.fresh()?;
                    let result_ty = checker.result_of(checker.copy_ty(&ok)?, checker.copy_ty(&err)?)?;
                    if checker.unify(&operand_ty, &result_ty)?.is_err() {
                        let shown = checker.show(&operand_ty)?;
                        checker.error("try-operand", checker.ast.expr(operand).span, format_args!("`try` unwraps a Result, but this has type {shown}"))?;
                        checker.budget.work(1)?;
                        drop(shown);
                        walk.result(materialize::scalar_type(walk.budget, Ty::Error)?)?;
                        return Ok(());
                    }
                    let ret = checker.copy_ty(&checker.body().ret)?;
                    let ret_ok = checker.fresh()?;
                    let fn_result = checker.result_of(ret_ok, err)?;
                    if checker.unify(&ret, &fn_result)?.is_err() {
                        checker.error("try-needs-result", span, "`try` propagates the error, so the enclosing function must return Result with the same error type")?;
                    }
                    walk.result(ok)?;

Ok(())
})?;
                self.infer(operand, None)?;
            }
            ExprKind::List(elems) => {
                let elem = checker.fresh()?;
                let ty = checker.list_of(checker.copy_ty(&elem)?)?;
                if let Some(exp) = expected {
                    let _ = checker.unify(&ty, &exp)?;
                }
                self.next(move |_, walk| {
                    walk.result(ty)?;
                    Ok(())
                })?;
                for expr in elems.into_iter().rev() {
                    self.discard()?;
                    self.infer(expr, Some(checker.copy_ty(&elem)?))?;
                }
            }
            ExprKind::MapLit(entries) => {
                let key = checker.fresh()?;
                let value = checker.fresh()?;
                let ty = checker.map_of(checker.copy_ty(&key)?, checker.copy_ty(&value)?)?;
                if let Some(exp) = expected {
                    let _ = checker.unify(&ty, &exp)?;
                }
                let written = !entries.is_empty();
                let result_key = checker.copy_ty(&key)?;
                self.next(move |checker, walk| {
                    if written {
                        checker.push_obligation(result_key, span, Requirement::MapKey)?;
                    }
                    walk.result(ty)?;

                    Ok(())
                })?;
                for (k, v) in entries.into_iter().rev() {
                    self.discard()?;
                    self.infer(v, Some(checker.copy_ty(&value)?))?;
                    self.discard()?;
                    self.infer(k, Some(checker.copy_ty(&key)?))?;
                }
            }
            ExprKind::Tuple(elems) => {
                let expects = match &mut expected.map(|e| checker.shallow(&e)).transpose()? {
                    Some(Ty::Tuple(exps)) if exps.len() == elems.len() => {
                        let mut output = Vec::new();
                        crate::compiler_control::materialize::reserve_vec(
                            checker.budget,
                            &mut output,
                            &mut 0,
                            exps.len(),
                        )?;
                        for value in std::mem::take(exps) {
                            checker.budget.work(1)?;
                            output.push(Some(value));
                        }
                        output
                    }
                    _ => materialize::sequence(checker.budget, &elems, |_| Ok(None))?,
                };
                let start = self.values.len();
                self.next(move |checker, walk| {
                    let elems = walk.take_many(start)?;
                    walk.result(checker.tuple_type(elems)?)?;

                    Ok(())
                })?;
                for (expr, expected) in elems.into_iter().zip(expects).rev() {
                    self.infer(expr, expected)?;
                }
            }
        }

        Ok(())
    }

    fn binary(
        &mut self,
        checker: &mut Checker<'a>,
        op: BinOp,
        lhs: ExprId,
        rhs: ExprId,
        span: Span,
    ) -> CheckResult<()> {
        let otherwise = if op == BinOp::OrElse {
            let inner = checker.fresh()?;
            let opt = checker.option_of(checker.copy_ty(&inner)?)?;
            Some((inner, opt))
        } else {
            None
        };
        self.next(move |checker, walk| {
            let left = walk.take()?;
            let expected = match op {
                BinOp::And | BinOp::Or => {
                    checker.unify_at(
                        &left,
                        &Ty::Bool,
                        checker.ast.expr(lhs).span,
                        "the left side",
                    )?;
                    None
                }
                BinOp::OrElse => {
                    let (inner, opt) = otherwise.as_ref().expect("coalescing types");
                    checker.unify_at(
                        &left,
                        opt,
                        checker.ast.expr(lhs).span,
                        "`??` unwraps an Option, and this",
                    )?;
                    Some(checker.copy_ty(inner)?)
                }
                _ => Some(checker.copy_ty(&left)?),
            };
            walk.next(move |checker, walk| {
                let right = walk.take()?;
                let ty = match op {
                    BinOp::And | BinOp::Or => {
                        checker.unify_at(
                            &right,
                            &Ty::Bool,
                            checker.ast.expr(rhs).span,
                            "the right side",
                        )?;
                        materialize::scalar_type(checker.budget, Ty::Bool)?
                    }
                    BinOp::OrElse => otherwise.expect("coalescing types").0,
                    _ => checker.binary_result(op, &left, span)?,
                };
                walk.result(ty)?;

                Ok(())
            })?;
            walk.infer(rhs, expected)?;

            Ok(())
        })?;
        self.infer(lhs, None)?;

        Ok(())
    }
}
