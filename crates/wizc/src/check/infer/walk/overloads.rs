use super::probes::{CallInput, CandidateInput, ProbeReceiver, Scope};
use super::*;

struct Named {
    expr: ExprId,
    name: String,
    set: Vec<FnId>,
    args: Vec<ast::Arg>,
    span: Span,
    first: usize,
}

struct Overload {
    call: CallInput,
    name: String,
    receiver: Option<(ExprId, Ty)>,
    first: Option<usize>,
    scope: Scope,
}

impl<'a> Walk<'a> {
    pub(in super::super) fn overload(
        &mut self,
        expr: ExprId,
        name: String,
        args: Vec<ast::Arg>,
        receiver: Option<(ExprId, Ty)>,
        span: Span,
    ) {
        self.next(move |checker, walk| {
            let first = match args.first() {
                Some(arg) if arg.label.is_none() => Some(0),
                _ => match checker.labelled_first(&name, &args) {
                    Ok(found) => found.map(|found| args.iter().position(|arg| std::ptr::eq(arg, found)).expect("the selected argument")),
                    Err(()) => {
                        checker.error("ambiguous-call", span, format!("`{name}` is several functions, and these labels name more than one of them first"));
                        walk.result(Ty::Error); walk.ignored_arguments(args); return;
                    }
                },
            };
            let scope = walk.transaction(checker, receiver.is_none());
            let first_expr = first.map(|index| (args[index].value, args[index].is_ref));
            let known = receiver.as_ref().map(|(_, ty)| ty.clone());
            let state = Overload { call: CallInput { expr, args: args.into(), span }, name, receiver, first, scope };
            if let Some(ty) = known {
                walk.overload_first(state); walk.result(ty);
            } else if let Some((expr, is_ref)) = first_expr {
                walk.overload_first(state);
                if is_ref { walk.place(expr, true); } else { walk.argument(expr, None, false); }
            } else {
                checker.error("ambiguous-name", span, format!("`{}` is several functions, and which one this is depends on its first argument", state.name));
                walk.commit(checker, scope); walk.result(Ty::Error);
            }
        });
    }

    fn overload_first(&mut self, state: Overload) {
        self.next(move |checker, walk| {
            let first_ty = walk.take();
            if matches!(checker.u.shallow(&first_ty), Ty::Error) {
                walk.overload_error_arguments(state);
                return;
            }
            let unresolved = !checker.u.is_resolved(&first_ty);
            let known = checker.u.known(&first_ty);
            let found = if state.receiver.is_some() {
                checker.world.ufcs_candidates(
                    checker.module_id,
                    &state.name,
                    &known,
                    &checker.param_bounds,
                )
            } else {
                checker.world.direct_receiver_candidates(
                    checker.module_id,
                    &state.name,
                    &known,
                    &checker.param_bounds,
                )
            }
            .for_checking();
            let probe = CandidateInput {
                call: state.call.clone(),
                receiver: ProbeReceiver::Direct(state.receiver.clone()),
            };
            walk.direct_fallback(
                probe,
                state.name.clone(),
                known,
                found,
                move |checker, walk, found| {
                    walk.overload_selected(checker, state, first_ty, unresolved, found);
                },
            );
        });
    }

    fn overload_error_arguments(&mut self, state: Overload) {
        let done = state.first.map(|index| state.call.args[index].value);
        let args = state
            .call
            .args
            .iter()
            .filter(|arg| Some(arg.value) != done)
            .cloned()
            .collect();
        self.next(move |checker, walk| {
            walk.commit(checker, state.scope);
            walk.result(Ty::Error);
        });
        self.ignored_arguments(args);
    }

