use crate::ast;
use crate::check::transaction::retire::Retirement;
use crate::check::types::{ConstId, ModuleId};
use crate::check::world::{ValueDef, World};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

use super::{owned_vec, push_scalar};

pub(super) fn collect(
    budget: &dyn Budget,
    world: &World,
    module_id: ModuleId,
    ast: &ast::Module,
    expr: ast::ExprId,
) -> Result<Vec<ConstId>, CompilerError> {
    budget.work(1)?;
    budget.nodes(1)?;
    let mut found = owned_vec(budget)?;
    let mut found_capacity = 0;
    let mut pending = owned_vec(budget)?;
    let mut pending_capacity = 0;
    push_scalar(budget, &mut pending, &mut pending_capacity, || expr)?;
    while !pending.is_empty() {
        budget.work(2)?; // Continuation dispatch and the consumed scalar frame.
        let expr = pending.pop().expect("a pending constant expression");
        budget.work(1)?;
        match &ast.expr(expr).kind {
            ast::ExprKind::Name(name) => {
                lookup(budget, name)?;
                if let Some(ValueDef::Const(id)) = world.module(module_id).values.get(name) {
                    push_scalar(budget, &mut found, &mut found_capacity, || *id)?;
                }
            }
            ast::ExprKind::Unary { operand, .. } => {
                push_scalar(budget, &mut pending, &mut pending_capacity, || *operand)?;
            }
            ast::ExprKind::Binary { lhs, rhs, .. } => {
                push_scalar(budget, &mut pending, &mut pending_capacity, || *rhs)?;
                push_scalar(budget, &mut pending, &mut pending_capacity, || *lhs)?;
            }
            ast::ExprKind::Range { start, end, .. } => {
                push_scalar(budget, &mut pending, &mut pending_capacity, || *end)?;
                push_scalar(budget, &mut pending, &mut pending_capacity, || *start)?;
            }
            ast::ExprKind::Tuple(elements)
            | ast::ExprKind::List(elements)
            | ast::ExprKind::Chain {
                operands: elements, ..
            } => {
                for expr in elements.iter().rev() {
                    push_scalar(budget, &mut pending, &mut pending_capacity, || *expr)?;
                }
            }
            ast::ExprKind::MapLit(entries) => {
                for (key, value) in entries.iter().rev() {
                    budget.work(1)?;
                    push_scalar(budget, &mut pending, &mut pending_capacity, || *value)?;
                    push_scalar(budget, &mut pending, &mut pending_capacity, || *key)?;
                }
            }
            ast::ExprKind::Call {
                callee: head, args, ..
            }
            | ast::ExprKind::MethodCall {
                base: head, args, ..
            } => {
                for arg in args.iter().rev() {
                    push_scalar(budget, &mut pending, &mut pending_capacity, || arg.value)?;
                }
                push_scalar(budget, &mut pending, &mut pending_capacity, || *head)?;
            }
            ast::ExprKind::Field {
                base,
                name,
                optional: false,
            } => {
                budget.work(1)?;
                let target = imported_value(budget, world, module_id, ast, *base, &name.text)?;
                if let Some(ValueDef::Const(id)) = target {
                    push_scalar(budget, &mut found, &mut found_capacity, || *id)?;
                } else {
                    push_scalar(budget, &mut pending, &mut pending_capacity, || *base)?;
                }
            }
            ast::ExprKind::Field { base, .. } => {
                push_scalar(budget, &mut pending, &mut pending_capacity, || *base)?;
            }
            ast::ExprKind::Str(parts) => {
                for part in parts.iter().rev() {
                    budget.work(1)?;
                    if let ast::StrPart::Hole { expr, .. } = part {
                        push_scalar(budget, &mut pending, &mut pending_capacity, || *expr)?;
                    }
                }
            }
            _ => {}
        }
    }
    budget.work(pending.retirement_work_in(budget)?)?;
    budget.poll()?;
    Ok(found)
}

fn lookup(budget: &dyn Budget, name: &str) -> Result<(), CompilerError> {
    budget.lookup(u64::try_from(name.len()).map_err(|_| budget.overflow_error())?)
}

fn imported_value<'world>(
    budget: &dyn Budget,
    world: &'world World,
    module_id: ModuleId,
    ast: &ast::Module,
    base: ast::ExprId,
    name: &str,
) -> Result<Option<&'world ValueDef>, CompilerError> {
    let ast::ExprKind::Name(module) = &ast.expr(base).kind else {
        return Ok(None);
    };
    lookup(budget, module)?;
    let Some(id) = world.module(module_id).imports.get(module) else {
        return Ok(None);
    };
    lookup(budget, name)?;
    Ok(world.module(*id).values.get(name))
}
