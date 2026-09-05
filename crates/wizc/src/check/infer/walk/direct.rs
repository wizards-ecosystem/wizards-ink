use super::*;

impl<'a> Walk<'a> {
    pub(super) fn ignored_arguments(&mut self, args: Vec<ast::Arg>) {
        for arg in args.into_iter().rev() {
            self.discard();
            self.argument(arg.value, None, false);
        }
    }

    pub(super) fn call(&mut self, expr: ExprId, callee: ExprId, args: Vec<ast::Arg>, span: Span) {
        self.next(move |checker, walk| {
            if let ExprKind::Name(name) = checker.ast.expr(callee).kind.clone() {
                match checker.resolve_call_name(&name) {
                    Resolved::Value(NameRes::Fn(id), _) => {
                        if checker.const_mode {
                            walk.result(checker.const_call_error(span));
                            return;
                        }
                        if !checker.world.fn_info(id).params.is_empty()
                            && checker.shares_name_with_prelude(&name)
                        {
                            walk.overload(expr, name, args, None, span);
                        } else {
                            walk.function_call(expr, CallTarget::Fn(id), args, None, span);
                        }
                        return;
                    }
                    Resolved::Value(NameRes::Variant(enm, index), _) => {
                        walk.variant_call(expr, enm, index, args, span);
                        return;
                    }
                    Resolved::BareVariants(candidates) => {
                        if let [candidate] = candidates.as_slice() {
                            walk.variant_call(expr, candidate.0, candidate.1, args, span);
                        } else {
                            walk.result(checker.ambiguous_variant(&name, &candidates, span));
                            walk.ignored_arguments(args);
                        }
                        return;
                    }
                    Resolved::StructVariants(structure, candidates) => {
                        walk.struct_variant_call(expr, name, structure, candidates, args, span);
                        return;
                    }
                    Resolved::Value(NameRes::Builtin(id), _) => {
                        if checker.const_mode {
                            walk.result(checker.const_call_error(span));
                        } else {
                            walk.function_call(expr, CallTarget::Builtin(id), args, None, span);
                        }
                        return;
                    }
                    Resolved::AmbiguousBuiltin => {
                        if checker.const_mode {
                            walk.result(checker.const_call_error(span));
                        } else {
                            walk.overload(expr, name, args, None, span);
                        }
                        return;
                    }
                    Resolved::StructType(id) => {
                        walk.struct_call(expr, id, args, span);
                        return;
                    }
                    Resolved::EnumType(id) => {
                        let name = checker.world.enum_info(id).name.clone();
                        checker.error(
                            "type-as-value",
                            span,
                            format!("`{name}` is constructed with `{name}.Variant(...)`"),
                        );
                        walk.result(Ty::Error);
                        return;
                    }
                    _ => {}
                }
            }
            if checker.const_mode
                && !matches!(
                    checker.ast.expr(callee).kind,
                    ExprKind::Name(_) | ExprKind::Field { .. }
                )
            {
                walk.result(checker.const_call_error(span));
                return;
            }
            let saved = std::mem::replace(&mut checker.allow_fn_param, true);
            walk.next(move |checker, walk| {
                let ty = walk.take();
                checker.allow_fn_param = saved;
                walk.value_call(expr, ty, args, span);
            });
            walk.infer(callee, None);
        });
    }

    pub(in super::super) fn value_call(
        &mut self,
        expr: ExprId,
        callee: Ty,
        args: Vec<ast::Arg>,
        span: Span,
    ) {
        self.next(move |checker, walk| {
            if !checker.call_type_args(expr).is_empty() {
                checker.error("type-application-value", span, "explicit type arguments apply to a directly resolved generic callable, not a stored function value");
            }
            match &mut checker.u.shallow(&callee) {
                Ty::Fn(params, ret) => {
                    let params = std::mem::take(params);
                    let ret = ret.take();
                    if args.len() != params.len() {
                        checker.error("arity", span, format!("this function takes {} argument{}, found {}", params.len(), if params.len() == 1 { "" } else { "s" }, args.len()));
                    }
                    let count = args.len().min(params.len());
                    walk.next(move |checker, walk| {
                        checker.insert_call_res(expr, CallRes { target: CallTarget::Value, args: (0..count).map(|index| ArgSource::Given(index as u32)).collect() });
                        walk.result(ret);
                    });
                    for (index, arg) in args.into_iter().enumerate().rev() {
                        let expected = params.get(index).cloned();
                        walk.next(move |checker, walk| {
                            if expected.is_some() {
                                if arg.label.is_some() { checker.error("unexpected-label", checker.ast.expr(arg.value).span, "function values take positional arguments"); }
                                if arg.is_ref { checker.error("unexpected-ref", checker.ast.expr(arg.value).span, "`&` marks inout parameters; function values have none"); }
                            }
                            walk.discard(); walk.argument(arg.value, expected, false);
                        });
                    }
                }
                Ty::Error | Ty::Never => { walk.result(Ty::Error); walk.ignored_arguments(args); }
                other => {
                    let shown = display(&checker.u.resolve(other), checker.world);
                    checker.error("not-callable", span, format!("this has type {shown}, which is not callable"));
                    walk.result(Ty::Error); walk.ignored_arguments(args);
                }
            }
        });
    }
}
