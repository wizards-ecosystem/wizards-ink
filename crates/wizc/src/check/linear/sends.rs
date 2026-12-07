//! The `large-send` lint ([ADR-0132]) on channel sends that may copy an unbounded value.

use crate::ast::{ExprId, ExprKind};
use crate::check::traits::Trait;
use crate::check::transaction::retire;
use crate::check::types::{Ty, with_display_in};
use crate::check::world::{Builtin, Reach};
use crate::check::{ArgSource, CallTarget};
use crate::diagnostics::Severity;

use super::Walk;
use super::delegation::Crossing;
use super::storage::Result;

impl<'budget> Walk<'budget> {
    pub(super) fn lint_send(&mut self, call: ExprId) -> Result<()> {
        self.budget.lookup(4)?;
        let Some(resolution) = self.tables.call_resolutions.get(&call) else {
            return Ok(());
        };
        let CallTarget::Builtin(id) = resolution.target else {
            return Ok(());
        };
        self.budget.lookup(4)?;
        if self.world.builtin(id).written.kind != Builtin::ChanSend {
            return Ok(());
        }
        let payload = match (self.expr_kind(call)?, resolution.args.get(1)) {
            (
                ExprKind::MethodCall { args, .. } | ExprKind::Call { args, .. },
                Some(ArgSource::Given(index)),
            ) => match args.get(*index as usize) {
                Some(arg) => arg.value,
                None => return Ok(()),
            },
            (ExprKind::MethodCall { base, .. }, Some(ArgSource::Receiver)) => *base,
            _ => return Ok(()),
        };
        if self.linear_ty(payload)?.is_some() {
            return Ok(());
        }
        match self.place(payload)? {
            Some((_, path)) => path.finish(self.budget)?,
            None => return Ok(()),
        }
        if !self.used_again(payload, call)? {
            return Ok(());
        }
        self.budget.lookup(4)?;
        let Some(ty) = self.tables.expr_tys.get(&payload) else {
            return Ok(());
        };
        if !self
            .world
            .reaches_in(self.budget, Reach::Unbounded(self.module), ty, |_| {
                Ok(false)
            })?
        {
            return Ok(());
        }
        let span = self.expr_span(payload)?;
        let diagnostic = with_display_in(ty, self.world, self.budget, |shown| {
            retire::prepare_diagnostic(self.budget, Severity::Warning, "large-send", span)?
                .create(format_args!(
                    "this send may copy its `{shown}`: the type has no size bound, and a send copies a value its sender can still use"
                ))
        })?;
        self.diagnostics.push(self.budget, diagnostic)
    }

    /// Whether the sender may still read what it sends: a loop, a path, or a later write of the name.
    fn used_again(&self, payload: ExprId, call: ExprId) -> Result<bool> {
        if !self.loop_floors.is_empty() {
            return Ok(true);
        }
        if !matches!(self.expr_kind(payload)?, ExprKind::Name(_)) {
            return Ok(true);
        }
        self.budget.lookup(4)?;
        let Some(sent) = self.tables.storage_roots.get(&payload) else {
            return Ok(true);
        };
        let after = self.expr_span(call)?.end;
        for (index, expr) in self.ast.exprs.iter().enumerate() {
            self.budget.work(1)?;
            if expr.span.start >= after
                && expr.span.end <= self.body.end
                && matches!(&expr.kind, ExprKind::Name(_))
            {
                let id = ExprId(u32::try_from(index).map_err(|_| self.budget.overflow_error())?);
                self.budget.lookup(4)?;
                if self.tables.storage_roots.get(&id) == Some(sent) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub(super) fn crossing(&self) -> Crossing<'budget> {
        Crossing {
            budget: self.budget,
            world: self.world,
            ast: self.ast,
            tables: self.tables,
            bounds: self.bounds,
        }
    }
}

impl Crossing<'_> {
    /// Whether the walked function bounds its type parameter `Transfer`, which no capability satisfies.
    fn crosses_by_bound(&self, index: u32) -> bool {
        self.bounds
            .get(index as usize)
            .is_some_and(|bounds| bounds.contains(&Trait::Transfer))
    }

    /// Whether a value of `ty` holds what `reach` asks, where a type parameter of the walked function may unless it is `Transfer`.
    pub(super) fn reaches(&self, ty: &Ty, reach: Reach) -> Result<bool> {
        self.world.reaches_in(self.budget, reach, ty, |index| {
            Ok(!self.crosses_by_bound(index))
        })
    }
}
