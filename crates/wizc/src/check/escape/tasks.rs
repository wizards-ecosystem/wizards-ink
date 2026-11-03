//! Which task handles outlive the scope that started their task.
//! Every value carries a region: the depth of the innermost scope whose tasks it may hold.

use crate::ast::{self, Block, ExprId, ExprKind, PatId, PatKind, StmtKind};
use crate::check::traits::{self, Trait};
use crate::check::transaction::TransferredVec;
use crate::check::transaction::retire::{self, FixedRetirement, Retirement};
use crate::check::types::ModuleId;
use crate::check::world::World;
use crate::check::{ArgSource, CaptureSource, ModuleTables, NameRes, PatRes};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::diagnostics::{Diagnostic, Severity};
use crate::span::Span;

use super::Pending;

#[derive(Clone, Copy)]
enum Step<'statement> {
    Expr(ExprId),
    Stmt(&'statement ast::Stmt),
    Value(u32),
    /// The largest of this many popped regions.
    Join(u32),
    Discard,
    /// An exchange of the top two regions.
    Swap,
    /// The top region, kept only when the expression's type can hold a handle.
    Carried(ExprId),
    Bind(PatId, Mode),
    /// A match arm's pattern, bound to the scrutinee's region, kept on top.
    BindArm(PatId),
    Assign(ExprId, Span),
    /// A tuple target's element and the tuple value's element that reaches it.
    AssignElement(ExprId, ExprId),
    Call(ExprId, u32),
    Leave(ExprId, Exit),
    LeaveScope(ExprId),
    LeaveClosure(u32),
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

impl FixedRetirement for Frame {
    const RETIREMENT_WORK: u64 = 1;
}

impl Retirement for Frame {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        Ok(1)
    }
}

