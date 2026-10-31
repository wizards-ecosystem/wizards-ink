use std::collections::VecDeque;

use crate::check::types::FnId;
use crate::interp::value::{Value, argument_plan, cleanup_plan, cleanup_values};
use crate::interp::{CallAdmission, Panic, heap};
use crate::vm::code::{Callee, CleanupDrop, OwnershipClass, Reg, Root, resume_plan};

use super::tasks::retire_results;
use super::{
    Cleanup, CleanupAfter, FrameUnwind, Invocation, ObservedFailure, Site, Slot, Trap, Unwind,
    UnwindContext, UnwindResume, Vm, WaitReason, parameter_drops,
};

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
        #[cfg(not(target_family = "wasm"))]
        self.export_resident_native();
        if panic.cause.termination().is_some() && !self.terminating {
            self.terminating = true;
            self.termination_owner = Some(self.current);
            self.cancel_machine(self.current);
        }
        self.cancel_open_children(self.current);
        let site = Site {
            module: panic.unwind_module,
            span: panic.unwind_span,
        };
        let cleanup_owner = self
            .frames
            .iter()
            .rposition(|frame| frame.cleanup.is_some())
            .map(|index| index + 1);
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
            None => (panic, 0, UnwindResume::Escape),
        };
        let cursor = self.entry_unwind_cursor(site);
        self.unwind = Some(Unwind {
            primary,
            contexts: vec![UnwindContext {
                observed_failure,
                target_depth,
                resume,
                cursor,
            }],
            waiting: None,
            shield_depth: self.task(self.current).open.len(),
        });
    }

    /// The unwinding frame's current plan: the argument owners it has taken,
    /// newest first, then the plan's entries.
    fn unwind_cursor(&mut self, site: Site) -> FrameUnwind {
        let frame = self.frames.last_mut().expect("frame being unwound");
        let drops = std::mem::take(&mut frame.taken)
            .into_iter()
            .rev()
            .map(|slot| CleanupDrop {
                slot,
                moved: Vec::new(),
            })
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
                self.coverage
                    .as_ref()
                    .map(|_| crate::vm::coverage::CodeAnchor {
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

    /// The frame no longer holds the argument owners of its current plan.
    pub(super) fn resume_plan(&mut self, index: usize) {
        let frame = &mut self.frames[index];
        frame.plan = resume_plan(&self.program.cleanups, frame.plan);
        frame.taken.clear();
    }

    /// An unstarted frame owns its parameters and its linear captures.
    fn entry_unwind_cursor(&mut self, site: Site) -> FrameUnwind {
        match self
            .frames
            .last_mut()
            .and_then(|frame| frame.entry_params.take().map(|count| (frame.base, count)))
        {
            Some((base, count)) => {
                let leaves = self.entry_capture_leaves();
                let anchor = self.frames.last().and_then(|frame| {
                    frame.observed_call.or_else(|| {
                        self.coverage
                            .as_ref()
                            .map(|_| crate::vm::coverage::CodeAnchor {
                                body: frame.body.0,
                                pc: None,
                            })
                    })
                });
                let observations = self.cleanup_observations(
                    anchor,
                    crate::vm::coverage::CleanupMode::Unwind,
                    &leaves,
                );
                FrameUnwind {
                    site,
                    anchor,
                    observations,
                    vacancies: Vec::new(),
                    drops: parameter_drops(&self.regs[base..base + count]),
                    next: 0,
                    retiring: None,
                    leaves,
                    arg: 0,
                }
            }
            None => self.unwind_cursor(site),
        }
    }

    fn entry_capture_leaves(&mut self) -> VecDeque<(FnId, Value)> {
        let frame = self.frames.last_mut().expect("an unstarted frame");
        let declared = &self.program.body(frame.body).captures;
        let mut leaves = VecDeque::new();
        for (capture, declaration) in frame.captures.iter_mut().zip(declared).rev() {
            if declaration.ownership == OwnershipClass::Linear {
                leaves.extend(cleanup_plan(capture.take(), &self.checked.world, &[]));
            }
        }
        leaves
    }

    fn suppress_unwind(&mut self, failure: Panic, target_depth: usize) {
        let site = Site {
            module: failure.unwind_module,
            span: failure.unwind_span,
        };
        let observed_failure = self
            .coverage
            .as_ref()
            .map(|_| ObservedFailure::of(&failure));
        let unwind = self.unwind.as_mut().expect("active unwind");
        attach_failure(&mut unwind.primary, failure);
        let cursor = self.entry_unwind_cursor(site);
        let unwind = self.unwind.as_mut().expect("active unwind");
        unwind.contexts.push(UnwindContext {
            observed_failure,
            target_depth,
            resume: UnwindResume::Cursor,
            cursor,
        });
        unwind.waiting = None;
    }

    pub(super) fn cleanup_observations(
        &mut self,
        anchor: Option<crate::vm::coverage::CodeAnchor>,
        mode: crate::vm::coverage::CleanupMode,
        leaves: &VecDeque<(FnId, Value)>,
    ) -> VecDeque<Option<u64>> {
        if self.coverage.is_none() {
            return VecDeque::new();
        }
        leaves
            .iter()
            .map(|(close, _)| {
                if let (Some(collector), Some(anchor)) = (&mut self.coverage, anchor) {
                    Some(collector.cleanup_queued(anchor, mode, self.program.fns[close.0 as usize]))
                } else {
                    None
                }
            })
            .collect()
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

    pub(super) fn drive_unwind(&mut self) -> Trap<Option<Value>> {
        loop {
            let waiting = self.unwind.as_ref().and_then(|unwind| unwind.waiting);
            if let Some(owner_depth) = waiting {
                if self.frames.len() == owner_depth {
                    self.unwind.as_mut().expect("active unwind").waiting = None;
                    continue;
                }
                return match self.step_instruction() {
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
                };
            }

            let leaf = self
                .unwind
                .as_mut()
                .expect("active unwind")
                .contexts
                .last_mut()
                .expect("unwind context")
                .cursor
                .leaves
                .pop_front();
            if let Some((close, value)) = leaf {
                let observation = self
                    .unwind
                    .as_mut()
                    .expect("unwind")
                    .contexts
                    .last_mut()
                    .expect("cursor")
                    .cursor
                    .observations
                    .pop_front()
                    .flatten();
                let context = self
                    .unwind
                    .as_ref()
                    .expect("active unwind")
                    .contexts
                    .last()
                    .expect("unwind context");
                let arg = context.cursor.arg;
                let site = context.cursor.site;
                let owner = self.frames.len();
                let frame = owner - 1;
                let base = self.frames[frame].base;
                self.set_reg(base, arg, value);
                self.unwind.as_mut().expect("active unwind").waiting = Some(owner);
                match self.call_cleanup(
                    frame,
                    base,
                    Invocation {
                        dst: arg,
                        callee: Callee::Fn(close),
                        start: arg,
                        count: 1,
                        writebacks: 0,
                        copy: false,
                    },
                    site,
                    observation,
                ) {
                    Ok(_) => return Ok(None),
                    Err(failure) => {
                        self.unwind.as_mut().expect("active unwind").waiting = None;
                        attach_failure(
                            &mut self.unwind.as_mut().expect("active unwind").primary,
                            *failure,
                        );
                        continue;
                    }
                }
            }

            if let Some(scope) = self.unwinding_scope() {
                let cursor = &self
                    .unwind
                    .as_ref()
                    .expect("active unwind")
                    .contexts
                    .last()
                    .expect("unwind context")
                    .cursor;
                let site = cursor.site;
                if cursor
                    .drops
                    .get(cursor.next)
                    .is_none_or(|drop| self.scope(scope).entry.contains(&drop.slot))
                {
                    if !self.retire_unwound_scope(scope, site) {
                        return Ok(None);
                    }
                    continue;
                }
            }

            let drop = {
                let cursor = &mut self
                    .unwind
                    .as_mut()
                    .expect("active unwind")
                    .contexts
                    .last_mut()
                    .expect("unwind context")
                    .cursor;
                let drop = cursor.drops.get(cursor.next).cloned();
                if let Some(drop) = &drop {
                    cursor.next += 1;
                    cursor.arg = drop.slot;
                }
                drop
            };
            if let Some(drop) = drop {
                let base = self.frames.last().expect("frame being unwound").base;
                let (vacancies, site) = {
                    let cursor = &mut self
                        .unwind
                        .as_mut()
                        .expect("active unwind")
                        .contexts
                        .last_mut()
                        .expect("unwind context")
                        .cursor;
                    let mut selected = Vec::new();
                    cursor.vacancies.retain(|place| {
                        if place.root == Root::Local(drop.slot) {
                            selected.push(*place);
                            false
                        } else {
                            true
                        }
                    });
                    (selected, cursor.site)
                };
                for vacancy in vacancies {
                    if let Err(failure) = self.retire_vacancy(vacancy, site) {
                        attach_failure(
                            &mut self.unwind.as_mut().expect("active unwind").primary,
                            *failure,
                        );
                    }
                }
                let value = self.take_cleanup_reg(base, drop.slot);
                let leaves = cleanup_plan(value, &self.checked.world, &drop.moved);
                let anchor = self
                    .unwind
                    .as_ref()
                    .expect("unwind")
                    .contexts
                    .last()
                    .expect("cursor")
                    .cursor
                    .anchor;
                let observations = self.cleanup_observations(
                    anchor,
                    crate::vm::coverage::CleanupMode::Unwind,
                    &leaves,
                );
                self.unwind
                    .as_mut()
                    .expect("unwind")
                    .contexts
                    .last_mut()
                    .expect("cursor")
                    .cursor
                    .observations = observations;
                self.unwind
                    .as_mut()
                    .expect("active unwind")
                    .contexts
                    .last_mut()
                    .expect("unwind context")
                    .cursor
                    .leaves = leaves;
                continue;
            }

            let retiring = self
                .unwind
                .as_mut()
                .expect("active unwind")
                .contexts
                .last_mut()
                .expect("unwind context")
                .cursor
                .retiring
                .take();
            if let Some(reg) = retiring {
                let base = self.frames.last().expect("frame being unwound").base;
                let value = self.take_cleanup_reg(base, reg);
                let leaves = argument_plan(value, &self.checked.world);
                let anchor = self
                    .unwind
                    .as_ref()
                    .expect("unwind")
                    .contexts
                    .last()
                    .expect("cursor")
                    .cursor
                    .anchor;
                let observations = self.cleanup_observations(
                    anchor,
                    crate::vm::coverage::CleanupMode::Unwind,
                    &leaves,
                );
                let cursor = &mut self
                    .unwind
                    .as_mut()
                    .expect("active unwind")
                    .contexts
                    .last_mut()
                    .expect("unwind context")
                    .cursor;
                cursor.observations = observations;
                cursor.leaves = leaves;
                cursor.arg = reg;
                continue;
            }

            let (vacancies, site) = {
                let cursor = &mut self
                    .unwind
                    .as_mut()
                    .expect("active unwind")
                    .contexts
                    .last_mut()
                    .expect("unwind context")
                    .cursor;
                (std::mem::take(&mut cursor.vacancies), cursor.site)
            };
            for vacancy in vacancies {
                if let Err(failure) = self.retire_vacancy(vacancy, site) {
                    attach_failure(
                        &mut self.unwind.as_mut().expect("active unwind").primary,
                        *failure,
                    );
                }
            }
            let base = self.frames.last().expect("frame being unwound").base;
            if self
                .frames
                .last()
                .is_some_and(|frame| frame.persistent_slots.is_none())
            {
                // An unwinding frame closes what it retires before it goes.
                self.release_window(base);
                let leaves = self.retired_leaves();
                if !leaves.is_empty() {
                    if self.regs.len() == base {
                        self.regs.push(Slot::Uninit);
                    }
                    let anchor = self
                        .unwind
                        .as_ref()
                        .expect("unwind")
                        .contexts
                        .last()
                        .expect("cursor")
                        .cursor
                        .anchor;
                    let observations = self.cleanup_observations(
                        anchor,
                        crate::vm::coverage::CleanupMode::Unwind,
                        &leaves,
                    );
                    let cursor = &mut self
                        .unwind
                        .as_mut()
                        .expect("active unwind")
                        .contexts
                        .last_mut()
                        .expect("unwind context")
                        .cursor;
                    cursor.observations = observations;
                    cursor.leaves = leaves;
                    cursor.arg = 0;
                    continue;
                }
            }
            // The last frame waits for its detached scopes once its owners are clean.
            if self.frames.len() == 1 {
                match self.retire_detached_scope(site) {
                    Some(true) => continue,
                    Some(false) => return Ok(None),
                    None => {}
                }
            }
            let (target_depth, resume) = {
                let context = self
                    .unwind
                    .as_ref()
                    .expect("active unwind")
                    .contexts
                    .last()
                    .expect("unwind context");
                (context.target_depth, context.resume)
            };
            let frame = self.pop_frame();
            if let Some(collector) = &mut self.coverage {
                let unwind = self.unwind.as_ref().expect("unwind");
                let context = unwind.contexts.last().expect("unwind context");
                let (cause, message) = context.observed_failure.as_ref().map_or_else(
                    || (&unwind.primary.cause, unwind.primary.message.as_str()),
                    |observed| (&observed.cause, observed.message.as_str()),
                );
                if let Some(anchor) = frame.observed_call {
                    collector.observe_panic(anchor, "boundary", Some(cause));
                }
                if let Some(id) = frame.cleanup_observation {
                    collector.cleanup_failed(id, message.to_string());
                }
            }
            frame
                .ownership
                .retire(&mut self.task_mut(self.current).depth);
            if self.frames.len() > target_depth {
                let cursor = self.unwind_cursor(frame.call_site);
                self.unwind
                    .as_mut()
                    .expect("active unwind")
                    .contexts
                    .last_mut()
                    .expect("unwind context")
                    .cursor = cursor;
                continue;
            }
            self.unwind.as_mut().expect("active unwind").contexts.pop();
            match resume {
                UnwindResume::Cursor => continue,
                UnwindResume::CleanupOp => {
                    let unwind = self.unwind.take().expect("active unwind");
                    let mut primary = unwind.primary;
                    primary.unwind_module = frame.call_site.module;
                    primary.unwind_span = frame.call_site.span;
                    self.frames.last_mut().expect("cleanup owner").deferred = Some(primary);
                    return Ok(None);
                }
                UnwindResume::Escape => {
                    let unwind = self.unwind.take().expect("active unwind");
                    return Err(unwind.primary);
                }
            }
        }
    }

    /// The innermost scope the unwinding frame opened and has not left.
    fn unwinding_scope(&self) -> Option<usize> {
        let frame = self.frames.len().checked_sub(1)?;
        self.task(self.current)
            .open
            .iter()
            .rev()
            .copied()
            .find(|scope| self.scope(*scope).frame == Some(frame))
    }

    /// Leaves a scope its frame is unwinding out of: waits for every child to
    /// retire, then closes the results no join took before the frame's older
    /// owners. `false` means the thread parked.
    fn retire_unwound_scope(&mut self, scope: usize, site: Site) -> bool {
        if self.scope(scope).live > 0 {
            let parked = if self.nothing_can_run(Some(self.current_key())) {
                Err(self.deadlock(site))
            } else {
                self.park(Some(WaitReason::Scope(scope)), site)
            };
            match parked {
                Ok(()) => return false,
                // Every task is blocked, so no child retires.
                Err(failure) => {
                    attach_failure(
                        &mut self.unwind.as_mut().expect("active unwind").primary,
                        *failure,
                    );
                    self.scope_mut(scope).frame = None;
                    let results = self.scope_mut(scope).finished_results();
                    self.close_unwound_results(results);
                    return true;
                }
            }
        }
        let current = self.current;
        let at = self
            .task(current)
            .open
            .iter()
            .rposition(|open| *open == scope)
            .expect("an unwound scope is open");
        self.leave_unwound_scope(at);
        self.free_left_scope(scope);
        true
    }

    /// Before a task's last frame goes, waits again for a scope a deadlock
    /// detached while any task can run. Children that still cannot run pass
    /// to the scope whose child this task is, so its owner waits for them and
    /// takes their failures; the root leaves them with their scope. `None`
    /// means there is no detached scope, `Some(false)` that the thread parked.
    fn retire_detached_scope(&mut self, site: Site) -> Option<bool> {
        let current = self.current;
        let at = self
            .task(current)
            .open
            .iter()
            .rposition(|scope| self.scope(*scope).frame.is_none())?;
        let scope = self.task(current).open[at];
        if self.scope(scope).live > 0 && !self.nothing_can_run(Some(self.current_key())) {
            if let Err(failure) = self.park(Some(WaitReason::Scope(scope)), site) {
                attach_failure(
                    &mut self.unwind.as_mut().expect("active unwind").primary,
                    *failure,
                );
                return Some(true);
            }
            return Some(false);
        }
        if self.scope(scope).live > 0 && self.task(current).scope.is_none() {
            let results = self.scope_mut(scope).finished_results();
            if !results.is_empty() {
                self.close_unwound_results(results);
                return Some(true);
            }
        }
        self.leave_unwound_scope(at);
        if self.scope(scope).live > 0 {
            let Some(parent) = self.task(current).scope else {
                return Some(true);
            };
            self.hand_over_children(scope, parent);
        }
        self.free_left_scope(scope);
        Some(true)
    }

    /// Moves the living children of scope `from`, with every result it keeps,
    /// to scope `to`.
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
        for result in std::mem::take(&mut source.results) {
            self.scope_mut(to).keep_result(result);
        }
    }

    /// Frees a scope its task has left, closing the results no join took
    /// before the frame's next owner.
    fn free_left_scope(&mut self, scope: usize) {
        let results = self.scope_mut(scope).exit_results();
        self.free_scope(scope);
        self.close_unwound_results(results);
    }

    /// Takes the open scope at `at` off the unwinding task, suppressing the
    /// failure it stored on the primary.
    fn leave_unwound_scope(&mut self, at: usize) {
        let current = self.current;
        let scope = self.task_mut(current).open.remove(at);
        let failure = self.scope_mut(scope).failure.take();
        let unwind = self.unwind.as_mut().expect("active unwind");
        // The shield counts the scopes open when the unwind began.
        if at < unwind.shield_depth {
            unwind.shield_depth -= 1;
        }
        if let Some(failure) = failure {
            attach_failure(&mut unwind.primary, *failure);
        }
    }

    /// Closes the results an unwound scope left before the frame's next owner.
    fn close_unwound_results(&mut self, results: Vec<Value>) {
        retire_results(results);
        let leaves = self.retired_leaves();
        if !leaves.is_empty() {
            let base = self.frames.last().expect("frame being unwound").base;
            let arg = (self.regs.len() - base) as u32;
            self.regs.push(Slot::Uninit);
            let anchor = self
                .unwind
                .as_ref()
                .expect("unwind")
                .contexts
                .last()
                .expect("cursor")
                .cursor
                .anchor;
            let observations = self.cleanup_observations(
                anchor,
                crate::vm::coverage::CleanupMode::Unwind,
                &leaves,
            );
            let cursor = &mut self
                .unwind
                .as_mut()
                .expect("active unwind")
                .contexts
                .last_mut()
                .expect("unwind context")
                .cursor;
            cursor.observations = observations;
            cursor.leaves = leaves;
            cursor.arg = arg;
        }
    }

    pub(super) fn drive_frame_cleanup(&mut self, index: usize) -> Trap<Option<Value>> {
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
                Invocation {
                    dst: arg,
                    callee: Callee::Fn(close),
                    start: arg,
                    count: 1,
                    writebacks: 0,
                    copy: false,
                },
                site,
                observation,
            );
        }
        if self.frames[index].deferred.is_some() {
            let pending = match &mut self.frames[index]
                .cleanup
                .as_mut()
                .expect("active frame cleanup")
                .after
            {
                CleanupAfter::Delivery { value, .. } => value.take(),
                CleanupAfter::Instruction | CleanupAfter::Retirement { .. } => None,
            };
            if let Some(value) = pending {
                let leaves = cleanup_values(vec![value], &self.checked.world);
                if !leaves.is_empty() {
                    let observations = self.cleanup_observations(
                        self.frames[index].observed_anchor,
                        crate::vm::coverage::CleanupMode::Delivery,
                        &leaves,
                    );
                    self.frames[index]
                        .cleanup
                        .as_mut()
                        .expect("cleanup")
                        .observations = observations;
                    self.frames[index]
                        .cleanup
                        .as_mut()
                        .expect("active frame cleanup")
                        .leaves = leaves;
                    return self.drive_frame_cleanup(index);
                }
            }
        }
        let cleanup = self.frames[index]
            .cleanup
            .take()
            .expect("active frame cleanup");
        if let Some(collector) = &mut self.coverage {
            let failed = self.frames[index].deferred.is_some();
            if let Some(anchor) = cleanup.pending_call {
                collector.observe_panic(
                    anchor,
                    "boundary",
                    self.frames[index]
                        .deferred
                        .as_ref()
                        .map(|failure| &failure.cause),
                );
            }
            if !failed && let Some(anchor) = cleanup.pending_signal {
                collector.observe(
                    anchor,
                    crate::vm::code::FailureSiteKind::TryPropagation,
                    "signal",
                    "failed",
                );
            }
        }
        if let Some(panic) = self.frames[index].deferred.take() {
            match cleanup.after {
                CleanupAfter::Delivery { ownership, .. } => {
                    ownership.retire(&mut self.task_mut(self.current).depth)
                }
                CleanupAfter::Retirement { end } => self.regs.truncate(end),
                CleanupAfter::Instruction => {}
            }
            return Err(panic);
        }
        match cleanup.after {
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

    pub(super) fn release_window(&mut self, base: usize) {
        for slot in &mut self.regs[base..] {
            *slot = Slot::Uninit;
        }
    }

    /// What identities that retired since the last step still owned, as
    /// close calls in the order they were handed over: a scope's results in
    /// spawn order, a channel's buffer oldest first.
    fn retired_leaves(&mut self) -> VecDeque<(FnId, Value)> {
        let mut leaves = VecDeque::new();
        while heap::retirements_pending() {
            for value in heap::take_retired() {
                leaves.extend(cleanup_plan(value, &self.checked.world, &[]));
            }
        }
        leaves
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
            crate::vm::coverage::CleanupMode::Normal,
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
}

fn carries_deadlock(failure: &Panic) -> bool {
    failure.cause.is_deadlock() || failure.suppressed.iter().any(carries_deadlock)
}

/// Suppresses `failure` on `primary`; a failure chain reports the deadlock once.
pub(super) fn attach_failure(primary: &mut Panic, mut failure: Panic) {
    if carries_deadlock(primary) {
        drop_deadlock(&mut failure);
        if failure.cause.is_deadlock() {
            primary.suppressed.append(&mut failure.suppressed);
            return;
        }
    }
    primary.suppressed.push(failure);
}

fn drop_deadlock(failure: &mut Panic) {
    for mut cause in std::mem::take(&mut failure.suppressed) {
        drop_deadlock(&mut cause);
        if cause.cause.is_deadlock() {
            failure.suppressed.append(&mut cause.suppressed);
        } else {
            failure.suppressed.push(cause);
        }
    }
}
