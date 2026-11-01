//! The `large-send` lint ([ADR-0132]) on channel sends that may copy an unbounded value.

use crate::ast::{ExprId, ExprKind};
use crate::check::transaction::retire;
use crate::check::types::{Ty, with_display_in};
use crate::check::world::Builtin;
use crate::check::{ArgSource, CallTarget};
use crate::diagnostics::Severity;

use super::storage::Result;
use super::{Walk, owned_vec, pop_scalar, push_scalar};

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
        if self.world.builtin(id).kind != Builtin::ChanSend {
            return Ok(());
        }
        let payload = match (self.expr_kind(call)?, resolution.args.get(1)) {
            (ExprKind::MethodCall { args, .. }, Some(ArgSource::Given(index)))
            | (ExprKind::Call { args, .. }, Some(ArgSource::Given(index))) => {
                match args.get(*index as usize) {
                    Some(arg) => arg.value,
                    None => return Ok(()),
                }
            }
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
        if !self.unbounded(ty)? {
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
        let ExprKind::Name(name) = self.expr_kind(payload)? else {
            return Ok(true);
        };
        let after = self.expr_span(call)?.end;
        for expr in &self.ast.exprs {
            self.budget.work(1)?;
            if expr.span.start >= after
                && expr.span.end <= self.body.end
                && matches!(&expr.kind, ExprKind::Name(other) if other == name)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether a value of `ty` can hold any number of values: a collection, `Bytes`, or a nominal type with one.
    fn unbounded(&self, ty: &'budget Ty) -> Result<bool> {
        let mut frames: Vec<(&'budget [Ty], usize)> = owned_vec(self.budget)?;
        let mut frame_capacity = 0;
        push_scalar(self.budget, &mut frames, &mut frame_capacity, || {
            (&[][..], usize::MAX)
        })?;
        let mut pending: Vec<(&'budget Ty, usize)> = owned_vec(self.budget)?;
        let mut pending_capacity = 0;
        let mut seen: Vec<(bool, u32)> = owned_vec(self.budget)?;
        let mut seen_capacity = 0;
        push_scalar(self.budget, &mut pending, &mut pending_capacity, || (ty, 0))?;
        let result = (|| {
            while let Some((ty, frame)) = pop_scalar(self.budget, &mut pending)? {
                self.budget.work(1)?;
                match ty {
                    Ty::List(_)
                    | Ty::Map(..)
                    | Ty::Set(_)
                    | Ty::Deque(_)
                    | Ty::Heap(_)
                    | Ty::Bytes => {
                        return Ok(true);
                    }
                    Ty::Tuple(parts) => {
                        for part in parts {
                            push_scalar(self.budget, &mut pending, &mut pending_capacity, || {
                                (part, frame)
                            })?;
                        }
                    }
                    Ty::Param(index) => {
                        let (args, parent) = frames[frame];
                        if let Some(arg) = args.get(*index as usize) {
                            push_scalar(self.budget, &mut pending, &mut pending_capacity, || {
                                (arg, parent)
                            })?;
                        }
                    }
                    Ty::Struct(id, args) => {
                        let info = self.world.struct_info(*id);
                        if info.opaque && info.module != self.module {
                            continue;
                        }
                        if seen.contains(&(true, id.0)) {
                            return Ok(true);
                        }
                        push_scalar(self.budget, &mut seen, &mut seen_capacity, || (true, id.0))?;
                        let inner = frames.len();
                        push_scalar(self.budget, &mut frames, &mut frame_capacity, || {
                            (args.as_slice(), frame)
                        })?;
                        for (_, field) in &info.fields {
                            push_scalar(self.budget, &mut pending, &mut pending_capacity, || {
                                (field, inner)
                            })?;
                        }
                    }
                    Ty::Enum(id, args) => {
                        let info = self.world.enum_info(*id);
                        if info.opaque && info.module != self.module {
                            continue;
                        }
                        if seen.contains(&(false, id.0)) {
                            return Ok(true);
                        }
                        push_scalar(self.budget, &mut seen, &mut seen_capacity, || (false, id.0))?;
                        let inner = frames.len();
                        push_scalar(self.budget, &mut frames, &mut frame_capacity, || {
                            (args.as_slice(), frame)
                        })?;
                        for (_, payload) in &info.variants {
                            for part in payload {
                                push_scalar(
                                    self.budget,
                                    &mut pending,
                                    &mut pending_capacity,
                                    || (part, inner),
                                )?;
                            }
                        }
                    }
                    _ => {}
                }
            }
            Ok(false)
        })();
        let result = retire::finish(self.budget, seen, result);
        let result = retire::finish(self.budget, pending, result);
        retire::finish(self.budget, frames, result)
    }
}
