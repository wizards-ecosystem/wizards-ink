use crate::ast::{self, ExprId};
use crate::check::transaction::retire::{self, Retirement, add, admit};
use crate::check::types::Ty;
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::reserve_vec;
use crate::span::Span;

use super::driver::{Frame, Use, Work};
use super::moves::merge;
use super::storage::{MovedPaths, Ownership, Result, State};
use super::{Flow, Walk, budgeted_truncate, owned_vec, push_scalar};

pub(super) struct StateList<'states> {
    states: Vec<State<'states>>,
    capacity: u64,
}

impl<'states> StateList<'states> {
    pub(super) fn push(&mut self, budget: &dyn Budget, state: State<'states>) -> Result<()> {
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

    fn new(budget: &dyn Budget) -> Result<Self> {
        budget.nodes(1)?;
        let states = owned_vec(budget)?;
        admit(budget, 1, || Self {
            states,
            capacity: 0,
        })
    }

    fn pop(&mut self, budget: &dyn Budget) -> Result<Option<State<'states>>> {
        budget.work(1)?;
        budget.poll()?;
        Ok(self.states.pop())
    }

    fn is_empty(&self) -> bool {
        self.states.is_empty()
    }

    fn finish(self, budget: &dyn Budget) -> Result<()> {
        assert!(self.states.is_empty(), "settled linear loop exit states");
        retire::finish(budget, self, Ok(()))
    }
}

impl Retirement for StateList<'_> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        add(budget, 1, self.states.retirement_work_in(budget)?)
    }
}

pub(super) struct LoopExits<'breaks> {
    pub(super) breaks: StateList<'breaks>,
    pub(super) continues: StateList<'breaks>,
}

impl LoopExits<'_> {
    fn new(budget: &dyn Budget) -> Result<Self> {
        Ok(Self {
            breaks: StateList::new(budget)?,
            continues: StateList::new(budget)?,
        })
    }
}

impl Retirement for LoopExits<'_> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        add(
            budget,
            self.breaks.retirement_work_in(budget)?,
            self.continues.retirement_work_in(budget)?,
        )
    }
}

pub(super) struct LoopState<'before> {
    span: Span,
    body: ExprId,
    binder: bool,
    iterator: Option<u32>,
    before: State<'before>,
    zero_run: bool,
    restores: usize,
}

impl<'budget> Walk<'budget> {
    pub(super) fn start_loop(
        &mut self,
        kind: &'budget ast::LoopKind,
        span: Span,
        work: &mut Work<'budget>,
    ) -> Result<()> {
        self.open_loops += 1;
        let restores = self.restores.len();
        let (header, entry) = match kind {
            ast::LoopKind::Iter {
                inout, iterable, ..
            } => {
                if *inout {
                    self.check_comparison_mutation(*iterable)?;
                }
                (
                    Some((*iterable, if *inout { Use::Borrow } else { Use::Value })),
                    None,
                )
            }
            ast::LoopKind::While { condition, .. } => (
                Some((*condition, Use::Value)),
                Some(self.state.copy_in(self.budget)?),
            ),
            ast::LoopKind::Infinite { .. } => (None, None),
        };
        work.push(|| Frame::LoopBody {
            kind,
            span,
            entry,
            restores,
        })?;
        if let Some((expr, usage)) = header {
            work.push(|| Frame::Expr(expr, usage))?;
        }
        Ok(())
    }

