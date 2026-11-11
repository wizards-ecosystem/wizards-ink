//! Which function parameters a closure can outlive or use concurrently
//! ([spec/05](../../../../docs/spec/05-functions.md)).

mod tasks;

pub(super) use tasks::check_body as check_task_handles;

use crate::ast::{self, Block, ExprId, ExprKind, PatId, PatKind, StmtKind};
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::text_eq;
use crate::compiler_control::{CompilerError, CompilerRequest};

use super::transaction::TransferredVec;
use super::transaction::retire::{Publication, Transferred, prepare_transfer, scalars};

struct Walk<'budget> {
    budget: &'budget dyn Budget,
    ast: &'budget ast::Module,
    name: &'budget str,
    escapes: bool,
}

impl Walk<'_> {
    fn pat_binds(&self, pat: PatId) -> Result<bool, CompilerError> {
        let mut pending = Pending::new(self.budget)?;
        pending.push(|| pat)?;
        while let Some(pat) = pending.pop()? {
            self.budget.work(1)?;
            match &self.ast.pat(pat).kind {
                PatKind::Path { segments, args } => {
                    if segments.len() == 1
                        && args.is_none()
                        && text_eq(self.budget, &segments[0].text, self.name)?
                    {
                        pending.finish()?;
                        return Ok(true);
                    }
                    if let Some(args) = args {
                        pending.extend(args.args.iter().rev().map(|arg| arg.pat))?;
                    }
                }
                PatKind::Tuple(items) | PatKind::Or(items) | PatKind::Wildcard(items) => {
                    pending.extend(items.iter().rev().copied())?;
                }
                PatKind::Missing(_)
                | PatKind::LitInt(_)
                | PatKind::LitBool(_)
                | PatKind::LitStr(_)
                | PatKind::Range { .. } => {}
            }
        }
        pending.finish()?;
        Ok(false)
    }

    fn block(
        &self,
        block: &Block,
        boundary: bool,
        pending: &mut Pending<'_, Step>,
    ) -> Result<(), CompilerError> {
        self.budget.work(1)?;
        if let Some(tail) = block.tail {
            pending.push(|| Step::Expr(tail, boundary))?;
        }
        for statement in block.statements.iter().rev() {
            self.budget.work(1)?;
            match &statement.kind {
                StmtKind::RejectedFunction(_) => {}
                StmtKind::Let { target, value, .. } => {
                    pending.push(|| Step::Bind(*target))?;
                    pending.push(|| Step::Expr(*value, boundary))?;
                }
                StmtKind::Assign { target, value, .. } => {
                    pending.push(|| Step::Expr(*value, boundary))?;
                    pending.push(|| Step::Expr(*target, boundary))?;
                }
                StmtKind::Expr(expr) => pending.push(|| Step::Expr(*expr, boundary))?,
                StmtKind::Loop(loop_) => match loop_ {
                    ast::LoopKind::Iter {
                        pat,
                        iterable,
                        body,
                    } => {
                        pending.push(|| Step::Expr(*body, boundary))?;
                        pending.push(|| Step::Bind(*pat))?;
                        pending.push(|| Step::Expr(*iterable, boundary))?;
                    }
                    ast::LoopKind::While { condition, body } => {
                        pending.push(|| Step::Expr(*body, boundary))?;
                        pending.push(|| Step::Expr(*condition, boundary))?;
                    }
                    ast::LoopKind::Infinite { body } => {
                        pending.push(|| Step::Expr(*body, boundary))?;
                    }
                },
                StmtKind::Assert { condition, message } => {
                    if let Some(message) = message {
                        pending.push(|| Step::Expr(*message, boundary))?;
                    }
                    pending.push(|| Step::Expr(*condition, boundary))?;
                }
            }
        }
        Ok(())
    }

    fn expr(&mut self, expr: ExprId) -> Result<(), CompilerError> {
        let mut pending = Pending::new(self.budget)?;
        pending.push(|| Step::Expr(expr, false))?;
        while let Some(step) = pending.pop()? {
            if self.escapes {
                pending.finish()?;
                return Ok(());
            }
            match step {
                Step::Expr(expr, boundary) => self.visit(expr, boundary, &mut pending)?,
                Step::Bind(pat) => self.escapes = self.pat_binds(pat)?,
            }
        }
        pending.finish()?;
        Ok(())
    }

    fn visit(
        &mut self,
        expr: ExprId,
        boundary: bool,
        pending: &mut Pending<'_, Step>,
    ) -> Result<(), CompilerError> {
        self.budget.work(1)?;
        match &self.ast.expr(expr).kind {
            ExprKind::Name(name) => self.escapes = text_eq(self.budget, name, self.name)?,
            ExprKind::Call { callee, args, .. } => self.call(*callee, args, boundary, pending)?,
            ExprKind::MethodCall { base, args, .. } => {
                pending.extend(args.iter().rev().map(|arg| Step::Expr(arg.value, boundary)))?;
                pending.push(|| Step::Expr(*base, boundary))?;
            }
            ExprKind::Missing(children) => {
                pending.extend(
                    children
                        .iter()
                        .rev()
                        .map(|&child| Step::Expr(child, boundary)),
                )?;
            }
            ExprKind::Hole
            | ExprKind::Break
            | ExprKind::Continue
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_) => {}
            ExprKind::Return(value) => {
                if let Some(value) = value {
                    pending.push(|| Step::Expr(*value, boundary))?;
                }
            }
            ExprKind::Str(parts) => self.string_holes(parts, boundary, pending)?,
            ExprKind::Field { base, .. } => pending.push(|| Step::Expr(*base, boundary))?,
            ExprKind::Index { base, index } => {
                pending.push(|| Step::Expr(*index, boundary))?;
                pending.push(|| Step::Expr(*base, boundary))?;
            }
            ExprKind::Range { start, end, .. } => {
                pending.push(|| Step::Expr(*end, boundary))?;
                pending.push(|| Step::Expr(*start, boundary))?;
            }
            ExprKind::Unary { operand, .. } => pending.push(|| Step::Expr(*operand, boundary))?,
            ExprKind::Binary { lhs, rhs, .. } => {
                pending.push(|| Step::Expr(*rhs, boundary))?;
                pending.push(|| Step::Expr(*lhs, boundary))?;
            }
            ExprKind::Chain { operands, .. } => {
                for operand in operands.iter().rev() {
                    self.budget.work(1)?;
                    pending.push(|| Step::Expr(*operand, boundary))?;
                }
            }
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                if let Some(other) = else_branch {
                    pending.push(|| Step::Expr(*other, boundary))?;
                }
                pending.push(|| Step::Expr(*then_branch, boundary))?;
                pending.push(|| Step::Expr(*condition, boundary))?;
            }
            ExprKind::Match {
                scrutinee, arms, ..
            } => self.match_arms(*scrutinee, arms, boundary, pending)?,
            ExprKind::Block(block) => self.block(block, boundary, pending)?,
            ExprKind::Closure { params, body, .. } => {
                pending.push(|| Step::Expr(*body, true))?;
                pending.extend(params.iter().rev().map(|param| Step::Bind(param.pat)))?;
            }
            ExprKind::Spawn(inner) => pending.push(|| Step::Expr(*inner, true))?,
            ExprKind::Supervise { policy, thunk } => {
                pending.push(|| Step::Expr(*thunk, true))?;
                if let Some(policy) = policy {
                    pending.push(|| Step::Expr(*policy, boundary))?;
                }
            }
            ExprKind::Try(inner) | ExprKind::Scope { body: inner, .. } => {
                pending.push(|| Step::Expr(*inner, boundary))?;
            }
            ExprKind::List(items) | ExprKind::Tuple(items) => {
                pending.extend(items.iter().rev().map(|&item| Step::Expr(item, boundary)))?;
            }
            ExprKind::MapLit(entries) => {
                for entry in entries.iter().rev() {
                    self.budget.work(1)?;
                    let &(key, value) = entry;
                    pending.push(|| Step::Expr(value, boundary))?;
                    pending.push(|| Step::Expr(key, boundary))?;
                }
            }
        }
        Ok(())
    }

    fn call(
        &mut self,
        callee: ExprId,
        args: &[ast::Arg],
        boundary: bool,
        pending: &mut Pending<'_, Step>,
    ) -> Result<(), CompilerError> {
        pending.extend(args.iter().rev().map(|arg| Step::Expr(arg.value, boundary)))?;
        self.budget.work(1)?;
        let direct = matches!(&self.ast.expr(callee).kind,
            ExprKind::Name(name) if text_eq(self.budget, name, self.name)?);
        if direct {
            self.escapes = boundary;
        } else {
            pending.push(|| Step::Expr(callee, boundary))?;
        }
        Ok(())
    }

    fn string_holes(
        &self,
        parts: &[ast::StrPart],
        boundary: bool,
        pending: &mut Pending<'_, Step>,
    ) -> Result<(), CompilerError> {
        for part in parts.iter().rev() {
            self.budget.work(1)?;
            if let ast::StrPart::Hole { expr, .. } = part {
                pending.push(|| Step::Expr(*expr, boundary))?;
            }
        }
        Ok(())
    }

    fn match_arms(
        &self,
        scrutinee: ExprId,
        arms: &[ast::MatchArm],
        boundary: bool,
        pending: &mut Pending<'_, Step>,
    ) -> Result<(), CompilerError> {
        for arm in arms.iter().rev() {
            self.budget.work(1)?;
            pending.push(|| Step::Expr(arm.body, boundary))?;
            if let Some(guard) = arm.guard {
                pending.push(|| Step::Expr(guard, boundary))?;
            }
            pending.push(|| Step::Bind(arm.pat))?;
        }
        pending.push(|| Step::Expr(scrutinee, boundary))
    }
}

