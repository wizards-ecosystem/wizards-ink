use super::driver::{Frame, Use, Work};
use super::*;
use crate::check::transaction::retire::{self, Retirement, add, admit};
use crate::compiler_control::materialize::reserve_vec;

pub(super) struct BreakGroup<'a> {
    states: Vec<State<'a>>,
    capacity: u64,
}

impl<'a> BreakGroup<'a> {
    fn new(budget: &dyn Budget) -> Result<Self> {
        budget.nodes(1)?;
        let states = owned_vec(budget)?;
        admit(budget, 1, || Self {
            states,
            capacity: 0,
        })
    }

    pub(super) fn push(&mut self, budget: &dyn Budget, state: State<'a>) -> Result<()> {
        budget.work(1)?;
        let required = self
            .states
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut self.states, &mut self.capacity, required)?;
        budget.poll()?;
        self.states.push(state);
        Ok(())
    }

    fn pop(&mut self, budget: &dyn Budget) -> Result<Option<State<'a>>> {
        budget.work(1)?;
        budget.poll()?;
        Ok(self.states.pop())
    }

    fn is_empty(&self) -> bool {
        self.states.is_empty()
    }

    fn finish(self, budget: &dyn Budget) -> Result<()> {
        assert!(self.states.is_empty(), "settled linear break group");
        retire::finish(budget, self, Ok(()))
    }
}

impl Retirement for BreakGroup<'_> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        add(budget, 1, self.states.retirement_work_in(budget)?)
    }
}

pub(super) struct LoopState<'a> {
    span: Span,
    body: ExprId,
    binder: bool,
    iterator: Option<u32>,
    before: State<'a>,
    zero_run: bool,
}

impl<'a> Walk<'a> {
    fn push_break_group(&mut self, group: BreakGroup<'a>) -> Result<()> {
        self.budget.work(1)?;
        let required = self
            .break_states
            .len()
            .checked_add(1)
            .ok_or_else(|| self.budget.overflow_error())?;
        reserve_vec(
            self.budget,
            &mut self.break_states,
            &mut self.break_state_capacity,
            required,
        )?;
        self.budget.poll()?;
        self.break_states.push(group);
        Ok(())
    }

    pub(super) fn start_loop(
        &mut self,
        kind: &'a ast::LoopKind,
        span: Span,
        work: &mut Work<'a>,
    ) -> Result<()> {
        let header = match kind {
            ast::LoopKind::Iter {
                inout, iterable, ..
            } => Some((*iterable, if *inout { Use::Borrow } else { Use::Value })),
            ast::LoopKind::While { condition, .. } => Some((*condition, Use::Value)),
            ast::LoopKind::Infinite { .. } => None,
        };
        work.push(|| Frame::LoopBody { kind, span })?;
        if let Some((expr, usage)) = header {
            work.push(|| Frame::Expr(expr, usage))?;
        }
        Ok(())
    }

    pub(super) fn start_loop_body(
        &mut self,
        kind: &'a ast::LoopKind,
        span: Span,
        work: &mut Work<'a>,
    ) -> Result<()> {
        let (body, binder, iterator, inout) = match kind {
            ast::LoopKind::Iter {
                inout,
                pat,
                iterable,
                body,
            } => {
                let iterator =
                    if *inout {
                        None
                    } else {
                        self.budget.lookup(4)?;
                        match self.tables.linear_exprs.get(iterable) {
                            Some(ty) => {
                                self.budget.lookup(4)?;
                                let slot =
                                    self.tables.iter_slots.get(iterable).copied().ok_or_else(
                                        || self.budget.stop_error(CompilerError::Invalidated),
                                    )?;
                                Some((slot, ty, self.expr_span(*iterable)?))
                            }
                            None => None,
                        }
                    };
                (*body, Some(*pat), iterator, *inout)
            }
            ast::LoopKind::While { body, .. } | ast::LoopKind::Infinite { body } => {
                (*body, None, None, false)
            }
        };
        let floor = self.block_starts.len();
        if let Some((slot, ty, at)) = iterator {
            self.open_block()?;
            self.declare(slot, at, ty)?;
        }
        if let ast::LoopKind::Iter {
            inout: false,
            iterable,
            ..
        } = kind
        {
            self.consume_result(*iterable)?;
        }
        let before = self.state.copy_in(self.budget)?;
        let continue_floor = self.block_starts.len();
        if let Some(pattern) = binder {
            self.open_block()?;
            if inout {
                self.bind_borrowed(pattern)?;
            } else {
                self.bind_pattern(pattern)?;
            }
        }
        push_scalar(
            self.budget,
            &mut self.loop_floors,
            &mut self.loop_floor_capacity,
            || (floor, continue_floor),
        )?;
        self.push_break_group(BreakGroup::new(self.budget)?)?;
        let state = LoopState {
            span,
            body,
            binder: binder.is_some(),
            iterator: iterator.map(|(slot, _, _)| slot),
            before,
            zero_run: !matches!(kind, ast::LoopKind::Infinite { .. }),
        };
        work.push(|| Frame::LoopFinish(state))?;
        work.push(|| Frame::Consume(body))?;
        work.push(|| Frame::Expr(body, Use::Value))?;
        Ok(())
    }

