mod channels;
mod scopes;
mod termination;
mod waits;
use crate::runtime::host::{Completion, OpId};
use termination::Termination;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ptr::{self, NonNull};

use corosensei::{Coroutine, CoroutineResult, Yielder};

use crate::execution::{ExecutionProfile, FUEL, TaskKey};
use crate::runtime::RuntimeDriver;
use crate::scheduler::{Ready, TaskSlots};

use super::abi::{
    self, Closure, Context, LayoutId, ScopeAction, SiteId, SpawnEntry, Status, Task, TaskState,
};
use super::failure::{Cause, Failure};
use super::object::Objects;
use super::{fiber, start};

type Handle = NonNull<Task>;
type Stack = Coroutine<Resume, Request, Status>;

#[derive(Clone, Copy)]
pub(super) struct Spawn {
    pub closure: NonNull<Closure>,
    pub entry: SpawnEntry,
    pub layout: LayoutId,
    pub site: SiteId,
    pub caller: *const abi::Caller,
}

#[derive(Clone, Copy)]
pub(super) enum Request {
    Start,
    Poll,
    Wait(OpId),
    Exit(u8, SiteId),
    Yield,
    Spawn(Spawn),
    Supervise(Spawn),
    Scope(ScopeAction, SiteId),
    Finish,
    Channel(super::channel::Operation),
    Join(Handle),
    Cancel(Handle),
}

pub(super) enum Reply {
    Ready,
    Completed(Completion),
    Sent(Option<Failure>),
    Received(Option<super::channel::Packet>, Option<Failure>),
    Spawned(Handle),
    Domain(Vec<Handle>, Option<Failure>),
    Retired(Vec<Handle>, Option<Failure>),
    Failed(Failure),
}

struct Resume {
    task: *mut (),
    reply: Reply,
    interrupt: bool,
}

pub(super) unsafe fn switch(context: *mut Context, request: Request) -> Reply {
    // SAFETY: Only this coroutine can use its yielder. No activation borrow crosses
    // the suspension. The scheduler supplies a fresh pointer on every resume.
    unsafe {
        if (*context).dirty {
            if matches!(request, Request::Yield | Request::Poll | Request::Scope(..)) {
                return Reply::Ready;
            }
            if let Request::Wait(op) = request {
                start::access(context, |_, _, driver| driver.abandon(op));
            }
            return Reply::Failed(Failure::new(Cause::Panic(
                "callback-suspends: a callable entered from a foreign call tried to park, and a foreign call enters Wizzy without a scheduler turn".to_owned()
            )));
        }
        let yielder = &*(*context).yielder.cast::<Yielder<Resume, Request>>();
        (*context).task = ptr::null_mut();
        let resumed = yielder.suspend(request);
        (*context).task = resumed.task;
        resumed.reply
    }
}

enum Entry {
    Root(abi::Entry),
    Child {
        closure: NonNull<Closure>,
        entry: SpawnEntry,
        handle: Handle,
    },
}

fn stack(
    profile: ExecutionProfile,
    frame: usize,
    constants: *mut abi::Constant,
    memory: crate::execution::GuestMemory,
    entry: Entry,
) -> Result<Stack, Failure> {
    fiber::create(
        profile,
        frame,
        move |yielder, floor, stack_cursor, resume: Resume| {
            let mut context = Context {
                depth_limit: profile.max_call_depth(),
                floor,
                stack_cursor,
                memory: memory.account_ptr(),
                fuel: FUEL,
                interrupt: u32::from(resume.interrupt),
                task: resume.task,
                constants,
                yielder: ptr::from_ref(yielder).cast(),
                ..Context::new()
            };
            // SAFETY: The scheduler retains all counts, code and constants through retirement.
            unsafe {
                let status = match entry {
                    Entry::Root(body) => {
                        let status = body(&raw mut context);
                        super::callbacks::collect(&raw mut context, status, true)
                    }
                    Entry::Child {
                        closure,
                        entry,
                        handle,
                    } => {
                        let dst = ptr::addr_of_mut!((*handle.as_ptr()).result).cast();
                        let status = entry(&raw mut context, closure.as_ptr(), dst);
                        let released =
                            start::wizzy_cleanup(&raw mut context, closure.as_ptr().cast());
                        start::merge(&raw mut context, status, released)
                    }
                };
                let released = start::wizzy_collect(&raw mut context);
                let status = start::merge(&raw mut context, status, released);
                let status = start::finish_closes(&raw mut context, status);
                super::tasks::finish(&raw mut context, status)
            }
        },
    )
}

