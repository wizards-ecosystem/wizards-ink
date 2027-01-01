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

use crate::execution::{ExecutionProfile, FUEL, MemoryCharge, TaskKey};
use crate::runtime::RuntimeDriver;
use crate::scheduler::{FOREIGN_JOIN, Ready, TaskSlots};

use super::abi::{
    self, Closure, Context, LayoutId, ScopeAction, SiteId, SpawnEntry, Status, Task, TaskState,
};
use super::alloc::Refused;
use super::failure::{Cause, CleanupDepth, Failure};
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

#[derive(Clone, Copy)]
pub(super) enum Parking {
    Allowed,
    Forbidden,
}

impl Parking {
    fn check(self) -> Result<(), Failure> {
        match self {
            Self::Allowed => Ok(()),
            Self::Forbidden => Err(callback_suspends()),
        }
    }
}

fn callback_suspends() -> Failure {
    Failure::new(Cause::Panic(
        "callback-suspends: a callable entered from a foreign call tried to park, and a foreign call enters Wizzy without a scheduler turn".to_owned(),
    ))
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
            match request {
                Request::Cancel(handle) => {
                    return start::scheduling(context, |scheduling, _, _, driver| {
                        scheduling.cancel_handle(handle.as_ref(), driver);
                        Reply::Ready
                    });
                }
                Request::Channel(op) => {
                    return start::scheduling(context, |scheduling, key, memory, _| {
                        let Progress::Resume(reply) =
                            scheduling.channel(memory, key, op, Parking::Forbidden)
                        else {
                            unreachable!("a foreign callback cannot park")
                        };
                        reply
                    });
                }
                Request::Join(mut handle) => {
                    return start::scheduling(context, |scheduling, key, _, _| {
                        let Progress::Resume(reply) =
                            scheduling.join(key, handle.as_mut(), Parking::Forbidden)
                        else {
                            unreachable!("a foreign callback cannot park")
                        };
                        reply
                    });
                }
                Request::Exit(code, site) => {
                    return start::scheduling(context, |scheduling, key, _, driver| {
                        scheduling.exit(key, code, site, driver)
                    });
                }
                _ => {}
            }
            if matches!(request, Request::Yield | Request::Poll | Request::Scope(..)) {
                return Reply::Ready;
            }
            if let Request::Wait(op) = request {
                start::access(context, |_, _, driver| driver.abandon(op));
            }
            return Reply::Failed(callback_suspends());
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

#[derive(PartialEq, Eq)]
enum Boundary {
    Guest,
    Domain,
}

struct Scope {
    boundary: Boundary,
    site: SiteId,
    children: BTreeMap<usize, TaskKey>,
    handles: Vec<ScopeEntry>,
    failure: Option<Failure>,
    /// Whether `failure` is a fault its `supervise` contains, which only the supervisor can be given.
    contained: bool,
    /// Its owner's cleanup depth when it opened.
    opened: CleanupDepth,
    /// A failure of its owner is leaving it, so its children were cancelled.
    abandoned: bool,
}

struct ScopeEntry {
    handle: Handle,
    _record: MemoryCharge,
}

impl Scope {
    fn new(boundary: Boundary, site: SiteId, opened: CleanupDepth) -> Self {
        Self {
            boundary,
            site,
            children: BTreeMap::new(),
            handles: Vec::new(),
            failure: None,
            contained: false,
            opened,
            abandoned: false,
        }
    }

    fn record(&mut self, failure: Failure, contained: bool) {
        if let Some(first) = self.failure.as_mut() {
            first.suppress(failure);
        } else {
            self.contained = contained;
            self.failure = Some(failure);
        }
    }

    /// What an owner that leaves this scope without its failure reports of it.
    fn undelivered(&mut self) -> Option<Failure> {
        self.failure.take().filter(|_| !self.contained)
    }
}

/// Where an owner holds a scope: among those it has open, or among those a deadlock detached from its unwind.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    Open(usize),
    Detached(usize),
}

