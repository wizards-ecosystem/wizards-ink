use crate::ast;
use crate::check::infer::names::FirstLabel;
use crate::check::infer::obligations::UnresolvedCall;
use crate::check::infer::{CheckResult, Checker, materialize};
use crate::check::types::Ty;
use crate::check::world::{ReceiverUse, UfcsSelection};
use crate::check::{CallRes, CallTarget};
use crate::compiler_control::materialize::{copy_text, format_text, reserve_next, text_eq};
use wizir::ids::ExprId;
use wizir::ids::{BuiltinId, FnId};
use wizir::span::Span;

use super::probes::{CallInput, CandidateInput, ProbeReceiver, Scope};
use super::{Walk, calls};

struct Named {
    expr: ExprId,
    name: String,
    set: Vec<FnId>,
    args: Vec<ast::Arg>,
    span: Span,
    first: usize,
    scope: Scope,
    expected: Option<Ty>,
}

struct Overload {
    call: CallInput,
    name: String,
    first: Option<usize>,
    scope: Scope,
    expected: Option<Ty>,
}

impl<'input> Walk<'input> {
    pub(super) fn overload(
        &mut self,
        expr: ExprId,
        name: String,
        args: Vec<ast::Arg>,
        span: Span,
        expected: Option<Ty>,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let first = match args.first() {
                Some(arg) if arg.label.is_none() => Some(0),
                _ => match checker.labeled_first(&name, &args)? {
                    FirstLabel::None => None,
                    FirstLabel::One(found) => Some(
                        args.iter()
                            .position(|arg| std::ptr::eq(arg, found))
                            .expect("the selected argument"),
                    ),
                    FirstLabel::Several => {
                        reject_overload_labels(checker, &name, span)?;
                        walk.abandon_call(args)?;
                        return Ok(());
                    }
                },
            };
            let scope = walk.transaction(checker, true)?;
            let first_expr = first.map(|index| (args[index].value, args[index].by_ref));
            checker.budget.work(1)?;
            checker.budget.nodes(1)?;
            let state = Overload {
                call: CallInput::new(checker.budget, expr, args, span)?,
                name,
                first,
                scope,
                expected,
            };
            if let Some((expr, by_ref)) = first_expr {
                walk.overload_first(state)?;
                if by_ref {
                    walk.place(expr, true)?;
                } else {
                    walk.argument(expr, None, false)?;
                }
            } else {
                reject_overload_without_first(checker, &state.name, span)?;
                walk.commit(checker, scope)?;
                walk.abandon_call(materialize::copy_args(checker.budget, &state.call.args)?)?;
            }
            Ok(())
        })
    }

    pub(super) fn named_overload(
        &mut self,
        expr: ExprId,
        name: String,
        set: Vec<FnId>,
        args: Vec<ast::Arg>,
        span: Span,
        expected: Option<Ty>,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let first = if args.first().is_some_and(|arg| arg.label.is_none()) {
                Some(0)
            } else {
                let mut first = None;
                for (index, arg) in args.iter().enumerate() {
                    checker.budget.work(1)?;
                    let Some(label) = &arg.label else { continue };
                    let mut fits = false;
                    for id in &set {
                        checker.budget.work(1)?;
                        if let Some(name) = checker
                            .world
                            .fn_info(*id)
                            .params
                            .first()
                            .and_then(|param| param.label.as_deref())
                            && text_eq(checker.budget, name, &label.text)?
                        {
                            fits = true;
                            break;
                        }
                    }
                    if fits {
                        if first.is_some() {
                            first = None;
                            break;
                        }
                        first = Some(index);
                    }
                }
                first
            };
            let Some(first) = first else {
                reject_named_overload_without_first(checker, &name, span)?;
                walk.abandon_call(args)?;
                return Ok(());
            };
            let value = args[first].value;
            let by_ref = args[first].by_ref;
            let scope = walk.transaction(checker, true)?;
            checker.budget.work(1)?;
            checker.budget.nodes(1)?;
            walk.named_first(Named {
                expr,
                name,
                set,
                args,
                span,
                first,
                scope,
                expected,
            })?;
            if by_ref {
                walk.place(value, true)?;
            } else {
                walk.argument(value, None, false)?;
            }
            Ok(())
        })
    }

    pub(super) fn module_builtin_overload(
        &mut self,
        expr: ExprId,
        name: String,
        set: Vec<BuiltinId>,
        args: Vec<ast::Arg>,
        span: Span,
        expected: Option<Ty>,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let Some((value, by_ref)) = args
                .first()
                .filter(|arg| arg.label.is_none())
                .map(|arg| (arg.value, arg.by_ref))
            else {
                reject_named_overload_without_first(checker, &name, span)?;
                walk.abandon_call(args)?;
                return Ok(());
            };
            let scope = walk.transaction(checker, true)?;
            checker.budget.work(1)?;
            checker.budget.nodes(1)?;
            let state = Overload {
                call: CallInput::new(checker.budget, expr, args, span)?,
                name,
                first: Some(0),
                scope,
                expected,
            };
            walk.module_builtin_first(state, set)?;
            if by_ref {
                walk.place(value, true)?;
            } else {
                walk.argument(value, None, false)?;
            }
            Ok(())
        })
    }

    fn module_builtin_first(&mut self, state: Overload, set: Vec<BuiltinId>) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let first_ty = walk.take()?;
            if matches!(checker.shallow(&first_ty)?, Ty::Error) {
                return walk.overload_error_arguments(&state, None);
            }
            let unresolved = !checker.is_resolved(&first_ty)?;
            let known = checker.known(&first_ty)?;
            let found = checker
                .world
                .builtin_candidates_in(
                    checker.budget,
                    checker.module_id,
                    &set,
                    &known,
                    &checker.param_bounds,
                )?
                .for_checking();
            let selected = found.selection();
            found.retire_in(checker.budget)?;
            walk.overload_selected(checker, state, &first_ty, unresolved, selected)
        })
    }

    fn overload_first(&mut self, state: Overload) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let first_ty = walk.take()?;
            if matches!(checker.shallow(&first_ty)?, Ty::Error) {
                walk.overload_error_arguments(&state, None)?;
                return Ok(());
            }
            let unresolved = !checker.is_resolved(&first_ty)?;
            let known = checker.known(&first_ty)?;
            if let Ty::Param(param) = &known {
                let found = checker.requirement_candidates(&state.name, *param, ReceiverUse::Any)?;
                if let [target] = found.as_slice() {
                    let target = *target;
                    walk.rollback(checker, state.scope)?;
                    walk.function_call(
                        state.call.expr,
                        target,
                        materialize::copy_args(checker.budget, &state.call.args)?,
                        None,
                        state.call.span,
                        state.expected,
                    )?;
                    return Ok(());
                }
                if !found.is_empty() {
                    checker.error(
                        "ambiguous-call",
                        state.call.span,
                        format_args!(
                            "`{}` is required by more than one interface bound on this type parameter",
                            state.name
                        ),
                    )?;
                    walk.overload_error_arguments(&state, None)?;
                    return Ok(());
                }
            }
            checker.budget.work(2)?;
            checker.budget.nodes(2)?;
            let probe = CandidateInput {
                call: state.call.copy_in(checker.budget)?,
                receiver: ProbeReceiver::Direct,
            };
            let name =
                copy_text(checker.budget, &state.name)?;
            let found = checker
                .world
                .direct_receiver_candidates_in(checker.budget, checker.module_id, &state.name, &known, &checker.param_bounds)?
                .for_checking();
            let budget = checker.budget;
            found.use_in(budget, |found| {
                walk.direct_fallback(
                    checker,
                    probe,
                    &name,
                    &known,
                    found,
                    move |checker, walk, selected| {
                        walk.overload_selected(checker, state, &first_ty, unresolved, selected)
                    },
                )
            })?;
            Ok(())
        })
    }

    fn named_first(&mut self, state: Named) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let first_ty = walk.take()?;
            let Named {
                expr,
                name,
                set,
                args,
                span,
                first,
                scope,
                expected,
            } = state;
            if matches!(checker.shallow(&first_ty)?, Ty::Error) {
                walk.commit(checker, scope)?;
                walk.result(materialize::error_type(checker.budget)?)?;
                walk.ignored_arguments(calls::without_arg(checker.budget, args, first)?)?;
                return Ok(());
            }
            if let Some(never) = checker.unreached_call(
                args[first].value,
                &first_ty,
                UnresolvedCall::Function(&name),
                span,
            )? {
                walk.commit(checker, scope)?;
                walk.result(never)?;
                walk.unreached_arguments(calls::without_arg(checker.budget, args, first)?)?;
                return Ok(());
            }
            if !checker.is_resolved(&first_ty)? {
                walk.commit(checker, scope)?;
                let message = checker.unresolved_call(UnresolvedCall::Function(&name))?;
                checker.error("cannot-infer", span, message)?;
                walk.result(materialize::error_type(checker.budget)?)?;
                walk.ignored_arguments(calls::without_arg(checker.budget, args, first)?)?;
                return Ok(());
            }
            let known = checker.known(&first_ty)?;
            let label_fits = checker.candidates_taking_label(set, args[first].label.as_ref())?;
            let found = checker
                .world
                .function_candidates_in(
                    checker.budget,
                    checker.module_id,
                    &label_fits,
                    &known,
                    &checker.param_bounds,
                )?
                .for_checking();
            let result = (|| {
                match found.functions() {
                    [id] => {
                        walk.rollback(checker, scope)?;
                        walk.function_call(expr, CallTarget::Fn(*id), args, None, span, expected)?;
                    }
                    [] => {
                        walk.commit(checker, scope)?;
                        reject_named_overload(checker, &first_ty, &name, span)?;
                        walk.result(materialize::error_type(checker.budget)?)?;
                        walk.ignored_arguments(calls::without_arg(checker.budget, args, first)?)?;
                    }
                    _ => {
                        walk.commit(checker, scope)?;
                        checker.error(
                            "ambiguous-call",
                            span,
                            format_args!("`{name}` matches more than one function in that module"),
                        )?;
                        walk.result(materialize::error_type(checker.budget)?)?;
                        walk.ignored_arguments(calls::without_arg(checker.budget, args, first)?)?;
                    }
                }
                Ok(())
            })();
            found.finish_in(checker.budget, result)?;
            Ok(())
        })
    }

    /// With `unreached`, the call is never reached and that is its type.
    fn overload_error_arguments(
        &mut self,
        state: &Overload,
        unreached: Option<Ty>,
    ) -> CheckResult<()> {
        let never = unreached.is_some();
        let scope = state.scope;
        let done = state.first.map(|index| state.call.args[index].value);
        let mut args = Vec::new();
        let mut capacity = 0;
        for arg in &*state.call.args {
            self.budget.work(1)?;
            if Some(arg.value) != done {
                reserve_next(self.budget, &mut args, &mut capacity)?;
                args.push(materialize::copy_arg(self.budget, arg)?);
            }
        }
        self.next(move |checker, walk| {
            walk.commit(checker, scope)?;
            let result = match unreached {
                Some(ty) => ty,
                None => materialize::error_type(checker.budget)?,
            };
            walk.result(result)
        })?;
        if never {
            self.unreached_arguments(args)?;
        } else {
            self.ignored_arguments(args)?;
        }
        Ok(())
    }

    fn overload_selected(
        &mut self,
        checker: &mut Checker<'input>,
        state: Overload,
        first_ty: &Ty,
        unresolved: bool,
        selected: UfcsSelection,
    ) -> CheckResult<()> {
        let expr = state.call.expr;
        let span = state.call.span;
        if let UfcsSelection::Function(id) = selected {
            self.rollback(checker, state.scope)?;
            self.function_call(
                expr,
                CallTarget::Fn(id),
                materialize::copy_args(checker.budget, &state.call.args)?,
                None,
                span,
                state.expected,
            )?;
            return Ok(());
        }
        let selecting = state.first.map(|index| state.call.args[index].value);
        if matches!(
            selected,
            UfcsSelection::MultipleFunctions | UfcsSelection::MultipleBuiltins
        ) && let Some(selecting) = selecting
            && let Some(never) = checker.unreached_call(
                selecting,
                first_ty,
                UnresolvedCall::Function(&state.name),
                span,
            )?
        {
            self.overload_error_arguments(&state, Some(never))?;
            return Ok(());
        }
        if selected == UfcsSelection::MultipleFunctions {
            self.ambiguous_functions(checker, &state, first_ty, unresolved)?;
            return Ok(());
        }
        match selected {
            UfcsSelection::None => {
                let shown = checker.show(first_ty)?;
                shown.retire_in(checker.budget, |shown| {
                    checker.error(
                        "no-overload",
                        span,
                        format_args!("`{}` does not accept {shown}", state.name),
                    )
                })?;
                self.overload_error_arguments(&state, None)?;
            }
            UfcsSelection::Builtin(id) => {
                self.overload_builtin(checker, state, id, first_ty)?;
            }
            UfcsSelection::MultipleBuiltins => {
                if unresolved {
                    let message = checker.unresolved_call(UnresolvedCall::Function(&state.name))?;
                    checker.error("cannot-infer", span, message)?;
                } else {
                    checker.error(
                        "ambiguous-call",
                        span,
                        format_args!(
                            "`{}` is ambiguous here: qualify or annotate the argument",
                            state.name
                        ),
                    )?;
                }
                self.overload_error_arguments(&state, None)?;
            }
            UfcsSelection::Function(_) | UfcsSelection::MultipleFunctions => {
                unreachable!("function candidates return before builtin selection")
            }
        }
        Ok(())
    }

    fn ambiguous_functions(
        &mut self,
        checker: &mut Checker<'input>,
        state: &Overload,
        first_ty: &Ty,
        unresolved: bool,
    ) -> CheckResult<()> {
        let span = state.call.span;
        let shown = checker.show(first_ty)?;
        shown.retire_in(checker.budget, |shown| {
            if unresolved {
                let message = checker.unresolved_call(UnresolvedCall::Function(&state.name))?;
                checker.error("cannot-infer", span, message)
            } else {
                checker.error(
                    "ambiguous-call",
                    span,
                    format_args!(
                        "`{}` is several functions here, and more than one takes {} first",
                        state.name, shown
                    ),
                )
            }
        })?;
        self.overload_error_arguments(state, None)
    }

    fn overload_builtin(
        &mut self,
        checker: &mut Checker<'input>,
        state: Overload,
        id: BuiltinId,
        first_ty: &Ty,
    ) -> CheckResult<()> {
        let scope = state.scope;
        self.next(move |checker, walk| {
            walk.commit(checker, scope)?;
            Ok(())
        })?;
        self.builtin_after_first(
            checker,
            state.call,
            &state.name,
            id,
            first_ty,
            state.expected.as_ref(),
        )
    }

    fn builtin_after_first(
        &mut self,
        checker: &mut Checker<'input>,
        call: CallInput,
        name: &str,
        id: BuiltinId,
        first_ty: &Ty,
        expected: Option<&Ty>,
    ) -> CheckResult<()> {
        let signature = checker.world.builtin(id);
        let bounds = checker.builtin_bounds(id)?;
        let generic_args = checker.instantiate_for_call(
            call.expr,
            &bounds,
            &signature.written.name,
            None,
            call.span,
        )?;
        let params =
            materialize::instantiate_tys(checker.budget, &signature.params, &generic_args)?;
        let return_type = checker.instantiate_ty(&signature.return_type, &generic_args)?;
        let hints = checker.literal_var_hints(&return_type, expected)?;
        if signature.written.first_inout {
            if let Some(arg) = call.args.first()
                && !arg.by_ref
            {
                checker.error(
                    "inout-needs-ref",
                    checker.ast.expr(arg.value).span,
                    "this parameter is inout: pass it as `&name`",
                )?;
            }
        } else if call.args.first().is_some_and(|arg| arg.by_ref) {
            checker.error(
                "ref-not-inout",
                checker.ast.expr(call.args[0].value).span,
                "`&` is only for inout parameters",
            )?;
        }
        if let Some(param) = params.first() {
            checker.unify_at(first_ty, param, call.span, "the first argument")?;
        }
        if call.args.len() != params.len() {
            checker.error_with("arity", call.span, |budget| {
                budget.work(2)?;
                format_text(
                    budget,
                    format_args!(
                        "`{name}` takes {} argument{}, found {}",
                        params.len(),
                        if params.len() == 1 { "" } else { "s" },
                        call.args.len()
                    ),
                )
            })?;
        }
        let sources = calls::given_args(checker.budget, call.args.len().min(params.len()).max(1))?;
        let args = call.copy_in(checker.budget)?.args;
        self.next(move |checker, walk| {
            checker.check_exclusivity(&call.args, None, call.span)?;
            if checker.world.builtin(id).written.first_inout
                && let Some(arg) = call.args.first().filter(|arg| arg.by_ref)
            {
                let ty = checker.place_type_only(arg.value)?;
                checker.push_inout_type(call.expr, 0, ty)?;
            }
            checker.insert_call_resolution(
                call.expr,
                CallRes {
                    inout_sources: checker.empty_inout_sources()?,
                    target: CallTarget::Builtin(id),
                    args: sources,
                },
            )?;
            walk.result(return_type)
        })?;
        for arg in args.iter().skip(params.len().max(1)).rev() {
            self.discard()?;
            self.argument(arg.value, None, false)?;
        }
        for (arg, param) in args.iter().zip(params).skip(1).rev() {
            checker.literal_from_hints(&hints, &param, arg.value)?;
            let arg = materialize::copy_arg(checker.budget, arg)?;
            self.next(move |checker, walk| {
                if arg.label.is_some() {
                    checker.error(
                        "unknown-label",
                        checker.ast.expr(arg.value).span,
                        "built-in functions take positional arguments",
                    )?;
                }
                walk.discard()?;
                walk.argument(arg.value, Some(param), false)
            })?;
        }
        Ok(())
    }
}

