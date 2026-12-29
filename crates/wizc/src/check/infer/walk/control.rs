use crate::ast::{self, ExprKind};
use crate::check::exhaust;
use crate::check::infer::obligations::{self, Operator};
use crate::check::infer::{CheckResult, Checker, is_plain_name, materialize, primitives, rejected};
use crate::check::transaction::retire;
use crate::check::types::Ty;
use crate::compiler_control::materialize::{format_text, reserve_vec};
use crate::lower::TEST_ROOT;
use wizir::expr::BinOp;
use wizir::ids::{ExprId, PatId};
use wizir::span::Span;

use super::Walk;

const READ_PATTERN: &str =
    "a `read` parameter must be one plain name: taking it apart would move the caller's value";
const INOUT_PATTERN: &str =
    "an `inout` parameter must be one plain name so its value has one place to write back to";

impl<'input> Walk<'input> {
    pub(super) fn block(
        &mut self,
        checker: &mut Checker<'input>,
        block: ast::Block,
        expected: Option<Ty>,
        over: Span,
    ) -> CheckResult<()> {
        checker.push_scope(over)?;
        self.next(|checker, _| {
            checker.pop_scope()?;
            Ok(())
        })?;
        self.statements(block.statements.into_iter(), block.tail, expected, false)
    }

    pub(super) fn statement(&mut self, statement: ast::Stmt) -> CheckResult<()> {
        self.next(move |checker, walk| {
            match statement.kind {
                ast::StmtKind::Let {
                    mutable,
                    target,
                    ty,
                    value,
                } => {
                    walk.let_statement(checker, mutable, target, ty, value, statement.span)?;
                }
                ast::StmtKind::Assign { target, op, value } => {
                    walk.assign_statement(target, op, value, statement.span)?;
                }
                ast::StmtKind::Expr(expr) => {
                    walk.expr_statement(expr)?;
                }
                ast::StmtKind::Loop(loop_kind) => walk.loop_statement(checker, &loop_kind)?,
                ast::StmtKind::RejectedFunction(function) => walk.rejected_function(function)?,
                ast::StmtKind::Assert { condition, message } => {
                    walk.assert_statement(condition, message)?;
                }
            }
            Ok(())
        })
    }

