use crate::ast::{self, ExprKind, StmtKind};
use crate::check::ModuleTables;
use crate::check::transaction::retire::{self, FixedRetirement, Retirement, admit};
use crate::check::world::World;
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{reserve_next, reserve_vec};
use wizir::ids::ExprId;
use wizir::ids::ModuleId;

use super::is_published_closure_body;
use super::storage::{ModuleOutput, Result};

struct Pending<T> {
    values: Vec<T>,
    capacity: u64,
}

impl<T: FixedRetirement + Retirement> Pending<T> {
    fn new(budget: &dyn Budget) -> Result<Self> {
        budget.nodes(1)?;
        Ok(Self {
            values: admit(budget, 1, Vec::new)?,
            capacity: 0,
        })
    }

    fn push(&mut self, budget: &dyn Budget, make: impl FnOnce() -> T) -> Result<()> {
        budget.work(1)?;
        budget.nodes(1)?;
        let required = self
            .values
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut self.values, &mut self.capacity, required)?;
        let value = retire::admit_fixed(budget, make)?;
        budget.poll()?;
        self.values.push(value);
        Ok(())
    }

    fn pop(&mut self, budget: &dyn Budget) -> Result<Option<T>> {
        budget.work(1)?;
        if !self.values.is_empty() {
            budget.work(T::RETIREMENT_WORK)?;
        }
        budget.poll()?;
        Ok(self.values.pop())
    }

    fn finish(self, budget: &dyn Budget) -> Result<()> {
        assert!(self.values.is_empty(), "settled linear collection work");
        retire::finish(budget, self.values, Ok(()))
    }
}

struct BodyTask {
    module: ModuleId,
    key: ExprId,
    body: ExprId,
    /// The enclosing body of a spawned closure, whose linear captures move in.
    spawned_from: Option<ExprId>,
}

impl FixedRetirement for BodyTask {
    const RETIREMENT_WORK: u64 = 1;
}

impl Retirement for BodyTask {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        retire::record(budget, [])
    }
}

struct BodyContext<'world, 'plan> {
    world: &'world World,
    ast: &'world ast::Module,
    tables: &'world ModuleTables,
    module_plan: &'plan mut ModuleOutput,
    bodies: &'plan mut Pending<BodyTask>,
    module: ModuleId,
}

pub(super) fn allocate_temps(
    budget: &dyn Budget,
    world: &World,
    ast: &ast::Module,
    tables: &ModuleTables,
    module: ModuleId,
    roots: impl IntoIterator<Item = ExprId>,
    module_plan: &mut ModuleOutput,
) -> Result<()> {
    let mut bodies = Pending::new(budget)?;
    for body in roots {
        budget.work(1)?;
        bodies.push(budget, || BodyTask {
            module,
            key: body,
            body,
            spawned_from: None,
        })?;
    }

    while let Some(BodyTask {
        module,
        key,
        body,
        spawned_from,
    }) = bodies.pop(budget)?
    {
        let mut context = BodyContext {
            world,
            ast,
            tables,
            module_plan,
            bodies: &mut bodies,
            module,
        };
        allocate_body_temps(budget, &mut context, key, body, spawned_from)?;
    }
    bodies.finish(budget)
}

pub(super) fn pattern_nodes(
    budget: &dyn Budget,
    ast: &ast::Module,
    root: wizir::ids::PatId,
) -> Result<Vec<wizir::ids::PatId>> {
    budget.nodes(1)?;
    let mut found = admit(budget, 1, Vec::new)?;
    let mut found_capacity = 0;
    let mut pending = Pending::new(budget)?;
    pending.push(budget, || root)?;
    while let Some(pat) = pending.pop(budget)? {
        budget.work(1)?;
        budget.nodes(1)?;
        reserve_next(budget, &mut found, &mut found_capacity)?;
        found.push(retire::admit_fixed(budget, || pat)?);
        match &ast.pat(pat).kind {
            ast::PatKind::Tuple(parts) | ast::PatKind::Or(parts) => {
                for part in parts.iter().rev() {
                    budget.work(1)?;
                    pending.push(budget, || *part)?;
                }
            }
            ast::PatKind::Path {
                args: Some(args), ..
            } => {
                for arg in args.args.iter().rev() {
                    budget.work(1)?;
                    pending.push(budget, || arg.pat)?;
                }
            }
            _ => {}
        }
    }
    pending.finish(budget)?;
    budget.poll()?;
    Ok(found)
}