#[derive(Default, PartialEq, Eq)]
enum Boundary {
    #[default]
    Guest,
    Domain,
    Aborting,
}

#[derive(Default)]
struct Scope {
    boundary: Boundary,
    children: BTreeMap<usize, TaskKey>,
    handles: Vec<Handle>,
    failure: Option<Failure>,
    opened: (bool, u32),
    /// Its owner leaves it unwinding a failure of its own rather than waiting out this scope's failure.
    unwinding: bool,
}

impl Scope {
    fn record(&mut self, failure: Failure) {
        if let Some(first) = self.failure.as_mut() {
            first.suppress(failure);
        } else {
            self.failure = Some(failure);
        }
    }
}

struct Parent {
    owner: TaskKey,
    scope: Option<usize>,
    /// Which stalled scope exit of its owner detached it, when `scope` is `None`.
    group: usize,
    child: usize,
    handle: Handle,
    frames: Vec<SiteId>,
}

struct Runnable {
    key: TaskKey,
    parent: Option<Parent>,
    stack: Stack,
    state: start::State,
    request: Request,
    committed: Option<Reply>,
    completion: Option<Completion>,
    scopes: Vec<Scope>,
    detached: Scope,
    /// How many stalled scope exits have detached children into `detached`.
    groups: usize,
    cancelling: bool,
    stalled: bool,
    /// The scope whose child failed, which holds this owner out of `ready` until its last child retires.
    held: Option<Held>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Held {
    Scope(usize),
    Detached(usize),
}

impl Held {
    fn of(parent: &Parent) -> Self {
        parent
            .scope
            .map_or(Self::Detached(parent.group), Self::Scope)
    }
}

impl Runnable {
    fn new(key: TaskKey, parent: Option<Parent>, stack: Stack) -> Self {
        Self {
            key,
            parent,
            stack,
            state: start::State::default(),
            request: Request::Start,
            committed: None,
            completion: None,
            scopes: Vec::new(),
            detached: Scope::default(),
            groups: 0,
            cancelling: false,
            stalled: false,
            held: None,
        }
    }
    /// Leaves the channel or host operation this task is parked on; an arrived completion stays to be discarded.
    fn leave_wait(&self, host_ops: &mut BTreeMap<OpId, TaskKey>, driver: &mut dyn RuntimeDriver) {
        self.unlink();
        if let Request::Wait(op) = self.request
            && host_ops.remove(&op).is_some()
        {
            driver.abandon(op);
        }
    }

    /// A host operation stays outstanding while cleanup runs.
    fn keeps_host_wait(&self) -> bool {
        matches!(self.request, Request::Wait(_))
            && self.completion.is_none()
            && self.state.shielded()
    }

    /// Whether a failure of scope `index` reaches this task: no cleanup it is in began after that scope opened.
    fn delivers(&self, index: usize) -> bool {
        let (unwinding, closes) = self.state.cleanup_depth();
        let (opened_unwinding, opened_closes) = self.scopes[index].opened;
        if unwinding {
            opened_unwinding
        } else {
            opened_closes == closes
        }
    }

    fn children(&self) -> impl Iterator<Item = TaskKey> + '_ {
        self.scopes
            .iter()
            .chain(std::iter::once(&self.detached))
            .flat_map(|scope| scope.children.values().copied())
    }
}