    pub(super) fn match_expr(
        &mut self,
        scrutinee: ExprId,
        arms: Vec<ast::MatchArm>,
        source: ast::MatchSource,
        expected: Option<Ty>,
        span: Span,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let scrut_ty = walk.take()?;
            let settled_by_arms = checker.copy_ty(&scrut_ty)?;
            let finished_arms = materialize::copy_arms(checker.budget, &arms)?;
            walk.next(move |checker, walk| {
                if finished_arms.is_empty() {
                    walk.take()?;
                    checker.error("empty-match", span, "match needs at least one arm")?;
                    walk.result(materialize::error_type(checker.budget)?)?;
                    return Ok(());
                }
                let open = matches!(checker.shallow(&settled_by_arms)?, Ty::Var(_));
                let resolved = checker.resolve(&settled_by_arms)?;
                if open || !matches!(resolved, Ty::Error | Ty::Never) {
                    let diagnostics = exhaust::check_match(
                        checker.budget,
                        checker.world,
                        checker.module_id,
                        checker.ast,
                        &checker.tables.pattern_resolutions,
                        &exhaust::MatchInput {
                            scrutinee: &resolved,
                            arms: &finished_arms,
                            span,
                            source,
                        },
                    )?;
                    checker.extend_diagnostics(diagnostics)?;
                }
                Ok(())
            })?;
            walk.match_arms(
                arms.into_iter(),
                source,
                scrut_ty,
                expected,
                materialize::never_type(checker.budget)?,
                None,
            )
        })?;
        self.infer(scrutinee, None)
    }

    pub(super) fn closure(
        &mut self,
        expr: ExprId,
        expected: Option<Ty>,
        escaping: bool,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let ExprKind::Closure {
                params,
                return_type,
                body,
            } = materialize::copy_expr_kind(checker.budget, &checker.ast.expr(expr).kind)?
            else {
                walk.result(materialize::error_type(checker.budget)?)?;
                return Ok(());
            };
            let span = checker.ast.expr(expr).span;

            let expected_sig = expected
                .as_ref()
                .map(|ty| checker.shallow(ty))
                .transpose()?;
            let (expected_params, expected_return_type) = match &expected_sig {
                Some(Ty::Fn(param_types, return_ty, _)) => (
                    Some(checker.copy_tys(param_types)?),
                    Some(checker.copy_ty(return_ty)?),
                ),
                _ => (None, None),
            };
            if let Some(expected_params) = &expected_params
                && expected_params.len() != params.len()
            {
                checker.error_with("arity", span, |budget| {
                    budget.work(2)?;
                    format_text(
                        budget,
                        format_args!(
                            "this closure takes {} parameter{}, but {} expected here",
                            params.len(),
                            if params.len() == 1 { "" } else { "s" },
                            expected_params.len()
                        ),
                    )
                })?;
            }

            let mut param_tys = Vec::new();
            reserve_vec(checker.budget, &mut param_tys, &mut 0, params.len())?;
            for (index, param) in params.iter().enumerate() {
                checker.budget.work(1)?;
                let ty = match param.ty {
                    Some(ty) => checker.lower_type(ty)?,
                    None => match expected_params.as_ref().and_then(|types| types.get(index)) {
                        Some(ty) => checker.copy_ty(ty)?,
                        None => checker.fresh()?,
                    },
                };
                param_tys.push(ty);
            }
            let return_ty = match return_type {
                Some(ty) => checker.lower_type(ty)?,
                None => match expected_return_type {
                    Some(ty) => ty,
                    None => checker.fresh()?,
                },
            };

            checker.push_body(expr, checker.copy_ty(&return_ty)?, escaping)?;
            checker.capture_dictionaries()?;
            let roots = materialize::sequence(checker.budget, &param_tys, |ty| {
                checker.reserve_param(false, checker.copy_ty(ty)?)
            })?;
            for ((param, ty), root) in params.iter().zip(&param_tys).zip(roots) {
                checker.bind_binder_pattern(param.pat, ty, false, true, Some(root))?;
            }
            // The scopes around where a closure is written say nothing about where it is called.
            let outer_scopes = std::mem::take(&mut checker.scope_depth);
            walk.next(move |checker, walk| {
                let body_ty = walk.take()?;
                checker.scope_depth = outer_scopes;
                let body_span = checker.ast.expr(body).span;
                let expected = checker.copy_ty(&return_ty)?;
                checker.flow_into(body, &body_ty, &expected, body_span, "this closure's body")?;
                checker.pop_body()?;

                let row = checker.fresh_row()?;
                walk.result(checker.function_type(param_tys, return_ty, row)?)
            })?;
            walk.infer(body, None)?;
            for param in params.iter().rev() {
                if !is_plain_name(&checker.ast.pat(param.pat).kind) {
                    walk.rejected_pattern_children(param.pat)?;
                }
            }
            Ok(())
        })
    }

    fn statements(
        &mut self,
        mut statements: std::vec::IntoIter<ast::Stmt>,
        tail: Option<ExprId>,
        expected: Option<Ty>,
        diverged: bool,
    ) -> CheckResult<()> {
        if let Some(statement) = statements.next() {
            self.next(move |checker, walk| {
                let ty = walk.take()?;
                let diverged = diverged || matches!(checker.shallow(&ty)?, Ty::Never);
                walk.statements(statements, tail, expected, diverged)
            })?;
            self.statement(statement)?;
        } else if let Some(tail) = tail {
            self.infer(tail, expected)?;
        } else {
            self.result(if diverged {
                materialize::never_type(self.budget)?
            } else {
                materialize::unit_type(self.budget)?
            })?;
        }
        Ok(())
    }

    fn let_statement(
        &mut self,
        checker: &mut Checker<'_>,
        mutable: bool,
        target: PatId,
        ty: Option<ast::TypeId>,
        value: ExprId,
        span: Span,
    ) -> CheckResult<()> {
        let annotation = ty.map(|ty| checker.lower_type(ty)).transpose()?;
        let expected = checker.copy_optional_ty(annotation.as_ref())?;
        self.next(move |checker, walk| {
            let value_ty = walk.take()?;
            let bind_ty = match annotation {
                Some(ty) => ty,
                None => checker.binding_type(value, &value_ty, span)?,
            };
            let bind_ty = checker.bounded_binding_type(bind_ty, span)?;
            checker.visible_from = Some(span.end);
            let bound = checker.body().locals.len();
            checker.bind_binder_pattern(target, &bind_ty, mutable, false, None)?;
            checker.visible_from = None;
            // A test's parameter is bound by a `let`, and says no more by going unused than any other.
            if let ExprKind::Call { callee, .. } = &checker.ast.expr(value).kind
                && matches!(&checker.ast.expr(*callee).kind, ExprKind::Name(name) if name == TEST_ROOT)
            {
                for local in bound..checker.body().locals.len() {
                    checker.mark_used(checker.bodies.len() - 1, local)?;
                }
            }
            walk.rejected_pattern_children(target)?;
            walk.result(if matches!(checker.shallow(&value_ty)?, Ty::Never) {
                materialize::never_type(checker.budget)?
            } else {
                materialize::unit_type(checker.budget)?
            })
        })?;
        self.infer(value, expected)
    }

    fn assign_statement(
        &mut self,
        target: ExprId,
        op: Option<BinOp>,
        value: ExprId,
        span: Span,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let target_ty = walk.take()?;
            if op.is_some() {
                check_compound_target(checker, &target_ty, span)?;
            }
            walk.next(|_, walk| {
                walk.take()?;
                walk.result(materialize::unit_type(checker.budget)?)
            })?;
            walk.infer(value, Some(target_ty))
        })?;
        self.assignment_target(target, op.is_some())
    }

    fn expr_statement(&mut self, expr: ExprId) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let ty = walk.take()?;
            if !checker.ast.cut_short(expr) {
                let span = checker.ast.statement_span_in(checker.budget, expr)?;
                checker.push_discarded_obligation(checker.copy_ty(&ty)?, span)?;
            }
            walk.result(if matches!(checker.shallow(&ty)?, Ty::Never) {
                materialize::never_type(checker.budget)?
            } else {
                materialize::unit_type(checker.budget)?
            })
        })?;
        self.infer(expr, None)
    }

    fn loop_statement(
        &mut self,
        checker: &Checker<'input>,
        kind: &ast::LoopKind,
    ) -> CheckResult<()> {
        match *kind {
            ast::LoopKind::Iter {
                pat,
                iterable,
                body,
            } => {
                self.next(move |checker, walk| {
                    let ty = walk.take()?;
                    checker.begin_iteration(pat, iterable, body, &ty)?;
                    walk.next(move |checker, _| {
                        checker.pop_scope()?;
                        Ok(())
                    })?;
                    walk.loop_body(body, false)?;
                    walk.rejected_pattern_children(pat)
                })?;
                self.infer(iterable, None)?;
            }
            ast::LoopKind::While { condition, body } => {
                self.next(move |checker, walk| {
                    let ty = walk.take()?;
                    checker.consume_as(
                        ty,
                        materialize::bool_type,
                        checker.ast.expr(condition).span,
                        "a `while` condition",
                    )?;
                    walk.loop_body(body, false)
                })?;
                self.infer(condition, None)?;
            }
            ast::LoopKind::Infinite { body } => {
                let diverges = !checker.breaks_out(body)?;
                self.loop_body(body, diverges)?;
            }
        }
        Ok(())
    }

    fn assert_statement(&mut self, condition: ExprId, message: Option<ExprId>) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let ty = walk.take()?;
            checker.consume_as(
                ty,
                materialize::bool_type,
                checker.ast.expr(condition).span,
                "an `assert` condition",
            )?;
            if let Some(message) = message {
                walk.next(|_, walk| {
                    walk.take()?;
                    walk.result(materialize::unit_type(checker.budget)?)
                })?;
                walk.infer(message, Some(materialize::str_type(checker.budget)?))?;
            } else {
                walk.result(materialize::unit_type(checker.budget)?)?;
            }
            Ok(())
        })?;
        self.infer(condition, None)
    }

    /// `first` is the first arm's body once checked; an `if let` arm takes the `if` messages.
    fn match_arms(
        &mut self,
        mut arms: std::vec::IntoIter<ast::MatchArm>,
        source: ast::MatchSource,
        scrutinee: Ty,
        expected: Option<Ty>,
        result: Ty,
        first: Option<ExprId>,
    ) -> CheckResult<()> {
        let Some(arm) = arms.next() else {
            self.result(result)?;
            return Ok(());
        };
        self.next(move |checker, walk| {
            let body = checker.ast.expr(arm.body).span;
            let start = arm
                .guard
                .map_or(body.start, |guard| checker.ast.expr(guard).span.start);
            checker.push_scope(Span::new(start, body.end))?;
            checker.bind_pattern(arm.pat, &scrutinee, None)?;
            let body_expected = match (first, source) {
                (Some(_), ast::MatchSource::IfLet { with_else: false }) => None,
                _ => checker.copy_optional_ty(expected.as_ref())?,
            };
            walk.next(move |checker, walk| {
                let body_ty = walk.take()?;
                let result = match first {
                    None if source == ast::MatchSource::WhileLet => {
                        checker.discard_loop_body(arm.body, body_ty)?;
                        materialize::unit_type(checker.budget)?
                    }
                    None => body_ty,
                    Some(then_branch) if source == ast::MatchSource::IfLet { with_else: false } => {
                        checker.unify_at(
                            &result,
                            &body_ty,
                            checker.ast.expr(then_branch).span,
                            "an `if` without `else` produces no value, so its body",
                        )?;
                        materialize::unit_type(checker.budget)?
                    }
                    Some(_) => {
                        let what = match source {
                            ast::MatchSource::IfLet { .. } => "the `else` branch",
                            _ => "this arm",
                        };
                        checker.meet_branch(
                            &body_ty,
                            &result,
                            checker.ast.expr(arm.body).span,
                            what,
                        )?
                    }
                };
                checker.pop_scope()?;
                let first = first.or(Some(arm.body));
                walk.match_arms(arms, source, scrutinee, expected, result, first)
            })?;
            walk.infer(arm.body, body_expected)?;
            if let Some(guard) = arm.guard {
                walk.next(move |checker, walk| {
                    let ty = walk.take()?;
                    checker.consume_as(
                        ty,
                        materialize::bool_type,
                        checker.ast.expr(guard).span,
                        "a match guard",
                    )
                })?;
                walk.infer(guard, None)?;
            }
            walk.rejected_pattern_children(arm.pat)
        })
    }

    fn loop_body(&mut self, body: ExprId, diverges: bool) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let depth = checker
                .body()
                .loop_depth
                .checked_add(1)
                .ok_or_else(|| checker.budget.overflow_error())?;
            checker.set_loop_depth(depth)?;
            walk.next(move |checker, walk| {
                let ty = walk.take()?;
                checker.discard_loop_body(body, ty)?;
                checker.set_loop_depth(checker.body().loop_depth - 1)?;
                walk.result(if diverges {
                    materialize::never_type(checker.budget)?
                } else {
                    materialize::unit_type(checker.budget)?
                })
            })?;
            walk.infer(body, None)
        })
    }
}

