use super::*;

impl<'a> Walk<'a> {
    pub(super) fn ignored_arguments(&mut self, args: Vec<ast::Arg>) -> CheckResult<()> {
        for arg in args.into_iter().rev() {
            self.discard()?;
            self.argument(arg.value, None, false)?;
        }

        Ok(())
    }

    /// The arguments of a call only a hole reaches: still checked, and what they
    /// leave open is open through the hole.
    pub(super) fn unreached_arguments(&mut self, args: Vec<ast::Arg>) -> CheckResult<()> {
        for arg in args.into_iter().rev() {
            let value = arg.value;
            self.next(move |checker, walk| {
                let ty = walk.take()?;
                checker.push_hole_root(value, ty)
            })?;
            self.next(move |checker, walk| {
                let (ast, budget) = (checker.ast, checker.budget);
                let expected = match &ast.expr(arg.value).kind {
                    ExprKind::Closure { params, .. } => {
                        let params = materialize::sequence(budget, params, |_| {
                            checker.hole_root(arg.value)
                        })?;
                        let ret = checker.hole_root(arg.value)?;
                        let row = checker.fresh_row()?;
                        Some(checker.function_type(params, ret, row)?)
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
            let update = args.first().is_some_and(|arg| arg.is_base);
            if let ExprKind::Name(name) =
                materialize::copy_expr_kind(checker.budget, &checker.ast.expr(callee).kind)?
            {
                if update {
                    match checker.resolve_call_name(&name)? {
                        Resolved::StructType(id) => {
                            walk.struct_call(expr, id, args, span, expected)?
                        }
                        Resolved::StructVariants(structure, _) => {
                            walk.struct_call(expr, structure, args, span, expected)?
                        }
                        _ => walk.refuse_update(checker, args, span)?,
                    }
                    return Ok(());
                }
                if !checker.const_mode && !checker.binds_local(&name)? {
                    let found = checker.receiverless_requirements(&name)?;
                    match found.as_slice() {
                        [] => {}
                        [target] => {
                            walk.function_call(expr, *target, args, None, span, expected)?;
                            return Ok(());
                        }
                        _ => {
                            checker.error(
                                "ambiguous-call",
                                span,
                                format_args!(
                                    "`{name}` is a requirement of more than one bound here, and nothing it is passed chooses between them"
                                ),
                            )?;
                            walk.result(materialize::error_type(walk.budget)?)?;
                            walk.ignored_arguments(args)?;
                            return Ok(());
                        }
                    }
                }
                // A requirement of a bound in scope is a candidate for a call
                // with an argument it could dispatch on, nearest when that
                // argument is the bounded parameter: the overload path asks
                // once it is known.
                if !checker.const_mode
                    && checker.requirement_called(&name, &args)?
                    && !checker.binds_local(&name)?
                {
                    walk.overload(expr, name, args, None, span, expected)?;
                    return Ok(());
                }
                match checker.resolve_call_name(&name)? {
                    Resolved::Value(NameRes::Fn(id), _) => {
                        if checker.const_mode {
                            walk.result(checker.const_call_error(span)?)?;
                            return Ok(());
                        }
                        if !checker.world.fn_info(id).params.is_empty()
                            && checker.shares_name_with_prelude(&name)?
                        {
                            walk.overload(expr, name, args, None, span, expected)?;
                        } else {
                            walk.function_call(
                                expr,
                                CallTarget::Fn(id),
                                args,
                                None,
                                span,
                                expected,
                            )?;
                        }
                        return Ok(());
                    }
                    Resolved::Value(NameRes::Variant(enm, index), _) => {
                        walk.variant_call(expr, enm, index, args, span, expected)?;
                        return Ok(());
                    }
                    Resolved::BareVariants(candidates) => {
                        if let [candidate] = candidates.as_slice() {
                            walk.variant_call(
                                expr,
                                candidate.0,
                                candidate.1,
                                args,
                                span,
                                expected,
                            )?;
                        } else {
                            walk.result(checker.ambiguous_variant(&name, &candidates, span)?)?;
                            walk.ignored_arguments(args)?;
                        }
                        return Ok(());
                    }
                    Resolved::StructVariants(structure, candidates) => {
                        walk.struct_variant_call(expr, name, structure, candidates, args, span)?;
                        return Ok(());
                    }
                    Resolved::Value(NameRes::Builtin(id), _) => {
                        if checker.const_mode {
                            walk.result(checker.const_call_error(span)?)?;
                        } else {
                            walk.function_call(
                                expr,
                                CallTarget::Builtin(id),
                                args,
                                None,
                                span,
                                expected,
                            )?;
                        }
                        return Ok(());
                    }
                    Resolved::AmbiguousBuiltin => {
                        if checker.const_mode {
                            walk.result(checker.const_call_error(span)?)?;
                        } else {
                            walk.overload(expr, name, args, None, span, expected)?;
                        }
                        return Ok(());
                    }
                    Resolved::StructType(id) => {
                        walk.struct_call(expr, id, args, span, expected)?;
                        return Ok(());
                    }
                    Resolved::EnumType(id) => {
                        let name = crate::compiler_control::materialize::copy_text(
                            checker.budget,
                            &checker.world.enum_info(id).name,
                        )?;
                        checker.error(
                            "type-as-value",
                            span,
                            format_args!("`{name}` is constructed with `{name}.Variant(...)`"),
                        )?;
                        walk.result(materialize::error_type(walk.budget)?)?;
                        return Ok(());
                    }
                    Resolved::Value(NameRes::Const(_), _) if checker.const_mode => {
                        walk.result(checker.const_call_error(span)?)?;
                        return Ok(());
                    }
                    _ => {}
                }
            }
            if update {
                return walk.refuse_update(checker, args, span);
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
                walk.value_call(expr, ty, args, span)?;

                Ok(())
            })?;
            walk.infer(callee, None)?;

            Ok(())
        })?;

        Ok(())
    }

    pub(in super::super) fn value_call(
        &mut self,
        expr: ExprId,
        callee: Ty,
        args: Vec<ast::Arg>,
        span: Span,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            if !checker.call_type_args(expr)?.is_empty() {
                checker.error("type-application-value", span, "explicit type arguments apply to a directly resolved generic callable, not a stored function value")?;
            }
            let callee = if matches!(checker.shallow(&callee)?, Ty::Var(_))
                && checker.hole_open(&callee)?
            {
                let params = checker.fresh_many(args.len())?;
                let ret = checker.fresh()?;
                let row = checker.fresh_row()?;
                let shaped = checker.function_type(params, ret, row)?;
                let result = checker.unify_at(&shaped, &callee, span, "this call");
                retire::finish(checker.budget, callee, result)?;
                shaped
            } else {
                callee
            };
            match &mut checker.shallow(&callee)? {
                Ty::Fn(params, ret, _) => {
                    let params = std::mem::take(params);
                    let ret = ret.take();
                    if args.len() != params.len() {
                        checker.error_with("arity", span, |budget| {
                            budget.work(2)?;
                            format_text(budget, format_args!("this function takes {} argument{}, found {}", params.len(), if params.len() == 1 { "" } else { "s" }, args.len()))
                        })?;
                    }
                    let count = args.len().min(params.len());
                    walk.next(move |checker, walk| {
                        checker.insert_call_res(expr, CallRes { inout_sources: checker.empty_inout_sources()?, target: CallTarget::Value, args: materialize::given_args(checker.budget, count)? })?;
                        walk.result(ret)?;

Ok(())
})?;
                    for (index, arg) in args.into_iter().enumerate().rev() {
                        let expected = checker.copy_optional_ty(params.get(index))?;
                        walk.next(move |checker, walk| {
                            if expected.is_some() {
                                if arg.label.is_some() { checker.error("unexpected-label", checker.ast.expr(arg.value).span, "function values take positional arguments")?; }
                                if arg.is_ref { checker.error("unexpected-ref", checker.ast.expr(arg.value).span, "`&` marks inout parameters; function values have none")?; }
                            }
                            walk.discard()?; walk.argument(arg.value, expected, false)?;

Ok(())
})?;
                    }
                }
                Ty::Never => { walk.result(materialize::never_type(walk.budget)?)?; walk.ignored_arguments(args)?; }
                Ty::Error => { walk.result(materialize::error_type(walk.budget)?)?; walk.ignored_arguments(args)?; }
                other => {
                    let shown = checker.show(other)?;
                    shown.retire_in(checker.budget, |shown| checker.error("not-callable", span, format_args!("this has type {shown}, which is not callable")))?;
                    walk.result(materialize::error_type(walk.budget)?)?; walk.ignored_arguments(args)?;
                }
            }

Ok(())
})?;

        Ok(())
    }
}
