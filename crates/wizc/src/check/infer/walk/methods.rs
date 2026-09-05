use super::probes::{CallInput, CandidateInput, ProbeReceiver, Scope};
use super::*;

#[derive(Clone)]
pub(super) struct MethodInput {
    pub(super) call: CallInput,
    pub(super) base: ExprId,
    pub(super) name: ast::Name,
    pub(super) syntax: MethodSyntax,
}

pub(super) struct Method {
    pub(super) input: MethodInput,
    pub(super) map_place: Option<(Ty, bool)>,
    pub(super) scope: Scope,
    pub(super) base_diagnostics: usize,
    pub(super) recv_ty: Ty,
    pub(super) field_allowed: bool,
    pub(super) candidates: Vec<CallTarget>,
}

impl Method {
    pub(super) fn probe(&self, ty: Ty) -> CandidateInput {
        CandidateInput {
            call: self.input.call.clone(),
            receiver: ProbeReceiver::Method {
                expr: self.input.base,
                ty,
                optional: self.input.syntax.optional,
            },
        }
    }
}

impl<'a> Walk<'a> {
    pub(super) fn method(&mut self, input: MethodInput) {
        self.next(move |checker, walk| {
            let expr = input.call.expr;
            let base = input.base;
            let name = &input.name;
            let args = &input.call.args;
            let optional = input.syntax.optional;
            let span = input.call.span;
            // `module.f(...)`, `module.Type(...)`, and `Enum.Variant(...)` first.
            if let ExprKind::Name(base_name) = checker.ast.expr(base).kind.clone()
                && !optional
            {
                match checker.resolve_field_base_name(&base_name, &name.text) {
                    Resolved::Module(module) | Resolved::MarkedImport(Some(module)) => {
                        let module_name = checker.world.module(module).name.clone();
                        match checker.world.declared_type(module, &name.text) {
                            Some(TypeDef::Struct(id)) => {
                                checker.check_type_visibility(
                                    TypeDef::Struct(id),
                                    &module_name,
                                    span,
                                );
                                walk.struct_call(expr, id, args.to_vec(), span);
                                return;
                            }
                            Some(TypeDef::Enum(_)) => {
                                checker.error(
                                    "type-as-value",
                                    span,
                                    format!(
                                        "`{module_name}.{0}` is an enum — construct it with \
                                         `{module_name}.{0}.Variant(...)`",
                                        name.text
                                    ),
                                );
                                walk.result(Ty::Error);
                                return;
                            }
                            None => {}
                        }
                        if checker.const_mode {
                            walk.result(checker.const_call_error(span));
                            return;
                        }
                        match checker.world.module(module).values.get(&name.text).cloned() {
                            Some(ValueDef::Fns(set)) if set.len() == 1 => {
                                walk.function_call(
                                    expr,
                                    CallTarget::Fn(set[0]),
                                    args.to_vec(),
                                    None,
                                    span,
                                );
                                return;
                            }
                            Some(ValueDef::Fns(set)) => {
                                walk.named_overload(
                                    expr,
                                    name.text.clone(),
                                    set,
                                    args.to_vec(),
                                    span,
                                );
                                return;
                            }
                            Some(ValueDef::Builtins(set)) if set.len() == 1 => {
                                walk.function_call(
                                    expr,
                                    CallTarget::Builtin(set[0]),
                                    args.to_vec(),
                                    None,
                                    span,
                                );
                                return;
                            }
                            Some(_) => {
                                checker.error(
                                    "not-callable",
                                    span,
                                    format!("`{module_name}.{}` is not a function", name.text),
                                );
                                walk.result(Ty::Error);
                                return;
                            }
                            None => {
                                checker.error(
                                    "unknown-name",
                                    span,
                                    format!("module `{module_name}` has no `{}`", name.text),
                                );
                                walk.result(Ty::Error);
                                return;
                            }
                        }
                    }
                    Resolved::EnumType(id) => {
                        let info = checker.world.enum_info(id);
                        match info.variant(&name.text) {
                            Some(idx) => {
                                walk.variant_call(expr, id, idx, args.to_vec(), span);
                                return;
                            }
                            None => {
                                let enum_name = info.name.clone();
                                checker.error(
                                    "unknown-variant",
                                    name.span,
                                    format!("`{enum_name}` has no variant `{}`", name.text),
                                );
                                walk.result(Ty::Error);
                                return;
                            }
                        }
                    }
                    _ => {}
                }
            }
            // `module.Enum.Variant(...)`.
            if let Some((enm, _)) = checker.module_enum_base(base) {
                let info = checker.world.enum_info(enm);
                match info.variant(&name.text) {
                    Some(idx) => {
                        walk.variant_call(expr, enm, idx, args.to_vec(), span);
                        return;
                    }
                    None => {
                        let enum_name = info.name.clone();
                        checker.error(
                            "unknown-variant",
                            name.span,
                            format!("`{enum_name}` has no variant `{}`", name.text),
                        );
                        walk.result(Ty::Error);
                        return;
                    }
                }
            }
            if checker.const_mode {
                walk.result(checker.const_call_error(span));
                return;
            }

            if optional {
                walk.method_base(checker, input, None);
            } else {
                walk.map_place_receiver(base, move |checker, walk, place| {
                    walk.method_base(checker, input, place);
                });
            }
        });
    }

