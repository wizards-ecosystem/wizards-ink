use crate::ast;
use crate::check::infer::obligations::{CallParam, widenable};
use crate::check::infer::primitives::ordinal_in;
use crate::check::infer::probes::ProbeOutcome;
use crate::check::infer::{CallReceiver, CheckResult, Checker, MethodReceiver, materialize};
use crate::check::transaction::retire;
use crate::check::types::{InterfaceId, Ty};
use crate::check::world::UfcsCandidates;
use crate::check::{ArgSource, CallRes, CallTarget};
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    RetirementPermit, append_format, append_text, copy_text, format_text, reserve_next,
    reserve_vec, text_eq,
};
use wizir::builtin::Builtin;
use wizir::ids::ExprId;
use wizir::ids::{BuiltinId, FnId};
use wizir::span::Span;

use super::Walk;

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
    return_type: Ty,
    generic_args: Vec<Ty>,
    /// Open variables the call's expected type gives a numeric domain.
    hints: Vec<(u32, Ty)>,
    filled: Vec<Option<ArgSource>>,
    seen_label: bool,
    next: usize,
}

struct CallSignature {
    params: Vec<ParamView>,
    return_type: Ty,
    generic_args: Vec<Ty>,
}

struct ContextualReceiver {
    expr: ExprId,
    expected: Ty,
    inout: bool,
    nonescaping: bool,
}

impl Walk<'_> {
    pub(super) fn method_ufcs(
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
        })
    }

    pub(in crate::check::infer) fn function_call(
        &mut self,
        expr: ExprId,
        target: CallTarget,
        args: Vec<ast::Arg>,
        receiver: Option<CallReceiver>,
        span: Span,
        expected: Option<Ty>,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let CallSignature {
                params,
                return_type,
                generic_args,
            } = match target {
                CallTarget::Fn(id) => checker.fn_signature(id, expr, span)?,
                CallTarget::Builtin(id) => checker.builtin_signature(id, expr, span)?,
                CallTarget::Requirement {
                    interface,
                    requirement,
                    bound,
                } => checker.requirement_signature(interface, requirement, bound, expr, span)?,
                _ => unreachable!("check_fn_call handles fns, builtins and requirements"),
            };

            let hints = checker.literal_var_hints(&return_type, expected.as_ref())?;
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
                return_type,
                generic_args,
                hints,
                filled,
                seen_label: false,
                next: 0,
            };
            let context = checker.bind_receiver(&mut state)?;
            walk.function_arguments(state)?;
            if let Some(context) = context {
                walk.contextual_receiver(context)?;
            }
            Ok(())
        })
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
                    let selected = positional_parameter(checker, &state, index, offset, span)?;
                    mark_extra = selected.is_none();
                    selected
                }
                Some(label) => {
                    state.seen_label = true;
                    labeled_parameter(checker, &state.params, label)?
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
                if param.inout && !arg.by_ref {
                    checker.error(
                        "inout-needs-ref",
                        span,
                        "this parameter is inout: pass it as `&name` so the mutation is visible",
                    )?;
                }
                if !param.inout && arg.by_ref {
                    checker.error("ref-not-inout", span, "`&` is only for inout parameters")?;
                }
                let expected = checker.copy_ty(&param.ty)?;
                if !arg.by_ref {
                    checker.literal_from_hints(&state.hints, &expected, value)?;
                }
                let nonescaping = param.nonescaping;
                let by_ref = arg.by_ref;
                state.filled[parameter] = Some(ArgSource::Given(index as u32));
                walk.function_arguments(state)?;
                if by_ref {
                    walk.next(move |checker, walk| {
                        let ty = walk.take()?;
                        checker.unify_at(&ty, &expected, span, "this inout argument")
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
        })
    }

    fn contextual_receiver(&mut self, context: ContextualReceiver) -> CheckResult<()> {
        let ContextualReceiver {
            expr,
            expected,
            inout,
            nonescaping,
        } = context;
        if inout {
            self.next(move |checker, walk| {
                let ty = walk.take()?;
                checker.unify_at(&ty, &expected, checker.ast.expr(expr).span, "the receiver")
            })?;
            self.place(expr, true)?;
        } else {
            self.discard()?;
            self.argument(expr, Some(expected), nonescaping)?;
        }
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
                return_type,
                generic_args,
                filled,
                ..
            } = state;
            let sources = checker.argument_sources(&params, &filled, span)?;

            // Only an `inout` receiver is storage the call takes.
            let held_receiver = receiver
                .as_ref()
                .filter(|_| params.first().is_some_and(|param| param.inout))
                .map(|receiver| match receiver {
                    CallReceiver::Known(expr, _) | CallReceiver::Contextual(expr) => *expr,
                });
            checker.check_exclusivity(&args, held_receiver, span)?;
            checker.push_inout_types(expr, &params, &sources, &args, held_receiver)?;
            checker.insert_call_resolution(
                expr,
                CallRes {
                    inout_sources: checker.empty_inout_sources()?,
                    target,
                    args: sources,
                },
            )?;
            // The entry stays empty until the call's types are final.
            if let CallTarget::Fn(id) = target
                && !checker.world.fn_info(id).witnesses.is_empty()
            {
                checker.insert_dictionaries(expr, Vec::new())?;
            }
            checker.push_call_type_args(expr, generic_args)?;
            // A call result can outgrow its parts by more than a constant ([ADR-0121]).
            walk.result(checker.bounded_type(return_type, span, "this call's result")?)
        })
    }
}