fn allocate_body_temps(
    budget: &dyn Budget,
    context: &mut BodyContext<'_, '_>,
    info_key: ExprId,
    body: ExprId,
    spawned_from: Option<ExprId>,
) -> Result<()> {
    budget.lookup(4)?;
    let info = context
        .tables
        .bodies
        .get(&info_key)
        .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
    let patch = context.module_plan.temps.start_body(budget, info_key)?;
    let mut next_slot = info.slots;
    if let Some(parent) = spawned_from {
        allocate_entry_captures(budget, context, info_key, parent, patch, &mut next_slot)?;
    }
    let mut expressions = Pending::new(budget)?;
    expressions.push(budget, || body)?;
    while let Some(expr) = expressions.pop(budget)? {
        budget.work(1)?;
        budget.lookup(4)?;
        if let Some(ty) = context.tables.linear_exprs.get(&expr) {
            budget.lookup(4)?;
            let present = context.tables.linear_temps.contains_key(&expr)
                || context.module_plan.temps.get(budget, expr)?.is_some();
            if !present {
                let slot = next_slot;
                next_slot = next_slot
                    .checked_add(1)
                    .ok_or_else(|| budget.overflow_error())?;
                context
                    .module_plan
                    .temps
                    .insert(budget, patch, expr, slot, ty.copy_in(budget)?)?;
            }
        }
        schedule_children(budget, context, expr, &mut expressions, info_key)?;
    }
    expressions.finish(budget)
}

/// The slot of its body for each linear capture of a spawned closure.
fn allocate_entry_captures(
    budget: &dyn Budget,
    context: &mut BodyContext<'_, '_>,
    key: ExprId,
    parent: ExprId,
    patch: usize,
    next_slot: &mut u32,
) -> Result<()> {
    budget.lookup(4)?;
    let (Some(closure), Some(info), Some(outer)) = (
        context.tables.closures.get(&key),
        context.tables.bodies.get(&key),
        context.tables.bodies.get(&parent),
    ) else {
        return Err(budget.stop_error(CompilerError::Invalidated));
    };
    for (index, source) in closure.captures.iter().enumerate() {
        budget.work(1)?;
        let ty = match *source {
            crate::check::CaptureSource::Local(slot) => outer.slot_tys.get(slot as usize),
            crate::check::CaptureSource::Capture(outer_index) => context
                .module_plan
                .temps
                .entry_capture_ty(budget, parent, outer.slots, outer_index)?,
        };
        let Some(ty) = ty else {
            continue;
        };
        if !context
            .world
            .is_linear_in(budget, context.module, ty, &info.param_bounds)?
        {
            continue;
        }
        let capture = u32::try_from(index).map_err(|_| budget.overflow_error())?;
        let slot = *next_slot;
        *next_slot = next_slot
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let ty = ty.copy_in(budget)?;
        context.module_plan.temps.bodies[patch].push(budget, ty)?;
        context.module_plan.temps.bodies[patch].push_capture(budget, capture, slot)?;
    }
    Ok(())
}

fn schedule_children(
    budget: &dyn Budget,
    context: &mut BodyContext<'_, '_>,
    expr: ExprId,
    pending: &mut Pending<ExprId>,
    parent: ExprId,
) -> Result<()> {
    let ast = context.ast;
    budget.work(1)?;
    match &ast.expr(expr).kind {
        ExprKind::Hole
        | ExprKind::Break
        | ExprKind::Continue
        | ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Name(_) => {}
        ExprKind::Closure { body, .. } => schedule_body(budget, context, expr, *body, None)?,
        ExprKind::Spawn(thunk) if matches!(ast.expr(*thunk).kind, ExprKind::Closure { .. }) => {
            if let ExprKind::Closure { body, .. } = &ast.expr(*thunk).kind {
                schedule_body(budget, context, *thunk, *body, Some(parent))?;
            }
        }
        ExprKind::Supervise { policy, thunk } => {
            if let ExprKind::Closure { body, .. } = &ast.expr(*thunk).kind {
                schedule_body(budget, context, *thunk, *body, Some(parent))?;
            }
            if let Some(policy) = policy {
                pending.push(budget, || *policy)?;
            }
        }
        ExprKind::Return(value) => {
            if let Some(value) = value {
                pending.push(budget, || *value)?;
            }
        }
        ExprKind::Str(parts) => schedule_holes(budget, parts, pending)?,
        ExprKind::Field { base, .. }
        | ExprKind::Unary { operand: base, .. }
        | ExprKind::Try(base)
        | ExprKind::Spawn(base)
        | ExprKind::Scope { body: base, .. } => pending.push(budget, || *base)?,
        ExprKind::MethodCall { base, args, .. }
        | ExprKind::Call {
            callee: base, args, ..
        } => {
            for arg in args.iter().rev() {
                budget.work(1)?;
                pending.push(budget, || arg.value)?;
            }
            pending.push(budget, || *base)?;
        }
        ExprKind::Index { base, index }
        | ExprKind::Range {
            start: base,
            end: index,
            ..
        }
        | ExprKind::Binary {
            lhs: base,
            rhs: index,
            ..
        } => {
            pending.push(budget, || *index)?;
            pending.push(budget, || *base)?;
        }
        ExprKind::Chain { operands, .. } => {
            for operand in operands.iter().rev() {
                budget.work(1)?;
                pending.push(budget, || *operand)?;
            }
        }
        ExprKind::If {
            condition,
            then_branch,
            else_branch,
        } => schedule_if(budget, *condition, *then_branch, *else_branch, pending)?,
        ExprKind::Match {
            scrutinee, arms, ..
        } => schedule_match(budget, *scrutinee, arms, pending)?,
        ExprKind::Block(block) => schedule_block(budget, ast, block, pending)?,
        ExprKind::Missing(items) | ExprKind::List(items) | ExprKind::Tuple(items) => {
            for item in items.iter().rev() {
                budget.work(1)?;
                pending.push(budget, || *item)?;
            }
        }
        ExprKind::MapLit(entries) => {
            for (key, value) in entries.iter().rev() {
                budget.work(1)?;
                pending.push(budget, || *value)?;
                pending.push(budget, || *key)?;
            }
        }
    }
    Ok(())
}