    pub(super) fn finish_loop(&mut self, state: LoopState<'a>, flow: Flow) -> Result<()> {
        let LoopState {
            span,
            body,
            binder,
            iterator,
            before,
            zero_run,
        } = state;
        let floor = self
            .loop_floors
            .len()
            .checked_sub(1)
            .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
        budgeted_truncate(self.budget, &mut self.loop_floors, floor, 3)?;
        self.budget.work(1)?;
        self.budget.poll()?;
        let mut breaks = self
            .break_states
            .pop()
            .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
        if binder {
            self.leave_block(flow, self.expr_span(body)?, None)?;
        }
        let repeatable = matches!(flow, Flow::Normal | Flow::Continue);
        let entry_exit = zero_run || (!repeatable && breaks.is_empty());
        let mut post = entry_exit
            .then(|| before.copy_in(self.budget))
            .transpose()?;
        let mut flagged = owned_vec(self.budget)?;
        let mut flagged_capacity = 0;
        if repeatable {
            let mut after = before.copy_in(self.budget)?;
            for index in 0..before.len() {
                self.budget.work(1)?;
                let Some(status) = before.status_at(index) else {
                    continue;
                };
                let Ownership::Live {
                    moved: before_moved,
                } = &status.ownership
                else {
                    continue;
                };
                let moved = match self.state.status_at(index).map(|status| &status.ownership) {
                    Some(Ownership::Moved { at }) | Some(Ownership::Maybe { at }) => Some(*at),
                    Some(Ownership::Live { moved }) => {
                        moved.change_from(self.budget, before_moved, status.name)?
                    }
                    _ => None,
                };
                let Some(moved) = moved else {
                    continue;
                };
                let slot = u32::try_from(index).map_err(|_| self.budget.overflow_error())?;
                let next = Ownership::moved(self.budget, moved)?;
                after
                    .get_mut(self.budget, slot)?
                    .expect("loop entry slot")
                    .replace_ownership(self.budget, next)?;
                push_scalar(self.budget, &mut flagged, &mut flagged_capacity, || {
                    (slot, moved)
                })?;
                self.report_fixit(
                    "resource-moved-in-loop",
                    moved,
                    "this linear value is moved inside a loop, so the next turn would move it again",
                    "move it after the loop, or create it inside the loop",
                )?;
            }
            post = Some(match post {
                Some(entry) => merge(self.budget, entry, after)?,
                None => after,
            });
        }
        while let Some(mut break_state) = breaks.pop(self.budget)? {
            for index in 0..break_state.len() {
                self.budget.work(1)?;
                if break_state.status_at(index).is_some() && before.status_at(index).is_none() {
                    break_state.remove(
                        self.budget,
                        u32::try_from(index).map_err(|_| self.budget.overflow_error())?,
                    )?;
                }
            }
            post = Some(match post {
                Some(joined) => merge(self.budget, joined, break_state)?,
                None => break_state,
            });
        }
        breaks.finish(self.budget)?;
        let Some(mut post) = post else {
            retire::finish(self.budget, flagged, Ok(()))?;
            return retire::finish(
                self.budget,
                before,
                Err(self.budget.stop_error(CompilerError::Invalidated)),
            );
        };
        for (slot, at) in &flagged {
            self.budget.work(1)?;
            if post.status_at(*slot as usize).is_some() {
                let next = Ownership::moved(self.budget, *at)?;
                post.get_mut(self.budget, *slot)?
                    .expect("flagged loop slot")
                    .replace_ownership(self.budget, next)?;
            }
        }
        retire::finish(self.budget, flagged, Ok(()))?;
        before.finish(self.budget)?;
        self.set_state(post)?;
        self.record_unwind(span)?;
        if let Some(slot) = iterator {
            let live = matches!(
                self.state
                    .get(self.budget, slot)?
                    .map(|status| &status.ownership),
                Some(Ownership::Live { .. })
            );
            if live {
                let next = Ownership::moved(self.budget, span)?;
                self.state
                    .get_mut(self.budget, slot)?
                    .expect("known iterator slot")
                    .replace_ownership(self.budget, next)?;
            }
            self.leave_block(Flow::Normal, span, None)?;
        }
        Ok(())
    }
}
