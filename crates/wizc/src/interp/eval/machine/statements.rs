use crate::ast;
use crate::check::types::Ty;
use crate::interp::eval::Slot;
use wizexec::interp::value::{Value, iter_advance, iter_element, iter_len, take_iter_element};
use wizir::ids::{ExprId, PatId, Site};
use wizir::ids::{ModuleId, StructId};

use super::{Action, AfterCleanup, Bound, Cont, LoopState, Machine, Resume};

impl Machine<'_, '_> {
    pub(super) fn next_match(
        &mut self,
        value: Value,
        arms: Vec<ast::MatchArm>,
        mut next: usize,
    ) -> Action {
        while next < arms.len() {
            let arm = arms[next].clone();
            next += 1;
            let matches = {
                let frame = self.frames.last_mut().expect("active frame");
                self.interp.initialize_wildcards(frame, arm.pat);
                self.interp.match_pattern(frame, arm.pat, &value)
            };
            if !matches {
                continue;
            }
            if let Some(guard) = arm.guard {
                self.conts.push(Cont::MatchGuard {
                    value,
                    arms,
                    next,
                    body: arm.body,
                });
                return Action::Eval(guard);
            }
            let site = Site::Pat(arm.pat);
            let leaves = {
                let frame = self.frames.last_mut().expect("active frame");
                self.interp.pattern_leaves(frame, arm.pat, &value)
            };
            return self.after_bindings(vec![(leaves, site)], Resume::Scoped(arm.body));
        }
        unreachable!("exhaustiveness was proven at check time")
    }

    /// The closing of what each binding discards, binding by binding, followed by `then`.
    pub(super) fn after_bindings(&mut self, bound: Vec<Bound>, then: Resume) -> Action {
        self.conts.push(Cont::Resume(then));
        for (leaves, site) in bound.into_iter().rev() {
            self.conts.push(Cont::Resume(Resume::Cleanup(site)));
            self.conts.push(Cont::Resume(Resume::Leaves(leaves, site)));
        }
        Action::Value(Value::unit())
    }

    pub(super) fn scoped_expr(&mut self, expr: ExprId) -> Action {
        if !matches!(
            self.interp.ast(self.module()).expr(expr).kind,
            ast::ExprKind::Block(_)
        ) {
            self.conts.push(Cont::ScopeEnd(Site::Expr(expr)));
        }
        Action::Eval(expr)
    }

    pub(super) fn start_iter(
        &mut self,
        value: Value,
        pat: PatId,
        body: ExprId,
        site: Site,
        slot: u32,
        linear: bool,
    ) -> Action {
        if let Value::Struct(fields) = &value
            && fields.id() == self.interp.world().range.0
        {
            let (Value::Int(start), Value::Int(end), Value::Bool(inclusive)) =
                (&fields[0], &fields[1], &fields[2])
            else {
                unreachable!("Range fields survived checking")
            };
            return self.next_loop(LoopState::Range {
                pat,
                body,
                next: *start,
                end: *end,
                inclusive: *inclusive,
            });
        }
        if let Value::Struct(fields) = &value
            && Some(StructId(fields.id())) == self.interp.world().stride()
        {
            let Value::Struct(fields) = &fields[0] else {
                unreachable!("Stride window survived checking")
            };
            let (Value::Int(start), Value::Int(end), Value::Bool(inclusive)) =
                (&fields[0], &fields[1], &fields[2])
            else {
                unreachable!("Range fields survived checking")
            };
            return self.next_loop(LoopState::Stride {
                pat,
                body,
                next: descent_start(*start, *end, *inclusive),
                low: *start,
            });
        }
        let len = iter_len(&value);
        let frame = self.frames.last_mut().expect("active frame");
        frame.write_slot(slot, value);
        self.next_loop(LoopState::Items {
            pat,
            body,
            site,
            slot,
            next: 0,
            len,
            linear,
        })
    }

    pub(super) fn assertion_failed(
        &self,
        module: ModuleId,
        site: Site,
        text: impl Into<String>,
    ) -> Action {
        Action::Signal(*self.interp.panic_at(module, site, text))
    }

    pub(super) fn next_block(&mut self, expr: ExprId, block: ast::Block, next: usize) -> Action {
        if next < block.statements.len() {
            let statement = block.statements[next].clone();
            self.conts.push(Cont::Block {
                expr,
                block,
                next: next + 1,
            });
            return self.start_statement(Site::Stmt(expr, next as u32), statement);
        }
        match block.tail {
            Some(tail) => {
                self.conts.push(Cont::ScopeEnd(Site::Expr(expr)));
                Action::Eval(tail)
            }
            None => self.start_cleanup(Site::Expr(expr), AfterCleanup::Value(Value::unit())),
        }
    }