struct Parent {
    owner: TaskKey,
    place: Place,
    child: usize,
    handle: Handle,
    frames: Vec<SiteId>,
}

struct Runnable {
    key: TaskKey,
    _record: Option<MemoryCharge>,
    parent: Option<Parent>,
    stack: Stack,
    state: start::State,
    request: Request,
    committed: Option<Reply>,
    completion: Option<Completion>,
    scopes: Vec<Scope>,
    /// The scopes a deadlock detached, in the order the unwind left them.
    detached: BTreeMap<usize, Scope>,
    /// The failure this task took at the scope exit or `supervise` it is in, whose children it now waits out.
    raised: Option<Failure>,
    cancelling: bool,
    stalled: bool,
    /// The open scope whose failure it waits to be given.
    held: Option<usize>,
}

/// What `[R-CHILD-FAIL]` gives a task at a checkpoint.
enum Delivery {
    Clear,
    Raise(usize),
    Hold(usize),
}

impl Runnable {
    fn new(
        key: TaskKey,
        parent: Option<Parent>,
        stack: Stack,
        record: Option<MemoryCharge>,
    ) -> Self {
        Self {
            key,
            _record: record,
            parent,
            stack,
            state: start::State::default(),
            request: Request::Start,
            committed: None,
            completion: None,
            scopes: Vec::new(),
            detached: BTreeMap::new(),
            raised: None,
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
            && self.held.is_none()
            && self.completion.is_none()
            && self.state.unwind.shielded()
    }

    /// Whether open scope `index` is within reach: it opened after every unwind and close this task is in began.
    fn reaches(&self, index: usize) -> bool {
        let scope = &self.scopes[index];
        self.raised.is_none()
            && scope.boundary == Boundary::Guest
            && scope.opened == self.state.unwind.depth()
    }

    fn delivery(&self) -> Delivery {
        let failed = |index: &usize| self.scopes[*index].failure.is_some() && self.reaches(*index);
        let Some(outermost) = (0..self.scopes.len()).find(failed) else {
            return Delivery::Clear;
        };
        (outermost..self.scopes.len())
            .find(|index| self.scopes[*index].children.is_empty() && failed(index))
            .map_or(Delivery::Hold(outermost), Delivery::Raise)
    }

    fn scope_at(&mut self, place: Place) -> &mut Scope {
        match place {
            Place::Open(index) => &mut self.scopes[index],
            Place::Detached(at) => self.detached.get_mut(&at).expect("a detached scope"),
        }
    }

    /// Whether the last child of the scope at `place` retiring ends this task's wait.
    fn waits_out(&self, place: Place) -> bool {
        if let Some(held) = self.held {
            return place == Place::Open(held);
        }
        match (self.request, place) {
            (Request::Finish, Place::Detached(at)) => self
                .detached
                .first_key_value()
                .is_some_and(|(first, _)| *first == at),
            (
                Request::Scope(ScopeAction::Exit | ScopeAction::Unwind, _) | Request::Supervise(_),
                Place::Open(index),
            ) => index + 1 == self.scopes.len(),
            _ => false,
        }
    }

    /// The children of the scopes a failure of this task's has newly begun to leave, innermost scope last.
    fn abandon_scopes(&mut self) -> Vec<TaskKey> {
        let taken = self.raised.is_some().then(|| self.state.unwind.depth());
        let from = self
            .scopes
            .iter()
            .rposition(|scope| {
                scope.abandoned
                    || !(self.state.unwind.left(scope.opened) || taken == Some(scope.opened))
            })
            .map_or(0, |kept| kept + 1);
        let mut children = Vec::new();
        for scope in &mut self.scopes[from..] {
            scope.abandoned = true;
            children.extend(scope.children.values().copied());
        }
        children
    }

    fn children(&self) -> impl Iterator<Item = TaskKey> + '_ {
        self.scopes
            .iter()
            .flat_map(|scope| scope.children.values().copied())
    }
}

