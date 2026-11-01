use crate::ast::{self, ExprId, PatId};
use crate::check::types::ModuleId;
use crate::check::{NameRes, PatRes};
use crate::interp::eval::{Place, PlaceValue, Proj, Signal, Slot};
use crate::interp::value::{Value, iter_advance, iter_element, iter_len, take_iter_element};
use crate::span::Span;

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
            let span = self.interp.ast(self.module()).pat(arm.pat).span;
            let leaves = {
                let frame = self.frames.last_mut().expect("active frame");
                self.interp.pattern_leaves(frame, arm.pat, &value)
            };
            return self.after_bindings(vec![(leaves, span)], Resume::Scoped(arm.body));
        }
        unreachable!("exhaustiveness was proven at check time")
    }

    /// The closing of what each binding discards, binding by binding, followed by `then`.
    pub(super) fn after_bindings(&mut self, bound: Vec<Bound>, then: Resume) -> Action {
        self.conts.push(Cont::Resume(then));
        for (leaves, span) in bound.into_iter().rev() {
            self.conts.push(Cont::Resume(Resume::Cleanup(span)));
            self.conts.push(Cont::Resume(Resume::Leaves(leaves, span)));
        }
        Action::Value(Value::unit())
    }

    pub(super) fn scoped_expr(&mut self, expr: ExprId) -> Action {
        if !matches!(
            self.interp.ast(self.module()).expr(expr).kind,
            ast::ExprKind::Block(_)
        ) {
            self.conts.push(Cont::ScopeEnd(
                self.interp.ast(self.module()).expr(expr).span,
            ));
        }
        Action::Eval(expr)
    }

    pub(super) fn start_iter(
        &mut self,
        value: Value,
        pat: PatId,
        body: ExprId,
        span: Span,
        slot: u32,
        linear: bool,
    ) -> Action {
        if let Value::Struct { id, fields } = &value
            && *id == self.interp.world().range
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
        let len = iter_len(&value);
        let frame = self.frames.last_mut().expect("active frame");
        frame.write_slot(slot, value);
        self.next_loop(LoopState::Items {
            pat,
            body,
            span,
            slot,
            next: 0,
            len,
            linear,
        })
    }

    pub(super) fn commit_inout(&mut self, state: &LoopState) -> Result<(), (Box<Signal>, Value)> {
        let LoopState::InoutItems {
            place,
            binder,
            next,
            ..
        } = state
        else {
            return Ok(());
        };
        let index = next
            .checked_sub(1)
            .expect("an active mutating iteration has an element");
        let mut element = place.clone();
        element.projs.push(Proj::ListIdx(
            i64::try_from(index).expect("a List index fits in Int"),
        ));
        let binding = Place {
            root: NameRes::Local(*binder),
            projs: Vec::new(),
            span: place.span,
        };
        let Ok(value) = self.take_place(&binding) else {
            unreachable!("a mutating iteration binder is a local place")
        };
        self.write_place(&element, value)
    }

    pub(super) fn assertion_failed(
        &self,
        module: ModuleId,
        span: Span,
        text: impl Into<String>,
    ) -> Action {
        Action::Signal(*self.interp.panic_at(module, span, text))
    }

    pub(super) fn start_inout_iter(&mut self, place: Place, pat: PatId, body: ExprId) -> Action {
        let len = match self
            .interp
            .with_place(self.frame(), &place, |value| match value {
                PlaceValue::Value(Value::List(items)) => items.len(),
                PlaceValue::Window(_, start, end) => end - start,
                _ => unreachable!("mutating iteration over a non-List survived checking"),
            }) {
            Ok(len) => len,
            Err(signal) => return Action::Signal(*signal),
        };
        let module = self.module();
        let Some(PatRes::Binding(binder)) =
            self.interp.tables(module).pattern_resolutions.get(&pat)
        else {
            unreachable!("a mutating iteration binder survived checking without one slot")
        };
        self.next_loop(LoopState::InoutItems {
            pat,
            body,
            place,
            binder: *binder,
            next: 0,
            len,
        })
    }

    pub(super) fn next_block(&mut self, block: ast::Block, next: usize, span: Span) -> Action {
        if next < block.statements.len() {
            let statement = block.statements[next].clone();
            self.conts.push(Cont::Block {
                block,
                next: next + 1,
                span,
            });
            return self.start_statement(statement);
        }
        match block.tail {
            Some(tail) => {
                self.conts.push(Cont::ScopeEnd(span));
                Action::Eval(tail)
            }
            None => self.start_cleanup(span, AfterCleanup::Value(Value::unit())),
        }
    }

    pub(super) fn next_loop(&mut self, mut state: LoopState) -> Action {
        match &mut state {
            LoopState::InoutItems {
                pat,
                body,
                place,
                next,
                len,
                ..
            } => {
                if *next == *len {
                    return Action::Value(Value::unit());
                }
                let mut element = place.clone();
                element.projs.push(Proj::ListIdx(
                    i64::try_from(*next).expect("a List index fits in Int"),
                ));
                let value = match self.take_place(&element) {
                    Ok(value) => value,
                    Err(signal) => return Action::Signal(*signal),
                };
                let (pat, body) = (*pat, *body);
                *next += 1;
                let frame = self.frames.last_mut().expect("active frame");
                self.interp.bind_irrefutable(frame, pat, value);
                self.conts.push(Cont::LoopBody(state));
                self.scoped_expr(body)
            }
            LoopState::Items {
                pat,
                body,
                span,
                slot,
                next,
                len,
                linear,
            } => {
                if *next == *len {
                    return self.start_cleanup(*span, AfterCleanup::Value(Value::unit()));
                }
                let frame = self.frames.last_mut().expect("active frame");
                // A map's positions are physical, so the cursor steps past tombstones ([ADR-0095]).
                let at = match &frame.slots[*slot as usize] {
                    Slot::Direct(value) => iter_advance(value, *next),
                    Slot::Cell(cell) => iter_advance(&cell.borrow(), *next),
                    Slot::Uninit => unreachable!("the iterator binding is initialized"),
                };
                if at >= *len {
                    return self.start_cleanup(*span, AfterCleanup::Value(Value::unit()));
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
                let span = self.interp.ast(self.module()).pat(pat).span;
                self.after_bindings(vec![(leaves, span)], Resume::Scoped(body))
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

    fn start_statement(&mut self, statement: ast::Stmt) -> Action {
        let module = self.module();
        match statement.kind {
            ast::StmtKind::RejectedFunction(_) => {
                unreachable!("rejected declaration survived checking")
            }
            ast::StmtKind::Let { target, value, .. } => {
                self.conts.push(Cont::Let {
                    pattern: target,
                    value,
                    span: statement.span,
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
                        span: statement.span,
                    });
                    Action::Eval(value)
                } else {
                    self.conts.push(Cont::AssignPlace {
                        op,
                        value,
                        module,
                        span: statement.span,
                    });
                    Action::EvalPlace(target)
                }
            }
            ast::StmtKind::Expr(expr) => {
                self.conts.push(Cont::Discard(statement.span));
                Action::Eval(expr)
            }
            ast::StmtKind::Loop(loop_) => match loop_ {
                ast::LoopKind::Iter {
                    inout,
                    pat,
                    iterable,
                    body,
                } => {
                    if inout {
                        self.conts.push(Cont::InoutIterStart { pat, body });
                        return Action::EvalPlace(iterable);
                    }
                    let slot = self.interp.tables(module).iter_slots[&iterable];
                    let linear = self.ownership().linear_expr(iterable);
                    self.conts.push(Cont::IterStart {
                        pat,
                        body,
                        span: statement.span,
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
                        span: statement.span,
                    });
                    Action::Eval(lhs)
                } else {
                    self.conts.push(Cont::AssertCond {
                        message,
                        module,
                        span: statement.span,
                    });
                    Action::Eval(condition)
                }
            }
        }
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
