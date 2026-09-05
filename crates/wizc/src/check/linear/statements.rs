use super::driver::{Frame, Use, Work};
use super::*;

impl Walk<'_> {
    pub(super) fn start_stmt(&mut self, stmt: ast::Stmt, work: &mut Work) {
        match stmt.kind {
            StmtKind::Let { target, value, .. } => work.schedule([
                Frame::Expr(value, Use::Value),
                Frame::Let {
                    target,
                    value,
                    span: stmt.span,
                },
            ]),
            StmtKind::Assign { target, value, .. } => work.schedule([
                Frame::Expr(value, Use::Value),
                Frame::AssignTarget {
                    target,
                    gives_linear: self.tables.linear_exprs.contains_key(&value),
                },
                Frame::Assignment {
                    target,
                    value,
                    span: stmt.span,
                },
            ]),
            StmtKind::Expr(expr) => work.schedule([
                Frame::Expr(expr, Use::Value),
                Frame::Discard(expr, stmt.span),
            ]),
            StmtKind::Loop(kind) => work.push(Frame::Loop {
                kind,
                span: stmt.span,
            }),
            StmtKind::Assert { cond, message } => {
                work.schedule([Frame::Unwind(stmt.span), Frame::Flow(Flow::Normal)]);
                if let Some(message) = message {
                    work.push(Frame::Maybe(message));
                }
                work.push(Frame::Expr(cond, Use::Value));
            }
        }
    }

    pub(super) fn start_assignment(&mut self, target: ExprId, gives_linear: bool, work: &mut Work) {
        let span = self.ast.expr(target).span;
        if let Some((PlaceRoot::Local(slot), path)) = self.place(target) {
            if gives_linear {
                self.restore_path(slot, &path, span);
            } else {
                self.read_path(slot, &path, span);
            }
            return;
        }
        match self.ast.expr(target).kind.clone() {
            ExprKind::Field { base, .. } => {
                if gives_linear {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "linear-element-overwritten",
                            span,
                            "assigning here cannot restore a linear value through a dynamic place",
                        )
                        .with_fixit(
                            "move the containing value out before assigning its replacement",
                            Vec::new(),
                            crate::diagnostics::Applicability::MaybeIncorrect,
                        ),
                    );
                }
                work.push(Frame::Expr(base, Use::Borrow));
            }
            ExprKind::Index { base, index } => {
                if gives_linear {
                    self.diagnostics.push(Diagnostic::error(
                        "linear-element-overwritten", span,
                        "assigning here would overwrite a live linear element",
                    ).with_fixit(
                        "remove the old element with a consuming operation before inserting the new one",
                        Vec::new(), crate::diagnostics::Applicability::MaybeIncorrect,
                    ));
                }
                work.schedule([
                    Frame::Expr(base, Use::Borrow),
                    Frame::Expr(index, Use::Value),
                ]);
            }
            ExprKind::Tuple(targets) => {
                for target in targets.into_iter().rev() {
                    let gives_linear = self.tables.linear_exprs.contains_key(&target);
                    work.push(Frame::AssignTarget {
                        target,
                        gives_linear,
                    });
                }
            }
            _ => {}
        }
    }
}