impl Checker<'_> {
    /// Whether a `break` in `body` leaves this loop rather than one nested inside it.
    fn breaks_out(&self, body: ExprId) -> CheckResult<bool> {
        let mut pending = vec![body];
        while let Some(expr) = pending.pop() {
            self.budget.work(1)?;
            match &self.ast.expr(expr).kind {
                ExprKind::Break => return Ok(true),
                ExprKind::Block(block) => {
                    for statement in &block.statements {
                        self.budget.work(1)?;
                        match &statement.kind {
                            ast::StmtKind::Loop(
                                ast::LoopKind::Iter {
                                    iterable: entry, ..
                                }
                                | ast::LoopKind::While {
                                    condition: entry, ..
                                },
                            ) => pending.push(*entry),
                            ast::StmtKind::Loop(ast::LoopKind::Infinite { .. }) => {}
                            _ => pending.extend(statement.expression_children_in(self.budget)?),
                        }
                    }
                    pending.extend(block.tail);
                }
                _ => pending.extend(self.ast.expression_children_in(self.budget, expr)?),
            }
        }
        Ok(false)
    }

    /// A loop body's tail value is discarded every pass.
    fn discard_loop_body(&mut self, body: ExprId, ty: Ty) -> CheckResult<()> {
        if let ExprKind::Block(block) = &self.ast.expr(body).kind
            && let Some(tail) = block.tail
            && !self.ast.cut_short(tail)
        {
            let resolved = self.shallow(&ty)?;
            if !obligations::may_discard(&resolved) {
                let span = self.ast.statement_span_in(self.budget, tail)?;
                self.push_discarded_obligation(ty, span)?;
            }
        }
        Ok(())
    }
}

