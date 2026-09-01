//! Which function parameters a closure can outlive or use concurrently.
//!
//! [spec/05](../../../../docs/spec/05-functions.md): *"A closure parameter is
//! **non-escaping** unless the function stores or returns it (the compiler
//! infers this — nothing to write)."* This is that inference. It decides
//! whether a closure written at a call site captures enclosing `var`s as cells
//! it can still reach — which is sound only when the closure dies with the
//! call — or as the immutable copies an escaping closure gets.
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

use crate::ast::{self, Block, ExprId, ExprKind, PatId, PatKind, StmtKind};

/// Which of `params` no closure can outlive, by index.
///
/// Names that are not `fn`-typed are answered `false` and never consulted —
/// only a closure argument asks.
pub fn nonescaping_params(module: &ast::Module, def: &ast::FnDef) -> Vec<bool> {
    def.params
        .iter()
        .map(|param| {
            let Some(name) = plain_binder_name(module, param.pattern) else {
                return false;
            };
            let mut walk = Walk {
                module,
                name,
                escapes: false,
                crosses_boundary: false,
            };
            walk.expr(def.body);
            !walk.escapes
        })
        .collect()
}

struct Walk<'a> {
    module: &'a ast::Module,
    name: &'a str,
    escapes: bool,
    crosses_boundary: bool,
}

impl Walk<'_> {
    /// Every mention that is not a callee.
    fn mention(&mut self, expr: ExprId) {
        if matches!(self.module.expr(expr).kind, ExprKind::Name(ref n) if n == self.name) {
            self.escapes = true;
        }
    }

    fn binds(&mut self, pat: PatId) {
        // A rebinding of the name makes every later mention ambiguous, and the
        // analysis answers for the name rather than for one binding of it.
        if self.pat_binds(pat) {
            self.escapes = true;
        }
    }

    /// A bare one-segment path is the only shape that binds. Whether it binds
    /// or names a unit variant is resolution's answer, not this pass's, and
    /// taking every match as a rebinding is the safe half of the guess.
    fn pat_binds(&self, pat: PatId) -> bool {
        match &self.module.pat(pat).kind {
            PatKind::Path { segments, args } => {
                if segments.len() == 1 && args.is_none() && segments[0].text == self.name {
                    return true;
                }
                args.iter()
                    .flat_map(|a| &a.args)
                    .any(|a| self.pat_binds(a.pat))
            }
            PatKind::Tuple(items) | PatKind::Or(items) | PatKind::Wildcard(items) => {
                items.iter().any(|&p| self.pat_binds(p))
            }
            PatKind::Missing
            | PatKind::LitInt(_)
            | PatKind::LitBool(_)
            | PatKind::LitStr(_)
            | PatKind::Range { .. } => false,
        }
    }

    fn block(&mut self, block: &Block) {
        for stmt in &block.stmts {
            match &stmt.kind {
                StmtKind::Let { target, value, .. } => {
                    self.expr(*value);
                    self.binds(*target);
                }
                StmtKind::Assign { target, value, .. } => {
                    self.expr(*target);
                    self.expr(*value);
                }
                StmtKind::Expr(e) => self.expr(*e),
                StmtKind::Loop(loop_) => match loop_ {
                    ast::LoopKind::Iter {
                        pat,
                        iterable,
                        body,
                        ..
                    } => {
                        self.expr(*iterable);
                        self.binds(*pat);
                        self.expr(*body);
                    }
                    ast::LoopKind::While {
                        condition: cond,
                        body,
                    } => {
                        self.expr(*cond);
                        self.expr(*body);
                    }
                    ast::LoopKind::Infinite { body } => self.expr(*body),
                },
                StmtKind::Assert { cond, message } => {
                    self.expr(*cond);
                    if let Some(message) = message {
                        self.expr(*message);
                    }
                }
            }
        }
        if let Some(tail) = block.tail {
            self.expr(tail);
        }
    }

    /// Exhaustive on purpose: a form this does not visit is a form that can
    /// carry the parameter out of the frame unnoticed.
    fn expr(&mut self, expr: ExprId) {
        if self.escapes {
            return;
        }
        match self.module.expr(expr).kind.clone() {
            ExprKind::Name(_) => self.mention(expr),
            // The one position that is not escape. The callee itself is not
            // visited: calling a function value cannot outlive the call.
            ExprKind::Call { callee, args, .. } => {
                let direct = matches!(
                    self.module.expr(callee).kind,
                    ExprKind::Name(ref n) if n == self.name
                );
                if direct {
                    self.escapes = self.crosses_boundary;
                } else {
                    self.expr(callee);
                }
                for arg in &args {
                    self.expr(arg.value);
                }
            }
            // UFCS makes `f.g()` a call to `g` with `f` as its first argument,
            // so the base is passed, not called.
            ExprKind::MethodCall { base, args, .. } => {
                self.expr(base);
                for arg in &args {
                    self.expr(arg.value);
                }
            }
            ExprKind::Missing
            | ExprKind::Hole
            | ExprKind::Break
            | ExprKind::Continue
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_) => {}
            ExprKind::Return(value) => {
                if let Some(value) = value {
                    self.expr(value);
                }
            }
            ExprKind::Str(parts) => {
                for part in &parts {
                    if let ast::StrPart::Hole { expr, .. } = part {
                        self.expr(*expr);
                    }
                }
            }
            ExprKind::Field { base, .. } => self.expr(base),
            ExprKind::Index { base, index } => {
                self.expr(base);
                self.expr(index);
            }
            ExprKind::Range { start, end, .. } => {
                self.expr(start);
                self.expr(end);
            }
            ExprKind::Unary { operand, .. } => self.expr(operand),
            ExprKind::Binary { lhs, rhs, .. } => {
                self.expr(lhs);
                self.expr(rhs);
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                self.expr(cond);
                self.expr(then_branch);
                if let Some(else_branch) = else_branch {
                    self.expr(else_branch);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.expr(scrutinee);
                for arm in &arms {
                    self.binds(arm.pat);
                    if let Some(guard) = arm.guard {
                        self.expr(guard);
                    }
                    self.expr(arm.body);
                }
            }
            ExprKind::Block(block) => self.block(&block),
            ExprKind::Closure { params, body, .. } => {
                if params.iter().any(|p| self.pat_binds(p.pattern)) {
                    self.escapes = true;
                    return;
                }
                let previous = self.crosses_boundary;
                self.crosses_boundary = true;
                self.expr(body);
                self.crosses_boundary = previous;
            }
            ExprKind::Spawn(inner) => {
                let previous = self.crosses_boundary;
                self.crosses_boundary = true;
                self.expr(inner);
                self.crosses_boundary = previous;
            }
            ExprKind::Try(inner) | ExprKind::Scope { body: inner, .. } => self.expr(inner),
            ExprKind::List(items) | ExprKind::Tuple(items) => {
                for &item in &items {
                    self.expr(item);
                }
            }
            ExprKind::MapLit(entries) => {
                for &(key, value) in &entries {
                    self.expr(key);
                    self.expr(value);
                }
            }
        }
    }
}

fn plain_binder_name(module: &ast::Module, pat: PatId) -> Option<&str> {
    match &module.pat(pat).kind {
        PatKind::Path {
            segments,
            args: None,
        } if segments.len() == 1 => Some(&segments[0].text),
        _ => None,
    }
}