struct Scheduler<'run, 'data> {
    tasks: TaskSlots<Runnable>,
    ready: Ready,
    host_ops: BTreeMap<OpId, TaskKey>,
    /// The last blocking `complete` answered nothing: no outstanding host operation can complete.
    host_stuck: bool,
    exit: Option<Termination>,
    /// No guest work can run, so the blocked stacks unwind with no scheduling decision.
    discarding: bool,
    profile: ExecutionProfile,
    frame: usize,
    constants: *mut abi::Constant,
    memory: &'run RefCell<Objects<'data>>,
    driver: &'run mut dyn RuntimeDriver,
    services: &'run mut super::services::Services<'data>,
}

pub(super) unsafe fn run<'data>(
    entry: abi::Entry,
    profile: ExecutionProfile,
    frame: usize,
    constants: usize,
    memory: &RefCell<Objects<'data>>,
    driver: &mut dyn RuntimeDriver,
    services: &mut super::services::Services<'data>,
) -> Result<(), Failure> {
    let mut slots = Vec::new();
    slots
        .try_reserve_exact(constants)
        .map_err(|_| fiber::exhausted())?;
    slots.resize_with(constants, abi::Constant::default);
    let constants = slots.as_mut_ptr();
    let root = Runnable::new(
        TaskKey::ROOT,
        None,
        stack(
            profile,
            frame,
            constants,
            memory.borrow().memory().clone(),
            Entry::Root(entry),
        )?,
    );
    let outcome = Scheduler {
        tasks: TaskSlots::new(root),
        ready: Ready::default(),
        host_ops: BTreeMap::new(),
        host_stuck: false,
        exit: None,
        discarding: false,
        profile,
        frame,
        constants,
        memory,
        driver,
        services,
    }
    .run();
    for slot in slots {
        if let Some(object) = NonNull::new(slot.owner) {
            // SAFETY: The last task retired. A filled constant slot owns one count.
            unsafe {
                memory.borrow_mut().consume(object);
            }
        }
    }
    outcome
}

enum Progress {
    Resume(Reply),
    Park,
}

impl Scheduler<'_, '_> {
    fn run(&mut self) -> Result<(), Failure> {
        let mut slot = 0;
        loop {
            let mut task = self.tasks[slot].take().expect("a ready task is live");
            self.memory.borrow_mut().resume(task.key);
            if let Some(status) = self.turn(&mut task) {
                let outcome = task.state.unwind.finish(status);
                let Some(parent) = task.parent else {
                    debug_assert!(self.host_ops.is_empty());
                    return Termination::root_outcome(self.exit.take(), outcome);
                };
                let outcome = if task.state.discarding {
                    Err(Failure::new(Cause::Interrupted))
                } else {
                    outcome
                };
                self.retire(&parent, task.key, outcome);
            } else {
                self.tasks[slot] = Some(task);
            }
            slot = self.next_ready();
        }
    }

    fn turn(&mut self, task: &mut Runnable) -> Option<Status> {
        loop {
            let first = matches!(task.request, Request::Start);
            let reply = match self.schedule(task) {
                Progress::Resume(reply) => reply,
                Progress::Park => return None,
            };
            task.state.identity = Some((task.key, task.cancelling));
            let result = start::activate(
                &mut task.state,
                self.memory,
                self.driver,
                self.services,
                |activation| {
                    task.stack.resume(Resume {
                        task: activation,
                        reply,
                        interrupt: first && task.cancelling,
                    })
                },
            );
            match result {
                CoroutineResult::Return(status) => return Some(status),
                CoroutineResult::Yield(Request::Yield) => {
                    task.request = Request::Poll;
                    self.ready.enqueue(task.key.slot as usize);
                    return None;
                }
                CoroutineResult::Yield(request) => task.request = request,
            }
        }
    }