    fn overload_selected(
        &mut self,
        checker: &mut Checker<'a>,
        state: Overload,
        first_ty: Ty,
        unresolved: bool,
        found: UfcsCandidates,
    ) {
        let expr = state.call.expr;
        let span = state.call.span;
        if let [id] = found.functions.as_slice() {
            self.rollback(checker, state.scope);
            self.function_call(
                expr,
                CallTarget::Fn(*id),
                state.call.args.to_vec(),
                state
                    .receiver
                    .map(|(expr, ty)| CallReceiver::Known(expr, ty)),
                span,
            );
            return;
        }
        if found.functions.len() > 1 {
            let shown = checker.show(&first_ty);
            checker.error(
                if unresolved {
                    "cannot-infer"
                } else {
                    "ambiguous-call"
                },
                span,
                if unresolved {
                    format!(
                        "the type here isn't known yet, so `{}` can't be resolved — annotate it",
                        state.name
                    )
                } else {
                    format!(
                        "`{}` is several functions here, and more than one takes {} first",
                        state.name, shown
                    )
                },
            );
            self.commit(checker, state.scope);
            self.result(Ty::Error);
            return;
        }
        match found.builtins.as_slice() {
            [] => {
                let shown = checker.show(&first_ty);
                checker.error(
                    "no-overload",
                    span,
                    format!("`{}` does not accept {shown}", state.name),
                );
                self.overload_error_arguments(state);
            }
            [id] => {
                let id = *id;
                let scope = state.scope;
                self.next(move |checker, walk| walk.commit(checker, scope));
                if let Some((expr, ty)) = state.receiver {
                    self.function_call(
                        state.call.expr,
                        CallTarget::Builtin(id),
                        state.call.args.to_vec(),
                        Some(CallReceiver::Known(expr, ty)),
                        span,
                    );
                } else {
                    self.builtin_after_first(checker, state.call, state.name, id, first_ty);
                }
            }
            _ => {
                checker.error(if unresolved { "cannot-infer" } else { "ambiguous-call" }, span, if unresolved {
                    format!("the type here isn't known yet, so `{}` can't be resolved — annotate it", state.name)
                } else { format!("`{}` is ambiguous here — qualify or annotate the argument", state.name) });
                self.commit(checker, state.scope);
                self.result(Ty::Error);
            }
        }
    }

    fn builtin_after_first(
        &mut self,
        checker: &mut Checker<'a>,
        call: CallInput,
        name: String,
        id: BuiltinId,
        first_ty: Ty,
    ) {
        let sig = checker.world.builtin(id);
        let bounds = checker.builtin_bounds(id);
        let generic_args = checker.instantiate_for_call(call.expr, &bounds, sig.name, call.span);
        let params: Vec<_> = sig
            .params
            .iter()
            .map(|ty| ty.instantiate(&generic_args))
            .collect();
        if sig.first_inout {
            if let Some(arg) = call.args.first()
                && !arg.is_ref
            {
                checker.error(
                    "inout-needs-ref",
                    checker.ast.expr(arg.value).span,
                    "this parameter is inout — pass it as `&name`",
                );
            }
        } else if call.args.first().is_some_and(|arg| arg.is_ref) {
            checker.error(
                "ref-not-inout",
                checker.ast.expr(call.args[0].value).span,
                "`&` is only for inout parameters",
            );
        }
        if let Some(param) = params.first() {
            checker.unify_at(&first_ty, param, call.span, "the first argument");
        }
        if call.args.len() != params.len() {
            checker.error(
                "arity",
                call.span,
                format!(
                    "`{name}` takes {} argument{}, found {}",
                    params.len(),
                    if params.len() == 1 { "" } else { "s" },
                    call.args.len()
                ),
            );
        }
        let sources = std::iter::once(ArgSource::Given(0))
            .chain(
                (1..call.args.len().min(params.len())).map(|index| ArgSource::Given(index as u32)),
            )
            .collect();
        let args = call.args.clone();
        self.next(move |checker, walk| {
            checker.check_exclusivity(&call.args, None, call.span);
            checker.insert_call_res(
                call.expr,
                CallRes {
                    target: CallTarget::Builtin(id),
                    args: sources,
                },
            );
            walk.result(sig.ret.instantiate(&generic_args));
        });
        for arg in args.iter().skip(params.len().max(1)).rev() {
            self.discard();
            self.argument(arg.value, None, false);
        }
        for (arg, param) in args.iter().zip(params).skip(1).rev() {
            let arg = arg.clone();
            self.next(move |checker, walk| {
                if arg.label.is_some() {
                    checker.error(
                        "unknown-label",
                        checker.ast.expr(arg.value).span,
                        "built-in functions take positional arguments",
                    );
                }
                walk.discard();
                walk.argument(arg.value, Some(param), false);
            });
        }
    }
    pub(in super::super) fn named_overload(
        &mut self,
        expr: ExprId,
        name: String,
        set: Vec<FnId>,
        args: Vec<ast::Arg>,
        span: Span,
    ) {
        self.next(move |checker, walk| {
            let first = if args.first().is_some_and(|arg| arg.label.is_none()) { Some(0) } else {
                let mut found = args.iter().enumerate().filter(|(_, arg)| arg.label.as_ref().is_some_and(|label| set.iter().any(|id| {
                    checker.world.fn_info(*id).params.first().and_then(|param| param.label.as_deref()) == Some(label.text.as_str())
                })));
                let first = found.next().map(|(index, _)| index);
                first.filter(|_| found.next().is_none())
            };
            let Some(first) = first else {
                checker.error("ambiguous-call", span, format!("`{name}` is several functions here, and they are told apart by their first argument"));
                walk.result(Ty::Error); walk.ignored_arguments(args); return;
            };
            let value = args[first].value;
            let is_ref = args[first].is_ref;
            walk.named_first(Named { expr, name, set, args, span, first });
            if is_ref { walk.place(value, true); } else { walk.argument(value, None, false); }
        });
    }