struct Scheduler<'run, 'data> {
    tasks: TaskSlots<Runnable>,
    ready: Ready,
    host_ops: BTreeMap<OpId, TaskKey>,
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

pub(super) struct Scheduling<'run> {
    tasks: &'run mut TaskSlots<Runnable>,
    ready: &'run mut Ready,
    host_ops: &'run mut BTreeMap<OpId, TaskKey>,
    exit: &'run mut Option<Termination>,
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
        None,
    );
    let outcome = Scheduler {
        tasks: TaskSlots::new(root),
        ready: Ready::default(),
        host_ops: BTreeMap::new(),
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
            task.state.scope_failed = task
                .scopes
                .iter()
                .any(|scope| scope.boundary == Boundary::Guest && scope.failure.is_some());
            let result = start::activate(
                &mut task.state,
                self.memory,
                self.driver,
                self.services,
                Some(Scheduling {
                    tasks: &mut self.tasks,
                    ready: &mut self.ready,
                    host_ops: &mut self.host_ops,
                    exit: &mut self.exit,
                }),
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
                    self.abandon_scopes(task);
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
        let mut frame_count = 1usize;
        let mut cursor = caller;
        // SAFETY: The caller stays suspended until admission has copied its live call sites.
        while let Some(frame) = unsafe { cursor.as_ref() } {
            frame_count = frame_count.checked_add(1).ok_or_else(fiber::exhausted)?;
            cursor = frame.previous;
        }
        let bytes = size_of::<Runnable>()
            .checked_add(
                frame_count
                    .checked_mul(size_of::<SiteId>())
                    .ok_or_else(fiber::exhausted)?,
            )
            .and_then(|bytes| bytes.checked_add(2 * size_of::<(usize, TaskKey)>()))
            .ok_or_else(fiber::exhausted)?;
        let record = self
            .memory
            .borrow()
            .memory()
            .reserve(task.key, bytes)
            .map_err(|limit| Failure::new(Cause::Memory(Refused::Limit(Box::new(limit)))))?;
        let scope_record = self
            .memory
            .borrow()
            .memory()
            .reserve(task.key, 2 * size_of::<ScopeEntry>())
            .map_err(|limit| Failure::new(Cause::Memory(Refused::Limit(Box::new(limit)))))?;
        let mut frames = Vec::new();
        frames
            .try_reserve_exact(frame_count)
            .map_err(|_| fiber::exhausted())?;
        frames.push(site);
        // SAFETY: The caller stays suspended until admission has copied its live call sites.
        while let Some(frame) = unsafe { caller.as_ref() } {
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
            place: Place::Open(index),
            child: scope.handles.len(),
            handle,
            frames,
        };
        let cancelling = self.exit.is_some() || scope.failure.is_some();
        scope.children.insert(parent.child, key);
        scope.handles.push(ScopeEntry {
            handle,
            _record: scope_record,
        });
        let mut child = Runnable::new(key, Some(parent), child, Some(record));
        child.cancelling = cancelling;
        self.tasks[key.slot as usize] = Some(child);
        self.ready.enqueue(key.slot as usize);
        Ok(handle)
    }

    fn cancel(&mut self, key: TaskKey) {
        Scheduling {
            tasks: &mut self.tasks,
            ready: &mut self.ready,
            host_ops: &mut self.host_ops,
            exit: &mut self.exit,
        }
        .cancel(key, self.driver);
    }

    /// `[R-UNWIND]`: a failure first cancels the children of the scopes it leaves.
    fn abandon_scopes(&mut self, task: &mut Runnable) {
        for child in task.abandon_scopes() {
            self.cancel(child);
        }
    }

    fn schedule(&mut self, task: &mut Runnable) -> Progress {
        let request = task.request;
        if matches!(request, Request::Start) {
            return Progress::Resume(Reply::Ready);
        }
        self.abandon_scopes(task);
        if matches!(request, Request::Finish) {
            return self.finish_scope(task);
        }
        let waiting = task
            .scopes
            .last()
            .is_some_and(|scope| scope.boundary == Boundary::Domain);
        let leaving = matches!(
            request,
            Request::Scope(ScopeAction::Exit | ScopeAction::Unwind, _)
        );
        let stalled = std::mem::take(&mut task.stalled);
        let unwinding = task.unwinding();
        let checkpoint = !matches!(
            request,
            Request::Scope(ScopeAction::Enter, _) | Request::Spawn(_) | Request::Exit(..)
        );
        if checkpoint && !unwinding {
            let interrupted = if task.state.discarding
                || task.cancelling && !stalled && !task.state.unwind.shielded()
            {
                Some(Failure::new(Cause::Interrupted))
            } else if stalled {
                Some(Failure::new(Cause::Deadlock))
            } else {
                match task.delivery() {
                    Delivery::Clear => None,
                    Delivery::Raise(index) => task.scopes[index].failure.take(),
                    Delivery::Hold(index) => {
                        task.held = Some(index);
                        return Progress::Park;
                    }
                }
            };
            if let Some(error) = interrupted {
                task.leave_wait(&mut self.host_ops, self.driver);
                if let Some(completion) = task.completion.take() {
                    completion.discard(self.driver);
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
                task.raised = Some(error);
                self.abandon_scopes(task);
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
                    self.host_ops.insert(op, task.key);
                    return Progress::Park;
                }
            }
            Request::Exit(code, site) => Scheduling {
                tasks: &mut self.tasks,
                ready: &mut self.ready,
                host_ops: &mut self.host_ops,
                exit: &mut self.exit,
            }
            .exit(task.key, code, site, self.driver),
            Request::Channel(op) => return self.channel(task.key, op),
            Request::Scope(ScopeAction::Enter, site) => {
                if task.scopes.try_reserve(1).is_err() {
                    Reply::Failed(fiber::exhausted())
                } else {
                    task.scopes
                        .push(Scope::new(Boundary::Guest, site, task.state.unwind.depth()));
                    Reply::Ready
                }
            }
            Request::Scope(..) => unreachable!("scope exit handled before admission"),
            Request::Supervise(spawn) => {
                if task.scopes.try_reserve(1).is_err() {
                    return Progress::Resume(Reply::Failed(fiber::exhausted()));
                }
                task.scopes.push(Scope::new(
                    Boundary::Domain,
                    spawn.site,
                    task.state.unwind.depth(),
                ));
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
                return Scheduling {
                    tasks: &mut self.tasks,
                    ready: &mut self.ready,
                    host_ops: &mut self.host_ops,
                    exit: &mut self.exit,
                }
                .join(task.key, handle, Parking::Allowed);
            }
            Request::Cancel(handle) => {
                // SAFETY: The caller retains this handle for the duration of cancellation.
                let handle = unsafe { handle.as_ref() };
                Scheduling {
                    tasks: &mut self.tasks,
                    ready: &mut self.ready,
                    host_ops: &mut self.host_ops,
                    exit: &mut self.exit,
                }
                .cancel_handle(handle, self.driver);
                Reply::Ready
            }
        };
        Progress::Resume(reply)
    }

    fn retire(&mut self, parent: &Parent, key: TaskKey, outcome: Result<(), Failure>) {
        let done = outcome.is_ok();
        let fault = matches!(&outcome, Err(error) if error.cause.fault_kind().is_some());
        let mut failures: Vec<_> = match outcome {
            Ok(()) => Vec::new(),
            Err(error) if self.exit.is_none() && matches!(error.cause, Cause::Interrupted) => {
                error.suppressed
            }
            Err(error) => vec![error],
        };
        for error in &mut failures {
            let ancestors = std::iter::successors(Some(parent), |p| {
                self.tasks.get_task(p.owner)?.parent.as_ref()
            });
            error.inherit(ancestors.map(|p| p.frames.as_slice()));
        }
        let owner = self
            .tasks
            .get_task_mut(parent.owner)
            .expect("a child has a live scope owner");
        let scope = owner.scope_at(parent.place);
        scope.children.remove(&parent.child);
        // SAFETY: The parent scope retains the result slot until its last child returns.
        unsafe {
            (*parent.handle.as_ptr()).state = if done {
                TaskState::Done
            } else {
                TaskState::Cancelled
            };
        }
        let first = self.exit.is_none() && !failures.is_empty() && scope.failure.is_none();
        for error in failures {
            if let Some(exit) = &mut self.exit {
                exit.retire(key, error);
            } else {
                scope.record(error, fault && scope.boundary == Boundary::Domain);
            }
        }
        let quiescent = scope.children.is_empty();
        if first {
            let siblings: Vec<_> = scope.children.values().copied().collect();
            for sibling in siblings {
                self.cancel(sibling);
            }
        }
        let owner = self
            .tasks
            .get_task_mut(parent.owner)
            .expect("a child has a live scope owner");
        if first
            && owner.held.is_none()
            && let Place::Open(index) = parent.place
            && owner.reaches(index)
        {
            owner.leave_wait(&mut self.host_ops, self.driver);
            owner.held = Some(index);
            self.ready.remove(parent.owner.slot as usize);
        }
        let joined = owner.held.is_none()
            && matches!(owner.request, Request::Join(handle) if handle == parent.handle);
        if joined || quiescent && owner.waits_out(parent.place) {
            owner.held = None;
            self.ready.enqueue(parent.owner.slot as usize);
        }
        self.tasks.retire(key.slot as usize);
    }
}

