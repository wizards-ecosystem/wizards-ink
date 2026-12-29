use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use crate::coverage::{Outcome, Phase};
use wizexec::execution::{CallDepth, CallOwnership, MemoryCharge};
use wizexec::interp::heap::{TaskActivation, TaskContext};
use wizexec::interp::value::{
    Capture, ChanState, ClosureValue, Heap, TaskKey, TaskResult, Value, drain_deferred,
};
use wizexec::interp::{Panic, StackEntry, heap};
use wizexec::runtime::host::{Completion, OpId};
use wizexec::runtime::observations::CrossingSite;
use wizexec::scheduler::{ScopeResult, ScopeResults, is_contained};

pub(super) use wizexec::scheduler::TaskHandle as SchedulerTaskHandle;
use wizir::code::{BodyId, Reg};

use super::unwind::{Unwind, attach_failure};
use super::{DEFERRED_DROP_BUDGET, Frame, Ret, Site, Slot, Trap, Vm};

/// What a parked green task remembers.
pub(super) struct Saved {
    pub(super) frames: Vec<Frame>,
    pub(super) regs: Vec<Slot>,
    pub(super) stack: Rc<Vec<StackEntry>>,
    pub(super) fuel: u32,
    pub(super) unwind: Option<Unwind>,
    /// Where it gave up its slice in no operation, so a scope failure reaches it when it resumes.
    pub(super) yielded: Option<Site>,
}

pub(super) struct PendingTask {
    pub(super) body: BodyId,
    pub(super) captures: Vec<Capture>,
    pub(super) site: Site,
    pub(super) stack: Rc<Vec<StackEntry>>,
}

/// Where a live scheduler slot is; a finished task's answer moved into the handle callers hold.
pub(super) enum TaskState {
    Running,
    ReadyStart(PendingTask),
    Ready(Saved),
    Blocked(Saved, WaitReason),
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

pub(super) struct Task {
    pub(super) key: TaskKey,
    pub(super) _record: Option<MemoryCharge>,
    pub(super) depth: CallDepth,
    pub(super) entry: Option<CallOwnership>,
    pub(super) heap: TaskContext,
    pub(super) state: TaskState,
    /// The scope that waits for it. `main` is the one task without one.
    pub(super) scope: Option<usize>,
    /// Scopes this task has opened, innermost last.
    pub(super) open: Vec<usize>,
    /// Scopes a deadlock detached from its unwind, in the order the unwind left them.
    pub(super) detached: VecDeque<usize>,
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
    /// A deadlock woke it from a scope-failure wait; it takes the deadlock on resuming.
    pub(super) deadlocked: bool,
    /// Nothing could run, so `schedule` woke it to wait again, which `[R-DEADLOCK]` ends at `park`.
    pub(super) stalled: bool,
}

pub(super) struct PreparedTask {
    pub(super) key: TaskKey,
    pub(super) record: MemoryCharge,
    pub(super) scope_record: MemoryCharge,
    pub(super) depth: CallDepth,
    pub(super) ownership: CallOwnership,
}

/// The fault domain a `supervise` drew around its one child.
pub(super) struct Domain {
    pub(super) result: wizexec::interp::heap::PayloadSlot,
    /// The frame and resume point of the `supervise` instruction that drew it.
    pub(super) frame: usize,
    pub(super) pc: usize,
    pub(super) site: Site,
    pub(super) limit: u32,
    pub(super) restarts: u32,
    /// The thunk a restart enters again, kept only when there is a restart to make.
    pub(super) thunk: Option<Heap<ClosureValue>>,
    pub(super) handle: Heap<RefCell<TaskResult>>,
}

/// One `scope { }` block. A retiring child clears its own place, and holes are compacted once they
/// outnumber the tasks still in the ledger, which keeps cancellation's order and the memory
/// bounded.
pub(super) struct Scope {
    pub(super) owner: TaskKey,
    /// The frame whose unwinding retires it.
    pub(super) frame: usize,
    /// The owners that frame held on entry, which it closes only after the scope.
    pub(super) entry: Vec<Reg>,
    pub(super) children: Vec<Option<TaskKey>>,
    pub(super) retired: usize,
    pub(super) live: usize,
    pub(super) failure: Option<Box<Panic>>,
    /// Whether `failure` is a fault its `supervise` contains, which only the supervisor can be given.
    contained: bool,
    /// Every child's result in spawn order, less those already settled.
    pub(super) results: ScopeResults,
    /// Set for a scope a `supervise` drew: its child's failure is a value for the supervisor, not a raise.
    pub(super) domain: Option<Domain>,
    /// Where it opened, which is where an unwind waits for its children.
    pub(super) site: Site,
}

impl Scope {
    /// A failed child raises at its owner's next checkpoint, unless a supervisor takes it as a value.
    fn raises_failure(&self) -> bool {
        self.failure.is_some() && self.domain.is_none()
    }

