use crate::ast::{self, ExprKind};
use crate::check::CallTarget;
use crate::check::infer::bindings::FnField;
use crate::check::infer::obligations::UnresolvedCall;
use crate::check::infer::probes::ProbeOutcome;
use crate::check::infer::{
    CallReceiver, CheckResult, Checker, MethodSyntax, Resolved, materialize,
};
use crate::check::types::Ty;
use crate::check::world::{ReceiverUse, TypeDef, ValueDef};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::copy_text;
use wizir::ids::ExprId;
use wizir::ids::{EnumId, ModuleId};

use super::probes::{CallInput, CandidateInput, ProbeReceiver, Scope};
use super::{Walk, calls};

pub(super) struct MethodInput {
    pub(super) call: CallInput,
    pub(super) base: ExprId,
    pub(super) name: ast::Name,
    pub(super) syntax: MethodSyntax,
    /// The call's expected type, for `Enum.Variant(...)` and `module.f(...)`.
    pub(super) expected: Option<Ty>,
}

impl MethodInput {
    pub(super) fn copy_in(&self, budget: &dyn Budget) -> CheckResult<Self> {
        budget.work(1)?;
        budget.nodes(1)?;
        Ok(Self {
            call: self.call.copy_in(budget)?,
            base: self.base,
            name: materialize::copy_name(budget, &self.name)?,
            syntax: self.syntax,
            expected: materialize::copy_optional_ty(budget, self.expected.as_ref())?,
        })
    }
}

pub(super) struct Method {
    pub(super) input: MethodInput,
    pub(super) map_place: Option<(Ty, bool)>,
    pub(super) scope: Scope,
    pub(super) base_diagnostics: usize,
    pub(super) receiver_ty: Ty,
    pub(super) field_allowed: bool,
    pub(super) candidates: Vec<CallTarget>,
}

impl Method {
    pub(super) fn probe(&self, budget: &dyn Budget, ty: Ty) -> CheckResult<CandidateInput> {
        budget.work(2)?;
        budget.nodes(2)?;
        Ok(CandidateInput {
            call: self.input.call.copy_in(budget)?,
            receiver: ProbeReceiver::Method {
                expr: self.input.base,
                ty,
                optional: self.input.syntax.optional,
            },
        })
    }
}

impl<'input> Walk<'input> {
    pub(super) fn method(&mut self, input: MethodInput) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let base = input.base;
            let name = &input.name;
            let args = &input.call.args;
            let optional = input.syntax.optional;
            let span = input.call.span;
            let update = args.first().is_some_and(|arg| arg.base);
            if let ExprKind::Name(base_name) =
                materialize::copy_expr_kind(checker.budget, &checker.ast.expr(base).kind)?
                && !optional
            {
                match checker.resolve_field_base_name(base, &base_name, &name.text)? {
                    Resolved::Module(module) => {
                        return walk.module_call(checker, &input, module);
                    }
                    Resolved::EnumType(id) => {
                        return walk.enum_call(checker, &input, id);
                    }
                    _ => {}
                }
            }
            if let Some((enumeration, _)) = checker.module_enum_base(base)? {
                return walk.enum_call(checker, &input, enumeration);
            }
            if update {
                let args = materialize::copy_args(checker.budget, args)?;
                return walk.reject_update(checker, args, span);
            }
            if checker.const_mode {
                walk.result(checker.const_call_error(span)?)?;
                return Ok(());
            }

