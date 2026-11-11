//! A capability crosses into a spawned task only as `delegate(...)` ([ADR-0184]).

use crate::ast::{ExprId, ExprKind};
use crate::check::world::{CLOCK, CONSOLE, CapOp, DIR, REVOKER, SOURCE, VARS};
use crate::check::{CallTarget, NameRes};
use crate::span::Span;

use super::sends::Question;
use super::storage::Result;
use super::{Walk, owned_vec, pop_scalar, push_scalar};

impl Walk<'_> {
    pub(super) fn refuse_bare_capabilities(&mut self, body: ExprId) -> Result<()> {
        let mut pending: Vec<ExprId> = owned_vec(self.budget)?;
        let mut capacity = 0;
        let mut delegated: Vec<ExprId> = owned_vec(self.budget)?;
        let mut delegated_capacity = 0;
        let mut captured: Vec<ExprId> = owned_vec(self.budget)?;
        let mut captured_capacity = 0;
        push_scalar(self.budget, &mut pending, &mut capacity, || body)?;
        while let Some(expr) = pop_scalar(self.budget, &mut pending)? {
            if let ExprKind::Call { args, .. } = self.expr_kind(expr)?
                && self.delegates(expr)?
            {
                for arg in args {
                    push_scalar(self.budget, &mut delegated, &mut delegated_capacity, || {
                        arg.value
                    })?;
                }
            }
            if matches!(self.expr_kind(expr)?, ExprKind::Name(_))
                && self.is_captured_capability(expr)?
            {
                push_scalar(self.budget, &mut captured, &mut captured_capacity, || expr)?;
            }
            for child in self.ast.expression_children_in(self.budget, expr)? {
                push_scalar(self.budget, &mut pending, &mut capacity, || child)?;
            }
        }
        for expr in captured {
            self.budget.work(1)?;
            if delegated.contains(&expr) {
                continue;
            }
            let span: Span = self.expr_span(expr)?;
            self.report_fixit(
                "capability-crossing",
                span,
                "a capability crosses into a spawned task only inside `Delegated`",
                "write `delegate(...)` around it where the task takes it",
            )?;
        }
        Ok(())
    }

    fn delegates(&self, call: ExprId) -> Result<bool> {
        self.budget.lookup(4)?;
        let Some(resolution) = self.tables.call_resolutions.get(&call) else {
            return Ok(false);
        };
        Ok(match resolution.target {
            CallTarget::Builtin(id) => matches!(
                self.world.builtin(id).kind,
                crate::check::world::Builtin::Cap(CapOp::Delegate)
            ),
            _ => false,
        })
    }

    pub(super) fn holds_authority(&self, id: crate::check::types::StructId) -> bool {
        id == self.world.caps || [DIR, VARS, CLOCK, SOURCE, CONSOLE, REVOKER].contains(&id)
    }

    fn is_captured_capability(&self, expr: ExprId) -> Result<bool> {
        self.budget.lookup(4)?;
        if !matches!(
            self.tables.name_resolutions.get(&expr),
            Some(NameRes::Capture(_))
        ) {
            return Ok(false);
        }
        self.budget.lookup(4)?;
        match self.tables.expr_tys.get(&expr) {
            Some(ty) => self.scan_type(ty, Question::Capability),
            None => Ok(false),
        }
    }
}
