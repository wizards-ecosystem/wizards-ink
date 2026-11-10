use crate::ast::{self, BinOp, ExprId, ExprKind, StrPart, UnOp};
use crate::check::infer::obligations::Operator;
use crate::check::infer::primitives::const_allowed;
use crate::check::infer::{CheckResult, Checker, MethodSyntax, materialize};
use crate::check::traits::Trait;
use crate::check::transaction::retire;
use crate::check::types::Ty;
use crate::compiler_control::materialize::reserve_vec;
use crate::span::Span;

use super::Walk;

impl<'input> Walk<'input> {
    pub(super) fn expression(
        &mut self,
        checker: &mut Checker<'input>,
        expr: ExprId,
        expected: Option<Ty>,
    ) -> CheckResult<()> {
        let span = checker.ast.expr(expr).span;
        let kind = materialize::copy_expr_kind(checker.budget, &checker.ast.expr(expr).kind)?;
        if checker.const_mode && !const_allowed(&kind) {
            checker.error("const-expr", span, "this must be compile-time evaluable: literals, constants, constructors, arithmetic, and collections of those")?;
            self.result(materialize::error_type(checker.budget)?)?;
            return Ok(());
        }
        match kind {
            ExprKind::Missing(children) => self.missing(checker, children)?,
            ExprKind::Break => self.loop_exit(checker, "break", span)?,
            ExprKind::Continue => self.loop_exit(checker, "continue", span)?,
            ExprKind::Return(value) => self.return_expr(checker, value, span)?,
            ExprKind::Hole => self.hole_expression(checker, expr, expected)?,
            ExprKind::Int(value) => {
                self.result(checker.int_literal(value, expected.as_ref(), span)?)?;
            }
            ExprKind::Float(value) => {
                self.result(checker.float_literal(value, expected.as_ref(), span)?)?;
            }
            ExprKind::Bool(_) => self.result(materialize::bool_type(checker.budget)?)?,
            ExprKind::Name(name) => {
                self.result(checker.infer_name(expr, &name, span, expected.as_ref())?)?;
            }
            ExprKind::Field {
                base,
                name,
                optional,
            } => self.field(checker, expr, base, name, optional, span)?,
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
            ExprKind::Index { base, index } => self.index_expr(expr, base, index, span)?,
            ExprKind::Str(parts) => self.interpolation(parts)?,
            ExprKind::Range { start, end, .. } => self.range(start, end)?,
            ExprKind::Unary { op, operand } => self.unary(checker, op, operand, span, expected)?,
            ExprKind::Binary { op, lhs, rhs } => {
                self.binary(checker, op, (lhs, rhs), span, expected.as_ref())?;
            }
            ExprKind::Chain { operands, ops } => self.chain(checker, operands, ops, span)?,
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => self.if_expr(condition, then_branch, else_branch, expected)?,
            ExprKind::Match {
                scrutinee,
                arms,
                source,
            } => self.match_expr(scrutinee, arms, source, expected, span)?,
            ExprKind::Block(block) => self.block(checker, block, expected, span)?,
            ExprKind::Closure { .. } => self.closure(expr, expected, true)?,
            ExprKind::Spawn(thunk) => self.spawn(checker, thunk, span)?,
            ExprKind::Supervise { policy, thunk } => {
                self.supervise(checker, policy, thunk, span)?;
            }
            ExprKind::Scope { body, .. } => self.scope(checker, body, expected)?,
            ExprKind::Try(operand) => {
                self.next(move |checker, walk| walk.try_result(checker, expr, operand, span))?;
                self.infer(operand, None)?;
            }
            ExprKind::List(items) => self.list(checker, items, expected)?,
            ExprKind::MapLit(entries) => self.map_literal(checker, entries, span, expected)?,
            ExprKind::Tuple(items) => self.tuple(checker, items, expected)?,
        }
        Ok(())
    }

    fn missing(&mut self, checker: &mut Checker<'input>, children: Vec<ExprId>) -> CheckResult<()> {
        checker.probes.missing(checker.budget)?;
        self.result(materialize::error_type(checker.budget)?)?;
        for child in children.into_iter().rev() {
            checker.budget.work(1)?;
            self.discard()?;
            self.infer(child, None)?;
        }
        Ok(())
    }

    fn loop_exit(
        &mut self,
        checker: &mut Checker<'input>,
        what: &str,
        span: Span,
    ) -> CheckResult<()> {
        if checker.body().loop_depth == 0 {
            checker.error(
                "outside-loop",
                span,
                format_args!("`{what}` only makes sense inside a loop"),
            )?;
        }
        self.result(materialize::never_type(checker.budget)?)
    }

