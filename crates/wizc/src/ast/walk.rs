use std::convert::Infallible;

use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::reserve_vec;

use super::{ExprKind, Module, Stmt, StmtKind, StrPart};
use wizir::ids::ExprId;

trait Sink {
    type Error;
    fn inspect(&mut self) -> Result<(), Self::Error>;
    fn push(&mut self, expr: ExprId) -> Result<(), Self::Error>;
}

impl Sink for Vec<ExprId> {
    type Error = Infallible;
    fn inspect(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
    fn push(&mut self, expr: ExprId) -> Result<(), Self::Error> {
        Self::push(self, expr);
        Ok(())
    }
}

struct Controlled<'budget> {
    budget: &'budget dyn Budget,
    values: Vec<ExprId>,
    capacity: u64,
}

impl Sink for Controlled<'_> {
    type Error = CompilerError;
    fn inspect(&mut self) -> Result<(), Self::Error> {
        self.budget.work(1)
    }
    fn push(&mut self, expr: ExprId) -> Result<(), Self::Error> {
        self.budget.work(1)?;
        self.budget.nodes(1)?;
        let required = self
            .values
            .len()
            .checked_add(1)
            .ok_or_else(|| self.budget.overflow_error())?;
        reserve_vec(self.budget, &mut self.values, &mut self.capacity, required)?;
        self.values.push(expr);
        Ok(())
    }
}

impl Stmt {
    pub(crate) fn expression_children_in(
        &self,
        budget: &dyn Budget,
    ) -> Result<Vec<ExprId>, CompilerError> {
        let mut sink = Controlled {
            budget,
            values: Vec::new(),
            capacity: 0,
        };
        self.children(&mut sink)?;
        budget.poll()?;
        Ok(sink.values)
    }

    fn children<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
        use super::LoopKind as L;
        sink.inspect()?;
        match &self.kind {
            StmtKind::RejectedFunction(function) => {
                for param in &function.params {
                    sink.inspect()?;
                    if let Some(default) = param.default {
                        sink.push(default)?;
                    }
                }
                sink.push(function.body)?;
            }
            StmtKind::Expr(expr) | StmtKind::Let { value: expr, .. } => sink.push(*expr)?,
            StmtKind::Assert { condition, message } => {
                sink.push(*condition)?;
                if let Some(message) = message {
                    sink.push(*message)?;
                }
            }
            StmtKind::Assign { target, value, .. } => {
                sink.push(*target)?;
                sink.push(*value)?;
            }
            StmtKind::Loop(loop_) => match loop_ {
                L::Iter { iterable, body, .. } => {
                    sink.push(*iterable)?;
                    sink.push(*body)?;
                }
                L::While { condition, body } => {
                    sink.push(*condition)?;
                    sink.push(*body)?;
                }
                L::Infinite { body } => sink.push(*body)?,
            },
        }
        Ok(())
    }
}

impl Module {
    #[cfg(debug_assertions)]
    pub(super) fn expression_children_valid_in(
        &self,
        budget: &dyn Budget,
        expr: ExprId,
    ) -> Result<bool, CompilerError> {
        struct Checked<'budget> {
            budget: &'budget dyn Budget,
            parent: ExprId,
            valid: bool,
        }
        impl Sink for Checked<'_> {
            type Error = CompilerError;
            fn inspect(&mut self) -> Result<(), CompilerError> {
                self.budget.work(1)
            }
            fn push(&mut self, expr: ExprId) -> Result<(), CompilerError> {
                self.budget.work(1)?;
                self.valid &= expr.0 < self.parent.0;
                Ok(())
            }
        }
        let mut sink = Checked {
            budget,
            parent: expr,
            valid: true,
        };
        self.children(expr, &mut sink)?;
        budget.poll()?;
        Ok(sink.valid)
    }

    /// Every expression under `roots`, theirs included, closure bodies too.
    pub(crate) fn expressions_under(&self, roots: impl IntoIterator<Item = ExprId>) -> Vec<ExprId> {
        let mut found = Vec::new();
        let mut pending: Vec<ExprId> = roots.into_iter().collect();
        while let Some(expr) = pending.pop() {
            found.push(expr);
            ordinary(self.children(expr, &mut pending));
        }
        found
    }

    pub(crate) fn expression_children(&self, expr: ExprId) -> Vec<ExprId> {
        let mut values = Vec::new();
        ordinary(self.children(expr, &mut values));
        values
    }

    pub(crate) fn expression_children_in(
        &self,
        budget: &dyn Budget,
        expr: ExprId,
    ) -> Result<Vec<ExprId>, CompilerError> {
        let mut sink = Controlled {
            budget,
            values: Vec::new(),
            capacity: 0,
        };
        self.children(expr, &mut sink)?;
        budget.poll()?;
        Ok(sink.values)
    }

    #[expect(clippy::too_many_lines, reason = "one arm per expression kind")]
    fn children<S: Sink>(&self, expr: ExprId, sink: &mut S) -> Result<(), S::Error> {
        sink.inspect()?;
        match &self.expr(expr).kind {
            ExprKind::Field { base, .. }
            | ExprKind::Unary { operand: base, .. }
            | ExprKind::Closure { body: base, .. }
            | ExprKind::Scope { body: base, .. }
            | ExprKind::Try(base)
            | ExprKind::Spawn(base)
            | ExprKind::Return(Some(base)) => sink.push(*base)?,
            ExprKind::Supervise { policy, thunk } => {
                for &child in policy.iter().chain([thunk]) {
                    sink.push(child)?;
                }
            }
            ExprKind::MethodCall { base, args, .. }
            | ExprKind::Call {
                callee: base, args, ..
            } => {
                sink.push(*base)?;
                for arg in args {
                    sink.push(arg.value)?;
                }
            }
            ExprKind::Index {
                base: lhs,
                index: rhs,
            }
            | ExprKind::Range {
                start: lhs,
                end: rhs,
                ..
            }
            | ExprKind::Binary { lhs, rhs, .. } => {
                sink.push(*lhs)?;
                sink.push(*rhs)?;
            }
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                sink.push(*condition)?;
                sink.push(*then_branch)?;
                if let Some(branch) = else_branch {
                    sink.push(*branch)?;
                }
            }
            ExprKind::Match {
                scrutinee, arms, ..
            } => {
                sink.push(*scrutinee)?;
                for arm in arms {
                    sink.inspect()?;
                    if let Some(guard) = arm.guard {
                        sink.push(guard)?;
                    }
                    sink.push(arm.body)?;
                }
            }
            ExprKind::Block(block) => {
                for statement in &block.statements {
                    statement.children(sink)?;
                }
                if let Some(tail) = block.tail {
                    sink.push(tail)?;
                }
            }
            ExprKind::Str(parts) => {
                for part in parts {
                    sink.inspect()?;
                    if let StrPart::Hole { expr, .. } = part {
                        sink.push(*expr)?;
                    }
                }
            }
            ExprKind::Missing(items)
            | ExprKind::List(items)
            | ExprKind::Tuple(items)
            | ExprKind::Chain {
                operands: items, ..
            } => {
                for item in items {
                    sink.push(*item)?;
                }
            }
            ExprKind::MapLit(entries) => {
                for (key, value) in entries {
                    sink.push(*key)?;
                    sink.push(*value)?;
                }
            }
            ExprKind::Return(None)
            | ExprKind::Hole
            | ExprKind::Break
            | ExprKind::Continue
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Name(_) => (),
        }
        Ok(())
    }
}

fn ordinary(result: Result<(), Infallible>) {
    match result {
        Ok(()) => (),
        Err(error) => match error {},
    }
}