    pub(super) fn next_loop(&mut self, mut state: LoopState) -> Action {
        match &mut state {
            LoopState::Items {
                pat,
                body,
                site,
                slot,
                next,
                len,
                linear,
            } => {
                if *next == *len {
                    return self.start_cleanup(*site, AfterCleanup::Value(Value::unit()));
                }
                let frame = self.frames.last_mut().expect("active frame");
                // A map's positions are physical, so the cursor steps past tombstones ([ADR-0095]).
                let at = match &frame.slots[*slot as usize] {
                    Slot::Direct(value) => iter_advance(value, *next),
                    Slot::Cell(cell) => iter_advance(&cell.borrow(), *next),
                    Slot::Uninit => unreachable!("the iterator binding is initialized"),
                };
                if at >= *len {
                    return self.start_cleanup(*site, AfterCleanup::Value(Value::unit()));
                }
                let (pat, body, slot, linear) = (*pat, *body, *slot, *linear);
                *next = at + 1;
                let frame = self.frames.last_mut().expect("active frame");
                let value = match &mut frame.slots[slot as usize] {
                    Slot::Direct(value) if linear => take_iter_element(value, at),
                    Slot::Direct(value) => iter_element(value, at),
                    Slot::Cell(cell) if linear => take_iter_element(&mut cell.borrow_mut(), at),
                    Slot::Cell(cell) => iter_element(&cell.borrow(), at),
                    Slot::Uninit => unreachable!("the iterator binding is initialized"),
                };
                let leaves = self.interp.pattern_leaves(frame, pat, &value);
                self.interp.bind_irrefutable(frame, pat, value);
                self.conts.push(Cont::LoopBody(state));
                let site = Site::Pat(pat);
                self.after_bindings(vec![(leaves, site)], Resume::Scoped(body))
            }
            LoopState::Range {
                pat,
                body,
                next,
                end,
                inclusive,
            } => {
                let Some(value) = advance_range(next, end, inclusive) else {
                    return Action::Value(Value::unit());
                };
                let (pat, body) = (*pat, *body);

                let frame = self.frames.last_mut().expect("active frame");
                self.interp.bind_irrefutable(frame, pat, Value::Int(value));
                self.conts.push(Cont::LoopBody(state));
                self.scoped_expr(body)
            }
            LoopState::Stride {
                pat,
                body,
                next,
                low,
            } => {
                let Some(value) = *next else {
                    return Action::Value(Value::unit());
                };
                *next = (value > *low).then(|| value - 1);
                let (pat, body) = (*pat, *body);

                let frame = self.frames.last_mut().expect("active frame");
                self.interp.bind_irrefutable(frame, pat, Value::Int(value));
                self.conts.push(Cont::LoopBody(state));
                self.scoped_expr(body)
            }
            LoopState::While { condition, .. } => {
                let condition = *condition;
                self.conts.push(Cont::WhileCond(state));
                Action::Eval(condition)
            }
            LoopState::Infinite { body } => {
                let body = *body;
                self.conts.push(Cont::LoopBody(state));
                self.scoped_expr(body)
            }
        }
    }

    fn start_statement(&mut self, site: Site, statement: ast::Stmt) -> Action {
        let module = self.module();
        match statement.kind {
            ast::StmtKind::RejectedFunction(_) => {
                unreachable!("rejected declaration survived checking")
            }
            ast::StmtKind::Let { target, value, .. } => {
                self.conts.push(Cont::Let {
                    pattern: target,
                    value,
                    site,
                });
                Action::Eval(value)
            }
            ast::StmtKind::Assign { target, op, value } => {
                if let ast::ExprKind::Tuple(targets) =
                    self.interp.ast(module).expr(target).kind.clone()
                {
                    self.conts.push(Cont::TupleAssignValue {
                        targets,
                        source: value,
                        site,
                    });
                    Action::Eval(value)
                } else {
                    self.conts.push(Cont::AssignPlace {
                        op,
                        value,
                        module,
                        site,
                    });
                    Action::EvalPlace(target)
                }
            }
            ast::StmtKind::Expr(expr) => {
                self.conts.push(Cont::Discard { site, expr });
                Action::Eval(expr)
            }
            ast::StmtKind::Loop(loop_) => match loop_ {
                ast::LoopKind::Iter {
                    pat,
                    iterable,
                    body,
                } => {
                    let domain = self.interp.world().domains.is_some_and(|domains| {
                        matches!(
                            self.interp.tables(module).expr_tys.get(&iterable),
                            Some(Ty::Struct(id, _)) if *id == domains.arena
                        )
                    });
                    if domain {
                        let refusal = wizexec::interp::DOMAIN_VM_ONLY;
                        return Action::Signal(*self.interp.panic_at(module, site, refusal));
                    }
                    let slot = self.interp.tables(module).iter_slots[&iterable];
                    let linear = self.frame_tables().linear_expr(iterable);
                    self.conts.push(Cont::IterStart {
                        pat,
                        body,
                        site,
                        slot,
                        linear,
                    });
                    Action::Eval(iterable)
                }
                ast::LoopKind::While { condition, body } => {
                    self.next_loop(LoopState::While { condition, body })
                }
                ast::LoopKind::Infinite { body } => self.next_loop(LoopState::Infinite { body }),
            },
            ast::StmtKind::Assert { condition, message } => {
                let compared = match &self.interp.ast(module).expr(condition).kind {
                    ast::ExprKind::Binary { op, lhs, rhs }
                        if message.is_none() && op.is_comparison() =>
                    {
                        Some((*op, *lhs, *rhs))
                    }
                    _ => None,
                };
                if let Some((op, lhs, rhs)) = compared {
                    self.conts.push(Cont::AssertLhs {
                        op,
                        rhs,
                        module,
                        site,
                    });
                    Action::Eval(lhs)
                } else {
                    self.conts.push(Cont::AssertCond {
                        message,
                        module,
                        site,
                    });
                    Action::Eval(condition)
                }
            }
        }
    }
}

fn descent_start(start: i64, end: i64, inclusive: bool) -> Option<i64> {
    match (inclusive, start.cmp(&end)) {
        (_, std::cmp::Ordering::Greater) | (false, std::cmp::Ordering::Equal) => None,
        (true, _) => Some(end),
        (false, _) => Some(end - 1),
    }
}

fn advance_range(next: &mut i64, end: &mut i64, inclusive: &mut bool) -> Option<i64> {
    let runs = if *inclusive {
        *next <= *end
    } else {
        *next < *end
    };
    if !runs {
        return None;
    }
    let value = *next;
    *next = match next.checked_add(1) {
        Some(value) => value,
        None => *end,
    };
    if value == i64::MAX {
        *inclusive = false;
        *end = i64::MAX;
    }
    Some(value)
}
