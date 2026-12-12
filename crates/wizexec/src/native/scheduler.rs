use std::cell::RefCell;
use std::collections::BTreeMap;

use wizir::code::{BodyId, Reg};
use wizir::ids::ModuleId;
use wizir::span::Span;

use crate::execution::{CallAdmission, CallDepth, CallOwnership, FUEL, FailureCause, TaskKey};
use crate::interp::Panic;
use crate::interp::builtins::{Host, Prepared, WaitKind};
use crate::interp::heap::{
    DomainLayout, RunningMachine, TaskActivation, TaskContext, deactivate_task, retirements_pending,
};
use crate::interp::value::{
    ChanSender, ChanState, ClosureValue, Heap, TaskResult, Value, drain_deferred,
};
use crate::runtime::host::{Completion, HostSignal, OpId, signals};
use crate::scheduler::channels::{self, Operation, SendTo};
use crate::scheduler::{
    Ready, ScopeResult, ScopeResults, TaskHandle, TaskSlots, fault_value, is_contained,
    restart_limit,
};

use super::cleanup::{NativeExecution, NativeExecutionStep};
use super::{CompiledProgram, NativeChunk, NativeHost, NativeSchedule, NativeState};

const DEFERRED_BUDGET: usize = 256;
const DEADLOCK: &str = "every task is blocked: the program cannot make progress";

type Outcome = Result<Value, Box<Panic>>;
type TaskCell = Heap<RefCell<TaskResult>>;
type Channel = Heap<RefCell<ChanState>>;

#[derive(Clone, Copy)]
struct Parent {
    owner: TaskKey,
    scope: usize,
    child: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Wait {
    Join(TaskKey),
    Scope(usize),
    UnwindScope(usize),
    Send(u64, Reg),
    Receive(u64),
    Host(OpId),
}

enum Reply {
    Sent(u64),
    Received(u64, Option<Value>),
}

#[derive(Default)]
struct Scope {
    key: usize,
    children: BTreeMap<u64, TaskKey>,
    next: u64,
    results: ScopeResults,
    failure: Option<Box<Panic>>,
    domain: Option<Domain>,
    shielded: bool,
    cleanup_failed: bool,
}

struct Domain {
    restart: Option<Heap<ClosureValue>>,
    limit: u32,
    restarts: u32,
    handle: TaskCell,
}

struct Task {
    key: TaskKey,
    execution: NativeExecution,
    depth: CallDepth,
    admission: CallOwnership,
    fuel: u32,
    heap: TaskContext,
    parent: Option<Parent>,
    handle: Option<TaskCell>,
    scopes: Vec<Scope>,
    detached: BTreeMap<usize, (Scope, (ModuleId, Span))>,
    next_scope: usize,
    finishing: Option<Outcome>,
    wait: Option<Wait>,
    channel: Option<Channel>,
    reply: Option<Reply>,
    host_wait: Option<OpId>,
    completion: Option<Completion>,
    cancelling: bool,
    stalled: bool,
}

impl Task {
    fn clear_wait(&mut self) {
        let wait = self.wait.take();
        if let Some(channel) = self.channel.take() {
            let mut state = channel.borrow_mut();
            match wait {
                Some(Wait::Send(..)) => state.senders.retain(|sender| sender.task != self.key),
                Some(Wait::Receive(_)) => state.receivers.retain(|&receiver| receiver != self.key),
                _ => unreachable!("a parked channel belongs to its waiting operation"),
            }
        }
    }

    fn site(&self, host: &dyn NativeHost) -> (BodyId, u32, ModuleId, Span) {
        let (id, pc) = self.execution.state().current();
        let body = host.program().body(id);
        (
            id,
            pc,
            body.module,
            body.spans.get(pc as usize).copied().unwrap_or(body.span),
        )
    }

    fn failure(&self, host: &dyn NativeHost, cause: FailureCause, message: &str) -> Box<Panic> {
        let (_, _, module, span) = self.site(host);
        Box::new(Panic::new(
            message.into(),
            cause,
            module,
            span,
            self.execution.trace(host.program()),
        ))
    }

    fn fail_handoff(&mut self, host: &mut dyn NativeHost, failure: Box<Panic>) {
        let received = match self.reply.take() {
            Some(Reply::Received(_, received)) => received,
            _ => None,
        };
        self.execution.fail_delivery(host, failure, received);
    }

    fn scope_mut(&mut self, key: usize) -> &mut Scope {
        if let Some(scope) = self.scopes.iter_mut().rev().find(|scope| scope.key == key) {
            return scope;
        }
        &mut self
            .detached
            .get_mut(&key)
            .expect("a child has a live scope")
            .0
    }
}

struct Scheduler<'run> {
    native: &'run CompiledProgram,
    host: &'run mut dyn NativeHost,
    tasks: TaskSlots<Task>,
    ready: Ready,
    host_ops: BTreeMap<OpId, TaskKey>,
    next_channel: u64,
    global_exit: Option<Termination>,
    global_suppressed: Vec<Panic>,
}

