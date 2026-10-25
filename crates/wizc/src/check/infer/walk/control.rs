use super::*;
use crate::check::infer::obligations::Operator;
use crate::check::transaction::retire;

impl<'a> Walk<'a> {
    pub(super) fn block(
        &mut self,
        checker: &mut Checker<'a>,
        block: ast::Block,
        expected: Option<Ty>,
        over: Span,
    ) -> CheckResult<()> {
        checker.push_scope(over)?;
        self.next(|checker, _| {
            checker.pop_scope()?;
            Ok(())
        })?;
        self.statements(block.stmts.into_iter(), block.tail, expected, false)?;

        Ok(())
    }

    fn statements(
        &mut self,
        mut stmts: std::vec::IntoIter<ast::Stmt>,
        tail: Option<ExprId>,
        expected: Option<Ty>,
        diverged: bool,
    ) -> CheckResult<()> {
        if let Some(stmt) = stmts.next() {
            self.next(move |checker, walk| {
                let ty = walk.take()?;
                let diverged = diverged || matches!(checker.shallow(&ty)?, Ty::Never);
                walk.statements(stmts, tail, expected, diverged)?;

                Ok(())
            })?;
            self.statement(stmt)?;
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

    pub(in super::super) fn statement(&mut self, stmt: ast::Stmt) -> CheckResult<()> {
        self.next(move |checker, walk| {
            match stmt.kind {
                ast::StmtKind::Let {
                    mutable,
                    target,
                    ty,
                    value,
                } => {
                    let annotation = ty.map(|ty| checker.lower_type(ty)).transpose()?;
                    let expected = checker.copy_optional_ty(annotation.as_ref())?;
                    walk.next(move |checker, walk| {
                        let value_ty = walk.take()?;
                        let bind_ty = match annotation {
                            Some(ty) => ty,
                            None => checker.binding_type(value, &value_ty, stmt.span)?,
                        };
                        let bind_ty = checker.bounded_binding_type(bind_ty, stmt.span)?;
                        checker.visible_from = Some(stmt.span.end);
                        checker.bind_binder_pattern(target, &bind_ty, mutable, false, None)?;
                        checker.visible_from = None;
                        walk.rejected_pattern_children(target)?;
                        walk.result(if matches!(checker.shallow(&value_ty)?, Ty::Never) {
                            materialize::never_type(checker.budget)?
                        } else {
                            materialize::unit_type(checker.budget)?
                        })?;

                        Ok(())
                    })?;
                    walk.infer(value, expected)?;
                }
                ast::StmtKind::Assign { target, op, value } => {
                    walk.next(move |checker, walk| {
                        let target_ty = walk.take()?;
                        if let Some(op) = op {
                            match checker.shallow(&target_ty)? {
                                Ty::Int
                                | Ty::Float
                                | Ty::Fixed(_)
                                | Ty::Raw(_)
                                | Ty::Error
                                | Ty::Never => {}
                                Ty::Var(_) => {
                                    let operator = Operator::Arithmetic {
                                        plus: op == BinOp::Add,
                                    };
                                    let operand =
                                        checker.open_operand(&target_ty, stmt.span, operator)?;
                                    retire::finish(checker.budget, operand, Ok(()))?;
                                }
                                other => {
                                    let shown = checker.show(&other)?;
                                    shown.retire_in(checker.budget, |shown| {
                                        checker.error(
                                            "numeric-op",
                                            stmt.span,
                                            format_args!(
                                                "compound assignment is numeric: this target is {shown}"
                                            ),
                                        )
                                    })?;
                                }
                            }
                        }
                        walk.next(|_, walk| {
                            walk.take()?;
                            walk.result(materialize::unit_type(walk.budget)?)?;

                            Ok(())
                        })?;
                        walk.infer(value, Some(target_ty))?;

                        Ok(())
                    })?;
                    walk.assignment_target(target, op.is_some())?;
                }
                ast::StmtKind::Expr(expr) => {
                    walk.next(move |checker, walk| {
                        let ty = walk.take()?;
                        if !checker.ast.cut_short(expr) {
                            checker.push_discarded_obligation(
                                checker.copy_ty(&ty)?,
                                checker.ast.expr(expr).span,
                            )?;
                        }
                        walk.result(if matches!(checker.shallow(&ty)?, Ty::Never) {
                            materialize::never_type(checker.budget)?
                        } else {
                            materialize::unit_type(checker.budget)?
                        })?;

                        Ok(())
                    })?;
                    walk.infer(expr, None)?;
                }
                ast::StmtKind::Loop(loop_kind) => walk.loop_statement(loop_kind)?,
                ast::StmtKind::RejectedFunction(function) => walk.rejected_function(function)?,
                ast::StmtKind::Assert { cond, message } => {
                    walk.next(move |checker, walk| {
                        let ty = walk.take()?;
                        let budget = checker.budget;
                        let result = (|| {
                            let expected = materialize::bool_type(budget)?;
                            let result = checker.unify_at(
                                &ty,
                                &expected,
                                checker.ast.expr(cond).span,
                                "an `assert` condition",
                            );
                            retire::finish(budget, expected, result)
                        })();
                        retire::finish(budget, ty, result)?;
                        if let Some(message) = message {
                            walk.next(|_, walk| {
                                walk.take()?;
                                walk.result(materialize::unit_type(walk.budget)?)?;

                                Ok(())
                            })?;
                            walk.infer(message, Some(materialize::str_type(checker.budget)?))?;
                        } else {
                            walk.result(materialize::unit_type(walk.budget)?)?;
                        }

                        Ok(())
                    })?;
                    walk.infer(cond, None)?;
                }
            };
            Ok(())
        })?;

        Ok(())
    }

    fn loop_statement(&mut self, kind: ast::LoopKind) -> CheckResult<()> {
        match kind {
            ast::LoopKind::Iter {
                inout,
                pat,
                iterable,
                body,
            } => {
                self.next(move |checker, walk| {
                    let ty = walk.take()?;
                    let held = checker.begin_iteration(inout, pat, iterable, body, ty)?;
                    walk.next(move |checker, _| {
                        checker.pop_scope()?;
                        if let Some(held) = held {
                            checker.check_iteration_access(body, &held)?;
                        }

                        Ok(())
                    })?;
                    walk.loop_body(body)?;
                    walk.rejected_pattern_children(pat)?;

                    Ok(())
                })?;
                if inout {
                    self.place(iterable, true)?;
                } else {
                    self.infer(iterable, None)?;
                }
            }
            ast::LoopKind::While { condition, body } => {
                self.next(move |checker, walk| {
                    let ty = walk.take()?;
                    let budget = checker.budget;
                    let result = (|| {
                        let expected = materialize::bool_type(budget)?;
                        let result = checker.unify_at(
                            &ty,
                            &expected,
                            checker.ast.expr(condition).span,
                            "a `while` condition",
                        );
                        retire::finish(budget, expected, result)
                    })();
                    retire::finish(budget, ty, result)?;
                    walk.loop_body(body)?;

                    Ok(())
                })?;
                self.infer(condition, None)?;
            }
            ast::LoopKind::Infinite { body } => self.loop_body(body)?,
        }

        Ok(())
    }

    fn loop_body(&mut self, body: ExprId) -> CheckResult<()> {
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
                walk.result(materialize::unit_type(walk.budget)?)?;

                Ok(())
            })?;
            walk.infer(body, None)?;

            Ok(())
        })?;

        Ok(())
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
            let resolved = checker.resolve(&scrut_ty)?;
            let finished_arms = materialize::copy_arms(checker.budget, &arms)?;
            walk.next(move |checker, walk| {
                if finished_arms.is_empty() {
                    walk.take()?;
                    checker.error("empty-match", span, "match needs at least one arm")?;
                    walk.result(materialize::error_type(walk.budget)?)?;
                } else if !matches!(resolved, Ty::Error | Ty::Never) {
                    let diagnostics = exhaust::check_match(
                        checker.world,
                        checker.module_id,
                        checker.ast,
                        &checker.tables.pat_res,
                        exhaust::MatchInput {
                            scrutinee: &resolved,
                            arms: &finished_arms,
                            span,
                            source,
                        },
                        checker.budget,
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
            )?;

            Ok(())
        })?;
        self.infer(scrutinee, None)?;

        Ok(())
    }

    /// `first` is the first arm's body once it has been checked. An `if let`
    /// arm takes the `if` messages, and a `while let` body is a loop body.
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
            checker.push_scope(checker.ast.expr(arm.body).span)?;
            checker.bind_pattern(arm.pat, &scrutinee, None)?;
            let body_expected = checker.copy_optional_ty(expected.as_ref())?;
            walk.next(move |checker, walk| {
                let body_ty = walk.take()?;
                let result = match first {
                    None if source == ast::MatchSource::WhileLet => {
                        checker.discard_loop_body(arm.body, body_ty)?;
                        materialize::unit_type(checker.budget)?
                    }
                    None => body_ty,
                    Some(then_branch) if source == ast::MatchSource::IfLet { has_else: false } => {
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
                walk.match_arms(arms, source, scrutinee, expected, result, first)?;

                Ok(())
            })?;
            walk.infer(arm.body, body_expected)?;
            if let Some(guard) = arm.guard {
                walk.next(move |checker, walk| {
                    let ty = walk.take()?;
                    let budget = checker.budget;
                    let result = (|| {
                        let expected = materialize::bool_type(budget)?;
                        let result = checker.unify_at(
                            &ty,
                            &expected,
                            checker.ast.expr(guard).span,
                            "a match guard",
                        );
                        retire::finish(budget, expected, result)
                    })();
                    retire::finish(budget, ty, result)?;

                    Ok(())
                })?;
                walk.infer(guard, None)?;
            }
            walk.rejected_pattern_children(arm.pat)?;

            Ok(())
        })?;

        Ok(())
    }
    pub(super) fn closure(
        &mut self,
        expr: ExprId,
        expected: Option<Ty>,
        escaping: bool,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let ExprKind::Closure { params, ret, body } =
                materialize::copy_expr_kind(checker.budget, &checker.ast.expr(expr).kind)?
            else {
                walk.result(materialize::error_type(walk.budget)?)?;
                return Ok(());
            };
            let span = checker.ast.expr(expr).span;

            let expected_sig = expected.as_ref().map(|e| checker.shallow(e)).transpose()?;
            let (expected_params, expected_ret) = match &expected_sig {
                Some(Ty::Fn(ps, r, _)) => (Some(checker.copy_tys(ps)?), Some(checker.copy_ty(r)?)),
                _ => (None, None),
            };
            if let Some(ps) = &expected_params
                && ps.len() != params.len()
            {
                checker.error_with("arity", span, |budget| {
                    budget.work(2)?;
                    format_text(
                        budget,
                        format_args!(
                            "this closure takes {} parameter{}, but {} expected here",
                            params.len(),
                            if params.len() == 1 { "" } else { "s" },
                            ps.len()
                        ),
                    )
                })?;
            }

            let mut param_tys = Vec::new();
            crate::compiler_control::materialize::reserve_vec(
                checker.budget,
                &mut param_tys,
                &mut 0,
                params.len(),
            )?;
            for (i, param) in params.iter().enumerate() {
                checker.budget.work(1)?;
                let ty = match param.ty {
                    Some(ty) => checker.lower_type(ty)?,
                    None => match expected_params.as_ref().and_then(|types| types.get(i)) {
                        Some(ty) => checker.copy_ty(ty)?,
                        None => checker.fresh()?,
                    },
                };
                param_tys.push(ty);
            }
            let ret_ty = match ret {
                Some(t) => checker.lower_type(t)?,
                None => match expected_ret {
                    Some(ty) => ty,
                    None => checker.fresh()?,
                },
            };

            checker.push_body(expr, checker.copy_ty(&ret_ty)?, escaping)?;
            checker.capture_dictionaries()?;
            let roots = materialize::sequence(checker.budget, &param_tys, |ty| {
                checker.reserve_param(false, checker.copy_ty(ty)?)
            })?;
            for ((p, ty), root) in params.iter().zip(&param_tys).zip(roots) {
                checker.bind_binder_pattern(p.pattern, ty, false, true, Some(root))?;
            }
            // A closure body is its own place to run: the scopes around where it
            // was written say nothing about where it is called.
            let outer_scopes = std::mem::take(&mut checker.scope_depth);
            walk.next(move |checker, walk| {
                let body_ty = walk.take()?;
                checker.scope_depth = outer_scopes;
                let body_span = checker.ast.expr(body).span;
                let expected = checker.copy_ty(&ret_ty)?;
                checker.flow_into(body, &body_ty, &expected, body_span, "this closure's body")?;
                checker.pop_body()?;

                let row = checker.fresh_row()?;
                walk.result(checker.function_type(param_tys, ret_ty, row)?)?;

                Ok(())
            })?;
            walk.infer(body, None)?;

            Ok(())
        })?;

        Ok(())
    }
}