impl Walk<'_> {
    pub(in crate::check::infer) fn rejected_parameter_children(
        &mut self,
        pat: PatId,
    ) -> CheckResult<()> {
        self.result(materialize::unit_type(self.budget)?)?;
        self.rejected_pattern_children(pat)
    }

    fn rejected_pattern_children(&mut self, pat: PatId) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let children = missing_pattern_children(checker, pat)?;
            for (child, boundary) in children.into_iter().rev() {
                walk.next(move |checker, walk| {
                    checker.push_body_mode(
                        child,
                        materialize::error_type(checker.budget)?,
                        false,
                        Some(boundary),
                    )?;
                    walk.next(|checker, walk| {
                        let ty = walk.take()?;
                        retire::finish(checker.budget, ty, Ok(()))?;
                        checker.pop_body()
                    })?;
                    walk.infer(child, None)
                })?;
            }
            Ok(())
        })
    }

    fn rejected_function(&mut self, function: ast::RejectedFunction) -> CheckResult<()> {
        self.next(move |checker, walk| {
            checker.bind_rejected_name(&function.name, function.span)?;
            let (signature, diagnostics) = checker.world.lower_rejected_signature(
                checker.budget,
                crate::check::world::TypeLoweringScope {
                    module_id: checker.module_id,
                    module: checker.ast,
                    generics: &checker.generic_names,
                    bounds: &checker.param_bounds,
                },
                checker.active_witnesses(),
                &function,
            )?;
            checker.extend_diagnostics(diagnostics)?;
            let crate::check::world::RejectedSignature {
                names,
                bounds,
                witnesses,
                params,
                return_type,
            } = signature;
            let frame = retire::admit(checker.budget, 1, || rejected::RejectedFrame {
                names: std::mem::replace(&mut checker.generic_names, names),
                bounds: std::mem::replace(&mut checker.param_bounds, bounds),
                witnesses: checker.recovery_witnesses.replace(witnesses),
                obligations: checker.obligations.len(),
                conversions: checker.conversions.len(),
                row_checks: checker.row_checks.len(),
                audit: checker.audit.len(),
                holes_found: checker.holes_found.len(),
                hole_roots: checker.hole_roots.len(),
                const_mode: std::mem::replace(&mut checker.const_mode, false),
                scope_depth: std::mem::replace(&mut checker.scope_depth, 0),
            })?;
            checker.push_body_mode(
                function.body,
                checker.copy_ty(&return_type)?,
                false,
                Some(function.span),
            )?;
            for (param, ty) in function.params.iter().zip(&params) {
                checker.budget.work(1)?;
                let root = checker.reserve_param(param.inout, checker.copy_ty(ty)?)?;
                if (param.inout || param.read) && !is_plain_name(&checker.ast.pat(param.pat).kind) {
                    let (code, message) = if param.read {
                        ("read-pattern", READ_PATTERN)
                    } else {
                        ("inout-pattern", INOUT_PATTERN)
                    };
                    checker.error(code, checker.ast.pat(param.pat).span, message)?;
                }
                checker.bind_binder_pattern(param.pat, ty, false, true, Some(root))?;
            }
            let contextual = checker.names_numeric_domain(&return_type)?;
            let expected = if contextual {
                Some(checker.copy_ty(&return_type)?)
            } else {
                None
            };
            walk.next(move |checker, walk| {
                let body_ty = walk.take()?;
                if !contextual {
                    checker.check_body_result(function.body, &body_ty, &return_type)?;
                }
                retire::finish(checker.budget, (body_ty, return_type), Ok(()))?;
                checker.settle_rejected_frame(&frame)?;
                checker.pop_body()?;
                let names = std::mem::replace(&mut checker.generic_names, frame.names);
                let bounds = std::mem::replace(&mut checker.param_bounds, frame.bounds);
                let witnesses = std::mem::replace(&mut checker.recovery_witnesses, frame.witnesses);
                checker.const_mode = frame.const_mode;
                checker.scope_depth = frame.scope_depth;
                retire::finish(checker.budget, (names, (bounds, witnesses)), Ok(()))?;
                walk.result(materialize::unit_type(checker.budget)?)
            })?;
            walk.infer(function.body, expected)?;
            for (param, ty) in function.params.into_iter().zip(params).rev() {
                if let Some(default) = param.default {
                    walk.rejected_default(default, ty)?;
                } else {
                    retire::finish(checker.budget, ty, Ok(()))?;
                }
                if !is_plain_name(&checker.ast.pat(param.pat).kind) {
                    walk.rejected_pattern_children(param.pat)?;
                }
            }
            Ok(())
        })
    }

    fn rejected_default(&mut self, expr: ExprId, ty: Ty) -> CheckResult<()> {
        self.next(move |checker, walk| {
            checker.push_body(expr, checker.copy_ty(&ty)?, false)?;
            let outer = std::mem::replace(&mut checker.const_mode, true);
            walk.next(move |checker, walk| {
                let ty = walk.take()?;
                retire::finish(checker.budget, ty, Ok(()))?;
                checker.const_mode = outer;
                checker.pop_body()
            })?;
            walk.infer(expr, Some(ty))
        })
    }
}

