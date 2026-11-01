//! The `large-send` lint ([ADR-0132]) on channel sends that may copy an unbounded value.

use crate::ast::{ExprId, ExprKind};
use crate::check::transaction::retire::{self, FixedRetirement, Retirement};
use crate::check::types::{Ty, with_display_in};
use crate::check::world::Builtin;
use crate::check::{ArgSource, CallTarget};
use crate::compiler_control::materialize::Budget;
use crate::diagnostics::Severity;

use super::storage::Result;
use super::{Walk, owned_vec, pop_scalar, push_scalar};

/// A nominal type under scan: its arguments, and the frame they and its enclosing nominals belong to.
#[derive(Clone, Copy)]
struct ScanFrame<'budget> {
    nominal: Option<(bool, u32)>,
    args: &'budget [Ty],
    parent: usize,
}

impl FixedRetirement for ScanFrame<'_> {
    const RETIREMENT_WORK: u64 = 1;
}

impl Retirement for ScanFrame<'_> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        budget.work(1)?;
        Ok(1)
    }
}

enum Nominal {
    Recursive,
    AlreadyScanned,
    Entered(usize),
}

struct TypeScan<'budget> {
    budget: &'budget dyn Budget,
    seen: Vec<(bool, u32)>,
    seen_capacity: u64,
    pending: Vec<(&'budget Ty, usize)>,
    pending_capacity: u64,
    frames: Vec<ScanFrame<'budget>>,
    frame_capacity: u64,
}

impl<'budget> TypeScan<'budget> {
    fn queue(&mut self, ty: &'budget Ty, frame: usize) -> Result<()> {
        push_scalar(
            self.budget,
            &mut self.pending,
            &mut self.pending_capacity,
            || (ty, frame),
        )
    }

    fn enter(&mut self, key: (bool, u32), args: &'budget [Ty], frame: usize) -> Result<Nominal> {
        let mut enclosing = frame;
        while let Some(entry) = self.frames.get(enclosing) {
            self.budget.work(1)?;
            if entry.nominal == Some(key) {
                return Ok(Nominal::Recursive);
            }
            enclosing = entry.parent;
        }
        // Without arguments a nominal reads the same on every path, and a cycle through it shows on the first.
        if args.is_empty() {
            for seen in &self.seen {
                self.budget.work(1)?;
                if *seen == key {
                    return Ok(Nominal::AlreadyScanned);
                }
            }
            push_scalar(self.budget, &mut self.seen, &mut self.seen_capacity, || key)?;
        }
        let inner = self.frames.len();
        push_scalar(
            self.budget,
            &mut self.frames,
            &mut self.frame_capacity,
            || ScanFrame {
                nominal: Some(key),
                args,
                parent: frame,
            },
        )?;
        Ok(Nominal::Entered(inner))
    }
}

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
        let mut frames: Vec<ScanFrame<'budget>> = owned_vec(self.budget)?;
        let mut frame_capacity = 0;
        push_scalar(self.budget, &mut frames, &mut frame_capacity, || {
            ScanFrame {
                nominal: None,
                args: &[],
                parent: usize::MAX,
            }
        })?;
        let pending = owned_vec(self.budget)?;
        let seen = owned_vec(self.budget)?;
        let mut scan = TypeScan {
            budget: self.budget,
            seen,
            seen_capacity: 0,
            pending,
            pending_capacity: 0,
            frames,
            frame_capacity,
        };
        scan.queue(ty, 0)?;
        let result = self.scan_for_unbounded(&mut scan);
        let result = retire::finish(self.budget, scan.seen, result);
        let result = retire::finish(self.budget, scan.pending, result);
        retire::finish(self.budget, scan.frames, result)
    }

    fn scan_for_unbounded(&self, scan: &mut TypeScan<'budget>) -> Result<bool> {
        while let Some((ty, frame)) = pop_scalar(self.budget, &mut scan.pending)? {
            self.budget.work(1)?;
            match ty {
                Ty::List(_) | Ty::Map(..) | Ty::Set(_) | Ty::Deque(_) | Ty::Heap(_) | Ty::Bytes => {
                    return Ok(true);
                }
                Ty::Tuple(parts) => {
                    for part in parts {
                        scan.queue(part, frame)?;
                    }
                }
                Ty::Param(index) => {
                    let ScanFrame { args, parent, .. } = scan.frames[frame];
                    if let Some(arg) = args.get(*index as usize) {
                        scan.queue(arg, parent)?;
                    }
                }
                Ty::Struct(id, args) => {
                    let info = self.world.struct_info(*id);
                    if info.opaque && info.module != self.module {
                        continue;
                    }
                    match scan.enter((true, id.0), args, frame)? {
                        Nominal::Recursive => return Ok(true),
                        Nominal::AlreadyScanned => {}
                        Nominal::Entered(inner) => {
                            for (_, field) in &info.fields {
                                scan.queue(field, inner)?;
                            }
                        }
                    }
                }
                Ty::Enum(id, args) => {
                    let info = self.world.enum_info(*id);
                    if info.opaque && info.module != self.module {
                        continue;
                    }
                    match scan.enter((false, id.0), args, frame)? {
                        Nominal::Recursive => return Ok(true),
                        Nominal::AlreadyScanned => {}
                        Nominal::Entered(inner) => {
                            for part in info.variants.iter().flat_map(|(_, payload)| payload) {
                                scan.queue(part, inner)?;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(false)
    }
}