    fn record(&mut self, failure: Box<Panic>, contained: bool) {
        if let Some(first) = &mut self.failure {
            attach_failure(first, *failure);
        } else {
            self.contained = contained;
            self.failure = Some(failure);
        }
    }

    /// What an owner that leaves this scope without its failure reports of it.
    pub(super) fn undelivered(&mut self) -> Option<Box<Panic>> {
        self.failure.take().filter(|_| !self.contained)
    }

    pub(super) fn living_children(&self) -> Vec<TaskKey> {
        self.children.iter().flatten().copied().collect()
    }
}

enum Delivery {
    Clear,
    Raise(usize),
    Hold(usize),
}

impl Vm<'_> {
    pub(super) fn start_task(&mut self, thunk: Value, site: Site) -> Trap<Value> {
        if !self.dirty.is_empty() {
            return Err(self.callback_parked(site));
        }
        let handle = Heap::<RefCell<TaskResult>>::reserve(&self.memory, self.current_key(), 0)
            .map_err(|refusal| self.allocation_failure(refusal, site))?
            .fill(RefCell::new(TaskResult::Cancelled));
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
        let holds_resource = self
            .frames
            .last()
            .is_some_and(|frame| self.result_holds_resource(frame.body, frame.pc.wrapping_sub(1)));
        self.register_task(body, captures, handle.clone(), holds_resource, site)?;
        Ok(Value::Task(handle))
    }