/// A slot's declaration depth and the region of what it may hold.
#[derive(Clone, Copy)]
struct Slot {
    declaration: u32,
    region: u32,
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

struct Walk<'budget, 'diagnostics> {
    budget: &'budget dyn Budget,
    world: &'budget World,
    module: ModuleId,
    ast: &'budget ast::Module,
    tables: &'budget ModuleTables,
    diagnostics: &'diagnostics mut TransferredVec<Diagnostic>,
    depth: u32,
    steps: Pending<'budget, Step<'budget>>,
    values: Pending<'budget, u32>,
    frames: Pending<'budget, Frame>,
    slots: Pending<'budget, Slot>,
}

impl<'budget> Walk<'budget, '_> {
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
            self.slots.push(|| Slot {
                declaration: 0,
                region: 0,
            })?;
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
    fn place_root(&self, mut expr: ExprId) -> Result<Option<(usize, &'budget str)>, CompilerError> {
        loop {
            self.budget.work(1)?;
            match &self.ast.expr(expr).kind {
                ExprKind::Field { base, .. } | ExprKind::Index { base, .. } => expr = *base,
                ExprKind::Name(name) => {
                    self.budget.lookup(4)?;
                    let Some(&resolution) = self.tables.name_resolutions.get(&expr) else {
                        return Ok(None);
                    };
                    return Ok(self.resolve(resolution)?.map(|slot| (slot, name.as_str())));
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
            .map_or(&[][..], |info| info.param_bounds.as_slice());
        Ok(!traits::holds_from_in(
            self.budget,
            self.world,
            self.module,
            ty,
            Trait::Transfer,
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
                Step::Stmt(statement) => self.statement(statement)?,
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
                    self.assign(target, region, span)?;
                }
                Step::AssignElement(target, value) => {
                    if !self.schedule_assign_pairs(target, value)? {
                        let span = self.ast.expr(target).span;
                        self.steps.push(|| Step::Assign(target, span))?;
                        self.steps.push(|| Step::Carried(target))?;
                        self.steps.push(|| Step::Expr(value))?;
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
                    if let Some(PatRes::Binding(slot)) = self.tables.pattern_resolutions.get(&pat) {
                        let index = self
                            .resolve(NameRes::Local(*slot))?
                            .ok_or_else(|| self.invalidated())?;
                        let bound = self.bound_slot(pat, mode, region)?;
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

    fn bound_slot(&self, pat: PatId, mode: Mode, region: u32) -> Result<Slot, CompilerError> {
        Ok(match mode {
            Mode::Let => Slot {
                declaration: self.depth,
                region: if region > 0 && self.pat_carries(pat)? {
                    region
                } else {
                    0
                },
            },
            Mode::Var => Slot {
                declaration: self.depth,
                region: if self.pat_carries(pat)? {
                    self.depth
                } else {
                    0
                },
            },
            Mode::Place(declaration) => Slot {
                declaration,
                region: declaration.max(region),
            },
        })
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
        let Some(resolution) = self.tables.call_resolutions.get(&expr) else {
            return Ok(());
        };
        let (base, args) = match &self.ast.expr(expr).kind {
            ExprKind::MethodCall { base, args, .. } => (Some(*base), args),
            ExprKind::Call { args, .. } => (None, args),
            _ => return Err(self.invalidated()),
        };
        for inout in &resolution.inout_sources {
            self.budget.work(1)?;
            let source = match resolution.args.get(inout.param as usize) {
                Some(ArgSource::Receiver) => base,
                Some(ArgSource::Given(index)) => args.get(*index as usize).map(|arg| arg.value),
                Some(ArgSource::Default(_)) | None => None,
            };
            let Some(source) = source else {
                continue;
            };
            if let Some((slot, name)) = self.place_root(source)?
                && region > self.slot(slot).declaration
                && self.ty_carries(&inout.ty)?
            {
                self.report_binding(self.ast.expr(expr).span, name)?;
                return Ok(());
            }
        }
        Ok(())
    }

    /// Whether `target` and `value` are tuples of one length, whose elements are now scheduled in pairs.
    fn schedule_assign_pairs(
        &mut self,
        target: ExprId,
        value: ExprId,
    ) -> Result<bool, CompilerError> {
        let ast = self.ast;
        let (ExprKind::Tuple(targets), ExprKind::Tuple(values)) =
            (&ast.expr(target).kind, &ast.expr(value).kind)
        else {
            return Ok(false);
        };
        if targets.len() != values.len() {
            return Ok(false);
        }
        for (&target, &value) in targets.iter().zip(values).rev() {
            self.budget.work(1)?;
            self.steps.push(|| Step::AssignElement(target, value))?;
        }
        Ok(true)
    }

    fn assign(&mut self, target: ExprId, region: u32, span: Span) -> Result<(), CompilerError> {
        let ast = self.ast;
        if let ExprKind::Tuple(targets) = &ast.expr(target).kind {
            for &target in targets.iter().rev() {
                self.budget.work(1)?;
                let span = ast.expr(target).span;
                self.steps.push(|| Step::Assign(target, span))?;
                self.steps.push(|| Step::Carried(target))?;
                self.steps.push(|| Step::Value(region))?;
            }
            return Ok(());
        }
        if let Some((slot, name)) = self.place_root(target)? {
            let slot = self.slot(slot);
            if region > slot.declaration {
                self.report_binding(span, name)?;
            }
        }
        Ok(())
    }

    fn statement(&mut self, statement: &'budget ast::Stmt) -> Result<(), CompilerError> {
        match &statement.kind {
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
                if !self.schedule_assign_pairs(*target, *value)? {
                    self.steps.push(|| Step::Assign(*target, statement.span))?;
                    self.steps.push(|| Step::Expr(*value))?;
                }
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
                    Some(Some((slot, _))) => Mode::Place(self.slot(slot).declaration),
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
            StmtKind::Assert { condition, message } => {
                if let Some(message) = message {
                    self.steps.push(|| Step::Discard)?;
                    self.steps.push(|| Step::Expr(*message))?;
                }
                self.steps.push(|| Step::Discard)?;
                self.steps.push(|| Step::Expr(*condition))?;
            }
        }
        Ok(())
    }

    fn block(&mut self, expr: ExprId, block: &'budget Block) -> Result<(), CompilerError> {
        self.steps.push(|| Step::Carried(expr))?;
        match block.tail {
            Some(tail) => self.steps.push(|| Step::Expr(tail))?,
            None => self.steps.push(|| Step::Value(0))?,
        }
        for statement in block.statements.iter().rev() {
            self.budget.work(1)?;
            self.steps.push(|| Step::Stmt(statement))?;
        }
        Ok(())
    }

    /// The schedule of `parts` and a join of their regions, kept as `expr`'s type allows.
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
                let region = match self.tables.name_resolutions.get(&expr) {
                    Some(&resolution) => match self.resolve(resolution)? {
                        Some(slot) => self.slot(slot).region,
                        None => 0,
                    },
                    None => 0,
                };
                self.push_value(region)?;
            }
            ExprKind::Str(parts) => self.string(expr, parts)?,
            ExprKind::Field { base, .. } => self.parts(expr, std::iter::once(*base))?,
            ExprKind::Index { base, index } => self.parts(expr, [*base, *index].into_iter())?,
            ExprKind::Range { start, end, .. } => self.parts(expr, [*start, *end].into_iter())?,
            ExprKind::Unary { operand, .. } => self.parts(expr, std::iter::once(*operand))?,
            ExprKind::Binary { lhs, rhs, .. } => self.parts(expr, [*lhs, *rhs].into_iter())?,
            ExprKind::Chain { operands, .. } => self.parts(expr, operands.iter().copied())?,
            ExprKind::List(items) | ExprKind::Tuple(items) => {
                self.parts(expr, items.iter().copied())?;
            }
            ExprKind::MapLit(entries) => self.map_literal(expr, entries)?,
            ExprKind::Call { callee, args, .. } => self.schedule_call(expr, *callee, args)?,
            ExprKind::MethodCall { base, args, .. } => self.schedule_call(expr, *base, args)?,
            ExprKind::If {
                condition,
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
                self.steps.push(|| Step::Expr(*condition))?;
            }
            ExprKind::Match {
                scrutinee, arms, ..
            } => self.match_arms(expr, *scrutinee, arms)?,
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

    fn string(&mut self, expr: ExprId, parts: &[ast::StrPart]) -> Result<(), CompilerError> {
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
        Ok(())
    }

    fn map_literal(
        &mut self,
        expr: ExprId,
        entries: &[(ExprId, ExprId)],
    ) -> Result<(), CompilerError> {
        self.steps.push(|| Step::Carried(expr))?;
        let count = u32::try_from(entries.len() * 2).map_err(|_| self.budget.overflow_error())?;
        self.steps.push(|| Step::Join(count))?;
        for &(key, value) in entries.iter().rev() {
            self.budget.work(1)?;
            self.steps.push(|| Step::Expr(value))?;
            self.steps.push(|| Step::Expr(key))?;
        }
        Ok(())
    }

    fn schedule_call(
        &mut self,
        expr: ExprId,
        callee: ExprId,
        args: &[ast::Arg],
    ) -> Result<(), CompilerError> {
        let count = u32::try_from(args.len() + 1).map_err(|_| self.budget.overflow_error())?;
        self.steps.push(|| Step::Carried(expr))?;
        self.steps.push(|| Step::Call(expr, count))?;
        for arg in args.iter().rev() {
            self.budget.work(1)?;
            self.steps.push(|| Step::Expr(arg.value))?;
        }
        self.steps.push(|| Step::Expr(callee))
    }

    fn match_arms(
        &mut self,
        expr: ExprId,
        scrutinee: ExprId,
        arms: &[ast::MatchArm],
    ) -> Result<(), CompilerError> {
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
        self.steps.push(|| Step::Expr(scrutinee))
    }

    fn closure(
        &mut self,
        expr: ExprId,
        params: &'budget [ast::ClosureParam],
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
            let carried = if self.pat_carries(param.pat)? {
                depth
            } else {
                0
            };
            self.bind(param.pat, Mode::Let, carried)?;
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
        retire::push_lone_fixit(
            self.budget,
            &mut diagnostic,
            format_args!("join the task inside the scope and keep its value instead"),
        )?;
        self.diagnostics.push(self.budget, diagnostic)
    }
}

/// The check of every handle in `body` that outlives the scope of its task.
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

#[cfg(test)]
mod tests;
