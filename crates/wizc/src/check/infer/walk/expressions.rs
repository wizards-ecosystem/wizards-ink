use crate::check::infer::obligations::Operator;
use crate::check::transaction::retire;

use super::*;

impl<'budget> Walk<'budget> {
    pub(super) fn expression(
        &mut self,
        checker: &mut Checker<'budget>,
        expr: ExprId,
        expected: Option<Ty>,
    ) -> CheckResult<()> {
        let span = checker.ast.expr(expr).span;
        let kind = materialize::copy_expr_kind(checker.budget, &checker.ast.expr(expr).kind)?;
        if checker.const_mode && !const_allowed(&kind) {
            checker.error("const-expr", span, "this must be compile-time evaluable: literals, constants, constructors, arithmetic, and collections of those")?;
            self.result(materialize::error_type(self.budget)?)?;
            return Ok(());
        }
        match kind {
            ExprKind::Missing(children) => {
                checker.probes.missing(checker.budget)?;
                self.result(materialize::error_type(self.budget)?)?;
                for child in children.into_iter().rev() {
                    self.budget.work(1)?;
                    self.discard()?;
                    self.infer(child, None)?;
                }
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
                self.result(materialize::never_type(self.budget)?)?;
            }
            ExprKind::Return(value) => {
                let ret = checker.copy_ty(&checker.body().ret)?;
                if let Some(value) = value {
                    self.next(|_, walk| {
                        walk.take()?;
                        walk.result(materialize::never_type(walk.budget)?)?;

                        Ok(())
                    })?;
                    self.infer(value, Some(ret))?;
                } else {
                    let budget = checker.budget;
                    let result = (|| {
                        let unit = materialize::unit_type(budget)?;
                        let result = checker.unify_at(&unit, &ret, span, "a bare `return`");
                        retire::finish(budget, unit, result)
                    })();
                    retire::finish(budget, ret, result)?;
                    self.result(materialize::never_type(self.budget)?)?;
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
            ExprKind::Int(value) => {
                let ty = checker.int_literal(value, expected.as_ref(), span)?;
                self.result(ty)?
            }
            ExprKind::Float(value) => {
                let ty = checker.float_literal(value, expected.as_ref(), span)?;
                self.result(ty)?
            }
            ExprKind::Bool(_) => self.result(materialize::bool_type(self.budget)?)?,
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
                    expected,
                })?;
            }
            ExprKind::Call {
                callee,
                type_args: _,
                args,
            } => self.call(expr, callee, args, span, expected)?,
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
                    walk.result(materialize::str_type(walk.budget)?)?;
                    Ok(())
                })?;
                for part in parts.into_iter().rev() {
                    if let StrPart::Hole { expr, format, .. } = part {
                        self.next(move |checker, walk| {
                            let ty = walk.take()?;
                            checker.push_interpolation_obligation(
                                ty,
                                checker.ast.expr(expr).span,
                                format,
                            )?;

                            Ok(())
                        })?;
                        self.infer(expr, None)?;
                    }
                }
            }
            ExprKind::Range { start, end, .. } => {
                self.next(|checker, walk| {
                    walk.result(materialize::empty_struct_type(
                        checker.budget,
                        checker.world.range,
                    )?)?;
                    Ok(())
                })?;
                for bound in [end, start] {
                    self.next(move |checker, walk| {
                        let ty = walk.take()?;
                        let budget = checker.budget;
                        let result = (|| {
                            let expected = materialize::int_type(budget)?;
                            let result = checker.unify_at(
                                &ty,
                                &expected,
                                checker.ast.expr(bound).span,
                                "a range bound",
                            );
                            retire::finish(budget, expected, result)
                        })();
                        retire::finish(budget, ty, result)?;

                        Ok(())
                    })?;
                    self.infer(bound, None)?;
                }
            }
            ExprKind::Unary { op, operand } => {
                let operator = match op {
                    UnOp::Neg => Some(Operator::Negate),
                    UnOp::BitNot => Some(Operator::Flip),
                    UnOp::Not => None,
                };
                let hole = matches!(checker.ast.expr(operand).kind, ExprKind::Hole);
                let mut hint = None;
                let mut refused = None;
                if numeric_literal(&checker.ast.expr(operand).kind) {
                    hint = checker.literal_hint(expected.as_ref())?;
                } else if let (true, Some(operator), Some(expected)) = (hole, operator, expected) {
                    let shape = checker.shallow(&expected)?;
                    if operator.accepts(&shape) {
                        hint = Some(expected);
                    } else if !matches!(shape, Ty::Var(_) | Ty::Error | Ty::Never) {
                        refused = Some(expected);
                    }
                }
                self.next(move |checker, walk| {
                    let ty = walk.take()?;
                    let result = match op {
                        UnOp::Not => {
                            let budget = checker.budget;
                            let result = (|| {
                                let expected = materialize::bool_type(budget)?;
                                let result =
                                    checker.unify_at(&ty, &expected, span, "the operand of `!`");
                                retire::finish(budget, expected, result)
                            })();
                            retire::finish(budget, ty, result)?;
                            materialize::bool_type(checker.budget)?
                        }
                        UnOp::Neg => match checker.shallow(&ty)? {
                            Ty::Int => materialize::int_type(checker.budget)?,
                            Ty::Float => materialize::float_type(checker.budget)?,
                            Ty::Fixed(kind) if kind.signed() => {
                                materialize::integer_type(checker.budget, kind)?
                            }
                            Ty::Raw(kind) => materialize::raw_type(checker.budget, kind)?,
                            Ty::Never => materialize::never_type(checker.budget)?,
                            Ty::Error => materialize::error_type(checker.budget)?,
                            Ty::Var(_) if refused.is_none() => {
                                checker.open_operand(&ty, span, Operator::Negate)?
                            }
                            other => checker.refuse_unary(
                                Operator::Negate,
                                refused.as_ref().unwrap_or(&other),
                                span,
                            )?,
                        },
                        UnOp::BitNot => match checker.shallow(&ty)? {
                            Ty::Int => materialize::int_type(checker.budget)?,
                            Ty::Fixed(kind) => materialize::integer_type(checker.budget, kind)?,
                            Ty::Never => materialize::never_type(checker.budget)?,
                            Ty::Error => materialize::error_type(checker.budget)?,
                            Ty::Var(_) if refused.is_none() => {
                                checker.open_operand(&ty, span, Operator::Flip)?
                            }
                            other => checker.refuse_unary(
                                Operator::Flip,
                                refused.as_ref().unwrap_or(&other),
                                span,
                            )?,
                        },
                    };
                    walk.result(result)?;

                    Ok(())
                })?;
                self.infer(operand, hint)?;
            }
            ExprKind::Binary { op, lhs, rhs } => {
                self.binary(checker, op, (lhs, rhs), span, expected)?
            }
            ExprKind::Chain { operands, ops } => self.chain(checker, operands, ops, span)?,
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                self.next(move |checker, walk| {
                    let cond_ty = walk.take()?;
                    let budget = checker.budget;
                    let result = (|| {
                        let expected_bool = materialize::bool_type(budget)?;
                        let result = checker.unify_at(
                            &cond_ty,
                            &expected_bool,
                            checker.ast.expr(cond).span,
                            "an `if` condition",
                        );
                        retire::finish(budget, expected_bool, result)
                    })();
                    retire::finish(budget, cond_ty, result)?;
                    let then_expected = checker.copy_optional_ty(expected.as_ref())?;
                    walk.next(move |checker, walk| {
                        let then_ty = walk.take()?;
                        if let Some(other) = else_branch {
                            walk.next(move |checker, walk| {
                                let else_ty = walk.take()?;
                                let joined = checker.meet_branch(
                                    &else_ty,
                                    &then_ty,
                                    checker.ast.expr(other).span,
                                    "the `else` branch",
                                )?;
                                walk.result(joined)?;

                                Ok(())
                            })?;
                            walk.infer(other, expected)?;
                        } else {
                            let budget = checker.budget;
                            let result = (|| {
                                let unit = materialize::unit_type(budget)?;
                                let result = checker.unify_at(
                                    &then_ty,
                                    &unit,
                                    checker.ast.expr(then_branch).span,
                                    "an `if` without `else` produces no value, so its body",
                                );
                                retire::finish(budget, unit, result)
                            })();
                            retire::finish(budget, then_ty, result)?;
                            walk.result(materialize::unit_type(walk.budget)?)?;
                        }

                        Ok(())
                    })?;
                    walk.infer(then_branch, then_expected)?;

                    Ok(())
                })?;
                self.infer(cond, None)?;
            }
            ExprKind::Match {
                scrutinee,
                arms,
                source,
            } => self.match_expr(scrutinee, arms, source, expected, span)?,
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
                        Ty::Fn(_, ret, _) => {
                            checker.require(
                                ret,
                                Trait::Transfer,
                                span,
                                "a spawned task hands its result to whoever joins it",
                            )?;
                            checker.task_of(ret.take())?
                        }
                        _ => materialize::error_type(checker.budget)?,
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
                    if !checker.unify_compatible(&operand_ty, &result_ty)? {
                        let shown = checker.show(&operand_ty)?;
                        shown.retire_in(checker.budget, |shown| {
                            checker.error("try-operand", checker.ast.expr(operand).span, format_args!("`try` unwraps a Result, but this has type {shown}"))
                        })?;
                        walk.result(materialize::error_type(walk.budget)?)?;
                        return Ok(());
                    }
                    let ret = checker.copy_ty(&checker.body().ret)?;
                    let ret_ok = checker.fresh()?;
                    let target = checker.fresh()?;
                    let fn_result = checker.result_of(ret_ok, checker.copy_ty(&target)?)?;
                    if checker.unify_compatible(&ret, &fn_result)? {
                        checker.propagate_error(expr, err, target, span)?;
                    } else {
                        checker.error("try-needs-result", span, "`try` propagates the error, so the enclosing function must return Result")?;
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
                    checker.unify_compatible(&ty, &exp)?;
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
                    checker.unify_compatible(&ty, &exp)?;
                }
                let written = !entries.is_empty();
                let result_key = checker.copy_ty(&key)?;
                self.next(move |checker, walk| {
                    if written {
                        checker.push_map_key_obligation(result_key, span)?;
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
        checker: &mut Checker<'budget>,
        op: BinOp,
        (lhs, rhs): (ExprId, ExprId),
        span: Span,
        expected: Option<Ty>,
    ) -> CheckResult<()> {
        let shift = matches!(op, BinOp::Shl | BinOp::Shr);
        let symmetric = !shift && !matches!(op, BinOp::And | BinOp::Or | BinOp::OrElse);
        let literal_lhs = numeric_literal(&checker.ast.expr(lhs).kind);
        let lhs_hint = if literal_lhs && op.numeric().is_some() {
            checker.literal_hint(expected.as_ref())?
        } else {
            None
        };
        if literal_lhs
            && symmetric
            && lhs_hint.is_none()
            && !numeric_literal(&checker.ast.expr(rhs).kind)
            && !matches!(checker.ast.expr(rhs).kind, ExprKind::Hole)
        {
            return self.literal_left(op, (lhs, rhs), span);
        }
        let otherwise = if op == BinOp::OrElse {
            let inner = checker.fresh()?;
            let opt = checker.option_of(checker.copy_ty(&inner)?)?;
            Some((inner, opt))
        } else {
            None
        };
        self.next(move |checker, walk| {
            let mut left = Some(walk.take()?);
            let expected = match op {
                BinOp::And | BinOp::Or => {
                    let left = left.take().expect("a boolean left operand");
                    let budget = checker.budget;
                    let result = (|| {
                        let expected_bool = materialize::bool_type(budget)?;
                        let result = checker.unify_at(
                            &left,
                            &expected_bool,
                            checker.ast.expr(lhs).span,
                            "the left side",
                        );
                        retire::finish(budget, expected_bool, result)
                    })();
                    retire::finish(budget, left, result)?;
                    None
                }
                BinOp::OrElse => {
                    let (inner, opt) = otherwise.as_ref().expect("coalescing types");
                    checker.unify_at(
                        left.as_ref().expect("a left operand"),
                        opt,
                        checker.ast.expr(lhs).span,
                        "`??` unwraps an Option, and this",
                    )?;
                    Some(checker.copy_ty(inner)?)
                }
                BinOp::Shl | BinOp::Shr => Some(materialize::int_type(checker.budget)?),
                _ => Some(checker.copy_ty(left.as_ref().expect("a left operand"))?),
            };
            walk.next(move |checker, walk| {
                let right = walk.take()?;
                let ty = match op {
                    BinOp::And | BinOp::Or => {
                        let budget = checker.budget;
                        let result = (|| {
                            let expected_bool = materialize::bool_type(budget)?;
                            let result = checker.unify_at(
                                &right,
                                &expected_bool,
                                checker.ast.expr(rhs).span,
                                "the right side",
                            );
                            retire::finish(budget, expected_bool, result)
                        })();
                        retire::finish(budget, right, result)?;
                        materialize::bool_type(checker.budget)?
                    }
                    BinOp::OrElse => otherwise.expect("coalescing types").0,
                    _ => checker.binary_result(
                        op,
                        left.as_ref().expect("a binary left operand"),
                        span,
                    )?,
                };
                walk.result(ty)?;

                Ok(())
            })?;
            walk.infer(rhs, expected)?;

            Ok(())
        })?;
        self.infer(lhs, lhs_hint)?;

        Ok(())
    }

    /// Every operand is expected to have the first one's type, and that type
    /// needs the total order once, after the last operand is known. A literal
    /// first operand takes the second operand's type, as in [`Self::binary`].
    fn chain(
        &mut self,
        checker: &mut Checker<'budget>,
        operands: Vec<ExprId>,
        ops: Vec<BinOp>,
        span: Span,
    ) -> CheckResult<()> {
        let first = operands[0];
        let second = operands[1];
        if numeric_literal(&checker.ast.expr(first).kind)
            && !numeric_literal(&checker.ast.expr(second).kind)
            && !matches!(checker.ast.expr(second).kind, ExprKind::Hole)
        {
            self.next(move |checker, walk| {
                let right = walk.take()?;
                let hint = checker.literal_hint(Some(&right))?;
                walk.next(move |checker, walk| {
                    let left = walk.take()?;
                    checker.unify_at(
                        &right,
                        &left,
                        checker.ast.expr(second).span,
                        "this expression",
                    )?;
                    walk.chain_operand(checker, operands, ops[0], 2, left, span)
                })?;
                walk.infer(first, hint)
            })?;
            return self.infer(second, None);
        }
        self.next(move |checker, walk| {
            let left = walk.take()?;
            walk.chain_operand(checker, operands, ops[0], 1, left, span)
        })?;
        self.infer(first, None)
    }

    /// `0xFF & b`: a literal on the left takes the right operand's domain, so
    /// the right is checked first. A mismatch is still reported on the right,
    /// where checking left to right reports it.
    fn literal_left(
        &mut self,
        op: BinOp,
        (lhs, rhs): (ExprId, ExprId),
        span: Span,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let right = walk.take()?;
            let hint = checker.literal_hint(Some(&right))?;
            walk.next(move |checker, walk| {
                let left = walk.take()?;
                checker.unify_at(&right, &left, checker.ast.expr(rhs).span, "this expression")?;
                let ty = checker.binary_result(op, &left, span)?;
                walk.result(ty)?;
                Ok(())
            })?;
            walk.infer(lhs, hint)?;
            Ok(())
        })?;
        self.infer(rhs, None)?;
        Ok(())
    }

    fn chain_operand(
        &mut self,
        checker: &mut Checker<'budget>,
        operands: Vec<ExprId>,
        op: BinOp,
        index: usize,
        first: Ty,
        span: Span,
    ) -> CheckResult<()> {
        let Some(&operand) = operands.get(index) else {
            let ty = checker.binary_result(op, &first, span)?;
            self.result(ty)?;
            return Ok(());
        };
        let expected = checker.copy_ty(&first)?;
        self.next(move |checker, walk| {
            walk.take()?;
            walk.chain_operand(checker, operands, op, index + 1, first, span)
        })?;
        self.infer(operand, Some(expected))
    }
}

pub(in crate::check::infer) fn numeric_literal(kind: &ExprKind) -> bool {
    matches!(kind, ExprKind::Int(_) | ExprKind::Float(_))
}
