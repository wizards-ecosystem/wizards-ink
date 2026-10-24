//! Which function parameters a closure can outlive or use concurrently.
//!
//! [spec/05](../../../../docs/spec/05-functions.md): *"A closure parameter is
//! **non-escaping** unless the function stores or returns it (the compiler
//! infers this: nothing to write)."* This is that inference. It decides
//! whether a closure written at a call site captures enclosing `var`s as cells
//! it can still reach, which is sound only when the closure dies with the
//! call, or as the immutable copies an escaping closure gets.
//!
//! The rule is one line: **a parameter is non-escaping when every mention of it
//! in the body is the callee of a direct call outside a nested closure or
//! spawned task.** A synchronous direct call cannot retain the function value;
//! every other use might. Storing it, returning it, capturing it, handing it to
//! another task, or naming it at all is treated as escape.
//!
//! That is an approximation in one direction only. It never calls an escaping
//! parameter non-escaping, so a closure is never given a cell it can outlive;
//! it does call some genuinely non-escaping parameters escaping, and the cost
//! of that is a `` `count` is captured by value `` error on code that would
//! have been fine. Passing a parameter straight through to another
//! non-escaping parameter is the case that costs, and it is deliberate:
//! chasing it needs a fixpoint over the call graph, and the fixpoint has to be
//! right about recursion before it is worth having.
//!
//! Shadowing is escape for the same reason. A body that rebinds the name is a
//! body where a mention might not be the parameter, and the analysis answers
//! for the whole name rather than reasoning about which binding won.

use super::transaction::TransferredVec;
use super::transaction::retire::{
    FixedRetirement, Publication, Retirement, Transferred, prepare_transfer,
};
use crate::ast::{self, Block, ExprId, ExprKind, PatId, PatKind, StmtKind};
use crate::compiler_control::materialize::{Budget, text_eq};
use crate::compiler_control::{CompilerError, CompilerRequest};

/// Which of `params` no closure can outlive, by index.
///
/// Names that are not `fn`-typed are answered `false` and never consulted,
/// only a closure argument asks.
pub fn nonescaping_params(
    request: &CompilerRequest,
    module: &ast::Module,
    def: &ast::FnDef,
) -> Result<Vec<bool>, CompilerError> {
    Ok(nonescaping_params_in(request.control(), module, def)?.into_inner())
}