    fn named_first(&mut self, state: Named) {
        self.next(move |checker, walk| {
            let first_ty = walk.take();
            let Named {
                expr,
                name,
                set,
                args,
                span,
                first,
            } = state;
            if matches!(checker.u.shallow(&first_ty), Ty::Error) {
                walk.result(Ty::Error);
                walk.ignored_arguments(
                    args.into_iter()
                        .enumerate()
                        .filter(|(index, _)| *index != first)
                        .map(|(_, arg)| arg)
                        .collect(),
                );
                return;
            }
            if !checker.u.is_resolved(&first_ty) {
                checker.error(
                    "cannot-infer",
                    span,
                    format!(
                        "the type here isn't known yet, so `{name}` can't be resolved — annotate it"
                    ),
                );
                walk.result(Ty::Error);
                walk.ignored_arguments(
                    args.into_iter()
                        .enumerate()
                        .filter(|(index, _)| *index != first)
                        .map(|(_, arg)| arg)
                        .collect(),
                );
                return;
            }
            let known = checker.u.known(&first_ty);
            let label_fits: Vec<_> = set
                .into_iter()
                .filter(|id| {
                    args[first].label.as_ref().is_none_or(|label| {
                        checker
                            .world
                            .fn_info(*id)
                            .params
                            .first()
                            .and_then(|param| param.label.as_deref())
                            == Some(label.text.as_str())
                    })
                })
                .collect();
            let fits = checker
                .world
                .function_candidates(
                    checker.module_id,
                    &label_fits,
                    &known,
                    &checker.param_bounds,
                )
                .for_checking()
                .functions;
            match fits.as_slice() {
                [id] => walk.function_call(expr, CallTarget::Fn(*id), args, None, span),
                [] => {
                    let shown = checker.show(&first_ty);
                    checker.error(
                        "no-overload",
                        span,
                        format!("no `{name}` in that module takes {shown} first"),
                    );
                    walk.result(Ty::Error);
                    walk.ignored_arguments(
                        args.into_iter()
                            .enumerate()
                            .filter(|(index, _)| *index != first)
                            .map(|(_, arg)| arg)
                            .collect(),
                    );
                }
                _ => {
                    checker.error(
                        "ambiguous-call",
                        span,
                        format!("`{name}` matches more than one function in that module"),
                    );
                    walk.result(Ty::Error);
                }
            }
        });
    }
}
