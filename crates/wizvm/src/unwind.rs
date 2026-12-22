use std::collections::VecDeque;

use crate::coverage::{Outcome, Phase};
use wizexec::execution::{CallAdmission, CallOwnership, FailureCause};
use wizexec::interp::value::{Value, argument_plan, cleanup_values, drain_deferred, owned_plan};
use wizexec::interp::{Panic, heap};
use wizir::code::{Callee, CleanupDrop, OwnershipClass, Place, Reg, Root, resume_plan};
use wizir::ids::Close;
use wizir::ids::FnId;

use super::tasks::WaitReason;
use super::tasks::retire_results;
use super::{DEFERRED_DROP_BUDGET, Invocation, Site, Slot, Trap, Vm, parameter_drops};

pub(super) struct Cleanup {
    pub(super) pc: usize,
    pub(super) leaves: VecDeque<(Close, Value)>,
    pub(super) observations: VecDeque<Option<u64>>,
    pub(super) pending_call: Option<crate::coverage::CodeAnchor>,
    pub(super) pending_signal: Option<crate::coverage::CodeAnchor>,
    pub(super) shield_depth: usize,
    pub(super) site: Site,
    pub(super) arg: Reg,
    pub(super) after: CleanupAfter,
}

pub(super) enum CleanupAfter {
    Instruction,
    /// Closes what retiring identities left, then runs the instruction the frame stopped before.
    Retirement {
        end: usize,
    },
    Delivery {
        dst: Reg,
        value: Option<Value>,
        ownership: CallOwnership,
    },
}

pub(super) struct Unwind {
    primary: Box<Panic>,
    contexts: Vec<UnwindContext>,
    pub(super) waiting: Option<usize>,
}

impl Unwind {
    /// The count of open scopes its innermost signal is leaving.
    pub(super) fn shield(&self) -> usize {
        self.contexts.last().expect("unwind context").shield
    }

    /// The shield of the cleanup its innermost signal was raised in.
    pub(super) fn outer_shield(&self) -> Option<usize> {
        self.contexts
            .iter()
            .rev()
            .nth(1)
            .map(|context| context.shield)
    }
}

struct UnwindContext {
    observed_failure: Option<ObservedFailure>,
    target_depth: usize,
    resume: UnwindResume,
    cursor: FrameUnwind,
    shield: usize,
}

/// A cleanup failure as coverage reports it; suppressing it on the chain may drop its deadlock
/// entry.
struct ObservedFailure {
    cause: FailureCause,
    message: String,
}

impl ObservedFailure {
    fn of(failure: &Panic) -> Self {
        Self {
            cause: failure.cause.clone(),
            message: failure.message.clone(),
        }
    }
}

#[derive(Clone, Copy)]
enum UnwindResume {
    Escape,
    CleanupOp,
    Cursor,
}

struct FrameUnwind {
    site: Site,
    anchor: Option<crate::coverage::CodeAnchor>,
    vacancies: Vec<Place>,
    drops: Vec<CleanupDrop>,
    next: usize,
    retiring: Option<Reg>,
    leaves: VecDeque<(Close, Value)>,
    observations: VecDeque<Option<u64>>,
    arg: Reg,
}

