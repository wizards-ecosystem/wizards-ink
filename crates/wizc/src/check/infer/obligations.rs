use std::collections::BTreeSet;

use crate::ast;
use crate::check::traits::{self, Trait};
use crate::check::transaction::{Append, Appended, Snapshot};
use crate::check::types::{ModuleId, Ty, Unifier, WithParams, display};
use crate::check::world::World;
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

#[derive(Default, Debug, PartialEq)]
pub(super) struct Obligations(Append<Obligation>);

impl Snapshot<Obligations> for Appended {
    type Saved = usize;

    fn save(value: &mut Obligations) -> Self::Saved {
        Self::save(&mut value.0)
    }

    fn restore(value: &mut Obligations, saved: Self::Saved) {
        Self::restore(&mut value.0, saved);
    }
}

impl Obligations {
    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    pub(super) fn push(&mut self, ty: Ty, span: Span, requirement: Requirement) {
        self.0.push(Obligation {
            ty,
            span,
            requirement,
        });
    }

    pub(super) fn discard_lookup_bounds(&mut self, start: usize) {
        assert!(
            self.0[start..]
                .iter()
                .all(|obligation| { matches!(obligation.requirement, Requirement::Bound { .. }) })
        );
        Appended::restore(self, start);
    }

    fn pending(&self, start: usize, phase: Phase) -> impl Iterator<Item = &Obligation> {
        self.0[start..]
            .iter()
            .filter(move |obligation| obligation.requirement.phase() == phase)
    }

    pub(super) fn accepts(&self, context: Context<'_>, start: usize, phase: Phase) -> bool {
        self.pending(start, phase).all(|obligation| {
            context
                .evaluate(obligation)
                .iter()
                .all(|diagnostic| diagnostic.severity != Severity::Error)
        })
    }

    pub(super) fn diagnostics(
        &self,
        context: Context<'_>,
        start: usize,
        phase: Phase,
    ) -> Vec<Diagnostic> {
        self.pending(start, phase)
            .flat_map(|obligation| context.evaluate(obligation))
            .collect()
    }
}

pub(super) struct Context<'a> {
    pub(super) world: &'a World,
    pub(super) module: ModuleId,
    pub(super) unifier: &'a Unifier,
    pub(super) bounds: &'a [BTreeSet<Trait>],
    pub(super) names: &'a [String],
}

pub(super) fn may_discard(ty: &Ty) -> bool {
    ty.is_unit() || matches!(ty, Ty::Never | Ty::Error)
}

impl Context<'_> {
    fn evaluate(&self, obligation: &Obligation) -> Vec<Diagnostic> {
        let ty = self.unifier.resolve(&obligation.ty);
        let span = obligation.span;
        let mut diagnostics = Vec::new();
        match &obligation.requirement {
            Requirement::Discarded => {
                if !may_discard(&ty) {
                    let shown = display(&ty, self.world);
                    diagnostics.push(Diagnostic::error(
                        "unused-result",
                        span,
                        format!(
                            "this {shown} value is unused — a discarded value is written `let _ = ...`{}",
                            if self.world.holds_resource(&obligation.ty) {
                                ", except a resource, which has to be consumed"
                            } else {
                                ""
                            }
                        ),
                    ));
                }
            }
            Requirement::Interpolation(format) => {
                if !traits::holds_from(self.world, self.module, &ty, Trait::Show, self.bounds) {
                    let shown = display(&ty, self.world);
                    let culprit =
                        traits::blame_from(self.world, self.module, &ty, Trait::Show, self.bounds)
                            .unwrap_or_else(|| ty.clone());
                    let blamed = display(&culprit, self.world);
                    let message = if matches!(culprit, Ty::Param(_)) {
                        format!(
                            "`{shown}` has no text form — `{blamed}` is a type parameter without a `Show` bound"
                        )
                    } else if blamed == shown {
                        format!("`{shown}` has no text form")
                    } else {
                        format!("`{shown}` has no text form — `{blamed}` inside it has none")
                    };
                    diagnostics.push(Diagnostic::error("not-displayable", span, message));
                }
                if let Some(spec) = format
                    && let Some(diagnostic) = self.check_format(&ty, spec, span)
                {
                    diagnostics.push(diagnostic);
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
                if traits::holds_from(self.world, self.module, &ty, *wanted, self.bounds) {
                    return diagnostics;
                }
                let culprit =
                    traits::blame_from(self.world, self.module, &ty, *wanted, self.bounds)
                        .unwrap_or_else(|| ty.clone());
                let named = WithParams {
                    names: self.world,
                    params: self.names,
                };
                let shown = display(&ty, &named);
                let blamed = display(&culprit, &named);
                let detail = match culprit {
                    Ty::Param(_) => {
                        let wanted = wanted.name();
                        let article = if wanted.starts_with(['A', 'E', 'I', 'O', 'U']) {
                            "an"
                        } else {
                            "a"
                        };
                        format!("`{blamed}` is a type parameter without {article} `{wanted}` bound")
                    }
                    Ty::Float if *wanted == Trait::Hash => {
                        "`Float` is deliberately not hashable".to_string()
                    }
                    Ty::Fn(..) => format!("`{blamed}` is a function"),
                    _ => format!("`{blamed}` does not"),
                };
                let requirement = wanted.requirement();
                diagnostics.push(Diagnostic::error(
                    "missing-bound",
                    span,
                    format!("`{shown}` must {requirement} here — {why} — but {detail}"),
                ));
            }
        }
        diagnostics
    }

    fn check_format(&self, ty: &Ty, spec: &ast::FormatSpec, span: Span) -> Option<Diagnostic> {
        let is_int = matches!(ty, Ty::Int);
        let is_float = matches!(ty, Ty::Float);
        let is_num = is_int || is_float;
        if matches!(ty, Ty::Error) {
            return None;
        }
        let shown = display(ty, self.world);
        // Report the first incompatible format rule once.
        let wrong = match spec.kind {
            Some(ast::FmtKind::HexLower | ast::FmtKind::HexUpper | ast::FmtKind::Binary)
                if !is_int =>
            {
                format!("hex and binary formats need Int — this is {shown}")
            }
            Some(ast::FmtKind::Scientific | ast::FmtKind::Percent) if !is_float => {
                format!("`e` and `%` formats need Float — this is {shown}")
            }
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
                "`,` groups thousands, which base 16, base 2 and an exponent do not have"
                    .to_string()
            }
            _ if spec.precision.is_some() && !is_float => {
                format!("`.N` fixes decimal digits on Float — this is {shown}")
            }
            _ if (spec.comma || spec.plus || spec.zero) && !is_num => {
                format!("`,`, `+`, and zero-padding are numeric — this is {shown}")
            }
            _ => return None,
        };
        Some(Diagnostic::error("bad-format-for-type", span, wrong))
    }
}
