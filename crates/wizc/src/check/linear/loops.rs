use crate::ast;
use crate::check::transaction::retire::{self, Retirement, add, admit};
use crate::check::types::Ty;
use crate::check::world::CleanupHold;
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::reserve_vec;
use wizir::ids::{ExprId, Site};
use wizir::span::Span;

use super::driver::{Frame, Use, Work};
use super::moves::merge;
use super::storage::{MovedPaths, Ownership, Result, State, Status};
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
    site: Site,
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
        site: Site,
        work: &mut Work<'budget>,
    ) -> Result<()> {
        self.open_loops += 1;
        let restores = self.restores.len();
        let (header, entry) = match kind {
            ast::LoopKind::Iter { iterable, .. } => (Some(*iterable), None),
            ast::LoopKind::While { condition, .. } => {
                (Some(*condition), Some(self.state.copy_in(self.budget)?))
            }
            ast::LoopKind::Infinite { .. } => (None, None),
        };
        work.push(|| Frame::LoopBody {
            kind,
            site,
            entry,
            restores,
        })?;
        if let Some(expr) = header {
            work.push(|| Frame::Expr(expr, Use::Value))?;
        }
        Ok(())
    }

    pub(super) fn start_loop_body(
        &mut self,
        kind: &'budget ast::LoopKind,
        site: Site,
        entry: Option<State<'budget>>,
        restores: usize,
        work: &mut Work<'budget>,
    ) -> Result<()> {
        let (body, binder, iterator) = match kind {
            ast::LoopKind::Iter {
                pat,
                iterable,
                body,
            } => (*body, Some(*pat), self.loop_iterator(*iterable)?),
            ast::LoopKind::While { body, .. } | ast::LoopKind::Infinite { body } => {
                (*body, None, None)
            }
        };
        let floor = self.block_starts.len();
        if let Some((slot, ty, at, linear)) = iterator {
            self.open_block()?;
            if linear {
                self.declare_temp(slot, at, ty)?;
            } else {
                self.declare_held(slot, at, ty)?;
            }
        }
        if let ast::LoopKind::Iter { iterable, .. } = kind {
            self.consume_result(*iterable)?;
        }
        let before = match entry {
            Some(entry) => entry,
            None => self.state.copy_in(self.budget)?,
        };
        let continue_floor = self.block_starts.len();
        if let Some(pattern) = binder {
            self.open_block()?;
            self.bind_pattern(pattern)?;
            self.discard_pattern(pattern, Site::Pat(pattern))?;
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
            site,
            body,
            binder: binder.is_some(),
            iterator: iterator.map(|(slot, ..)| slot),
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
            site,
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
            self.leave_block(flow, Site::Expr(body), None)?;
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
        let mut post = match post {
            Some(post) => post,
            None => before.copy_in(self.budget)?,
        };
        for (slot, at) in &flagged {
            self.budget.work(1)?;
            if let Some(status) = post.status_at(*slot as usize) {
                let next = self.settled_after_loop(status, *slot, *at, ends, &continues)?;
                post.get_mut(self.budget, *slot)?
                    .expect("flagged loop slot")
                    .replace_ownership(self.budget, next)?;
            }
        }
        retire::finish(self.budget, flagged, Ok(()))?;
        while let Some(pass) = continues.pop(self.budget)? {
            pass.finish(self.budget)?;
        }
        continues.finish(self.budget)?;
        before.finish(self.budget)?;
        self.open_loops -= 1;
        if self.open_loops == 0 {
            let retirement =
                u64::try_from(self.restores.len()).map_err(|_| self.budget.overflow_error())?;
            budgeted_truncate(self.budget, &mut self.restores, 0, retirement)?;
        }
        self.set_state(post)?;
        self.record_unwind(site)?;
        if iterator.is_some() {
            self.leave_block(Flow::Normal, site, None)?;
        }
        Ok(if exits { Flow::Normal } else { Flow::Diverged })
    }

    /// The loop owns its iterable while it runs: a linear one it consumes element by element, a
    /// copyable one that may reach a channel it holds until the loop ends ([ADR-0209]).
    fn loop_iterator(&self, iterable: ExprId) -> Result<Option<(u32, &'budget Ty, Span, bool)>> {
        self.budget.lookup(4)?;
        let (ty, linear) = if let Some(ty) = self.linear_entry(iterable) {
            (ty, true)
        } else {
            self.budget.lookup(4)?;
            match self.tables.expr_tys.get(&iterable) {
                Some(ty) if self.world.cleanup_hold_in(self.budget, ty)? != CleanupHold::None => {
                    (ty, false)
                }
                _ => return Ok(None),
            }
        };
        self.budget.lookup(4)?;
        let slot = self
            .tables
            .iter_slots
            .get(&iterable)
            .copied()
            .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
        Ok(Some((slot, ty, self.expr_span(iterable)?, linear)))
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
                    let Some((moved, restored)) =
                        self.moved_in_loop(index, before_moved, ends, continues)?
                    else {
                        continue;
                    };
                    let slot = u32::try_from(index).map_err(|_| self.budget.overflow_error())?;
                    push_scalar(self.budget, flagged, flagged_capacity, || (slot, moved))?;
                    if restored {
                        let at = self.take_restore(restores, slot)?.unwrap_or(moved);
                        self.report_fixit(
                            "resource-overwritten",
                            at,
                            "this gives a value back to a place moved before the loop, so the next turn would overwrite it",
                            "give the value back after the loop, or move it out again before the turn ends",
                        )?;
                    } else {
                        self.report_fixit(
                            "resource-moved-in-loop",
                            moved,
                            "this linear value is moved inside a loop, so the next turn would move it again",
                            "move it after the loop, or create it inside the loop",
                        )?;
                    }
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
        before_moved: &MovedPaths,
        ends: bool,
        continues: &StateList<'budget>,
    ) -> Result<Option<(Span, bool)>> {
        let budget = self.budget;
        let passes = ends
            .then_some(&self.state)
            .into_iter()
            .chain(&continues.states);
        let mut moved = None;
        for pass in passes {
            budget.work(1)?;
            moved = match pass.status_at(index).map(|status| &status.ownership) {
                Some(Ownership::Moved { at } | Ownership::Maybe { at }) => Some((*at, false)),
                Some(Ownership::Live { moved }) => moved.first_difference(budget, before_moved)?,
                _ => None,
            };
            if moved.is_some() {
                break;
            }
        }
        Ok(moved)
    }

    /// A refused loop leaves each place any turn moved counted as moved, so the refusal does not repeat.
    fn settled_after_loop(
        &self,
        status: &Status<'budget>,
        slot: u32,
        at: Span,
        ends: bool,
        continues: &StateList<'budget>,
    ) -> Result<Ownership> {
        let Ownership::Live { moved } = &status.ownership else {
            return Ownership::moved(self.budget, at);
        };
        let mut settled = moved.copy_in(self.budget)?;
        let passes = ends
            .then_some(&self.state)
            .into_iter()
            .chain(&continues.states);
        for pass in passes {
            self.budget.work(1)?;
            match pass
                .status_at(slot as usize)
                .map(|status| &status.ownership)
            {
                Some(Ownership::Live { moved }) => {
                    let joined = settled.join(self.budget, moved)?;
                    retire::finish(self.budget, std::mem::replace(&mut settled, joined), Ok(()))?;
                }
                Some(Ownership::Moved { .. } | Ownership::Maybe { .. }) => {
                    retire::finish(self.budget, settled, Ok(()))?;
                    return Ownership::moved(self.budget, at);
                }
                _ => {}
            }
        }
        settled.settle(self.budget)?;
        Ownership::partly_moved(self.budget, settled)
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
