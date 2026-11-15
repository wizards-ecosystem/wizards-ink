//! A capability crosses into a spawned task only as `delegate(...)` ([ADR-0184]).

use crate::ast::{ExprId, ExprKind, PatId};
use crate::check::transaction::retire;
use crate::check::types::Ty;
use crate::check::world::CapOp;
use crate::check::{CallTarget, CaptureSource, NameRes, PatRes};
use crate::span::Span;

use super::sends::Question;
use super::storage::Result;
use super::{Walk, owned_vec, pop_scalar, push_scalar};

impl Walk<'_> {
    pub(super) fn refuse_bare_capabilities(
        &mut self,
        thunk: ExprId,
        body: ExprId,
        supervised: bool,
    ) -> Result<()> {
        let mut pending: Vec<ExprId> = owned_vec(self.budget)?;
        let mut capacity = 0;
        let mut delegated: Vec<ExprId> = owned_vec(self.budget)?;
        let mut delegated_capacity = 0;
        let mut captured: Vec<ExprId> = owned_vec(self.budget)?;
        let mut captured_capacity = 0;
        let mut functions: Vec<ExprId> = owned_vec(self.budget)?;
        let mut function_capacity = 0;
        let mut nested: Vec<ExprId> = owned_vec(self.budget)?;
        let mut nested_capacity = 0;
        push_scalar(self.budget, &mut pending, &mut capacity, || body)?;
        while let Some(expr) = pop_scalar(self.budget, &mut pending)? {
            if matches!(
                self.expr_kind(expr)?,
                ExprKind::Call { .. } | ExprKind::MethodCall { .. }
            ) && self.delegates(expr)?
            {
                match self.expr_kind(expr)? {
                    ExprKind::Call { args, .. } => {
                        for arg in args {
                            push_scalar(
                                self.budget,
                                &mut delegated,
                                &mut delegated_capacity,
                                || arg.value,
                            )?;
                        }
                    }
                    ExprKind::MethodCall { base, .. } => {
                        let base = *base;
                        push_scalar(self.budget, &mut delegated, &mut delegated_capacity, || {
                            base
                        })?;
                    }
                    _ => {}
                }
            }
            if matches!(self.expr_kind(expr)?, ExprKind::Name(_))
                && self.is_captured_capability(expr)?
            {
                push_scalar(self.budget, &mut captured, &mut captured_capacity, || expr)?;
            } else if matches!(self.expr_kind(expr)?, ExprKind::Name(_))
                && self.is_captured_function(expr)?
            {
                push_scalar(self.budget, &mut functions, &mut function_capacity, || expr)?;
            }
            if matches!(self.expr_kind(expr)?, ExprKind::Closure { .. }) {
                push_scalar(self.budget, &mut nested, &mut nested_capacity, || expr)?;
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
            if matches!(self.tables.expr_tys.get(&expr), Some(Ty::Param(_))) {
                self.report_fixit(
                    "missing-bound",
                    span,
                    "a value of a type parameter crosses into a spawned task only when the parameter has a `Transfer` bound: it may be a capability",
                    "write `: Transfer` on the type parameter",
                )?;
                continue;
            }
            self.report_fixit(
                "capability-crossing",
                span,
                "a capability crosses into a spawned task only inside `Delegated`",
                "write `delegate(...)` around it where the task takes it",
            )?;
        }
        // A supervised body runs inside its owner's extent, so a function value it holds never leaves it.
        for expr in functions {
            self.budget.work(1)?;
            if supervised || self.is_free_closure_capture(thunk, expr, &nested)? {
                continue;
            }
            let span: Span = self.expr_span(expr)?;
            self.report_fixit(
                "capability-crossing",
                span,
                "a function value that may hold a capability cannot cross into a spawned task",
                "pass the capability through `delegate(...)` and let the task build its own closure",
            )?;
        }
        retire::finish(self.budget, nested, Ok(()))?;
        Ok(())
    }

    /// An immutable binding of a closure literal that captures no capability and no function value that might hold one.
    pub(super) fn note_free_closure(&mut self, target: PatId, value: ExprId) -> Result<()> {
        let ExprKind::Closure { body, .. } = self.expr_kind(value)? else {
            return Ok(());
        };
        self.budget.lookup(4)?;
        let Some(PatRes::Binding(slot)) = self.tables.pattern_resolutions.get(&target) else {
            return Ok(());
        };
        let slot = *slot;
        let mut pending: Vec<ExprId> = owned_vec(self.budget)?;
        let mut capacity = 0;
        push_scalar(self.budget, &mut pending, &mut capacity, || *body)?;
        let mut holds = false;
        while let Some(expr) = pop_scalar(self.budget, &mut pending)? {
            if matches!(self.expr_kind(expr)?, ExprKind::Name(_))
                && (self.is_captured_capability(expr)? || self.is_captured_function(expr)?)
            {
                holds = true;
                break;
            }
            for child in self.ast.expression_children_in(self.budget, expr)? {
                push_scalar(self.budget, &mut pending, &mut capacity, || child)?;
            }
        }
        retire::finish(self.budget, pending, Ok(()))?;
        if !holds {
            let mut capacity = self.free_closure_capacity;
            push_scalar(self.budget, &mut self.free_closures, &mut capacity, || slot)?;
            self.free_closure_capacity = capacity;
        }
        Ok(())
    }

    /// A captured name read at the spawn's own level, of a function type, bound once to a closure known to hold nothing.
    fn is_free_closure_capture(
        &self,
        thunk: ExprId,
        name: ExprId,
        nested: &[ExprId],
    ) -> Result<bool> {
        self.budget.lookup(4)?;
        let Some(NameRes::Capture(index)) = self.tables.name_resolutions.get(&name) else {
            return Ok(false);
        };
        if !matches!(self.tables.expr_tys.get(&name), Some(Ty::Fn(..))) {
            return Ok(false);
        }
        let at = self.expr_span(name)?;
        for closure in nested {
            self.budget.work(1)?;
            let inner = self.expr_span(*closure)?;
            if inner.start <= at.start && at.end <= inner.end {
                return Ok(false);
            }
        }
        self.budget.lookup(4)?;
        let Some(info) = self.tables.closures.get(&thunk) else {
            return Ok(false);
        };
        Ok(matches!(
            info.captures.get(*index as usize),
            Some(CaptureSource::Local(slot)) if self.free_closures.contains(slot)
        ))
    }

    fn is_captured_function(&self, expr: ExprId) -> Result<bool> {
        self.budget.lookup(4)?;
        if !matches!(
            self.tables.name_resolutions.get(&expr),
            Some(NameRes::Capture(_))
        ) {
            return Ok(false);
        }
        self.budget.lookup(4)?;
        match self.tables.expr_tys.get(&expr) {
            Some(ty) => self.scan_type(ty, Question::Function),
            None => Ok(false),
        }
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
