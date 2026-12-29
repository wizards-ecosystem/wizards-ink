use crate::check::CallTarget;
use crate::check::infer::probes::ProbeOutcome;
use crate::check::infer::{CheckResult, Checker, MethodReceiver, MethodSyntax, materialize};
use crate::check::types::Ty;
use crate::compiler_control::diagnostics::{new_edits, push_edit, push_fixit};
use crate::compiler_control::materialize::{append_format, append_text, copy_text};
use crate::diagnostics::{Applicability, Diagnostic, Severity};
use wizir::ids::ExprId;
use wizir::span::Span;

use super::method_probes::MethodFallback;
use super::methods::{Method, MethodInput};
use super::{Walk, calls};

impl<'input> Walk<'input> {
    pub(super) fn method_choice(
        &mut self,
        checker: &mut Checker<'input>,
        mut state: Method,
        field: Option<(u32, Ty)>,
        field_probe: Option<&ProbeOutcome>,
        candidate_probes: &[(CallTarget, ProbeOutcome)],
    ) -> CheckResult<()> {
        let mut candidates = std::mem::take(&mut state.candidates);
        let field_viable = field_probe.is_some_and(ProbeOutcome::is_possible);
        let viable_candidates = calls::possible_targets(checker.budget, candidate_probes)?;
        if field_probe.is_some_and(|probe| probe.missing)
            || candidate_probes.iter().any(|(_, probe)| probe.missing)
        {
            apply_probed_uses(checker, field_probe, candidate_probes, false)?;
            self.result(materialize::error_type(checker.budget)?)?;
            return Ok(());
        }
        if let Some((_, field_ty)) = &field
            && field_viable
            && !viable_candidates.is_empty()
        {
            apply_probed_uses(checker, field_probe, candidate_probes, true)?;
            Self::ambiguous_field_call(checker, &state, field_ty, &viable_candidates)?;
            self.result(materialize::error_type(checker.budget)?)?;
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
            state.probe(checker.budget, checker.copy_ty(&state.receiver_ty)?)?,
            copy_text(checker.budget, &state.input.name.text)?,
            checker.copy_ty(&state.receiver_ty)?,
            materialize::sequence(checker.budget, &state.candidates, |target| Ok(*target))?,
            move |checker, walk, fallback| {
                match fallback {
                    MethodFallback::Ambiguous => {
                        checker.error(
                            "ambiguous-call",
                            state.input.name.span,
                            format_args!(
                                "`{}` matches more than one in-scope function: qualify the call",
                                state.input.name.text
                            ),
                        )?;
                        return walk.result(materialize::error_type(checker.budget)?);
                    }
                    MethodFallback::Select(target) => {
                        state.candidates =
                            materialize::sequence(checker.budget, &[target], |target| Ok(*target))?;
                    }
                    MethodFallback::Keep => {}
                }
                walk.method_selected(checker, state, field)
            },
        )
    }

