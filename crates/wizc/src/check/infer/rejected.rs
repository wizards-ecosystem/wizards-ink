use crate::ast;
use crate::check::MarkedName;
use crate::check::traits::TraitSet;
use crate::check::transaction::{Append, Appended, ControlledSnapshot, Snapshot, retire};
use crate::check::types::Ty;
use crate::check::world::BoundWitness;
use crate::compiler_control::materialize::text_eq;
use wizir::ids::ExprId;
use wizir::span::Span;

use super::obligations::{Obligations, Phase};
use super::{CheckResult, Checker, Resolved, materialize, resources};

pub(super) struct RejectedFrame {
    pub(super) names: Vec<String>,
    pub(super) bounds: Vec<TraitSet>,
    pub(super) witnesses: Option<Vec<BoundWitness>>,
    pub(super) obligations: usize,
    pub(super) conversions: usize,
    pub(super) row_checks: usize,
    pub(super) audit: usize,
    pub(super) holes_found: usize,
    pub(super) hole_roots: usize,
    pub(super) const_mode: bool,
    pub(super) scope_depth: u32,
}

impl Checker<'_> {
    pub(super) fn settle_rejected_frame(&mut self, frame: &RejectedFrame) -> CheckResult<()> {
        while self.conversions.len() > frame.conversions {
            self.budget.work(1)?;
            let conversion = self.conversions.pop().expect("a rejected-body conversion");
            self.settle_conversion(conversion)?;
        }
        while self.row_checks.len() > frame.row_checks {
            self.budget.work(1)?;
            let check = self.row_checks.pop().expect("a rejected-body row check");
            self.settle_row_check(&check)?;
        }
        self.publish_holes(frame.holes_found)?;
        self.settle_hole_owed(frame.holes_found, frame.hole_roots)?;
        for index in frame.audit..self.audit.len() {
            self.budget.work(1)?;
            let (span, ty) = &self.audit[index];
            let span = *span;
            let ty = self.copy_ty(ty)?;
            if !self.is_resolved(&ty)? {
                self.error(
                    "cannot-infer",
                    span,
                    "the type here can't be inferred: annotate it",
                )?;
                self.mark(&ty)?;
            }
            retire::finish(self.budget, ty, Ok(()))?;
        }
        for phase in Phase::FINALIZATION {
            self.budget.work(1)?;
            let diagnostics = self.obligations.diagnostics(
                self.obligation_context(),
                frame.obligations,
                phase,
            )?;
            self.extend_diagnostics(diagnostics)?;
        }
        let work = <Appended as ControlledSnapshot<Obligations>>::settlement_work(
            self.budget,
            &self.obligations,
            &frame.obligations,
            true,
        )?;
        self.budget.work(work)?;
        Appended::restore(&mut self.obligations, frame.obligations);
        let work = <Appended as ControlledSnapshot<Append<(Span, Ty)>>>::settlement_work(
            self.budget,
            &self.audit,
            &frame.audit,
            true,
        )?;
        self.budget.work(work)?;
        Appended::restore(&mut self.audit, frame.audit);
        let work = <Appended as ControlledSnapshot<Append<(ExprId, Ty)>>>::settlement_work(
            self.budget,
            &self.holes_found,
            &frame.holes_found,
            true,
        )?;
        self.budget.work(work)?;
        Appended::restore(&mut self.holes_found, frame.holes_found);
        Ok(())
    }

    pub(super) fn active_witnesses(&self) -> &[BoundWitness] {
        self.recovery_witnesses.as_deref().unwrap_or(self.witnesses)
    }

    pub(super) fn recovery_boundary(&self) -> Option<Span> {
        self.bodies.last().and_then(|body| body.recovery)
    }

    pub(super) fn insert_marked_name(&mut self, expr: ExprId, mark: MarkedName) -> CheckResult<()> {
        self.tables.insert_in(
            |tables| &mut tables.marked_names,
            expr,
            mark,
            self.budget,
            &mut self.resources.tables,
            &self.table_storage.marked_names,
        )
    }

    pub(super) fn resolve_marked_local(&self, name: &str) -> CheckResult<Option<Resolved>> {
        let Some(top) = self.bodies.len().checked_sub(1) else {
            return Ok(None);
        };
        for level in (0..=top).rev() {
            self.budget.work(1)?;
            for scope in self.bodies[level].scopes.iter().rev() {
                self.budget.work(1)?;
                for (bound, binding) in scope.iter().rev() {
                    self.budget.work(1)?;
                    if text_eq(self.budget, bound, name)? {
                        return self.marked_binding(binding, level, level == top);
                    }
                }
            }
        }
        Ok(None)
    }

    pub(super) fn bind_rejected_name(
        &mut self,
        name: &ast::Name,
        boundary: Span,
    ) -> CheckResult<()> {
        if self.binding_exists(&name.text)? {
            self.error(
                "duplicate-binding",
                name.span,
                format_args!(
                    "`{}` is already defined in this scope: shadowing needs a new scope",
                    name.text
                ),
            )?;
        }
        self.push_scope_binding(
            &name.text,
            resources::ScopeBinding::Marked(MarkedName {
                declaration: name.span,
                boundary,
            }),
        )
    }

    fn marked_binding(
        &self,
        binding: &resources::ScopeBinding,
        level: usize,
        current_body: bool,
    ) -> CheckResult<Option<Resolved>> {
        let slot = match binding {
            resources::ScopeBinding::Marked(mark) => {
                return Ok(Some(Resolved::MarkedLocal(
                    *mark,
                    materialize::error_type(self.budget)?,
                )));
            }
            resources::ScopeBinding::Local(slot) => *slot,
        };
        if current_body {
            return Ok(None);
        }
        let Some(boundary) = self.recovery_boundary() else {
            return Ok(None);
        };
        let local = &self.bodies[level].locals[slot as usize];
        let declaration =
            self.tables.bindings[local.binding.expect("a scoped local has a binding")].declaration;
        Ok(Some(Resolved::MarkedLocal(
            MarkedName {
                declaration,
                boundary,
            },
            self.resolve(&local.ty)?,
        )))
    }
}
