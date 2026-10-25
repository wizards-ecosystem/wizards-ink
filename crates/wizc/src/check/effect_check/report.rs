use super::walker::Walker;
use super::{BehaviorFacet, FnEffects};
use crate::ast::ExprId;
use crate::check::transaction::retire::{self, TransferredVec};
use crate::check::types::materialize::{Controlled, Producer};
use crate::check::world::World;
use crate::compiler_control::materialize::{
    Budget, OwnedText, copy_owned_text, format_owned_text, format_text, reserve_vec,
    retire_collection,
};
use crate::compiler_control::{CompilerError, materialize};
use crate::diagnostics::{Diagnostic, Severity};
use crate::span::Span;

#[cfg(test)]
mod tests;

pub(super) use crate::compiler_control::materialize::retire_owned_text as retire_text;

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

fn forbidden_names<'a>(
    budget: &dyn Budget,
    world: &'a World,
    found: &FnEffects,
) -> Result<Vec<&'a str>, CompilerError> {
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

pub(super) fn retire_names(budget: &dyn Budget, values: Vec<&str>) -> Result<(), CompilerError> {
    let retirement = retire_collection(budget, values.iter(), true, |_, _| Ok(()));
    drop(values);
    retirement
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
        if !self.report {
            return self.budget.poll();
        }
        self.budget.work(1)?;
        let span = self.ast().expr(expr).span;
        emit_with(
            self.budget,
            true,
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
        beyond: &crate::check::effects::EffectSet,
        allowed: &crate::check::types::EffectRow,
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
            "escaping-effectful-fn",
            span,
            || {
                let extra = self.world.effects.render_in(self.budget, beyond)?;
                let mut held = crate::check::effects::EffectSet::new_in(self.budget)?;
                for &effect in allowed.effects() {
                    self.budget.work(1)?;
                    held.insert_in(self.budget, effect)?;
                }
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
        allowed: &crate::check::types::EffectRow,
    ) -> Result<(), CompilerError> {
        if !self.report {
            return self.budget.poll();
        }
        self.budget.work(1)?;
        let span = self.ast().expr(expr).span;
        let source = match &self.ast().expr(expr).kind {
            crate::ast::ExprKind::Hole => "a `???` hole",
            crate::ast::ExprKind::Missing(_) => "source the parser could not read",
            crate::ast::ExprKind::Closure { .. } => {
                "a closure whose body reaches a `???` hole or a call nothing resolves"
            }
            crate::ast::ExprKind::Call { .. } | crate::ast::ExprKind::MethodCall { .. } => {
                "a call nothing resolves"
            }
            _ => "a value whose authority nothing resolves",
        };
        emit_with(
            self.budget,
            true,
            &mut self.diagnostics,
            "unknown-authority",
            span,
            || {
                let required = if allowed.is_free() {
                    copy_owned_text(self.budget, "an authority-free function")?
                } else {
                    let mut held = crate::check::effects::EffectSet::new_in(self.budget)?;
                    for &effect in allowed.effects() {
                        self.budget.work(1)?;
                        held.insert_in(self.budget, effect)?;
                    }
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

    pub(super) fn refuse_initializer_authority(
        &mut self,
        expr: ExprId,
        constant: bool,
    ) -> Result<(), CompilerError> {
        self.budget.work(1)?;
        if self.effects.ground.is_empty() {
            return self.budget.poll();
        }
        let span = self.ast().expr(expr).span;
        emit_with(
            self.budget,
            self.report,
            &mut self.diagnostics,
            "const-expr",
            span,
            || {
                let clause = self
                    .world
                    .effects
                    .render_in(self.budget, &self.effects.ground)?;
                let message = if constant {
                    format_text(
                        self.budget,
                        format_args!(
                            "a constant is evaluated before anything runs, so it cannot use \
                             {clause}"
                        ),
                    )?
                } else {
                    format_text(
                        self.budget,
                        format_args!(
                            "a default argument is evaluated before the call, so it cannot use \
                             {clause}"
                        ),
                    )?
                };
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
        let forbidden = forbidden_names(self.budget, self.world, found)?;
        self.budget.work(1)?;
        if !forbidden.is_empty() {
            emit_with(
                self.budget,
                true,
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
}