impl Scheduling<'_> {
    fn cancel_handle(&mut self, handle: &Task, driver: &mut dyn RuntimeDriver) {
        if handle.state == TaskState::Running {
            self.cancel(
                TaskKey {
                    slot: handle.slot,
                    generation: handle.generation,
                },
                driver,
            );
        }
    }

    fn join(&mut self, key: TaskKey, handle: &mut Task, parking: Parking) -> Progress {
        let message = match handle.state {
            TaskState::Running => {
                let child = TaskKey {
                    slot: handle.slot,
                    generation: handle.generation,
                };
                let parent = self.tasks.get_task(child).and_then(|t| t.parent.as_ref());
                if parent.is_some_and(|p| p.owner == key) {
                    return match parking.check() {
                        Ok(()) => Progress::Park,
                        Err(failure) => Progress::Resume(Reply::Failed(failure)),
                    };
                }
                FOREIGN_JOIN
            }
            TaskState::Done => {
                handle.state = TaskState::Taken;
                return Progress::Resume(Reply::Ready);
            }
            TaskState::Cancelled => "joined a task that its scope cancelled",
            TaskState::Taken => "joined a task whose result was already taken",
            TaskState::Exited => "joined a task after the scope that started it exited",
        };
        Progress::Resume(Reply::Failed(Failure::new(Cause::Panic(
            message.to_owned(),
        ))))
    }

    fn exit(
        &mut self,
        key: TaskKey,
        code: u8,
        site: SiteId,
        driver: &mut dyn RuntimeDriver,
    ) -> Reply {
        let mut failure = Failure::new(Cause::Termination(code));
        if site != SiteId::CALLER {
            failure.trace.push(site);
        }
        if self.exit.is_none() {
            self.terminate(Termination::new(failure.clone(), Some(key)), driver);
        }
        Reply::Failed(failure)
    }

    fn cancel(&mut self, key: TaskKey, driver: &mut dyn RuntimeDriver) {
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
                task.leave_wait(self.host_ops, driver);
                task.held = None;
                self.ready.enqueue(key.slot as usize);
            }
        }
    }
}