impl Checker<'_> {
    fn argument_sources(
        &mut self,
        params: &[ParamView],
        filled: &[Option<ArgSource>],
        span: Span,
    ) -> CheckResult<Vec<ArgSource>> {
        let mut sources = Vec::new();
        reserve_vec(self.budget, &mut sources, &mut 0, params.len())?;
        for (index, (param, slot)) in params.iter().zip(filled).enumerate() {
            self.budget.work(1)?;
            match slot {
                Some(source) => sources.push(*source),
                None => {
                    if let Some(default) = param.default {
                        sources.push(ArgSource::Default(default));
                    } else {
                        self.missing_argument(param, index, span)?;
                        sources.push(ArgSource::Given(u32::MAX));
                    }
                }
            }
        }

        Ok(sources)
    }

    fn missing_argument(&mut self, param: &ParamView, index: usize, span: Span) -> CheckResult<()> {
        if let Some(name) = &param.name {
            return self.error(
                "missing-arg",
                span,
                format_args!("missing argument `{name}`"),
            );
        }
        let ordinal = ordinal_in(self.budget, index + 1)?;
        let shown = self.show(&param.ty)?;
        shown.retire_in(self.budget, |shown| {
            self.error(
                "missing-arg",
                span,
                format_args!("missing the {ordinal} argument, which is {shown}"),
            )
        })?;
        self.budget.work(1)?;
        drop(ordinal);
        Ok(())
    }

    fn push_inout_types(
        &mut self,
        expr: ExprId,
        params: &[ParamView],
        sources: &[ArgSource],
        args: &[ast::Arg],
        held_receiver: Option<ExprId>,
    ) -> CheckResult<()> {
        for (index, (param, source)) in params.iter().zip(sources).enumerate() {
            self.budget.work(1)?;
            if !param.inout {
                continue;
            }
            let place = match source {
                ArgSource::Given(index) => args
                    .get(*index as usize)
                    .filter(|arg| arg.by_ref)
                    .map(|arg| arg.value),
                ArgSource::Receiver => held_receiver,
                ArgSource::Default(_) => None,
            };
            if let Some(place) = place {
                let ty = self.place_type_only(place)?;
                self.push_inout_type(expr, index as u32, ty)?;
            }
        }
        Ok(())
    }
    fn fn_signature(&mut self, id: FnId, expr: ExprId, span: Span) -> CheckResult<CallSignature> {
        let info = self.world.fn_info(id);
        // A domain's constructor is reached only through its public type's name.
        let constructor = self
            .world
            .domains
            .is_some_and(|domains| domains.constructs(id));
        if info.module != self.module_id && !info.public && !constructor {
            self.error(
                "private-item",
                span,
                format_args!("`{}` is private to its module: mark it `pub`", info.name),
            )?;
        }
        let generic_args = self.instantiate_for_call(
            expr,
            &info.bounds,
            &info.name,
            widenable(self.world, info),
            span,
        )?;
        for witness in &info.witnesses {
            self.budget.work(1)?;
            let subject = self.copy_ty(&generic_args[witness.param as usize])?;
            let args = materialize::instantiate_tys(self.budget, &witness.args, &generic_args)?;
            let why = format_text(self.budget, format_args!("`{}` needs it", info.name))?;
            let result = self.push_interface_obligation(
                subject,
                args,
                witness.interface,
                CallParam {
                    span,
                    param: witness.param,
                },
                &why,
            );
            crate::check::transaction::retire::finish(self.budget, why, result)?;
        }
        let params = materialize::sequence(self.budget, &info.params, |param| {
            self.budget.nodes(1)?;
            Ok(ParamView {
                name: param
                    .label
                    .as_ref()
                    .map(|name| copy_text(self.budget, name))
                    .transpose()?,
                inout: param.inout,
                ty: self.instantiate_ty(&param.ty, &generic_args)?,
                default: param.default,
                nonescaping: param.nonescaping,
            })
        })?;
        let return_type = self.instantiate_ty(&info.return_type, &generic_args)?;

        Ok(CallSignature {
            params,
            return_type,
            generic_args,
        })
    }

    /// The targeted error for a builtin's use at a level that no longer offers it, or for a boundary primitive written by hand.
    pub(in crate::check::infer) fn refuse_builtin_use(
        &mut self,
        id: BuiltinId,
        expr: ExprId,
        span: Span,
    ) -> CheckResult<()> {
        let level = self.ast.level;
        if self.world.builtin(id).written.kind == Builtin::StrByteCount
            && level.switches().byte_count_is_targeted
            && !self.derived_body
        {
            self.error(
                "byte-count-at-level",
                span,
                format_args!(
                    "at language level `{level}`, a string has no `byte_count()`: write `len()` to count its characters or `encode_utf8().len()` to count its UTF-8 bytes"
                ),
            )?;
        }
        let written = &self.world.builtin(id).written;
        if written.wrapper_only && !self.ast.is_wrapper_expr(expr) {
            let (code, declaration) = match written.kind {
                Builtin::NativeCall | Builtin::NativeTwin => ("native-primitive", "binding"),
                _ => ("component-primitive", "component"),
            };
            self.error(
                code,
                span,
                format_args!(
                    "`{}` is what the wrappers of a `{declaration}` declaration call, and nothing written by hand may",
                    written.name
                ),
            )?;
        }
        Ok(())
    }

    fn builtin_signature(
        &mut self,
        id: BuiltinId,
        expr: ExprId,
        span: Span,
    ) -> CheckResult<CallSignature> {
        self.refuse_builtin_use(id, expr, span)?;
        let signature = self.world.builtin(id);
        let bounds = self.builtin_bounds(id)?;
        let generic_args =
            self.instantiate_for_call(expr, &bounds, &signature.written.name, None, span)?;
        match signature.written.kind {
            Builtin::MapNew => {
                self.push_map_key_obligation(self.copy_ty(&generic_args[0])?, span)?;
            }
            Builtin::SetNew => {
                self.push_set_element_obligation(self.copy_ty(&generic_args[0])?, span)?;
            }
            _ => {}
        }
        let mut params = Vec::new();
        reserve_vec(self.budget, &mut params, &mut 0, signature.params.len())?;
        for (index, ty) in signature.params.iter().enumerate() {
            self.budget.work(1)?;
            self.budget.nodes(1)?;
            params.push(ParamView {
                name: None,
                inout: index == 0 && signature.written.first_inout,
                ty: self.instantiate_ty(ty, &generic_args)?,
                default: None,
                // No builtin takes a closure.
                nonescaping: false,
            });
        }
        let return_type = self.instantiate_ty(&signature.return_type, &generic_args)?;

        Ok(CallSignature {
            params,
            return_type,
            generic_args,
        })
    }

    fn requirement_signature(
        &mut self,
        interface: InterfaceId,
        requirement: u32,
        bound: u32,
        expr: ExprId,
        span: Span,
    ) -> CheckResult<CallSignature> {
        let info = &self.world.interface_info(interface).requirements[requirement as usize];
        let generic_args = self.instantiate_for_call(expr, &[], &info.name, None, span)?;
        let substitution = self.requirement_substitution(bound)?;
        let built = (|| {
            let views = materialize::sequence(self.budget, &info.params, |param| {
                self.budget.nodes(1)?;
                Ok(ParamView {
                    name: param
                        .label
                        .as_ref()
                        .map(|name| copy_text(self.budget, name))
                        .transpose()?,
                    inout: param.inout,
                    ty: self.instantiate_ty(&param.ty, &substitution)?,
                    default: None,
                    nonescaping: param.nonescaping,
                })
            })?;
            let return_type = self.instantiate_ty(&info.return_type, &substitution)?;
            Ok((views, return_type))
        })();
        let (params, return_type) = match built {
            Ok(built) => built,
            Err(error) => {
                return Err(crate::check::transaction::retire::reject_owner(
                    self.budget,
                    substitution,
                    error,
                ));
            }
        };
        crate::check::transaction::retire::finish(self.budget, substitution, Ok(()))?;

        Ok(CallSignature {
            params,
            return_type,
            generic_args,
        })
    }

    fn bind_receiver(
        &mut self,
        state: &mut FunctionCall,
    ) -> CheckResult<Option<ContextualReceiver>> {
        let span = state.span;
        let mut context = None;
        if let Some(receiver) = &state.receiver {
            if state.params.is_empty() {
                self.error("arity", span, "this function takes no arguments")?;
            } else {
                let param = &state.params[0];
                match receiver {
                    CallReceiver::Known(expr, ty) => {
                        self.unify_at(ty, &param.ty, self.ast.expr(*expr).span, "the receiver")?;
                    }
                    CallReceiver::Contextual(expr) => {
                        context = Some(ContextualReceiver {
                            expr: *expr,
                            expected: self.copy_ty(&param.ty)?,
                            inout: param.inout,
                            nonescaping: param.nonescaping,
                        });
                    }
                }
                state.filled[0] = Some(ArgSource::Receiver);
            }
        }

        Ok(context)
    }
}