    fn return_expr(
        &mut self,
        checker: &mut Checker<'input>,
        value: Option<ExprId>,
        span: Span,
    ) -> CheckResult<()> {
        let return_type = checker.copy_ty(&checker.body().return_type)?;
        if let Some(value) = value {
            self.next(|_, walk| {
                walk.take()?;
                walk.result(materialize::never_type(checker.budget)?)
            })?;
            self.infer(value, Some(return_type))?;
        } else {
            let budget = checker.budget;
            let result = (|| {
                let unit = materialize::unit_type(budget)?;
                let result = checker.unify_at(&unit, &return_type, span, "a bare `return`");
                retire::finish(budget, unit, result)
            })();
            retire::finish(budget, return_type, result)?;
            self.result(materialize::never_type(checker.budget)?)?;
        }
        Ok(())
    }

    fn hole_expression(
        &mut self,
        checker: &mut Checker<'input>,
        expr: ExprId,
        expected: Option<Ty>,
    ) -> CheckResult<()> {
        let ty = match expected {
            Some(ty) => ty,
            None => checker.fresh()?,
        };
        checker.push_hole(expr, checker.copy_ty(&ty)?)?;
        self.result(ty)
    }

    fn field(
        &mut self,
        checker: &mut Checker<'input>,
        expr: ExprId,
        base: ExprId,
        name: ast::Name,
        optional: bool,
        span: Span,
    ) -> CheckResult<()> {
        if let Some(ty) = checker.field_prefix(expr, base, &name, optional, span)? {
            self.result(ty)?;
        } else {
            self.next(move |checker, walk| {
                let base_ty = walk.take()?;
                walk.result(checker.field_result(expr, base, base_ty, &name, optional, span)?)
            })?;
            self.infer(base, None)?;
        }
        Ok(())
    }

