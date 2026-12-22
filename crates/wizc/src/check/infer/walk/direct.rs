use crate::ast::{self, ExprKind};
use crate::check::infer::{CheckResult, Checker, Resolved, materialize};
use crate::check::transaction::retire;
use crate::check::types::Ty;
use crate::check::{CallRes, CallTarget, NameRes};
use crate::compiler_control::materialize::{copy_text, format_text};
use wizir::ids::ExprId;
use wizir::span::Span;

use super::{Walk, calls};

pub(super) struct DirectCall {
    pub(super) expr: ExprId,
    pub(super) args: Vec<ast::Arg>,
    pub(super) span: Span,
    pub(super) expected: Option<Ty>,
}

impl<'input> Walk<'input> {
    pub(super) fn ignored_arguments(&mut self, args: Vec<ast::Arg>) -> CheckResult<()> {
        for arg in args.into_iter().rev() {
            self.discard()?;
            self.argument(arg.value, None, false)?;
        }
        Ok(())
    }

    pub(super) fn abandon_call(&mut self, args: Vec<ast::Arg>) -> CheckResult<()> {
        self.result(materialize::error_type(self.budget)?)?;
        self.ignored_arguments(args)
    }

    /// The arguments of a call that is never reached; a closure among them takes parameters that settle with the hole.
    pub(super) fn unreached_arguments(&mut self, args: Vec<ast::Arg>) -> CheckResult<()> {
        for arg in args.into_iter().rev() {
            self.discard()?;
            self.next(move |checker, walk| {
                let (ast, budget) = (checker.ast, checker.budget);
                let expected = match &ast.expr(arg.value).kind {
                    ExprKind::Closure { params, .. } => {
                        let params =
                            materialize::sequence(budget, params, |_| checker.hole_root())?;
                        let return_type = checker.hole_root()?;
                        let row = checker.fresh_row()?;
                        Some(checker.function_type(params, return_type, row)?)
                    }
                    _ => None,
                };
                walk.argument(arg.value, expected, false)
            })?;
        }
        Ok(())
    }

