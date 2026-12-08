pub(super) use crate::compiler_control::materialize::retire_owned_text as retire_text;

use crate::ast::ExprKind;
use crate::check::linear::Refusal;
use crate::check::transaction::retire::{self, TransferredVec};
use crate::check::types::EffectRow;
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    PrepaidTextBuffer, copy_prepaid_text, copy_text, format_prepaid_text, format_text,
    retire_collection,
};
use crate::diagnostics::{Diagnostic, Severity};
use wizir::ids::ExprId;
use wizir::span::Span;

use super::walker::Walk;
use super::{EffectSet, FnEffects};

impl Walk<'_> {
    pub(super) fn report_parking_callback(&mut self, expr: ExprId) -> Result<(), CompilerError> {
        self.emit_at(expr, "callback-suspends", || {
            let what = match &self.ast.expr(expr).kind {
                ExprKind::Name(name) => format_text(self.budget, format_args!("`{name}`"))?,
                ExprKind::Closure { .. } => copy_text(self.budget, "this closure")?,
                _ => copy_text(self.budget, "this callable")?,
            };
            let message = format_text(
                self.budget,
                format_args!(
                    "{what} may suspend, and a foreign call enters Wizzy without a scheduler \
                     turn: a callback never parks"
                ),
            )?;
            retire_text(self.budget, what)?;
            Ok(message)
        })
    }

    pub(super) fn report_polymorphic(
        &mut self,
        expr: ExprId,
        name: &str,
        cleanup: bool,
    ) -> Result<(), CompilerError> {
        self.emit_at(expr, "effect-polymorphic-value", || {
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
        })
    }

    pub(super) fn report_escape(
        &mut self,
        expr: ExprId,
        found: &FnEffects,
    ) -> Result<(), CompilerError> {
        self.emit_at(expr, "escaping-effectful-fn", || {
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
        })
    }

    pub(super) fn report_beyond_row(
        &mut self,
        expr: ExprId,
        beyond: &EffectSet,
        allowed: &EffectRow,
    ) -> Result<(), CompilerError> {
        self.emit_at(expr, "escaping-effectful-fn", || {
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
        })
    }

    pub(super) fn report_held(
        &mut self,
        expr: ExprId,
        name: ExprId,
        refusal: Refusal,
    ) -> Result<(), CompilerError> {
        self.emit_at(expr, "capability-crossing", || {
            let ExprKind::Name(name) = &self.ast.expr(name).kind else {
                unreachable!("a crossing clause refuses a name")
            };
            match refusal {
                Refusal::Capability => format_text(
                    self.budget,
                    format_args!(
                        "this function value holds `{name}`, a capability, but a function type \
                         with no `uses` holds none: delegate it first and hand over the value, \
                         as `let handed = delegate({name})`, pass `{name}` in as a parameter, or \
                         write the authority it is for into the type with `uses`"
                    ),
                ),
                Refusal::Bound => format_text(
                    self.budget,
                    format_args!(
                        "this function value holds `{name}`, whose type parameter has no \
                         `Transfer` bound and so may be a capability, but a function type with no \
                         `uses` holds none: write `: Transfer` on the parameter, or pass `{name}` \
                         in as a parameter"
                    ),
                ),
                Refusal::Function => format_text(
                    self.budget,
                    format_args!(
                        "this function value holds `{name}`, a function value that may hold a \
                         capability, but a function type with no `uses` holds none: pass `{name}` \
                         in as a parameter, or give the type a `uses` clause"
                    ),
                ),
            }
        })
    }

    pub(super) fn report_unknown_row(
        &mut self,
        expr: ExprId,
        allowed: &EffectRow,
    ) -> Result<(), CompilerError> {
        self.emit_at(expr, "unknown-authority", || {
            let source = unknown_authority_source(&self.ast.expr(expr).kind);
            let required = if allowed.is_free() {
                copy_prepaid_text(self.budget, "an authority-free function")?
            } else {
                let held = row_effects(self.budget, allowed)?;
                let kept = self.world.effects.render_in(self.budget, &held)?;
                held.retire_in(self.budget)?;
                let text = format_prepaid_text(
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
        })
    }

    fn emit_at(
        &mut self,
        expr: ExprId,
        code: &'static str,
        message: impl FnOnce() -> Result<String, CompilerError>,
    ) -> Result<(), CompilerError> {
        let Some(span) = self.report_span(expr)? else {
            return Ok(());
        };
        emit_with(
            self.budget,
            self.report,
            &mut self.diagnostics,
            code,
            span,
            message,
        )
    }

    fn report_span(&self, expr: ExprId) -> Result<Option<Span>, CompilerError> {
        if !self.report {
            self.budget.poll()?;
            return Ok(None);
        }
        self.budget.work(1)?;
        Ok(Some(self.ast.expr(expr).span))
    }
}

pub(super) fn join_names(
    budget: &dyn Budget,
    names: &[&str],
    separator: &str,
) -> Result<String, CompilerError> {
    budget.work(1)?;
    let mut joined = PrepaidTextBuffer::default();
    for (index, name) in names.iter().enumerate() {
        budget.work(2)?;
        if index != 0 {
            joined.append(budget, separator)?;
        }
        joined.append(budget, name)?;
    }
    budget.poll()?;
    Ok(joined.into_inner())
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

fn unknown_authority_source(kind: &ExprKind) -> &'static str {
    match kind {
        ExprKind::Hole => "a `???` hole",
        ExprKind::Missing(_) => "source the parser could not read",
        ExprKind::Closure { .. } => {
            "a closure whose body reaches a `???` hole or a call nothing resolves"
        }
        ExprKind::Call { .. } | ExprKind::MethodCall { .. } => "a call nothing resolves",
        _ => "a value whose authority nothing resolves",
    }
}

fn emit_with(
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