impl Vm<'_> {
    pub(super) fn unwind_frames(&mut self) {
        while !self.frames.is_empty() {
            let frame = self.pop_frame();
            frame
                .ownership
                .retire(&mut self.task_mut(self.current).depth);
        }
    }

    pub(super) fn begin_unwind(&mut self, panic: Box<Panic>) {
        if self.const_frames > 0 {
            for id in self.frames.iter().filter_map(|frame| frame.cache_const) {
                self.consts.remember_panic(id, &panic);
            }
        }
        self.begin_termination(&panic);
        let site = Site {
            module: panic.unwind_module,
            span: panic.unwind_span,
        };
        let floor = self.dirty_floor();
        let cleanup_owner = self.frames[floor..]
            .iter()
            .rposition(|frame| frame.cleanup.is_some())
            .map(|index| floor + index + 1);
        let mut observed_failure = None;
        let (primary, target_depth, resume) = match cleanup_owner {
            Some(depth) => {
                let owner = &mut self.frames[depth - 1];
                let primary = match owner.deferred.take() {
                    Some(mut primary) => {
                        observed_failure =
                            self.coverage.as_ref().map(|_| ObservedFailure::of(&panic));
                        attach_failure(&mut primary, *panic);
                        primary
                    }
                    None => panic,
                };
                (primary, depth, UnwindResume::CleanupOp)
            }
            None => (panic, floor, UnwindResume::Escape),
        };
        let cursor = self.entry_unwind_cursor(site);
        self.unwind = Some(Unwind {
            primary,
            contexts: vec![UnwindContext {
                observed_failure,
                target_depth,
                resume,
                cursor,
                shield: self.task(self.current).open.len(),
            }],
            waiting: None,
        });
        self.cancel_left_children(None, self.frames.len());
    }

    fn begin_termination(&mut self, failure: &Panic) {
        if failure.cause.termination().is_some() && self.global_exit.is_none() {
            self.request_termination(Box::new(failure.clone()), Some(self.current_key()));
        }
    }

    /// The frame no longer holds the argument owners of its current plan.
    pub(super) fn resume_plan(&mut self, index: usize) {
        let frame = &mut self.frames[index];
        frame.plan = resume_plan(&self.program.cleanups, frame.plan);
        frame.taken.clear();
    }

    pub(super) fn cleanup_observations(
        &mut self,
        anchor: Option<crate::coverage::CodeAnchor>,
        mode: crate::coverage::CleanupMode,
        leaves: &VecDeque<(Close, Value)>,
    ) -> VecDeque<Option<u64>> {
        if self.coverage.is_none() {
            return VecDeque::new();
        }
        leaves
            .iter()
            .map(|(close, _)| {
                if let (Close::Fn(close), Some(collector), Some(anchor)) =
                    (*close, &mut self.coverage, anchor)
                {
                    Some(collector.cleanup_queued(anchor, mode, self.program.fns[close.0 as usize]))
                } else {
                    None
                }
            })
            .collect()
    }

    pub(super) fn drive_unwind(&mut self) -> Trap<Option<Value>> {
        loop {
            let waiting = self.unwind.as_ref().and_then(|unwind| unwind.waiting);
            if let Some(owner_depth) = waiting {
                if self.frames.len() == owner_depth {
                    self.unwind.as_mut().expect("active unwind").waiting = None;
                    continue;
                }
                return self.step_awaited_close(owner_depth);
            }
            let leaf = self.active_cursor_mut().leaves.pop_front();
            if let Some((close, value)) = leaf {
                if self.close_unwound_leaf(close, value) {
                    return Ok(None);
                }
                continue;
            }
            if let Some(scope) = self.unwinding_scope() {
                let cursor = self.active_cursor();
                if cursor
                    .drops
                    .get(cursor.next)
                    .is_none_or(|drop| self.scope(scope).entry.contains(&drop.slot))
                {
                    if !self.retire_unwound_scope(scope) {
                        return Ok(None);
                    }
                    continue;
                }
            }
            if self.unwind_next_drop() || self.unwind_retiring_register() {
                continue;
            }
            let cursor = self.active_cursor_mut();
            let (vacancies, site) = (std::mem::take(&mut cursor.vacancies), cursor.site);
            self.retire_vacancies(vacancies, site);
            if self.close_unwinding_retirements() {
                continue;
            }
            // The last frame waits for its detached scopes once its owners are clean.
            if self.frames.len() == 1 {
                match self.retire_detached_scope(site) {
                    Some(true) => continue,
                    Some(false) => return Ok(None),
                    None => {}
                }
            }
            if let Some(result) = self.pop_unwound_frame() {
                return result;
            }
        }
    }

    pub(super) fn drive_frame_cleanup(&mut self, index: usize) -> Trap<Option<Value>> {
        loop {
            let (leaf, observation, site, arg, rewind) = {
                let cleanup = self.frames[index]
                    .cleanup
                    .as_mut()
                    .expect("active frame cleanup");
                (
                    cleanup.leaves.pop_front(),
                    cleanup.observations.pop_front().flatten(),
                    cleanup.site,
                    cleanup.arg,
                    matches!(&cleanup.after, CleanupAfter::Instruction),
                )
            };
            if let Some((close, value)) = leaf {
                match close {
                    Close::Fn(close) => {
                        if rewind {
                            let pc = self.frames[index]
                                .cleanup
                                .as_ref()
                                .expect("active frame cleanup")
                                .pc;
                            self.frames[index].pc = pc;
                        }
                        let base = self.frames[index].base;
                        self.set_reg(base, arg, value);
                        return self.call_cleanup(
                            index,
                            base,
                            close_call(close, arg),
                            site,
                            observation,
                        );
                    }
                    Close::Builtin(release) => {
                        if let Err(failure) = self.run_release(release, value, site) {
                            let outer = self.unwind.as_ref().map(Unwind::shield);
                            self.cancel_left_children(outer, index);
                            match &mut self.frames[index].deferred {
                                Some(primary) => attach_failure(primary, *failure),
                                deferred => *deferred = Some(failure),
                            }
                        }
                        continue;
                    }
                }
            }
            if self.frames[index].deferred.is_some() && self.queue_undelivered_value(index) {
                continue;
            }
            let cleanup = self.frames[index]
                .cleanup
                .take()
                .expect("active frame cleanup");
            self.observe_cleanup_end(index, &cleanup);
            let value = self.finish_frame_cleanup(index, cleanup.after)?;
            if self.task(self.current).cancelling && !self.cancellation_held() {
                let frame = &mut self.frames[index];
                let body = self.program.body(frame.body);
                let span = body.spans.get(frame.pc).copied().unwrap_or(body.span);
                frame.plan = body.unwind[frame.pc];
                let site = Site {
                    module: body.module,
                    span,
                };
                if self.cancellation_checkpoint(site, None) {
                    return Err(self.cancellation(site));
                }
            }
            self.make_checkpoint_due();
            return Ok(value);
        }
    }

    pub(super) fn begin_frame_cleanup(
        &mut self,
        index: usize,
        base: usize,
        arg: Reg,
        pc: usize,
        cleanup: u32,
        site: Site,
    ) {
        let mut leaves = VecDeque::new();
        let program = self.program;
        for drop in &program.cleanups[cleanup as usize].entries {
            let value = self.take_cleanup_reg(base, drop.slot);
            leaves.extend(owned_plan(
                value,
                &self.program.world,
                &drop.moved,
                drop.holds_resource,
            ));
            leaves.extend(self.retired_leaves());
        }
        let shield_depth = self.task(self.current).open.len();
        let observations = self.cleanup_observations(
            self.frames[index].observed_anchor,
            crate::coverage::CleanupMode::Normal,
            &leaves,
        );
        self.frames[index].cleanup = Some(Cleanup {
            pc,
            leaves,
            observations,
            pending_call: None,
            pending_signal: None,
            shield_depth,
            site,
            arg,
            after: CleanupAfter::Instruction,
        });
        self.resume_plan(index);
    }

    /// Only the program's last frame drains every deferred drop before it goes; `Err` is the step's result.
    pub(super) fn retire_last_frame(
        &mut self,
        index: usize,
        base: usize,
        src: Reg,
        pc: usize,
        mut value: Slot,
        site: Site,
    ) -> Result<Slot, Trap<Option<Value>>> {
        self.release_window(base);
        loop {
            if heap::retirements_pending() {
                self.set_slot(base, src, value);
                self.frames[index].pc = pc;
                if let Some(result) = self.begin_retirement(index, site) {
                    return Err(result);
                }
                self.frames[index].pc = pc + 1;
                value = self.move_reg(base, src);
            }
            if self.current != 0 || !self.dirty.is_empty() || !heap::deferred_pending() {
                return Ok(value);
            }
            drain_deferred(DEFERRED_DROP_BUDGET);
        }
    }

    /// Closes retired leaves in the top frame before its next instruction.
    pub(super) fn begin_retirement(
        &mut self,
        index: usize,
        site: Site,
    ) -> Option<Trap<Option<Value>>> {
        let leaves = self.retired_leaves();
        if leaves.is_empty() {
            return None;
        }
        let frame = &self.frames[index];
        let (base, pc) = (frame.base, frame.pc);
        let end = self.regs.len();
        self.regs.push(Slot::Uninit);
        let observations = self.cleanup_observations(
            self.frames[index].observed_anchor,
            crate::coverage::CleanupMode::Normal,
            &leaves,
        );
        let shield_depth = self.task(self.current).open.len();
        self.frames[index].cleanup = Some(Cleanup {
            pc,
            leaves,
            observations,
            pending_call: None,
            pending_signal: None,
            shield_depth,
            site,
            arg: (end - base) as Reg,
            after: CleanupAfter::Retirement { end },
        });
        Some(self.drive_frame_cleanup(index))
    }

    /// An unstarted frame owns its parameters and its linear captures.
    fn entry_unwind_cursor(&mut self, site: Site) -> FrameUnwind {
        // A close that never started is not closed again: its argument is cleaned by field.
        let Some((base, count, body, closing)) = self.frames.last_mut().and_then(|frame| {
            let closing = matches!(frame.ownership, CallOwnership::Cleanup);
            frame
                .entry_params
                .take()
                .map(|count| (frame.base, count, frame.body, closing))
        }) else {
            return self.unwind_cursor(site);
        };
        let leaves = self.entry_capture_leaves();
        let anchor = self.frames.last().and_then(|frame| {
            frame.observed_call.or_else(|| {
                self.coverage.as_ref().map(|_| crate::coverage::CodeAnchor {
                    body: frame.body.0,
                    pc: None,
                })
            })
        });
        let observations =
            self.cleanup_observations(anchor, crate::coverage::CleanupMode::Unwind, &leaves);
        FrameUnwind {
            site,
            anchor,
            observations,
            vacancies: Vec::new(),
            drops: if closing {
                Vec::new()
            } else {
                parameter_drops(
                    &self.regs[base..base + count],
                    &self.program.body(body).params,
                )
            },
            next: 0,
            retiring: closing.then_some(0),
            leaves,
            arg: 0,
        }
    }

    /// One instruction of a close call the unwind is waiting for.
    fn step_awaited_close(&mut self, owner_depth: usize) -> Trap<Option<Value>> {
        match self.step_instruction() {
            Ok(_) => Ok(None),
            Err(failure) => {
                if self
                    .matrix_refusal()
                    .is_some_and(|refusal| refusal.cleanup_incomplete)
                {
                    return Err(failure);
                }
                self.suppress_unwind(*failure, owner_depth);
                Ok(None)
            }
        }
    }

    fn active_cursor_mut(&mut self) -> &mut FrameUnwind {
        let unwind = self.unwind.as_mut().expect("active unwind");
        &mut unwind.contexts.last_mut().expect("unwind context").cursor
    }

    /// Closes one leaf in the top frame. `false` means no close frame is running: a release ran
    /// in place, or the close failed at once, onto the primary.
    fn close_unwound_leaf(&mut self, close: Close, value: Value) -> bool {
        let cursor = self.active_cursor_mut();
        let observation = cursor.observations.pop_front().flatten();
        let (arg, site) = (cursor.arg, cursor.site);
        let close = match close {
            Close::Fn(close) => close,
            Close::Builtin(release) => {
                if let Err(failure) = self.run_release(release, value, site) {
                    self.suppress_on_primary(*failure);
                }
                return false;
            }
        };
        let owner = self.frames.len();
        let frame = owner - 1;
        let base = self.frames[frame].base;
        self.set_reg(base, arg, value);
        self.unwind.as_mut().expect("active unwind").waiting = Some(owner);
        match self.call_cleanup(frame, base, close_call(close, arg), site, observation) {
            Ok(_) => true,
            Err(failure) => {
                self.unwind.as_mut().expect("active unwind").waiting = None;
                self.suppress_on_primary(*failure);
                false
            }
        }
    }

    /// The innermost scope the unwinding frame opened and has not left.
    fn unwinding_scope(&self) -> Option<usize> {
        let frame = self.frames.len().checked_sub(1)?;
        self.task(self.current)
            .open
            .last()
            .copied()
            .filter(|scope| self.scope(*scope).frame == frame)
    }

    fn active_cursor(&self) -> &FrameUnwind {
        let unwind = self.unwind.as_ref().expect("active unwind");
        &unwind.contexts.last().expect("unwind context").cursor
    }

    /// Waits for every child to retire, then closes the results no join took before the frame's
    /// older owners. `false` means the task parked.
    fn retire_unwound_scope(&mut self, scope: usize) -> bool {
        if self.scope(scope).live > 0 {
            let site = self.scope(scope).site;
            match self.park(Some(WaitReason::Scope(scope)), site) {
                Ok(()) => return false,
                // Every task is blocked, so no child retires.
                Err(failure) => {
                    self.suppress_on_primary(*failure);
                    self.leave_unwound_scope();
                    self.task_mut(self.current).detached.push_back(scope);
                    let results = self.scope_mut(scope).results.finished_results();
                    self.close_unwound_results(results);
                    return true;
                }
            }
        }
        self.leave_unwound_scope();
        self.free_left_scope(scope);
        true
    }

    /// Takes the plan's next owner, with the vacancies it holds. `false` means none is left.
    fn unwind_next_drop(&mut self) -> bool {
        let cursor = self.active_cursor_mut();
        let Some(drop) = cursor.drops.get(cursor.next).cloned() else {
            return false;
        };
        cursor.next += 1;
        let site = cursor.site;
        let mut vacancies = Vec::new();
        cursor.vacancies.retain(|place| {
            if place.root == Root::Local(drop.slot) {
                vacancies.push(*place);
                false
            } else {
                true
            }
        });
        let base = self.frames.last().expect("frame being unwound").base;
        self.retire_vacancies(vacancies, site);
        self.release_shadowed(base, drop.slot);
        let value = self.take_cleanup_reg(base, drop.slot);
        let mut leaves = owned_plan(value, &self.program.world, &drop.moved, drop.holds_resource);
        leaves.extend(self.retired_leaves());
        self.queue_unwind_leaves(leaves, drop.slot);
        true
    }

    /// A failure can come before the last use that fills a shadow, so its binding still holds the
    /// value; it goes in the shadow's place.
    fn release_shadowed(&mut self, base: usize, shadow: Reg) {
        let frame = self.frames.last().expect("frame being unwound");
        let Some(binding) = self.program.body(frame.body).shadowed_by(shadow) else {
            return;
        };
        if frame
            .persistent_slots
            .is_none_or(|count| binding as usize >= count)
        {
            self.regs[base + binding as usize] = Slot::Uninit;
        }
    }

    fn unwind_retiring_register(&mut self) -> bool {
        let Some(reg) = self.active_cursor_mut().retiring.take() else {
            return false;
        };
        let base = self.frames.last().expect("frame being unwound").base;
        let value = self.take_cleanup_reg(base, reg);
        let leaves = argument_plan(value, &self.program.world);
        self.queue_unwind_leaves(leaves, reg);
        true
    }

    fn retire_vacancies(&mut self, vacancies: Vec<Place>, site: Site) {
        for vacancy in vacancies {
            if let Err(failure) = self.retire_vacancy(vacancy, site) {
                self.suppress_on_primary(*failure);
            }
        }
    }

    /// An unwinding frame closes what it retires before it goes.
    fn close_unwinding_retirements(&mut self) -> bool {
        let frame = self.frames.last().expect("frame being unwound");
        if frame.persistent_slots.is_some() {
            return false;
        }
        let base = frame.base;
        self.release_window(base);
        let leaves = self.retired_leaves();
        if leaves.is_empty() {
            return false;
        }
        if self.regs.len() == base {
            self.regs.push(Slot::Uninit);
        }
        self.queue_unwind_leaves(leaves, 0);
        true
    }

    /// Before a task's last frame goes, waits for the next scope a deadlock detached while any task
    /// can run; children that still cannot run pass to the one after it, or else to this task's own
    /// scope. `None` means no detached scope, `Some(false)` that the task parked.
    fn retire_detached_scope(&mut self, site: Site) -> Option<bool> {
        let current = self.current;
        let scope = *self.task(current).detached.front()?;
        if self.scope(scope).live > 0 && !self.nothing_can_run(Some(self.current_key())) {
            if let Err(failure) = self.park(Some(WaitReason::Scope(scope)), site) {
                self.suppress_on_primary(*failure);
                return Some(true);
            }
            return Some(false);
        }
        // The wait a deadlock ended is over, so the next park, a result's close included, waits.
        self.task_mut(current).stalled = false;
        let task = self.task(current);
        let next = task.detached.get(1).copied().or(task.scope);
        if self.scope(scope).live > 0 && next.is_none() {
            let results = self.scope_mut(scope).results.finished_results();
            if !results.is_empty() {
                self.close_unwound_results(results);
                return Some(true);
            }
        }
        self.task_mut(current).detached.pop_front();
        if self.scope(scope).live > 0 {
            let Some(next) = next else {
                self.suppress_undelivered(scope);
                return Some(true);
            };
            self.hand_over_children(scope, next);
        }
        self.free_left_scope(scope);
        Some(true)
    }

    /// Pops a frame with nothing left to close. `Some` is the step's result when the context ended.
    fn pop_unwound_frame(&mut self) -> Option<Trap<Option<Value>>> {
        let unwind = self.unwind.as_ref().expect("active unwind");
        let context = unwind.contexts.last().expect("unwind context");
        let (target_depth, resume) = (context.target_depth, context.resume);
        let frame = self.pop_frame();
        if let Some(collector) = &mut self.coverage {
            let unwind = self.unwind.as_ref().expect("active unwind");
            let context = unwind.contexts.last().expect("unwind context");
            let (cause, message) = context.observed_failure.as_ref().map_or_else(
                || (&unwind.primary.cause, unwind.primary.message.as_str()),
                |observed| (&observed.cause, observed.message.as_str()),
            );
            if let Some(anchor) = frame.observed_call {
                collector.observe_panic(anchor, Phase::Boundary, Some(cause));
            }
            if let Some(id) = frame.cleanup_observation {
                collector.cleanup_failed(id, message.to_string());
            }
        }
        frame
            .ownership
            .retire(&mut self.task_mut(self.current).depth);
        if self.frames.len() > target_depth {
            let cursor = self.entry_unwind_cursor(frame.call_site);
            *self.active_cursor_mut() = cursor;
            self.adopt_frame_cleanup(target_depth);
            return None;
        }
        self.unwind.as_mut().expect("active unwind").contexts.pop();
        match resume {
            UnwindResume::Cursor => None,
            UnwindResume::CleanupOp => {
                let unwind = self.unwind.take().expect("active unwind");
                let mut primary = unwind.primary;
                primary.unwind_module = frame.call_site.module;
                primary.unwind_span = frame.call_site.span;
                self.frames.last_mut().expect("cleanup owner").deferred = Some(primary);
                self.cancel_left_children(None, self.frames.len() - 1);
                Some(Ok(None))
            }
            UnwindResume::Escape => {
                let unwind = self.unwind.take().expect("active unwind");
                Some(Err(unwind.primary))
            }
        }
    }

    fn call_cleanup(
        &mut self,
        frame: usize,
        base: usize,
        call: Invocation,
        site: Site,
        observation: Option<u64>,
    ) -> Trap<Option<Value>> {
        if let (Some(collector), Some(id)) = (&mut self.coverage, observation) {
            collector.cleanup_entered(id);
        }
        let depth = self.frames.len();
        let result = self.call(frame, base, call, site, CallAdmission::Cleanup);
        if self.frames.len() > depth {
            self.frames
                .last_mut()
                .expect("close frame")
                .cleanup_observation = observation;
        } else if let (Some(collector), Some(id)) = (&mut self.coverage, observation) {
            match &result {
                Ok(_) => collector.cleanup_completed(id),
                Err(failure) => collector.cleanup_failed(id, failure.message.clone()),
            }
        }
        result
    }

    /// A failed delivery closes the value it was to deliver. `false` means there is nothing to
    /// close.
    fn queue_undelivered_value(&mut self, index: usize) -> bool {
        let pending = match &mut self.frames[index]
            .cleanup
            .as_mut()
            .expect("active frame cleanup")
            .after
        {
            CleanupAfter::Delivery { value, .. } => value.take(),
            CleanupAfter::Instruction | CleanupAfter::Retirement { .. } => None,
        };
        let Some(value) = pending else {
            return false;
        };
        let leaves = cleanup_values(vec![value], &self.program.world);
        if leaves.is_empty() {
            return false;
        }
        let observations = self.cleanup_observations(
            self.frames[index].observed_anchor,
            crate::coverage::CleanupMode::Delivery,
            &leaves,
        );
        let cleanup = self.frames[index]
            .cleanup
            .as_mut()
            .expect("active frame cleanup");
        cleanup.observations = observations;
        cleanup.leaves = leaves;
        true
    }

    fn observe_cleanup_end(&mut self, index: usize, cleanup: &Cleanup) {
        let Some(collector) = &mut self.coverage else {
            return;
        };
        let failed = self.frames[index].deferred.is_some();
        if let Some(anchor) = cleanup.pending_call {
            collector.observe_panic(
                anchor,
                Phase::Boundary,
                self.frames[index]
                    .deferred
                    .as_ref()
                    .map(|failure| &failure.cause),
            );
        }
        if !failed && let Some(anchor) = cleanup.pending_signal {
            collector.observe(
                anchor,
                wizir::code::FailureSiteKind::TryPropagation,
                Phase::Signal,
                Outcome::Failed,
            );
        }
    }

    fn finish_frame_cleanup(&mut self, index: usize, after: CleanupAfter) -> Trap<Option<Value>> {
        if let Some(panic) = self.frames[index].deferred.take() {
            match after {
                CleanupAfter::Delivery { ownership, .. } => {
                    ownership.retire(&mut self.task_mut(self.current).depth);
                }
                CleanupAfter::Retirement { end } => self.regs.truncate(end),
                CleanupAfter::Instruction => {}
            }
            return Err(panic);
        }
        match after {
            CleanupAfter::Instruction => Ok(None),
            CleanupAfter::Retirement { end } => {
                self.regs.truncate(end);
                Ok(None)
            }
            CleanupAfter::Delivery {
                dst,
                value: Some(value),
                ownership,
            } => {
                let base = self.frames[index].base;
                self.set_reg(base, dst, value);
                ownership.retire(&mut self.task_mut(self.current).depth);
                Ok(None)
            }
            CleanupAfter::Delivery { value: None, .. } => {
                unreachable!("a failed delivery cleanup retains its panic")
            }
        }
    }

    fn release_window(&mut self, base: usize) {
        for slot in &mut self.regs[base..] {
            *slot = Slot::Uninit;
        }
    }

    /// What identities retired since the last step still owned, as close calls in handover order.
    fn retired_leaves(&mut self) -> VecDeque<(Close, Value)> {
        wizexec::interp::value::retired_leaves(&self.program.world)
    }

    /// The frame's current plan: the argument owners it has taken, newest first, then the plan's
    /// entries.
    fn unwind_cursor(&mut self, site: Site) -> FrameUnwind {
        let frame = self.frames.last_mut().expect("frame being unwound");
        let drops = std::mem::take(&mut frame.taken)
            .into_iter()
            .rev()
            .chain(
                self.program.cleanups[frame.plan as usize]
                    .entries
                    .iter()
                    .cloned(),
            )
            .collect();
        FrameUnwind {
            site,
            anchor: frame.observed_anchor.or(frame.observed_call).or_else(|| {
                self.coverage.as_ref().map(|_| crate::coverage::CodeAnchor {
                    body: frame.body.0,
                    pc: None,
                })
            }),
            observations: VecDeque::new(),
            vacancies: self.program.cleanups[frame.plan as usize].vacancies.clone(),
            drops,
            next: 0,
            retiring: self.program.cleanups[frame.plan as usize].retiring,
            leaves: VecDeque::new(),
            arg: 0,
        }
    }

    fn entry_capture_leaves(&mut self) -> VecDeque<(Close, Value)> {
        let frame = self.frames.last_mut().expect("an unstarted frame");
        let declared = &self.program.body(frame.body).captures;
        let mut leaves = VecDeque::new();
        for (capture, declaration) in frame.captures.iter_mut().zip(declared).rev() {
            if declaration.ownership.is_linear() {
                leaves.extend(owned_plan(
                    capture.take(),
                    &self.program.world,
                    &[],
                    declaration.ownership == OwnershipClass::Resource,
                ));
            }
        }
        leaves
    }

    /// A failure a task takes where it resumes: it fails the close an unwind waits for, or begins an unwind.
    pub(super) fn fail_resumed(&mut self, failure: Box<Panic>) {
        match self.unwind.as_ref().and_then(|unwind| unwind.waiting) {
            Some(owner_depth) => self.suppress_unwind(*failure, owner_depth),
            None => self.begin_unwind(failure),
        }
    }

    fn suppress_unwind(&mut self, failure: Panic, target_depth: usize) {
        self.begin_termination(&failure);
        let site = Site {
            module: failure.unwind_module,
            span: failure.unwind_span,
        };
        let observed_failure = self
            .coverage
            .as_ref()
            .map(|_| ObservedFailure::of(&failure));
        self.suppress_above(failure, target_depth);
        let cursor = self.entry_unwind_cursor(site);
        let shield = self.task(self.current).open.len();
        let unwind = self.unwind.as_mut().expect("active unwind");
        unwind.contexts.push(UnwindContext {
            observed_failure,
            target_depth,
            resume: UnwindResume::Cursor,
            cursor,
            shield,
        });
        unwind.waiting = None;
        let outer = unwind.outer_shield();
        self.cancel_left_children(outer, self.frames.len());
        self.adopt_frame_cleanup(target_depth);
    }

    fn suppress_on_primary(&mut self, failure: Panic) {
        attach_failure(
            &mut self.unwind.as_mut().expect("active unwind").primary,
            failure,
        );
    }

    /// Closes the results an unwound scope left before the frame's next owner.
    fn close_unwound_results(&mut self, results: Vec<Value>) {
        retire_results(results);
        let leaves = self.retired_leaves();
        if !leaves.is_empty() {
            let base = self.frames.last().expect("frame being unwound").base;
            let arg = (self.regs.len() - base) as Reg;
            self.regs.push(Slot::Uninit);
            self.queue_unwind_leaves(leaves, arg);
        }
    }

    /// Takes the innermost open scope off the unwinding task.
    fn leave_unwound_scope(&mut self) {
        let open = &mut self.task_mut(self.current).open;
        open.pop();
        let shield = open.len();
        self.unwind
            .as_mut()
            .and_then(|unwind| unwind.contexts.last_mut())
            .expect("unwind context")
            .shield = shield;
    }

    fn suppress_undelivered(&mut self, scope: usize) {
        if let Some(failure) = self.scope_mut(scope).failure.take() {
            self.suppress_on_primary(*failure);
        }
    }

    /// Frees a left scope: its undelivered failure joins the primary, and the results no join took
    /// close before the frame's next owner.
    fn free_left_scope(&mut self, scope: usize) {
        self.suppress_undelivered(scope);
        let results = self.scope_mut(scope).results.exit_results();
        self.free_scope(scope);
        self.close_unwound_results(results);
    }

    /// Queues the closes of `leaves`, with `arg` as the register their value passes through.
    fn queue_unwind_leaves(&mut self, leaves: VecDeque<(Close, Value)>, arg: Reg) {
        let anchor = self.active_cursor().anchor;
        let observations =
            self.cleanup_observations(anchor, crate::coverage::CleanupMode::Unwind, &leaves);
        let cursor = self.active_cursor_mut();
        cursor.observations = observations;
        cursor.leaves = leaves;
        cursor.arg = arg;
    }

    fn hand_over_children(&mut self, from: usize, to: usize) {
        for child in self.scope(from).living_children() {
            let target = self.scope_mut(to);
            let slot = target.children.len();
            target.children.push(Some(child));
            target.live += 1;
            let task = self.task_by_key_mut(child).expect("a living child");
            task.scope = Some(to);
            task.child_slot = slot;
        }
        let source = self.scope_mut(from);
        source.children.clear();
        source.live = 0;
        for result in source.results.take() {
            self.scope_mut(to).results.keep_result(result);
        }
    }

    /// What the top frame's interrupted cleanup still owes, moved ahead of what the active cursor
    /// holds for that frame.
    fn adopt_frame_cleanup(&mut self, target_depth: usize) {
        let frame = self.frames.last_mut().expect("frame being unwound");
        let Some(cleanup) = frame.cleanup.take() else {
            return;
        };
        let deferred = frame.deferred.take();
        let outer = self.unwind.as_ref().and_then(Unwind::outer_shield);
        self.cancel_left_children(outer, self.frames.len());
        if let (Some(collector), Some(anchor)) = (&mut self.coverage, cleanup.pending_call) {
            let unwind = self.unwind.as_ref().expect("active unwind");
            let context = unwind.contexts.last().expect("unwind context");
            let cause = deferred.as_ref().map_or_else(
                || {
                    context
                        .observed_failure
                        .as_ref()
                        .map_or(&unwind.primary.cause, |observed| &observed.cause)
                },
                |failure| &failure.cause,
            );
            collector.observe_panic(anchor, Phase::Boundary, Some(cause));
        }
        if let Some(failure) = deferred {
            self.suppress_above(*failure, target_depth);
        }
        let mut leaves = cleanup.leaves;
        let mut observations = cleanup.observations;
        if let CleanupAfter::Delivery {
            value, ownership, ..
        } = cleanup.after
        {
            ownership.retire(&mut self.task_mut(self.current).depth);
            let undelivered = cleanup_values(value.into_iter().collect(), &self.program.world);
            observations.extend(self.cleanup_observations(
                self.active_cursor().anchor,
                crate::coverage::CleanupMode::Delivery,
                &undelivered,
            ));
            leaves.extend(undelivered);
        }
        let cursor = self.active_cursor_mut();
        leaves.append(&mut cursor.leaves);
        observations.append(&mut cursor.observations);
        cursor.leaves = leaves;
        cursor.observations = observations;
        cursor.arg = cleanup.arg;
    }

    /// A frame still holding a failure above `target_depth` reports this one under it.
    fn suppress_above(&mut self, failure: Panic, target_depth: usize) {
        let holder = self.frames[target_depth..]
            .iter_mut()
            .rev()
            .find_map(|frame| frame.deferred.as_deref_mut());
        match holder {
            Some(holder) => attach_failure(holder, failure),
            None => self.suppress_on_primary(failure),
        }
    }
}

/// Suppresses `failure` on `primary`; a failure chain reports the deadlock once.
pub(super) fn attach_failure(primary: &mut Panic, failure: Panic) {
    primary.suppress(failure);
}

fn close_call(close: FnId, arg: Reg) -> Invocation {
    Invocation {
        dst: arg,
        callee: Callee::Fn(close),
        start: arg,
        count: 1,
        writebacks: 0,
    }
}