    fn spawn(
        &mut self,
        task: &mut Runnable,
        Spawn {
            closure,
            entry,
            layout,
            site,
            mut caller,
        }: Spawn,
    ) -> Result<Handle, Failure> {
        let mut frames = vec![site];
        // SAFETY: The caller stays suspended until admission has copied its live call sites.
        while let Some(frame) = unsafe { caller.as_ref() } {
            frames.try_reserve(1).map_err(|_| fiber::exhausted())?;
            frames.push(frame.site);
            caller = frame.previous;
        }
        let index = task.scopes.len().checked_sub(1).expect("spawn has a scope");
        let scope = &mut task.scopes[index];
        scope
            .handles
            .try_reserve(1)
            .map_err(|_| fiber::exhausted())?;
        let object = self
            .memory
            .borrow_mut()
            .allocate(layout, size_of::<Task>())
            .map_err(|reason| Failure::new(Cause::Memory(reason)))?;
        let handle = object.cast::<Task>();
        // SAFETY: This new, private allocation has space for a Task. No result is live yet.
        unsafe {
            let ptr = handle.as_ptr();
            ptr::addr_of_mut!((*ptr).result).write_bytes(0, 1);
            ptr::addr_of_mut!((*ptr).state).write(TaskState::Running);
            ptr::addr_of_mut!((*ptr).slot).write(0);
            ptr::addr_of_mut!((*ptr).generation).write(0);
        }
        let budget = self.memory.borrow().memory().clone();
        let child = match stack(
            self.profile,
            self.frame,
            self.constants,
            budget,
            Entry::Child {
                closure,
                entry,
                handle,
            },
        ) {
            Ok(child) => child,
            Err(error) => {
                // SAFETY: No task or scope has taken the newly allocated count.
                unsafe {
                    self.memory.borrow_mut().consume(object);
                }
                return Err(error);
            }
        };
        let key = self.tasks.allocate();
        // SAFETY: A private domain transfers its closure count and keeps the only handle.
        // An ordinary spawn leaves both caller counts live until it resumes.
        unsafe {
            (*handle.as_ptr()).slot = key.slot;
            (*handle.as_ptr()).generation = key.generation;
            if scope.boundary == Boundary::Guest {
                object.as_ref().count.set(2);
                let count = &closure.as_ref().header.count;
                count.set(count.get() + 1);
            }
        }
        let parent = Parent {
            owner: task.key,
            scope: Some(index),
            group: 0,
            child: scope.handles.len(),
            handle,
            frames,
        };
        scope.children.insert(parent.child, key);
        scope.handles.push(handle);
        let mut child = Runnable::new(key, Some(parent), child);
        child.cancelling = self.exit.is_some();
        self.tasks[key.slot as usize] = Some(child);
        self.ready.enqueue(key.slot as usize);
        Ok(handle)
    }

    fn cancel(&mut self, key: TaskKey) {
        let mut pending = vec![key];
        while let Some(key) = pending.pop() {
            if self
                .exit
                .as_ref()
                .is_some_and(|exit| exit.initiated_by(key))
            {
                continue;
            }
            let Some(task) = self.tasks.get_task_mut(key) else {
                continue;
            };
            if std::mem::replace(&mut task.cancelling, true) {
                continue;
            }
            let children: Vec<_> = task.children().collect();
            pending.extend(children.into_iter().rev());
            if !task.keeps_host_wait() {
                task.leave_wait(&mut self.host_ops, self.driver);
                task.held = None;
                self.ready.enqueue(key.slot as usize);
            }
        }
    }

