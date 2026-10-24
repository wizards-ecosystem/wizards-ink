//! Which task handles outlive the scope that started their task.
//!
//! A task's result belongs to its scope, which closes what no join took as
//! it exits, so a handle used after that finds nothing to join. Every value
//! here carries a region: the depth of the innermost scope whose tasks it may
//! hold a handle to, or zero when it holds none from this body. A `spawn` has
//! the depth of its scope; a name has its binding's region; anything else has
//! the largest region of what it is made from, unless its type is `Data` and
//! so holds no handle. A handle escapes where a value meets an owner that
//! outlives its region: the value of the `scope` itself, a binding declared
//! outside it (assigned, or written through `&` or a mutating method), or a
//! `return` or `try` out of the body.
//!
//! A `let` takes the region of its value, a `var` the depth it is declared
//! at, and a closure parameter the depth the closure is written at, so one
//! pass in program order is enough. A handle a callee stores through a
//! callback it was given is not seen here; joining it fails at run time.

use super::Pending;
use crate::ast::{self, Block, ExprId, ExprKind, PatId, PatKind, StmtKind};
use crate::check::traits::{self, Trait};
use crate::check::transaction::TransferredVec;
use crate::check::transaction::retire::{self, FixedRetirement, Retirement};
use crate::check::types::ModuleId;
use crate::check::world::World;
use crate::check::{ArgSource, CaptureSource, ModuleTables, NameRes, PatRes};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;
use crate::diagnostics::{Applicability, Diagnostic, Severity};
use crate::span::Span;

/// Reports every handle in `body` that outlives the scope of its task.
pub(in crate::check) fn check_body(
    budget: &dyn Budget,
    world: &World,
    module: ModuleId,
    ast: &ast::Module,
    tables: &ModuleTables,
    body: ExprId,
    diagnostics: &mut TransferredVec<Diagnostic>,
) -> Result<(), CompilerError> {
    let mut walk = Walk {
        budget,
        world,
        module,
        ast,
        tables,
        diagnostics,
        depth: 0,
        steps: Pending::new(budget)?,
        values: Pending::new(budget)?,
        frames: Pending::new(budget)?,
        slots: Pending::new(budget)?,
    };
    walk.enter_body(body, None)?;
    walk.steps.push(|| Step::Discard)?;
    walk.steps.push(|| Step::Expr(body))?;
    walk.run()?;
    let Walk {
        steps,
        values,
        frames,
        slots,
        ..
    } = walk;
    steps.finish()?;
    values.finish()?;
    frames.finish()?;
    slots.finish()
}

#[derive(Clone, Copy)]
enum Step<'a> {
    Expr(ExprId),
    Stmt(&'a ast::Stmt),
    Value(u32),
    /// Pops this many regions and pushes the largest.
    Join(u32),
    Discard,
    /// Exchanges the top two regions.
    Swap,
    /// Keeps the top region only when the expression's type can hold a handle.
    Carried(ExprId),
    Bind(PatId, Mode),
    /// Binds a match arm's pattern to the scrutinee's region, kept on top.
    BindArm(PatId),
    Assign(ExprId, Span),
    Call(ExprId, u32),
    Leave(ExprId, Exit),
    LeaveScope(ExprId),
    LeaveClosure(u32),
}

#[derive(Clone, Copy)]
enum Mode {
    Let,
    Var,
    /// A mutating loop's binding names elements of a place declared here.
    Place(u32),
}

#[derive(Clone, Copy)]
enum Exit {
    Return,
    Try,
}

#[derive(Clone, Copy)]
struct Frame {
    closure: Option<ExprId>,
    body: ExprId,
    base: usize,
    len: usize,
    depth: u32,
}

/// A slot's declaration depth and the region of what it may hold.
#[derive(Clone, Copy)]
struct Slot {
    decl: u32,
    region: u32,
}

impl FixedRetirement for Step<'_> {
    const RETIREMENT_WORK: u64 = 1;
}

impl Retirement for Step<'_> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        Ok(1)
    }
}

impl FixedRetirement for Frame {
    const RETIREMENT_WORK: u64 = 1;
}