    pub(super) fn call(
        &mut self,
        expr: ExprId,
        callee: ExprId,
        args: Vec<ast::Arg>,
        span: Span,
        expected: Option<Ty>,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let update = args.first().is_some_and(|arg| arg.base);
            let args = if let ExprKind::Name(name) =
                materialize::copy_expr_kind(checker.budget, &checker.ast.expr(callee).kind)?
            {
                if update {
                    match checker.resolve_call_name(callee, &name)? {
                        Resolved::StructType(id) => {
                            walk.struct_call(expr, id, args, span, expected)?;
                        }
                        Resolved::StructVariants(structure, _) => {
                            walk.struct_call(expr, structure, args, span, expected)?;
                        }
                        _ => walk.reject_update(checker, args, span)?,
                    }
                    return Ok(());
                }
                let call = DirectCall {
                    expr,
                    args,
                    span,
                    expected,
                };
                let Some(call) = walk.named_call(checker, callee, name, call)? else {
                    return Ok(());
                };
                call.args
            } else {
                args
            };
            if update {
                return walk.reject_update(checker, args, span);
            }
            if checker.const_mode
                && (!matches!(
                    checker.ast.expr(callee).kind,
                    ExprKind::Name(_) | ExprKind::Field { .. }
                ) || checker.names_module_callable(callee)?)
            {
                walk.result(checker.const_call_error(span)?)?;
                return Ok(());
            }
            walk.next(move |_, walk| {
                let ty = walk.take()?;
                walk.value_call(expr, ty, args, span)
            })?;
            walk.infer(callee, None)
        })
    }

    pub(super) fn value_call(
        &mut self,
        expr: ExprId,
        callee: Ty,
        args: Vec<ast::Arg>,
        span: Span,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            if !checker.call_type_args(expr)?.is_empty()
                && !matches!(checker.shallow(&callee)?, Ty::Error)
            {
                checker.error("type-application-value", span, "explicit type arguments apply to a directly resolved generic callable, not a stored function value")?;
            }
            let callee = if checker.hole_open(&callee)? {
                let params = checker.fresh_many(args.len())?;
                let return_type = checker.fresh()?;
                let row = checker.fresh_row()?;
                let shaped = checker.function_type(params, return_type, row)?;
                let result = checker.unify_at(&shaped, &callee, span, "this call");
                retire::finish(checker.budget, callee, result)?;
                shaped
            } else {
                callee
            };
            match &mut checker.shallow(&callee)? {
                Ty::Fn(params, return_type, _) => {
                    let return_type = return_type.take();
                    walk.function_value_call(checker, expr, params, return_type, args, span)?;
                }
                Ty::Never => {
                    walk.result(materialize::never_type(checker.budget)?)?;
                    walk.ignored_arguments(args)?;
                }
                Ty::Error => {
                    walk.abandon_call(args)?;
                }
                other => {
                    let shown = checker.show(other)?;
                    shown.retire_in(checker.budget, |shown| {
                        checker.error(
                            "not-callable",
                            span,
                            format_args!("this has type {shown}, which is not callable"),
                        )
                    })?;
                    walk.abandon_call(args)?;
                }
            }
            Ok(())
        })
    }

    fn named_call(
        &mut self,
        checker: &mut Checker<'input>,
        callee: ExprId,
        name: String,
        call: DirectCall,
    ) -> CheckResult<Option<DirectCall>> {
        let Some(DirectCall {
            expr,
            args,
            span,
            expected,
        }) = self.receiverless_requirement_call(checker, callee, &name, call)?
        else {
            return Ok(None);
        };
        if !checker.const_mode
            && checker.requirement_called(&name, &args)?
            && (checker.ast.is_scoped(callee) || !checker.binds_local(&name)?)
        {
            self.overload(expr, name, args, span, expected)?;
            return Ok(None);
        }
        match checker.resolve_call_name(callee, &name)? {
            Resolved::Value(NameRes::Fn(id), _) => {
                if checker.const_mode {
                    self.result(checker.const_call_error(span)?)?;
                } else if !checker.world.fn_info(id).params.is_empty()
                    && checker.shares_name_with_prelude(&name, id)?
                {
                    self.overload(expr, name, args, span, expected)?;
                } else {
                    self.function_call(expr, CallTarget::Fn(id), args, None, span, expected)?;
                }
            }
            Resolved::Value(NameRes::Variant(enumeration, index), _) => {
                self.variant_call(expr, enumeration, index, args, span, expected)?;
            }
            Resolved::BareVariants(candidates) => {
                if let [candidate] = candidates.as_slice() {
                    self.variant_call(expr, candidate.0, candidate.1, args, span, expected)?;
                } else {
                    self.result(checker.ambiguous_variant(&name, &candidates, span)?)?;
                    self.ignored_arguments(args)?;
                }
            }
            Resolved::StructVariants(structure, candidates) => {
                self.struct_variant_call(
                    name,
                    structure,
                    candidates,
                    DirectCall {
                        expr,
                        args,
                        span,
                        expected,
                    },
                )?;
            }
            Resolved::Value(NameRes::Builtin(id), _) => {
                if checker.const_mode {
                    self.result(checker.const_call_error(span)?)?;
                } else {
                    self.function_call(expr, CallTarget::Builtin(id), args, None, span, expected)?;
                }
            }
            Resolved::Ambiguous => {
                if checker.const_mode {
                    self.result(checker.const_call_error(span)?)?;
                } else {
                    self.overload(expr, name, args, span, expected)?;
                }
            }
            Resolved::StructType(id) => self.struct_call(expr, id, args, span, expected)?,
            Resolved::EnumType(id) => {
                let name = copy_text(checker.budget, &checker.world.enum_info(id).name)?;
                checker.error(
                    "type-as-value",
                    span,
                    format_args!("`{name}` is constructed with `{name}.Variant(...)`"),
                )?;
                self.abandon_call(args)?;
            }
            Resolved::Value(NameRes::Const(_), _) if checker.const_mode => {
                self.result(checker.const_call_error(span)?)?;
            }
            _ => {
                return Ok(Some(DirectCall {
                    expr,
                    args,
                    span,
                    expected,
                }));
            }
        }

        Ok(None)
    }

    fn function_value_call(
        &mut self,
        checker: &mut Checker<'input>,
        expr: ExprId,
        params: &[Ty],
        return_type: Ty,
        args: Vec<ast::Arg>,
        span: Span,
    ) -> CheckResult<()> {
        if args.len() != params.len() {
            checker.error_with("arity", span, |budget| {
                budget.work(2)?;
                format_text(
                    budget,
                    format_args!(
                        "this function takes {} argument{}, found {}",
                        params.len(),
                        if params.len() == 1 { "" } else { "s" },
                        args.len()
                    ),
                )
            })?;
        }
        let count = args.len().min(params.len());
        self.next(move |checker, walk| {
            checker.insert_call_resolution(
                expr,
                CallRes {
                    inout_sources: checker.empty_inout_sources()?,
                    target: CallTarget::Value,
                    args: calls::given_args(checker.budget, count)?,
                },
            )?;
            walk.result(return_type)
        })?;
        for (index, arg) in args.into_iter().enumerate().rev() {
            let expected = checker.copy_optional_ty(params.get(index))?;
            self.next(move |checker, walk| {
                let span = checker.ast.expr(arg.value).span;
                if expected.is_some() {
                    if arg.label.is_some() {
                        checker.error(
                            "unexpected-label",
                            span,
                            "function values take positional arguments",
                        )?;
                    }
                    if arg.by_ref {
                        checker.error(
                            "unexpected-ref",
                            span,
                            "`&` marks inout parameters; function values have none",
                        )?;
                    }
                }
                walk.discard()?;
                walk.argument(arg.value, expected, false)
            })?;
        }
        Ok(())
    }

    fn receiverless_requirement_call(
        &mut self,
        checker: &mut Checker<'input>,
        callee: ExprId,
        name: &str,
        call: DirectCall,
    ) -> CheckResult<Option<DirectCall>> {
        if checker.const_mode || (!checker.ast.is_scoped(callee) && checker.binds_local(name)?) {
            return Ok(Some(call));
        }
        let found = checker.receiverless_requirements(name)?;
        match found.as_slice() {
            [] => return Ok(Some(call)),
            [target] => {
                self.function_call(
                    call.expr,
                    *target,
                    call.args,
                    None,
                    call.span,
                    call.expected,
                )?;
            }
            _ => {
                checker.error(
                    "ambiguous-call",
                    call.span,
                    format_args!(
                        "`{name}` is a requirement of more than one bound here, and nothing it is passed chooses between them"
                    ),
                )?;
                self.result(materialize::error_type(checker.budget)?)?;
                self.ignored_arguments(call.args)?;
            }
        }
        Ok(None)
    }
}
