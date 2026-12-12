use std::cell::RefCell;
use std::collections::BTreeMap;

use wizir::code::{BodyId, Reg};
use wizir::ids::ModuleId;
use wizir::span::Span;

use crate::execution::{CallAdmission, CallDepth, CallOwnership, FUEL, FailureCause, TaskKey};
use crate::interp::Panic;
use crate::interp::heap::{
    DomainLayout, RunningMachine, TaskActivation, TaskContext, deactivate_task, retirements_pending,
};
use crate::interp::value::{
    ChanSender, ChanState, ClosureValue, Heap, TaskResult, Value, drain_deferred,
};
use crate::runtime::host::{HostSignal, signals};
use crate::scheduler::channels::{self, Operation, SendTo};
use crate::scheduler::{
    Ready, ScopeResult, ScopeResults, TaskHandle, TaskSlots, fault_value, is_contained,
    restart_limit,
};

use super::cleanup::{NativeExecution, NativeExecutionStep};
use super::{CompiledProgram, NativeChunk, NativeHost, NativeSchedule, NativeState};

const DEFERRED_BUDGET: usize = 256;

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
    Send(u64, Reg),
    Receive(u64),
}

enum Reply {
    Sent(u64),
    Received(u64, Option<Value>),
}

#[derive(Default)]
struct Scope {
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
    wait: Option<Wait>,
    channel: Option<Channel>,
    reply: Option<Reply>,
    cancelling: bool,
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
}

