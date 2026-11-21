//! The `large-send` lint ([ADR-0132]) on channel sends that may copy an unbounded value.

use crate::ast::{ExprId, ExprKind};
use crate::check::traits::Trait;
use crate::check::transaction::retire::{self, FixedRetirement, Retirement};
use crate::check::types::materialize::Controlled;
use crate::check::types::{Ty, with_display_in};
use crate::check::world::{Builtin, DELEGATED, holds_authority};
use crate::check::{ArgSource, CallTarget};
use crate::compiler_control::budget::Budget;
use crate::diagnostics::Severity;

use super::delegation::{Crossing, written_empty};
use super::storage::Result;
use super::{Walk, owned_vec, pop_scalar, push_scalar};

// Distinct instances can double per declaration, so past this many the scan answers large and stays polynomial.
const MAX_SCANNED_NOMINALS: usize = 1024;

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

/// A nominal instance already entered: its arguments and the frame they read in.
#[derive(Clone, Copy)]
struct SeenNominal<'budget> {
    nominal: (bool, u32),
    args: &'budget [Ty],
    frame: usize,
}

impl FixedRetirement for SeenNominal<'_> {
    const RETIREMENT_WORK: u64 = 1;
}

impl Retirement for SeenNominal<'_> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        budget.work(1)?;
        Ok(1)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Question {
    /// Whether a value can hold any number of values.
    Unbounded,
    /// Whether a value holds a capability outside `Delegated`.
    Capability,
    /// Whether a value holds a function value that may exercise authority or whose signature names a capability, and so may hold one or hand one over.
    Function,
}

enum Nominal {
    Unbounded,
    AlreadyScanned,
    Entered(usize),
}

struct TypeScan<'budget> {
    budget: &'budget dyn Budget,
    seen: Vec<SeenNominal<'budget>>,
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
                return Ok(Nominal::Unbounded);
            }
            enclosing = entry.parent;
        }
        // An instance reads the same on every path to it, and a cycle through it shows on the first.
        let seen = SeenNominal {
            nominal: key,
            args,
            frame: if args.is_empty() { usize::MAX } else { frame },
        };
        if self.already_seen(&seen)? {
            return Ok(Nominal::AlreadyScanned);
        }
        if self.frames.len() >= MAX_SCANNED_NOMINALS {
            return Ok(Nominal::Unbounded);
        }
        push_scalar(self.budget, &mut self.seen, &mut self.seen_capacity, || {
            seen
        })?;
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

impl<'budget> TypeScan<'budget> {
    fn already_seen(&self, candidate: &SeenNominal<'budget>) -> Result<bool> {
        let meter = Controlled(self.budget);
        for seen in &self.seen {
            self.budget.work(1)?;
            if seen.nominal != candidate.nominal
                || seen.frame != candidate.frame
                || seen.args.len() != candidate.args.len()
            {
                continue;
            }
            let mut equal = true;
            for (left, right) in seen.args.iter().zip(candidate.args) {
                equal = left.equal_with(right, &meter)?;
                if !equal {
                    break;
                }
            }
            if equal {
                return Ok(true);
            }
        }
        Ok(false)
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
        if !self.crossing().scan_type(ty, Question::Unbounded)? {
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
            module: self.module,
            ast: self.ast,
            tables: self.tables,
            bounds: self.bounds,
        }
    }
}

impl<'budget> Crossing<'budget> {
    /// Whether the walked function bounds its type parameter `Transfer`, which no capability satisfies.
    fn crosses_by_bound(&self, index: u32) -> bool {
        self.bounds
            .get(index as usize)
            .is_some_and(|bounds| bounds.contains(&Trait::Transfer))
    }

    /// Whether a value of `ty` is what `question` asks of it, looking through every collection, tuple and nominal field.
    pub(super) fn scan_type(&self, ty: &'budget Ty, question: Question) -> Result<bool> {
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
        let result = self.scan_for(&mut scan, question);
        let result = retire::finish(self.budget, scan.seen, result);
        let result = retire::finish(self.budget, scan.pending, result);
        retire::finish(self.budget, scan.frames, result)
    }

    fn scan_for(&self, scan: &mut TypeScan<'budget>, question: Question) -> Result<bool> {
        let unbounded = question == Question::Unbounded;
        let capability = question != Question::Unbounded;
        while let Some((ty, frame)) = pop_scalar(self.budget, &mut scan.pending)? {
            self.budget.work(1)?;
            match ty {
                Ty::List(_) | Ty::Map(..) | Ty::Set(_) | Ty::Deque(_) | Ty::Heap(_) | Ty::Bytes
                    if unbounded =>
                {
                    return Ok(true);
                }
                Ty::Fn(_, _, row) if question == Question::Function && !written_empty(row) => {
                    return Ok(true);
                }
                Ty::Fn(params, result, _) if question == Question::Function => {
                    for param in params {
                        scan.queue(param, frame)?;
                    }
                    scan.queue(result, frame)?;
                }
                Ty::List(inner) | Ty::Set(inner) | Ty::Deque(inner) | Ty::Heap(inner) => {
                    scan.queue(inner, frame)?;
                }
                Ty::Map(key, value) => {
                    scan.queue(key, frame)?;
                    scan.queue(value, frame)?;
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
                    } else if capability && !self.crosses_by_bound(*index) {
                        return Ok(true);
                    }
                }
                Ty::Struct(id, args) => {
                    if capability {
                        if *id == DELEGATED {
                            continue;
                        }
                        if holds_authority(*id) {
                            return Ok(true);
                        }
                    }
                    let info = self.world.struct_info(*id);
                    if unbounded && info.opaque && info.module != self.module {
                        continue;
                    }
                    match scan.enter((true, id.0), args, frame)? {
                        Nominal::Unbounded if unbounded => return Ok(true),
                        Nominal::Unbounded | Nominal::AlreadyScanned => {}
                        Nominal::Entered(inner) => {
                            for (_, field) in &info.fields {
                                scan.queue(field, inner)?;
                            }
                        }
                    }
                }
                Ty::Enum(id, args) => {
                    let info = self.world.enum_info(*id);
                    if unbounded && info.opaque && info.module != self.module {
                        continue;
                    }
                    match scan.enter((false, id.0), args, frame)? {
                        Nominal::Unbounded if unbounded => return Ok(true),
                        Nominal::Unbounded | Nominal::AlreadyScanned => {}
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
