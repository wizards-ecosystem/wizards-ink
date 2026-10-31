use crate::compiler_control::diagnostics::{new_edits, push_edit, push_fixit};
use crate::compiler_control::materialize::{append_format, append_text};

use super::methods::Method;
use super::*;

impl<'budget> Walk<'budget> {
    pub(super) fn method_choice(
        &mut self,
        checker: &mut Checker<'budget>,
        mut state: Method,
        field: Option<(u32, Ty)>,
        field_probe: Option<ProbeOutcome>,
        candidate_probes: Vec<(CallTarget, ProbeOutcome)>,
    ) -> CheckResult<()> {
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
        let viable_candidates = materialize::possible_targets(checker.budget, &candidate_probes)?;
        if field_probe.as_ref().is_some_and(|probe| probe.missing)
            || candidate_probes.iter().any(|(_, probe)| probe.missing)
        {
            let used = materialize::used_bindings(
                checker.budget,
                field_probe
                    .iter()
                    .chain(candidate_probes.iter().map(|(_, probe)| probe)),
                false,
            )?;
            checker.apply_used(&used)?;
            self.result(materialize::error_type(self.budget)?)?;
            return Ok(());
        }
        if let Some((_, field_ty)) = &field
            && field_viable
            && !viable_candidates.is_empty()
        {
            let used = materialize::used_bindings(
                checker.budget,
                field_probe
                    .iter()
                    .chain(candidate_probes.iter().map(|(_, probe)| probe)),
                true,
            )?;
            checker.apply_used(&used)?;
            let shown = checker.show(recv_ty)?;
            let shown_field = checker.show(field_ty)?;
            let base_span = ast.expr(base).span;
            let diagnostic = shown.retire_in(checker.budget, |shown| {
                shown_field.retire_in(checker.budget, |shown_field| {
                    crate::check::transaction::retire::diagnostic(
                        checker.budget,
                        Severity::Error,
                        "ambiguous-call",
                        name.span,
                        format_args!(
                            "`{}` is both a field of {shown} holding `{shown_field}` and an in-scope \
                             function taking {shown} first{}",
                            name.text,
                            if optional {
                                ". Choose one inside a `match` so `None` still short-circuits"
                            } else {
                                ""
                            }
                        ),
                    )
                })
            })?;
            let diagnostic = if optional {
                diagnostic
            } else {
                diagnostic.try_continue(checker.budget, |diagnostic| {
                    let mut fixit_capacity = 0;
                    let mut edits = new_edits(checker.budget)?;
                    let mut edit_capacity = 0;
                    push_edit(
                        checker.budget,
                        &mut edits,
                        &mut edit_capacity,
                        Span::new(base_span.start, base_span.start),
                        format_args!("("),
                    )?;
                    push_edit(
                        checker.budget,
                        &mut edits,
                        &mut edit_capacity,
                        Span::new(name.span.end, name.span.end),
                        format_args!(")"),
                    )?;
                    push_fixit(
                        checker.budget,
                        diagnostic,
                        &mut fixit_capacity,
                        format_args!("call the field"),
                        edits,
                        Applicability::MaybeIncorrect,
                    )?;
                    if let [target] = viable_candidates.as_slice()
                        && let (Some(access_span), Some(open_paren_span)) =
                            (access_span, open_paren_span)
                        && base_span.end <= access_span.start
                        && access_span.end <= name.span.start
                        && name.span.end <= open_paren_span.start
                    {
                        let separator = match args.first() {
                            None => "",
                            Some(arg) if open_paren_span.end == ast.expr(arg.value).span.start => {
                                ", "
                            }
                            Some(_) => ",",
                        };
                        let mut edits = new_edits(checker.budget)?;
                        let mut edit_capacity = 0;
                        push_edit(
                            checker.budget,
                            &mut edits,
                            &mut edit_capacity,
                            Span::new(base_span.start, base_span.start),
                            format_args!(
                                "{}({}",
                                name.text,
                                if checker.method_receiver_is_inout(*target)? {
                                    "&"
                                } else {
                                    ""
                                }
                            ),
                        )?;
                        push_edit(
                            checker.budget,
                            &mut edits,
                            &mut edit_capacity,
                            access_span,
                            format_args!("{separator}"),
                        )?;
                        push_edit(
                            checker.budget,
                            &mut edits,
                            &mut edit_capacity,
                            name.span,
                            format_args!(""),
                        )?;
                        push_edit(
                            checker.budget,
                            &mut edits,
                            &mut edit_capacity,
                            open_paren_span,
                            format_args!(""),
                        )?;
                        push_fixit(
                            checker.budget,
                            diagnostic,
                            &mut fixit_capacity,
                            format_args!("call the function"),
                            edits,
                            Applicability::MaybeIncorrect,
                        )?;
                    }
                    Ok(())
                })?
            };
            checker.push_diagnostic(diagnostic)?;
            checker.record_ambiguous_holes(args)?;
            self.result(materialize::error_type(self.budget)?)?;
            return Ok(());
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
            state.probe(checker.budget, checker.copy_ty(&state.recv_ty)?)?,
            crate::compiler_control::materialize::copy_text(
                checker.budget,
                &state.input.name.text,
            )?,
            checker.copy_ty(&state.recv_ty)?,
            materialize::sequence(checker.budget, &state.candidates, |target| Ok(*target))?,
            move |checker, walk, shadowed| {
                if let Some(target) = shadowed {
                    state.candidates =
                        materialize::sequence(checker.budget, &[target], |target| Ok(*target))?;
                }
                walk.method_selected(checker, state, field)?;

                Ok(())
            },
        )?;

        Ok(())
    }