impl Retirement for Frame {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        Ok(1)
    }
}

impl FixedRetirement for Slot {
    const RETIREMENT_WORK: u64 = 1;
}

impl Retirement for Slot {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        Ok(1)
    }
}

struct Walk<'a, 'd> {
    budget: &'a dyn Budget,
    world: &'a World,
    module: ModuleId,
    ast: &'a ast::Module,
    tables: &'a ModuleTables,
    diagnostics: &'d mut TransferredVec<Diagnostic>,
    depth: u32,
    steps: Pending<'a, Step<'a>>,
    values: Pending<'a, u32>,
    frames: Pending<'a, Frame>,
    slots: Pending<'a, Slot>,
}

impl<'a> Walk<'a, '_> {
    fn invalidated(&self) -> CompilerError {
        self.budget.stop_error(CompilerError::Invalidated)
    }

    fn enter_body(&mut self, body: ExprId, closure: Option<ExprId>) -> Result<(), CompilerError> {
        self.budget.lookup(4)?;
        let len = self
            .tables
            .bodies
            .get(&closure.unwrap_or(body))
            .ok_or_else(|| self.invalidated())?
            .slots as usize;
        let base = self.slots.values.as_slice().len();
        for _ in 0..len {
            self.slots.push(|| Slot { decl: 0, region: 0 })?;
        }
        let depth = self.depth;
        self.frames.push(|| Frame {
            closure,
            body: closure.unwrap_or(body),
            base,
            len,
            depth,
        })
    }

    fn frame(&self) -> Result<Frame, CompilerError> {
        self.budget.work(1)?;
        self.frames
            .values
            .as_slice()
            .last()
            .copied()
            .ok_or_else(|| self.invalidated())
    }

    fn pop_value(&mut self) -> Result<u32, CompilerError> {
        self.values.pop()?.ok_or_else(|| self.invalidated())
    }

    fn push_value(&mut self, region: u32) -> Result<(), CompilerError> {
        self.values.push(|| region)
    }

    /// The index of the slot a name refers to, following captures outward.
    fn resolve(&self, name: NameRes) -> Result<Option<usize>, CompilerError> {
        let level = self
            .frames
            .values
            .as_slice()
            .len()
            .checked_sub(1)
            .ok_or_else(|| self.invalidated())?;
        let source = match name {
            NameRes::Local(slot) => CaptureSource::Local(slot),
            NameRes::Capture(index) => CaptureSource::Capture(index),
            _ => return Ok(None),
        };
        self.resolve_at(level, source).map(Some)
    }

    fn resolve_at(
        &self,
        mut level: usize,
        mut source: CaptureSource,
    ) -> Result<usize, CompilerError> {
        let frames = self.frames.values.as_slice();
        loop {
            self.budget.work(1)?;
            let frame = frames[level];
            match source {
                CaptureSource::Local(slot) => {
                    let slot = slot as usize;
                    if slot >= frame.len {
                        return Err(self.invalidated());
                    }
                    return Ok(frame.base + slot);
                }
                CaptureSource::Capture(index) => {
                    let closure = frame.closure.ok_or_else(|| self.invalidated())?;
                    self.budget.lookup(4)?;
                    source = *self
                        .tables
                        .closures
                        .get(&closure)
                        .and_then(|info| info.captures.get(index as usize))
                        .ok_or_else(|| self.invalidated())?;
                    level = level.checked_sub(1).ok_or_else(|| self.invalidated())?;
                }
            }
        }
    }

    fn slot(&self, index: usize) -> Slot {
        self.slots.values.as_slice()[index]
    }

    /// The slot and the name at the root of a place expression.
    fn place_root(&self, mut expr: ExprId) -> Result<Option<(usize, &'a str)>, CompilerError> {
        loop {
            self.budget.work(1)?;
            match &self.ast.expr(expr).kind {
                ExprKind::Field { base, .. } | ExprKind::Index { base, .. } => expr = *base,
                ExprKind::Name(name) => {
                    self.budget.lookup(4)?;
                    let Some(&res) = self.tables.name_res.get(&expr) else {
                        return Ok(None);
                    };
                    return Ok(self.resolve(res)?.map(|slot| (slot, name.as_str())));
                }
                _ => return Ok(None),
            }
        }
    }

    /// Whether a value of `expr`'s type can hold a task handle.
    fn carries(&self, expr: ExprId) -> Result<bool, CompilerError> {
        self.budget.lookup(4)?;
        let Some(ty) = self.tables.expr_tys.get(&expr) else {
            return Ok(true);
        };
        self.ty_carries(ty)
    }

    fn ty_carries(&self, ty: &crate::check::types::Ty) -> Result<bool, CompilerError> {
        let frame = self.frame()?;
        self.budget.lookup(4)?;
        let bounds = self
            .tables
            .bodies
            .get(&frame.body)
            .map(|info| info.param_bounds.as_slice())
            .unwrap_or(&[]);
        Ok(!traits::holds_from_in(
            self.budget,
            self.world,
            self.module,
            ty,
            Trait::Data,
            bounds,
        )?)
    }

    fn pat_carries(&self, pat: PatId) -> Result<bool, CompilerError> {
        self.budget.lookup(4)?;
        match self.tables.pat_tys.get(&pat) {
            Some(ty) => self.ty_carries(ty),
            None => Ok(true),
        }
    }

    fn run(&mut self) -> Result<(), CompilerError> {
        while let Some(step) = self.steps.pop()? {
            self.budget.work(1)?;
            match step {
                Step::Expr(expr) => self.expr(expr)?,
                Step::Stmt(stmt) => self.stmt(stmt)?,
                Step::Value(region) => self.push_value(region)?,
                Step::Join(count) => {
                    let mut region = 0;
                    for _ in 0..count {
                        region = region.max(self.pop_value()?);
                    }
                    self.push_value(region)?;
                }
                Step::Discard => {
                    self.pop_value()?;
                }
                Step::Swap => {
                    let top = self.pop_value()?;
                    let under = self.pop_value()?;
                    self.push_value(top)?;
                    self.push_value(under)?;
                }
                Step::Carried(expr) => {
                    let region = self.pop_value()?;
                    let kept = if region > 0 && self.carries(expr)? {
                        region
                    } else {
                        0
                    };
                    self.push_value(kept)?;
                }
                Step::Bind(pat, mode) => {
                    let region = self.pop_value()?;
                    self.bind(pat, mode, region)?;
                }
                Step::BindArm(pat) => {
                    let region = self.pop_value()?;
                    self.push_value(region)?;
                    self.bind(pat, Mode::Let, region)?;
                }
                Step::Assign(target, span) => {
                    let region = self.pop_value()?;
                    if let Some((slot, name)) = self.place_root(target)? {
                        let slot = self.slot(slot);
                        if region > slot.decl {
                            self.report_binding(span, name)?;
                        }
                    }
                }
                Step::Call(expr, count) => self.call(expr, count)?,
                Step::Leave(expr, exit) => {
                    let region = self.pop_value()?;
                    if region > self.frame()?.depth {
                        let span = self.ast.expr(expr).span;
                        let message = match exit {
                            Exit::Return => {
                                "this returns a task handle past the scope that started its task"
                            }
                            Exit::Try => {
                                "this `try` can return a task handle past the scope that started its task"
                            }
                        };
                        self.report(span, format_args!("{message}"))?;
                    }
                    self.push_value(match exit {
                        Exit::Return => 0,
                        Exit::Try => region,
                    })?;
                }
                Step::LeaveScope(expr) => {
                    self.depth -= 1;
                    let region = self.pop_value()?;
                    if region > self.depth {
                        self.report(
                            self.ast.expr(expr).span,
                            format_args!(
                                "the value of this `scope` holds a handle to a task it started"
                            ),
                        )?;
                    }
                    self.push_value(region.min(self.depth))?;
                }
                Step::LeaveClosure(region) => {
                    self.pop_value()?;
                    let frame = self.frames.pop()?.ok_or_else(|| self.invalidated())?;
                    for _ in 0..frame.len {
                        self.slots.pop()?;
                    }
                    self.push_value(region)?;
                }
            }
        }
        self.budget.poll()
    }

    fn bind(&mut self, pat: PatId, mode: Mode, region: u32) -> Result<(), CompilerError> {
        let mut pending = Pending::new(self.budget)?;
        pending.push(|| pat)?;
        while let Some(pat) = pending.pop()? {
            self.budget.work(1)?;
            match &self.ast.pat(pat).kind {
                PatKind::Path { args, .. } => {
                    self.budget.lookup(4)?;
                    if let Some(PatRes::Binding(slot)) = self.tables.pat_res.get(&pat) {
                        let index = self
                            .resolve(NameRes::Local(*slot))?
                            .ok_or_else(|| self.invalidated())?;
                        let bound = match mode {
                            Mode::Let => Slot {
                                decl: self.depth,
                                region,
                            },
                            Mode::Var => Slot {
                                decl: self.depth,
                                region: if self.pat_carries(pat)? {
                                    self.depth
                                } else {
                                    0
                                },
                            },
                            Mode::Place(decl) => Slot {
                                decl,
                                region: decl.max(region),
                            },
                        };
                        self.slots.values.as_mut_slice()[index] = bound;
                    }
                    if let Some(args) = args {
                        pending.extend(args.args.iter().rev().map(|arg| arg.pat))?;
                    }
                }
                PatKind::Tuple(items) | PatKind::Or(items) | PatKind::Wildcard(items) => {
                    pending.extend(items.iter().rev().copied())?;
                }
                PatKind::Missing(_)
                | PatKind::LitInt(_)
                | PatKind::LitBool(_)
                | PatKind::LitStr(_)
                | PatKind::Range { .. } => {}
            }
        }
        pending.finish()
    }

    fn call(&mut self, expr: ExprId, count: u32) -> Result<(), CompilerError> {
        let mut region = 0;
        for _ in 0..count {
            region = region.max(self.pop_value()?);
        }
        self.push_value(region)?;
        if region == 0 {
            return Ok(());
        }
        self.budget.lookup(4)?;
        let Some(res) = self.tables.call_res.get(&expr) else {
            return Ok(());
        };
        let (base, args) = match &self.ast.expr(expr).kind {
            ExprKind::MethodCall { base, args, .. } => (Some(*base), args),
            ExprKind::Call { args, .. } => (None, args),
            _ => return Err(self.invalidated()),
        };
        for inout in &res.inout_sources {
            self.budget.work(1)?;
            let source = match res.args.get(inout.param as usize) {
                Some(ArgSource::Receiver) => base,
                Some(ArgSource::Given(index)) => args.get(*index as usize).map(|arg| arg.value),
                Some(ArgSource::Default(_)) | None => None,
            };
            let Some(source) = source else {
                continue;
            };
            if let Some((slot, name)) = self.place_root(source)?
                && region > self.slot(slot).decl
            {
                self.report_binding(self.ast.expr(expr).span, name)?;
                return Ok(());
            }
        }
        Ok(())
    }

    fn stmt(&mut self, stmt: &'a ast::Stmt) -> Result<(), CompilerError> {
        match &stmt.kind {
            StmtKind::RejectedFunction(_) => {}
            StmtKind::Let {
                mutable,
                target,
                value,
                ..
            } => {
                let mode = if *mutable { Mode::Var } else { Mode::Let };
                self.steps.push(|| Step::Bind(*target, mode))?;
                self.steps.push(|| Step::Expr(*value))?;
            }
            StmtKind::Assign { target, value, .. } => {
                self.steps.push(|| Step::Discard)?;
                self.steps.push(|| Step::Expr(*target))?;
                self.steps.push(|| Step::Assign(*target, stmt.span))?;
                self.steps.push(|| Step::Expr(*value))?;
            }
            StmtKind::Expr(expr) => {
                self.steps.push(|| Step::Discard)?;
                self.steps.push(|| Step::Expr(*expr))?;
            }
            StmtKind::Loop(ast::LoopKind::Iter {
                inout,
                pat,
                iterable,
                body,
            }) => {
                let mode = match inout.then(|| self.place_root(*iterable)).transpose()? {
                    Some(Some((slot, _))) => Mode::Place(self.slot(slot).decl),
                    Some(None) => Mode::Place(0),
                    None => Mode::Let,
                };
                self.steps.push(|| Step::Discard)?;
                self.steps.push(|| Step::Expr(*body))?;
                self.steps.push(|| Step::Bind(*pat, mode))?;
                self.steps.push(|| Step::Expr(*iterable))?;
            }
            StmtKind::Loop(ast::LoopKind::While { condition, body }) => {
                self.steps.push(|| Step::Discard)?;
                self.steps.push(|| Step::Expr(*body))?;
                self.steps.push(|| Step::Discard)?;
                self.steps.push(|| Step::Expr(*condition))?;
            }
            StmtKind::Loop(ast::LoopKind::Infinite { body }) => {
                self.steps.push(|| Step::Discard)?;
                self.steps.push(|| Step::Expr(*body))?;
            }
            StmtKind::Assert { cond, message } => {
                if let Some(message) = message {
                    self.steps.push(|| Step::Discard)?;
                    self.steps.push(|| Step::Expr(*message))?;
                }
                self.steps.push(|| Step::Discard)?;
                self.steps.push(|| Step::Expr(*cond))?;
            }
        }
        Ok(())
    }

    fn block(&mut self, expr: ExprId, block: &'a Block) -> Result<(), CompilerError> {
        self.steps.push(|| Step::Carried(expr))?;
        match block.tail {
            Some(tail) => self.steps.push(|| Step::Expr(tail))?,
            None => self.steps.push(|| Step::Value(0))?,
        }
        for stmt in block.stmts.iter().rev() {
            self.budget.work(1)?;
            self.steps.push(|| Step::Stmt(stmt))?;
        }
        Ok(())
    }

    /// Schedules `parts` and a join of their regions, kept as `expr`'s type allows.
    fn parts(
        &mut self,
        expr: ExprId,
        parts: impl ExactSizeIterator<Item = ExprId> + DoubleEndedIterator,
    ) -> Result<(), CompilerError> {
        let count = u32::try_from(parts.len()).map_err(|_| self.budget.overflow_error())?;
        self.steps.push(|| Step::Carried(expr))?;
        self.steps.push(|| Step::Join(count))?;
        for part in parts.rev() {
            self.budget.work(1)?;
            self.steps.push(|| Step::Expr(part))?;
        }
        Ok(())
    }

    fn expr(&mut self, expr: ExprId) -> Result<(), CompilerError> {
        let ast = self.ast;
        match &ast.expr(expr).kind {
            ExprKind::Missing(children) => {
                self.push_value(0)?;
                for &child in children.iter().rev() {
                    self.budget.work(1)?;
                    self.steps.push(|| Step::Discard)?;
                    self.steps.push(|| Step::Expr(child))?;
                }
            }
            ExprKind::Hole
            | ExprKind::Break
            | ExprKind::Continue
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_) => self.push_value(0)?,
            ExprKind::Name(_) => {
                self.budget.lookup(4)?;
                let region = match self.tables.name_res.get(&expr) {
                    Some(&res) => match self.resolve(res)? {
                        Some(slot) => self.slot(slot).region,
                        None => 0,
                    },
                    None => 0,
                };
                self.push_value(region)?;
            }
            ExprKind::Str(parts) => {
                let mut count = 0u32;
                self.steps.push(|| Step::Carried(expr))?;
                let join = self.steps.values.as_slice().len();
                self.steps.push(|| Step::Join(0))?;
                for part in parts.iter().rev() {
                    self.budget.work(1)?;
                    if let ast::StrPart::Hole { expr, .. } = part {
                        count += 1;
                        self.steps.push(|| Step::Expr(*expr))?;
                    }
                }
                self.steps.values.as_mut_slice()[join] = Step::Join(count);
            }
            ExprKind::Field { base, .. } => self.parts(expr, std::iter::once(*base))?,
            ExprKind::Index { base, index } => self.parts(expr, [*base, *index].into_iter())?,
            ExprKind::Range { start, end, .. } => self.parts(expr, [*start, *end].into_iter())?,
            ExprKind::Unary { operand, .. } => self.parts(expr, std::iter::once(*operand))?,
            ExprKind::Binary { lhs, rhs, .. } => self.parts(expr, [*lhs, *rhs].into_iter())?,
            ExprKind::Chain { operands, .. } => self.parts(expr, operands.iter().copied())?,
            ExprKind::List(items) | ExprKind::Tuple(items) => {
                self.parts(expr, items.iter().copied())?
            }
            ExprKind::MapLit(entries) => {
                self.steps.push(|| Step::Carried(expr))?;
                let count =
                    u32::try_from(entries.len() * 2).map_err(|_| self.budget.overflow_error())?;
                self.steps.push(|| Step::Join(count))?;
                for &(key, value) in entries.iter().rev() {
                    self.budget.work(1)?;
                    self.steps.push(|| Step::Expr(value))?;
                    self.steps.push(|| Step::Expr(key))?;
                }
            }
            ExprKind::Call { callee, args, .. } => {
                let count =
                    u32::try_from(args.len() + 1).map_err(|_| self.budget.overflow_error())?;
                self.steps.push(|| Step::Carried(expr))?;
                self.steps.push(|| Step::Call(expr, count))?;
                for arg in args.iter().rev() {
                    self.budget.work(1)?;
                    self.steps.push(|| Step::Expr(arg.value))?;
                }
                self.steps.push(|| Step::Expr(*callee))?;
            }
            ExprKind::MethodCall { base, args, .. } => {
                let count =
                    u32::try_from(args.len() + 1).map_err(|_| self.budget.overflow_error())?;
                self.steps.push(|| Step::Carried(expr))?;
                self.steps.push(|| Step::Call(expr, count))?;
                for arg in args.iter().rev() {
                    self.budget.work(1)?;
                    self.steps.push(|| Step::Expr(arg.value))?;
                }
                self.steps.push(|| Step::Expr(*base))?;
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                self.steps.push(|| Step::Carried(expr))?;
                self.steps.push(|| Step::Join(2))?;
                match else_branch {
                    Some(other) => self.steps.push(|| Step::Expr(*other))?,
                    None => self.steps.push(|| Step::Value(0))?,
                }
                self.steps.push(|| Step::Expr(*then_branch))?;
                self.steps.push(|| Step::Discard)?;
                self.steps.push(|| Step::Expr(*cond))?;
            }
            ExprKind::Match {
                scrutinee, arms, ..
            } => {
                let count = u32::try_from(arms.len()).map_err(|_| self.budget.overflow_error())?;
                self.steps.push(|| Step::Carried(expr))?;
                self.steps.push(|| Step::Join(count))?;
                self.steps.push(|| Step::Discard)?;
                for arm in arms.iter().rev() {
                    self.budget.work(1)?;
                    self.steps.push(|| Step::Swap)?;
                    self.steps.push(|| Step::Expr(arm.body))?;
                    if let Some(guard) = arm.guard {
                        self.steps.push(|| Step::Discard)?;
                        self.steps.push(|| Step::Expr(guard))?;
                    }
                    self.steps.push(|| Step::BindArm(arm.pat))?;
                }
                self.steps.push(|| Step::Expr(*scrutinee))?;
            }
            ExprKind::Block(block) => self.block(expr, block)?,
            ExprKind::Closure { params, body, .. } => self.closure(expr, params, *body)?,
            ExprKind::Spawn(thunk) => {
                let depth = self.depth;
                self.steps.push(|| Step::Value(depth))?;
                self.steps.push(|| Step::Discard)?;
                self.steps.push(|| Step::Expr(*thunk))?;
            }
            ExprKind::Scope { body, .. } => {
                self.depth += 1;
                self.steps.push(|| Step::LeaveScope(expr))?;
                self.steps.push(|| Step::Expr(*body))?;
            }
            ExprKind::Return(value) => {
                self.steps.push(|| Step::Leave(expr, Exit::Return))?;
                match value {
                    Some(value) => self.steps.push(|| Step::Expr(*value))?,
                    None => self.steps.push(|| Step::Value(0))?,
                }
            }
            ExprKind::Try(inner) => {
                self.steps.push(|| Step::Carried(expr))?;
                self.steps.push(|| Step::Leave(expr, Exit::Try))?;
                self.steps.push(|| Step::Expr(*inner))?;
            }
        }
        Ok(())
    }

    fn closure(
        &mut self,
        expr: ExprId,
        params: &'a [ast::ClosureParam],
        body: ExprId,
    ) -> Result<(), CompilerError> {
        self.budget.lookup(4)?;
        let Some(info) = self.tables.closures.get(&expr) else {
            self.push_value(0)?;
            return Ok(());
        };
        let level = self
            .frames
            .values
            .as_slice()
            .len()
            .checked_sub(1)
            .ok_or_else(|| self.invalidated())?;
        let mut region = 0;
        for &source in &info.captures {
            self.budget.work(1)?;
            let slot = self.resolve_at(level, source)?;
            region = region.max(self.slot(slot).region);
        }
        self.enter_body(body, Some(expr))?;
        let depth = self.depth;
        for param in params {
            self.budget.work(1)?;
            let carried = if self.pat_carries(param.pattern)? {
                depth
            } else {
                0
            };
            self.bind(param.pattern, Mode::Let, carried)?;
        }
        self.steps.push(|| Step::LeaveClosure(region))?;
        self.steps.push(|| Step::Expr(body))?;
        Ok(())
    }

    fn report_binding(&mut self, span: Span, name: &str) -> Result<(), CompilerError> {
        self.report(
            span,
            format_args!(
                "`{name}` outlives the scope that started this task, so it cannot hold its handle"
            ),
        )
    }

    fn report(
        &mut self,
        span: Span,
        message: std::fmt::Arguments<'_>,
    ) -> Result<(), CompilerError> {
        let mut diagnostic =
            retire::prepare_diagnostic(self.budget, Severity::Error, "task-escapes-scope", span)?
                .create(message)?;
        let edits = crate::compiler_control::diagnostics::new_edits(self.budget)?;
        let mut capacity = 0;
        retire::push_diagnostic_fixit(
            self.budget,
            &mut diagnostic,
            &mut capacity,
            format_args!("join the task inside the scope and keep its value instead"),
            edits,
            Applicability::MaybeIncorrect,
        )?;
        self.diagnostics.push(self.budget, diagnostic)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler_control::{CompilerControl, CompilerLimits};

    fn append(module: &mut ast::Module, kind: ExprKind) -> ExprId {
        let id = ExprId(module.exprs.len() as u32);
        module.exprs.push(ast::Expr {
            kind,
            span: Span::new(0, 0),
        });
        id
    }

    fn deep_scopes() -> (ast::Module, ModuleTables, ExprId) {
        let mut module = ast::Module::default();
        let mut body = append(
            &mut module,
            ExprKind::Int(crate::numeric::Exact::from_i64(0)),
        );
        for _ in 0..20_000 {
            body = append(
                &mut module,
                ExprKind::Scope {
                    body,
                    deterministic: false,
                },
            );
        }
        let mut tables = ModuleTables::default();
        tables.bodies.insert(body, Default::default());
        (module, tables, body)
    }

    #[test]
    fn deep_scopes_fit_the_ordinary_thread_stack_and_stop_on_budget() {
        std::thread::spawn(|| {
            let (module, tables, body) = deep_scopes();
            let world = World::new();
            let budget = CompilerControl::new(Default::default());
            let mut diagnostics = TransferredVec::new(&budget).unwrap();
            check_body(
                &budget,
                &world,
                ModuleId(crate::check::world::STD_MODULES as u32),
                &module,
                &tables,
                body,
                &mut diagnostics,
            )
            .unwrap();
            assert!(diagnostics.as_slice().is_empty());

            let stopped = CompilerControl::new(
                CompilerLimits {
                    work: 1_000,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            let mut diagnostics = TransferredVec::new(&stopped).unwrap();
            let error = check_body(
                &stopped,
                &world,
                ModuleId(crate::check::world::STD_MODULES as u32),
                &module,
                &tables,
                body,
                &mut diagnostics,
            )
            .unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        })
        .join()
        .expect("the handle walk fits the ordinary thread stack");
    }
}
