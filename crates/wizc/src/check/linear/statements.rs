use super::driver::{Frame, Use, Work};
use super::*;

impl<'a> Walk<'a> {
    pub(super) fn start_stmt(&mut self, stmt: &'a ast::Stmt, work: &mut Work<'a>) -> Result<()> {
        match &stmt.kind {
            StmtKind::Let { target, value, .. } => {
                work.push(|| Frame::Let {
                    target: *target,
                    value: *value,
                    span: stmt.span,
                })?;
                work.push(|| Frame::Expr(*value, Use::Value))?;
            }
            StmtKind::Assign { target, value, .. } => {
                self.budget.lookup(4)?;
                let gives_linear = self.tables.linear_exprs.contains_key(value);
                work.push(|| Frame::Assignment {
                    target: *target,
                    value: *value,
                    span: stmt.span,
                })?;
                work.push(|| Frame::AssignTarget {
                    target: *target,
                    gives_linear,
                })?;
                work.push(|| Frame::Expr(*value, Use::Value))?;
            }
            StmtKind::Expr(expr) => {
                work.push(|| Frame::Discard(*expr, stmt.span))?;
                work.push(|| Frame::Expr(*expr, Use::Value))?;
            }
            StmtKind::Loop(kind) => work.push(|| Frame::Loop {
                kind,
                span: stmt.span,
            })?,
            StmtKind::Assert { cond, message } => {
                work.push(|| Frame::Flow(Flow::Normal))?;
                work.push(|| Frame::Unwind(stmt.span))?;
                if let Some(message) = message {
                    work.push(|| Frame::Maybe(*message))?;
                }
                work.push(|| Frame::Expr(*cond, Use::Value))?;
            }
        }
        Ok(())
    }

    pub(super) fn start_assignment(
        &mut self,
        target: ExprId,
        gives_linear: bool,
        work: &mut Work<'a>,
    ) -> Result<()> {
        self.check_comparison_mutation(target)?;
        let span = self.expr_span(target)?;
        if let Some((root, path)) = self.place(target)? {
            if let PlaceRoot::Local(slot) = root {
                let result = if gives_linear {
                    self.restore_path(slot, path.as_slice(), span)
                } else {
                    self.read_path(slot, path.as_slice(), span)
                };
                return path.finish(self.budget).and(result);
            }
            path.finish(self.budget)?;
        }
        match self.expr_kind(target)? {
            ExprKind::Field { base, .. } => {
                if gives_linear {
                    self.report_fixit(
                        "linear-element-overwritten",
                        span,
                        "assigning here cannot restore a linear value through a dynamic place",
                        "move the containing value out before assigning its replacement",
                    )?;
                }
                work.push(|| Frame::Expr(*base, Use::Borrow))?;
            }
            ExprKind::Index { base, index } => {
                if gives_linear {
                    self.report_fixit(
                        "linear-element-overwritten",
                        span,
                        "assigning here would overwrite a live linear element",
                        "remove the old element with a consuming operation before inserting the new one",
                    )?;
                }
                work.push(|| Frame::Expr(*index, Use::Value))?;
                work.push(|| Frame::Expr(*base, Use::Borrow))?;
            }
            ExprKind::Tuple(targets) => {
                for target in targets.iter().rev() {
                    self.budget.work(1)?;
                    self.budget.lookup(4)?;
                    let gives_linear = self.tables.linear_exprs.contains_key(target);
                    work.push(|| Frame::AssignTarget {
                        target: *target,
                        gives_linear,
                    })?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}
