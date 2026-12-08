//! The walk over a checked body and the admission test that the plan passes share.

use crate::ast::{self, ExprKind, StmtKind};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::diagnostics::Severity;
use crate::project::ModuleData;
use wizir::ids::{ExprId, Site};

use super::ModuleTables;
use super::transaction::retire::{self, FixedRetirement, Retirement, TransferredVec};
use wizir::ids::ModuleId;
use wizir::language::std_modules;

type Result<T> = std::result::Result<T, CompilerError>;

#[derive(Clone, Copy)]
pub(super) enum Node<'statement> {
    Expr(ExprId),
    Pat(wizir::ids::PatId),
    Stmt(Site, &'statement ast::Stmt),
}

retire::scalars!(Node<'_>);

/// Whether the program checked without errors or marked names, so plans can read its tables.
pub(super) fn admits_plans(
    budget: &dyn Budget,
    modules: &[ModuleData],
    fallback: Option<&ModuleData>,
    tables: &[ModuleTables],
) -> Result<bool> {
    for module in modules.iter().chain(fallback) {
        let mut rejected = false;
        module.visit_frontend_diagnostics_in(budget, |diagnostic| {
            budget.work(1)?;
            rejected |= diagnostic.severity == Severity::Error;
            Ok(())
        })?;
        if rejected {
            return Ok(false);
        }
    }
    for table in tables {
        budget.work(1)?;
        if !table.marked_names.is_empty() {
            return Ok(false);
        }
        for diagnostic in &table.diagnostics {
            budget.work(1)?;
            if diagnostic.severity == Severity::Error {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

pub(super) fn walk_body<'ast>(
    budget: &dyn Budget,
    ast: &'ast ast::Module,
    body: ExprId,
    visit: impl FnMut(Node<'ast>) -> Result<bool>,
) -> Result<()> {
    let root = match ast.exprs.get(body.0 as usize).map(|expr| &expr.kind) {
        Some(ExprKind::Closure { body, .. }) => *body,
        _ => body,
    };
    walk(budget, ast, Node::Expr(root), visit)
}

/// A walk of a node and, while `visit` says so, its contents, stopping at nested closures.
pub(super) fn walk<'ast>(
    budget: &dyn Budget,
    ast: &'ast ast::Module,
    root: Node<'ast>,
    mut visit: impl FnMut(Node<'ast>) -> Result<bool>,
) -> Result<()> {
    let mut pending = TransferredVec::new(budget)?;
    let result = (|| {
        push(budget, &mut pending, root)?;
        while let Some(node) = pop(budget, &mut pending)? {
            budget.work(1)?;
            if !visit(node)? {
                continue;
            }
            match node {
                Node::Stmt(_, statement) => {
                    push_statement_children(budget, &mut pending, statement)?;
                }
                Node::Pat(pat) => push_pat_children(budget, ast, &mut pending, pat)?,
                Node::Expr(expr) => push_expr_children(budget, ast, &mut pending, expr)?,
            }
        }
        Ok(())
    })();
    pending.finish().finish_in(budget, result)
}

pub(super) fn pop<T: Retirement + Copy>(
    budget: &dyn Budget,
    values: &mut TransferredVec<T>,
) -> Result<Option<T>> {
    let next = values.pop_retired_scratch(budget)?;
    let value = *next.as_ref();
    next.finish_in(budget, Ok(value))
}

pub(super) fn push<T: FixedRetirement + Retirement + Copy>(
    budget: &dyn Budget,
    values: &mut TransferredVec<T>,
    value: T,
) -> Result<()> {
    values.try_push_with(budget, || {
        retire::prepare_transfer_with(budget, T::RETIREMENT_WORK)?.create(|| value)
    })
}

/// The id of the module at this position among the user's modules.
pub(super) fn user_module_id(budget: &dyn Budget, index: usize) -> Result<ModuleId> {
    index
        .checked_add(std_modules())
        .and_then(|id| u32::try_from(id).ok())
        .map(ModuleId)
        .ok_or_else(|| budget.overflow_error())
}

/// The position of a module among `count` user modules, if it is one of them.
pub(super) fn user_module_index(
    budget: &dyn Budget,
    module: ModuleId,
    count: usize,
) -> Result<Option<usize>> {
    budget.work(1)?;
    Ok((module.0 as usize)
        .checked_sub(std_modules())
        .filter(|index| *index < count))
}

fn push_statement_children<'ast>(
    budget: &dyn Budget,
    pending: &mut TransferredVec<Node<'ast>>,
    statement: &'ast ast::Stmt,
) -> Result<()> {
    match &statement.kind {
        StmtKind::Expr(value) => push(budget, pending, Node::Expr(*value))?,
        StmtKind::Let { value, target, .. } => {
            push(budget, pending, Node::Expr(*value))?;
            push(budget, pending, Node::Pat(*target))?;
        }
        StmtKind::Assign { target, value, .. } => {
            push(budget, pending, Node::Expr(*value))?;
            push(budget, pending, Node::Expr(*target))?;
        }
        StmtKind::Assert { condition, message } => {
            if let Some(message) = message {
                push(budget, pending, Node::Expr(*message))?;
            }
            push(budget, pending, Node::Expr(*condition))?;
        }
        StmtKind::Loop(kind) => match kind {
            ast::LoopKind::Iter {
                iterable,
                pat,
                body,
            } => {
                push(budget, pending, Node::Expr(*body))?;
                push(budget, pending, Node::Pat(*pat))?;
                push(budget, pending, Node::Expr(*iterable))?;
            }
            ast::LoopKind::While { condition, body } => {
                push(budget, pending, Node::Expr(*body))?;
                push(budget, pending, Node::Expr(*condition))?;
            }
            ast::LoopKind::Infinite { body } => push(budget, pending, Node::Expr(*body))?,
        },
        StmtKind::RejectedFunction(function) => {
            push(budget, pending, Node::Expr(function.body))?;
            for parameter in function.params.iter().rev() {
                if let Some(default) = parameter.default {
                    push(budget, pending, Node::Expr(default))?;
                }
                push(budget, pending, Node::Pat(parameter.pat))?;
            }
        }
    }
    Ok(())
}

fn push_pat_children<'ast>(
    budget: &dyn Budget,
    ast: &'ast ast::Module,
    pending: &mut TransferredVec<Node<'ast>>,
    pat: wizir::ids::PatId,
) -> Result<()> {
    let Some(pattern) = ast.pats.get(pat.0 as usize) else {
        return Ok(());
    };
    match &pattern.kind {
        ast::PatKind::Missing(children) => {
            for child in children.iter().rev() {
                push(budget, pending, Node::Expr(*child))?;
            }
        }
        ast::PatKind::Wildcard(children)
        | ast::PatKind::Tuple(children)
        | ast::PatKind::Or(children) => {
            for child in children.iter().rev() {
                push(budget, pending, Node::Pat(*child))?;
            }
        }
        ast::PatKind::Path {
            args: Some(args), ..
        } => {
            for argument in args.args.iter().rev() {
                push(budget, pending, Node::Pat(argument.pat))?;
            }
        }
        ast::PatKind::Path { args: None, .. }
        | ast::PatKind::LitInt(_)
        | ast::PatKind::LitBool(_)
        | ast::PatKind::LitStr(_)
        | ast::PatKind::Range { .. } => {}
    }
    Ok(())
}

fn push_expr_children<'ast>(
    budget: &dyn Budget,
    ast: &'ast ast::Module,
    pending: &mut TransferredVec<Node<'ast>>,
    id: ExprId,
) -> Result<()> {
    let Some(expr) = ast.exprs.get(id.0 as usize) else {
        return Ok(());
    };
    match &expr.kind {
        ExprKind::Missing(items)
        | ExprKind::List(items)
        | ExprKind::Tuple(items)
        | ExprKind::Chain {
            operands: items, ..
        } => {
            for item in items.iter().rev() {
                push(budget, pending, Node::Expr(*item))?;
            }
        }
        ExprKind::Hole
        | ExprKind::Break
        | ExprKind::Continue
        | ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Name(_)
        | ExprKind::Closure { .. } => {}
        ExprKind::Return(value) => {
            if let Some(value) = value {
                push(budget, pending, Node::Expr(*value))?;
            }
        }
        ExprKind::Str(parts) => {
            for part in parts.iter().rev() {
                budget.work(1)?;
                if let ast::StrPart::Hole { expr, .. } = part {
                    push(budget, pending, Node::Expr(*expr))?;
                }
            }
        }
        ExprKind::Field { base, .. }
        | ExprKind::Unary { operand: base, .. }
        | ExprKind::Try(base)
        | ExprKind::Spawn(base)
        | ExprKind::Scope { body: base, .. } => push(budget, pending, Node::Expr(*base))?,
        ExprKind::Supervise { policy, thunk } => {
            push(budget, pending, Node::Expr(*thunk))?;
            if let Some(policy) = policy {
                push(budget, pending, Node::Expr(*policy))?;
            }
        }
        ExprKind::MethodCall { base, args, .. }
        | ExprKind::Call {
            callee: base, args, ..
        } => {
            for arg in args.iter().rev() {
                push(budget, pending, Node::Expr(arg.value))?;
            }
            push(budget, pending, Node::Expr(*base))?;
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
            push(budget, pending, Node::Expr(*index))?;
            push(budget, pending, Node::Expr(*base))?;
        }
        ExprKind::If {
            condition,
            then_branch,
            else_branch,
        } => {
            if let Some(other) = else_branch {
                push(budget, pending, Node::Expr(*other))?;
            }
            push(budget, pending, Node::Expr(*then_branch))?;
            push(budget, pending, Node::Expr(*condition))?;
        }
        ExprKind::Match {
            scrutinee, arms, ..
        } => push_match_children(budget, pending, *scrutinee, arms)?,
        ExprKind::Block(block) => push_block_children(budget, pending, id, block)?,
        ExprKind::MapLit(items) => {
            for (key, value) in items.iter().rev() {
                push(budget, pending, Node::Expr(*value))?;
                push(budget, pending, Node::Expr(*key))?;
            }
        }
    }
    Ok(())
}

fn push_block_children<'ast>(
    budget: &dyn Budget,
    pending: &mut TransferredVec<Node<'ast>>,
    id: ExprId,
    block: &'ast ast::Block,
) -> Result<()> {
    if let Some(tail) = block.tail {
        push(budget, pending, Node::Expr(tail))?;
    }
    for (index, statement) in block.statements.iter().enumerate().rev() {
        let index = u32::try_from(index).map_err(|_| budget.overflow_error())?;
        push(
            budget,
            pending,
            Node::Stmt(Site::Stmt(id, index), statement),
        )?;
    }
    Ok(())
}

fn push_match_children(
    budget: &dyn Budget,
    pending: &mut TransferredVec<Node<'_>>,
    scrutinee: ExprId,
    arms: &[ast::MatchArm],
) -> Result<()> {
    for arm in arms.iter().rev() {
        push(budget, pending, Node::Expr(arm.body))?;
        if let Some(guard) = arm.guard {
            push(budget, pending, Node::Expr(guard))?;
        }
        push(budget, pending, Node::Pat(arm.pat))?;
    }
    push(budget, pending, Node::Expr(scrutinee))
}