pub(in crate::check) fn nonescaping_params_in(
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
            let value = match plain_binder_name(budget, module, param.pattern)? {
                None => false,
                Some(name) => {
                    let mut walk = Walk {
                        budget,
                        module,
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

struct Walk<'a> {
    budget: &'a dyn Budget,
    module: &'a ast::Module,
    name: &'a str,
    escapes: bool,
}

enum Step {
    Expr(ExprId, bool),
    Bind(PatId),
}

impl Walk<'_> {
    fn pat_binds(&self, pat: PatId) -> Result<bool, CompilerError> {
        let mut pending = Pending::new(self.budget)?;
        pending.push(|| pat)?;
        while let Some(pat) = pending.pop()? {
            self.budget.work(1)?;
            match &self.module.pat(pat).kind {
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
        pending: &mut Pending<Step>,
    ) -> Result<(), CompilerError> {
        self.budget.work(1)?;
        if let Some(tail) = block.tail {
            pending.push(|| Step::Expr(tail, boundary))?;
        }
        for stmt in block.stmts.iter().rev() {
            self.budget.work(1)?;
            match &stmt.kind {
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
                        ..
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
                        pending.push(|| Step::Expr(*body, boundary))?
                    }
                },
                StmtKind::Assert { cond, message } => {
                    if let Some(message) = message {
                        pending.push(|| Step::Expr(*message, boundary))?;
                    }
                    pending.push(|| Step::Expr(*cond, boundary))?;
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
            let (expr, boundary) = match step {
                Step::Expr(expr, boundary) => (expr, boundary),
                Step::Bind(pat) => {
                    self.escapes = self.pat_binds(pat)?;
                    continue;
                }
            };
            self.budget.work(1)?;
            match &self.module.expr(expr).kind {
                ExprKind::Name(name) => self.escapes = text_eq(self.budget, name, self.name)?,
                ExprKind::Call { callee, args, .. } => {
                    pending.extend(args.iter().rev().map(|arg| Step::Expr(arg.value, boundary)))?;
                    self.budget.work(1)?;
                    let direct = matches!(&self.module.expr(*callee).kind,
                        ExprKind::Name(name) if text_eq(self.budget, name, self.name)?);
                    if direct {
                        self.escapes = boundary;
                    } else {
                        pending.push(|| Step::Expr(*callee, boundary))?;
                    }
                }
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
                ExprKind::Str(parts) => {
                    for part in parts.iter().rev() {
                        self.budget.work(1)?;
                        if let ast::StrPart::Hole { expr, .. } = part {
                            pending.push(|| Step::Expr(*expr, boundary))?;
                        }
                    }
                }
                ExprKind::Field { base, .. } => pending.push(|| Step::Expr(*base, boundary))?,
                ExprKind::Index { base, index } => {
                    pending.push(|| Step::Expr(*index, boundary))?;
                    pending.push(|| Step::Expr(*base, boundary))?;
                }
                ExprKind::Range { start, end, .. } => {
                    pending.push(|| Step::Expr(*end, boundary))?;
                    pending.push(|| Step::Expr(*start, boundary))?;
                }
                ExprKind::Unary { operand, .. } => {
                    pending.push(|| Step::Expr(*operand, boundary))?
                }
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
                    cond,
                    then_branch,
                    else_branch,
                } => {
                    if let Some(other) = else_branch {
                        pending.push(|| Step::Expr(*other, boundary))?;
                    }
                    pending.push(|| Step::Expr(*then_branch, boundary))?;
                    pending.push(|| Step::Expr(*cond, boundary))?;
                }
                ExprKind::Match {
                    scrutinee, arms, ..
                } => {
                    for arm in arms.iter().rev() {
                        self.budget.work(1)?;
                        pending.push(|| Step::Expr(arm.body, boundary))?;
                        if let Some(guard) = arm.guard {
                            pending.push(|| Step::Expr(guard, boundary))?;
                        }
                        pending.push(|| Step::Bind(arm.pat))?;
                    }
                    pending.push(|| Step::Expr(*scrutinee, boundary))?;
                }
                ExprKind::Block(block) => self.block(block, boundary, &mut pending)?,
                ExprKind::Closure { params, body, .. } => {
                    pending.push(|| Step::Expr(*body, true))?;
                    pending.extend(params.iter().rev().map(|param| Step::Bind(param.pattern)))?;
                }
                ExprKind::Spawn(inner) => pending.push(|| Step::Expr(*inner, true))?,
                ExprKind::Try(inner) | ExprKind::Scope { body: inner, .. } => {
                    pending.push(|| Step::Expr(*inner, boundary))?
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
        }
        pending.finish()?;
        Ok(())
    }
}

fn plain_binder_name<'a>(
    budget: &dyn Budget,
    module: &'a ast::Module,
    pat: PatId,
) -> Result<Option<&'a str>, CompilerError> {
    budget.work(1)?;
    Ok(match &module.pat(pat).kind {
        PatKind::Path {
            segments,
            args: None,
        } if segments.len() == 1 => Some(&segments[0].text),
        _ => None,
    })
}

struct Pending<'a, T> {
    budget: &'a dyn Budget,
    values: TransferredVec<T>,
}

impl<'a, T: Publication> Pending<'a, T> {
    fn new(budget: &'a dyn Budget) -> Result<Self, CompilerError> {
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

impl FixedRetirement for Step {
    const RETIREMENT_WORK: u64 = 1;
}

impl Retirement for Step {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        Ok(1)
    }
}

mod tasks;

pub(in crate::check) use tasks::check_body as check_task_handles;

#[cfg(test)]
#[path = "escape/metering_tests.rs"]
mod metering_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler_control::CompilerControl;
    use crate::span::Span;

    fn append(module: &mut ast::Module, kind: ExprKind) -> ExprId {
        let id = ExprId(module.exprs.len() as u32);
        module.exprs.push(ast::Expr {
            kind,
            span: Span::new(0, 0),
        });
        id
    }

    #[test]
    fn deep_direct_calls_escape_only_across_a_closure_or_task_boundary() {
        std::thread::spawn(|| {
            let budget = CompilerControl::new(Default::default());
            let mut module = ast::Module::default();
            let callee = append(&mut module, ExprKind::Name("callback".into()));
            let mut body = append(
                &mut module,
                ExprKind::Call {
                    callee,
                    type_args: Vec::new(),
                    args: Vec::new(),
                },
            );
            for _ in 0..20_000 {
                body = append(
                    &mut module,
                    ExprKind::Block(Block {
                        stmts: Vec::new(),
                        tail: Some(body),
                    }),
                );
            }
            let closure = append(
                &mut module,
                ExprKind::Closure {
                    params: Vec::new(),
                    ret: None,
                    body,
                },
            );
            let spawn = append(&mut module, ExprKind::Spawn(body));
            for (expr, expected) in [(body, false), (closure, true), (spawn, true)] {
                let mut walk = Walk {
                    budget: &budget,
                    module: &module,
                    name: "callback",
                    escapes: false,
                };
                walk.expr(expr).unwrap();
                assert_eq!(walk.escapes, expected);
            }
        })
        .join()
        .expect("escape traversal fits the ordinary thread stack");
    }

    #[test]
    fn deep_shadowing_patterns_still_make_a_parameter_escape() {
        std::thread::spawn(|| {
            let budget = CompilerControl::new(Default::default());
            let mut module = ast::Module::default();
            module.pats.push(ast::Pat {
                kind: PatKind::Path {
                    segments: vec![ast::Name {
                        text: "callback".into(),
                        span: Span::new(0, 0),
                    }],
                    args: None,
                },
                span: Span::new(0, 0),
            });
            let mut pat = PatId(0);
            for _ in 0..20_000 {
                let next = PatId(module.pats.len() as u32);
                module.pats.push(ast::Pat {
                    kind: PatKind::Tuple(vec![pat]),
                    span: Span::new(0, 0),
                });
                pat = next;
            }
            let walk = Walk {
                budget: &budget,
                module: &module,
                name: "callback",
                escapes: false,
            };
            assert!(walk.pat_binds(pat).unwrap());
            assert!(
                !Walk {
                    name: "other",
                    ..walk
                }
                .pat_binds(pat)
                .unwrap()
            );
        })
        .join()
        .expect("escape pattern traversal fits the ordinary thread stack");
    }
}