    fn ambiguous_field_call(
        checker: &mut Checker<'input>,
        state: &Method,
        field_ty: &Ty,
        viable_candidates: &[CallTarget],
    ) -> CheckResult<()> {
        let name = &state.input.name;
        let args = state.input.call.args.as_ref();
        let optional = state.input.syntax.optional;
        let receiver_ty = &state.receiver_ty;
        let shown = checker.show(receiver_ty)?;
        let shown_field = checker.show(field_ty)?;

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
                checker.ambiguous_call_fixits(diagnostic, &state.input, viable_candidates)
            })?
        };
        checker.push_diagnostic(diagnostic)?;
        checker.record_ambiguous_holes(args)
    }

    fn method_selected(
        &mut self,
        checker: &mut Checker<'input>,
        state: Method,
        field: Option<(u32, Ty)>,
    ) -> CheckResult<()> {
        let input = state.input;
        let expr = input.call.expr;
        let optional = input.syntax.optional;
        match state.candidates.as_slice() {
            [] => {
                if let Some((index, ty)) = field {
                    self.finish_method_call(expr, optional)?;
                    self.method_field(input.call, index, ty)?;
                } else {
                    self.unknown_method(
                        checker,
                        &input,
                        &state.receiver_ty,
                        state.map_place.as_ref(),
                    )?;
                }
            }
            [target] => {
                self.finish_method_call(expr, optional)?;
                self.method_ufcs(
                    expr,
                    *target,
                    materialize::copy_args(checker.budget, &input.call.args)?,
                    MethodReceiver {
                        expr: input.base,
                        ty: state.receiver_ty,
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
                self.result(materialize::error_type(checker.budget)?)?;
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
                self.result(materialize::error_type(checker.budget)?)?;
            }
        }
        Ok(())
    }

    fn finish_method_call(&mut self, expr: ExprId, optional: bool) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let ty = walk.take()?;
            walk.result(checker.finish_method_result(expr, optional, ty)?)
        })
    }

    fn unknown_method(
        &mut self,
        checker: &mut Checker<'input>,
        input: &MethodInput,
        receiver_ty: &Ty,
        map_place: Option<&(Ty, bool)>,
    ) -> CheckResult<()> {
        let shown = checker.show(receiver_ty)?;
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
            match map_place {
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
                    if let Some(suggestion) = checker.suggest_for(&input.name.text, receiver_ty)? {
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
        self.result(materialize::error_type(checker.budget)?)?;
        self.ignored_arguments(materialize::copy_args(checker.budget, &input.call.args)?)
    }
}

impl Checker<'_> {
    fn ambiguous_call_fixits(
        &self,
        diagnostic: &mut Diagnostic,
        input: &MethodInput,
        viable_candidates: &[CallTarget],
    ) -> CheckResult<()> {
        let base_span = self.ast.expr(input.base).span;
        let name = &input.name;
        let args = input.call.args.as_ref();
        let ast = self.ast;
        let MethodSyntax {
            access_span,
            open_paren_span,
            ..
        } = input.syntax;
        let mut fixit_capacity = 0;
        let mut edits = new_edits(self.budget)?;
        let mut edit_capacity = 0;
        push_edit(
            self.budget,
            &mut edits,
            &mut edit_capacity,
            Span::new(base_span.start, base_span.start),
            format_args!("("),
        )?;
        push_edit(
            self.budget,
            &mut edits,
            &mut edit_capacity,
            Span::new(name.span.end, name.span.end),
            format_args!(")"),
        )?;
        push_fixit(
            self.budget,
            diagnostic,
            &mut fixit_capacity,
            format_args!("call the field"),
            edits,
            Applicability::MaybeIncorrect,
        )?;
        if let [target] = viable_candidates
            && let (Some(access_span), Some(open_paren_span)) = (access_span, open_paren_span)
            && base_span.end <= access_span.start
            && access_span.end <= name.span.start
            && name.span.end <= open_paren_span.start
        {
            let separator = match args.first() {
                None => "",
                Some(arg) if open_paren_span.end == ast.expr(arg.value).span.start => ", ",
                Some(_) => ",",
            };
            let mut edits = new_edits(self.budget)?;
            let mut edit_capacity = 0;
            push_edit(
                self.budget,
                &mut edits,
                &mut edit_capacity,
                Span::new(base_span.start, base_span.start),
                format_args!(
                    "{}({}",
                    name.text,
                    if self.method_receiver_is_inout(*target)? {
                        "&"
                    } else {
                        ""
                    }
                ),
            )?;
            push_edit(
                self.budget,
                &mut edits,
                &mut edit_capacity,
                access_span,
                format_args!("{separator}"),
            )?;
            push_edit(
                self.budget,
                &mut edits,
                &mut edit_capacity,
                name.span,
                format_args!(""),
            )?;
            push_edit(
                self.budget,
                &mut edits,
                &mut edit_capacity,
                open_paren_span,
                format_args!(""),
            )?;
            push_fixit(
                self.budget,
                diagnostic,
                &mut fixit_capacity,
                format_args!("call the function"),
                edits,
                Applicability::MaybeIncorrect,
            )?;
        }
        Ok(())
    }
}

fn apply_probed_uses(
    checker: &mut Checker<'_>,
    field_probe: Option<&ProbeOutcome>,
    candidate_probes: &[(CallTarget, ProbeOutcome)],
    only_possible: bool,
) -> CheckResult<()> {
    let used = calls::used_bindings(
        checker.budget,
        field_probe
            .into_iter()
            .chain(candidate_probes.iter().map(|(_, probe)| probe)),
        only_possible,
    )?;
    checker.apply_used(&used)
}
