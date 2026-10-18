use super::*;
use crate::compiler_control::materialize::{append_format, append_text};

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
    /// Open variables the call's expected type gives a numeric domain.
    hints: Vec<(u32, Ty)>,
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
        expected: Option<Ty>,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let MethodReceiver {
                expr: base,
                ty,
                optional,
            } = receiver;
            let inout = checker.method_receiver_is_inout(target)?;
            if inout && optional {
                checker.error(
                    "inout-through-optional",
                    span,
                    "`?.` cannot mutate through an Option: match on it first",
                )?;
            }
            walk.function_call(
                expr,
                target,
                args,
                Some(CallReceiver::Known(base, ty)),
                span,
                expected,
            )?;
            if inout && !optional {
                walk.discard()?;
                walk.place(base, true)?;
            }

            Ok(())
        })?;

        Ok(())
    }
    fn function_arguments(&mut self, mut state: FunctionCall) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let Some(arg) = state.args.get(state.next) else {
                walk.finish_function(state)?;
                return Ok(());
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
                        )?;
                    }
                    let selected = index + offset;
                    if selected >= state.params.len() {
                        let takes = state.params.len();
                        checker.error_with("arity", span, |budget| {
                            budget.work(2)?;
                            format_text(
                                budget,
                                format_args!(
                                    "this takes {takes} argument{}, and there {} {}",
                                    if takes == 1 { "" } else { "s" },
                                    if state.args.len() + offset == 1 {
                                        "is"
                                    } else {
                                        "are"
                                    },
                                    state.args.len() + offset
                                ),
                            )
                        })?;
                        mark_extra = true;
                        None
                    } else {
                        Some(selected)
                    }
                }
                Some(label) => {
                    state.seen_label = true;
                    let mut selected = None;
                    for (index, param) in state.params.iter().enumerate() {
                        checker.budget.work(1)?;
                        if let Some(name) = &param.name
                            && crate::compiler_control::materialize::text_eq(
                                checker.budget,
                                name,
                                &label.text,
                            )?
                        {
                            selected = Some(index);
                            break;
                        }
                    }
                    if selected.is_none() {
                        let mut message = String::new();
                        let mut capacity = 0;
                        for param in &state.params {
                            checker.budget.work(1)?;
                            if let Some(name) = &param.name {
                                if message.is_empty() {
                                    append_format(
                                        checker.budget,
                                        &mut message,
                                        &mut capacity,
                                        format_args!(
                                            "no parameter named `{}`. Parameters are: ",
                                            label.text
                                        ),
                                    )?;
                                } else {
                                    append_text(checker.budget, &mut message, &mut capacity, ", ")?;
                                }
                                append_text(checker.budget, &mut message, &mut capacity, name)?;
                            }
                        }
                        if message.is_empty() {
                            append_text(
                                checker.budget,
                                &mut message,
                                &mut capacity,
                                "built-in functions take positional arguments",
                            )?;
                        }
                        checker.error("unknown-label", label.span, &message)?;
                        checker.budget.work(1)?;
                        drop(message);
                    }
                    selected
                }
            };
            let parameter = match parameter {
                Some(index) if state.filled[index].is_some() => {
                    checker.error("duplicate-arg", span, "this parameter is already given")?;
                    None
                }
                selected => selected,
            };
            if let Some(parameter) = parameter {
                let param = &state.params[parameter];
                if param.inout && !arg.is_ref {
                    checker.error(
                        "inout-needs-ref",
                        span,
                        "this parameter is inout: pass it as `&name` so the mutation is visible",
                    )?;
                }
                if !param.inout && arg.is_ref {
                    checker.error("ref-not-inout", span, "`&` is only for inout parameters")?;
                }
                let expected = checker.copy_ty(&param.ty)?;
                if !arg.is_ref {
                    checker.literal_from_hints(&state.hints, &expected, value)?;
                }
                let nonescaping = param.nonescaping;
                let is_ref = arg.is_ref;
                state.filled[parameter] = Some(ArgSource::Given(index as u32));
                walk.function_arguments(state)?;
                if is_ref {
                    walk.next(move |checker, walk| {
                        let ty = walk.take()?;
                        checker.unify_at(&ty, &expected, span, "this inout argument")?;

                        Ok(())
                    })?;
                    walk.place(value, true)?;
                } else {
                    walk.discard()?;
                    walk.argument(value, Some(expected), nonescaping)?;
                }
            } else {
                walk.function_arguments(state)?;
                walk.next(move |checker, walk| {
                    let ty = walk.take()?;
                    if mark_extra {
                        checker.mark(&ty)?;
                    }

                    Ok(())
                })?;
                walk.argument(value, None, false)?;
            }

            Ok(())
        })?;

        Ok(())
    }
    pub(in super::super) fn function_call(
        &mut self,
        expr: ExprId,
        target: CallTarget,
        args: Vec<ast::Arg>,
        receiver: Option<CallReceiver>,
        span: Span,
        expected: Option<Ty>,
    ) -> CheckResult<()> {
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
                            format_args!("`{}` is private to its module: mark it `pub`", info.name),
                        )?;
                    }
                    generic_args =
                        checker.instantiate_for_call(expr, &info.bounds, &info.name, span)?;
                    for witness in &info.witnesses {
                        checker.budget.work(1)?;
                        let subject = checker.copy_ty(&generic_args[witness.param as usize])?;
                        let args = materialize::instantiate_tys(
                            checker.budget,
                            &witness.args,
                            &generic_args,
                        )?;
                        let why =
                            format_text(checker.budget, format_args!("`{}` needs it", info.name))?;
                        let result = checker.push_interface_obligation(
                            subject,
                            args,
                            witness.interface,
                            span,
                            &why,
                        );
                        crate::check::transaction::retire::finish(checker.budget, why, result)?;
                    }
                    params = materialize::sequence(checker.budget, &info.params, |p| {
                        checker.budget.nodes(1)?;
                        Ok(ParamView {
                            name: p
                                .label
                                .as_ref()
                                .map(|name| {
                                    crate::compiler_control::materialize::copy_text(
                                        checker.budget,
                                        name,
                                    )
                                })
                                .transpose()?,
                            inout: p.inout,
                            ty: checker.instantiate_ty(&p.ty, &generic_args)?,
                            default: p.default,
                            nonescaping: p.nonescaping,
                        })
                    })?;
                    ret = checker.instantiate_ty(&info.ret, &generic_args)?;
                }
                CallTarget::Builtin(id) => {
                    let sig = checker.world.builtin(id);
                    let bounds = checker.builtin_bounds(id)?;
                    generic_args = checker.instantiate_for_call(expr, &bounds, sig.name, span)?;
                    match sig.kind {
                        Builtin::MapNew => checker
                            .push_map_key_obligation(checker.copy_ty(&generic_args[0])?, span)?,
                        Builtin::SetNew => checker.push_set_element_obligation(
                            checker.copy_ty(&generic_args[0])?,
                            span,
                        )?,
                        _ => {}
                    }
                    let mut built = Vec::new();
                    crate::compiler_control::materialize::reserve_vec(
                        checker.budget,
                        &mut built,
                        &mut 0,
                        sig.params.len(),
                    )?;
                    for (i, ty) in sig.params.iter().enumerate() {
                        checker.budget.work(1)?;
                        checker.budget.nodes(1)?;
                        built.push(ParamView {
                            name: None,
                            inout: i == 0 && sig.first_inout,
                            ty: checker.instantiate_ty(ty, &generic_args)?,
                            default: None,
                            // No builtin takes a closure; every one that looks like
                            // it does is the Wizzy prelude.
                            nonescaping: false,
                        });
                    }
                    params = built;
                    ret = checker.instantiate_ty(&sig.ret, &generic_args)?;
                }
                CallTarget::Requirement {
                    interface,
                    requirement,
                    bound,
                } => {
                    let info =
                        &checker.world.interface_info(interface).requirements[requirement as usize];
                    generic_args = checker.instantiate_for_call(expr, &[], &info.name, span)?;
                    let substitution = checker.requirement_substitution(bound)?;
                    let built = (|| {
                        let views = materialize::sequence(checker.budget, &info.params, |p| {
                            checker.budget.nodes(1)?;
                            Ok(ParamView {
                                name: p
                                    .label
                                    .as_ref()
                                    .map(|name| {
                                        crate::compiler_control::materialize::copy_text(
                                            checker.budget,
                                            name,
                                        )
                                    })
                                    .transpose()?,
                                inout: p.inout,
                                ty: checker.instantiate_ty(&p.ty, &substitution)?,
                                default: None,
                                nonescaping: p.nonescaping,
                            })
                        })?;
                        let ret = checker.instantiate_ty(&info.ret, &substitution)?;
                        Ok((views, ret))
                    })();
                    let (views, result) = match built {
                        Ok(built) => built,
                        Err(error) => {
                            return Err(crate::check::transaction::retire::reject_owner(
                                checker.budget,
                                substitution,
                                error,
                            ));
                        }
                    };
                    crate::check::transaction::retire::finish(
                        checker.budget,
                        substitution,
                        Ok(()),
                    )?;
                    params = views;
                    ret = result;
                }
                _ => unreachable!("check_fn_call handles fns, builtins and requirements"),
            }

            let hints = checker.literal_var_hints(&ret, expected.as_ref())?;
            let filled = materialize::sequence(checker.budget, &params, |_| Ok(None))?;
            checker.budget.work(1)?;
            checker.budget.nodes(1)?;
            let mut state = FunctionCall {
                expr,
                target,
                args,
                receiver,
                span,
                params,
                ret,
                generic_args,
                hints,
                filled,
                seen_label: false,
                next: 0,
            };
            let mut context = None;
            if let Some(receiver) = &state.receiver {
                if state.params.is_empty() {
                    checker.error("arity", span, "this function takes no arguments")?;
                } else {
                    let param = &state.params[0];
                    match receiver {
                        CallReceiver::Known(expr, ty) => checker.unify_at(
                            ty,
                            &param.ty,
                            checker.ast.expr(*expr).span,
                            "the receiver",
                        )?,
                        CallReceiver::Contextual(expr) => {
                            context = Some((
                                *expr,
                                checker.copy_ty(&param.ty)?,
                                param.inout,
                                param.nonescaping,
                            ))
                        }
                    }
                    state.filled[0] = Some(ArgSource::Receiver);
                }
            }
            walk.function_arguments(state)?;
            if let Some((expr, expected, inout, nonescaping)) = context {
                if inout {
                    walk.next(move |checker, walk| {
                        let ty = walk.take()?;
                        checker.unify_at(
                            &ty,
                            &expected,
                            checker.ast.expr(expr).span,
                            "the receiver",
                        )?;

                        Ok(())
                    })?;
                    walk.place(expr, true)?;
                } else {
                    walk.discard()?;
                    walk.argument(expr, Some(expected), nonescaping)?;
                }
            }

            Ok(())
        })?;

        Ok(())
    }

    fn finish_function(&mut self, state: FunctionCall) -> CheckResult<()> {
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
            crate::compiler_control::materialize::reserve_vec(
                checker.budget,
                &mut sources,
                &mut 0,
                params.len(),
            )?;
            for (i, (param, slot)) in params.iter().zip(&filled).enumerate() {
                checker.budget.work(1)?;
                match slot {
                    Some(source) => sources.push(*source),
                    None => match param.default {
                        Some(default) => sources.push(ArgSource::Default(default)),
                        None => {
                            // A builtin's parameters are types rather than
                            // names, so there is nothing to put in backticks:
                            // `#3` reads like a name the caller could have
                            // written, and there is no such name.
                            match &param.name {
                                Some(name) => checker.error(
                                    "missing-arg",
                                    span,
                                    format_args!("missing argument `{name}`"),
                                )?,
                                None => {
                                    let ordinal = ordinal_in(checker.budget, i + 1)?;
                                    let shown = checker.show(&param.ty)?;
                                    shown.retire_in(checker.budget, |shown| {
                                        checker.error(
                                            "missing-arg",
                                            span,
                                            format_args!(
                                                "missing the {ordinal} argument, which is {shown}"
                                            ),
                                        )
                                    })?;
                                    checker.budget.work(1)?;
                                    drop(ordinal);
                                }
                            }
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
            checker.check_exclusivity(&args, held_receiver, span)?;
            for (index, (param, source)) in params.iter().zip(&sources).enumerate() {
                checker.budget.work(1)?;
                if !param.inout {
                    continue;
                }
                let place = match source {
                    ArgSource::Given(index) => args
                        .get(*index as usize)
                        .filter(|arg| arg.is_ref)
                        .map(|arg| arg.value),
                    ArgSource::Receiver => held_receiver,
                    ArgSource::Default(_) => None,
                };
                if let Some(place) = place {
                    let ty = checker.place_type_only(place)?;
                    checker.push_inout_type(expr, index as u32, ty)?;
                }
            }
            checker.insert_call_res(
                expr,
                CallRes {
                    inout_sources: checker.empty_inout_sources()?,
                    target,
                    args: sources,
                },
            )?;
            // How the call meets its callee's interface bounds is known once its
            // types are final; until then its entry is empty.
            if let CallTarget::Fn(id) = target
                && !checker.world.fn_info(id).witnesses.is_empty()
            {
                checker.insert_dictionaries(expr, Vec::new())?;
            }
            checker.push_call_type_args(expr, generic_args)?;
            // A call result can be larger than its parts by more than a constant
            // ([ADR-0121]), so the ceiling is charged where the growth happens.
            walk.result(checker.bounded_type(ret, span, "this call's result")?)?;

            Ok(())
        })?;

        Ok(())
    }
}
