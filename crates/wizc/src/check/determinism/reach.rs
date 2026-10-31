use crate::ast::{self, ExprId, ExprKind, StmtKind};
use crate::check::definitions::globals::ReachPass;
use crate::check::linear::Definition;
use crate::check::transaction::retire;
use crate::check::types::{FnId, ModuleId};
use crate::check::world::{self, World};
use crate::check::{CallTarget, ModuleTables};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

use super::ReachResult;
use super::storage::Workspace;

pub(super) fn deterministic_reach(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &[ModuleTables],
    workspace: &mut Workspace<'_>,
    mut pass: Option<&mut ReachPass<'_>>,
) -> Result<(), CompilerError> {
    workspace.reach_init(budget, world.fns.len())?;
    for (caller, info) in world.fns.iter().enumerate() {
        budget.work(1)?;
        let mut collect =
            || collect_reach(budget, modules, tables, workspace, info.module, info.body);
        let result = match &mut pass {
            Some(pass) => pass.body(budget, function_definition(budget, caller)?, collect)?,
            None => collect()?,
        };
        if result.local {
            workspace.reach_mark(budget, caller)?;
        }
        for callee in &result.calls {
            budget.work(1)?;
            workspace.reach_edge(budget, caller, *callee)?;
        }
        retire::finish(budget, result, Ok(()))?;
    }
    workspace.propagate_reach(budget)
}

fn collect_reach(
    budget: &dyn Budget,
    modules: &[(String, &ast::Module)],
    tables: &[ModuleTables],
    workspace: &mut Workspace<'_>,
    module: ModuleId,
    body: ExprId,
) -> Result<ReachResult, CompilerError> {
    let mut result = ReachResult::new(budget)?;
    workspace.reach_push(budget, module, body)?;
    while let Some((module, expr)) = workspace.reach_pop(budget)? {
        budget.work(1)?;
        let module_index = (module.0 as usize)
            .checked_sub(world::STD_MODULES)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let ast = modules
            .get(module_index)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?
            .1;
        let found = tables
            .get(module_index)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let mut push = |child| workspace.reach_push(budget, module, child);
        match &ast.expr(expr).kind {
            ExprKind::Closure { body, .. } => {
                push(*body)?;
            }
            ExprKind::Block(block) => {
                if let Some(tail) = block.tail {
                    push(tail)?;
                }
                for statement in block.stmts.iter().rev() {
                    budget.work(1)?;
                    push_statement_children(statement, &mut push)?;
                }
            }
            ExprKind::Str(parts) => {
                for part in parts.iter().rev() {
                    budget.work(1)?;
                    if let ast::StrPart::Hole { expr, .. } = part {
                        push(*expr)?;
                    }
                }
            }
            ExprKind::Try(base) => {
                record_callee(budget, found, expr, &mut result)?;
                push(*base)?;
            }
            ExprKind::Field { base, .. }
            | ExprKind::Unary { operand: base, .. }
            | ExprKind::Spawn(base) => {
                push(*base)?;
            }
            ExprKind::Scope {
                body,
                deterministic,
            } => {
                if *deterministic {
                    budget.work(1)?;
                    result.local = true;
                }
                push(*body)?;
            }
            ExprKind::Return(value) => {
                if let Some(value) = value {
                    push(*value)?;
                }
            }
            ExprKind::MethodCall {
                base: head, args, ..
            }
            | ExprKind::Call {
                callee: head, args, ..
            } => {
                record_callee(budget, found, expr, &mut result)?;
                for arg in args.iter().rev() {
                    budget.work(1)?;
                    push(arg.value)?;
                }
                push(*head)?;
            }
            ExprKind::Index { base, index } => {
                push(*index)?;
                push(*base)?;
            }
            ExprKind::Range { start, end, .. }
            | ExprKind::Binary {
                lhs: start,
                rhs: end,
                ..
            } => {
                push(*end)?;
                push(*start)?;
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                if let Some(other) = else_branch {
                    push(*other)?;
                }
                push(*then_branch)?;
                push(*cond)?;
            }
            ExprKind::Match {
                scrutinee, arms, ..
            } => {
                for arm in arms.iter().rev() {
                    budget.work(1)?;
                    push(arm.body)?;
                    if let Some(guard) = arm.guard {
                        push(guard)?;
                    }
                }
                push(*scrutinee)?;
            }
            ExprKind::Missing(items)
            | ExprKind::List(items)
            | ExprKind::Tuple(items)
            | ExprKind::Chain {
                operands: items, ..
            } => {
                for item in items.iter().rev() {
                    budget.work(1)?;
                    push(*item)?;
                }
            }
            ExprKind::MapLit(entries) => {
                for (key, value) in entries.iter().rev() {
                    budget.work(1)?;
                    push(*value)?;
                    push(*key)?;
                }
            }
            ExprKind::Hole
            | ExprKind::Break
            | ExprKind::Continue
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Name(_) => {}
        }
    }
    budget.poll()?;
    Ok(result)
}

fn push_statement_children(
    statement: &ast::Stmt,
    push: &mut dyn FnMut(ExprId) -> Result<(), CompilerError>,
) -> Result<(), CompilerError> {
    match &statement.kind {
        StmtKind::RejectedFunction(_) => {}
        StmtKind::Let { value, .. } | StmtKind::Assign { value, .. } => {
            push(*value)?;
        }
        StmtKind::Expr(expr) => {
            push(*expr)?;
        }
        StmtKind::Loop(loop_) => match loop_ {
            ast::LoopKind::Iter { iterable, body, .. } => {
                push(*body)?;
                push(*iterable)?;
            }
            ast::LoopKind::While { condition, body } => {
                push(*body)?;
                push(*condition)?;
            }
            ast::LoopKind::Infinite { body } => {
                push(*body)?;
            }
        },
        StmtKind::Assert { cond, message } => {
            if let Some(message) = message {
                push(*message)?;
            }
            push(*cond)?;
        }
    }
    Ok(())
}

fn record_callee(
    budget: &dyn Budget,
    found: &ModuleTables,
    expr: ExprId,
    result: &mut ReachResult,
) -> Result<(), CompilerError> {
    budget.lookup(4)?;
    if let Some(call) = found.call_res.get(&expr)
        && let CallTarget::Fn(id) = call.target
    {
        result.calls.insert_in(budget, id)?;
    }
    Ok(())
}

pub(super) fn function_definition(
    budget: &dyn Budget,
    index: usize,
) -> Result<Definition, CompilerError> {
    Ok(Definition::Function(FnId(
        u32::try_from(index).map_err(|_| budget.overflow_error())?,
    )))
}