fn schedule_body(
    budget: &dyn Budget,
    context: &mut BodyContext<'_, '_>,
    key: ExprId,
    body: ExprId,
    spawned_from: Option<ExprId>,
) -> Result<()> {
    let (tables, module) = (context.tables, context.module);
    if is_published_closure_body(budget, tables, key)? {
        context.bodies.push(budget, || BodyTask {
            module,
            key,
            body,
            spawned_from,
        })?;
    }
    Ok(())
}

fn schedule_holes(
    budget: &dyn Budget,
    parts: &[ast::StrPart],
    pending: &mut Pending<ExprId>,
) -> Result<()> {
    for part in parts.iter().rev() {
        budget.work(1)?;
        if let ast::StrPart::Hole { expr, .. } = part {
            pending.push(budget, || *expr)?;
        }
    }
    Ok(())
}

fn schedule_if(
    budget: &dyn Budget,
    condition: ExprId,
    then_branch: ExprId,
    else_branch: Option<ExprId>,
    pending: &mut Pending<ExprId>,
) -> Result<()> {
    if let Some(branch) = else_branch {
        pending.push(budget, || branch)?;
    }
    pending.push(budget, || then_branch)?;
    pending.push(budget, || condition)?;
    Ok(())
}

fn schedule_match(
    budget: &dyn Budget,
    scrutinee: ExprId,
    arms: &[ast::MatchArm],
    pending: &mut Pending<ExprId>,
) -> Result<()> {
    for arm in arms.iter().rev() {
        budget.work(1)?;
        pending.push(budget, || arm.body)?;
        if let Some(guard) = arm.guard {
            pending.push(budget, || guard)?;
        }
    }
    pending.push(budget, || scrutinee)
}

fn schedule_block(
    budget: &dyn Budget,
    ast: &ast::Module,
    block: &ast::Block,
    pending: &mut Pending<ExprId>,
) -> Result<()> {
    if let Some(tail) = block.tail {
        pending.push(budget, || tail)?;
    }
    for statement in block.statements.iter().rev() {
        budget.work(1)?;
        schedule_statement(budget, ast, statement, pending)?;
    }
    Ok(())
}

fn schedule_statement(
    budget: &dyn Budget,
    ast: &ast::Module,
    statement: &ast::Stmt,
    pending: &mut Pending<ExprId>,
) -> Result<()> {
    match &statement.kind {
        StmtKind::RejectedFunction(_) => {}
        StmtKind::Let { value, .. } | StmtKind::Expr(value) => {
            pending.push(budget, || *value)?;
        }
        StmtKind::Assign { target, value, .. } => {
            if matches!(ast.expr(*target).kind, ExprKind::Tuple(_)) {
                schedule_assign_target(budget, ast, *target, pending)?;
                pending.push(budget, || *value)?;
            } else {
                pending.push(budget, || *value)?;
                schedule_assign_target(budget, ast, *target, pending)?;
            }
        }
        StmtKind::Loop(loop_) => match loop_ {
            ast::LoopKind::Iter { iterable, body, .. } => {
                pending.push(budget, || *body)?;
                pending.push(budget, || *iterable)?;
            }
            ast::LoopKind::While { condition, body } => {
                pending.push(budget, || *body)?;
                pending.push(budget, || *condition)?;
            }
            ast::LoopKind::Infinite { body } => pending.push(budget, || *body)?,
        },
        StmtKind::Assert { condition, message } => {
            if let Some(message) = message {
                pending.push(budget, || *message)?;
            }
            pending.push(budget, || *condition)?;
        }
    }
    Ok(())
}

// A target's place spine is written, never owned, so it takes no temp.
fn schedule_assign_target(
    budget: &dyn Budget,
    ast: &ast::Module,
    target: ExprId,
    pending: &mut Pending<ExprId>,
) -> Result<()> {
    if matches!(ast.expr(target).kind, ExprKind::Name(_)) {
        return Ok(());
    }
    let mut spine = Pending::new(budget)?;
    spine.push(budget, || target)?;
    while let Some(place) = spine.pop(budget)? {
        budget.work(1)?;
        match &ast.expr(place).kind {
            ExprKind::Name(_) => {}
            ExprKind::Field { base, .. } => spine.push(budget, || *base)?,
            ExprKind::Index { base, index } => {
                pending.push(budget, || *index)?;
                spine.push(budget, || *base)?;
            }
            ExprKind::Tuple(items) => {
                for item in items {
                    budget.work(1)?;
                    spine.push(budget, || *item)?;
                }
            }
            _ => pending.push(budget, || place)?,
        }
    }
    spine.finish(budget)
}
