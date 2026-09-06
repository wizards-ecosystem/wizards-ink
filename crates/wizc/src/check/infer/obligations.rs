use crate::ast;
use crate::check::traits::{self, Trait, TraitSet};
use crate::check::transaction::retire::{Retirement, add};
use crate::check::transaction::{Append, Appended, ControlledSnapshot, Snapshot};
use crate::check::types::{ModuleId, Ty, Unifier, WithParams, display_in};
use crate::check::world::World;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{Budget, copy_text, format_text, reserve_vec, text_eq};
use crate::diagnostics::{Diagnostic, Severity};
use crate::span::Span;

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Requirement {
    Discarded,
    Interpolation(Option<ast::FormatSpec>),
    MapKey,
    SetElement,
    Bound { wanted: Trait, why: String },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    Discarded,
    Interpolation,
    HashMembership,
    Bounds,
}

impl Phase {
    pub(super) const FINALIZATION: [Self; 4] = [
        Self::Discarded,
        Self::Interpolation,
        Self::HashMembership,
        Self::Bounds,
    ];
}

impl Requirement {
    fn phase(&self) -> Phase {
        match self {
            Self::Discarded => Phase::Discarded,
            Self::Interpolation(_) => Phase::Interpolation,
            Self::MapKey | Self::SetElement => Phase::HashMembership,
            Self::Bound { .. } => Phase::Bounds,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Obligation {
    ty: Ty,
    span: Span,
    requirement: Requirement,
}

impl Retirement for Requirement {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        match self {
            Self::Bound { why, .. } => add(budget, 1, why.retirement_work_in(budget)?),
            _ => Ok(1),
        }
    }
}

impl Retirement for Obligation {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        let work = add(budget, 1, self.ty.retirement_work_in(budget)?)?;
        add(budget, work, self.requirement.retirement_work_in(budget)?)
    }
}

#[derive(Default, Debug, PartialEq)]
pub(super) struct Obligations(Append<Obligation>);

impl Snapshot<Obligations> for Appended {
    type Prepared = usize;
    type Saved = usize;

    fn prepare(value: &Obligations) -> Self::Prepared {
        Self::prepare(&value.0)
    }
    fn open(value: &mut Obligations, prepared: Self::Prepared) -> Self::Saved {
        Self::open(&mut value.0, prepared)
    }

    fn restore(value: &mut Obligations, saved: Self::Saved) {
        Self::restore(&mut value.0, saved);
    }
}

impl ControlledSnapshot<Obligations> for Appended {
    fn prepare_in(
        value: &Obligations,
        budget: &dyn Budget,
    ) -> Result<Self::Prepared, CompilerError> {
        Self::prepare_in(&value.0, budget)
    }

    fn settlement_work(
        value: &Obligations,
        saved: &usize,
        rollback: bool,
        budget: &dyn Budget,
    ) -> Result<u64, CompilerError> {
        Self::settlement_work(&value.0, saved, rollback, budget)
    }
}

impl Obligations {
    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    pub(super) fn push(
        &mut self,
        ty: Ty,
        span: Span,
        requirement: Requirement,
        budget: &dyn Budget,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        self.0.push_in(
            budget,
            capacity,
            Obligation {
                ty,
                span,
                requirement,
            },
        )?;
        Ok(())
    }

    pub(super) fn discard_lookup_bounds(
        &mut self,
        start: usize,
        budget: &dyn Budget,
    ) -> Result<(), CompilerError> {
        for obligation in &self.0[start..] {
            budget.work(1)?;
            assert!(matches!(obligation.requirement, Requirement::Bound { .. }));
        }
        Appended::restore(self, start);
        Ok(())
    }

    pub(super) fn accepts(
        &self,
        context: Context<'_>,
        start: usize,
        phase: Phase,
    ) -> Result<bool, CompilerError> {
        for obligation in &self.0[start..] {
            context.budget.work(1)?;
            if obligation.requirement.phase() == phase {
                for diagnostic in context.evaluate(obligation)? {
                    context.budget.work(1)?;
                    if diagnostic.severity == Severity::Error {
                        return Ok(false);
                    }
                }
            }
        }
        Ok(true)
    }

