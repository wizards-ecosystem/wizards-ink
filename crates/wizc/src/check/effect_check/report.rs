use super::walker::Walker;
use super::{BehaviorFacet, FnEffects};
use crate::ast::ExprId;
use crate::compiler_control::diagnostics;
use crate::compiler_control::materialize::{Budget, append_text, format_text, reserve_vec};
use crate::compiler_control::{CompilerError, materialize};
use crate::diagnostics::{Diagnostic, Severity};
use crate::span::Span;

#[cfg(test)]
mod tests;

pub(super) fn emit_with(
    budget: &dyn Budget,
    report: bool,
    output: &mut Vec<Diagnostic>,
    capacity: &mut u64,
    code: &'static str,
    span: Span,
    message: impl FnOnce() -> Result<String, CompilerError>,
) -> Result<(), CompilerError> {
    if !report {
        return budget.poll();
    }
    let diagnostic = diagnostics::new_with(budget, Severity::Error, code, span, message)?;
    budget.work(1)?;
    let required = output
        .len()
        .checked_add(1)
        .ok_or_else(|| budget.overflow_error())?;
    reserve_vec(budget, output, capacity, required)?;
    output.push(diagnostic);
    Ok(())
}

pub(super) fn join_names(
    budget: &dyn Budget,
    names: &[&str],
    separator: &str,
) -> Result<String, CompilerError> {
    budget.work(1)?;
    let mut result = String::new();
    let mut capacity = 0;
    for (index, name) in names.iter().enumerate() {
        budget.work(2)?;
        if index != 0 {
            append_text(budget, &mut result, &mut capacity, separator)?;
        }
        append_text(budget, &mut result, &mut capacity, name)?;
    }
    budget.poll()?;
    Ok(result)
}

pub(super) fn retire_text(budget: &dyn Budget, value: String) -> Result<(), CompilerError> {
    budget.work(2)?;
    drop(value);
    Ok(())
}

pub(super) fn retire_names(budget: &dyn Budget, values: Vec<&str>) -> Result<(), CompilerError> {
    budget.work(1)?;
    let count = u64::try_from(values.len()).map_err(|_| budget.overflow_error())?;
    budget.work(count)?;
    budget.work(
        count
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?,
    )?;
    drop(values);
    Ok(())
}

impl Walker<'_> {
    pub(super) fn report_polymorphic(
        &mut self,
        expr: ExprId,
        name: &str,
        cleanup: bool,
    ) -> Result<(), CompilerError> {
        if !self.report {
            return self.budget.poll();
        }
        self.budget.work(1)?;
        let span = self.ast().expr(expr).span;
        emit_with(
            self.budget,
            true,
            &mut self.diagnostics,
            &mut self.diagnostics_capacity,
            "effect-polymorphic-value",
            span,
            || {
                self.budget.work(1)?;
                if cleanup {
                    format_text(
                        self.budget,
                        format_args!(
                            "`{name}` forwards parameter-dependent cleanup effects, so it cannot \
                         be used as a value — call it here, or wrap it in a closure"
                        ),
                    )
                } else {
                    format_text(
                        self.budget,
                        format_args!(
                            "`{name}` forwards parameter-dependent effects, so it cannot \
                         be used as a value — call it directly, or wrap it in a closure"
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
        if !self.report {
            return self.budget.poll();
        }
        self.budget.work(1)?;
        let span = self.ast().expr(expr).span;
        emit_with(
            self.budget,
            true,
            &mut self.diagnostics,
            &mut self.diagnostics_capacity,
            "escaping-effectful-fn",
            span,
            || {
                let clause = self.world.effects.render_in(self.budget, &found.ground)?;
                self.budget.work(1)?;
                let what = if clause.is_empty() {
                    materialize::copy_text(self.budget, "forwards a parameter's effects")?
                } else {
                    format_text(self.budget, format_args!("uses {clause}"))?
                };
                let message = format_text(
                    self.budget,
                    format_args!(
                        "this function value {what}, so it cannot be stored or returned — a bare \
                     `fn` type in data means authority-free, and effect rows in types arrive in v0.3"
                    ),
                )?;
                retire_text(self.budget, what)?;
                retire_text(self.budget, clause)?;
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
            emit_with(
                self.budget,
                true,
                &mut self.diagnostics,
                &mut self.diagnostics_capacity,
                "deterministic-unknown",
                span,
                || {
                    materialize::copy_text(
                        self.budget,
                        "this deterministic scope reaches behavior the compiler cannot resolve",
                    )
                },
            )?;
        }
        if found
            .facets
            .contains_in(self.budget, &BehaviorFacet::Terminate)?
        {
            emit_with(
                self.budget,
                true,
                &mut self.diagnostics,
                &mut self.diagnostics_capacity,
                "deterministic-termination",
                span,
                || {
                    materialize::copy_text(
                        self.budget,
                        "a deterministic scope cannot terminate the process",
                    )
                },
            )?;
        }
        if found
            .facets
            .contains_in(self.budget, &BehaviorFacet::Nondeterministic)?
        {
            emit_with(
                self.budget,
                true,
                &mut self.diagnostics,
                &mut self.diagnostics_capacity,
                "nondeterministic-scope",
                span,
                || {
                    materialize::copy_text(
                        self.budget,
                        "this scope reaches nondeterministic behavior",
                    )
                },
            )?;
        }
        self.budget.work(1)?;
        self.budget.nodes(1)?;
        let mut forbidden = Vec::new();
        let mut capacity = 0;
        let mut effects = found.ground.iter();
        loop {
            self.budget.work(1)?;
            let Some(effect) = effects.next() else { break };
            self.budget.work(1)?;
            let path = self.world.effects.path(effect);
            if self
                .world
                .deterministically_forbidden_in(self.budget, path)?
            {
                self.budget.work(1)?;
                let required = forbidden
                    .len()
                    .checked_add(1)
                    .ok_or_else(|| self.budget.overflow_error())?;
                reserve_vec(self.budget, &mut forbidden, &mut capacity, required)?;
                forbidden.push(path);
            }
        }
        self.budget.work(1)?;
        if !forbidden.is_empty() {
            emit_with(
                self.budget,
                true,
                &mut self.diagnostics,
                &mut self.diagnostics_capacity,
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
}
