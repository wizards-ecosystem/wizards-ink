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
