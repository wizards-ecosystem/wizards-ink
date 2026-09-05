use super::*;

struct ParamView {
    name: Option<String>,
    inout: bool,
    ty: Ty,
    default: Option<ExprId>,
    nonescaping: bool,
}

struct FunctionCall {
    expr: ExprId,
    target: CallTarget,
    args: Vec<ast::Arg>,
    receiver: Option<CallReceiver>,
    span: Span,
    params: Vec<ParamView>,
    ret: Ty,
    generic_args: Vec<Ty>,
    filled: Vec<Option<ArgSource>>,
    seen_label: bool,
    next: usize,
}

impl<'a> Walk<'a> {
    pub(in super::super) fn method_ufcs(
        &mut self,
        expr: ExprId,
        target: CallTarget,
        args: Vec<ast::Arg>,
        receiver: MethodReceiver,
        span: Span,
    ) {
        self.next(move |checker, walk| {
            let MethodReceiver {
                expr: base,
                ty,
                optional,
            } = receiver;
            let inout = checker.method_receiver_is_inout(target);
            if inout && optional {
                checker.error(
                    "inout-through-optional",
                    span,
                    "`?.` cannot mutate through an Option — match on it first",
                );
            }
            walk.function_call(
                expr,
                target,
                args,
                Some(CallReceiver::Known(base, ty)),
                span,
            );
            if inout && !optional {
                walk.discard();
                walk.place(base, true);
            }
        });
    }
    fn function_arguments(&mut self, mut state: FunctionCall) {
        self.next(move |checker, walk| {
            let Some(arg) = state.args.get(state.next) else {
                walk.finish_function(state);
                return;
            };
            let index = state.next;
            state.next += 1;
            let value = arg.value;
            let span = checker.ast.expr(value).span;
            let offset = usize::from(state.receiver.is_some());
            let mut mark_extra = false;
            let parameter = match &arg.label {
                None => {
                    if state.seen_label {
                        checker.error(
                            "positional-after-label",
                            span,
                            "positional arguments go before labeled ones",
                        );
                    }
                    let selected = index + offset;
                    if selected >= state.params.len() {
                        let takes = state.params.len();
                        checker.error(
                            "arity",
                            span,
                            format!(
                                "this takes {takes} argument{}, and there {} {}",
                                if takes == 1 { "" } else { "s" },
                                if state.args.len() + offset == 1 {
                                    "is"
                                } else {
                                    "are"
                                },
                                state.args.len() + offset
                            ),
                        );
                        mark_extra = true;
                        None
                    } else {
                        Some(selected)
                    }
                }
                Some(label) => {
                    state.seen_label = true;
                    let selected = state
                        .params
                        .iter()
                        .position(|param| param.name.as_deref() == Some(&label.text));
                    if selected.is_none() {
                        let mut message = format!("no parameter named `{}`", label.text);
                        let names: Vec<_> = state
                            .params
                            .iter()
                            .filter_map(|param| param.name.as_deref())
                            .collect();
                        if state.params.iter().all(|param| param.name.is_none()) {
                            message = "built-in functions take positional arguments".to_string();
                        } else if !names.is_empty() {
                            message.push_str(&format!(" — parameters are: {}", names.join(", ")));
                        }
                        checker.error("unknown-label", label.span, message);
                    }
                    selected
                }
            };
            let parameter = parameter.filter(|&index| {
                if state.filled[index].is_some() {
                    checker.error("duplicate-arg", span, "this parameter is already given");
                    false
                } else {
                    true
                }
            });
            if let Some(parameter) = parameter {
                let param = &state.params[parameter];
                if param.inout && !arg.is_ref {
                    checker.error(
                        "inout-needs-ref",
                        span,
                        "this parameter is inout — pass it as `&name` so the mutation is visible",
                    );
                }
                if !param.inout && arg.is_ref {
                    checker.error("ref-not-inout", span, "`&` is only for inout parameters");
                }
                let expected = param.ty.clone();
                let nonescaping = param.nonescaping;
                let is_ref = arg.is_ref;
                state.filled[parameter] = Some(ArgSource::Given(index as u32));
                walk.function_arguments(state);
                if is_ref {
                    walk.next(move |checker, walk| {
                        let ty = walk.take();
                        checker.unify_at(&ty, &expected, span, "this inout argument");
                    });
                    walk.place(value, true);
                } else {
                    walk.discard();
                    walk.argument(value, Some(expected), nonescaping);
                }
            } else {
                walk.function_arguments(state);
                walk.next(move |checker, walk| {
                    let ty = walk.take();
                    if mark_extra {
                        checker.u.mark(&ty);
                    }
                });
                walk.argument(value, None, false);
            }
        });
    }
    pub(in super::super) fn function_call(
        &mut self,
        expr: ExprId,
        target: CallTarget,
        args: Vec<ast::Arg>,
        receiver: Option<CallReceiver>,
        span: Span,
    ) {
        self.next(move |checker, walk| {
            let params: Vec<ParamView>;
            let ret: Ty;
            let generic_args: Vec<Ty>;
            match target {
                CallTarget::Fn(id) => {
                    let info = checker.world.fn_info(id);
                    if info.module != checker.module_id && !info.is_pub {
                        checker.error(
                            "private-item",
                            span,
                            format!("`{}` is private to its module — mark it `pub`", info.name),
                        );
                    }
                    let bounds = info.bounds.clone();
                    let what = info.name.clone();
                    generic_args = checker.instantiate_for_call(expr, &bounds, &what, span);
                    params = info
                        .params
                        .iter()
                        .map(|p| ParamView {
                            name: p.label.clone(),
                            inout: p.inout,
                            ty: p.ty.instantiate(&generic_args),
                            default: p.default,
                            nonescaping: p.nonescaping,
                        })
                        .collect();
                    ret = info.ret.instantiate(&generic_args);
                }
                CallTarget::Builtin(id) => {
                    let sig = checker.world.builtin(id);
                    let bounds = checker.builtin_bounds(id);
                    generic_args = checker.instantiate_for_call(expr, &bounds, sig.name, span);
                    match sig.kind {
                        Builtin::MapNew => checker.hash_members.push((
                            HashMember::MapKey,
                            span,
                            generic_args[0].clone(),
                        )),
                        Builtin::SetNew => checker.hash_members.push((
                            HashMember::SetElement,
                            span,
                            generic_args[0].clone(),
                        )),
                        _ => {}
                    }
                    params = sig
                        .params
                        .iter()
                        .enumerate()
                        .map(|(i, t)| ParamView {
                            name: None,
                            inout: i == 0 && sig.first_inout,
                            ty: t.instantiate(&generic_args),
                            default: None,
                            // No builtin takes a closure; every one that looks like
                            // it does is the Wizzy prelude.
                            nonescaping: false,
                        })
                        .collect();
                    ret = sig.ret.instantiate(&generic_args);
                }
                _ => unreachable!("check_fn_call handles fns and builtins"),
            }

            let filled = vec![None; params.len()];
            let mut state = FunctionCall {
                expr,
                target,
                args,
                receiver,
                span,
                params,
                ret,
                generic_args,
                filled,
                seen_label: false,
                next: 0,
            };
            let mut context = None;
            if let Some(receiver) = &state.receiver {
                if state.params.is_empty() {
                    checker.error("arity", span, "this function takes no arguments");
                } else {
                    let param = &state.params[0];
                    match receiver {
                        CallReceiver::Known(expr, ty) => checker.unify_at(
                            ty,
                            &param.ty,
                            checker.ast.expr(*expr).span,
                            "the receiver",
                        ),
                        CallReceiver::Contextual(expr) => {
                            context =
                                Some((*expr, param.ty.clone(), param.inout, param.nonescaping))
                        }
                    }
                    state.filled[0] = Some(ArgSource::Receiver);
                }
            }
            walk.function_arguments(state);
            if let Some((expr, expected, inout, nonescaping)) = context {
                if inout {
                    walk.next(move |checker, walk| {
                        let ty = walk.take();
                        checker.unify_at(
                            &ty,
                            &expected,
                            checker.ast.expr(expr).span,
                            "the receiver",
                        );
                    });
                    walk.place(expr, true);
                } else {
                    walk.discard();
                    walk.argument(expr, Some(expected), nonescaping);
                }
            }
        });
    }