enum Step {
    Expr(ExprId, bool),
    Bind(PatId),
}

struct Pending<'budget, T> {
    budget: &'budget dyn Budget,
    values: TransferredVec<T>,
}

impl<'budget, T: Publication> Pending<'budget, T> {
    fn new(budget: &'budget dyn Budget) -> Result<Self, CompilerError> {
        Ok(Self {
            budget,
            values: TransferredVec::new(budget)?,
        })
    }

    fn push(&mut self, make: impl FnOnce() -> T) -> Result<(), CompilerError> {
        self.values.try_push_with(self.budget, || {
            prepare_transfer::<T>(self.budget)?.create(make)
        })
    }

    fn extend(
        &mut self,
        mut values: impl ExactSizeIterator<Item = T>,
    ) -> Result<(), CompilerError> {
        loop {
            self.budget.work(1)?;
            if values.len() == 0 {
                return Ok(());
            }
            self.push(|| values.next().expect("an admitted escape frame"))?;
        }
    }

    fn pop(&mut self) -> Result<Option<T>, CompilerError> {
        Ok(self.values.pop_retired_scratch(self.budget)?.into_inner())
    }

    fn finish(self) -> Result<(), CompilerError> {
        self.values.finish().retire_in(self.budget)
    }
}

scalars!(Step);

