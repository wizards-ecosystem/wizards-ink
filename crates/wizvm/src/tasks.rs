use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use crate::coverage::{Outcome, Phase};
use wizexec::execution::{CallDepth, CallOwnership};
use wizexec::interp::heap::{TaskActivation, TaskContext};
use wizexec::interp::value::{
    Capture, ChanState, ClosureValue, Heap, TaskKey, TaskResult, Value, drain_deferred,
};
use wizexec::interp::{Panic, StackEntry, heap};
use wizexec::runtime::host::{Completion, OpId};
use wizexec::runtime::observations::CrossingSite;
use wizir::code::{BodyId, Reg};

use super::unwind::{Unwind, attach_failure};
use super::{DEFERRED_DROP_BUDGET, Frame, Ret, Site, Slot, Trap, Vm};

/// The result count below which a scope does not look for settled results.
const SETTLE_FLOOR: usize = 16;

/// What a parked green task remembers.
pub(super) struct Saved {
    pub(super) frames: Vec<Frame>,
    pub(super) regs: Vec<Slot>,
    pub(super) stack: Rc<Vec<StackEntry>>,
    pub(super) fuel: u32,
    pub(super) unwind: Option<Unwind>,
}

pub(super) struct PendingTask {
    pub(super) body: BodyId,
    pub(super) captures: Vec<Capture>,
    pub(super) site: Site,
    pub(super) stack: Rc<Vec<StackEntry>>,
}

#[cfg(not(target_family = "wasm"))]
pub(super) struct PendingNativeTask {
    pub(super) body: BodyId,
    pub(super) captures: Vec<wizexec::native::NativeValue>,
    pub(super) site: Site,
    pub(super) stack: Rc<Vec<StackEntry>>,
}

