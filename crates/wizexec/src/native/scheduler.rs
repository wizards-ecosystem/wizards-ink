use std::cell::RefCell;
use std::collections::BTreeMap;

use wizir::code::{BodyId, Reg};
use wizir::ids::ModuleId;
use wizir::span::Span;

use crate::execution::{CallAdmission, CallDepth, CallOwnership, FUEL, FailureCause, TaskKey};
use crate::interp::Panic;
use crate::interp::heap::{TaskActivation, TaskContext, deactivate_task};
use crate::interp::value::{Heap, TaskResult, Value, drain_deferred};
use crate::runtime::host::{HostSignal, signals};
use crate::scheduler::{Ready, ScopeResult, ScopeResults, TaskHandle, TaskSlots};

use super::cleanup::{NativeExecution, NativeExecutionStep};
use super::{CompiledProgram, NativeChunk, NativeHost, NativeSchedule};

const DEFERRED_BUDGET: usize = 256;

type Outcome = Result<Value, Box<Panic>>;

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
    Failure,
    Retirement,
}

#[derive(Default)]
struct Scope {
    children: BTreeMap<u64, TaskKey>,
    next: u64,
    results: ScopeResults,
    failure: Option<Box<Panic>>,
}

struct Task {
    key: TaskKey,
    execution: NativeExecution,
    depth: CallDepth,
    admission: CallOwnership,
    fuel: u32,
    heap: TaskContext,
    parent: Option<Parent>,
    handle: Option<Heap<RefCell<TaskResult>>>,
    scopes: Vec<Scope>,
    wait: Option<Wait>,
    cancelling: bool,
    outcome: Option<Outcome>,
}

impl Task {
    fn children(&self) -> impl Iterator<Item = TaskKey> + '_ {
        self.scopes
            .iter()
            .flat_map(|scope| scope.children.values().copied())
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
}

struct Scheduler<'run> {
    native: &'run CompiledProgram,
    host: &'run mut dyn NativeHost,
    tasks: TaskSlots<Task>,
    ready: Ready,
    termination: Option<Box<Panic>>,
}