            if optional {
                walk.method_base(checker, input, None)?;
            } else {
                walk.map_place_receiver(base, move |checker, walk, place| {
                    walk.method_base(checker, input, place)
                })?;
            }
            Ok(())
        })
    }

    pub(super) fn method_field(&mut self, call: CallInput, index: u32, ty: Ty) -> CheckResult<()> {
        self.next(move |checker, walk| {
            checker.insert_field_resolution(call.expr, index)?;
            walk.value_call(
                call.expr,
                ty,
                materialize::copy_args(checker.budget, &call.args)?,
                call.span,
            )
        })
    }

    pub(super) fn inout_receiver(&mut self, base: ExprId, expected: Ty) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let receiver = walk.take()?;
            checker.unify_at(
                &receiver,
                &expected,
                checker.ast.expr(base).span,
                "the receiver",
            )?;
            walk.result(receiver)
        })?;
        self.place(base, true)
    }

    #[expect(clippy::too_many_lines, reason = "one arm per kind of module member")]
    fn module_call(
        &mut self,
        checker: &mut Checker<'input>,
        input: &MethodInput,
        module: ModuleId,
    ) -> CheckResult<()> {
        let expr = input.call.expr;
        let name = &input.name;
        let args = &input.call.args;
        let span = input.call.span;
        let update = args.first().is_some_and(|arg| arg.base);
        if let Some(lookups) = checker.lookup_dependencies {
            lookups.value(checker.budget, module, &name.text)?;
        }
        let module_name = copy_text(checker.budget, &checker.world.module(module).name)?;
        checker.budget.work(1)?;
        match checker.world.declared_type(module, &name.text) {
            Some(TypeDef::Struct(id)) => {
                checker.check_type_visibility(TypeDef::Struct(id), &module_name, span)?;
                return self.struct_call(
                    expr,
                    id,
                    materialize::copy_args(checker.budget, args)?,
                    span,
                    materialize::copy_optional_ty(checker.budget, input.expected.as_ref())?,
                );
            }
            Some(TypeDef::Enum(_)) => {
                checker.error(
                    "type-as-value",
                    span,
                    format_args!(
                        "`{module_name}.{0}` is an enum: construct it with \
                         `{module_name}.{0}.Variant(...)`",
                        name.text
                    ),
                )?;
                return self.abandon_call(materialize::copy_args(checker.budget, args)?);
            }
            None => {}
        }
        if update {
            let args = materialize::copy_args(checker.budget, args)?;
            return self.reject_update(checker, args, span);
        }
        if checker.const_mode {
            return self.result(checker.const_call_error(span)?);
        }
        match checker.world.module(module).values.get(&name.text) {
            Some(ValueDef::Fns(set)) if set.len() == 1 => self.function_call(
                expr,
                CallTarget::Fn(set[0]),
                materialize::copy_args(checker.budget, args)?,
                None,
                span,
                materialize::copy_optional_ty(checker.budget, input.expected.as_ref())?,
            ),
            Some(ValueDef::Fns(set)) => self.named_overload(
                expr,
                copy_text(checker.budget, &name.text)?,
                materialize::sequence(checker.budget, set, |id| Ok(*id))?,
                materialize::copy_args(checker.budget, args)?,
                span,
                materialize::copy_optional_ty(checker.budget, input.expected.as_ref())?,
            ),
            Some(ValueDef::Builtins(set)) if set.len() == 1 => self.function_call(
                expr,
                CallTarget::Builtin(set[0]),
                materialize::copy_args(checker.budget, args)?,
                None,
                span,
                materialize::copy_optional_ty(checker.budget, input.expected.as_ref())?,
            ),
            Some(ValueDef::Builtins(set))
                if args.is_empty()
                    && set
                        .iter()
                        .filter(|id| checker.world.builtin(**id).params.is_empty())
                        .count()
                        == 1 =>
            {
                let bare = set
                    .iter()
                    .copied()
                    .find(|id| checker.world.builtin(*id).params.is_empty())
                    .expect("one builtin takes no arguments");
                self.function_call(
                    expr,
                    CallTarget::Builtin(bare),
                    materialize::copy_args(checker.budget, args)?,
                    None,
                    span,
                    materialize::copy_optional_ty(checker.budget, input.expected.as_ref())?,
                )
            }
            Some(ValueDef::Builtins(set)) => self.module_builtin_overload(
                expr,
                copy_text(checker.budget, &name.text)?,
                materialize::sequence(checker.budget, set, |id| Ok(*id))?,
                materialize::copy_args(checker.budget, args)?,
                span,
                materialize::copy_optional_ty(checker.budget, input.expected.as_ref())?,
            ),
            Some(_) => {
                checker.error(
                    "not-callable",
                    span,
                    format_args!("`{module_name}.{}` is not a function", name.text),
                )?;
                self.abandon_call(materialize::copy_args(checker.budget, args)?)
            }
            None => {
                checker.error(
                    "unknown-name",
                    span,
                    format_args!("module `{module_name}` has no `{}`", name.text),
                )?;
                self.abandon_call(materialize::copy_args(checker.budget, args)?)
            }
        }
    }

    fn enum_call(
        &mut self,
        checker: &mut Checker<'input>,
        input: &MethodInput,
        id: EnumId,
    ) -> CheckResult<()> {
        let expr = input.call.expr;
        let name = &input.name;
        let args = &input.call.args;
        let span = input.call.span;

        let info = checker.world.enum_info(id);
        let Some(index) = info.variant(&name.text) else {
            let enum_name = copy_text(checker.budget, &info.name)?;
            checker.error(
                "unknown-variant",
                name.span,
                format_args!("`{enum_name}` has no variant `{}`", name.text),
            )?;
            checker.budget.work(1)?;
            drop(enum_name);
            return self.abandon_call(materialize::copy_args(checker.budget, args)?);
        };
        self.variant_call(
            expr,
            id,
            index,
            materialize::copy_args(checker.budget, args)?,
            span,
            materialize::copy_optional_ty(checker.budget, input.expected.as_ref())?,
        )
    }

    fn method_base(
        &mut self,
        checker: &mut Checker<'input>,
        input: MethodInput,
        map_place: Option<(Ty, bool)>,
    ) -> CheckResult<()> {
        let place_only = map_place.as_ref().is_some_and(|(_, direct)| !direct);
        let contextual = !checker.probes.active() && !input.syntax.optional && map_place.is_none();
        let base_diagnostics = checker.tables.diagnostics.len();
        let scope = self.transaction(checker, contextual)?;
        let base = input.base;
        let base_ty = if place_only {
            Some(checker.copy_ty(&map_place.as_ref().expect("a map place").0)?)
        } else {
            None
        };
        checker.budget.work(1)?;
        checker.budget.nodes(1)?;
        let state = Method {
            input,
            map_place,
            scope,
            base_diagnostics,
            receiver_ty: materialize::error_type(checker.budget)?,
            field_allowed: true,
            candidates: Vec::new(),
        };
        self.method_receiver(state)?;
        if let Some(ty) = base_ty {
            self.result(ty)?;
        } else {
            self.infer(base, None)?;
        }
        Ok(())
    }

    fn method_receiver(&mut self, mut state: Method) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let base_ty = walk.take()?;
            if matches!(checker.shallow(&base_ty)?, Ty::Error) {
                return walk.method_on_error_receiver(checker, state);
            }
            state.receiver_ty = if state.input.syntax.optional {
                let element = checker.fresh()?;
                let option = checker.option_of(checker.copy_ty(&element)?)?;
                checker.unify_at(
                    &base_ty,
                    &option,
                    checker.ast.expr(state.input.base).span,
                    "`?.` needs an Option, and this",
                )?;
                element
            } else {
                base_ty
            };
            let receiver = checker.shallow(&state.receiver_ty)?;
            if matches!(receiver, Ty::Error | Ty::Never) {
                walk.commit(checker, state.scope)?;
                walk.result(if matches!(receiver, Ty::Never) {
                    materialize::never_type(checker.budget)?
                } else {
                    materialize::error_type(checker.budget)?
                })?;
                walk.ignored_arguments(materialize::copy_args(
                    checker.budget,
                    &state.input.call.args,
                )?)?;
                return Ok(());
            }
            walk.method_candidates(checker, state)
        })
    }

    fn method_on_error_receiver(
        &mut self,
        checker: &mut Checker<'input>,
        state: Method,
    ) -> CheckResult<()> {
        if !self.transaction_open(state.scope) {
            self.result(materialize::error_type(checker.budget)?)?;
            return self.ignored_arguments(materialize::copy_args(
                checker.budget,
                &state.input.call.args,
            )?);
        }
        self.rollback(checker, state.scope)?;
        let input = state.input;
        self.contextual_method(
            input.copy_in(checker.budget)?,
            move |checker, walk, selected| {
                if let Some(target) = selected {
                    walk.function_call(
                        input.call.expr,
                        target,
                        materialize::copy_args(checker.budget, &input.call.args)?,
                        Some(CallReceiver::Contextual(input.base)),
                        input.call.span,
                        input.expected,
                    )?;
                } else {
                    walk.result(materialize::error_type(checker.budget)?)?;
                    walk.ignored_arguments(materialize::copy_args(
                        checker.budget,
                        &input.call.args,
                    )?)?;
                    walk.discard()?;
                    walk.infer(input.base, None)?;
                }
                Ok(())
            },
        )
    }

    fn method_candidates(
        &mut self,
        checker: &mut Checker<'input>,
        mut state: Method,
    ) -> CheckResult<()> {
        if let Some((place_ty, direct)) = state
            .map_place
            .as_ref()
            .map(|(ty, direct)| Ok::<_, CompilerError>((checker.copy_ty(ty)?, *direct)))
            .transpose()?
        {
            if direct {
                let read = checker.dot_candidates_for_use(
                    &state.input.name.text,
                    &state.receiver_ty,
                    ReceiverUse::Read,
                )?;
                let place = checker.dot_candidates_for_use(
                    &state.input.name.text,
                    &place_ty,
                    ReceiverUse::Inout,
                )?;
                if !read.is_empty() && !place.is_empty() {
                    if checker.probes.potential(checker.budget)? {
                        self.result(materialize::error_type(checker.budget)?)?;
                        return Ok(());
                    }
                    if checker.recover_call_inputs(state.input.call.expr, &state.input.call.args)? {
                        self.result(materialize::error_type(checker.budget)?)?;
                        return Ok(());
                    }
                    self.method_map_choices(state, place_ty, read, place)?;
                    return Ok(());
                } else if !read.is_empty() {
                    state.candidates = read;
                } else if !place.is_empty() {
                    state.receiver_ty = place_ty;
                    state.field_allowed = false;
                    state.candidates = place;
                }
            } else {
                state.receiver_ty = place_ty;
                state.field_allowed = false;
                state.candidates = checker.dot_candidates_for_use(
                    &state.input.name.text,
                    &state.receiver_ty,
                    ReceiverUse::Inout,
                )?;
            }
        } else {
            state.candidates =
                checker.dot_candidates(&state.input.name.text, &state.receiver_ty)?;
        }
        self.method_context(checker, state)
    }

    fn method_map_choices(
        &mut self,
        mut state: Method,
        place_ty: Ty,
        read: Vec<CallTarget>,
        place: Vec<CallTarget>,
    ) -> CheckResult<()> {
        let read_input = state.probe(self.budget, state.receiver_ty.copy_in(self.budget)?)?;
        let place_input = state.probe(self.budget, place_ty.copy_in(self.budget)?)?;
        self.candidates(
            read_input,
            materialize::sequence(self.budget, &read, |target| Ok(*target))?,
            false,
            move |checker, walk, read_probes| {
                walk.candidates(
                    place_input,
                    materialize::sequence(checker.budget, &place, |target| Ok(*target))?,
                    false,
                    move |checker, walk, place_probes| {
                        let probes = || read_probes.iter().chain(&place_probes);
                        if probes().any(|(_, probe)| probe.missing) {
                            let outcomes = probes().map(|(_, probe)| probe);
                            let used = calls::used_bindings(checker.budget, outcomes, false)?;
                            checker.apply_used(&used)?;
                            walk.result(materialize::error_type(checker.budget)?)?;
                            return Ok(());
                        }
                        let possible =
                            |(_, probe): &(CallTarget, ProbeOutcome)| probe.is_possible();
                        if read_probes.iter().any(possible) || !place_probes.iter().any(possible) {
                            state.candidates = read;
                        } else {
                            state.receiver_ty = place_ty;
                            state.field_allowed = false;
                            state.candidates = place;
                        }
                        walk.method_context(checker, state)
                    },
                )
            },
        )
    }

    fn method_context(&mut self, checker: &mut Checker<'input>, state: Method) -> CheckResult<()> {
        let needs_context = !checker.is_resolved(&state.receiver_ty)?
            || checker.tables.diagnostics.len() > state.base_diagnostics;
        let target = match state.candidates.as_slice() {
            [target] if needs_context => Some(*target),
            _ => self.literal_receiver_target(checker, &state)?,
        };
        if let Some(target) = target
            && !checker.method_receiver_is_inout(target)?
            && self.transaction_open(state.scope)
        {
            self.rollback(checker, state.scope)?;
            let base = state.input.base;
            self.next(move |checker, walk| {
                let mut state = state;
                state.receiver_ty = walk.take()?;
                state.candidates =
                    checker.dot_candidates(&state.input.name.text, &state.receiver_ty)?;
                walk.method_commit(checker, state)
            })?;
            match checker.contextual_receiver_expected(target)? {
                Some(param) if param.inout => self.inout_receiver(base, param.ty)?,
                Some(param) => self.argument(base, Some(param.ty), param.nonescaping)?,
                None => self.infer(base, None)?,
            }
        } else {
            self.method_commit(checker, state)?;
        }
        Ok(())
    }

    /// The one callee a literal receiver could reach: `[0x89].to_bytes()` reaches `List<Byte>`.
    fn literal_receiver_target(
        &mut self,
        checker: &mut Checker<'input>,
        state: &Method,
    ) -> CheckResult<Option<CallTarget>> {
        if !self.transaction_open(state.scope) {
            return Ok(None);
        }
        let Some(open) = checker.literal_shape(state.input.base)? else {
            return Ok(None);
        };
        let [target] = checker.dot_candidates(&state.input.name.text, &open)?[..] else {
            return Ok(None);
        };
        let Some(param) = checker.contextual_receiver_expected(target)? else {
            return Ok(None);
        };
        let expected = checker.known(&param.ty)?;
        Ok(checker.names_numeric_domain(&expected)?.then_some(target))
    }

    fn method_commit(&mut self, checker: &mut Checker<'input>, state: Method) -> CheckResult<()> {
        self.commit(checker, state.scope)?;
        let unpicked = state.candidates.len() > 1
            || state.candidates.is_empty() && checker.hole_open(&state.receiver_ty)?;
        if unpicked
            && let Some(never) = checker.unreached_call(
                state.input.base,
                &state.receiver_ty,
                UnresolvedCall::Method(&state.input.name.text),
                state.input.call.span,
            )?
        {
            self.result(never)?;
            self.unreached_arguments(materialize::copy_args(
                checker.budget,
                &state.input.call.args,
            )?)?;
            return Ok(());
        }
        if state.candidates.len() > 1 && !checker.is_resolved(&state.receiver_ty)? {
            let message =
                checker.unresolved_call(UnresolvedCall::Method(&state.input.name.text))?;
            checker.error("cannot-infer", state.input.call.span, message)?;
            self.result(materialize::error_type(checker.budget)?)?;
            self.ignored_arguments(materialize::copy_args(
                checker.budget,
                &state.input.call.args,
            )?)?;
            return Ok(());
        }
        let found = if state.field_allowed {
            checker.fn_field(&state.receiver_ty, &state.input.name.text)?
        } else {
            FnField::Absent
        };
        let field = match found {
            FnField::Held(index, ty) => Some((index, ty)),
            FnField::Sealed(id) if state.candidates.is_empty() => {
                checker.sealed_struct(id, state.input.name.span)?;
                return self.abandon_call(materialize::copy_args(
                    checker.budget,
                    &state.input.call.args,
                )?);
            }
            FnField::Sealed(_) | FnField::Absent => None,
        };
        if field.is_some() && !state.candidates.is_empty() {
            if checker.probes.potential(checker.budget)? {
                self.result(materialize::error_type(checker.budget)?)?;
                return Ok(());
            }
            if checker.recover_call_inputs(state.input.call.expr, &state.input.call.args)? {
                self.result(materialize::error_type(checker.budget)?)?;
                return Ok(());
            }
        }
        if !state.candidates.is_empty()
            && let Some((index, ty)) = &field
        {
            let index = *index;
            let ty = checker.copy_ty(ty)?;
            let call = state.input.call.copy_in(checker.budget)?;
            self.probe(
                move |walk| {
                    walk.discard()?;
                    walk.method_field(call, index, ty)
                },
                move |checker, walk, field_probe| {
                    walk.method_field_candidates(checker, state, field, Some(field_probe))
                },
            )?;
        } else {
            self.method_field_candidates(checker, state, field, None)?;
        }
        Ok(())
    }

    fn method_field_candidates(
        &mut self,
        checker: &mut Checker<'input>,
        state: Method,
        field: Option<(u32, Ty)>,
        field_probe: Option<ProbeOutcome>,
    ) -> CheckResult<()> {
        if field.is_some() {
            let input = state.probe(checker.budget, checker.copy_ty(&state.receiver_ty)?)?;
            let targets =
                materialize::sequence(checker.budget, &state.candidates, |target| Ok(*target))?;
            self.candidates(input, targets, false, move |checker, walk, probes| {
                walk.method_choice(checker, state, field, field_probe.as_ref(), &probes)
            })?;
        } else {
            self.method_choice(checker, state, field, field_probe.as_ref(), &[])?;
        }
        Ok(())
    }
}