/// Where a live scheduler slot is; a finished task's answer moved into the handle callers hold.
pub(super) enum TaskState {
    Running,
    ReadyStart(PendingTask),
    #[cfg(not(target_family = "wasm"))]
    ReadyNative(PendingNativeTask),
    Ready(Saved),
    Blocked(Saved, WaitReason),
    Waiting(Saved, WaitReason),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum WaitToken {
    Join(TaskKey),
    Scope(usize),
    ScopeFailure(usize),
    ChannelSend(u64),
    ChannelReceive(u64),
    Host(OpId),
}

impl WaitToken {
    pub(super) fn observation(self) -> wizexec::runtime::observations::Wait {
        use wizexec::runtime::observations::{Task, Wait};
        match self {
            Self::Join(task) => Wait::Join {
                task: Task {
                    slot: task.slot,
                    generation: task.generation,
                },
            },
            Self::Scope(id) => Wait::Scope { id: id as u64 },
            Self::ScopeFailure(id) => Wait::ScopeFailure { id: id as u64 },
            Self::ChannelSend(id) => Wait::ChannelSend { id },
            Self::ChannelReceive(id) => Wait::ChannelReceive { id },
            Self::Host(op) => Wait::Host { op: op.0 },
        }
    }
}

pub(super) enum WaitReason {
    Join(TaskKey),
    Scope(usize),
    ScopeFailure(usize),
    ChannelSend {
        id: u64,
        channel: Heap<RefCell<ChanState>>,
    },
    ChannelReceive {
        id: u64,
        channel: Heap<RefCell<ChanState>>,
    },
    Host(OpId),
}

impl WaitReason {
    pub(super) fn token(&self) -> WaitToken {
        match self {
            Self::Join(task) => WaitToken::Join(*task),
            Self::Scope(scope) => WaitToken::Scope(*scope),
            Self::ScopeFailure(scope) => WaitToken::ScopeFailure(*scope),
            Self::ChannelSend { id, .. } => WaitToken::ChannelSend(*id),
            Self::ChannelReceive { id, .. } => WaitToken::ChannelReceive(*id),
            Self::Host(op) => WaitToken::Host(*op),
        }
    }
}

pub(super) enum TaskResume {
    ChannelSent(u64),
    ChannelReceived(u64, Option<Value>),
    Host(Completion),
}

impl TaskResume {
    pub(super) fn token(&self) -> WaitToken {
        match self {
            Self::ChannelSent(id) => WaitToken::ChannelSend(*id),
            Self::ChannelReceived(id, _) => WaitToken::ChannelReceive(*id),
            Self::Host(completion) => WaitToken::Host(completion.op),
        }
    }
}

pub(super) enum TaskExit {
    Root(Box<Panic>),
    GlobalRoot,
    Child,
}

pub(super) struct Task {
    pub(super) key: TaskKey,
    pub(super) depth: CallDepth,
    pub(super) entry: Option<CallOwnership>,
    pub(super) heap: Option<TaskContext>,
    pub(super) state: TaskState,
    /// The scope that waits for it. `main` is the one task without one.
    pub(super) scope: Option<usize>,
    /// Scopes this task has opened, innermost last.
    pub(super) open: Vec<usize>,
    /// Tasks parked in `join()` on this one.
    pub(super) joiners: VecDeque<TaskKey>,
    /// This task's place in its scope's ledger.
    pub(super) child_slot: usize,
    pub(super) resume: Option<TaskResume>,
    /// The host operation it submitted and has not yet taken the completion of.
    pub(super) pending_op: Option<OpId>,
    pub(super) observation_wait: u64,
    /// The handle callers hold, which outlives this slot.
    pub(super) handle: SchedulerTaskHandle,
    pub(super) cancelling: bool,
    pub(super) global_cancel: bool,
    /// A deadlock woke it from a scope-failure wait; it takes the deadlock on resuming.
    pub(super) deadlocked: bool,
    /// Nothing could run, so `schedule` woke it to wait again, which `[R-DEADLOCK]` ends at `park`.
    pub(super) stalled: bool,
}

pub(super) struct PreparedTask {
    pub(super) key: TaskKey,
    pub(super) depth: CallDepth,
    pub(super) ownership: CallOwnership,
}

#[derive(Clone)]
pub(super) enum SchedulerTaskHandle {
    Heap(Heap<RefCell<TaskResult>>),
    #[cfg(not(target_family = "wasm"))]
    Compact(wizexec::native::NativeScalarTask),
}

impl SchedulerTaskHandle {
    pub(super) fn is_unique(&self) -> bool {
        match self {
            Self::Heap(handle) => handle.is_unique(),
            #[cfg(not(target_family = "wasm"))]
            Self::Compact(handle) => handle.is_unique(),
        }
    }

    fn set_running(&self, key: TaskKey) {
        match self {
            Self::Heap(handle) => *handle.borrow_mut() = TaskResult::Running(key),
            #[cfg(not(target_family = "wasm"))]
            Self::Compact(handle) => handle.set_running(key),
        }
    }

    fn set_done(&self, value: Value) {
        match self {
            Self::Heap(handle) => *handle.borrow_mut() = TaskResult::Done(value),
            #[cfg(not(target_family = "wasm"))]
            Self::Compact(handle) => handle.set_done(
                wizexec::native::NativeValue::of_guest(&value)
                    .unwrap_or_else(|| unreachable!("a compact scalar task returned {value:?}")),
            ),
        }
    }

    fn set_cancelled(&self) {
        match self {
            Self::Heap(handle) => *handle.borrow_mut() = TaskResult::Cancelled,
            #[cfg(not(target_family = "wasm"))]
            Self::Compact(handle) => handle.set_cancelled(),
        }
    }

    /// Marks the result as its exited scope's, and takes what no join took.
    fn exit(&self) -> Option<Value> {
        match self {
            Self::Heap(handle) => {
                match std::mem::replace(&mut *handle.borrow_mut(), TaskResult::Exited) {
                    TaskResult::Done(value) => Some(value),
                    _ => None,
                }
            }
            #[cfg(not(target_family = "wasm"))]
            Self::Compact(handle) => {
                handle.set_exited();
                None
            }
        }
    }