    fn method_selected(
        &mut self,
        checker: &mut Checker<'budget>,
        state: Method,
        field: Option<(u32, Ty)>,
    ) -> CheckResult<()> {
        let input = state.input;
        let expr = input.call.expr;
        let optional = input.syntax.optional;
        match state.candidates.as_slice() {
            [] => {
                if let Some((index, ty)) = field {
                    self.next(move |checker, walk| {
                        let ty = walk.take()?;
                        walk.result(checker.finish_method_result(expr, optional, ty)?)?;

                        Ok(())
                    })?;
                    self.method_field(input.call, index, ty)?;
                } else {
                    let shown = checker.show(&state.recv_ty)?;
                    shown.retire_in(checker.budget, |shown| {
                        let mut message = String::new();
                        let mut capacity = 0;
                        append_format(
                            checker.budget,
                            &mut message,
                            &mut capacity,
                            format_args!(
                                "no in-scope function `{}` takes {shown} first",
                                input.name.text
                            ),
                        )?;
                        match &state.map_place {
                            Some((place_ty, true)) => {
                                let place = checker.show(place_ty)?;
                                place.retire_in(checker.budget, |place| {
                                    append_format(
                                        checker.budget,
                                        &mut message,
                                        &mut capacity,
                                        format_args!(
                                            ". A map entry reads as {shown}, and only an `inout` first parameter takes its {place}"
                                        ),
                                    )
                                })?;
                            }
                            Some((_, false)) => {
                                append_text(
                                    checker.budget,
                                    &mut message,
                                    &mut capacity,
                                    ". A nested map entry is a place, so it needs an `inout` first parameter",
                                )?;
                            }
                            None => {
                                if let Some(suggestion) =
                                    checker.suggest_for(&input.name.text, &state.recv_ty)?
                                {
                                    append_format(
                                        checker.budget,
                                        &mut message,
                                        &mut capacity,
                                        format_args!(". Did you mean `{suggestion}`?"),
                                    )?;
                                }
                            }
                        }
                        checker.error("unknown-method", input.name.span, &message)?;
                        checker.budget.work(1)?;
                        drop(message);
                        Ok(())
                    })?;
                    self.result(materialize::error_type(self.budget)?)?;
                    self.ignored_arguments(materialize::copy_args(
                        checker.budget,
                        &input.call.args,
                    )?)?;
                }
            }
            [target] => {
                self.next(move |checker, walk| {
                    let ty = walk.take()?;
                    walk.result(checker.finish_method_result(expr, optional, ty)?)?;

                    Ok(())
                })?;
                self.method_ufcs(
                    expr,
                    *target,
                    materialize::copy_args(checker.budget, &input.call.args)?,
                    MethodReceiver {
                        expr: input.base,
                        ty: state.recv_ty,
                        optional,
                    },
                    input.call.span,
                    input.expected,
                )?;
            }
            [CallTarget::Requirement { .. }, ..] => {
                checker.error(
                    "ambiguous-call",
                    input.name.span,
                    format_args!(
                        "`{}` is required by more than one interface bound on this type parameter",
                        input.name.text
                    ),
                )?;
                self.result(materialize::error_type(self.budget)?)?;
            }
            _ => {
                checker.error(
                    "ambiguous-call",
                    input.name.span,
                    format_args!(
                        "`{}` matches more than one in-scope function: qualify the call",
                        input.name.text
                    ),
                )?;
                self.result(materialize::error_type(self.budget)?)?;
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests;