fn check_compound_target(checker: &mut Checker<'_>, target_ty: &Ty, span: Span) -> CheckResult<()> {
    match checker.shallow(target_ty)? {
        Ty::Int | Ty::Float | Ty::Fixed(_) | Ty::Raw(_) | Ty::Error | Ty::Never => Ok(()),
        Ty::Var(_) => {
            let operand = checker.open_operand(target_ty, span, Operator::CompoundAssign)?;
            retire::finish(checker.budget, operand, Ok(()))
        }
        other => {
            let shown = checker.show(&other)?;
            shown.retire_in(checker.budget, |shown| {
                let (code, message) =
                    Operator::CompoundAssign.rejection(checker.budget, &other, shown)?;
                checker.error(code, span, message)
            })
        }
    }
}

fn missing_pattern_children(checker: &Checker<'_>, pat: PatId) -> CheckResult<Vec<(ExprId, Span)>> {
    let mut pending = Vec::new();
    let mut capacity = 0;
    let mut children = Vec::new();
    let mut child_capacity = 0;
    primitives::push(checker.budget, &mut pending, &mut capacity, pat)?;
    while let Some(pat) = pending.pop() {
        checker.budget.work(1)?;
        match &checker.ast.pat(pat).kind {
            ast::PatKind::Missing(retained) => {
                for child in retained {
                    primitives::push(
                        checker.budget,
                        &mut children,
                        &mut child_capacity,
                        (*child, checker.ast.pat(pat).span),
                    )?;
                }
            }
            ast::PatKind::Wildcard(parts)
            | ast::PatKind::Tuple(parts)
            | ast::PatKind::Or(parts) => {
                for child in parts.iter().rev() {
                    primitives::push(checker.budget, &mut pending, &mut capacity, *child)?;
                }
            }
            ast::PatKind::Path {
                args: Some(args), ..
            } => {
                for arg in args.args.iter().rev() {
                    primitives::push(checker.budget, &mut pending, &mut capacity, arg.pat)?;
                }
            }
            _ => {}
        }
    }
    Ok(children)
}