    fn index_expr(
        &mut self,
        expr: ExprId,
        base: ExprId,
        index: ExprId,
        span: Span,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let base_ty = walk.take()?;
            walk.index(checker, expr, &base_ty, index, false, span)
        })?;
        self.infer(base, None)
    }

    fn interpolation(&mut self, parts: Vec<StrPart>) -> CheckResult<()> {
        self.next(|_, walk| {
            walk.result(materialize::str_type(walk.budget)?)?;
            Ok(())
        })?;
        for part in parts.into_iter().rev() {
            if let StrPart::Hole { expr, format, .. } = part {
                self.next(move |checker, walk| {
                    let ty = walk.take()?;
                    checker.push_interpolation_obligation(ty, checker.ast.expr(expr).span, format)
                })?;
                self.infer(expr, None)?;
            }
        }
        Ok(())
    }

    fn range(&mut self, start: ExprId, end: ExprId) -> CheckResult<()> {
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
                checker.consume_as(
                    ty,
                    materialize::int_type,
                    checker.ast.expr(bound).span,
                    "a range bound",
                )
            })?;
            self.infer(bound, None)?;
        }
        Ok(())
    }

    fn unary(
        &mut self,
        checker: &mut Checker<'input>,
        op: UnOp,
        operand: ExprId,
        span: Span,
        expected: Option<Ty>,
    ) -> CheckResult<()> {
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
                    checker.consume_as(ty, materialize::bool_type, span, "the operand of `!`")?;
                    materialize::bool_type(checker.budget)?
                }
                UnOp::Neg => match checker.shallow(&ty)? {
                    Ty::Int => materialize::int_type(checker.budget)?,
                    Ty::Float => materialize::float_type(checker.budget)?,
                    Ty::Fixed(kind) if kind.is_signed() => {
                        materialize::integer_type(checker.budget, kind)?
                    }
                    Ty::Raw(kind) => materialize::raw_type(checker.budget, kind)?,
                    Ty::Never => materialize::never_type(checker.budget)?,
                    Ty::Error => materialize::error_type(checker.budget)?,
                    Ty::Var(_) if refused.is_none() => {
                        checker.open_operand(&ty, span, Operator::Negate)?
                    }
                    other => checker.reject_unary(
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
                    other => checker.reject_unary(
                        Operator::Flip,
                        refused.as_ref().unwrap_or(&other),
                        span,
                    )?,
                },
            };
            walk.result(result)
        })?;
        self.infer(operand, hint)
    }

    fn binary(
        &mut self,
        checker: &mut Checker<'input>,
        op: BinOp,
        (lhs, rhs): (ExprId, ExprId),
        span: Span,
        expected: Option<&Ty>,
    ) -> CheckResult<()> {
        let shift = matches!(op, BinOp::Shl | BinOp::Shr);
        let symmetric = !shift && !matches!(op, BinOp::And | BinOp::Or | BinOp::OrElse);
        let literal_lhs = numeric_literal(&checker.ast.expr(lhs).kind);
        let lhs_hint = if literal_lhs && op.numeric().is_some() {
            checker.literal_hint(expected)?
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
            let option = checker.option_of(checker.copy_ty(&inner)?)?;
            Some((inner, option))
        } else {
            None
        };
        self.next(move |checker, walk| {
            let mut left = Some(walk.take()?);
            let expected = match op {
                BinOp::And | BinOp::Or => {
                    let left = left.take().expect("a boolean left operand");
                    checker.consume_as(
                        left,
                        materialize::bool_type,
                        checker.ast.expr(lhs).span,
                        "the left side",
                    )?;
                    None
                }
                BinOp::OrElse => {
                    let (inner, option) = otherwise.as_ref().expect("coalescing types");
                    checker.unify_at(
                        left.as_ref().expect("a left operand"),
                        option,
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
                        checker.consume_as(
                            right,
                            materialize::bool_type,
                            checker.ast.expr(rhs).span,
                            "the right side",
                        )?;
                        materialize::bool_type(checker.budget)?
                    }
                    BinOp::OrElse => otherwise.expect("coalescing types").0,
                    _ => checker.binary_result(
                        op,
                        left.as_ref().expect("a binary left operand"),
                        span,
                    )?,
                };
                walk.result(ty)
            })?;
            walk.infer(rhs, expected)
        })?;
        self.infer(lhs, lhs_hint)
    }

    /// Every operand is expected to have the first one's type; a literal first operand takes the second's.
    fn chain(
        &mut self,
        checker: &mut Checker<'input>,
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

    fn if_expr(
        &mut self,
        condition: ExprId,
        then_branch: ExprId,
        else_branch: Option<ExprId>,
        expected: Option<Ty>,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let condition_ty = walk.take()?;
            checker.consume_as(
                condition_ty,
                materialize::bool_type,
                checker.ast.expr(condition).span,
                "an `if` condition",
            )?;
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
                        walk.result(joined)
                    })?;
                    walk.infer(other, expected)?;
                } else {
                    checker.consume_as(
                        then_ty,
                        materialize::unit_type,
                        checker.ast.expr(then_branch).span,
                        "an `if` without `else` produces no value, so its body",
                    )?;
                    walk.result(materialize::unit_type(checker.budget)?)?;
                }
                Ok(())
            })?;
            walk.infer(then_branch, then_expected)
        })?;
        self.infer(condition, None)
    }

    fn spawn(
        &mut self,
        checker: &mut Checker<'input>,
        thunk: ExprId,
        span: Span,
    ) -> CheckResult<()> {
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
                Ty::Fn(_, return_type, _) => {
                    checker.require(
                        return_type,
                        Trait::Transfer,
                        span,
                        "a spawned task hands its result to whoever joins it",
                    )?;
                    checker.task_of(return_type.take())?
                }
                _ => materialize::error_type(checker.budget)?,
            };
            walk.result(result)
        })?;
        self.closure(thunk, None, true)
    }

    fn supervise(
        &mut self,
        checker: &mut Checker<'input>,
        policy: Option<ExprId>,
        thunk: ExprId,
        span: Span,
    ) -> CheckResult<()> {
        let (Some(restart), Some(_)) = (
            checker.prelude_struct_type("Restart")?,
            checker.prelude_struct_type("Fault")?,
        ) else {
            checker.error(
                "supervise-needs-prelude",
                span,
                "`supervise` returns the prelude's `Fault`, and this check has no prelude",
            )?;
            self.result(materialize::error_type(checker.budget)?)?;
            return Ok(());
        };
        let finish = move |checker: &mut Checker<'input>, walk: &mut Self| {
            let ty = walk.take()?;
            let result = match &mut checker.shallow(&ty)? {
                Ty::Fn(_, return_type, _) => {
                    checker.require(
                        return_type,
                        Trait::Transfer,
                        span,
                        "a supervised body hands its value to the code that drew the domain",
                    )?;
                    let fault = checker
                        .prelude_struct_type("Fault")?
                        .expect("the prelude declared `Fault` above");
                    checker.result_of(return_type.take(), fault)?
                }
                _ => materialize::error_type(checker.budget)?,
            };
            walk.result(result)
        };
        match policy {
            None => {
                self.next(finish)?;
                self.closure(thunk, None, true)
            }
            Some(policy) => {
                self.next(move |checker, walk| {
                    let found = walk.take()?;
                    checker.unify_at(
                        &found,
                        &restart,
                        checker.ast.expr(policy).span,
                        "a `supervise` policy",
                    )?;
                    walk.next(finish)?;
                    walk.closure(thunk, None, true)
                })?;
                self.infer(policy, None)
            }
        }
    }

    fn scope(
        &mut self,
        checker: &mut Checker<'input>,
        body: ExprId,
        expected: Option<Ty>,
    ) -> CheckResult<()> {
        checker.scope_depth += 1;
        self.next(|checker, _| {
            checker.scope_depth -= 1;
            Ok(())
        })?;
        self.infer(body, expected)
    }

    fn try_result(
        &mut self,
        checker: &mut Checker<'input>,
        expr: ExprId,
        operand: ExprId,
        span: Span,
    ) -> CheckResult<()> {
        let operand_ty = self.take()?;
        let ok = checker.fresh()?;
        let err = checker.fresh()?;
        let result_ty = checker.result_of(checker.copy_ty(&ok)?, checker.copy_ty(&err)?)?;
        if !checker.unify_compatible(&operand_ty, &result_ty)? {
            let shown = checker.show(&operand_ty)?;
            shown.retire_in(checker.budget, |shown| {
                checker.error(
                    "try-operand",
                    checker.ast.expr(operand).span,
                    format_args!("`try` unwraps a Result, but this has type {shown}"),
                )
            })?;
            self.result(materialize::error_type(checker.budget)?)?;
            return Ok(());
        }
        let return_type = checker.copy_ty(&checker.body().return_type)?;
        let return_ok = checker.fresh()?;
        let target = checker.fresh()?;
        let fn_result = checker.result_of(return_ok, checker.copy_ty(&target)?)?;
        if checker.unify_compatible(&return_type, &fn_result)? {
            checker.propagate_error(expr, err, target, span)?;
        } else {
            checker.error(
                "try-needs-result",
                span,
                "`try` propagates the error, so the enclosing function must return Result",
            )?;
        }
        self.result(ok)
    }

    fn list(
        &mut self,
        checker: &mut Checker<'input>,
        items: Vec<ExprId>,
        expected: Option<Ty>,
    ) -> CheckResult<()> {
        let element = checker.fresh()?;
        let ty = checker.list_of(checker.copy_ty(&element)?)?;
        if let Some(expected_ty) = expected {
            checker.unify_compatible(&ty, &expected_ty)?;
        }
        self.next(move |_, walk| {
            walk.result(ty)?;
            Ok(())
        })?;
        for expr in items.into_iter().rev() {
            self.discard()?;
            self.infer(expr, Some(checker.copy_ty(&element)?))?;
        }
        Ok(())
    }

    fn map_literal(
        &mut self,
        checker: &mut Checker<'input>,
        entries: Vec<(ExprId, ExprId)>,
        span: Span,
        expected: Option<Ty>,
    ) -> CheckResult<()> {
        let key = checker.fresh()?;
        let value = checker.fresh()?;
        let ty = checker.map_of(checker.copy_ty(&key)?, checker.copy_ty(&value)?)?;
        if let Some(expected_ty) = expected {
            checker.unify_compatible(&ty, &expected_ty)?;
        }
        let written = !entries.is_empty();
        let result_key = checker.copy_ty(&key)?;
        self.next(move |checker, walk| {
            if written {
                checker.push_map_key_obligation(result_key, span)?;
            }
            walk.result(ty)
        })?;
        for (key_expr, value_expr) in entries.into_iter().rev() {
            self.discard()?;
            self.infer(value_expr, Some(checker.copy_ty(&value)?))?;
            self.discard()?;
            self.infer(key_expr, Some(checker.copy_ty(&key)?))?;
        }
        Ok(())
    }

    fn tuple(
        &mut self,
        checker: &mut Checker<'input>,
        items: Vec<ExprId>,
        expected: Option<Ty>,
    ) -> CheckResult<()> {
        let expects = match &mut expected.map(|ty| checker.shallow(&ty)).transpose()? {
            Some(Ty::Tuple(parts)) if parts.len() == items.len() => {
                let mut parts_expected = Vec::new();
                reserve_vec(checker.budget, &mut parts_expected, &mut 0, parts.len())?;
                for value in std::mem::take(parts) {
                    checker.budget.work(1)?;
                    parts_expected.push(Some(value));
                }
                parts_expected
            }
            _ => materialize::sequence(checker.budget, &items, |_| Ok(None))?,
        };
        let start = self.values.len();
        self.next(move |checker, walk| {
            let items = walk.take_many(start)?;
            walk.result(checker.tuple_type(items)?)
        })?;
        for (expr, expected) in items.into_iter().zip(expects).rev() {
            self.infer(expr, expected)?;
        }
        Ok(())
    }

    /// `0xFF & b`: a literal on the left takes the right operand's domain, so the right is checked first.
    /// A mismatch is still reported on the right, where checking left to right reports it.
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
        checker: &mut Checker<'input>,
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