enum Progress {
    Continue,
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
        cancelling: false,
        outcome: None,
    };
    Scheduler {
        native,
        host,
        tasks: TaskSlots::new(root),
        ready: Ready::default(),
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
            self.turn(&mut task)?;
            std::mem::swap(self.host.depth(), &mut task.depth);
            drain_deferred(DEFERRED_BUDGET);
            deactivate_task();
            if task.outcome.is_some() && task.children().next().is_none() {
                if let Some(outcome) = self.retire(task) {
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
                if root.outcome.is_none() {
                    self.termination = Some(root.failure(
                        self.host,
                        FailureCause::Deadlock,
                        "every task is blocked: the program cannot make progress",
                    ));
                }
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
        if let Some(root) = self.tasks[0].as_ref().filter(|root| root.outcome.is_none()) {
            let failure = match signal {
                HostSignal::Interrupt => {
                    let code = signals::INTERRUPT_EXIT;
                    self.host.driver().request_exit(code);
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

    fn turn(&mut self, task: &mut Task) -> Result<(), String> {
        task.wait = None;
        if task.outcome.is_some() {
            task.wait = Some(Wait::Retirement);
            return Ok(());
        }
        if !task.execution.closing() && !self.checkpoint(task) {
            return Ok(());
        }

        loop {
            match task
                .execution
                .step(self.native, self.host, task.key, task.fuel)?
            {
                NativeExecutionStep::Returned(value) => task.outcome = Some(Ok(value)),
                NativeExecutionStep::Failed(failure) => {
                    if failure.cause.termination().is_some() && task.key != TaskKey::ROOT {
                        self.termination = Some(failure.clone());
                        self.cancel(TaskKey::ROOT);
                    }
                    task.outcome = Some(Err(failure));
                    for child in task.children() {
                        self.cancel(child);
                    }
                }
                NativeExecutionStep::Suspended(chunk, remaining) => {
                    task.fuel = remaining;
                    let (_, pc) = task.execution.state().current();
                    let progress = match chunk {
                        NativeChunk::Yielded => {
                            task.fuel = FUEL;
                            return Ok(());
                        }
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
                    };
                    match progress {
                        Progress::Continue => task.execution.state_mut().resume_spawn(pc + 1),
                        Progress::Park(wait) => {
                            task.wait = Some(wait);
                            return Ok(());
                        }
                        Progress::Fail(failure) => task.execution.fail(self.host, failure),
                    }
                    continue;
                }
            }
            task.wait = Some(Wait::Retirement);
            return Ok(());
        }
    }

    fn checkpoint(&mut self, task: &mut Task) -> bool {
        if task.cancelling {
            let failure = if task.key == TaskKey::ROOT {
                self.termination.take()
            } else {
                None
            }
            .unwrap_or_else(|| {
                task.failure(self.host, FailureCause::Cancellation, "task cancelled")
            });
            task.execution.fail_preserving_stack(self.host, failure);
        } else if let Some(failed) = task.scopes.iter().position(|scope| scope.failure.is_some()) {
            let children: Vec<_> = task.scopes[failed..]
                .iter()
                .flat_map(|scope| scope.children.values().copied())
                .collect();
            if !children.is_empty() {
                for child in children {
                    self.cancel(child);
                }
                task.wait = Some(Wait::Failure);
                return false;
            }
            let mut failure = task.scopes[failed].failure.take().expect("a failed scope");
            let (_, _, module, span) = task.site(self.host);
            failure.unwind_module = module;
            failure.unwind_span = span;
            task.execution.fail_preserving_stack(self.host, failure);
        }
        true
    }

    fn schedule(&mut self, task: &mut Task, request: NativeSchedule) -> Result<Progress, String> {
        match request {
            NativeSchedule::ScopeEnter => task.scopes.push(Scope::default()),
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
                drop(scope.results.exit_results());
                task.scopes.pop();
            }
            NativeSchedule::Join { dst, handle } => return self.join(task, dst, handle),
        }
        Ok(Progress::Continue)
    }

    fn spawn(&mut self, parent: &mut Task, dst: Reg, src: Reg) -> Result<Progress, String> {
        let (body, pc, _, _) = parent.site(self.host);
        let linear = self.host.program().body(body).result_ownership[pc as usize].is_linear();
        let scope = parent
            .scopes
            .len()
            .checked_sub(1)
            .ok_or("native spawn has no scope")?;
        let state = parent.execution.state_mut();
        let Some(Value::Closure(closure)) = state.take_value(src) else {
            return Err("native spawn has no closure".into());
        };
        let spawned = self.native.start_spawned(self.host.program(), closure)?;
        let key = self.tasks.allocate();
        let mut depth = CallDepth::new(self.host.depth().profile());
        let admission = depth
            .enter(CallAdmission::Guest)
            .expect("the root's profile admits one call");
        let handle = Heap::new(RefCell::new(TaskResult::Running(key)));
        parent
            .execution
            .state_mut()
            .write_value(dst, Value::Task(handle.clone()));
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
            handle: Some(handle),
            scopes: Vec::new(),
            wait: None,
            cancelling: false,
            outcome: None,
        });
        self.ready.enqueue(key.slot as usize);
        Ok(Progress::Continue)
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

    fn cancel(&mut self, key: TaskKey) {
        let mut pending = vec![key];
        while let Some(key) = pending.pop() {
            let Some(task) = self.tasks.get_task_mut(key) else {
                continue;
            };
            if std::mem::replace(&mut task.cancelling, true) {
                continue;
            }
            pending.extend(task.children());
            self.ready.enqueue(key.slot as usize);
        }
    }

    fn retire(&mut self, mut task: Task) -> Option<Outcome> {
        task.heap.activate();
        for scope in task.scopes.iter_mut().rev() {
            drop(scope.results.exit_results());
        }
        let outcome = task
            .outcome
            .take()
            .expect("a retired native task has an outcome");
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
                if failure.cause.is_cancellation() || failure.cause.termination().is_some() {
                    false
                } else {
                    match &mut scope.failure {
                        Some(primary) => primary.suppress(*failure),
                        None => scope.failure = Some(failure),
                    }
                    true
                }
            }
        };
        let wake = failed
            || match owner.wait {
                Some(Wait::Join(key)) => key == task.key,
                Some(Wait::Scope(index)) => index == parent.scope && scope.children.is_empty(),
                Some(Wait::Failure | Wait::Retirement) => scope.children.is_empty(),
                None => false,
            };
        if failed {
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