impl Checker<'_> {
    /// A loop body's tail value is discarded every pass, so it must be a
    /// value that may be dropped silently.
    fn discard_loop_body(&mut self, body: ExprId, ty: Ty) -> CheckResult<()> {
        if let ExprKind::Block(block) = &self.ast.expr(body).kind
            && let Some(tail) = block.tail
            && !self.ast.cut_short(tail)
        {
            let resolved = self.shallow(&ty)?;
            if !obligations::may_discard(&resolved) {
                self.push_discarded_obligation(ty, self.ast.expr(tail).span)?;
            }
        }
        Ok(())
    }
}

impl<'a> Walk<'a> {
    pub(super) fn rejected_function(&mut self, function: ast::RejectedFunction) -> CheckResult<()> {
        self.next(move |checker, walk| {
            checker.bind_rejected_name(&function.name, function.span)?;
            let (signature, diagnostics) = checker.world.lower_rejected_signature(
                checker.budget,
                checker.module_id,
                checker.ast,
                &checker.generic_names,
                &checker.param_bounds,
                checker.active_witnesses(),
                &function,
            )?;
            checker.extend_diagnostics(diagnostics)?;
            let crate::check::world::RejectedSignature { names, bounds, witnesses, params, ret } = signature;
            let frame = retire::admit(checker.budget, 1, || rejected::RejectedFrame {
                names: std::mem::replace(&mut checker.generic_names, names),
                bounds: std::mem::replace(&mut checker.param_bounds, bounds),
                witnesses: checker.recovery_witnesses.replace(witnesses),
                obligations: checker.obligations.len(),
                conversions: checker.conversions.len(),
                row_checks: checker.row_checks.len(),
                audit: checker.audit.len(),
                const_mode: std::mem::replace(&mut checker.const_mode, false),
                scope_depth: std::mem::replace(&mut checker.scope_depth, 0),
            })?;
            checker.push_body_mode(function.body, checker.copy_ty(&ret)?, false, Some(function.span))?;
            for (param, ty) in function.params.iter().zip(&params) {
                checker.budget.work(1)?;
                let root = checker.reserve_param(param.inout, checker.copy_ty(ty)?)?;
                if (param.inout || param.read)
                    && !matches!(&checker.ast.pat(param.pattern).kind,
                        ast::PatKind::Path { segments, args: None } if segments.len() == 1)
                {
                    let (code, message) = if param.read {
                        ("read-pattern", "a `read` parameter must be one plain name: taking it apart would move the caller's value")
                    } else {
                        ("inout-pattern", "an `inout` parameter must be one plain name so its value has one place to write back to")
                    };
                    checker.error(code, checker.ast.pat(param.pattern).span, message)?;
                }
                checker.bind_binder_pattern(param.pattern, ty, false, true, Some(root))?;
            }
            let expected = if checker.names_numeric_domain(&ret)? {
                Some(checker.copy_ty(&ret)?)
            } else { None };
            walk.next(move |checker, walk| {
                let body_ty = walk.take()?;
                checker.check_body_result(function.body, &body_ty, &ret)?;
                retire::finish(checker.budget, (body_ty, ret), Ok(()))?;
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

    pub(super) fn rejected_pattern_children(&mut self, pat: PatId) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let mut pending = Vec::new();
            let mut capacity = 0;
            let mut children = Vec::new();
            let mut child_capacity = 0;
            finalize::push(checker.budget, &mut pending, &mut capacity, pat)?;
            while let Some(pat) = pending.pop() {
                checker.budget.work(1)?;
                match &checker.ast.pat(pat).kind {
                    ast::PatKind::Missing(retained) => {
                        for child in retained {
                            finalize::push(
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
                            finalize::push(checker.budget, &mut pending, &mut capacity, *child)?;
                        }
                    }
                    ast::PatKind::Path {
                        args: Some(args), ..
                    } => {
                        for arg in args.args.iter().rev() {
                            finalize::push(checker.budget, &mut pending, &mut capacity, arg.pat)?;
                        }
                    }
                    _ => {}
                }
            }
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
}