    fn is_done(&self) -> bool {
        match self {
            Self::Heap(handle) => matches!(&*handle.borrow(), TaskResult::Done(_)),
            #[cfg(not(target_family = "wasm"))]
            Self::Compact(handle) => {
                matches!(handle.status(), wizexec::native::NativeTaskStatus::Done(_))
            }
        }
    }
}

/// A child's result, which its scope closes at exit unless a join took it.
pub(super) struct ScopeResult {
    handle: SchedulerTaskHandle,
    linear: bool,
}

impl ScopeResult {
    /// Nothing is left to close and no handle can reach it.
    pub(super) fn settled(&self) -> bool {
        self.handle.is_unique() && !(self.linear && self.handle.is_done())
    }
}

/// The fault domain a `supervise` drew around its one child.
pub(super) struct Domain {
    /// The frame and resume point of the `supervise` instruction that drew it.
    pub(super) frame: usize,
    pub(super) pc: usize,
    pub(super) site: Site,
    pub(super) limit: u32,
    pub(super) restarts: u32,
    /// The thunk a restart enters again, kept only when there is a restart to make.
    pub(super) thunk: Option<Heap<ClosureValue>>,
    pub(super) handle: Heap<RefCell<TaskResult>>,
    /// The recorded failure is a cancelled body's cleanup failure, not the body's own fault.
    pub(super) cleanup_failed: bool,
}

/// One `scope { }` block. A retiring child clears its own place, and holes are compacted once they
/// outnumber the tasks still in the ledger, which keeps cancellation's order and the memory
/// bounded.
pub(super) struct Scope {
    pub(super) owner: TaskKey,
    /// The frame whose unwinding retires it; a deadlock leaves it to the task's last frame.
    pub(super) frame: Option<usize>,
    /// The owners that frame held on entry, which it closes only after the scope.
    pub(super) entry: Vec<Reg>,
    pub(super) children: Vec<Option<TaskKey>>,
    pub(super) retired: usize,
    pub(super) live: usize,
    pub(super) failure: Option<Box<Panic>>,
    /// Every child's result in spawn order, less those already settled.
    pub(super) results: Vec<ScopeResult>,
    pub(super) settled_at: usize,
    /// Set for a scope a `supervise` drew: its child's failure is a value for the supervisor, not a raise.
    pub(super) domain: Option<Domain>,
}

impl Scope {
    /// A failed child raises at its owner's next checkpoint, unless a supervisor takes it as a value.
    fn raises_failure(&self) -> bool {
        self.failure.is_some() && self.domain.is_none()
    }

    pub(super) fn living_children(&self) -> Vec<TaskKey> {
        self.children.iter().flatten().copied().collect()
    }

    pub(super) fn keep_result(&mut self, result: ScopeResult) {
        self.results.push(result);
        if self.results.len() > (2 * self.settled_at).max(SETTLE_FLOOR) {
            self.results.retain(|result| !result.settled());
            self.settled_at = self.results.len();
        }
    }

    /// The delivered results no join took, in spawn order.
    pub(super) fn finished_results(&mut self) -> Vec<Value> {
        let mut finished = Vec::new();
        self.results.retain(|result| {
            if result.handle.is_done() {
                finished.extend(result.handle.exit());
                false
            } else {
                true
            }
        });
        finished
    }

    /// Every result no join took, in spawn order; a join after this fails.
    pub(super) fn exit_results(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.results)
            .iter()
            .filter_map(|result| result.handle.exit())
            .collect()
    }
}