    pub(super) fn result_holds_resource(&self, body: BodyId, pc: usize) -> bool {
        self.program
            .body(body)
            .result_ownership
            .get(pc)
            .is_some_and(|class| class.holds_resource())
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
            Ok(permit) => {
                let ownership = CallOwnership::Guest(permit);
                let trace_bytes = self.stack.len().saturating_mul(size_of::<StackEntry>());
                let bytes = size_of::<Task>()
                    .saturating_add(size_of::<PendingTask>())
                    .saturating_add(trace_bytes)
                    .saturating_add(2 * size_of::<Option<TaskKey>>());
                let scope_bytes = 2 * size_of::<ScopeResult>();
                match self.memory.reserve(key, bytes).and_then(|record| {
                    self.memory
                        .reserve(key, scope_bytes)
                        .map(|scope_record| (record, scope_record))
                }) {
                    Ok((record, scope_record)) => Ok(PreparedTask {
                        key,
                        record,
                        scope_record,
                        depth,
                        ownership,
                    }),
                    Err(refusal) => {
                        ownership.retire(&mut depth);
                        self.tasks.retire(key.slot as usize);
                        Err(self.allocation_failure(refusal, site))
                    }
                }
            }
            Err(refusal) => {
                self.tasks.retire(key.slot as usize);
                let mut failure = self.depth_failure(refusal, key, body, site.into());
                failure.unwind_module = site.module;
                failure.unwind_span = site.span;
                Err(failure)
            }
        }
    }

    pub(super) fn task_slot(&mut self) -> TaskKey {
        self.tasks.allocate()
    }

    pub(super) fn register_task_state(
        &mut self,
        prepared: PreparedTask,
        state: TaskState,
        handle: SchedulerTaskHandle,
        holds_resource: bool,
    ) {
        let PreparedTask {
            key,
            record,
            scope_record,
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
        let cancelling = self.global_exit.is_some() || self.scope(scope).failure.is_some();
        handle.set_running(key);
        self.tasks[id] = Some(Task {
            key,
            _record: Some(record),
            depth,
            entry: Some(ownership),
            heap: TaskContext::new(TaskActivation::Inactive),
            state,
            scope: Some(scope),
            open: Vec::new(),
            detached: VecDeque::new(),
            joiners: VecDeque::new(),
            child_slot: 0,
            resume: None,
            pending_op: None,
            observation_wait: 0,
            handle: handle.clone(),
            cancelling,
            deadlocked: false,
            stalled: false,
        });
        let entry = self.scope_mut(scope);
        entry.results.keep_result(ScopeResult {
            handle,
            record: scope_record,
            holds_resource,
        });
        entry.children.push(Some(key));
        let slot = entry.children.len() - 1;
        entry.live += 1;
        self.task_mut(id).child_slot = slot;
        debug_assert_eq!(self.current, parent);
        self.enqueue_ready(id);
    }

    pub(super) fn enter_task(
        &mut self,
        body: BodyId,
        captures: Vec<Capture>,
        site: Site,
    ) -> Trap<()> {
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
        let permit = self.admit_frame(body, captures.len(), Ok(ownership), site.into(), &[]);
        if permit.is_ok() {
            self.fuel = self.fuel.saturating_sub(1);
        }
        self.push_owned_frame(body, Vec::new(), captures, ret, site, permit)
    }

    pub(super) fn open_scope(&mut self, site: Site) {
        let frame = self.frames.len() - 1;
        let scope = Scope {
            owner: self.current_key(),
            frame,
            entry: self.program.cleanups[self.frames[frame].plan as usize]
                .entries
                .iter()
                .map(|drop| drop.slot)
                .collect(),
            children: Vec::new(),
            retired: 0,
            live: 0,
            failure: None,
            contained: false,
            results: ScopeResults::default(),
            domain: None,
            site,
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

    /// Leaves the innermost scope once its tasks finish and closes the results no join took, or parks the
    /// task, which will run the op again.
    pub(super) fn close_scope(&mut self, site: Site) -> Trap<Option<Value>> {
        if !self.passes_checkpoint(site)? {
            return Ok(None);
        }
        let current = self.current;
        let scope = *self.task(current).open.last().expect("a scope to close");
        if self.scope(scope).live > 0 {
            self.retry();
            self.park(Some(WaitReason::Scope(scope)), site)?;
            return Ok(None);
        }
        self.leave_scope(scope);
        self.begin_retirement(self.frames.len() - 1, site)
            .unwrap_or(Ok(None))
    }

    /// Leaves the quiescent innermost scope, retiring the results no join took.
    pub(super) fn leave_scope(&mut self, scope: usize) {
        self.task_mut(self.current).open.pop();
        let results = self.scope_mut(scope).results.exit_results();
        retire_results(results);
        self.free_scope(scope);
    }

    /// Delivers what the current task takes at a checkpoint, or answers the failed scope that holds it there.
    pub(super) fn checkpoint(&mut self, site: Site) -> Trap<Option<usize>> {
        if !self.dirty.is_empty() {
            return Ok(None);
        }
        if std::mem::take(&mut self.task_mut(self.current).deadlocked) {
            return Err(self.deadlock(site));
        }
        let anchor = self.frames.last().and_then(|frame| frame.observed_anchor);
        if self.cancellation_checkpoint(site, anchor) {
            return Err(self.cancellation(site));
        }
        self.scope_failure(site, anchor)
    }

    /// The checkpoint of an op; `false` means the task parked and the op will run again.
    pub(super) fn passes_checkpoint(&mut self, site: Site) -> Trap<bool> {
        let Some(scope) = self.checkpoint(site)? else {
            return Ok(true);
        };
        self.retry();
        self.park(Some(WaitReason::ScopeFailure(scope)), site)?;
        Ok(false)
    }

    /// Makes the next function entry or back-edge a checkpoint when a scope failed out of reach and is now in it.
    pub(super) fn make_checkpoint_due(&mut self) {
        if self.fuel > 0
            && self.checkpoint_due.is_none()
            && !matches!(self.delivery(), Delivery::Clear)
        {
            self.checkpoint_due = Some(self.fuel - 1);
            self.fuel = 1;
        }
    }

    /// What `[R-CHILD-FAIL]` gives the current task at a checkpoint.
    fn delivery(&self) -> Delivery {
        let mut failed = reach(
            &self.task(self.current).open,
            self.unwind.as_ref(),
            &self.frames,
        )
        .iter()
        .copied()
        .filter(|scope| self.scope(*scope).raises_failure());
        let Some(outermost) = failed.clone().next() else {
            return Delivery::Clear;
        };
        failed
            .find(|scope| self.scope(*scope).live == 0)
            .map_or(Delivery::Hold(outermost), Delivery::Raise)
    }

    /// Raises the scope failure this checkpoint delivers, or answers the scope that holds the task.
    pub(super) fn scope_failure(
        &mut self,
        site: Site,
        anchor: Option<crate::coverage::CodeAnchor>,
    ) -> Trap<Option<usize>> {
        use wizexec::runtime::observations::{Checkpoint, Kind};
        let delivery = self.delivery();
        let (checkpoint, outcome) = match delivery {
            Delivery::Clear => (Checkpoint::Clear, Outcome::Clear),
            Delivery::Raise(_) => (Checkpoint::Delivered, Outcome::Failed),
            Delivery::Hold(_) => (Checkpoint::Deferred, Outcome::Deferred),
        };
        self.observe_transition(
            self.current_key(),
            Kind::ScopeFailureCheckpoint {
                outcome: checkpoint,
            },
            Some(site),
        );
        if let (Some(collector), Some(anchor)) = (&mut self.coverage, anchor) {
            collector.observe(
                anchor,
                wizir::code::FailureSiteKind::ChildTaskFailure,
                Phase::Boundary,
                outcome,
            );
        }
        match delivery {
            Delivery::Clear => Ok(None),
            Delivery::Hold(scope) => Ok(Some(scope)),
            Delivery::Raise(scope) => {
                let mut failure = self
                    .scope_mut(scope)
                    .failure
                    .take()
                    .expect("a failed scope stores its failure");
                failure.unwind_module = site.module;
                failure.unwind_span = site.span;
                Err(failure)
            }
        }
    }

    pub(super) fn finish_task(&mut self, value: Value, site: Site) -> Trap<()> {
        self.complete_task(value);
        self.schedule(site)
    }

    pub(super) fn complete_task(&mut self, value: Value) {
        self.observe_crossing(CrossingSite::Result, &value, 1);
        self.task(self.current).handle.set_done(value);
        self.retire_child();
    }

    fn retire_child(&mut self) {
        let id = self.current;
        let key = self.current_key();
        debug_assert!(
            self.task(id).open.is_empty() && self.task(id).detached.is_empty(),
            "the child unwound its scopes"
        );
        self.regs.clear();
        self.stack = Rc::new(Vec::new());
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
        if let Some(exit) = &mut self.global_exit {
            exit.retire(key, *panic);
        } else {
            let scope = self.task(id).scope.expect("a spawned task has a scope");
            // A cancelled child is no failure of its scope; only what its cleanup raised is.
            let entry = self.scope_mut(scope);
            let first = entry.failure.is_none();
            let failed = if panic.cause.is_cancellation() {
                let failed = !panic.suppressed.is_empty();
                for failure in panic.suppressed {
                    entry.record(Box::new(failure), false);
                }
                failed
            } else {
                let contained = entry.domain.is_some() && is_contained(&panic);
                entry.record(panic, contained);
                true
            };
            if first && failed {
                for child in self.scope(scope).living_children() {
                    if child != key {
                        self.cancel_task(child);
                    }
                }
                let owner = self.scope(scope).owner;
                self.hold_owner(owner, scope);
            }
        }
        self.task(id).handle.set_cancelled();
        self.retire_child();
        self.schedule(site)
    }

    pub(super) fn cancel_task(&mut self, key: TaskKey) {
        let mut pending = vec![key];
        while let Some(key) = pending.pop() {
            if self
                .global_exit
                .as_ref()
                .is_some_and(|exit| exit.initiated_by(key))
            {
                continue;
            }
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
            if !self.keeps_host_wait(key) {
                self.abandon_wait(key);
            }
            for scope in scopes.into_iter().rev() {
                let children = self.scope(scope).living_children();
                pending.extend(children.into_iter().rev());
            }
        }
    }

    /// `[R-CANCEL-TASK]`: a handle's task that has not retired is cancelled; any other is left as it is.
    pub(super) fn cancel_handle(&mut self, handle: &Value, site: Site) {
        let Value::Task(handle) = handle else {
            unreachable!("cancel takes a task")
        };
        let TaskResult::Running(target) = *handle.borrow() else {
            return;
        };
        self.observe_transition(
            self.current_key(),
            wizexec::runtime::observations::Kind::Cancelled {
                target: wizexec::runtime::observations::Task {
                    slot: target.slot,
                    generation: target.generation,
                },
            },
            Some(site),
        );
        self.cancel_task(target);
    }

    /// A parked task made ready without what it waits for; `false` when it was not parked.
    pub(super) fn abandon_wait(&mut self, key: TaskKey) -> bool {
        let state = {
            let task = self.task_by_key_mut(key).expect("the task stays live");
            std::mem::replace(&mut task.state, TaskState::Running)
        };
        let (state, old_wait) = match state {
            TaskState::Blocked(saved, reason) => (TaskState::Ready(saved), Some(reason)),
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

    pub(super) fn request_termination(&mut self, primary: Box<Panic>, initiator: Option<TaskKey>) {
        debug_assert!(self.global_exit.is_none());
        self.global_exit = Some(wizexec::scheduler::Termination::new(primary, initiator));
        let live: Vec<_> = self.tasks.iter().flatten().map(|task| task.key).collect();
        for key in live {
            self.cancel_task(key);
        }
    }

    /// `[R-UNWIND]`: a signal first cancels the children of the scopes it leaves, which are those opened
    /// since the cleanup it was raised in began: one the frames below `frame` run, or the unwind outside it.
    pub(super) fn cancel_left_children(&mut self, outer: Option<usize>, frame: usize) {
        let floor = shield_floor(outer, &self.frames[..frame]).unwrap_or(0);
        let scopes = self.task(self.current).open[floor..].to_vec();
        for scope in scopes {
            for child in self.scope(scope).living_children() {
                self.cancel_task(child);
            }
        }
    }

    fn register_task(
        &mut self,
        body: BodyId,
        captures: Vec<Capture>,
        handle: Heap<RefCell<TaskResult>>,
        holds_resource: bool,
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
            holds_resource,
        );
        Ok(())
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
        debug_assert!(!self.ready.contains(id));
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
        task.heap.finish();
        // Pay a budget here too, so the queue drains at the rate tasks retire.
        drain_deferred(DEFERRED_DROP_BUDGET);
        self.tasks.retire(id);
    }

    /// Nothing is raised inside a cleanup, so a task there waits for its host operation's completion.
    fn keeps_host_wait(&self, key: TaskKey) -> bool {
        self.task_by_key(key).is_some_and(|task| {
            matches!(&task.state, TaskState::Blocked(saved, WaitReason::Host(_))
                if shield_floor(saved.unwind.as_ref().map(Unwind::shield), &saved.frames).is_some())
        })
    }

    /// `[R-CHILD-FAIL]`: a failed scope within its owner's reach takes the owner from its wait or `ready`.
    fn hold_owner(&mut self, key: TaskKey, scope: usize) {
        if !self.scope(scope).raises_failure() {
            return;
        }
        let task = self.task_by_key_mut(key).expect("a scope's owner is live");
        match &task.state {
            TaskState::Blocked(_, WaitReason::ScopeFailure(_)) => return,
            TaskState::Ready(saved) | TaskState::Blocked(saved, _)
                if reach(&task.open, saved.unwind.as_ref(), &saved.frames).contains(&scope) => {}
            _ => return,
        }
        // A resume already delivered stays: the owner wakes into the failure at the same operation.
        let (saved, wait) = match std::mem::replace(&mut task.state, TaskState::Running) {
            TaskState::Ready(saved) => (saved, None),
            TaskState::Blocked(saved, reason) => (saved, Some(reason)),
            TaskState::Running | TaskState::ReadyStart(_) => {
                unreachable!("the owner is ready or parked")
            }
        };
        task.state = TaskState::Blocked(saved, WaitReason::ScopeFailure(scope));
        if let Some(reason) = wait {
            self.leave_wait(key, &reason);
        } else {
            self.remove_ready(key.slot as usize);
        }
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

/// The count of scopes the innermost running cleanup found open, or `None` when no cleanup runs.
fn shield_floor(unwind: Option<usize>, frames: &[Frame]) -> Option<usize> {
    unwind.max(
        frames
            .iter()
            .rev()
            .find_map(|frame| frame.cleanup.as_ref().map(|cleanup| cleanup.shield_depth)),
    )
}

/// The scopes of `open` a failure can be delivered from: those opened since the innermost running cleanup began.
fn reach<'open>(open: &'open [usize], unwind: Option<&Unwind>, frames: &[Frame]) -> &'open [usize] {
    &open[shield_floor(unwind.map(Unwind::shield), frames).unwrap_or(0)..]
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
