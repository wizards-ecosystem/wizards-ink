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
}

enum Step {
    Expr(ExprId, bool),
    Bind(PatId),
}

impl Walk<'_> {
    fn pat_binds(&self, pat: PatId) -> bool {
        let mut pending = vec![pat];
        while let Some(pat) = pending.pop() {
            match &self.module.pat(pat).kind {
                PatKind::Path { segments, args } => {
                    if segments.len() == 1 && args.is_none() && segments[0].text == self.name {
                        return true;
                    }
                    if let Some(args) = args {
                        pending.extend(args.args.iter().rev().map(|arg| arg.pat));
                    }
                }
                PatKind::Tuple(items) | PatKind::Or(items) | PatKind::Wildcard(items) => {
                    pending.extend(items.iter().rev().copied());
                }
                PatKind::Missing
                | PatKind::LitInt(_)
                | PatKind::LitBool(_)
                | PatKind::LitStr(_)
                | PatKind::Range { .. } => {}
            }
        }
        false
    }

    fn block(&self, block: &Block, boundary: bool, pending: &mut Vec<Step>) {
        if let Some(tail) = block.tail {
            pending.push(Step::Expr(tail, boundary));
        }
        for stmt in block.stmts.iter().rev() {
            match &stmt.kind {
                StmtKind::Let { target, value, .. } => {
                    pending.push(Step::Bind(*target));
                    pending.push(Step::Expr(*value, boundary));
                }
                StmtKind::Assign { target, value, .. } => {
                    pending.push(Step::Expr(*value, boundary));
                    pending.push(Step::Expr(*target, boundary));
                }
                StmtKind::Expr(expr) => pending.push(Step::Expr(*expr, boundary)),
                StmtKind::Loop(loop_) => match loop_ {
                    ast::LoopKind::Iter {
                        pat,
                        iterable,
                        body,
                        ..
                    } => {
                        pending.push(Step::Expr(*body, boundary));
                        pending.push(Step::Bind(*pat));
                        pending.push(Step::Expr(*iterable, boundary));
                    }
                    ast::LoopKind::While { condition, body } => {
                        pending.push(Step::Expr(*body, boundary));
                        pending.push(Step::Expr(*condition, boundary));
                    }
                    ast::LoopKind::Infinite { body } => pending.push(Step::Expr(*body, boundary)),
                },
                StmtKind::Assert { cond, message } => {
                    if let Some(message) = message {
                        pending.push(Step::Expr(*message, boundary));
                    }
                    pending.push(Step::Expr(*cond, boundary));
                }
            }
        }
    }

    fn expr(&mut self, expr: ExprId) {
        let mut pending = vec![Step::Expr(expr, false)];
        while let Some(step) = pending.pop() {
            if self.escapes {
                return;
            }
            let (expr, boundary) = match step {
                Step::Expr(expr, boundary) => (expr, boundary),
                Step::Bind(pat) => {
                    self.escapes = self.pat_binds(pat);
                    continue;
                }
            };
            match &self.module.expr(expr).kind {
                ExprKind::Name(name) => self.escapes = name == self.name,
                ExprKind::Call { callee, args, .. } => {
                    pending.extend(args.iter().rev().map(|arg| Step::Expr(arg.value, boundary)));
                    let direct = matches!(&self.module.expr(*callee).kind,
                        ExprKind::Name(name) if name == self.name);
                    if direct {
                        self.escapes = boundary;
                    } else {
                        pending.push(Step::Expr(*callee, boundary));
                    }
                }
                ExprKind::MethodCall { base, args, .. } => {
                    pending.extend(args.iter().rev().map(|arg| Step::Expr(arg.value, boundary)));
                    pending.push(Step::Expr(*base, boundary));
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
                        pending.push(Step::Expr(*value, boundary));
                    }
                }
                ExprKind::Str(parts) => {
                    for part in parts.iter().rev() {
                        if let ast::StrPart::Hole { expr, .. } = part {
                            pending.push(Step::Expr(*expr, boundary));
                        }
                    }
                }
                ExprKind::Field { base, .. } => pending.push(Step::Expr(*base, boundary)),
                ExprKind::Index { base, index } => {
                    pending.push(Step::Expr(*index, boundary));
                    pending.push(Step::Expr(*base, boundary));
                }
                ExprKind::Range { start, end, .. } => {
                    pending.push(Step::Expr(*end, boundary));
                    pending.push(Step::Expr(*start, boundary));
                }
                ExprKind::Unary { operand, .. } => pending.push(Step::Expr(*operand, boundary)),
                ExprKind::Binary { lhs, rhs, .. } => {
                    pending.push(Step::Expr(*rhs, boundary));
                    pending.push(Step::Expr(*lhs, boundary));
                }
                ExprKind::If {
                    cond,
                    then_branch,
                    else_branch,
                } => {
                    if let Some(other) = else_branch {
                        pending.push(Step::Expr(*other, boundary));
                    }
                    pending.push(Step::Expr(*then_branch, boundary));
                    pending.push(Step::Expr(*cond, boundary));
                }
                ExprKind::Match { scrutinee, arms } => {
                    for arm in arms.iter().rev() {
                        pending.push(Step::Expr(arm.body, boundary));
                        if let Some(guard) = arm.guard {
                            pending.push(Step::Expr(guard, boundary));
                        }
                        pending.push(Step::Bind(arm.pat));
                    }
                    pending.push(Step::Expr(*scrutinee, boundary));
                }
                ExprKind::Block(block) => self.block(block, boundary, &mut pending),
                ExprKind::Closure { params, body, .. } => {
                    pending.push(Step::Expr(*body, true));
                    pending.extend(params.iter().rev().map(|param| Step::Bind(param.pattern)));
                }
                ExprKind::Spawn(inner) => pending.push(Step::Expr(*inner, true)),
                ExprKind::Try(inner) | ExprKind::Scope { body: inner, .. } => {
                    pending.push(Step::Expr(*inner, boundary))
                }
                ExprKind::List(items) | ExprKind::Tuple(items) => {
                    pending.extend(items.iter().rev().map(|&item| Step::Expr(item, boundary)));
                }
                ExprKind::MapLit(entries) => {
                    for &(key, value) in entries.iter().rev() {
                        pending.push(Step::Expr(value, boundary));
                        pending.push(Step::Expr(key, boundary));
                    }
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

#[cfg(test)]
mod tests {
    use super::*;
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
                    module: &module,
                    name: "callback",
                    escapes: false,
                };
                walk.expr(expr);
                assert_eq!(walk.escapes, expected);
            }
        })
        .join()
        .expect("escape traversal fits the ordinary thread stack");
    }

    #[test]
    fn deep_shadowing_patterns_still_make_a_parameter_escape() {
        std::thread::spawn(|| {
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
                module: &module,
                name: "callback",
                escapes: false,
            };
            assert!(walk.pat_binds(pat));
            assert!(
                !Walk {
                    name: "other",
                    ..walk
                }
                .pat_binds(pat)
            );
        })
        .join()
        .expect("escape pattern traversal fits the ordinary thread stack");
    }
}