    fn schedule(&mut self, task: &mut Runnable) -> Progress {
        let request = task.request;
        if matches!(request, Request::Start) {
            return Progress::Resume(Reply::Ready);
        }
        if matches!(request, Request::Finish) {
            return self.finish_scope(task);
        }
        let waiting = task
            .scopes
            .last()
            .is_some_and(|scope| scope.boundary != Boundary::Guest);
        let leaving = matches!(
            request,
            Request::Scope(ScopeAction::Exit | ScopeAction::Unwind, _)
        );
        let shielded = task.state.shielded();
        let stalled = std::mem::take(&mut task.stalled);
        // A deadlock ends only an unwind's wait for its children: an owner it reaches at an ordinary exit
        // unwinds with it and waits for its children again.
        let unwinding = matches!(request, Request::Scope(ScopeAction::Unwind, _))
            || task.scopes.last().is_some_and(|scope| scope.unwinding);
        let mut interrupted = None;
        let mut held_here = false;
        if task.state.discarding {
            interrupted = Some(Failure::new(Cause::Interrupted));
        } else if stalled {
            interrupted = Some(task.deadlock());
        } else if task.cancelling && !shielded {
            interrupted = Some(Failure::new(Cause::Interrupted));
        } else if let Some(index) = (0..task.scopes.len()).find(|&index| {
            let scope = &task.scopes[index];
            scope.boundary == Boundary::Guest && scope.failure.is_some() && task.delivers(index)
        }) {
            interrupted = task.scopes[index].failure.take();
            held_here = index + 1 == task.scopes.len();
        }
        if let Some(error) = interrupted {
            task.leave_wait(&mut self.host_ops, self.driver);
            if let Some(completion) = task.completion.take() {
                completion.discard(self.driver);
            }
            for child in task.children() {
                self.cancel(child);
            }
            if let Some(reply) = task.committed.take() {
                return Progress::Resume(match reply {
                    Reply::Sent(_) => Reply::Sent(Some(error)),
                    Reply::Received(packet, _) => Reply::Received(packet, Some(error)),
                    _ => Reply::Failed(error),
                });
            }
            if !leaving && !waiting {
                return Progress::Resume(Reply::Failed(error));
            }
            let scope = task.scopes.last_mut().expect("closing a task scope");
            scope.unwinding |= !held_here;
            if scope.boundary == Boundary::Domain {
                scope.boundary = Boundary::Aborting;
                if let Some(inner) = scope.failure.replace(error) {
                    scope.record(inner);
                }
            } else if scope.failure.is_none() || stalled {
                scope.record(error);
            }
        }
        if let Some(reply) = task.committed.take() {
            return Progress::Resume(reply);
        }
        if waiting || leaving {
            return self.leave_scope(task, stalled && unwinding);
        }
        let reply = match request {
            Request::Start | Request::Yield | Request::Finish => unreachable!(),
            Request::Poll => Reply::Ready,
            Request::Wait(op) => {
                if let Some(completion) = task.completion.take() {
                    debug_assert_eq!(completion.op, op);
                    Reply::Completed(completion)
                } else {
                    if self.host_ops.insert(op, task.key).is_none() {
                        self.host_stuck = false;
                    }
                    return Progress::Park;
                }
            }
            Request::Exit(code, site) => {
                let mut failure = Failure::new(Cause::Termination(code));
                if site != SiteId::CALLER {
                    failure.trace.push(site);
                }
                if self.exit.is_none() {
                    self.terminate(Termination::new(failure.clone(), Some(task.key)));
                }
                Reply::Failed(failure)
            }
            Request::Channel(op) => return self.channel(task.key, op),
            Request::Scope(ScopeAction::Enter, _) => {
                if task.scopes.try_reserve(1).is_err() {
                    Reply::Failed(fiber::exhausted())
                } else {
                    task.scopes.push(Scope {
                        opened: task.state.cleanup_depth(),
                        ..Scope::default()
                    });
                    Reply::Ready
                }
            }
            Request::Scope(..) => unreachable!("scope exit handled before admission"),
            Request::Supervise(spawn) => {
                if task.scopes.try_reserve(1).is_err() {
                    return Progress::Resume(Reply::Failed(fiber::exhausted()));
                }
                task.scopes.push(Scope {
                    boundary: Boundary::Domain,
                    opened: task.state.cleanup_depth(),
                    ..Scope::default()
                });
                match self.spawn(task, spawn) {
                    Ok(_) => return Progress::Park,
                    Err(failure) => {
                        task.scopes.pop();
                        Reply::Failed(failure)
                    }
                }
            }
            Request::Spawn(spawn) => match self.spawn(task, spawn) {
                Ok(handle) => Reply::Spawned(handle),
                Err(error) => Reply::Failed(error),
            },
            Request::Join(mut handle) => {
                // SAFETY: The joiner retains this handle until the request returns.
                let handle = unsafe { handle.as_mut() };
                let message = match handle.state {
                    TaskState::Running => return Progress::Park,
                    TaskState::Done => {
                        handle.state = TaskState::Taken;
                        return Progress::Resume(Reply::Ready);
                    }
                    TaskState::Cancelled => "joined a task that its scope cancelled",
                    TaskState::Taken => "joined a task whose result was already taken",
                    TaskState::Exited => "joined a task after the scope that started it exited",
                };
                Reply::Failed(Failure::new(Cause::Panic(message.to_owned())))
            }
            Request::Cancel(handle) => {
                // SAFETY: The caller retains this handle for the duration of cancellation.
                let handle = unsafe { handle.as_ref() };
                if handle.state == TaskState::Running {
                    self.cancel(TaskKey {
                        slot: handle.slot,
                        generation: handle.generation,
                    });
                }
                Reply::Ready
            }
        };
        Progress::Resume(reply)
    }

