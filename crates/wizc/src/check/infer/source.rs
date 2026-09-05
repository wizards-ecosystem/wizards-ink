use super::*;

pub(super) fn statement_children(stmt: &ast::Stmt) -> Vec<ExprId> {
    stmt.expression_children()
}

pub(super) fn children(ast: &ast::Module, expr: ExprId) -> Vec<ExprId> {
    ast.expression_children(expr)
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
