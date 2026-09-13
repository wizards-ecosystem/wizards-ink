use super::storage::{ModuleOutput, Result};
use super::*;
use crate::check::transaction::retire::{self, FixedRetirement, Retirement, admit};
use crate::compiler_control::materialize::reserve_vec;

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
}

impl FixedRetirement for BodyTask {
    const RETIREMENT_WORK: u64 = 1;
}

impl Retirement for BodyTask {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        retire::record(budget, [])
    }
}

struct BodyContext<'a, 'b> {
    ast: &'a ast::Module,
    tables: &'a ModuleTables,
    output: &'b mut ModuleOutput,
    bodies: &'b mut Pending<BodyTask>,
    module: ModuleId,
}

pub(super) fn allocate_temps(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &[ModuleTables],
    output: &mut [ModuleOutput],
) -> Result<()> {
    let mut bodies = Pending::new(budget)?;
    for info in &world.fns {
        budget.work(1)?;
        bodies.push(budget, || BodyTask {
            module: info.module,
            key: info.body,
            body: info.body,
        })?;
        for param in &info.params {
            budget.work(1)?;
            if let Some(default) = param.default {
                bodies.push(budget, || BodyTask {
                    module: info.module,
                    key: default,
                    body: default,
                })?;
            }
        }
    }
    for info in &world.tests {
        budget.work(1)?;
        bodies.push(budget, || BodyTask {
            module: info.module,
            key: info.body,
            body: info.body,
        })?;
    }

    while let Some(BodyTask { module, key, body }) = bodies.pop(budget)? {
        let table = table_index(budget, module, tables.len())?;
        let ast = module_ast(budget, modules, module)?;
        let mut context = BodyContext {
            ast,
            tables: &tables[table],
            output: &mut output[table],
            bodies: &mut bodies,
            module,
        };
        allocate_body_temps(budget, &mut context, key, body)?;
    }
    bodies.finish(budget)
}

fn allocate_body_temps(
    budget: &dyn Budget,
    context: &mut BodyContext<'_, '_>,
    info_key: ExprId,
    body: ExprId,
) -> Result<()> {
    budget.lookup(4)?;
    let info = context
        .tables
        .bodies
        .get(&info_key)
        .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
    let patch = context.output.temps.start_body(budget, info_key)?;
    let mut next_slot = info.slots;
    let mut expressions = Pending::new(budget)?;
    expressions.push(budget, || body)?;
    while let Some(expr) = expressions.pop(budget)? {
        budget.work(1)?;
        budget.lookup(4)?;
        if let Some(ty) = context.tables.linear_exprs.get(&expr) {
            budget.lookup(4)?;
            let present = context.tables.linear_temps.contains_key(&expr)
                || context.output.temps.get(budget, expr)?.is_some();
            if !present {
                let slot = next_slot;
                next_slot = next_slot
                    .checked_add(1)
                    .ok_or_else(|| budget.overflow_error())?;
                context
                    .output
                    .temps
                    .insert(budget, patch, expr, slot, ty.copy_in(budget)?)?;
            }
        }
        schedule_children(
            budget,
            context.ast,
            context.tables,
            expr,
            &mut expressions,
            context.bodies,
            context.module,
        )?;
    }
    expressions.finish(budget)
}

fn schedule_children(
    budget: &dyn Budget,
    ast: &ast::Module,
    tables: &ModuleTables,
    expr: ExprId,
    pending: &mut Pending<ExprId>,
    bodies: &mut Pending<BodyTask>,
    module: ModuleId,
) -> Result<()> {
    budget.work(1)?;
    match &ast.expr(expr).kind {
        ExprKind::Missing
        | ExprKind::Hole
        | ExprKind::Break
        | ExprKind::Continue
        | ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Name(_) => {}
        ExprKind::Closure { body, .. } => {
            if published_closure_body(budget, tables, expr)? {
                bodies.push(budget, || BodyTask {
                    module,
                    key: expr,
                    body: *body,
                })?;
            }
        }
        ExprKind::Return(value) => {
            if let Some(value) = value {
                pending.push(budget, || *value)?;
            }
        }
        ExprKind::Str(parts) => {
            for part in parts.iter().rev() {
                budget.work(1)?;
                if let ast::StrPart::Hole { expr, .. } = part {
                    pending.push(budget, || *expr)?;
                }
            }
        }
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
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            if let Some(branch) = else_branch {
                pending.push(budget, || *branch)?;
            }
            pending.push(budget, || *then_branch)?;
            pending.push(budget, || *cond)?;
        }
        ExprKind::Match { scrutinee, arms } => {
            for arm in arms.iter().rev() {
                budget.work(1)?;
                pending.push(budget, || arm.body)?;
                if let Some(guard) = arm.guard {
                    pending.push(budget, || guard)?;
                }
            }
            pending.push(budget, || *scrutinee)?;
        }
        ExprKind::Block(block) => {
            if let Some(tail) = block.tail {
                pending.push(budget, || tail)?;
            }
            for stmt in block.stmts.iter().rev() {
                budget.work(1)?;
                match &stmt.kind {
                    StmtKind::Let { value, .. }
                    | StmtKind::Assign { value, .. }
                    | StmtKind::Expr(value) => pending.push(budget, || *value)?,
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
                    StmtKind::Assert { cond, message } => {
                        if let Some(message) = message {
                            pending.push(budget, || *message)?;
                        }
                        pending.push(budget, || *cond)?;
                    }
                }
            }
        }
        ExprKind::List(items) | ExprKind::Tuple(items) => {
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

pub(super) fn pattern_nodes(
    budget: &dyn Budget,
    ast: &ast::Module,
    root: ast::PatId,
) -> Result<Vec<ast::PatId>> {
    budget.nodes(1)?;
    let mut found = admit(budget, 1, Vec::new)?;
    let mut found_capacity = 0;
    let mut pending = Pending::new(budget)?;
    pending.push(budget, || root)?;
    while let Some(pat) = pending.pop(budget)? {
        budget.work(1)?;
        budget.nodes(1)?;
        let required = found
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut found, &mut found_capacity, required)?;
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
