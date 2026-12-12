use crate::coverage::{Outcome, Phase};
use wizexec::execution::{CallAdmission, FailureCause};
use wizexec::interp::Panic;
use wizexec::interp::heap;
use wizexec::interp::value::{TaskKey, Value, drain_deferred};
use wizexec::runtime::RuntimeDriver;
use wizexec::runtime::host::{HostSignal, signals};
use wizexec::runtime::observations::CrossingSite;
use wizir::builtin::Builtin;
use wizir::code::{BodyId, Callee, Op};

use super::tasks::{Saved, Scope, Task, TaskExit, TaskResume, TaskState, WaitReason, WaitToken};
use super::{DEFERRED_DROP_BUDGET, FUEL, Frame, Ret, Site, Trap, Vm};

const CALLBACK_PARKED: &str = "callback-suspends: a callable entered from a foreign call tried to park, and a foreign call enters Wizzy without a scheduler turn";

impl Vm<'_> {
    pub(super) fn run_root(&mut self, body: BodyId, args: Vec<Value>) -> Trap<Value> {
        let info = self.program.body(body);
        let (module, span) = (info.module, info.span);
        assert_eq!(
            args.len(),
            info.params.len(),
            "the root frame takes exactly the parameters its body declares"
        );
        let entry = self.push_frame(
            body,
            args,
            Vec::new(),
            Ret {
                dst: 0,
                caller_base: usize::MAX,
                writebacks: 0,
                named: false,
                cache_const: None,
            },
            Site { module, span },
            CallAdmission::Guest,
        );
        if let Err(failure) = entry {
            self.begin_unwind(failure);
        }
        self.run_scheduled(Site { module, span })
    }

    pub(super) fn run_scheduled(&mut self, root_site: Site) -> Trap<Value> {
        loop {
            if let Some(panic) = self.root_failure.take() {
                return Err(panic);
            }
            let step = self.step();
            if self
                .matrix_refusal()
                .is_some_and(|refusal| refusal.cleanup_incomplete)
            {
                let bodies = self.unfinished_bodies();
                self.matrix_control
                    .as_mut()
                    .expect("matrix control")
                    .unfinished(bodies);
                return Err(self.raise_boxed(
                    root_site.module,
                    root_site.span,
                    "matrix cleanup step limit reached".to_string(),
                ));
            }
            match step {
                Ok(Some(value)) if self.frames.is_empty() => {
                    if self.current == 0 {
                        return Ok(value);
                    }
                    if self.task(self.current).cancelling {
                        let panic = self.cancellation(root_site);
                        self.fail_task(panic)?;
                    } else {
                        self.finish_task(value, root_site)?;
                    }
                }
                Ok(_) => {}
                Err(panic) => {
                    let site = Site {
                        module: panic.module,
                        span: panic.span,
                    };
                    if self.termination_owner == Some(self.current) {
                        self.start_global_exit(*panic);
                        if let Some(panic) = self.root_failure.take() {
                            return Err(panic);
                        }
                        self.schedule(site)?;
                    } else if self.task(self.current).global_cancel {
                        self.absorb_global_signal(*panic);
                        if self.current == 0 {
                            self.start_exit(0, TaskExit::GlobalRoot);
                        } else {
                            self.start_exit(self.current, TaskExit::Child);
                        }
                        if let Some(panic) = self.root_failure.take() {
                            return Err(panic);
                        }
                        self.schedule(site)?;
                    } else if self.current == 0 {
                        self.start_exit(0, TaskExit::Root(panic));
                        if let Some(panic) = self.root_failure.take() {
                            return Err(panic);
                        }
                        self.schedule(site)?;
                    } else {
                        self.fail_task(panic)?;
                    }
                }
            }
        }
    }

    pub(super) fn task(&self, id: usize) -> &Task {
        self.tasks[id].as_ref().expect("a live task")
    }

    pub(super) fn task_mut(&mut self, id: usize) -> &mut Task {
        self.tasks[id].as_mut().expect("a live task")
    }

    pub(super) fn current_key(&self) -> TaskKey {
        self.task(self.current).key
    }

    pub(super) fn task_by_key(&self, key: TaskKey) -> Option<&Task> {
        self.tasks.get_task(key)
    }

    pub(super) fn task_by_key_mut(&mut self, key: TaskKey) -> Option<&mut Task> {
        self.tasks.get_task_mut(key)
    }

    pub(super) fn scope(&self, id: usize) -> &Scope {
        self.scopes[id].as_ref().expect("an open scope")
    }

    pub(super) fn scope_mut(&mut self, id: usize) -> &mut Scope {
        self.scopes[id].as_mut().expect("an open scope")
    }

    /// Re-runs the current instruction when this task wakes.
    pub(super) fn retry(&mut self) {
        self.frames.last_mut().expect("a frame").pc -= 1;
    }

    /// No task is ready and the unwinding owner `schedule` would wake next is
    /// `joining`, the task asking, or none.
    pub(super) fn nothing_can_run(&self, joining: Option<TaskKey>) -> bool {
        !self.runnable()
            && self
                .stuck_owner(joining)
                .is_none_or(|owner| Some(owner) == joining)
    }

    pub(super) fn enqueue_ready(&mut self, id: usize) {
        if !self.ready.enqueue(id) {
            return;
        }
        let key = self.task(id).key;
        self.observe_transition(key, wizexec::runtime::observations::Kind::Queued, None);
    }

    pub(super) fn observed_site(&self, site: Site) -> wizexec::runtime::observations::SourceSite {
        let anchor = self.frames.last().and_then(|frame| {
            let body = self.program.body(frame.body);
            if body.module != site.module {
                return None;
            }
            [frame.pc.saturating_sub(1), frame.pc]
                .into_iter()
                .find(|pc| body.spans.get(*pc) == Some(&site.span))
                .map(|pc| (frame.body.0, pc as u32))
        });
        wizexec::runtime::observations::SourceSite {
            module: site.module.0,
            span: site.span,
            body: anchor.map(|(body, _)| body),
            pc: anchor.map(|(_, pc)| pc),
        }
    }

    pub(super) fn observe_crossing(&mut self, site: CrossingSite, value: &Value, holders: usize) {
        let mode = value.crossing(holders);
        heap::record_crossing(mode);
        self.observe_transition(
            self.current_key(),
            wizexec::runtime::observations::Kind::Crossed { site, mode },
            None,
        );
    }

    pub(super) fn observe_transition(
        &mut self,
        key: TaskKey,
        kind: wizexec::runtime::observations::Kind,
        site: Option<Site>,
    ) {
        let site = site.or_else(|| {
            self.frames.last().map(|frame| {
                let body = self.program.body(frame.body);
                Site {
                    module: body.module,
                    span: body
                        .spans
                        .get(frame.pc.saturating_sub(1))
                        .copied()
                        .unwrap_or(body.span),
                }
            })
        });
        let site = site.map(|site| self.observed_site(site));
        self.driver
            .observe(wizexec::runtime::observations::Observation {
                task: Some(wizexec::runtime::observations::Task {
                    slot: key.slot,
                    generation: key.generation,
                }),
                site,
                kind,
            });
    }

    pub(super) fn remove_ready(&mut self, id: usize) {
        if !self.ready.remove(id) {
            return;
        }
        self.observe_transition(
            self.task(id).key,
            wizexec::runtime::observations::Kind::QueueAbandoned,
            None,
        );
    }

    pub(super) fn begin_observed_wait(&mut self, key: TaskKey) -> u64 {
        if let Some(next) = self.next_observation_wait.checked_add(1) {
            self.next_observation_wait = next;
        } else {
            self.observe_transition(
                key,
                wizexec::runtime::observations::Kind::Refused {
                    reason: wizexec::runtime::observations::Refusal::IdentityExhausted,
                },
                None,
            );
        }
        self.task_by_key_mut(key)
            .expect("the waiting task stays live")
            .observation_wait = self.next_observation_wait;
        self.next_observation_wait
    }

    pub(super) fn is_waiting(&self, key: TaskKey, token: WaitToken) -> bool {
        self.task_by_key(key).is_some_and(|task| {
            matches!(
                &task.state,
                TaskState::Blocked(_, reason) | TaskState::Waiting(_, reason)
                    if reason.token() == token
            )
        })
    }

    pub(super) fn take_resume(&mut self, token: WaitToken) -> Option<TaskResume> {
        let task = self.task_mut(self.current);
        if task
            .resume
            .as_ref()
            .is_some_and(|reply| reply.token() == token)
        {
            task.resume.take()
        } else {
            None
        }
    }

    pub(super) fn park(&mut self, reason: Option<WaitReason>, site: Site) -> Trap<()> {
        if !self.dirty.is_empty() {
            return Err(self.raise_boxed(site.module, site.span, CALLBACK_PARKED.to_string()));
        }
        let stalled = std::mem::take(&mut self.task_mut(self.current).stalled);
        if reason.is_some() && stalled {
            return Err(self.deadlock(site));
        }
        let kind = match &reason {
            Some(reason) => wizexec::runtime::observations::Kind::Parked {
                wait: reason.token().observation(),
                instance: self.begin_observed_wait(self.current_key()),
            },
            None => wizexec::runtime::observations::Kind::QuantumYield,
        };
        self.observe_transition(self.current_key(), kind, Some(site));
        drain_deferred(DEFERRED_DROP_BUDGET);
        let saved = self.take_state();
        let current = self.current;
        self.task_mut(current).state = if let Some(reason) = reason {
            TaskState::Blocked(saved, reason)
        } else {
            self.enqueue_ready(current);
            TaskState::Ready(saved)
        };
        self.schedule(site)
    }

    /// Wakes the tasks whose host operations completed; with `block`, waits until one has.
    fn deliver_completions(&mut self, block: bool) -> bool {
        let completions = self.driver.complete(block);
        let reported = !completions.is_empty();
        for completion in completions {
            let Some(key) = self.host_ops.remove(&completion.op) else {
                continue;
            };
            let token = WaitToken::Host(completion.op);
            self.wake_with(key, token, Some(TaskResume::Host(completion)));
        }
        reported
    }

    /// An interrupt requests a process exit. A terminate signal cancels the root.
    fn deliver_signal(&mut self, signal: HostSignal, site: Site) {
        let Some(root) = self
            .tasks
            .first()
            .and_then(Option::as_ref)
            .map(|task| task.key)
        else {
            return;
        };
        // A signal makes cancelled tasks runnable, so a stall verdict taken before it no longer holds.
        for task in self.tasks.iter_mut().flatten() {
            task.stalled = false;
        }
        if signal == HostSignal::Interrupt {
            if !self.terminating {
                let code = signals::INTERRUPT_EXIT;
                let (frames, stack) = match &self.task(0).state {
                    TaskState::Ready(saved)
                    | TaskState::Blocked(saved, _)
                    | TaskState::Waiting(saved, _) => (&saved.frames, &saved.stack),
                    _ => (&self.frames, &self.stack),
                };
                let site = frames.last().map_or(site, |frame| self.frame_site(frame));
                let primary = Panic::new(
                    "interrupted".into(),
                    FailureCause::Termination(code),
                    site.module,
                    site.span,
                    stack.as_ref().clone(),
                );
                self.driver.request_exit(code);
                self.request_termination(Box::new(primary), None);
            }
        } else {
            self.cancel_task(root);
        }
    }

    pub(super) fn take_signal(&mut self, site: Site) -> bool {
        let Some(signal) = self.driver.signal() else {
            return false;
        };
        self.deliver_signal(signal, site);
        true
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one loop over what can run, and the verdict when nothing can"
    )]
    pub(super) fn schedule(&mut self, site: Site) -> Trap<()> {
        loop {
            self.take_signal(site);
            let idle = self.ready.is_empty();
            if self.host_ops.is_empty() {
                if idle {
                    break;
                }
            } else if !self.deliver_completions(idle) && idle {
                if self.take_signal(site) {
                    continue;
                }
                break;
            } else if self.ready.is_empty() {
                continue;
            }
            let id = self
                .ready
                .next(&mut self.driver)
                .expect("the ready queue is nonempty");
            let Some(task) = self.tasks[id].as_mut() else {
                unreachable!("the ready queue contains only live tasks")
            };
            let (cancelling, deadlocked) = (task.cancelling, task.deadlocked);
            let task_state = std::mem::replace(&mut task.state, TaskState::Running);
            self.current = id;
            let key = self.current_key();
            let resumed = match &task_state {
                TaskState::Ready(saved) => saved.frames.last().map(|frame| (frame.body, frame.pc)),
                TaskState::ReadyStart(pending) => Some((pending.body, 0)),
                #[cfg(not(target_family = "wasm"))]
                TaskState::ReadyNative(pending) => Some((pending.body, 0)),
                _ => None,
            }
            .map(|(body_id, pc)| {
                let body = self.program.body(body_id);
                wizexec::runtime::observations::SourceSite {
                    module: body.module.0,
                    span: body.spans.get(pc).copied().unwrap_or(body.span),
                    body: Some(body_id.0),
                    pc: Some(pc as u32),
                }
            });
            self.driver
                .observe(wizexec::runtime::observations::Observation {
                    task: Some(wizexec::runtime::observations::Task {
                        slot: key.slot,
                        generation: key.generation,
                    }),
                    site: resumed,
                    kind: wizexec::runtime::observations::Kind::Resumed,
                });
            if !self.run_ready(id, task_state) {
                continue;
            }
            let shielded = cancelling && self.cleanup_shielded();
            // A task woken into cancellation or a deadlock inside a handoff takes
            // it at that operation, which hands back what the operation still owns.
            if (deadlocked || cancelling && !shielded) && self.parked_in_handoff() {
                return Ok(());
            }
            let mut anchor = None;
            if let (Some(_), Some(frame)) = (&self.coverage, self.frames.last_mut())
                && frame.pc < self.program.body(frame.body).code.len()
            {
                frame.observed_anchor = Some(crate::coverage::CodeAnchor {
                    body: frame.body.0,
                    pc: Some(frame.pc as u32),
                });
                anchor = frame.observed_anchor;
            }
            let site = self.current_site(site);
            if deadlocked {
                self.task_mut(id).deadlocked = false;
                self.drop_host_wait();
                self.begin_unwind(self.deadlock(site));
            } else if self.cancellation_checkpoint(site, anchor) {
                self.drop_host_wait();
                self.begin_unwind(self.cancellation(site));
            }
            return Ok(());
        }
        if self.root_failure.is_some() {
            return Ok(());
        }
        // Nothing can run, so a wait that may end by deadlock runs again: an
        // unwinding owner's wait for its scope first, then the root's wait.
        if let Some(owner) = self.stuck_owner(None) {
            self.stall(owner);
            return self.schedule(site);
        }
        // Host operations are outstanding and none can complete: the machine is stuck.
        let stuck = !self.host_ops.is_empty();
        if let Some(root) = self.tasks.first_mut().and_then(Option::as_mut) {
            // A stuck machine's root, or one held by a failed scope, takes the deadlock where it resumes.
            if let TaskState::Waiting(saved, WaitReason::ScopeFailure(_)) = &root.state
                && saved.unwind.is_none()
            {
                root.deadlocked = true;
            }
            if stuck {
                root.deadlocked = true;
            }
            let (root, deadlocked) = (root.key, root.deadlocked);
            let woken = if deadlocked {
                self.abandon_wait(root)
            } else {
                self.stall(root)
            };
            if woken {
                return self.schedule(site);
            }
        }
        Err(self.deadlock(site))
    }

    /// `true` when this checkpoint of the current task delivers the cancellation.
    pub(super) fn cancellation_checkpoint(
        &mut self,
        site: Site,
        anchor: Option<crate::coverage::CodeAnchor>,
    ) -> bool {
        let cancelling = self.task(self.current).cancelling;
        let shielded = cancelling && self.cancellation_held();
        self.observe_transition(
            self.current_key(),
            wizexec::runtime::observations::Kind::CancellationCheckpoint {
                outcome: if !cancelling {
                    wizexec::runtime::observations::Checkpoint::Clear
                } else if shielded {
                    wizexec::runtime::observations::Checkpoint::Deferred
                } else {
                    wizexec::runtime::observations::Checkpoint::Delivered
                },
            },
            Some(site),
        );
        if let (Some(collector), Some(anchor)) = (&mut self.coverage, anchor) {
            collector.observe(
                anchor,
                wizir::code::FailureSiteKind::Cancellation,
                Phase::Boundary,
                if !cancelling {
                    Outcome::Clear
                } else if shielded {
                    Outcome::Deferred
                } else {
                    Outcome::Failed
                },
            );
        }
        cancelling && !shielded
    }

    pub(super) fn wake(&mut self, key: TaskKey, token: WaitToken) -> bool {
        self.wake_with(key, token, None)
    }

    pub(super) fn wake_with(
        &mut self,
        key: TaskKey,
        token: WaitToken,
        resume: Option<TaskResume>,
    ) -> bool {
        {
            let Some(task) = self.task_by_key_mut(key) else {
                return false;
            };
            let state = std::mem::replace(&mut task.state, TaskState::Running);
            let saved = match state {
                TaskState::Blocked(saved, reason) | TaskState::Waiting(saved, reason)
                    if reason.token() == token =>
                {
                    saved
                }
                state => {
                    task.state = state;
                    return false;
                }
            };
            // A scope-failure wake leaves a value delivered before it in place.
            if resume.is_some() {
                debug_assert!(task.resume.is_none());
                task.resume = resume;
            }
            task.state = TaskState::Ready(saved);
        }
        self.observe_transition(
            key,
            wizexec::runtime::observations::Kind::Woken {
                wait: token.observation(),
                instance: self
                    .task_by_key(key)
                    .expect("the woken task stays live")
                    .observation_wait,
            },
            None,
        );
        self.enqueue_ready(key.slot as usize);
        true
    }

    pub(super) fn unlink_wait(&mut self, key: TaskKey, reason: &WaitReason) {
        match reason {
            WaitReason::Join(target) => {
                if let Some(task) = self.task_by_key_mut(*target) {
                    task.joiners.retain(|joiner| *joiner != key);
                }
            }
            WaitReason::ChannelSend { id, channel } => {
                if channel.borrow().id == *id {
                    channel
                        .borrow_mut()
                        .senders
                        .retain(|sender| sender.task != key);
                }
            }
            WaitReason::ChannelReceive { id, channel } => {
                if channel.borrow().id == *id {
                    channel
                        .borrow_mut()
                        .receivers
                        .retain(|waiter| *waiter != key);
                }
            }
            WaitReason::Host(op) => {
                self.host_ops.remove(op);
                self.driver.abandon(*op);
            }
            WaitReason::Scope(_) | WaitReason::ScopeFailure(_) => {}
        }
    }

    pub(super) fn cleanup_shielded(&self) -> bool {
        self.unwind.is_some() || self.frames.iter().any(|frame| frame.cleanup.is_some())
    }

    /// Cancellation waits at a checkpoint while cleanup runs or a dirty entry is live.
    pub(super) fn cancellation_held(&self) -> bool {
        self.cleanup_shielded() || !self.dirty.is_empty()
    }

    /// The current program point: the top frame's, or, when that frame holds
    /// a resident native continuation, its innermost frame's.
    pub(super) fn current_site(&self, fallback: Site) -> Site {
        self.frames
            .last()
            .map_or(fallback, |frame| self.frame_site(frame))
    }

    fn frame_site(&self, frame: &Frame) -> Site {
        #[cfg(not(target_family = "wasm"))]
        let (body, pc) = match &frame.native {
            Some(state) if frame.native_resident => {
                let (body, pc) = state.current();
                (body, pc as usize)
            }
            _ => (frame.body, frame.pc),
        };
        #[cfg(target_family = "wasm")]
        let (body, pc) = (frame.body, frame.pc);
        let body = self.program.body(body);
        Site {
            module: body.module,
            span: body.spans.get(pc).copied().unwrap_or(body.span),
        }
    }

    /// Wakes a parked task to wait again: `[R-SCHEDULE]` chooses it, and its next `park` is the deadlock.
    fn stall(&mut self, key: TaskKey) -> bool {
        let woken = self.abandon_wait(key);
        if woken {
            self.task_by_key_mut(key)
                .expect("the task stays live")
                .stalled = true;
        }
        woken
    }

    fn runnable(&self) -> bool {
        !self.ready.is_empty() || !self.host_ops.is_empty()
    }

    /// An unwinding task parked in a wait for its own scope (or `joining`,
    /// about to park in one), none of whose descendants is also one.
    fn stuck_owner(&self, joining: Option<TaskKey>) -> Option<TaskKey> {
        let owners: Vec<TaskKey> = self
            .tasks
            .iter()
            .skip(1)
            .flatten()
            .filter(|task| {
                Some(task.key) == joining
                    || match &task.state {
                        TaskState::Blocked(saved, WaitReason::Scope(_))
                        | TaskState::Waiting(saved, WaitReason::ScopeFailure(_)) => saved
                            .unwind
                            .as_ref()
                            .is_some_and(|unwind| unwind.waiting.is_none()),
                        _ => false,
                    }
            })
            .map(|task| task.key)
            .collect();
        let mut ancestor = vec![false; self.tasks.len()];
        for owner in &owners {
            let mut at = *owner;
            while let Some(scope) = self.task_by_key(at).and_then(|task| task.scope) {
                at = self.scope(scope).owner;
                if std::mem::replace(&mut ancestor[at.slot as usize], true) {
                    break;
                }
            }
        }
        owners
            .into_iter()
            .find(|owner| !ancestor[owner.slot as usize])
    }

    fn take_state(&mut self) -> Saved {
        debug_assert_eq!(self.const_frames, 0);
        heap::deactivate_frame();
        heap::deactivate_task();
        Saved {
            frames: std::mem::take(&mut self.frames),
            regs: std::mem::take(&mut self.regs),
            stack: std::mem::take(&mut self.stack),
            fuel: self.fuel,
            unwind: self.unwind.take(),
        }
    }

    /// `false` when a native task's first chunk finished it without a frame, so the scheduler
    /// chooses again.
    fn run_ready(&mut self, id: usize, task_state: TaskState) -> bool {
        match task_state {
            TaskState::Ready(saved) => self.install(saved),
            TaskState::ReadyStart(pending) => {
                self.task(id)
                    .heap
                    .as_ref()
                    .expect("a VM task has a heap context")
                    .activate();
                self.stack = pending.stack;
                self.fuel = FUEL;
                self.enter_task(pending.body, pending.captures, pending.site);
            }
            #[cfg(not(target_family = "wasm"))]
            TaskState::ReadyNative(pending) => {
                return self.start_native_task(id, pending);
            }
            _ => unreachable!("the ready queue contains only ready tasks"),
        }
        true
    }

    fn parked_in_handoff(&self) -> bool {
        let Some(frame) = self.frames.last() else {
            return false;
        };
        #[cfg(not(target_family = "wasm"))]
        if frame.native_resident {
            return false;
        }
        if frame.cleanup.is_some() {
            return false;
        }
        let Some(Op::Call(_, Callee::Builtin(id), ..)) =
            self.program.body(frame.body).code.get(frame.pc)
        else {
            return false;
        };
        let kind = self.program.world.builtins[id.0 as usize].row.kind;
        matches!(
            kind,
            Builtin::TaskJoin | Builtin::ChanSend | Builtin::ChanReceive
        ) || wizexec::interp::builtins::wait_kind(kind).is_some()
    }

    fn install(&mut self, saved: Saved) {
        if let Some(heap) = &self.task(self.current).heap {
            heap.activate();
        }
        self.frames = saved.frames;
        self.regs = saved.regs;
        self.stack = saved.stack;
        self.fuel = saved.fuel;
        self.unwind = saved.unwind;
        if let Some(frame) = self.frames.last() {
            frame.heap.activate();
        } else {
            heap::deactivate_frame();
        }
    }
}