    fn finish_function(&mut self, state: FunctionCall) {
        self.next(move |checker, walk| {
            let FunctionCall {
                expr,
                target,
                args,
                receiver,
                span,
                params,
                ret,
                generic_args,
                filled,
                ..
            } = state;
            let mut sources = Vec::new();
            for (i, (param, slot)) in params.iter().zip(&filled).enumerate() {
                match slot {
                    Some(source) => sources.push(*source),
                    None => match param.default {
                        Some(default) => sources.push(ArgSource::Default(default)),
                        None => {
                            // A builtin's parameters are types rather than
                            // names, so there is nothing to put in backticks:
                            // `#3` reads like a name the caller could have
                            // written, and there is no such name.
                            let message = match &param.name {
                                Some(name) => format!("missing argument `{name}`"),
                                None => format!(
                                    "missing the {} argument, which is {}",
                                    ordinal(i + 1),
                                    checker.show(&param.ty)
                                ),
                            };
                            checker.error("missing-arg", span, message);
                            sources.push(ArgSource::Given(u32::MAX));
                        }
                    },
                }
            }

            // Only an `inout` receiver is storage the call takes; a receiver by
            // value is an ordinary read like any other argument.
            let held_receiver = receiver
                .as_ref()
                .filter(|_| params.first().is_some_and(|p| p.inout))
                .map(|receiver| match receiver {
                    CallReceiver::Known(expr, _) | CallReceiver::Contextual(expr) => *expr,
                });
            checker.check_exclusivity(&args, held_receiver, span);
            checker.insert_call_res(
                expr,
                CallRes {
                    target,
                    args: sources,
                },
            );
            checker.call_type_args.push((expr, generic_args));
            // A call result can be larger than its parts by more than a constant
            // ([ADR-0121]), so the ceiling is charged where the growth happens.
            walk.result(checker.bounded_type(ret, span, "this call's result"));
        });
    }
}