    fn method_base(
        &mut self,
        checker: &mut Checker<'a>,
        input: MethodInput,
        map_place: Option<(Ty, bool)>,
    ) {
        let place_only = map_place.as_ref().is_some_and(|(_, direct)| !direct);
        let contextual =
            checker.candidate_probe.is_none() && !input.syntax.optional && map_place.is_none();
        let base_diagnostics = checker.tables.diagnostics.len();
        let scope = self.transaction(checker, contextual);
        let base = input.base;
        let base_ty = place_only.then(|| map_place.as_ref().expect("a map place").0.clone());
        let state = Method {
            input,
            map_place,
            scope,
            base_diagnostics,
            recv_ty: Ty::Error,
            field_allowed: true,
            candidates: Vec::new(),
        };
        self.method_receiver(state);
        if let Some(ty) = base_ty {
            self.result(ty);
        } else {
            self.infer(base, None);
        }
    }

    fn method_receiver(&mut self, mut state: Method) {
        self.next(move |checker, walk| {
            let base_ty = walk.take();
            if matches!(checker.u.shallow(&base_ty), Ty::Error) {
                if walk.transaction_open(state.scope) {
                    walk.rollback(checker, state.scope);
                    let input = state.input;
                    walk.contextual_method(input.clone(), move |_, walk, selected| {
                        if let Some(target) = selected {
                            walk.function_call(
                                input.call.expr,
                                target,
                                input.call.args.to_vec(),
                                Some(CallReceiver::Contextual(input.base)),
                                input.call.span,
                            );
                        } else {
                            walk.result(Ty::Error);
                            walk.ignored_arguments(input.call.args.to_vec());
                            walk.discard();
                            walk.infer(input.base, None);
                        }
                    });
                } else {
                    walk.result(Ty::Error);
                    walk.ignored_arguments(state.input.call.args.to_vec());
                }
                return;
            }
            state.recv_ty = if state.input.syntax.optional {
                let elem = checker.u.fresh();
                let opt = checker.world.option_of(elem.clone());
                checker.unify_at(
                    &base_ty,
                    &opt,
                    checker.ast.expr(state.input.base).span,
                    "`?.` needs an Option, and this",
                );
                elem
            } else {
                base_ty
            };
            if matches!(checker.u.shallow(&state.recv_ty), Ty::Error) {
                walk.commit(checker, state.scope);
                walk.result(Ty::Error);
                walk.ignored_arguments(state.input.call.args.to_vec());
                return;
            }
            walk.method_candidates(checker, state);
        });
    }

    fn method_candidates(&mut self, checker: &mut Checker<'a>, mut state: Method) {
        if let Some((place_ty, direct)) = state.map_place.clone() {
            if direct {
                let read = checker.dot_candidates_for_use(
                    &state.input.name.text,
                    &state.recv_ty,
                    ReceiverUse::Read,
                );
                let place = checker.dot_candidates_for_use(
                    &state.input.name.text,
                    &place_ty,
                    ReceiverUse::Inout,
                );
                if !read.is_empty() && !place.is_empty() {
                    if let Some(probe) = &mut checker.candidate_probe {
                        probe.potential = true;
                        probe.potential_events += 1;
                        self.result(Ty::Error);
                        return;
                    }
                    if checker.recover_call_inputs(state.input.call.expr, &state.input.call.args) {
                        self.result(Ty::Error);
                        return;
                    }
                    self.method_map_choices(state, place_ty, read, place);
                    return;
                } else if !read.is_empty() {
                    state.candidates = read;
                } else if !place.is_empty() {
                    state.recv_ty = place_ty;
                    state.field_allowed = false;
                    state.candidates = place;
                }
            } else {
                state.recv_ty = place_ty;
                state.field_allowed = false;
                state.candidates = checker.dot_candidates_for_use(
                    &state.input.name.text,
                    &state.recv_ty,
                    ReceiverUse::Inout,
                );
            }
        } else {
            state.candidates = checker.dot_candidates(&state.input.name.text, &state.recv_ty);
        }
        self.method_context(checker, state);
    }

