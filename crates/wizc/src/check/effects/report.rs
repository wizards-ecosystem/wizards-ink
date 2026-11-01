pub(super) use crate::compiler_control::materialize::retire_owned_text as retire_text;

use crate::ast::{ExprId, ExprKind};
use crate::check::transaction::retire::{self, TransferredVec};
use crate::check::types::EffectRow;
use crate::check::types::materialize::{Controlled, Producer};
use crate::check::world::World;
use crate::compiler_control::materialize::{
    Budget, OwnedText, copy_owned_text, format_owned_text, format_text, reserve_vec,
    retire_collection,
};
use crate::compiler_control::{CompilerError, materialize};
use crate::diagnostics::{Diagnostic, Severity};
use crate::span::Span;

use super::walker::Walker;
use super::{BehaviorFacet, EffectSet, FnEffects};

impl Walker<'_> {
    pub(super) fn report_polymorphic(
        &mut self,
        expr: ExprId,
        name: &str,
        cleanup: bool,
    ) -> Result<(), CompilerError> {
        let Some(span) = self.report_span(expr)? else {
            return Ok(());
        };
        emit_with(
            self.budget,
            self.report,
            &mut self.diagnostics,
            "effect-polymorphic-value",
            span,
            || {
                self.budget.work(1)?;
                if cleanup {
                    format_text(
                        self.budget,
                        format_args!(
                            "`{name}` forwards parameter-dependent cleanup effects, so it cannot \
                         be used as a value: call it here, or wrap it in a closure"
                        ),
                    )
                } else {
                    format_text(
                        self.budget,
                        format_args!(
                            "`{name}` forwards parameter-dependent effects, so it cannot \
                         be used as a value: call it directly, or wrap it in a closure"
                        ),
                    )
                }
            },
        )
    }

    pub(super) fn report_escape(
        &mut self,
        expr: ExprId,
        found: &FnEffects,
    ) -> Result<(), CompilerError> {
        let Some(span) = self.report_span(expr)? else {
            return Ok(());
        };
        emit_with(
            self.budget,
            self.report,
            &mut self.diagnostics,
            "escaping-effectful-fn",
            span,
            || {
                let clause = self.world.effects.render_in(self.budget, &found.ground)?;
                let message = if clause.is_empty() {
                    format_text(
                        self.budget,
                        format_args!(
                            "this function value forwards a parameter's effects, so it cannot be \
                             stored or returned: a bare `fn` parameter is capture-polymorphic, so \
                             write the authority it may have into the parameter's type, as \
                             `fn() uses io`"
                        ),
                    )?
                } else {
                    format_text(
                        self.budget,
                        format_args!(
                            "this function value uses {clause}, so it cannot be stored or \
                             returned as an authority-free function: write `uses {clause}` into \
                             the function type"
                        ),
                    )?
                };
                retire_text(self.budget, clause)?;
                Ok(message)
            },
        )
    }

    pub(super) fn report_beyond_row(
        &mut self,
        expr: ExprId,
        beyond: &EffectSet,
        allowed: &EffectRow,
    ) -> Result<(), CompilerError> {
        let Some(span) = self.report_span(expr)? else {
            return Ok(());
        };
        emit_with(
            self.budget,
            self.report,
            &mut self.diagnostics,
            "escaping-effectful-fn",
            span,
            || {
                let extra = self.world.effects.render_in(self.budget, beyond)?;
                let held = row_effects(self.budget, allowed)?;
                let message = if held.is_empty() {
                    format_text(
                        self.budget,
                        format_args!(
                            "this function value uses {extra}, but the function type it flows \
                             into is authority-free: write `uses {extra}` into that type"
                        ),
                    )?
                } else {
                    let kept = self.world.effects.render_in(self.budget, &held)?;
                    let message = format_text(
                        self.budget,
                        format_args!(
                            "this function value uses {extra}, but the function type it flows \
                             into allows only {kept}: widen that type's row to include {extra}"
                        ),
                    )?;
                    retire_text(self.budget, kept)?;
                    message
                };
                held.retire_in(self.budget)?;
                retire_text(self.budget, extra)?;
                Ok(message)
            },
        )
    }

    pub(super) fn report_unknown_row(
        &mut self,
        expr: ExprId,
        allowed: &EffectRow,
    ) -> Result<(), CompilerError> {
        let Some(span) = self.report_span(expr)? else {
            return Ok(());
        };
        let source = match &self.ast().expr(expr).kind {
            ExprKind::Hole => "a `???` hole",
            ExprKind::Missing(_) => "source the parser could not read",
            ExprKind::Closure { .. } => {
                "a closure whose body reaches a `???` hole or a call nothing resolves"
            }
            ExprKind::Call { .. } | ExprKind::MethodCall { .. } => "a call nothing resolves",
            _ => "a value whose authority nothing resolves",
        };
        emit_with(
            self.budget,
            self.report,
            &mut self.diagnostics,
            "unknown-authority",
            span,
            || {
                let required = if allowed.is_free() {
                    copy_owned_text(self.budget, "an authority-free function")?
                } else {
                    let held = row_effects(self.budget, allowed)?;
                    let kept = self.world.effects.render_in(self.budget, &held)?;
                    held.retire_in(self.budget)?;
                    let text = format_owned_text(
                        self.budget,
                        format_args!("a function that uses at most {kept}"),
                    )?;
                    retire_text(self.budget, kept)?;
                    text
                };
                let message = format_text(
                    self.budget,
                    format_args!(
                        "this function value's authority is not known, because it comes from \
                         {source}, so it cannot flow where {required} is required"
                    ),
                )?;
                retire_text(self.budget, required)?;
                Ok(message)
            },
        )
    }

    pub(super) fn check_deterministic_scope(
        &mut self,
        expr: ExprId,
        found: &FnEffects,
    ) -> Result<(), CompilerError> {
        if !self.report {
            return self.budget.poll();
        }
        self.budget.work(2)?;
        let span = self.ast().expr(expr).span;
        if found.unknown {
            self.emit_text(
                "deterministic-unknown",
                span,
                "this deterministic scope reaches behavior the compiler cannot resolve",
            )?;
        }
        if found
            .facets
            .contains_in(self.budget, &BehaviorFacet::Terminate)?
        {
            self.emit_text(
                "deterministic-termination",
                span,
                "a deterministic scope cannot terminate the process",
            )?;
        }
        if found
            .facets
            .contains_in(self.budget, &BehaviorFacet::Nondeterministic)?
        {
            self.emit_text(
                "nondeterministic-scope",
                span,
                "this scope reaches nondeterministic behavior",
            )?;
        }
        let forbidden = forbidden_names(self.budget, self.world, found)?;
        self.budget.work(1)?;
        if !forbidden.is_empty() {
            emit_with(
                self.budget,
                self.report,
                &mut self.diagnostics,
                "deterministic-effect",
                span,
                || {
                    let names = join_names(self.budget, &forbidden, " or ")?;
                    let message = format_text(
                        self.budget,
                        format_args!("a deterministic scope cannot exercise {names} authority"),
                    )?;
                    retire_text(self.budget, names)?;
                    Ok(message)
                },
            )?;
        }
        retire_names(self.budget, forbidden)?;
        self.budget.poll()
    }

    fn report_span(&self, expr: ExprId) -> Result<Option<Span>, CompilerError> {
        if !self.report {
            self.budget.poll()?;
            return Ok(None);
        }
        self.budget.work(1)?;
        Ok(Some(self.ast().expr(expr).span))
    }

    fn emit_text(
        &mut self,
        code: &'static str,
        span: Span,
        text: &str,
    ) -> Result<(), CompilerError> {
        emit_with(
            self.budget,
            self.report,
            &mut self.diagnostics,
            code,
            span,
            || materialize::copy_text(self.budget, text),
        )
    }
}

