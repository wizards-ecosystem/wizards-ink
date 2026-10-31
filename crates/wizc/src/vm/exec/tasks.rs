use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use crate::execution::{CallDepth, CallOwnership};
use crate::interp::heap::TaskContext;
use crate::interp::value::{Capture, Heap, TaskKey, TaskResult, Value, drain_deferred};
use crate::interp::{Panic, heap};
use crate::runtime::observations::CrossingSite;
use crate::vm::code::{BodyId, OwnershipClass};

use super::unwind::attach_failure;
use super::{
    DEFERRED_DROP_BUDGET, PendingTask, PreparedTask, Ret, SchedulerTaskHandle, Scope, ScopeResult,
    Site, Task, TaskExit, TaskState, Trap, Vm, WaitReason, WaitToken,
};

impl Vm<'_> {
    pub(super) fn start_task(&mut self, thunk: Value, site: Site) -> Trap<Value> {
        let handle = Heap::new(RefCell::new(TaskResult::Cancelled));
        let Value::Closure(closure) = thunk else {
            unreachable!("`spawn` always lowers to a closure")
        };
        let body = self.program.closure_target(&closure);
        let captures = closure.captures.clone();
        for capture in &captures {
            match capture {
                // The closure and the pending task hold each snapshot.
                Capture::Snapshot(value) => self.observe_crossing(CrossingSite::Spawn, value, 2),
                Capture::Cell(_) => self.observe_crossing(CrossingSite::Spawn, &Value::Unit, 0),
            }
        }
        let linear = self
            .frames
            .last()
            .is_some_and(|frame| self.result_linear(frame.body, frame.pc.wrapping_sub(1)));
        self.register_task(body, captures, handle.clone(), linear, site)?;
        Ok(Value::Task(handle))
    }

    pub(super) fn result_linear(&self, body: BodyId, pc: usize) -> bool {
        self.program.body(body).result_ownership.get(pc) == Some(&OwnershipClass::Linear)
    }

    fn register_task(
        &mut self,
        body: BodyId,
        captures: Vec<Capture>,
        handle: Heap<RefCell<TaskResult>>,
        linear: bool,
        site: Site,
    ) -> Trap<()> {
        let prepared = self.prepare_task(body, site)?;
        let state = TaskState::ReadyStart(PendingTask {
            body,
            captures,
            site,
            stack: Rc::clone(&self.stack),
        });
        self.register_task_state(
            prepared,
            state,
            SchedulerTaskHandle::Heap(handle),
            linear,
            true,
        );
        Ok(())
    }

    pub(super) fn prepare_task(&mut self, body: BodyId, site: Site) -> Trap<PreparedTask> {
        let key = self.task_slot();
        let mut depth = CallDepth::new(self.task(self.current).depth.profile());
        let admission = depth.admit();
        if let (Some(collector), Some(anchor)) = (
            &mut self.coverage,
            self.frames.last().and_then(|frame| frame.observed_anchor),
        ) {
            collector.observe(
                anchor,
                crate::vm::code::FailureSiteKind::ResourceLimit,
                "boundary",
                if admission.is_err() {
                    "failed"
                } else {
                    "clear"
                },
            );
        }
        match admission {
            Ok(permit) => Ok(PreparedTask {
                key,
                depth,
                ownership: CallOwnership::Guest(permit),
            }),
            Err(refusal) => {
                self.free_tasks.insert(key.slot as usize);
                let mut failure = self.depth_failure(refusal, key, body, site.into());
                failure.unwind_module = site.module;
                failure.unwind_span = site.span;
                Err(failure)
            }
        }
    }

    /// Takes a free task slot, or a new one, under its next generation.
    pub(super) fn task_slot(&mut self) -> TaskKey {
        let (id, generation) = match self.free_tasks.pop_first() {
            Some(id) => {
                let generation = self.task_generations[id]
                    .checked_add(1)
                    .expect("a scheduler task generation is exhausted");
                self.task_generations[id] = generation;
                (id, generation)
            }
            None => {
                self.tasks.push(None);
                self.ready_queued.push(false);
                self.task_generations.push(0);
                (self.tasks.len() - 1, 0)
            }
        };
        TaskKey {
            slot: u32::try_from(id).expect("the scheduler supports at most u32::MAX task slots"),
            generation,
        }
    }

    /// Registers a prepared task. A native closure task gets its heap context
    /// only if it comes to need a frame.
    pub(super) fn register_task_state(
        &mut self,
        prepared: PreparedTask,
        state: TaskState,
        handle: SchedulerTaskHandle,
        linear: bool,
        heap: bool,
    ) {
        let PreparedTask {
            key,
            depth,
            ownership,
        } = prepared;
        let id = key.slot as usize;
        let parent = self.current;
        let scope = *self
            .task(parent)
            .open
            .last()
            .expect("the checker requires an enclosing scope");
        handle.set_running(key);
        self.tasks[id] = Some(Task {
            key,
            depth,
            entry: Some(ownership),
            heap: heap.then(|| TaskContext::new(false)),
            state,
            scope: Some(scope),
            open: Vec::new(),
            joiners: VecDeque::new(),
            child_slot: 0,
            resume: None,
            observation_wait: 0,
            handle: handle.clone(),
            cancelling: false,
            global_cancel: false,
            deadlocked: false,
        });
        let s = self.scope_mut(scope);
        s.keep_result(ScopeResult { handle, linear });
        s.children.push(Some(key));
        let slot = s.children.len() - 1;
        s.live += 1;
        self.task_mut(id).child_slot = slot;
        debug_assert_eq!(self.current, parent);
        self.enqueue_ready(id);
    }

    /// Pushes a spawned thunk's frame as the root of a fresh green thread.
    pub(super) fn enter_task(&mut self, body: BodyId, captures: Vec<Capture>, site: Site) {
        let ret = Ret {
            dst: 0,
            caller_base: usize::MAX,
            writebacks: 0,
            named: false,
            cache_const: None,
        };
        let ownership = self
            .task_mut(self.current)
            .entry
            .take()
            .expect("a child reserves its root before publication");
        self.fuel = self.fuel.saturating_sub(1);
        self.push_owned_frame(body, Vec::new(), captures, ret, site, ownership);
    }

    pub(super) fn open_scope(&mut self) {
        let frame = self.frames.len() - 1;
        let scope = Scope {
            owner: self.current_key(),
            frame: Some(frame),
            entry: self.program.cleanups[self.frames[frame].plan as usize]
                .entries
                .iter()
                .map(|drop| drop.slot)
                .collect(),
            children: Vec::new(),
            retired: 0,
            live: 0,
            failure: None,
            results: Vec::new(),
            settled_at: 0,
        };
        let id = match self.free_scopes.pop_first() {
            Some(id) => {
                self.scopes[id] = Some(scope);
                id
            }
            None => {
                self.scopes.push(Some(scope));
                self.scopes.len() - 1
            }
        };
        self.task_mut(self.current).open.push(id);
    }

    pub(super) fn free_scope(&mut self, id: usize) {
        self.scopes[id] = None;
        self.free_scopes.insert(id);
    }

    fn free_task(&mut self, id: usize) {
        debug_assert!(!self.ready_queued[id]);
        self.observe_transition(
            self.task(id).key,
            crate::runtime::observations::Kind::Retired,
            None,
        );
        let mut task = self.tasks[id].take().expect("a live task");
        assert!(
            task.entry.is_none(),
            "a pending root is cleaned before task retirement"
        );
        assert_eq!(task.depth.active(), 0, "a retired task has no live calls");
        if let Some(heap) = &mut task.heap {
            heap.finish();
        }
        // Pay a budget here too, so the queue drains at the rate threads retire.
        drain_deferred(DEFERRED_DROP_BUDGET);
        self.free_tasks.insert(id);
    }

    /// Leaves the innermost scope, once every task it started has finished.
    /// `false` means the thread parked and the op will run again.
    pub(super) fn close_scope(&mut self, site: Site) -> Trap<bool> {
        if let Some(panic) = self.pending_failure(site) {
            return Err(panic);
        }
        let current = self.current;
        let scope = *self.task(current).open.last().expect("a scope to close");
        if self.scope(scope).live > 0 {
            self.retry();
            self.park(Some(WaitReason::Scope(scope)), site)?;
            return Ok(false);
        }
        self.task_mut(current).open.pop();
        let results = self.scope_mut(scope).exit_results();
        retire_results(results);
        self.free_scope(scope);
        Ok(true)
    }

    /// Whether the current task has a cancellation or a failed scope to take
    /// at a checkpoint: a continuation that yields now unwinds rather than
    /// resumes.
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn failure_pending(&self) -> bool {
        let task = self.task(self.current);
        let floor = self.cleanup_floor().min(task.open.len());
        (task.cancelling && !self.cleanup_shielded())
            || task.open[floor..]
                .iter()
                .any(|scope| self.scope(*scope).failure.is_some())
    }

    fn cleanup_floor(&self) -> usize {
        self.unwind
            .as_ref()
            .map(|unwind| unwind.shield_depth)
            .or_else(|| {
                self.frames
                    .iter()
                    .rev()
                    .find_map(|frame| frame.cleanup.as_ref().map(|cleanup| cleanup.shield_depth))
            })
            .unwrap_or(0)
    }

    /// Cancellation is level-triggered: a scope whose child failed raises in
    /// its owner at the owner's *next* checkpoint, not only at scope exit, so
    /// a thread parked somewhere else still learns about it.
    pub(super) fn pending_failure(&mut self, site: Site) -> Option<Box<Panic>> {
        if std::mem::take(&mut self.task_mut(self.current).deadlocked) {
            return Some(self.deadlock(site));
        }
        let anchor = self.frames.last().and_then(|frame| frame.observed_anchor);
        if self.cancellation_checkpoint(site, anchor) {
            return Some(self.cancellation(site));
        }
        let open = self.task(self.current).open.clone();
        let floor = self.cleanup_floor().min(open.len());
        let hit = open[floor..]
            .iter()
            .position(|scope| self.scope(*scope).failure.is_some());
        if hit.is_none() {
            self.observe_transition(
                self.current_key(),
                crate::runtime::observations::Kind::ScopeFailureCheckpoint {
                    outcome: crate::runtime::observations::Checkpoint::Clear,
                },
                Some(site),
            );
            if let (Some(collector), Some(anchor)) = (&mut self.coverage, anchor) {
                collector.observe(
                    anchor,
                    crate::vm::code::FailureSiteKind::ChildTaskFailure,
                    "boundary",
                    "clear",
                );
            }
            return None;
        }
        let hit = floor + hit.expect("failed scope");
        // Leaving through a failed scope abandons everything nested in it.
        for scope in &open[hit..] {
            for child in self.scope(*scope).living_children() {
                self.cancel_task(child);
            }
        }
        let deferred = open[hit..].iter().any(|scope| self.scope(*scope).live > 0);
        self.observe_transition(
            self.current_key(),
            crate::runtime::observations::Kind::ScopeFailureCheckpoint {
                outcome: if deferred {
                    crate::runtime::observations::Checkpoint::Deferred
                } else {
                    crate::runtime::observations::Checkpoint::Delivered
                },
            },
            Some(site),
        );
        if let (Some(collector), Some(anchor)) = (&mut self.coverage, anchor) {
            collector.observe(
                anchor,
                crate::vm::code::FailureSiteKind::ChildTaskFailure,
                "boundary",
                if deferred { "deferred" } else { "failed" },
            );
        }
        if deferred {
            return None;
        }
        // The unwind leaves these scopes as their frames go, like any other exit.
        self.scope_mut(open[hit]).failure.take().map(|mut failure| {
            failure.unwind_module = site.module;
            failure.unwind_span = site.span;
            failure
        })
    }

    /// Takes a finished thread out of its scope's ledger and wakes whoever is
    /// waiting on that scope.
    fn retire_from_scope(&mut self, key: TaskKey) {
        let Some((scope, slot)) = self
            .task_by_key(key)
            .and_then(|task| Some((task.scope?, task.child_slot)))
        else {
            return;
        };
        let entry = self.scope_mut(scope);
        entry.live -= 1;
        entry.children[slot] = None;
        entry.retired += 1;
        let empty = entry.live == 0;
        if entry.retired > entry.live {
            self.compact_children(scope);
        }
        let owner = self.scope(scope).owner;
        if empty {
            self.wake(owner, WaitToken::Scope(scope));
            self.wake(owner, WaitToken::ScopeFailure(scope));
        }
    }

    /// Closes the holes retired threads left, and tells the survivors where
    /// they moved to.
    fn compact_children(&mut self, scope: usize) {
        let children = std::mem::take(&mut self.scope_mut(scope).children);
        let kept: Vec<TaskKey> = children.into_iter().flatten().collect();
        for (slot, key) in kept.iter().enumerate() {
            if let Some(task) = self.task_by_key_mut(*key) {
                task.child_slot = slot;
            }
        }
        let entry = self.scope_mut(scope);
        entry.children = kept.into_iter().map(Some).collect();
        entry.retired = 0;
    }

    pub(super) fn finish_task(&mut self, value: Value, site: Site) -> Trap<()> {
        self.complete_task(value);
        self.schedule(site)
    }

    pub(super) fn complete_task(&mut self, value: Value) {
        self.observe_crossing(CrossingSite::Result, &value, 1);
        let id = self.current;
        let key = self.current_key();
        self.regs.clear();
        self.stack = Rc::new(Vec::new());
        self.task(id).handle.set_done(value);
        let joiners = std::mem::take(&mut self.task_mut(id).joiners);
        for joiner in joiners {
            self.wake(joiner, WaitToken::Join(key));
        }
        self.retire_from_scope(key);
        self.free_task(id);
    }

    pub(super) fn fail_task(&mut self, panic: Box<Panic>) -> Trap<()> {
        let id = self.current;
        let key = self.current_key();
        let site = Site {
            module: panic.module,
            span: panic.span,
        };
        self.unwind_frames();
        self.regs.clear();
        self.stack = Rc::new(Vec::new());
        let scope = self.task(id).scope.expect("a spawned task has a scope");
        if panic.cause.is_cancellation() {
            for failure in panic.suppressed {
                Self::append_failure(&mut self.scope_mut(scope).failure, Box::new(failure));
            }
        } else {
            Self::append_failure(&mut self.scope_mut(scope).failure, panic);
        }
        for child in self.scope(scope).living_children() {
            if child != key {
                self.cancel_task(child);
            }
        }
        let owner = self.scope(scope).owner;
        self.wait_for_failure(owner, scope);
        self.start_exit(id, TaskExit::Child);
        self.schedule(site)
    }

    fn wait_for_failure(&mut self, key: TaskKey, scope: usize) {
        let Some(task) = self.task_by_key_mut(key) else {
            return;
        };
        let state = std::mem::replace(&mut task.state, TaskState::Running);
        let was_ready = matches!(state, TaskState::Ready(_));
        let (state, old_wait, parked) = match state {
            TaskState::Ready(saved) => (
                TaskState::Waiting(saved, WaitReason::ScopeFailure(scope)),
                None,
                true,
            ),
            TaskState::Blocked(saved, reason) | TaskState::Waiting(saved, reason) => (
                TaskState::Waiting(saved, WaitReason::ScopeFailure(scope)),
                Some(reason),
                true,
            ),
            other => (other, None, false),
        };
        // A resume already delivered stays with the owner: it wakes into the
        // failure at the same operation, which hands the delivered value to
        // its cleanup.
        self.task_by_key_mut(key)
            .expect("the owner stays live")
            .state = state;
        if let Some(reason) = old_wait {
            self.unlink_wait(key, &reason);
            self.observe_transition(
                key,
                crate::runtime::observations::Kind::WaitAbandoned {
                    wait: reason.token().observation(),
                    instance: self
                        .task_by_key(key)
                        .expect("the task stays live")
                        .observation_wait,
                },
                None,
            );
        }
        if was_ready {
            self.remove_ready(key.slot as usize);
        }
        if parked {
            let instance = self.begin_observed_wait(key);
            self.observe_transition(
                key,
                crate::runtime::observations::Kind::Parked {
                    wait: crate::runtime::observations::Wait::ScopeFailure { id: scope as u64 },
                    instance,
                },
                None,
            );
        }
    }

    pub(super) fn cancel_task(&mut self, key: TaskKey) {
        let mut pending = vec![key];
        while let Some(key) = pending.pop() {
            let Some(task) = self.task_by_key(key) else {
                continue;
            };
            if task.cancelling {
                continue;
            }
            let scopes = task.open.clone();
            self.task_by_key_mut(key)
                .expect("the task stays live")
                .cancelling = true;
            self.abandon_wait(key);
            for scope in scopes.into_iter().rev() {
                let children = self.scope(scope).living_children();
                pending.extend(children.into_iter().rev());
            }
        }
    }

    /// Makes a parked task ready without what it waits for; `false` when it
    /// was not parked.
    pub(super) fn abandon_wait(&mut self, key: TaskKey) -> bool {
        let state = {
            let task = self.task_by_key_mut(key).expect("the task stays live");
            std::mem::replace(&mut task.state, TaskState::Running)
        };
        let (state, old_wait) = match state {
            TaskState::Blocked(saved, reason) | TaskState::Waiting(saved, reason) => {
                (TaskState::Ready(saved), Some(reason))
            }
            state => (state, None),
        };
        self.task_by_key_mut(key)
            .expect("the task stays live")
            .state = state;
        let Some(reason) = old_wait else {
            return false;
        };
        self.unlink_wait(key, &reason);
        self.observe_transition(
            key,
            crate::runtime::observations::Kind::WaitAbandoned {
                wait: reason.token().observation(),
                instance: self
                    .task_by_key(key)
                    .expect("the task stays live")
                    .observation_wait,
            },
            None,
        );
        self.enqueue_ready(key.slot as usize);
        true
    }

    pub(super) fn cancel_machine(&mut self, initiator: usize) {
        let tasks: Vec<TaskKey> = self
            .tasks
            .iter()
            .filter_map(|task| task.as_ref().map(|task| task.key))
            .collect();
        for key in tasks {
            self.task_by_key_mut(key)
                .expect("the task stays live")
                .global_cancel = true;
            if key.slot as usize != initiator {
                self.cancel_task(key);
            }
        }
    }

    fn suppress_global(&mut self, failure: Panic) {
        if let Some(primary) = &mut self.global_exit {
            attach_failure(primary, failure);
        } else {
            self.global_suppressed.push(failure);
        }
    }

    pub(super) fn absorb_global_signal(&mut self, panic: Panic) {
        if panic.cause.is_cancellation() {
            for failure in panic.suppressed {
                self.suppress_global(failure);
            }
        } else {
            self.suppress_global(panic);
        }
    }

    pub(super) fn start_global_exit(&mut self, mut primary: Box<Panic>) {
        for failure in std::mem::take(&mut self.global_suppressed) {
            attach_failure(&mut primary, failure);
        }
        self.global_exit = Some(primary);
        let id = self.current;
        if id == 0 {
            self.start_exit(id, TaskExit::GlobalRoot);
        } else {
            self.start_exit(id, TaskExit::Child);
        }
    }

    pub(super) fn cancel_open_children(&mut self, id: usize) {
        let Some(task) = self.tasks.get(id).and_then(Option::as_ref) else {
            return;
        };
        for scope in task.open.clone() {
            for child in self.scope(scope).living_children() {
                self.cancel_task(child);
            }
        }
    }

    pub(super) fn start_exit(&mut self, id: usize, exit: TaskExit) {
        debug_assert!(
            self.task(id).open.is_empty(),
            "an unwind leaves every scope it opened"
        );
        match exit {
            TaskExit::Root(primary) => self.root_failure = Some(primary),
            TaskExit::GlobalRoot => {
                let mut primary = self.global_exit.take().expect("a primary exit request");
                for failure in std::mem::take(&mut self.global_suppressed) {
                    attach_failure(&mut primary, failure);
                }
                self.root_failure = Some(primary);
            }
            TaskExit::Child => {
                let key = self.task(id).key;
                self.task(id).handle.set_cancelled();
                let joiners = std::mem::take(&mut self.task_mut(id).joiners);
                for joiner in joiners {
                    self.wake(joiner, WaitToken::Join(key));
                }
                self.retire_from_scope(key);
                self.free_task(id);
            }
        }
    }

    fn append_failure(primary: &mut Option<Box<Panic>>, failure: Box<Panic>) {
        match primary {
            Some(primary) => attach_failure(primary, *failure),
            None => *primary = Some(failure),
        }
    }
}

/// Hands the results a scope exit took to the machine, which closes them in
/// the exiting task, in the given order, before its next step.
pub(super) fn retire_results(results: Vec<Value>) {
    let mut uncollected = Vec::new();
    heap::retire_owned(results.into_iter(), &mut uncollected);
    assert!(
        uncollected.is_empty(),
        "a running machine collects retirements"
    );
}