pub(in crate::check::infer) fn without_arg(
    budget: &dyn Budget,
    values: Vec<ast::Arg>,
    excluded: usize,
) -> CheckResult<Vec<ast::Arg>> {
    let mut kept = Vec::new();
    let count = values.len() - usize::from(excluded < values.len());
    reserve_vec(budget, &mut kept, &mut 0, count)?;
    for (index, value) in values.into_iter().enumerate() {
        budget.work(1)?;
        if index != excluded {
            kept.push(value);
        }
    }
    Ok(kept)
}

pub(in crate::check::infer) fn given_args(
    budget: &dyn Budget,
    count: usize,
) -> CheckResult<Vec<ArgSource>> {
    let mut sources = Vec::new();
    reserve_vec(budget, &mut sources, &mut 0, count)?;
    for index in 0..count {
        budget.work(1)?;
        let index = u32::try_from(index).map_err(|_| budget.overflow_error())?;
        sources.push(ArgSource::Given(index));
    }
    Ok(sources)
}

pub(in crate::check::infer) fn call_targets(
    budget: &dyn Budget,
    found: UfcsCandidates,
) -> CheckResult<Vec<CallTarget>> {
    let result = (|| {
        let count = found
            .functions()
            .len()
            .checked_add(found.builtins().len())
            .ok_or_else(|| budget.overflow_error())?;
        budget.nodes(1)?;
        let mut targets = RetirementPermit::new(budget, 1)?.create(Vec::new);
        reserve_vec(budget, targets.as_mut(), &mut 0, count)?;
        for id in found.functions() {
            budget.work(1)?;
            budget.nodes(1)?;
            let target = RetirementPermit::new(budget, 1)?.create(|| CallTarget::Fn(*id));
            targets.as_mut().push(target.into_inner());
        }
        for id in found.builtins() {
            budget.work(1)?;
            budget.nodes(1)?;
            let target = RetirementPermit::new(budget, 1)?.create(|| CallTarget::Builtin(*id));
            targets.as_mut().push(target.into_inner());
        }
        Ok(targets)
    })();
    match result {
        Ok(targets) => {
            found.finish_in(budget, Ok(()))?;
            Ok(targets.into_inner())
        }
        Err(error) => Err(retire::reject_owner(budget, found, error)),
    }
}