struct Termination {
    initiator: Option<TaskKey>,
    primary: Box<Panic>,
}

enum Progress {
    Continue,
    Resume,
    Park(Wait),
    Fail(Box<Panic>),
}

/// Runs the compiled root and every task it owns. Only compiled continuations enter the queue.
pub fn run(
    native: &CompiledProgram,
    host: &mut dyn NativeHost,
    execution: NativeExecution,
    admission: CallOwnership,
) -> Result<Outcome, String> {
    let _running = RunningMachine::new(DomainLayout::for_world(&host.program().world));
    let profile = host.depth().profile();
    let root = Task {
        key: TaskKey::ROOT,
        execution,
        depth: std::mem::replace(host.depth(), CallDepth::new(profile)),
        admission,
        fuel: FUEL,
        heap: TaskContext::new(TaskActivation::Inactive),
        parent: None,
        handle: None,
        scopes: Vec::new(),
        detached: BTreeMap::new(),
        next_scope: 0,
        finishing: None,
        wait: None,
        channel: None,
        reply: None,
        host_wait: None,
        completion: None,
        cancelling: false,
        stalled: false,
    };
    Scheduler {
        native,
        host,
        tasks: TaskSlots::new(root),
        ready: Ready::default(),
        host_ops: BTreeMap::new(),
        next_channel: 0,
        global_exit: None,
        global_suppressed: Vec::new(),
    }
    .run()
}