impl Checker<'_> {
    fn candidates_taking_label(
        &mut self,
        set: Vec<FnId>,
        first_label: Option<&ast::Name>,
    ) -> CheckResult<Vec<FnId>> {
        let mut label_fits = Vec::new();
        let mut capacity = 0;
        for id in set {
            self.budget.work(1)?;
            let fits = if let Some(label) = first_label {
                if let Some(name) = self
                    .world
                    .fn_info(id)
                    .params
                    .first()
                    .and_then(|param| param.label.as_deref())
                {
                    text_eq(self.budget, name, &label.text)?
                } else {
                    false
                }
            } else {
                true
            };
            if fits {
                reserve_next(self.budget, &mut label_fits, &mut capacity)?;
                label_fits.push(id);
            }
        }

        Ok(label_fits)
    }
}

fn reject_overload_labels(checker: &mut Checker<'_>, name: &str, span: Span) -> CheckResult<()> {
    checker.error(
        "ambiguous-call",
        span,
        format_args!(
            "`{name}` is several functions, and these labels name more than one of them first"
        ),
    )
}

fn reject_overload_without_first(
    checker: &mut Checker<'_>,
    name: &str,
    span: Span,
) -> CheckResult<()> {
    checker.error(
        "ambiguous-name",
        span,
        format_args!(
            "`{name}` is several functions, and which one this is depends on its first argument"
        ),
    )
}

fn reject_named_overload_without_first(
    checker: &mut Checker<'_>,
    name: &str,
    span: Span,
) -> CheckResult<()> {
    checker.error(
        "ambiguous-call",
        span,
        format_args!(
            "`{name}` is several functions here, and they are told apart by their first argument"
        ),
    )
}

fn reject_named_overload(
    checker: &mut Checker<'_>,
    first_ty: &Ty,
    name: &str,
    span: Span,
) -> CheckResult<()> {
    let shown = checker.show(first_ty)?;
    shown.retire_in(checker.budget, |shown| {
        checker.error(
            "no-overload",
            span,
            format_args!("no `{name}` in that module takes {shown} first"),
        )
    })
}