    pub(super) fn start_loop_body(
        &mut self,
        kind: &'budget ast::LoopKind,
        span: Span,
        entry: Option<State<'budget>>,
        restores: usize,
        work: &mut Work<'budget>,
    ) -> Result<()> {
        let (body, binder, iterator, inout) = match kind {
            ast::LoopKind::Iter {
                inout,
                pat,
                iterable,
                body,
            } => {
                let iterator = if *inout {
                    None
                } else {
                    self.linear_iterator(*iterable)?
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
        let before = match entry {
            Some(entry) => entry,
            None => self.state.copy_in(self.budget)?,
        };
        let continue_floor = self.block_starts.len();
        if let Some(pattern) = binder {
            self.open_block()?;
            if inout {
                self.bind_borrowed(pattern)?;
            } else {
                self.bind_pattern(pattern)?;
                self.discard_pattern(pattern, self.ast.pat(pattern).span)?;
            }
        }
        push_scalar(
            self.budget,
            &mut self.loop_floors,
            &mut self.loop_floor_capacity,
            || (floor, continue_floor),
        )?;
        let entered = !work.flow.diverges();
        let mut exits = LoopExits::new(self.budget)?;
        if entered && matches!(kind, ast::LoopKind::While { .. }) {
            let exit = self.state.copy_in(self.budget)?;
            exits.breaks.push(self.budget, exit)?;
        }
        self.push_loop_exits(exits)?;
        let state = LoopState {
            span,
            body,
            binder: binder.is_some(),
            iterator: iterator.map(|(slot, _, _)| slot),
            before,
            zero_run: entered && matches!(kind, ast::LoopKind::Iter { .. }),
            restores,
        };
        work.push(|| Frame::LoopFinish(state))?;
        work.consumed(body)?;
        Ok(())
    }

    pub(super) fn finish_loop(&mut self, state: LoopState<'budget>, flow: Flow) -> Result<Flow> {
        let LoopState {
            span,
            body,
            binder,
            iterator,
            before,
            zero_run,
            restores,
        } = state;
        let floor = self
            .loop_floors
            .len()
            .checked_sub(1)
            .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
        budgeted_truncate(self.budget, &mut self.loop_floors, floor, 3)?;
        self.budget.work(1)?;
        self.budget.poll()?;
        let LoopExits {
            mut breaks,
            mut continues,
        } = self
            .loop_exits
            .pop()
            .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
        if binder {
            self.leave_block(flow, self.expr_span(body)?, None)?;
        }
        let ends = flow == Flow::Normal;
        let exits = zero_run || !breaks.is_empty();
        let mut post = zero_run.then(|| before.copy_in(self.budget)).transpose()?;
        let mut flagged = owned_vec(self.budget)?;
        let mut flagged_capacity = 0;
        self.check_loop_slots(
            &before,
            ends,
            &continues,
            restores,
            &mut flagged,
            &mut flagged_capacity,
        )?;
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
        while let Some(pass) = continues.pop(self.budget)? {
            pass.finish(self.budget)?;
        }
        continues.finish(self.budget)?;
        let mut post = match post {
            Some(post) => post,
            None => before.copy_in(self.budget)?,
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
        self.open_loops -= 1;
        if self.open_loops == 0 {
            let retirement =
                u64::try_from(self.restores.len()).map_err(|_| self.budget.overflow_error())?;
            budgeted_truncate(self.budget, &mut self.restores, 0, retirement)?;
        }
        self.set_state(post)?;
        self.record_unwind(span)?;
        if iterator.is_some() {
            self.leave_block(Flow::Normal, span, None)?;
        }
        Ok(if exits { Flow::Normal } else { Flow::Diverged })
    }

    fn linear_iterator(&self, iterable: ExprId) -> Result<Option<(u32, &'budget Ty, Span)>> {
        self.budget.lookup(4)?;
        let Some(ty) = self.linear_entry(iterable)? else {
            return Ok(None);
        };
        self.budget.lookup(4)?;
        let slot = self
            .tables
            .iter_slots
            .get(&iterable)
            .copied()
            .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
        Ok(Some((slot, ty, self.expr_span(iterable)?)))
    }

    fn push_loop_exits(&mut self, group: LoopExits<'budget>) -> Result<()> {
        self.budget.work(1)?;
        let required = self
            .loop_exits
            .len()
            .checked_add(1)
            .ok_or_else(|| self.budget.overflow_error())?;
        reserve_vec(
            self.budget,
            &mut self.loop_exits,
            &mut self.loop_exit_capacity,
            required,
        )?;
        self.budget.poll()?;
        self.loop_exits.push(group);
        Ok(())
    }

    fn check_loop_slots(
        &mut self,
        before: &State<'budget>,
        ends: bool,
        continues: &StateList<'budget>,
        restores: usize,
        flagged: &mut Vec<(u32, Span)>,
        flagged_capacity: &mut u64,
    ) -> Result<()> {
        for index in 0..before.len() {
            self.budget.work(1)?;
            let Some(status) = before.status_at(index) else {
                continue;
            };
            match &status.ownership {
                Ownership::Live {
                    moved: before_moved,
                } => {
                    let Some(moved) =
                        self.moved_in_loop(index, status.name, before_moved, ends, continues)?
                    else {
                        continue;
                    };
                    let slot = u32::try_from(index).map_err(|_| self.budget.overflow_error())?;
                    push_scalar(self.budget, flagged, flagged_capacity, || (slot, moved))?;
                    self.report_fixit(
                        "resource-moved-in-loop",
                        moved,
                        "this linear value is moved inside a loop, so the next turn would move it again",
                        "move it after the loop, or create it inside the loop",
                    )?;
                }
                Ownership::Moved { .. } => {
                    self.check_given_back_in_loop(index, ends, continues, restores)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn moved_in_loop(
        &self,
        index: usize,
        name: Span,
        before_moved: &MovedPaths,
        ends: bool,
        continues: &StateList<'budget>,
    ) -> Result<Option<Span>> {
        let budget = self.budget;
        let passes = ends
            .then_some(&self.state)
            .into_iter()
            .chain(&continues.states);
        let mut moved = None;
        for pass in passes {
            budget.work(1)?;
            moved = match pass.status_at(index).map(|status| &status.ownership) {
                Some(Ownership::Moved { at } | Ownership::Maybe { at }) => Some(*at),
                Some(Ownership::Live { moved }) => moved.change_from(budget, before_moved, name)?,
                _ => None,
            };
            if moved.is_some() {
                break;
            }
        }
        Ok(moved)
    }

    fn check_given_back_in_loop(
        &mut self,
        index: usize,
        ends: bool,
        continues: &StateList<'budget>,
        restores: usize,
    ) -> Result<()> {
        let budget = self.budget;
        let passes = ends
            .then_some(&self.state)
            .into_iter()
            .chain(&continues.states);
        let mut given_back = false;
        for pass in passes {
            budget.work(1)?;
            given_back |= matches!(
                pass.status_at(index).map(|status| &status.ownership),
                Some(Ownership::Live { .. } | Ownership::Maybe { .. })
            );
        }
        let slot = u32::try_from(index).map_err(|_| self.budget.overflow_error())?;
        // An inner loop that reported this place already took its restores.
        if given_back && let Some(at) = self.take_restore(restores, slot)? {
            self.report_fixit(
                            "resource-overwritten",
                            at,
                            "this gives a value back to a place moved before the loop, so the next turn would overwrite it",
                            "give the value back after the loop, or move it out again before the turn ends",
                        )?;
        }
        Ok(())
    }

    fn take_restore(&mut self, floor: usize, slot: u32) -> Result<Option<Span>> {
        self.budget
            .work(u64::try_from(self.restores.len()).map_err(|_| self.budget.overflow_error())?)?;
        self.budget.poll()?;
        let mut first = None;
        let mut index = 0;
        self.restores.retain(|&(restored, at)| {
            let taken = index >= floor && restored == slot;
            index += 1;
            if taken {
                first.get_or_insert(at);
            }
            !taken
        });
        Ok(first)
    }
}
