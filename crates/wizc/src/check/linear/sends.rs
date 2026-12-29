//! The `large-send` lint ([ADR-0132]) on channel sends that may copy an unbounded value.

use crate::ast::ExprKind;
use crate::check::traits::Trait;
use crate::check::transaction::retire;
use crate::check::types::{Ty, with_display_in};
use crate::check::world::Reach;
use crate::check::{ArgSource, CallTarget};
use crate::diagnostics::Severity;
use wizir::builtin::Builtin;
use wizir::ids::ExprId;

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
            .reaches_in(self.budget, Reach::Unbounded(Some(self.module)), ty, |_| {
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
        // Lowering numbers a body's expressions in reading order, each after its operands.
        let mut pending = vec![self.owner];
        while let Some(expr) = pending.pop() {
            self.budget.work(1)?;
            if expr.0 > call.0 && matches!(self.expr_kind(expr)?, ExprKind::Name(_)) {
                self.budget.lookup(4)?;
                if self.tables.storage_roots.get(&expr) == Some(sent) {
                    return Ok(true);
                }
            }
            pending.extend(self.ast.expression_children_in(self.budget, expr)?);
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
            module: self.module,
            function: self.function,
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