struct Scheduler<'run> {
    native: &'run CompiledProgram,
    host: &'run mut dyn NativeHost,
    tasks: TaskSlots<Task>,
    ready: Ready,
    next_channel: u64,
    termination: Option<Box<Panic>>,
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
        wait: None,
        channel: None,
        reply: None,
        cancelling: false,
    };
    Scheduler {
        native,
        host,
        tasks: TaskSlots::new(root),
        ready: Ready::default(),
        next_channel: 0,
        termination: None,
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
            self.signal();
            slot = if let Some(next) = self.ready.next(self.host.driver()) {
                next
            } else {
                let root = self.tasks[0]
                    .as_ref()
                    .expect("a root waits for its children");
                if root.execution.closing() {
                    return Err("a compiled task's cleanup cannot make progress".into());
                }
                self.termination = Some(root.failure(
                    self.host,
                    FailureCause::Deadlock,
                    "every task is blocked: the program cannot make progress",
                ));
                self.cancel(TaskKey::ROOT);
                self.ready
                    .next(self.host.driver())
                    .ok_or("a cancelled task cannot retire")?
            };
        }
    }

    fn signal(&mut self) {
        let Some(signal) = self.host.driver().signal() else {
            return;
        };
        if signal == HostSignal::Interrupt {
            self.host.driver().request_exit(signals::INTERRUPT_EXIT);
        }
        if let Some(root) = self.tasks[0]
            .as_ref()
            .filter(|root| !root.execution.closing())
        {
            let failure = match signal {
                HostSignal::Interrupt => {
                    let code = signals::INTERRUPT_EXIT;
                    root.failure(self.host, FailureCause::Termination(code), "interrupted")
                }
                HostSignal::Terminate => {
                    root.failure(self.host, FailureCause::Cancellation, "task cancelled")
                }
            };
            self.termination = Some(failure);
        }
        self.cancel(TaskKey::ROOT);
    }

    fn turn(&mut self, task: &mut Task) -> Result<Option<Outcome>, String> {
        task.clear_wait();
        self.checkpoint(task);
        loop {
            let progress = match task
                .execution
                .step(self.native, self.host, task.key, task.fuel)?
            {
                NativeExecutionStep::Returned(value) => return Ok(Some(Ok(value))),
                NativeExecutionStep::Failed(failure) => {
                    if failure.cause.termination().is_some() && task.key != TaskKey::ROOT {
                        self.termination = Some(failure.clone());
                        self.cancel(TaskKey::ROOT);
                    }
                    return Ok(Some(Err(failure)));
                }
                NativeExecutionStep::RetireScope { scope, .. } => self.unwind_scope(task, scope),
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
                    let (_, pc) = task.execution.state().current();
                    task.execution.state_mut().resume_spawn(pc + 1);
                }
                Progress::Resume => {}
                Progress::Park(wait) => {
                    task.wait = Some(wait);
                    return Ok(None);
                }
                Progress::Fail(failure) => {
                    task.execution.fail_preserving_stack(self.host, failure);
                }
            }
        }
    }

    fn checkpoint(&mut self, task: &mut Task) -> bool {
        if task.cancelling && !task.execution.closing() {
            let failure = if task.key == TaskKey::ROOT {
                self.termination.take()
            } else {
                None
            }
            .unwrap_or_else(|| {
                task.failure(self.host, FailureCause::Cancellation, "task cancelled")
            });
            task.fail_handoff(self.host, failure);
        } else if let Some((failed, _)) = task.scopes.iter().enumerate().find(|(index, scope)| {
            scope.failure.is_some()
                && scope.domain.is_none()
                && task.execution.has_active_scope(*index)
        }) {
            let mut failure = task.scopes[failed].failure.take().expect("a failed scope");
            let (_, _, module, span) = task.site(self.host);
            failure.unwind_module = module;
            failure.unwind_span = span;
            task.fail_handoff(self.host, failure);
        } else {
            return false;
        }
        true
    }

    fn open_scope(&self, task: &mut Task) -> usize {
        let scope = task.scopes.len();
        task.execution.open_scope(scope, self.host.program());
        task.scopes.push(Scope {
            shielded: task.execution.closing(),
            ..Scope::default()
        });
        scope
    }

    fn unwind_scope(&mut self, task: &mut Task, index: usize) -> Progress {
        let scope = &task.scopes[index];
        if !scope.children.is_empty() {
            for &child in scope.children.values() {
                self.cancel(child);
            }
            return Progress::Park(Wait::Scope(index));
        }
        assert_eq!(task.scopes.len(), index + 1, "scope retirement is lexical");
        let mut scope = task.scopes.pop().expect("an unwinding native scope");
        let failure = scope.failure.take().filter(|failure| {
            scope.domain.is_none() || scope.cleanup_failed || !is_contained(failure)
        });
        task.execution
            .settle_scope(index, scope.results.exit_results(), failure, self.host);
        Progress::Resume
    }

    fn schedule(&mut self, task: &mut Task, request: NativeSchedule) -> Result<Progress, String> {
        match request {
            NativeSchedule::ScopeEnter => {
                self.open_scope(task);
            }
            NativeSchedule::ScopeExit => {
                let index = task
                    .scopes
                    .len()
                    .checked_sub(1)
                    .ok_or("native scope exit has no entry")?;
                let scope = &mut task.scopes[index];
                if !scope.children.is_empty() {
                    return Ok(Progress::Park(Wait::Scope(index)));
                }
                let values = scope.results.exit_results();
                task.scopes.pop();
                task.execution.exit_scope(index, values, self.host);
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
        let scope = parent
            .scopes
            .len()
            .checked_sub(1)
            .ok_or("native spawn has no scope")?;
        let key = self.tasks.allocate();
        let mut depth = CallDepth::new(self.host.depth().profile());
        let admission = depth
            .enter(CallAdmission::Guest)
            .expect("the root's profile admits one call");
        let handle = Heap::new(RefCell::new(TaskResult::Running(key)));
        let stack = parent.execution.trace(self.host.program());
        let owner = &mut parent.scopes[scope];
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
            wait: None,
            channel: None,
            reply: None,
            cancelling: false,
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
        if let Some(index) = task.scopes.len().checked_sub(1)
            && task.scopes[index].domain.is_some()
        {
            return self.settle_domain(task, dst, index);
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
        task.scopes[index].domain = Some(Domain {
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
        let scope = &mut task.scopes[index];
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
                task.scopes[index].domain = Some(domain);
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

    fn cancel(&mut self, key: TaskKey) {
        let mut pending = vec![key];
        while let Some(key) = pending.pop() {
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
                    .filter(|scope| !scope.shielded)
                    .flat_map(|scope| scope.children.values().rev().copied()),
            );
            self.ready.enqueue(key.slot as usize);
        }
    }

    fn retire(&mut self, mut task: Task, outcome: Outcome) -> Option<Outcome> {
        task.heap.activate();
        assert!(
            task.scopes.is_empty(),
            "every scope retires at its lexical boundary"
        );
        task.admission.retire(&mut task.depth);
        let Some(parent) = task.parent else {
            return Some(outcome);
        };
        let owner = self
            .tasks
            .get_task_mut(parent.owner)
            .expect("a child has a scope owner");
        let scope = &mut owner.scopes[parent.scope];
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
                if failure.cause.is_cancellation() {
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
            || match owner.wait {
                Some(Wait::Join(key)) => key == task.key,
                Some(Wait::Scope(index)) => index == parent.scope && scope.children.is_empty(),
                Some(Wait::Send(..) | Wait::Receive(_)) | None => false,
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
}

impl Scope {
    fn record_failure(&mut self, failure: Box<Panic>) {
        match &mut self.failure {
            Some(primary) => primary.suppress(*failure),
            None => self.failure = Some(failure),
        }
    }
}