/// Which of `params` no closure can outlive, by index; only a closure argument asks.
// Errs one way only, never calling an escaping parameter non-escaping. Passing one through
// counts as escape, since that needs a call-graph fixpoint, and so does shadowing its name.
pub fn nonescaping_params(
    request: &CompilerRequest,
    module: &ast::Module,
    def: &ast::FnDef,
) -> Result<Vec<bool>, CompilerError> {
    Ok(nonescaping_params_in(request.control(), module, def)?.into_inner())
}

pub(super) fn nonescaping_params_in(
    budget: &dyn Budget,
    module: &ast::Module,
    def: &ast::FnDef,
) -> Result<Transferred<Vec<bool>>, CompilerError> {
    budget.work(1)?;
    let mut found = TransferredVec::new(budget)?;
    for param in &def.params {
        budget.work(1)?;
        found.try_push_with(budget, || {
            let producer = prepare_transfer::<bool>(budget)?;
            let value = match plain_binder_name(budget, module, param.pat)? {
                None => false,
                Some(name) => {
                    let mut walk = Walk {
                        budget,
                        ast: module,
                        name,
                        escapes: false,
                    };
                    walk.expr(def.body)?;
                    !walk.escapes
                }
            };
            producer.create(|| value)
        })?;
    }
    budget.poll()?;
    Ok(found.finish())
}

fn plain_binder_name<'module>(
    budget: &dyn Budget,
    module: &'module ast::Module,
    pat: PatId,
) -> Result<Option<&'module str>, CompilerError> {
    budget.work(1)?;
    Ok(match &module.pat(pat).kind {
        PatKind::Path {
            segments,
            args: None,
        } if segments.len() == 1 => Some(&segments[0].text),
        _ => None,
    })
}

#[cfg(test)]
mod tests;
