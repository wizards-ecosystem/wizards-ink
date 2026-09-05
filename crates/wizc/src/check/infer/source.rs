use super::*;

pub(super) fn statement_children(stmt: &ast::Stmt) -> Vec<ExprId> {
    use ast::{LoopKind as L, StmtKind as S};
    match &stmt.kind {
        S::Expr(expr) | S::Let { value: expr, .. } => vec![*expr],
        S::Assert { cond, message } => std::iter::once(*cond).chain(*message).collect(),
        S::Assign { target, value, .. } => vec![*target, *value],
        S::Loop(loop_) => match loop_ {
            L::Iter { iterable, body, .. } => vec![*iterable, *body],
            L::While { condition, body } => vec![*condition, *body],
            L::Infinite { body } => vec![*body],
        },
    }
}

pub(super) fn children(ast: &ast::Module, expr: ExprId) -> Vec<ExprId> {
    match &ast.expr(expr).kind {
        ExprKind::Field { base, .. }
        | ExprKind::Unary { operand: base, .. }
        | ExprKind::Closure { body: base, .. }
        | ExprKind::Scope { body: base, .. }
        | ExprKind::Try(base)
        | ExprKind::Spawn(base) => vec![*base],
        ExprKind::MethodCall { base, args, .. }
        | ExprKind::Call {
            callee: base, args, ..
        } => std::iter::once(*base)
            .chain(args.iter().map(|arg| arg.value))
            .collect(),
        ExprKind::Index {
            base: lhs,
            index: rhs,
        }
        | ExprKind::Range {
            start: lhs,
            end: rhs,
            ..
        }
        | ExprKind::Binary { lhs, rhs, .. } => vec![*lhs, *rhs],
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => [*cond, *then_branch]
            .into_iter()
            .chain(*else_branch)
            .collect(),
        ExprKind::Match { scrutinee, arms } => std::iter::once(*scrutinee)
            .chain(
                arms.iter()
                    .flat_map(|arm| arm.guard.into_iter().chain(std::iter::once(arm.body))),
            )
            .collect(),
        ExprKind::Block(block) => block
            .stmts
            .iter()
            .flat_map(statement_children)
            .chain(block.tail)
            .collect(),
        ExprKind::Str(parts) => parts
            .iter()
            .filter_map(|part| match part {
                StrPart::Hole { expr, .. } => Some(*expr),
                StrPart::Text(_) => None,
            })
            .collect(),
        ExprKind::List(items) | ExprKind::Tuple(items) => items.clone(),
        ExprKind::MapLit(entries) => entries
            .iter()
            .flat_map(|(key, value)| [*key, *value])
            .collect(),
        ExprKind::Return(value) => value.iter().copied().collect(),
        ExprKind::Missing
        | ExprKind::Hole
        | ExprKind::Break
        | ExprKind::Continue
        | ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Name(_) => Vec::new(),
    }
}

pub(super) fn collect_recovery_marks(
    ast: &ast::Module,
    expr: ExprId,
    holes: &mut Vec<ExprId>,
    missing: &mut bool,
) {
    let mut pending = vec![expr];
    while let Some(expr) = pending.pop() {
        match &ast.expr(expr).kind {
            ExprKind::Hole => holes.push(expr),
            ExprKind::Missing => *missing = true,
            _ => pending.extend(children(ast, expr).into_iter().rev()),
        }
    }
}

enum Access {
    Expr(ExprId),
    Path(ExprId),
}

pub(super) fn collect_accesses(
    ast: &ast::Module,
    tables: &ModuleTables,
    expr: ExprId,
    f: &mut impl FnMut(StorageRoot, &str, &[Seg]),
) {
    let mut pending = vec![Access::Expr(expr)];
    while let Some(step) = pending.pop() {
        let expr = match step {
            Access::Expr(expr) => expr,
            Access::Path(expr) => {
                match &ast.expr(expr).kind {
                    ExprKind::Field { base, .. } => pending.push(Access::Path(*base)),
                    ExprKind::Index { base, index } => {
                        pending.push(Access::Expr(*index));
                        pending.push(Access::Path(*base));
                    }
                    _ => {}
                }
                continue;
            }
        };
        match &ast.expr(expr).kind {
            ExprKind::Name(name) => {
                if let Some(root) = tables.storage_roots.get(&expr) {
                    f(*root, name, &[]);
                }
            }
            ExprKind::Field { .. } | ExprKind::Index { .. } => {
                if let Some(path) = access_path(ast, tables, expr) {
                    f(path.storage, &path.name, &path.segs);
                    pending.push(Access::Path(expr));
                } else {
                    pending.extend(children(ast, expr).into_iter().rev().map(Access::Expr));
                }
            }
            _ => pending.extend(children(ast, expr).into_iter().rev().map(Access::Expr)),
        }
    }
}