    pub(super) fn diagnostics(
        &self,
        context: Context<'_>,
        start: usize,
        phase: Phase,
    ) -> Result<Vec<Diagnostic>, CompilerError> {
        let mut diagnostics = Vec::new();
        let mut capacity = 0;
        for obligation in &self.0[start..] {
            context.budget.work(1)?;
            if obligation.requirement.phase() == phase {
                for diagnostic in context.evaluate(obligation)? {
                    context.append(&mut diagnostics, &mut capacity, diagnostic)?;
                }
            }
        }
        Ok(diagnostics)
    }
}

pub(super) struct Context<'a> {
    pub(super) budget: &'a dyn Budget,
    pub(super) world: &'a World,
    pub(super) module: ModuleId,
    pub(super) unifier: &'a Unifier,
    pub(super) bounds: &'a [TraitSet],
    pub(super) names: &'a [String],
}

pub(super) fn may_discard(ty: &Ty) -> bool {
    ty.is_unit() || matches!(ty, Ty::Never | Ty::Error)
}

impl Context<'_> {
    fn error(
        &self,
        code: &'static str,
        span: Span,
        message: String,
    ) -> Result<Diagnostic, CompilerError> {
        crate::compiler_control::diagnostics::new(
            self.budget,
            Severity::Error,
            code,
            span,
            format_args!("{message}"),
        )
    }

    fn append(
        &self,
        output: &mut Vec<Diagnostic>,
        capacity: &mut u64,
        value: Diagnostic,
    ) -> Result<(), CompilerError> {
        self.budget.work(1)?;
        let required = output
            .len()
            .checked_add(1)
            .ok_or_else(|| self.budget.overflow_error())?;
        reserve_vec(self.budget, output, capacity, required)?;
        output.push(value);
        Ok(())
    }

    fn evaluate(&self, obligation: &Obligation) -> Result<Vec<Diagnostic>, CompilerError> {
        self.budget.work(1)?;
        let ty = self.unifier.resolve_in(&obligation.ty, self.budget)?;
        let span = obligation.span;
        let mut diagnostics = Vec::new();
        let mut capacity = 0;
        match &obligation.requirement {
            Requirement::Discarded => {
                if !may_discard(&ty) {
                    let shown = display_in(&ty, self.world, self.budget)?;
                    self.append(&mut diagnostics, &mut capacity, self.error(
                        "unused-result",
                        span,
                        format_text(self.budget, format_args!(
                            "this {shown} value is unused — a discarded value is written `let _ = ...`{}",
                            if self.world.holds_resource_in(self.budget, &obligation.ty)? {
                                ", except a resource, which has to be consumed"
                            } else {
                                ""
                            }
                        ))?,
                    )?)?;
                }
            }
            Requirement::Interpolation(format) => {
                if !traits::holds_from_in(
                    self.budget,
                    self.world,
                    self.module,
                    &ty,
                    Trait::Show,
                    self.bounds,
                )? {
                    let shown = display_in(&ty, self.world, self.budget)?;
                    let culprit = match traits::blame_from_in(
                        self.budget,
                        self.world,
                        self.module,
                        &ty,
                        Trait::Show,
                        self.bounds,
                    )? {
                        Some(ty) => ty,
                        None => ty.copy_in(self.budget)?,
                    };
                    let blamed = display_in(&culprit, self.world, self.budget)?;
                    let message = if matches!(culprit, Ty::Param(_)) {
                        format_text(
                            self.budget,
                            format_args!(
                                "`{shown}` has no text form — `{blamed}` is a type parameter without a `Show` bound"
                            ),
                        )?
                    } else if text_eq(self.budget, &blamed, &shown)? {
                        format_text(self.budget, format_args!("`{shown}` has no text form"))?
                    } else {
                        format_text(
                            self.budget,
                            format_args!(
                                "`{shown}` has no text form — `{blamed}` inside it has none"
                            ),
                        )?
                    };
                    self.append(
                        &mut diagnostics,
                        &mut capacity,
                        self.error("not-displayable", span, message)?,
                    )?;
                }
                if let Some(spec) = format
                    && let Some(diagnostic) = self.check_format(&ty, spec, span)?
                {
                    self.append(&mut diagnostics, &mut capacity, diagnostic)?;
                }
            }
            Requirement::MapKey => self.world.require_hashable_key(
                self.module,
                &ty,
                self.bounds,
                self.names,
                span,
                &mut diagnostics,
            ),
            Requirement::SetElement => self.world.require_hashable_set_element(
                self.module,
                &ty,
                self.bounds,
                self.names,
                span,
                &mut diagnostics,
            ),
            Requirement::Bound { wanted, why } => {
                if traits::holds_from_in(
                    self.budget,
                    self.world,
                    self.module,
                    &ty,
                    *wanted,
                    self.bounds,
                )? {
                    return Ok(diagnostics);
                }
                let culprit = match traits::blame_from_in(
                    self.budget,
                    self.world,
                    self.module,
                    &ty,
                    *wanted,
                    self.bounds,
                )? {
                    Some(ty) => ty,
                    None => ty.copy_in(self.budget)?,
                };
                let named = WithParams {
                    names: self.world,
                    params: self.names,
                };
                let shown = display_in(&ty, &named, self.budget)?;
                let blamed = display_in(&culprit, &named, self.budget)?;
                let detail = match culprit {
                    Ty::Param(_) => {
                        let wanted = wanted.name();
                        let article = if wanted.starts_with(['A', 'E', 'I', 'O', 'U']) {
                            "an"
                        } else {
                            "a"
                        };
                        format_text(
                            self.budget,
                            format_args!(
                                "`{blamed}` is a type parameter without {article} `{wanted}` bound"
                            ),
                        )?
                    }
                    Ty::Float if *wanted == Trait::Hash => {
                        copy_text(self.budget, "`Float` is deliberately not hashable")?
                    }
                    Ty::Fn(..) => {
                        format_text(self.budget, format_args!("`{blamed}` is a function"))?
                    }
                    _ => format_text(self.budget, format_args!("`{blamed}` does not"))?,
                };
                let requirement = wanted.requirement();
                self.append(
                    &mut diagnostics,
                    &mut capacity,
                    self.error(
                        "missing-bound",
                        span,
                        format_text(
                            self.budget,
                            format_args!(
                                "`{shown}` must {requirement} here — {why} — but {detail}"
                            ),
                        )?,
                    )?,
                )?;
            }
        }
        Ok(diagnostics)
    }

    fn check_format(
        &self,
        ty: &Ty,
        spec: &ast::FormatSpec,
        span: Span,
    ) -> Result<Option<Diagnostic>, CompilerError> {
        self.budget.work(1)?;
        let is_int = matches!(ty, Ty::Int);
        let is_float = matches!(ty, Ty::Float);
        let is_num = is_int || is_float;
        if matches!(ty, Ty::Error) {
            return Ok(None);
        }
        let shown = display_in(ty, self.world, self.budget)?;
        // Report the first incompatible format rule once.
        let wrong = match spec.kind {
            Some(ast::FmtKind::HexLower | ast::FmtKind::HexUpper | ast::FmtKind::Binary)
                if !is_int =>
            {
                format_text(
                    self.budget,
                    format_args!("hex and binary formats need Int — this is {shown}"),
                )?
            }
            Some(ast::FmtKind::Scientific | ast::FmtKind::Percent) if !is_float => format_text(
                self.budget,
                format_args!("`e` and `%` formats need Float — this is {shown}"),
            )?,
            Some(kind)
                if spec.comma
                    && matches!(
                        kind,
                        ast::FmtKind::HexLower
                            | ast::FmtKind::HexUpper
                            | ast::FmtKind::Binary
                            | ast::FmtKind::Scientific
                    ) =>
            {
                copy_text(
                    self.budget,
                    "`,` groups thousands, which base 16, base 2 and an exponent do not have",
                )?
            }
            _ if spec.precision.is_some() && !is_float => format_text(
                self.budget,
                format_args!("`.N` fixes decimal digits on Float — this is {shown}"),
            )?,
            _ if (spec.comma || spec.plus || spec.zero) && !is_num => format_text(
                self.budget,
                format_args!("`,`, `+`, and zero-padding are numeric — this is {shown}"),
            )?,
            _ => return Ok(None),
        };
        Ok(Some(self.error("bad-format-for-type", span, wrong)?))
    }
}