pub(in crate::check::infer) fn possible_targets(
    budget: &dyn Budget,
    probes: &[(CallTarget, ProbeOutcome)],
) -> CheckResult<Vec<CallTarget>> {
    let mut targets = Vec::new();
    let mut capacity = 0;
    for (target, probe) in probes {
        budget.work(1)?;
        if probe.is_possible() {
            reserve_next(budget, &mut targets, &mut capacity)?;
            budget.work(1)?;
            targets.push(*target);
        }
    }
    Ok(targets)
}

pub(in crate::check::infer) fn used_bindings<'probes>(
    budget: &dyn Budget,
    probes: impl IntoIterator<Item = &'probes ProbeOutcome>,
    only_possible: bool,
) -> CheckResult<Vec<(usize, usize)>> {
    let mut pairs = Vec::new();
    let mut capacity = 0;
    for probe in probes {
        budget.work(1)?;
        if only_possible && !probe.is_possible() {
            continue;
        }
        let required = pairs
            .len()
            .checked_add(probe.used.len())
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut pairs, &mut capacity, required)?;
        for binding in &probe.used {
            budget.work(1)?;
            pairs.push(*binding);
        }
    }
    let count = u64::try_from(pairs.len()).map_err(|_| budget.overflow_error())?;
    budget.work(
        count
            .checked_mul(2)
            .ok_or_else(|| budget.overflow_error())?,
    )?;
    budget.sort(
        count,
        count
            .checked_mul(16)
            .ok_or_else(|| budget.overflow_error())?,
    )?;
    pairs.sort_unstable();
    let mut retained = 0;
    for index in 0..pairs.len() {
        budget.work(1)?;
        let value = pairs[index];
        let duplicate = if retained == 0 {
            false
        } else {
            budget.work(2)?;
            pairs[retained - 1] == value
        };
        if !duplicate {
            budget.work(1)?;
            pairs[retained] = value;
            retained += 1;
        }
    }
    pairs.truncate(retained);
    budget.poll()?;
    Ok(pairs)
}

fn positional_parameter(
    checker: &mut Checker<'_>,
    state: &FunctionCall,
    index: usize,
    offset: usize,
    span: Span,
) -> CheckResult<Option<usize>> {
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
        return Ok(None);
    }
    Ok(Some(selected))
}

fn labeled_parameter(
    checker: &mut Checker<'_>,
    params: &[ParamView],
    label: &ast::Name,
) -> CheckResult<Option<usize>> {
    let mut selected = None;
    for (index, param) in params.iter().enumerate() {
        checker.budget.work(1)?;
        if let Some(name) = &param.name
            && text_eq(checker.budget, name, &label.text)?
        {
            selected = Some(index);
            break;
        }
    }
    if selected.is_none() {
        let mut message = String::new();
        let mut capacity = 0;
        for param in params {
            checker.budget.work(1)?;
            if let Some(name) = &param.name {
                if message.is_empty() {
                    append_format(
                        checker.budget,
                        &mut message,
                        &mut capacity,
                        format_args!("no parameter named `{}`. Parameters are: ", label.text),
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
    Ok(selected)
}