    fn method_map_choices(
        &mut self,
        mut state: Method,
        place_ty: Ty,
        read: Vec<CallTarget>,
        place: Vec<CallTarget>,
    ) {
        let read_input = state.probe(state.recv_ty.clone());
        let place_input = state.probe(place_ty.clone());
        self.candidates(
            read_input,
            read.clone(),
            false,
            move |_, walk, read_probes| {
                walk.candidates(
                    place_input,
                    place.clone(),
                    false,
                    move |checker, walk, place_probes| {
                        if read_probes
                            .iter()
                            .chain(&place_probes)
                            .any(|(_, probe)| probe.missing)
                        {
                            let mut used: Vec<_> = read_probes
                                .iter()
                                .chain(&place_probes)
                                .flat_map(|(_, probe)| probe.used.iter().copied())
                                .collect();
                            used.sort_unstable();
                            used.dedup();
                            checker.apply_used(&used);
                            walk.result(Ty::Error);
                            return;
                        }
                        state.candidates =
                            if read_probes.iter().any(|(_, probe)| probe.is_possible()) {
                                read
                            } else if place_probes.iter().any(|(_, probe)| probe.is_possible()) {
                                state.recv_ty = place_ty;
                                state.field_allowed = false;
                                place
                            } else {
                                read
                            };
                        walk.method_context(checker, state);
                    },
                );
            },
        );
    }

    fn method_context(&mut self, checker: &mut Checker<'a>, state: Method) {
        let needs_context = !checker.u.is_resolved(&state.recv_ty)
            || checker.tables.diagnostics.len() > state.base_diagnostics;
        if state.candidates.len() == 1
            && needs_context
            && !checker.method_receiver_is_inout(state.candidates[0])
            && self.transaction_open(state.scope)
        {
            let target = state.candidates[0];
            self.rollback(checker, state.scope);
            let base = state.input.base;
            self.next(move |checker, walk| {
                let mut state = state;
                state.recv_ty = walk.take();
                state.candidates = checker.dot_candidates(&state.input.name.text, &state.recv_ty);
                walk.method_commit(checker, state);
            });
            match checker.contextual_receiver_expected(target) {
                Some((expected, _, true)) => {
                    self.next(move |checker, walk| {
                        let receiver = walk.take();
                        checker.unify_at(
                            &receiver,
                            &expected,
                            checker.ast.expr(base).span,
                            "the receiver",
                        );
                        walk.result(receiver);
                    });
                    self.place(base, true);
                }
                Some((expected, nonescaping, false)) => {
                    self.argument(base, Some(expected), nonescaping)
                }
                None => self.infer(base, None),
            }
        } else {
            self.method_commit(checker, state);
        }
    }

    fn method_commit(&mut self, checker: &mut Checker<'a>, state: Method) {
        self.commit(checker, state.scope);
        if state.candidates.len() > 1 && !checker.u.is_resolved(&state.recv_ty) {
            checker.error(
                "cannot-infer",
                state.input.call.span,
                format!(
                    "the receiver's type isn't known yet, so `{}` can't be resolved — annotate it",
                    state.input.name.text
                ),
            );
            self.result(Ty::Error);
            self.ignored_arguments(state.input.call.args.to_vec());
            return;
        }
        let field = state
            .field_allowed
            .then(|| checker.fn_field(&state.recv_ty, &state.input.name.text))
            .flatten();
        if field.is_some() && !state.candidates.is_empty() {
            if let Some(probe) = &mut checker.candidate_probe {
                probe.potential = true;
                probe.potential_events += 1;
                self.result(Ty::Error);
                return;
            }
            if checker.recover_call_inputs(state.input.call.expr, &state.input.call.args) {
                self.result(Ty::Error);
                return;
            }
        }
        if !state.candidates.is_empty()
            && let Some((index, ty)) = &field
        {
            let index = *index;
            let ty = ty.clone();
            let call = state.input.call.clone();
            self.probe(
                move |walk| {
                    walk.discard();
                    walk.method_field(call, index, ty);
                },
                move |checker, walk, field_probe| {
                    walk.method_field_candidates(checker, state, field, Some(field_probe));
                },
            );
        } else {
            self.method_field_candidates(checker, state, field, None);
        }
    }

    fn method_field_candidates(
        &mut self,
        checker: &mut Checker<'a>,
        state: Method,
        field: Option<(u32, Ty)>,
        field_probe: Option<ProbeOutcome>,
    ) {
        if field.is_some() {
            let input = state.probe(state.recv_ty.clone());
            let targets = state.candidates.clone();
            self.candidates(input, targets, false, move |checker, walk, probes| {
                walk.method_choice(checker, state, field, field_probe, probes);
            });
        } else {
            self.method_choice(checker, state, field, field_probe, Vec::new());
        }
    }

    pub(super) fn method_field(&mut self, call: CallInput, index: u32, ty: Ty) {
        self.next(move |checker, walk| {
            checker.insert_field_res(call.expr, index);
            walk.value_call(call.expr, ty, call.args.to_vec(), call.span);
        });
    }
}
