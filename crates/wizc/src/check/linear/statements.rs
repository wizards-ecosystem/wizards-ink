use crate::ast::{self, ExprId, ExprKind, StmtKind};

use super::driver::{Frame, Use, Work};
use super::storage::{Path, Result};
use super::{PlaceRoot, Walk};

impl<'budget> Walk<'budget> {
    pub(super) fn start_statement(
        &mut self,
        statement: &'budget ast::Stmt,
        work: &mut Work<'budget>,
    ) -> Result<()> {
        match &statement.kind {
            StmtKind::RejectedFunction(_) => {}
            StmtKind::Let {
                mutable,
                target,
                value,
                ..
            } => {
                if !*mutable {
                    self.note_free_closure(*target, *value)?;
                }
                let usage = self.destructuring_use(*value, std::iter::once(*target))?;
                work.push(|| Frame::Let {
                    target: *target,
                    value: *value,
                    span: statement.span,
                })?;
                work.push(|| Frame::Expr(*value, usage))?;
            }
            StmtKind::Assign { target, value, .. } => {
                self.budget.lookup(4)?;
                let gives_linear = self.linear_entry(*value).is_some();
                work.push(|| Frame::Assignment {
                    target: *target,
                    value: *value,
                    span: statement.span,
                })?;
                let source = if matches!(self.expr_kind(*target)?, ExprKind::Tuple(_)) {
                    Some((*value, Path::new(self.budget)?))
                } else {
                    None
                };
                let lone_target = source.is_none();
                work.push(|| Frame::AssignTarget {
                    target: *target,
                    gives_linear,
                    source,
                })?;
                work.push(|| Frame::Expr(*value, Use::Value))?;
                if lone_target {
                    self.push_assign_place(*target, work)?;
                }
            }
            StmtKind::Expr(expr) => {
                work.push(|| Frame::Discard(*expr, statement.span))?;
                work.push(|| Frame::Expr(*expr, Use::Value))?;
            }
            StmtKind::Loop(kind) => work.push(|| Frame::Loop {
                kind,
                span: statement.span,
            })?,
            StmtKind::Assert { condition, message } => {
                work.push(|| Frame::Unwind(statement.span))?;
                if let Some(message) = message {
                    work.push(|| Frame::Maybe(*message, Use::Value))?;
                }
                work.push(|| Frame::Expr(*condition, Use::Value))?;
            }
        }
        Ok(())
    }

    pub(super) fn start_assignment(
        &mut self,
        target: ExprId,
        gives_linear: bool,
        source: Option<(ExprId, Path)>,
        work: &mut Work<'budget>,
    ) -> Result<()> {
        self.check_mutation(target)?;
        let span = self.expr_span(target)?;
        if let Some((root, path)) = self.place(target)? {
            if let PlaceRoot::Local(slot) = root {
                if source.is_some() {
                    self.record_unwind(span)?;
                }
                let result = if gives_linear {
                    self.restore_path(slot, path.as_slice(), span)
                } else {
                    self.read_path(slot, path.as_slice(), span)
                };
                path.finish(self.budget).and(result)?;
                return self.move_assignment_source(source, span);
            }
            path.finish(self.budget)?;
        }
        let tuple = matches!(self.expr_kind(target)?, ExprKind::Tuple(_));
        let element = source.is_some();
        let source = if tuple {
            source
        } else {
            if let Some((value, path)) = source {
                work.push(|| Frame::AssignDelivered {
                    target,
                    value,
                    path,
                })?;
            }
            None
        };
        match self.expr_kind(target)? {
            ExprKind::Field { .. } => {
                if gives_linear {
                    self.report_fixit(
                        "linear-element-overwritten",
                        span,
                        "assigning here cannot restore a linear value through a dynamic place",
                        "move the containing value out before assigning its replacement",
                    )?;
                }
            }
            ExprKind::Index { .. } => {
                if gives_linear {
                    self.report_fixit(
                        "linear-element-overwritten",
                        span,
                        "assigning here would overwrite a live linear element",
                        "remove the old element with a consuming operation before inserting the new one",
                    )?;
                }
            }
            ExprKind::Tuple(targets) => self.start_tuple_assignment(targets, source, work)?,
            _ => {}
        }
        if element {
            self.push_assign_place(target, work)?;
        }
        Ok(())
    }

    /// The walk of what a dynamic target evaluates: both backends do it before a lone target's value.
    fn push_assign_place(&mut self, target: ExprId, work: &mut Work<'budget>) -> Result<()> {
        let (base, index) = match self.expr_kind(target)? {
            ExprKind::Field { base, .. } => (*base, None),
            ExprKind::Index { base, index } => (*base, Some(*index)),
            _ => return Ok(()),
        };
        if let Some((root, path)) = self.place(target)? {
            path.finish(self.budget)?;
            if matches!(root, PlaceRoot::Local(_)) {
                return Ok(());
            }
        }
        if let Some(index) = index {
            work.push(|| Frame::Expr(index, Use::Value))?;
        }
        work.push(|| Frame::Expr(base, Use::Borrow))
    }

    fn start_tuple_assignment(
        &mut self,
        targets: &[ExprId],
        source: Option<(ExprId, Path)>,
        work: &mut Work<'budget>,
    ) -> Result<()> {
        for (index, target) in targets.iter().enumerate().rev() {
            self.budget.work(1)?;
            self.budget.lookup(4)?;
            let gives_linear = self.linear_entry(*target).is_some();
            let child_source = self.tuple_element_source(source.as_ref(), index)?;
            work.push(|| Frame::AssignTarget {
                target: *target,
                gives_linear,
                source: child_source,
            })?;
        }
        if let Some((_, path)) = source {
            path.finish(self.budget)?;
        }
        Ok(())
    }

    fn tuple_element_source(
        &self,
        source: Option<&(ExprId, Path)>,
        index: usize,
    ) -> Result<Option<(ExprId, Path)>> {
        let Some((value, path)) = source else {
            return Ok(None);
        };
        let mut child = Path::new(self.budget)?;
        for component in path.as_slice() {
            self.budget.work(1)?;
            child.push(self.budget, *component)?;
        }
        child.push(
            self.budget,
            u32::try_from(index).map_err(|_| self.budget.overflow_error())?,
        )?;
        Ok(Some((*value, child)))
    }
}
