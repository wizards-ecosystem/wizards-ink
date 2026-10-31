use crate::ast;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

use super::super::transaction::retire::Retirement;
use super::super::types::{ConstId, ModuleId};
use super::super::world::{ValueDef, World};
use super::{push, vector};

pub(super) fn collect(
    budget: &dyn Budget,
    world: &World,
    module_id: ModuleId,
    ast: &ast::Module,
    expr: ast::ExprId,
) -> Result<Vec<ConstId>, CompilerError> {
    budget.work(1)?;
    budget.nodes(1)?;
    let mut out = vector(budget)?;
    let mut output_capacity = 0;
    let mut pending = vector(budget)?;
    let mut pending_capacity = 0;
    push(budget, &mut pending, &mut pending_capacity, || expr)?;
    while !pending.is_empty() {
        budget.work(2)?; // Continuation dispatch and the consumed scalar frame.
        let expr = pending.pop().expect("a pending constant expression");
        budget.work(1)?;
        match &ast.expr(expr).kind {
            ast::ExprKind::Name(name) => {
                lookup(budget, name)?;
                if let Some(ValueDef::Const(id)) = world.module(module_id).values.get(name) {
                    push(budget, &mut out, &mut output_capacity, || *id)?;
                }
            }
            ast::ExprKind::Unary { operand, .. } => {
                push(budget, &mut pending, &mut pending_capacity, || *operand)?
            }
            ast::ExprKind::Binary { lhs, rhs, .. } => {
                push(budget, &mut pending, &mut pending_capacity, || *rhs)?;
                push(budget, &mut pending, &mut pending_capacity, || *lhs)?;
            }
            ast::ExprKind::Range { start, end, .. } => {
                push(budget, &mut pending, &mut pending_capacity, || *end)?;
                push(budget, &mut pending, &mut pending_capacity, || *start)?;
            }
            ast::ExprKind::Tuple(elems)
            | ast::ExprKind::List(elems)
            | ast::ExprKind::Chain {
                operands: elems, ..
            } => {
                for expr in elems.iter().rev() {
                    push(budget, &mut pending, &mut pending_capacity, || *expr)?;
                }
            }
            ast::ExprKind::MapLit(entries) => {
                for (key, value) in entries.iter().rev() {
                    budget.work(1)?;
                    push(budget, &mut pending, &mut pending_capacity, || *value)?;
                    push(budget, &mut pending, &mut pending_capacity, || *key)?;
                }
            }
            ast::ExprKind::Call { callee, args, .. } => {
                for arg in args.iter().rev() {
                    push(budget, &mut pending, &mut pending_capacity, || arg.value)?;
                }
                push(budget, &mut pending, &mut pending_capacity, || *callee)?;
            }
            ast::ExprKind::MethodCall { base, args, .. } => {
                for arg in args.iter().rev() {
                    push(budget, &mut pending, &mut pending_capacity, || arg.value)?;
                }
                push(budget, &mut pending, &mut pending_capacity, || *base)?;
            }
            ast::ExprKind::Field {
                base,
                name,
                optional: false,
            } => {
                budget.work(1)?;
                let target = match &ast.expr(*base).kind {
                    ast::ExprKind::Name(module) => {
                        lookup(budget, module)?;
                        match world.module(module_id).imports.get(module) {
                            Some(id) => {
                                lookup(budget, &name.text)?;
                                world.module(*id).values.get(&name.text)
                            }
                            None => None,
                        }
                    }
                    _ => None,
                };
                if let Some(ValueDef::Const(id)) = target {
                    push(budget, &mut out, &mut output_capacity, || *id)?;
                } else {
                    push(budget, &mut pending, &mut pending_capacity, || *base)?;
                }
            }
            ast::ExprKind::Field { base, .. } => {
                push(budget, &mut pending, &mut pending_capacity, || *base)?
            }
            ast::ExprKind::Str(parts) => {
                for part in parts.iter().rev() {
                    budget.work(1)?;
                    if let ast::StrPart::Hole { expr, .. } = part {
                        push(budget, &mut pending, &mut pending_capacity, || *expr)?;
                    }
                }
            }
            _ => {}
        }
    }
    budget.work(pending.retirement_work_in(budget)?)?;
    budget.poll()?;
    Ok(out)
}

fn lookup(budget: &dyn Budget, name: &str) -> Result<(), CompilerError> {
    budget.lookup(u64::try_from(name.len()).map_err(|_| budget.overflow_error())?)
}