pub(super) fn emit_with(
    budget: &dyn Budget,
    report: bool,
    output: &mut TransferredVec<Diagnostic>,
    code: &'static str,
    span: Span,
    message: impl FnOnce() -> Result<String, CompilerError>,
) -> Result<(), CompilerError> {
    if !report {
        return budget.poll();
    }
    output.try_push_with(budget, || {
        retire::prepare_diagnostic(budget, Severity::Error, code, span)?.try_create(message)
    })
}

pub(super) fn join_names(
    budget: &dyn Budget,
    names: &[&str],
    separator: &str,
) -> Result<String, CompilerError> {
    budget.work(1)?;
    let mut result = OwnedText::default();
    for (index, name) in names.iter().enumerate() {
        budget.work(2)?;
        if index != 0 {
            result.append(budget, separator)?;
        }
        result.append(budget, name)?;
    }
    budget.poll()?;
    Ok(result.into_inner())
}

pub(super) fn retire_names(budget: &dyn Budget, values: Vec<&str>) -> Result<(), CompilerError> {
    let retirement = retire_collection(budget, values.iter(), true, |_, _| Ok(()));
    drop(values);
    retirement
}

fn row_effects(budget: &dyn Budget, row: &EffectRow) -> Result<EffectSet, CompilerError> {
    let mut effects = EffectSet::new_in(budget)?;
    for &effect in row.effects() {
        budget.work(1)?;
        effects.insert_in(budget, effect)?;
    }
    Ok(effects)
}

fn forbidden_names<'world>(
    budget: &dyn Budget,
    world: &'world World,
    found: &FnEffects,
) -> Result<Vec<&'world str>, CompilerError> {
    budget.work(1)?;
    budget.nodes(1)?;
    Controlled(budget).prepay_retirement(1)?;
    let mut forbidden = Vec::new();
    let mut capacity = 0;
    let mut effects = found.ground.iter();
    loop {
        budget.work(1)?;
        let Some(effect) = effects.next() else {
            break;
        };
        budget.work(1)?;
        let path = world.effects.path(effect);
        if world.deterministically_forbidden_in(budget, path)? {
            budget.work(1)?;
            let required = forbidden
                .len()
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
            reserve_vec(budget, &mut forbidden, &mut capacity, required)?;
            Controlled(budget).prepay_retirement(1)?;
            forbidden.push(path);
        }
    }
    budget.poll()?;
    Ok(forbidden)
}

#[cfg(test)]
mod tests;