impl Scheduler<'_> {
    fn run(&mut self) -> Result<Outcome, String> {
        let mut slot = 0;
        loop {
            let mut task = self.tasks[slot]
                .take()
                .expect("a ready native task is live");
            task.heap.activate();
            std::mem::swap(self.host.depth(), &mut task.depth);
            let outcome = self.turn(&mut task)?;
            std::mem::swap(self.host.depth(), &mut task.depth);
            drain_deferred(DEFERRED_BUDGET);
            deactivate_task();
            if let Some(outcome) = outcome {
                if let Some(outcome) = self.retire(task, outcome) {
                    return Ok(outcome);
                }
            } else {
                if task.wait.is_none() {
                    self.ready.enqueue(slot);
                }
                self.tasks[slot] = Some(task);
            }
            slot = self.next_ready();
        }
    }

    fn next_ready(&mut self) -> usize {
        loop {
            self.signal();
            let idle = self.ready.is_empty();
            let mut completed = false;
            if !self.host_ops.is_empty() {
                let completions = self.host.driver().complete(idle);
                completed = !completions.is_empty();
                for completion in completions {
                    let Some(key) = self.host_ops.remove(&completion.op) else {
                        completion.discard(self.host.driver());
                        continue;
                    };
                    let task = self
                        .tasks
                        .get_task_mut(key)
                        .expect("a host wait has a live task");
                    assert!(task.wait == Some(Wait::Host(completion.op)));
                    task.completion = Some(completion);
                    self.ready.enqueue(key.slot as usize);
                }
                if idle && !completed && self.signal() {
                    continue;
                }
            }
            if let Some(next) = self.ready.next(self.host.driver()) {
                return next;
            }
            if !completed {
                return self.resume_stalled();
            }
        }
    }

    fn abandon_host(&mut self, task: &mut Task) {
        let Some(op) = task.host_wait.take() else {
            return;
        };
        if self.host_ops.remove(&op).is_some() {
            self.host.driver().abandon(op);
        }
        if let Some(completion) = task.completion.take() {
            completion.discard(self.host.driver());
        }
    }

    fn resume_stalled(&mut self) -> usize {
        let owners = self
            .tasks
            .iter()
            .skip(1)
            .flatten()
            .filter(|task| matches!(task.wait, Some(Wait::UnwindScope(_))))
            .map(|task| task.key)
            .collect::<Vec<_>>();
        let mut ancestors = vec![false; self.tasks.len()];
        for &owner in &owners {
            let mut at = owner;
            while let Some(parent) = self.tasks.get_task(at).and_then(|task| task.parent) {
                at = parent.owner;
                if std::mem::replace(&mut ancestors[at.slot as usize], true) {
                    break;
                }
            }
        }
        let key = owners
            .into_iter()
            .find(|owner| !ancestors[owner.slot as usize])
            .unwrap_or(TaskKey::ROOT);
        self.tasks
            .get_task_mut(key)
            .expect("an owner stays live while it waits")
            .stalled = true;
        self.ready.enqueue(key.slot as usize);
        self.ready
            .next(self.host.driver())
            .expect("the stalled owner can run")
    }

    fn signal(&mut self) -> bool {
        let Some(signal) = self.host.driver().signal() else {
            return false;
        };
        for task in self.tasks.iter_mut().flatten() {
            task.stalled = false;
        }
        if signal == HostSignal::Interrupt && self.global_exit.is_none() {
            let code = signals::INTERRUPT_EXIT;
            self.host.driver().request_exit(code);
            let root = self.tasks[0]
                .as_ref()
                .expect("a signal interrupts a live root");
            let program = self.host.program();
            let ((module, span), stack) =
                root.execution.current_site(program).unwrap_or_else(|| {
                    let main = program.main.as_ref().expect("the executable has a main");
                    let body = program.body(program.fns[main.function.0 as usize]);
                    ((body.module, body.span), Vec::new())
                });
            let failure = Box::new(Panic::new(
                "interrupted".into(),
                FailureCause::Termination(code),
                module,
                span,
                stack,
            ));
            self.begin_termination(failure, None);
        } else {
            self.cancel(TaskKey::ROOT);
        }
        true
    }

    fn turn(&mut self, task: &mut Task) -> Result<Option<Outcome>, String> {
        task.clear_wait();
        if let Some(outcome) = task.finishing.take() {
            return Ok(self.finish_detached(task, outcome));
        }
        self.checkpoint(task);
        loop {
            let progress = match task
                .execution
                .step(self.native, self.host, task.key, task.fuel)?
            {
                NativeExecutionStep::Returned(value) => {
                    return Ok(self.finish_detached(task, Ok(value)));
                }
                NativeExecutionStep::Failed(failure) => {
                    return Ok(self.finish_detached(task, Err(failure)));
                }
                NativeExecutionStep::Terminating(failure, remaining) => {
                    task.fuel = remaining;
                    if self.global_exit.is_none() {
                        self.begin_termination(failure, Some(task));
                    }
                    continue;
                }
                NativeExecutionStep::Checkpoint(remaining) => {
                    task.fuel = remaining;
                    self.checkpoint(task);
                    continue;
                }
                NativeExecutionStep::RetireScope { scope, site } => {
                    self.unwind_scope(task, scope, site)
                }
                NativeExecutionStep::Suspended(NativeChunk::Yielded, _) => {
                    task.fuel = FUEL;
                    return Ok(None);
                }
                NativeExecutionStep::Suspended(chunk, remaining) => {
                    task.fuel = remaining;
                    if retirements_pending() {
                        task.execution.retire_pending(self.host);
                        continue;
                    }
                    if self.checkpoint(task) {
                        continue;
                    }
                    match chunk {
                        NativeChunk::Spawn { dst, src } => self.spawn(task, dst, src)?,
                        NativeChunk::Schedule(request) => self.schedule(task, request)?,
                        NativeChunk::VmFallback | NativeChunk::GuardFailed => {
                            Progress::Fail(task.failure(
                                self.host,
                                FailureCause::Panic,
                                "compiled code tried to enter the bytecode VM",
                            ))
                        }
                        _ => {
                            return Err(
                                "native execution exposed an internal continuation event".into()
                            );
                        }
                    }
                }
            };
            match progress {
                Progress::Continue => {
                    task.stalled = false;
                    let (_, pc) = task.execution.state().current();
                    task.execution.state_mut().resume_spawn(pc + 1);
                }
                Progress::Resume => {}
                Progress::Park(wait) => {
                    task.wait = Some(wait);
                    if std::mem::take(&mut task.stalled) {
                        let failure = task.failure(self.host, FailureCause::Deadlock, DEADLOCK);
                        task.clear_wait();
                        self.abandon_host(task);
                        task.fail_handoff(self.host, failure);
                        continue;
                    }
                    return Ok(None);
                }
                Progress::Fail(failure) => {
                    task.stalled = false;
                    task.execution.fail_preserving_stack(self.host, failure);
                }
            }
        }
    }

    fn checkpoint(&mut self, task: &mut Task) -> bool {
        if task.cancelling && !task.execution.closing() {
            let failure = task.failure(self.host, FailureCause::Cancellation, "task cancelled");
            self.abandon_host(task);
            task.fail_handoff(self.host, failure);
        } else if let Some(failed) = task.scopes.iter_mut().find(|scope| {
            scope.failure.is_some()
                && scope.domain.is_none()
                && task.execution.has_active_scope(scope.key)
        }) {
            let mut failure = failed.failure.take().expect("a failed scope");
            let (_, _, module, span) = task.site(self.host);
            failure.unwind_module = module;
            failure.unwind_span = span;
            self.abandon_host(task);
            task.fail_handoff(self.host, failure);
        } else {
            return false;
        }
        true
    }

    fn open_scope(&self, task: &mut Task) -> usize {
        let scope = task.next_scope;
        task.next_scope = scope
            .checked_add(1)
            .expect("scope identities are exhausted");
        task.execution.open_scope(scope, self.host.program());
        task.scopes.push(Scope {
            key: scope,
            shielded: task.execution.closing(),
            ..Scope::default()
        });
        scope
    }

    fn unwind_scope(&mut self, task: &mut Task, key: usize, site: (ModuleId, Span)) -> Progress {
        let scope = task.scopes.last().expect("an unwinding native scope");
        assert_eq!(scope.key, key, "scope retirement is lexical");
        let live = !scope.children.is_empty();
        if live && !task.stalled {
            for &child in scope.children.values() {
                self.cancel(child);
            }
            return Progress::Park(Wait::UnwindScope(key));
        }
        let mut scope = task.scopes.pop().expect("an unwinding native scope");
        let failure = scope.failure.take().filter(|failure| {
            scope.domain.is_none() || scope.cleanup_failed || !is_contained(failure)
        });
        let values = if live {
            task.stalled = false;
            task.execution.suppress_deadlock(site, DEADLOCK);
            let finished = scope.results.finished_results();
            task.detached.insert(key, (scope, site));
            finished
        } else {
            scope.results.exit_results()
        };
        task.execution.settle_scope(key, values, failure, self.host);
        Progress::Resume
    }

    fn finish_detached(&mut self, task: &mut Task, mut outcome: Outcome) -> Option<Outcome> {
        while let Some((&key, (scope, _))) = task.detached.last_key_value() {
            let live = !scope.children.is_empty();
            if live && !task.stalled && (!self.ready.is_empty() || !self.host_ops.is_empty()) {
                task.finishing = Some(outcome);
                task.wait = Some(Wait::UnwindScope(key));
                return None;
            }
            task.stalled = false;
            let (_, (mut scope, site)) = task.detached.pop_last().expect("a detached scope");
            if let Some(failure) = scope.failure.take()
                && (scope.domain.is_none() || scope.cleanup_failed || !is_contained(&failure))
            {
                match &mut outcome {
                    Ok(_) => outcome = Err(failure),
                    Err(primary) => primary.suppress(*failure),
                }
            }
            let values = if live {
                let values = scope.results.finished_results();
                if let Some(parent) = task.parent {
                    self.reparent_children(parent, scope);
                }
                values
            } else {
                scope.results.exit_results()
            };
            outcome = task
                .execution
                .retire_finished(outcome, values, site, self.host)?;
        }
        Some(outcome)
    }

    fn reparent_children(&mut self, parent: Parent, mut detached: Scope) {
        let scope = self
            .tasks
            .get_task_mut(parent.owner)
            .expect("the retiring task still has a parent")
            .scope_mut(parent.scope);
        let mut reparented = Vec::with_capacity(detached.children.len());
        for key in detached.children.into_values() {
            let child = scope.next;
            scope.next = child
                .checked_add(1)
                .expect("a scope's spawn count fits u64");
            scope.children.insert(child, key);
            reparented.push((key, child));
        }
        for result in detached.results.take() {
            scope.results.keep_result(result);
        }
        for (key, child) in reparented {
            self.tasks
                .get_task_mut(key)
                .expect("an inherited child is live")
                .parent = Some(Parent { child, ..parent });
        }
    }

    fn schedule(&mut self, task: &mut Task, request: NativeSchedule) -> Result<Progress, String> {
        match request {
            NativeSchedule::ScopeEnter => {
                self.open_scope(task);
            }
            NativeSchedule::ScopeExit => {
                let scope = task
                    .scopes
                    .last_mut()
                    .ok_or("native scope exit has no entry")?;
                let key = scope.key;
                if !scope.children.is_empty() {
                    return Ok(Progress::Park(Wait::Scope(key)));
                }
                let values = scope.results.exit_results();
                task.scopes.pop();
                task.execution.exit_scope(key, values, self.host);
                return Ok(Progress::Resume);
            }
            NativeSchedule::Join { dst, handle } => return self.join(task, dst, handle),
            NativeSchedule::Supervise {
                dst,
                closure,
                policy,
            } => return self.supervise(task, dst, closure, policy),
            NativeSchedule::Channel { op, dst, start } => {
                return self.channel(task, op, dst, start);
            }
            NativeSchedule::HostWait {
                kind,
                dst,
                start,
                count,
            } => {
                return self.host_wait(task, kind, dst, start, count);
            }
        }
        Ok(Progress::Continue)
    }

    fn spawn(&mut self, parent: &mut Task, dst: Reg, src: Reg) -> Result<Progress, String> {
        let (body, pc, _, _) = parent.site(self.host);
        let linear = self.host.program().body(body).result_ownership[pc as usize].is_linear();
        let state = parent.execution.state_mut();
        let Some(Value::Closure(closure)) = state.take_value(src) else {
            return Err("native spawn has no closure".into());
        };
        let spawned = self.native.start_spawned(self.host.program(), closure)?;
        let handle = self.enter_child(parent, spawned, linear)?;
        parent
            .execution
            .state_mut()
            .write_value(dst, Value::Task(handle));
        Ok(Progress::Continue)
    }

    fn enter_child(
        &mut self,
        parent: &mut Task,
        spawned: NativeState,
        linear: bool,
    ) -> Result<TaskCell, String> {
        let scope = parent.scopes.last().ok_or("native spawn has no scope")?.key;
        let key = self.tasks.allocate();
        let mut depth = CallDepth::new(self.host.depth().profile());
        let admission = depth
            .enter(CallAdmission::Guest)
            .expect("the root's profile admits one call");
        let handle = Heap::new(RefCell::new(TaskResult::Running(key)));
        let stack = parent.execution.trace(self.host.program());
        let owner = parent.scope_mut(scope);
        let child = owner.next;
        owner.next = child
            .checked_add(1)
            .expect("a scope's spawn count fits u64");
        owner.children.insert(child, key);
        owner.results.keep_result(ScopeResult {
            handle: TaskHandle::Heap(handle.clone()),
            linear,
        });
        self.tasks[key.slot as usize] = Some(Task {
            key,
            execution: NativeExecution::new(spawned, stack),
            depth,
            admission,
            fuel: FUEL - 1,
            heap: TaskContext::new(TaskActivation::Inactive),
            parent: Some(Parent {
                owner: parent.key,
                scope,
                child,
            }),
            handle: Some(handle.clone()),
            scopes: Vec::new(),
            detached: BTreeMap::new(),
            next_scope: 0,
            finishing: None,
            wait: None,
            channel: None,
            reply: None,
            host_wait: None,
            completion: None,
            cancelling: self.global_exit.is_some(),
            stalled: false,
        });
        self.ready.enqueue(key.slot as usize);
        Ok(handle)
    }

    fn supervise(
        &mut self,
        task: &mut Task,
        dst: Reg,
        closure: Reg,
        policy: Option<Reg>,
    ) -> Result<Progress, String> {
        if let Some(scope) = task.scopes.last()
            && scope.domain.is_some()
        {
            return self.settle_domain(task, dst, scope.key);
        }
        let state = task.execution.state_mut();
        let limit = match policy {
            None => Some(0),
            Some(reg) => state.copy_value(reg).as_ref().and_then(restart_limit),
        };
        let Some(limit) = limit else {
            return Ok(Progress::Fail(task.failure(
                self.host,
                FailureCause::Panic,
                "invalid WIR operand for `supervise`",
            )));
        };
        let Some(Value::Closure(closure)) = state.take_value(closure) else {
            return Err("native supervise has no closure".into());
        };
        if let Some(reg) = policy {
            let _ = state.take_value(reg);
        }
        let (spawned, restart) = if limit == 0 {
            (
                self.native.start_spawned(self.host.program(), closure)?,
                None,
            )
        } else {
            (
                self.native.restart_task(self.host.program(), &closure)?,
                Some(closure),
            )
        };
        let index = self.open_scope(task);
        let handle = self.enter_child(task, spawned, true)?;
        task.scope_mut(index).domain = Some(Domain {
            restart,
            limit,
            restarts: 0,
            handle,
        });
        Ok(Progress::Park(Wait::Scope(index)))
    }

    fn settle_domain(
        &mut self,
        task: &mut Task,
        dst: Reg,
        index: usize,
    ) -> Result<Progress, String> {
        let scope = task.scope_mut(index);
        if !scope.children.is_empty() {
            return Ok(Progress::Park(Wait::Scope(index)));
        }
        let mut domain = scope.domain.take().expect("the supervisor has a domain");
        let (variant, value) = if let Some(mut failure) = scope.failure.take() {
            let (_, _, module, span) = task.site(self.host);
            failure.unwind_module = module;
            failure.unwind_span = span;
            if !is_contained(&failure) {
                return Ok(Progress::Fail(failure));
            }
            if domain.restarts < domain.limit {
                let thunk = domain.restart.as_ref().expect("restart keeps a thunk");
                let next = self.native.restart_task(self.host.program(), thunk)?;
                domain.restarts += 1;
                domain.handle = self.enter_child(task, next, true)?;
                task.scope_mut(index).domain = Some(domain);
                return Ok(Progress::Park(Wait::Scope(index)));
            }
            (
                1,
                fault_value(
                    &failure,
                    domain.restarts,
                    (module, span),
                    &self.host.program().locations,
                    &|text| self.host.redact(text),
                ),
            )
        } else {
            let TaskResult::Done(value) =
                std::mem::replace(&mut *domain.handle.borrow_mut(), TaskResult::Exited)
            else {
                return Ok(Progress::Fail(task.failure(
                    self.host,
                    FailureCause::Cancellation,
                    "task cancelled",
                )));
            };
            (0, value)
        };
        let mut scope = task.scopes.pop().expect("the supervisor has a scope");
        let result = Value::new_enum(self.host.program().world.result, variant, [value]);
        task.execution.state_mut().write_value(dst, result);
        task.execution
            .exit_scope(index, scope.results.exit_results(), self.host);
        Ok(Progress::Resume)
    }

    fn join(&mut self, task: &mut Task, dst: Reg, handle: Reg) -> Result<Progress, String> {
        let Some(Value::Task(cell)) = task.execution.state_mut().copy_value(handle) else {
            return Err("native join has no task handle".into());
        };
        let (body, pc, _, _) = task.site(self.host);
        let linear = self.host.program().body(body).result_ownership[pc as usize].is_linear();
        let value = match &*cell.borrow() {
            TaskResult::Running(key) => return Ok(Progress::Park(Wait::Join(*key))),
            TaskResult::Done(value) if !linear => Some(value.clone()),
            TaskResult::Done(_) => None,
            status => {
                let reason = if matches!(status, TaskResult::Exited) {
                    "joined a task after the scope that started it exited"
                } else {
                    "joined a task that its scope cancelled"
                };
                return Ok(Progress::Fail(task.failure(
                    self.host,
                    FailureCause::Panic,
                    reason,
                )));
            }
        };
        let value = value.unwrap_or_else(|| {
            let TaskResult::Done(value) =
                std::mem::replace(&mut *cell.borrow_mut(), TaskResult::Cancelled)
            else {
                unreachable!("a completed task has a result")
            };
            value
        });
        let state = task.execution.state_mut();
        let _ = state.take_value(handle);
        state.write_value(dst, value);
        Ok(Progress::Continue)
    }

    fn channel(
        &mut self,
        task: &mut Task,
        op: Operation,
        dst: Reg,
        start: Reg,
    ) -> Result<Progress, String> {
        let first = task
            .execution
            .state_mut()
            .copy_value(start)
            .ok_or("a native channel operation has no argument")?;
        let result = match (op, first) {
            (Operation::Open, Value::Int(capacity)) => {
                if capacity < 0 {
                    let message = format!("channel capacity {capacity} is negative");
                    return Ok(Progress::Fail(task.failure(
                        self.host,
                        FailureCause::Panic,
                        &message,
                    )));
                }
                channels::open(&mut self.next_channel, capacity as usize)
            }
            (Operation::Send, Value::Chan(channel)) => {
                match self.send(task, channel, start + 1)? {
                    Progress::Continue => Value::unit(),
                    progress => return Ok(progress),
                }
            }
            (Operation::Receive, Value::Chan(channel)) => {
                let id = channel.borrow().id;
                let value = match task.reply.take() {
                    Some(Reply::Received(reply_id, value)) if reply_id == id => value,
                    None => match self.receive(task, channel, id) {
                        Ok(value) => value,
                        Err(wait) => return Ok(Progress::Park(wait)),
                    },
                    _ => return Err("a native receive resumed with a different reply".into()),
                };
                Value::new_enum(
                    self.host.program().world.option,
                    u32::from(value.is_none()),
                    value,
                )
            }
            (Operation::Close, Value::Chan(channel)) => {
                self.close_channel(&channel);
                Value::unit()
            }
            _ => return Err("invalid native channel argument".into()),
        };
        let state = task.execution.state_mut();
        let _ = state.take_value(start);
        state.write_value(dst, result);
        Ok(Progress::Continue)
    }

    fn host_wait(
        &mut self,
        task: &mut Task,
        kind: WaitKind,
        dst: Reg,
        start: Reg,
        count: Reg,
    ) -> Result<Progress, String> {
        let end = start + count;
        let (_, _, module, span) = task.site(self.host);
        let host: &mut dyn Host = self.host;
        let result = if let Some(completion) = task.completion.take() {
            assert_eq!(task.host_wait.take(), Some(completion.op));
            completion.result
        } else if let Some(op) = task.host_wait {
            return Ok(Progress::Park(Wait::Host(op)));
        } else {
            let state = task.execution.state_mut();
            let args = (start..end)
                .map(|reg| {
                    state
                        .copy_value(reg)
                        .ok_or("a native wait has an empty argument")
                })
                .collect::<Result<Vec<_>, _>>()?;
            match host.begin_wait(kind, &args, module, span) {
                Ok(Prepared::Submit(op)) => {
                    let id = host.driver().submit(op);
                    self.host_ops.insert(id, task.key);
                    task.host_wait = Some(id);
                    return Ok(Progress::Park(Wait::Host(id)));
                }
                Ok(Prepared::Done(result)) => result,
                Err(mut failure) => {
                    failure.stack = task.execution.trace(self.host.program());
                    return Ok(Progress::Fail(failure));
                }
            }
        };
        let state = task.execution.state_mut();
        let args = (start..end)
            .map(|reg| {
                state
                    .take_value(reg)
                    .ok_or("a native wait lost its argument")
            })
            .collect::<Result<Vec<_>, _>>()?;
        match host.end_wait(kind, args, &[], result, module, span) {
            Ok(success) => {
                assert!(success.writeback.is_none() && success.owned.is_empty());
                state.write_value(dst, success.value);
                Ok(Progress::Continue)
            }
            Err(mut failure) => {
                assert!(failure.owned.is_empty());
                failure.panic.stack = task.execution.trace(self.host.program());
                Ok(Progress::Fail(failure.panic))
            }
        }
    }

    fn waiting(&self, key: TaskKey, matches: impl FnOnce(Wait) -> bool) -> bool {
        self.tasks.get_task(key).is_some_and(|task| {
            (!task.cancelling || task.execution.closing()) && task.wait.is_some_and(matches)
        })
    }

    fn wake_channel(&mut self, key: TaskKey, reply: Option<Reply>) {
        let task = self
            .tasks
            .get_task_mut(key)
            .expect("a waiting task is live");
        if let Some(Reply::Sent(id)) = reply {
            let Some(Wait::Send(waiting_id, payload)) = task.wait else {
                unreachable!("a send completes for a parked sender");
            };
            assert_eq!(id, waiting_id);
            // Once the queue hands the value over, cancellation must not close it in the sender.
            let _ = task.execution.state_mut().take_value(payload);
        }
        task.reply = reply;
        self.ready.enqueue(key.slot as usize);
    }

    fn send(&mut self, task: &mut Task, channel: Channel, arg: Reg) -> Result<Progress, String> {
        let id = channel.borrow().id;
        if let Some(reply) = task.reply.take() {
            return match reply {
                Reply::Sent(reply_id) if reply_id == id => Ok(Progress::Continue),
                _ => Err("a native send resumed with a different reply".into()),
            };
        }
        let target = channels::send_to(&mut channel.borrow_mut(), |receiver| {
            self.waiting(receiver, |wait| wait == Wait::Receive(id))
        });
        let state = task.execution.state_mut();
        let value = match target {
            SendTo::Closed => {
                return Ok(Progress::Fail(task.failure(
                    self.host,
                    FailureCause::Panic,
                    "sent on a closed channel",
                )));
            }
            // The parked sender remains responsible for the value until a reader accepts it.
            SendTo::Wait => state.copy_value(arg),
            _ => state.take_value(arg),
        }
        .ok_or("a native send has no value")?;
        match target {
            SendTo::Closed => unreachable!("a closed send cannot transfer its value"),
            SendTo::Receiver(receiver) => {
                self.wake_channel(receiver, Some(Reply::Received(id, Some(value))));
                Ok(Progress::Continue)
            }
            SendTo::Buffer => {
                channel.borrow_mut().queue.push_back(value);
                Ok(Progress::Continue)
            }
            SendTo::Wait => {
                channel.borrow_mut().senders.push_back(ChanSender {
                    task: task.key,
                    value,
                });
                task.channel = Some(channel);
                Ok(Progress::Park(Wait::Send(id, arg)))
            }
        }
    }

    fn receive(
        &mut self,
        task: &mut Task,
        channel: Channel,
        id: u64,
    ) -> Result<Option<Value>, Wait> {
        let channels::Receive {
            mut queued,
            sender,
            closed,
        } = channels::receive_from(&mut channel.borrow_mut(), |sender| {
            self.waiting(
                sender,
                |wait| matches!(wait, Wait::Send(channel, _) if channel == id),
            )
        });
        if let Some(sender) = sender {
            if queued.is_some() {
                channel.borrow_mut().queue.push_back(sender.value);
            } else {
                queued = Some(sender.value);
            }
            self.wake_channel(sender.task, Some(Reply::Sent(id)));
        }
        if queued.is_some() || closed {
            return Ok(queued);
        }
        channel.borrow_mut().receivers.push_back(task.key);
        task.channel = Some(channel);
        Err(Wait::Receive(id))
    }

    fn close_channel(&mut self, channel: &Channel) {
        let id = channel.borrow().id;
        let channels::Closed { receivers, senders } = channels::close(
            &mut channel.borrow_mut(),
            |receiver| self.waiting(receiver, |wait| wait == Wait::Receive(id)),
            |sender| {
                self.waiting(
                    sender,
                    |wait| matches!(wait, Wait::Send(channel, _) if channel == id),
                )
            },
        );
        for (receiver, value) in receivers {
            self.wake_channel(receiver, Some(Reply::Received(id, value)));
        }
        for sender in senders {
            self.wake_channel(sender, None);
        }
    }

    fn begin_termination(&mut self, primary: Box<Panic>, initiator: Option<&Task>) {
        self.global_exit = Some(Termination {
            initiator: initiator.map(|task| task.key),
            primary,
        });
        let live: Vec<_> = self
            .tasks
            .iter()
            .flatten()
            .filter(|task| {
                let Some(parent) = task.parent else {
                    return true;
                };
                let owner = initiator
                    .filter(|owner| owner.key == parent.owner)
                    .or_else(|| self.tasks.get_task(parent.owner))
                    .expect("a child has a live scope owner");
                !owner
                    .scopes
                    .iter()
                    .any(|scope| scope.key == parent.scope && scope.shields_body())
            })
            .map(|task| task.key)
            .collect();
        for key in live {
            self.cancel(key);
        }
    }

    fn cancel(&mut self, key: TaskKey) {
        let mut pending = vec![key];
        while let Some(key) = pending.pop() {
            if self
                .global_exit
                .as_ref()
                .is_some_and(|exit| exit.initiator == Some(key))
            {
                continue;
            }
            let Some(task) = self.tasks.get_task_mut(key) else {
                continue;
            };
            if std::mem::replace(&mut task.cancelling, true) {
                continue;
            }
            pending.extend(
                task.scopes
                    .iter()
                    .rev()
                    .chain(task.detached.values().rev().map(|(scope, _)| scope))
                    .filter(|scope| !scope.shields_body())
                    .flat_map(|scope| scope.children.values().rev().copied()),
            );
            if !(matches!(task.wait, Some(Wait::Host(_))) && task.execution.closing()) {
                self.ready.enqueue(key.slot as usize);
            }
        }
    }

    fn retire(&mut self, mut task: Task, outcome: Outcome) -> Option<Outcome> {
        task.heap.activate();
        self.abandon_host(&mut task);
        assert!(
            task.scopes.is_empty(),
            "every scope retires at its lexical boundary"
        );
        task.admission.retire(&mut task.depth);
        let Some(parent) = task.parent else {
            for op in std::mem::take(&mut self.host_ops).into_keys() {
                self.host.driver().abandon(op);
            }
            for task in self.tasks.iter_mut().flatten() {
                if let Some(completion) = task.completion.take() {
                    completion.discard(self.host.driver());
                }
            }
            return Some(self.root_outcome(outcome));
        };
        let owner = self
            .tasks
            .get_task_mut(parent.owner)
            .expect("a child has a scope owner");
        let wait = owner.wait;
        let scope = owner.scope_mut(parent.scope);
        scope
            .children
            .remove(&parent.child)
            .expect("a child retires from its scope");
        let handle = task.handle.as_ref().expect("a child has a result handle");
        let failed = match outcome {
            Ok(value) => {
                *handle.borrow_mut() = TaskResult::Done(value);
                false
            }
            Err(failure) => {
                *handle.borrow_mut() = TaskResult::Cancelled;
                if let Some(exit) = &mut self.global_exit {
                    if exit.initiator == Some(task.key) {
                        exit.primary.complete_termination(*failure);
                    } else if failure.cause.is_cancellation() {
                        self.global_suppressed.extend(failure.suppressed);
                    } else {
                        self.global_suppressed.push(*failure);
                    }
                    false
                } else if failure.cause.is_cancellation() {
                    let new_failure = !failure.suppressed.is_empty();
                    scope.cleanup_failed |= new_failure;
                    for cleanup in failure.suppressed {
                        scope.record_failure(Box::new(cleanup));
                    }
                    new_failure
                } else if failure.cause.termination().is_some() {
                    false
                } else {
                    scope.record_failure(failure);
                    true
                }
            }
        };
        let wake = failed
            || match wait {
                Some(Wait::Join(key)) => key == task.key,
                Some(Wait::Scope(key) | Wait::UnwindScope(key)) => {
                    key == parent.scope && scope.children.is_empty()
                }
                Some(Wait::Send(..) | Wait::Receive(_) | Wait::Host(_)) | None => false,
            };
        if failed && scope.domain.is_none() {
            let siblings: Vec<_> = scope.children.values().copied().collect();
            for sibling in siblings {
                self.cancel(sibling);
            }
        }
        if wake {
            self.ready.enqueue(parent.owner.slot as usize);
        }
        self.tasks.retire(task.key.slot as usize);
        task.heap.finish();
        None
    }

    fn root_outcome(&mut self, outcome: Outcome) -> Outcome {
        let Some(Termination {
            initiator,
            mut primary,
        }) = self.global_exit.take()
        else {
            return outcome;
        };
        if let Err(failure) = outcome {
            if initiator == Some(TaskKey::ROOT) {
                primary.complete_termination(*failure);
            } else if failure.cause.is_cancellation() {
                self.global_suppressed.extend(failure.suppressed);
            } else {
                self.global_suppressed.push(*failure);
            }
        }
        for cleanup in self.global_suppressed.drain(..) {
            primary.suppress(cleanup);
        }
        Err(primary)
    }
}

impl Scope {
    fn shields_body(&self) -> bool {
        self.shielded && self.domain.is_some()
    }

    fn record_failure(&mut self, failure: Box<Panic>) {
        match &mut self.failure {
            Some(primary) => primary.suppress(*failure),
            None => self.failure = Some(failure),
        }
    }
}