    fn retire(&mut self, parent: &Parent, key: TaskKey, outcome: Result<(), Failure>) {
        let mut outcome = outcome;
        if let Err(error) = &mut outcome {
            let ancestors = std::iter::successors(Some(parent), |p| {
                self.tasks.get_task(p.owner)?.parent.as_ref()
            });
            error.inherit(ancestors.map(|p| p.frames.as_slice()));
        }
        let owner = self
            .tasks
            .get_task_mut(parent.owner)
            .expect("a child has a live scope owner");
        let top = parent.scope.is_some() && parent.scope == owner.scopes.len().checked_sub(1);
        let scope = match parent.scope {
            Some(index) => &mut owner.scopes[index],
            None => &mut owner.detached,
        };
        scope.children.remove(&parent.child);
        // SAFETY: The parent scope retains the result slot until its last child returns.
        unsafe {
            (*parent.handle.as_ptr()).state = if outcome.is_ok() {
                TaskState::Done
            } else {
                TaskState::Cancelled
            };
        }
        let failed = match outcome {
            Err(error) => {
                if let Some(exit) = &mut self.exit {
                    exit.retire(key, error);
                    false
                } else if matches!(error.cause, Cause::Interrupted) {
                    let failed = !error.suppressed.is_empty();
                    for cleanup in error.suppressed {
                        scope.record(cleanup);
                    }
                    failed
                } else {
                    scope.record(error);
                    true
                }
            }
            Ok(()) => false,
        };
        let mut siblings: Vec<_> = scope.children.values().copied().collect();
        if parent.scope.is_none() {
            siblings.retain(|sibling| {
                self.tasks
                    .get_task(*sibling)
                    .and_then(|task| task.parent.as_ref())
                    .is_some_and(|sibling| sibling.group == parent.group)
            });
        }
        let quiescent = siblings.is_empty();
        if failed {
            for sibling in siblings {
                self.cancel(sibling);
            }
        }
        let owner = self
            .tasks
            .get_task_mut(parent.owner)
            .expect("a child has a live scope owner");
        if failed
            && owner.held.is_none()
            && (parent.scope.is_some_and(|index| owner.delivers(index)) || !owner.keeps_host_wait())
        {
            owner.leave_wait(&mut self.host_ops, self.driver);
            owner.held = Some(Held::of(parent));
            self.ready.remove(parent.owner.slot as usize);
        }
        let wake = match owner.held {
            Some(held) => held == Held::of(parent) && quiescent,
            None => match owner.request {
                Request::Finish => parent.scope.is_none() && owner.detached.children.is_empty(),
                Request::Scope(ScopeAction::Exit | ScopeAction::Unwind, _)
                | Request::Supervise(_) => top && quiescent,
                Request::Join(handle) => handle == parent.handle,
                _ => false,
            },
        };
        if wake {
            owner.held = None;
            self.ready.enqueue(parent.owner.slot as usize);
        }
        self.tasks.retire(key.slot as usize);
    }
}
