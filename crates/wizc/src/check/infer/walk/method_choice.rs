use super::methods::Method;
use super::*;

impl<'a> Walk<'a> {
    fn method_selected(
        &mut self,
        checker: &mut Checker<'a>,
        state: Method,
        field: Option<(u32, Ty)>,
    ) {
        let input = state.input;
        let expr = input.call.expr;
        let optional = input.syntax.optional;
        match state.candidates.as_slice() {
            [] => {
                if let Some((index, ty)) = field {
                    self.next(move |checker, walk| {
                        let ty = walk.take();
                        walk.result(checker.finish_method_result(expr, optional, ty));
                    });
                    self.method_field(input.call, index, ty);
                } else {
                    let shown = checker.show(&state.recv_ty);
                    let mut message = format!(
                        "no in-scope function `{}` takes {shown} first",
                        input.name.text
                    );
                    match &state.map_place {
                        Some((place_ty, true)) => {
                            let place = checker.show(place_ty);
                            message.push_str(&format!(" — a map entry reads as {shown}, and only an `inout` first parameter takes its {place}"));
                        }
                        Some((_, false)) => message.push_str(" — a nested map entry is a place, so it needs an `inout` first parameter"),
                        None => {
                            if let Some(suggestion) = checker.suggest_for(&input.name.text, &state.recv_ty) {
                                message.push_str(&format!(" — did you mean `{suggestion}`?"));
                            }
                        }
                    }
                    checker.error("unknown-method", input.name.span, message);
                    self.result(Ty::Error);
                    self.ignored_arguments(input.call.args.to_vec());
                }
            }
            [target] => {
                self.next(move |checker, walk| {
                    let ty = walk.take();
                    walk.result(checker.finish_method_result(expr, optional, ty));
                });
                self.method_ufcs(
                    expr,
                    *target,
                    input.call.args.to_vec(),
                    MethodReceiver {
                        expr: input.base,
                        ty: state.recv_ty,
                        optional,
                    },
                    input.call.span,
                );
            }
            _ => {
                checker.error(
                    "ambiguous-call",
                    input.name.span,
                    format!(
                        "`{}` matches more than one in-scope function — qualify the call",
                        input.name.text
                    ),
                );
                self.result(Ty::Error);
            }
        }
    }
    pub(super) fn method_choice(
        &mut self,
        checker: &mut Checker<'a>,
        mut state: Method,
        field: Option<(u32, Ty)>,
        field_probe: Option<ProbeOutcome>,
        candidate_probes: Vec<(CallTarget, ProbeOutcome)>,
    ) {
        let base = state.input.base;
        let name = &state.input.name;
        let args = state.input.call.args.as_ref();
        let ast = checker.ast;
        let MethodSyntax {
            optional,
            access_span,
            open_paren_span,
        } = state.input.syntax;
        let recv_ty = &state.recv_ty;
        let mut candidates = std::mem::take(&mut state.candidates);
        let field_viable = field_probe.as_ref().is_some_and(ProbeOutcome::is_possible);
        let viable_candidates: Vec<CallTarget> = candidate_probes
            .iter()
            .filter(|(_, probe)| probe.is_possible())
            .map(|(target, _)| *target)
            .collect();
        if field_probe.as_ref().is_some_and(|probe| probe.missing)
            || candidate_probes.iter().any(|(_, probe)| probe.missing)
        {
            let mut used = field_probe
                .iter()
                .flat_map(|probe| probe.used.iter().copied())
                .collect::<Vec<_>>();
            used.extend(
                candidate_probes
                    .iter()
                    .flat_map(|(_, probe)| probe.used.iter().copied()),
            );
            used.sort_unstable();
            used.dedup();
            checker.apply_used(&used);
            self.result(Ty::Error);
            return;
        }
        if let Some((_, field_ty)) = &field
            && field_viable
            && !viable_candidates.is_empty()
        {
            let mut used = field_probe
                .iter()
                .flat_map(|probe| probe.used.iter().copied())
                .collect::<Vec<_>>();
            used.extend(
                candidate_probes
                    .iter()
                    .filter(|(_, probe)| probe.is_possible())
                    .flat_map(|(_, probe)| probe.used.iter().copied()),
            );
            used.sort_unstable();
            used.dedup();
            checker.apply_used(&used);
            let shown = checker.show(recv_ty);
            let shown_field = checker.show(field_ty);
            let base_span = ast.expr(base).span;
            let mut diagnostic = Diagnostic::error(
                "ambiguous-call",
                name.span,
                format!(
                    "`{}` is both a field of {shown} holding `{shown_field}` and an in-scope \
                     function taking {shown} first",
                    name.text
                ),
            );
            if optional {
                diagnostic
                    .message
                    .push_str(" — choose one inside a `match` so `None` still short-circuits");
            } else {
                diagnostic = diagnostic.with_fixit(
                    "call the field",
                    vec![
                        TextEdit {
                            span: Span::new(base_span.start, base_span.start),
                            replacement: "(".into(),
                        },
                        TextEdit {
                            span: Span::new(name.span.end, name.span.end),
                            replacement: ")".into(),
                        },
                    ],
                    Applicability::MaybeIncorrect,
                );
                if let [target] = viable_candidates.as_slice()
                    && let (Some(access_span), Some(open_paren_span)) =
                        (access_span, open_paren_span)
                    && base_span.end <= access_span.start
                    && access_span.end <= name.span.start
                    && name.span.end <= open_paren_span.start
                {
                    let separator = match args.first() {
                        None => "",
                        Some(arg) if open_paren_span.end == ast.expr(arg.value).span.start => ", ",
                        Some(_) => ",",
                    };
                    diagnostic = diagnostic.with_fixit(
                        "call the function",
                        vec![
                            TextEdit {
                                span: Span::new(base_span.start, base_span.start),
                                replacement: format!(
                                    "{}({}",
                                    name.text,
                                    if checker.method_receiver_is_inout(*target) {
                                        "&"
                                    } else {
                                        ""
                                    }
                                ),
                            },
                            TextEdit {
                                span: access_span,
                                replacement: separator.into(),
                            },
                            TextEdit {
                                span: name.span,
                                replacement: String::new(),
                            },
                            TextEdit {
                                span: open_paren_span,
                                replacement: String::new(),
                            },
                        ],
                        Applicability::MaybeIncorrect,
                    );
                }
            }
            checker
                .tables
                .push(|tables| &mut tables.diagnostics, diagnostic);
            checker.record_ambiguous_holes(args);
            self.result(Ty::Error);
            return;
        }

        if field.is_some() {
            match (field_viable, viable_candidates.is_empty()) {
                (true, true) => candidates.clear(),
                (false, false) => candidates = viable_candidates,
                _ => {}
            }
        }

        state.candidates = candidates;
        self.method_fallback(
            state.probe(state.recv_ty.clone()),
            state.input.name.text.clone(),
            state.recv_ty.clone(),
            state.candidates.clone(),
            move |checker, walk, shadowed| {
                if let Some(target) = shadowed {
                    state.candidates = vec![target];
                }
                walk.method_selected(checker, state, field);
            },
        );
    }
}