impl Vm<'_> {
    pub(super) fn start_task(&mut self, thunk: Value, site: Site) -> Trap<Value> {
        let handle = Heap::new(RefCell::new(TaskResult::Cancelled));
        let Value::Closure(closure) = thunk else {
            unreachable!("`spawn` always lowers to a closure")
        };
        let body = self
            .program
            .closure_target(closure.module, closure.site, closure.instance);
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
        self.program
            .body(body)
            .result_ownership
            .get(pc)
            .is_some_and(|class| class.is_linear())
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
                wizir::code::FailureSiteKind::ResourceLimit,
                Phase::Boundary,
                if admission.is_err() {
                    Outcome::Failed
                } else {
                    Outcome::Clear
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

    pub(super) fn task_slot(&mut self) -> TaskKey {
        let (id, generation) = if let Some(id) = self.free_tasks.pop_first() {
            let generation = self.task_generations[id]
                .checked_add(1)
                .expect("a scheduler task generation is exhausted");
            self.task_generations[id] = generation;
            (id, generation)
        } else {
            self.tasks.push(None);
            self.ready_queued.push(false);
            self.task_generations.push(0);
            (self.tasks.len() - 1, 0)
        };
        TaskKey {
            slot: u32::try_from(id).expect("the scheduler supports at most u32::MAX task slots"),
            generation,
        }
    }

    /// A native closure task gets its heap context only if it comes to need a frame.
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
            heap: heap.then(|| TaskContext::new(TaskActivation::Inactive)),
            state,
            scope: Some(scope),
            open: Vec::new(),
            joiners: VecDeque::new(),
            child_slot: 0,
            resume: None,
            pending_op: None,
            observation_wait: 0,
            handle: handle.clone(),
            cancelling: false,
            global_cancel: false,
            deadlocked: false,
            stalled: false,
        });
        let entry = self.scope_mut(scope);
        entry.keep_result(ScopeResult { handle, linear });
        entry.children.push(Some(key));
        let slot = entry.children.len() - 1;
        entry.live += 1;
        self.task_mut(id).child_slot = slot;
        debug_assert_eq!(self.current, parent);
        self.enqueue_ready(id);
    }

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
            domain: None,
        };
        let id = if let Some(id) = self.free_scopes.pop_first() {
            self.scopes[id] = Some(scope);
            id
        } else {
            self.scopes.push(Some(scope));
            self.scopes.len() - 1
        };
        self.task_mut(self.current).open.push(id);
    }

    pub(super) fn free_scope(&mut self, id: usize) {
        self.scopes[id] = None;
        self.free_scopes.insert(id);
    }

    /// Leaves the innermost scope once its tasks finish; `false` means the task parked and the op
    /// will run again.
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
        self.leave_scope(scope);
        Ok(true)
    }

    /// Leaves the quiescent innermost scope, closing the results no join took.
    pub(super) fn leave_scope(&mut self, scope: usize) {
        self.task_mut(self.current).open.pop();
        let results = self.scope_mut(scope).exit_results();
        retire_results(results);
        self.free_scope(scope);
    }

    /// Whether the current task has a cancellation or failed scope to take, so a yielding
    /// continuation unwinds.
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn failure_pending(&self) -> bool {
        let task = self.task(self.current);
        let floor = self.cleanup_floor().min(task.open.len());
        self.dirty.is_empty()
            && ((task.cancelling && !self.cleanup_shielded())
                || task.open[floor..]
                    .iter()
                    .any(|scope| self.scope(*scope).raises_failure()))
    }

    /// The scope still running under a failed scope, whose raise waits until it ends.
    pub(super) fn awaited_failure_scope(&self) -> Option<usize> {
        if !self.dirty.is_empty() {
            return None;
        }
        let open = &self.task(self.current).open;
        let floor = self.cleanup_floor().min(open.len());
        let failed = open[floor..]
            .iter()
            .position(|scope| self.scope(*scope).raises_failure())?;
        open[floor + failed..]
            .iter()
            .copied()
            .find(|scope| self.scope(*scope).live > 0)
    }

    /// A scope whose child failed raises at its owner's next checkpoint, so a task parked
    /// elsewhere learns of it.
    pub(super) fn pending_failure(&mut self, site: Site) -> Option<Box<Panic>> {
        if !self.dirty.is_empty() {
            return None;
        }
        if std::mem::take(&mut self.task_mut(self.current).deadlocked) {
            return Some(self.deadlock(site));
        }
        let anchor = self.frames.last().and_then(|frame| frame.observed_anchor);
        if self.cancellation_checkpoint(site, anchor) {
            return Some(self.cancellation(site));
        }
        let open = self.task(self.current).open.clone();
        let floor = self.cleanup_floor().min(open.len());
        let Some(failed) = open[floor..]
            .iter()
            .position(|scope| self.scope(*scope).raises_failure())
        else {
            self.observe_transition(
                self.current_key(),
                wizexec::runtime::observations::Kind::ScopeFailureCheckpoint {
                    outcome: wizexec::runtime::observations::Checkpoint::Clear,
                },
                Some(site),
            );
            if let (Some(collector), Some(anchor)) = (&mut self.coverage, anchor) {
                collector.observe(
                    anchor,
                    wizir::code::FailureSiteKind::ChildTaskFailure,
                    Phase::Boundary,
                    Outcome::Clear,
                );
            }
            return None;
        };
        let failed = floor + failed;
        // Leaving through a failed scope abandons everything nested in it.
        for scope in &open[failed..] {
            for child in self.scope(*scope).living_children() {
                self.cancel_task(child);
            }
        }
        let deferred = open[failed..]
            .iter()
            .any(|scope| self.scope(*scope).live > 0);
        self.observe_transition(
            self.current_key(),
            wizexec::runtime::observations::Kind::ScopeFailureCheckpoint {
                outcome: if deferred {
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
                wizir::code::FailureSiteKind::ChildTaskFailure,
                Phase::Boundary,
                if deferred {
                    Outcome::Deferred
                } else {
                    Outcome::Failed
                },
            );
        }
        if deferred {
            return None;
        }
        // The unwind leaves these scopes as their frames go, like any other exit.
        self.scope_mut(open[failed])
            .failure
            .take()
            .map(|mut failure| {
                failure.unwind_module = site.module;
                failure.unwind_span = site.span;
                failure
            })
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
            if let Some(domain) = &mut self.scope_mut(scope).domain {
                domain.cleanup_failed = true;
            }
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

    pub(super) fn cancel_task(&mut self, key: TaskKey) {
        let mut pending = vec![key];
        while let Some(key) = pending.pop() {
            let Some(task) = self.task_by_key(key) else {
                continue;
            };
            if task.cancelling || self.is_shielded_body(key) {
                continue;
            }
            let scopes = task.open.clone();
            self.task_by_key_mut(key)
                .expect("the task stays live")
                .cancelling = true;
            if !self.host_wait_holds(key, None) {
                self.abandon_wait(key);
            }
            for scope in scopes.into_iter().rev() {
                let children = self.scope(scope).living_children();
                pending.extend(children.into_iter().rev());
            }
        }
    }

    /// A parked task made ready without what it waits for; `false` when it was not parked.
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
        self.leave_wait(key, &reason);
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

    fn cleanup_floor(&self) -> usize {
        shield_floor(self.unwind.as_ref(), &self.frames).unwrap_or(0)
    }

    /// Whether `key` is the body of a `supervise` that the owner's running cleanup drew; the
    /// cleanup's shield keeps its work from cancellation.
    fn is_shielded_body(&self, key: TaskKey) -> bool {
        let Some(scope) = self.task_by_key(key).and_then(|task| task.scope) else {
            return false;
        };
        let entry = self.scope(scope);
        if entry.domain.is_none() {
            return false;
        }
        let Some(owner) = self.task_by_key(entry.owner) else {
            return false;
        };
        let floor = match &owner.state {
            _ if entry.owner == self.current_key() => {
                shield_floor(self.unwind.as_ref(), &self.frames)
            }
            TaskState::Ready(saved)
            | TaskState::Blocked(saved, _)
            | TaskState::Waiting(saved, _) => shield_floor(saved.unwind.as_ref(), &saved.frames),
            _ => None,
        };
        floor.is_some_and(|floor| {
            owner
                .open
                .iter()
                .position(|open| *open == scope)
                .is_some_and(|at| at >= floor)
        })
    }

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

    fn free_task(&mut self, id: usize) {
        debug_assert!(!self.ready_queued[id]);
        self.observe_transition(
            self.task(id).key,
            wizexec::runtime::observations::Kind::Retired,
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
        // Pay a budget here too, so the queue drains at the rate tasks retire.
        drain_deferred(DEFERRED_DROP_BUDGET);
        self.free_tasks.insert(id);
    }

    fn append_failure(primary: &mut Option<Box<Panic>>, failure: Box<Panic>) {
        match primary {
            Some(primary) => attach_failure(primary, *failure),
            None => *primary = Some(failure),
        }
    }

    /// Whether `key` keeps its host wait: nothing can be raised where it is parked, so it waits for the completion.
    fn host_wait_holds(&self, key: TaskKey, scope: Option<usize>) -> bool {
        let Some(task) = self.task_by_key(key) else {
            return false;
        };
        let TaskState::Blocked(saved, WaitReason::Host(_)) = &task.state else {
            return false;
        };
        let floor = shield_floor(saved.unwind.as_ref(), &saved.frames);
        match scope {
            None => floor.is_some(),
            Some(scope) => {
                !self.scope(scope).raises_failure()
                    || floor.is_some_and(|floor| {
                        task.open
                            .iter()
                            .position(|open| *open == scope)
                            .is_none_or(|at| at < floor)
                    })
            }
        }
    }

    fn wait_for_failure(&mut self, key: TaskKey, scope: usize) {
        if self.host_wait_holds(key, Some(scope)) {
            return;
        }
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
        // A resume already delivered stays: the owner wakes into the failure at the same operation.
        self.task_by_key_mut(key)
            .expect("the owner stays live")
            .state = state;
        if let Some(reason) = old_wait {
            self.leave_wait(key, &reason);
        }
        if was_ready {
            self.remove_ready(key.slot as usize);
        }
        if parked {
            let instance = self.begin_observed_wait(key);
            self.observe_transition(
                key,
                wizexec::runtime::observations::Kind::Parked {
                    wait: wizexec::runtime::observations::Wait::ScopeFailure { id: scope as u64 },
                    instance,
                },
                None,
            );
        }
    }

    fn leave_wait(&mut self, key: TaskKey, reason: &WaitReason) {
        self.unlink_wait(key, reason);
        self.observe_transition(
            key,
            wizexec::runtime::observations::Kind::WaitAbandoned {
                wait: reason.token().observation(),
                instance: self
                    .task_by_key(key)
                    .expect("the task stays live")
                    .observation_wait,
            },
            None,
        );
    }

    fn suppress_global(&mut self, failure: Panic) {
        if let Some(primary) = &mut self.global_exit {
            attach_failure(primary, failure);
        } else {
            self.global_suppressed.push(failure);
        }
    }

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
}

/// The count of scopes a running cleanup found open, or `None` when no cleanup runs.
fn shield_floor(unwind: Option<&Unwind>, frames: &[Frame]) -> Option<usize> {
    unwind.map(|unwind| unwind.shield_depth).or_else(|| {
        frames
            .iter()
            .rev()
            .find_map(|frame| frame.cleanup.as_ref().map(|cleanup| cleanup.shield_depth))
    })
}

/// Hands a scope exit's results to the machine, which closes them in order before the task's next
/// step.
pub(super) fn retire_results(results: Vec<Value>) {
    let mut uncollected = Vec::new();
    heap::retire_owned(results.into_iter(), &mut uncollected);
    assert!(
        uncollected.is_empty(),
        "a running machine collects retirements"
    );
}
