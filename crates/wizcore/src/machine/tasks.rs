//! Section 6 of Core: tasks, scopes, channels, cancellation, supervision, deadlock and termination,
//! one rule per step, on the registers the sequential machine runs.

use std::collections::VecDeque;
use std::rc::{Rc, Weak};

use super::{
    Act, CleanMode, Control, Entry, Failure, Frame, HostAction, HostCall, HostSignal, Kind,
    Machine, Pending, Regs, Return, SLICE, Schedule, Scope, ScopeKind, Signal, Slot, Stepped, Stop,
    pending_tags, plan_of, registers_tags,
};
use crate::host::{HostOp, NetRequest, Reply};
use crate::prim::{Fail, Outcome};
use crate::render;
use crate::rule::Rule;
use crate::term::{Held, Prim, Site};
use crate::value::{Capability, Captured, ChanRef, Closure, Fault, Tag, Value, tags};

const DEADLOCK: &str = "every task is blocked: the program cannot make progress";
const CANCELLED: &str = "task cancelled";
const CALLBACK_PARKED: &str = "callback-suspends: a callable entered from a foreign call tried to park, and a foreign call enters Wizzy without a scheduler turn";

#[derive(Debug)]
pub(super) struct Task {
    regs: Option<Regs>,
    start: Option<Start>,
    state: State,
    /// The scope that started it; the root has none.
    scope: Option<u32>,
    open: Vec<u32>,
    cancelled: bool,
    /// Marked by `[R-TERMINATE]`: what it fails with joins the termination primary, not a scope.
    global: bool,
    /// `[R-DEADLOCK]` woke it: it takes the deadlock where it resumes.
    deadlocked: bool,
    joiners: VecDeque<u32>,
    handle: Option<u32>,
    resume: Option<Resume>,
    /// The scopes whose wait `[R-DEADLOCK]` ended, in the order the unwind left them, each waited for again
    /// before the task finishes.
    detached: VecDeque<u32>,
}

impl Task {
    pub(super) fn root() -> Self {
        Self {
            regs: None,
            start: None,
            state: State::Running,
            scope: None,
            open: Vec::new(),
            cancelled: false,
            global: false,
            deadlocked: false,
            joiners: VecDeque::new(),
            handle: None,
            resume: None,
            detached: VecDeque::new(),
        }
    }

    /// The scopes whose failure can reach the parked task: those it opened since the innermost cleanup it is
    /// in began, and none while it unwinds.
    fn reach(&self) -> &[u32] {
        let Some(regs) = &self.regs else {
            return &[];
        };
        let unwinding = matches!(regs.control, Control::Signal(Signal::Fail(_)))
            || matches!(
                regs.frames.last(),
                Some(Frame::Op(
                    Op::Leave {
                        pending: Pending::Signal(Signal::Fail(_)),
                        ..
                    } | Op::Rejoin { .. }
                ))
            );
        if unwinding {
            return &[];
        }
        &self.open[shield(&regs.frames).unwrap_or(0)..]
    }
}

/// The count of scopes the innermost running cleanup found open.
fn shield(frames: &[Frame]) -> Option<usize> {
    frames.iter().rev().find_map(|frame| match frame {
        Frame::Clean(clean) => Some(clean.floor),
        _ => None,
    })
}

/// What a checkpoint does to the running task.
pub(super) enum Delivery {
    Raise(Box<Failure>),
    /// `[R-CHILD-FAIL]`: it waits there for this failed scope's children to retire.
    Hold(u32),
}

/// A prepared child: its thunk with the captures it took, and the trace it inherits.
#[derive(Debug)]
struct Start {
    thunk: Rc<Closure>,
    stack: Vec<(Rc<str>, crate::term::Site)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Ready,
    Running,
    Blocked(Wait),
    /// Held under `[R-CHILD-FAIL]` until the failed scope's children retire.
    Waiting(u32),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Wait {
    Host(u64),
    Send(u32),
    Receive(u32),
    Join(u32),
    Scope(u32),
}

/// What another task's step delivered to a parked one.
#[derive(Debug)]
enum Resume {
    Host(std::io::Result<Reply>),
    Sent,
    Received(Option<Value>),
}

/// A handle's view of the task a `spawn` made.
#[derive(Debug)]
pub(super) enum Handle {
    Live(u32),
    /// Retired with this result, which its scope owns until a join takes it.
    Done(Value),
    Taken,
    Cancelled,
    /// Its scope has exited.
    Exited,
}

#[derive(Debug)]
pub(super) struct ScopeState {
    owner: u32,
    /// The handles of its children, in spawn order.
    children: Vec<u32>,
    live: usize,
    failure: Option<Box<Failure>>,
    domain: bool,
    /// Whether `failure` is a fault its `supervise` contains, which only the supervisor can be given.
    contained: bool,
}

#[derive(Debug)]
pub(super) struct Chan {
    reach: Weak<ChanRef>,
    capacity: usize,
    open: bool,
    queue: VecDeque<Value>,
    senders: VecDeque<(u32, Value)>,
    receivers: VecDeque<u32>,
}

/// An operation that may park its task; a woken task performs it again from here.
#[derive(Debug)]
pub(super) enum Op {
    Host(Box<HostCall>),
    /// `value` is absent while the channel's sender queue holds it.
    Send {
        chan: Rc<ChanRef>,
        value: Option<Value>,
        held: Vec<Value>,
        site: Site,
    },
    Receive {
        chan: Rc<ChanRef>,
        held: Vec<Value>,
        site: Site,
    },
    Join {
        handle: u32,
        held: Vec<Value>,
        site: Site,
    },
    /// `[R-SCOPE]`'s exit, waiting for the children; `stuck` once `[R-DEADLOCK]` ended the wait.
    Leave {
        scope: u32,
        pending: Pending,
        site: Site,
        stuck: bool,
    },
    Domain {
        scope: u32,
        handle: u32,
        thunk: Rc<Closure>,
        limit: u32,
        restarts: u32,
        site: Site,
    },
    /// A checkpoint that holds its task: it takes the failure there once it wakes, and unwinds these values.
    Held {
        held: Vec<Value>,
        site: Site,
    },
    /// `[R-SCOPE]`: the task's last frame is done, and it waits for its detached children while any task can run.
    Rejoin {
        pending: Pending,
        root: bool,
    },
}

impl Op {
    pub(super) fn tags(&self, found: &mut Vec<Tag>) {
        match self {
            Self::Send { value, held, .. } => {
                for value in value.iter().chain(held) {
                    tags(value, found);
                }
            }
            Self::Host(call) => {
                for value in call.temps.iter().chain(&call.values) {
                    tags(value, found);
                }
            }
            Self::Receive { held, .. } | Self::Join { held, .. } | Self::Held { held, .. } => {
                for value in held {
                    tags(value, found);
                }
            }
            Self::Leave { pending, .. } | Self::Rejoin { pending, .. } => {
                pending_tags(pending, found);
            }
            Self::Domain { .. } => {}
        }
    }
}

pub(super) fn concurrent(prim: Prim) -> bool {
    matches!(
        prim,
        Prim::ChanNew
            | Prim::ChanSend
            | Prim::ChanReceive
            | Prim::ChanClose
            | Prim::TaskJoin
            | Prim::TaskCancel
            | Prim::FaultKind
            | Prim::FaultMessage
            | Prim::FaultSummary
            | Prim::FaultReport
            | Prim::FaultSite
            | Prim::FaultRestarts
            | Prim::FaultSuppressed
            | Prim::FaultPropagate
    )
}

/// The primitives that may wait on the host, parking their task on a submitted `op` until its completion.
pub(super) fn waits(prim: Prim) -> bool {
    matches!(
        prim,
        Prim::Net(_)
            | Prim::Process(_)
            | Prim::Sleep
            | Prim::ReadLine
            | Prim::ReadBytes
            | Prim::ReadUntil
            | Prim::Through(Held::Sleep | Held::ReadLine | Held::ReadBytes | Held::ReadUntil)
    )
}

fn stdin_action(read: Prim, arguments: &[Value]) -> HostAction {
    match crate::prim::stdin_operation(read, arguments) {
        Ok(operation) => HostAction::Pending(operation),
        Err(outcome) => HostAction::Ready(outcome),
    }
}

/// Machine identifiers are the least unused natural number.
fn least<V>(slots: &[Option<V>]) -> u32 {
    slots
        .iter()
        .position(Option::is_none)
        .unwrap_or(slots.len()) as u32
}

fn put<V>(slots: &mut Vec<Option<V>>, at: u32, value: V) {
    if at as usize == slots.len() {
        slots.push(Some(value));
    } else {
        slots[at as usize] = Some(value);
    }
}

fn carried(pending: Pending) -> Vec<Value> {
    match pending {
        Pending::Value(value) | Pending::Signal(Signal::Return(value, _)) => vec![value],
        Pending::Eval(_) | Pending::Signal(_) => Vec::new(),
    }
}

/// `[R-DOMAIN-FAIL]`: what a `supervise` contains.
fn is_fault(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Panic | Kind::Limit { .. } | Kind::ComponentTrap | Kind::ComponentFuel(_)
    )
}

/// A primary that is, or already carries, the deadlock.
fn carries_deadlock(failure: &Failure) -> bool {
    failure.kind == Kind::Deadlock
        || render::causes(failure).any(|cause| cause.kind == Kind::Deadlock)
}

fn drop_deadlocks(failure: &mut Failure) {
    for mut cause in std::mem::take(&mut failure.suppressed) {
        drop_deadlocks(&mut cause);
        if cause.kind == Kind::Deadlock {
            failure.suppressed.append(&mut cause.suppressed);
        } else {
            failure.suppressed.push(cause);
        }
    }
}

impl Failure {
    /// `[R-UNWIND]`: joins `failure` to this primary, which carries a deadlock once.
    pub(super) fn suppress(&mut self, mut failure: Self) {
        if carries_deadlock(self) {
            drop_deadlocks(&mut failure);
            if failure.kind == Kind::Deadlock {
                self.suppressed.append(&mut failure.suppressed);
                return;
            }
        }
        self.suppressed.push(failure);
    }

    /// `[R-TERMINATE]` keeps the first exit request primary through the initiator's local unwind.
    fn complete_termination(&mut self, mut failure: Self) {
        debug_assert!(matches!(self.kind, Kind::Terminate(_)));
        if self.same_termination(&failure) {
            *self = failure;
            return;
        }
        if let Some(request) = self.take_termination(&mut failure.suppressed) {
            *self = request;
        }
        if failure.kind == Kind::Cancel {
            for cause in failure.suppressed {
                self.suppress(cause);
            }
        } else {
            self.suppress(failure);
        }
    }

    fn same_termination(&self, other: &Self) -> bool {
        (self.kind, self.site) == (other.kind, other.site)
    }

    fn take_termination(&self, causes: &mut Vec<Self>) -> Option<Self> {
        for index in 0..causes.len() {
            if self.same_termination(&causes[index]) {
                return Some(causes.remove(index));
            }
            if let Some(request) = self.take_termination(&mut causes[index].suppressed) {
                return Some(request);
            }
        }
        None
    }
}

impl Machine<'_> {
    fn me(&self) -> u32 {
        self.current.expect("a running task")
    }

    fn task(&self, id: u32) -> &Task {
        self.tasks[id as usize].as_ref().expect("a live task")
    }

    fn task_mut(&mut self, id: u32) -> &mut Task {
        self.tasks[id as usize].as_mut().expect("a live task")
    }

    fn scope(&self, id: u32) -> &ScopeState {
        self.scopes[id as usize].as_ref().expect("an open scope")
    }

    fn scope_mut(&mut self, id: u32) -> &mut ScopeState {
        self.scopes[id as usize].as_mut().expect("an open scope")
    }

    pub(super) fn open_scopes(&self) -> usize {
        self.current.map_or(0, |id| self.task(id).open.len())
    }

    fn save(&mut self) -> Regs {
        Regs {
            control: std::mem::replace(&mut self.control, Control::Idle),
            frames: std::mem::take(&mut self.frames),
            acts: std::mem::take(&mut self.acts),
            store: std::mem::take(&mut self.store),
            stack: std::mem::take(&mut self.stack),
            calls: std::mem::replace(&mut self.calls, 0),
            fuel: std::mem::replace(&mut self.fuel, SLICE),
            due: self.due.take(),
        }
    }

    fn install(&mut self, regs: Regs) {
        self.control = regs.control;
        self.frames = regs.frames;
        self.acts = regs.acts;
        self.store = regs.store;
        self.stack = regs.stack;
        self.calls = regs.calls;
        self.fuel = regs.fuel;
        self.due = regs.due;
    }

    /// Scopes outside the current cleanup or foreign callback keep their pending cancellation.
    fn floor(&self) -> Option<usize> {
        shield(&self.frames).max(self.dirty.last().map(|entry| entry.floor))
    }

    pub(super) fn here(&self) -> Site {
        self.stack.last().map_or(Site(0), |(_, site)| *site)
    }

    /// `[R-SCHEDULE]` with no task current: `D.choose` names one of the ready tasks, or `[R-DEADLOCK]`.
    pub(super) fn schedule(&mut self) -> Stepped {
        self.host_signal();
        let block = self.ready.is_empty() && !self.host_waits.is_empty();
        if !self.ready.is_empty() || block {
            let completions = self.driver.complete(block);
            let completed = !completions.is_empty();
            for (operation, result) in completions {
                self.fire(Rule::PDriver);
                if let Some(task) = self.host_waits.remove(&operation) {
                    self.task_mut(task).resume = Some(Resume::Host(result));
                    self.wake(task);
                } else {
                    self.discard(result);
                }
            }
            if block && !completed && !self.host_signal() {
                return self.deadlock();
            }
        }
        if self.ready.is_empty() {
            if !self.host_waits.is_empty() {
                return Ok(());
            }
            return self.deadlock();
        }
        self.fire(Rule::RSchedule);
        self.offered.push(self.ready.iter().copied().collect());
        let input = self.input;
        let at = match &input.schedule {
            Schedule::Fifo => 0,
            Schedule::Explore(prefix) if self.decisions.len() >= prefix.len() => 0,
            Schedule::Replay(wanted) | Schedule::Explore(wanted) => {
                let decision = self.decisions.len();
                let wanted = wanted.get(decision).copied();
                let Some(at) =
                    wanted.and_then(|id| self.ready.iter().position(|ready| *ready == id))
                else {
                    self.stopped = Some(Stop::Diverged {
                        decision,
                        wanted,
                        runnable: self.ready.iter().copied().collect(),
                    });
                    return Ok(());
                };
                at
            }
        };
        let id = self.ready.remove(at).expect("a ready task");
        self.decisions.push(id);
        self.current = Some(id);
        let task = self.task_mut(id);
        task.state = State::Running;
        if let Some(start) = task.start.take() {
            return self.start_task(start);
        }
        let mut regs = task.regs.take().expect("a parked task keeps its registers");
        let yielded = regs.due.take();
        self.install(regs);
        let unwinding = matches!(self.control, Control::Signal(Signal::Fail(_)));
        if !unwinding
            && let Some(site) = yielded
            && let Some(delivery) = self.checkpoint(site)
        {
            let held = match std::mem::replace(&mut self.control, Control::Idle) {
                Control::Value(value) | Control::Signal(Signal::Return(value, _)) => vec![value],
                _ => Vec::new(),
            };
            self.stop(delivery, held, site);
        }
        Ok(())
    }

    fn host_signal(&mut self) -> bool {
        let Some(signal) = self.driver.signal() else {
            return false;
        };
        self.fire(Rule::PDriver);
        if signal == HostSignal::Interrupt && self.primary.is_none() {
            let root = self.task(0);
            let stack = root
                .regs
                .as_ref()
                .map_or_else(Vec::new, |regs| regs.stack.clone());
            let site = stack
                .last()
                .map_or(self.code(self.program.entry).site, |(_, site)| *site);
            self.fire(Rule::GSignal);
            self.driver.exit(130);
            self.fire(Rule::PDriver);
            self.begin_termination(
                Failure {
                    kind: Kind::Terminate(130),
                    message: "interrupted".to_string(),
                    site,
                    left: site,
                    stack,
                    suppressed: Vec::new(),
                },
                None,
            );
        } else {
            self.cancel(0);
        }
        true
    }

    /// The fuel ran out at `site`: the task goes to the back of `ready` with a full slice.
    pub(super) fn yield_now(&mut self, site: Site) {
        self.fire(Rule::RSchedule);
        let id = self.me();
        let mut regs = self.save();
        regs.due = Some(site);
        let task = self.task_mut(id);
        task.regs = Some(regs);
        task.state = State::Ready;
        self.ready.push_back(id);
        self.current = None;
    }

    fn refuse_park(&mut self, held: Vec<Value>, site: Site) {
        let failure = self.failure(Kind::Panic, CALLBACK_PARKED.to_owned(), site);
        self.raise_holding(held, Box::new(failure), site);
    }

    fn block(&mut self, op: Op, wait: Wait) {
        self.park(op, State::Blocked(wait));
    }

    fn park(&mut self, op: Op, state: State) {
        self.frames.push(Frame::Op(op));
        let id = self.me();
        let regs = self.save();
        let task = self.task_mut(id);
        task.regs = Some(regs);
        task.state = state;
        self.current = None;
    }

    /// A parked task becomes runnable and performs its operation again when it runs.
    fn wake(&mut self, id: u32) {
        let Some(task) = self.tasks[id as usize].as_mut() else {
            return;
        };
        if !matches!(task.state, State::Blocked(_) | State::Waiting(_)) {
            return;
        }
        task.state = State::Ready;
        if let Some(regs) = &mut task.regs
            && matches!(regs.control, Control::Idle)
        {
            regs.control = Control::Retry;
        }
        self.ready.push_back(id);
    }

    /// Takes a parked task off the list it waits on; a sender takes its value back.
    fn unlink(&mut self, id: u32, wait: Wait) {
        match wait {
            Wait::Host(operation) => {
                if self.host_waits.remove(&operation).is_some() {
                    self.driver.abandon(operation);
                    self.fire(Rule::PDriver);
                }
            }
            Wait::Send(chan) => {
                let Some(Some(state)) = self.chans.get_mut(chan as usize) else {
                    return;
                };
                let Some(at) = state.senders.iter().position(|(task, _)| *task == id) else {
                    return;
                };
                let (_, value) = state.senders.remove(at).expect("a queued sender");
                self.give_back(id, value);
            }
            Wait::Receive(chan) => {
                if let Some(Some(state)) = self.chans.get_mut(chan as usize) {
                    state.receivers.retain(|task| *task != id);
                }
            }
            Wait::Join(target) => {
                if let Some(Some(task)) = self.tasks.get_mut(target as usize) {
                    task.joiners.retain(|joiner| *joiner != id);
                }
            }
            Wait::Scope(_) => {}
        }
    }

    fn give_back(&mut self, id: u32, returned: Value) {
        let regs = self.task_mut(id).regs.as_mut().expect("a parked sender");
        if let Some(Frame::Op(Op::Send { value, .. })) = regs.frames.last_mut() {
            *value = Some(returned);
        }
    }

    /// `[R-CANCEL]`: marks the task and everything its open scopes started; a parked one becomes runnable.
    fn cancel(&mut self, id: u32) {
        let mut pending = vec![id];
        while let Some(id) = pending.pop() {
            if self.initiator == Some(id) {
                continue;
            }
            let Some(task) = self.tasks[id as usize].as_mut() else {
                continue;
            };
            if task.cancelled {
                continue;
            }
            task.cancelled = true;
            let state = task.state;
            let shielded_host = matches!(state, State::Blocked(Wait::Host(_)))
                && task
                    .regs
                    .as_ref()
                    .is_some_and(|regs| shield(&regs.frames).is_some());
            let open = task.open.clone();
            self.fire(Rule::RCancel);
            if let State::Blocked(wait) = state
                && !shielded_host
            {
                self.unlink(id, wait);
            }
            if matches!(state, State::Blocked(_) | State::Waiting(_)) && !shielded_host {
                self.wake(id);
            }
            for scope in open.iter().rev() {
                let children = self.live_children(*scope);
                pending.extend(children.into_iter().rev());
            }
        }
    }

    fn live_children(&self, scope: u32) -> Vec<u32> {
        self.scope(scope)
            .children
            .iter()
            .filter_map(|handle| match self.handles[*handle as usize] {
                Handle::Live(task) => Some(task),
                _ => None,
            })
            .collect()
    }

    /// What a checkpoint of the running task delivers: a deadlock it was woken into, a cancellation
    /// outside any shield, or a failed scope within reach. It takes the failure of the outermost one whose
    /// children have all retired; if none has, the outermost one holds it.
    pub(super) fn checkpoint(&mut self, site: Site) -> Option<Delivery> {
        if !self.dirty.is_empty() {
            return None;
        }
        let id = self.current?;
        if std::mem::take(&mut self.task_mut(id).deadlocked) {
            self.fire(Rule::RDeadlock);
            let failure = self.failure(Kind::Deadlock, DEADLOCK.to_string(), site);
            return Some(Delivery::Raise(Box::new(failure)));
        }
        let task = self.task(id);
        if !task.cancelled && task.open.is_empty() {
            return None;
        }
        let floor = self.floor();
        if task.cancelled && floor.is_none() {
            self.fire(Rule::RCancel);
            let failure = self.failure(Kind::Cancel, CANCELLED.to_string(), site);
            return Some(Delivery::Raise(Box::new(failure)));
        }
        let mut failed = task.open[floor.unwrap_or(0)..]
            .iter()
            .copied()
            .filter(|scope| {
                let scope = self.scope(*scope);
                scope.failure.is_some() && !scope.domain
            });
        let outermost = failed.clone().next()?;
        let retired = failed.find(|scope| self.scope(*scope).live == 0);
        self.fire(Rule::RChildFail);
        let Some(scope) = retired else {
            return Some(Delivery::Hold(outermost));
        };
        self.scope_mut(scope).failure.take().map(Delivery::Raise)
    }

    /// Ends the running task's step as a checkpoint says; `held` is what the operation still owns.
    pub(super) fn stop(&mut self, delivery: Delivery, held: Vec<Value>, site: Site) {
        match delivery {
            Delivery::Raise(failure) => self.raise_holding(held, failure, site),
            Delivery::Hold(scope) => {
                if self.due.take().is_some() {
                    self.fuel = SLICE;
                }
                self.park(Op::Held { held, site }, State::Waiting(scope));
            }
        }
    }

    fn begin_termination(&mut self, failure: Failure, initiator: Option<u32>) {
        self.fire(Rule::RTerminate);
        self.primary = Some(Box::new(failure));
        self.initiator = initiator;
        for id in 0..self.tasks.len() as u32 {
            if self.tasks[id as usize].is_some() {
                self.task_mut(id).global = true;
                self.cancel(id);
            }
        }
    }

    /// A failure begins its unwind: `[R-TERMINATE]` for the first termination, then `[R-UNWIND]` cancels the
    /// children of the scopes opened inside the current cleanup extent.
    pub(super) fn raised(&mut self, failure: &Failure) {
        if let Kind::Terminate(_) = failure.kind
            && self.primary.is_none()
        {
            self.begin_termination(failure.clone(), Some(self.me()));
        }
        let from = self.floor().unwrap_or(0);
        let open = self.task(self.me()).open.clone();
        for scope in open.get(from..).unwrap_or_default() {
            for child in self.live_children(*scope) {
                self.cancel(child);
            }
        }
    }

    pub(super) fn raise(&mut self, failure: Box<Failure>) {
        self.raised(&failure);
        self.control = Control::Signal(Signal::Fail(failure));
    }

    fn raise_holding(&mut self, held: Vec<Value>, mut failure: Box<Failure>, site: Site) {
        failure.left = site;
        self.raised(&failure);
        self.unwind_values(held, site, Pending::Signal(Signal::Fail(failure)));
    }

    /// `[R-CANCEL]`: a pending cancellation is taken where the outermost normal cleanup lifts its shield.
    pub(super) fn finish_cleanup(&mut self, mode: CleanMode, site: Site) {
        let task = self.task(self.me());
        let cancelled = task.cancelled && self.floor().is_none();
        match mode {
            CleanMode::Normal(pending) if cancelled => {
                let delivery = self.checkpoint(site).expect("a cancellation is pending");
                self.stop(delivery, carried(pending), site);
            }
            mode => self.resume(mode),
        }
    }

    /// `[R-SPAWN]`: the thunk, its captures already copied or moved, becomes a prepared child of the
    /// innermost open scope, admitted and published in `ready`.
    pub(super) fn spawn(&mut self, thunk: Value, site: Site) -> Stepped {
        self.fire(Rule::RSpawn);
        if !self.dirty.is_empty() {
            self.refuse_park(vec![thunk], site);
            return Ok(());
        }
        let Value::Closure(thunk) = thunk else {
            return Err(self.no_rule(Rule::RSpawn, "a spawn of something other than a thunk"));
        };
        let Some(&scope) = self.task(self.me()).open.last() else {
            return Err(self.no_rule(Rule::RSpawn, "a spawn outside a scope"));
        };
        match self.prepare(thunk, scope, site) {
            Ok(handle) => self.control = Control::Value(Value::Task(handle)),
            Err((thunk, failure)) => {
                self.raise_holding(vec![Value::Closure(thunk)], failure, site);
            }
        }
        Ok(())
    }

    /// The child's root admission is part of registration; a refusal leaves the thunk with the spawner.
    fn prepare(
        &mut self,
        thunk: Rc<Closure>,
        scope: u32,
        site: Site,
    ) -> Result<u32, (Rc<Closure>, Box<Failure>)> {
        if self.input.limit == 0 {
            let kind = Kind::Limit {
                limit: 0,
                attempted: 1,
            };
            let failure = Box::new(self.failure(kind, String::new(), site));
            return Err((thunk, failure));
        }
        let handle = self.handles.len() as u32;
        let global = self.primary.is_some();
        let task = Task {
            regs: None,
            start: Some(Start {
                thunk,
                stack: self.stack.clone(),
            }),
            state: State::Ready,
            scope: Some(scope),
            open: Vec::new(),
            cancelled: global,
            global,
            deadlocked: false,
            joiners: VecDeque::new(),
            handle: Some(handle),
            resume: None,
            detached: VecDeque::new(),
        };
        let id = least(&self.tasks);
        put(&mut self.tasks, id, task);
        self.handles.push(Handle::Live(id));
        let state = self.scope_mut(scope);
        state.children.push(handle);
        state.live += 1;
        let failed = state.failure.is_some();
        self.ready.push_back(id);
        if failed {
            self.fire(Rule::RChildFail);
            self.cancel(id);
        }
        Ok(handle)
    }

    /// The child's first step: its root frame, its linear captures moved into their slots, one unit of
    /// entry fuel, then the checkpoint a resumption is.
    fn start_task(&mut self, start: Start) -> Stepped {
        let Start { mut thunk, stack } = start;
        let body = self.body(thunk.code)?;
        let code = &self.program.code[thunk.code as usize];
        let (site, end) = (code.site, code.end);
        self.frames = vec![Frame::TaskRoot];
        self.stack = stack;
        self.store = vec![Slot::Empty; code.slots as usize];
        self.acts.clear();
        self.calls = 1;
        self.fuel = SLICE;
        self.due = None;
        let mut declared = Vec::with_capacity(code.entry.len());
        let closure = Rc::make_mut(&mut thunk);
        for &(capture, slot) in &code.entry {
            let taken = std::mem::replace(
                &mut closure.captures[capture as usize],
                Captured::Value(Value::Hole),
            );
            let Captured::Value(value) = taken else {
                return Err(self.no_rule(Rule::RSpawn, "a moved capture that is a cell"));
            };
            self.store[slot as usize] = Slot::Val(value);
            declared.push(slot);
        }
        self.acts.push(Act {
            base: 0,
            closure: Some(thunk),
        });
        self.frames.push(Frame::Return(Return {
            writeback: Vec::new(),
            temps: Vec::new(),
            permit: true,
            root: true,
        }));
        self.frames.push(Frame::Scope(Scope {
            declared,
            site: end,
            kind: ScopeKind::Entry {
                inout: Vec::new(),
                retiring: None,
            },
        }));
        self.fire(Rule::RCall);
        self.tick(site);
        self.control = Control::Eval(body);
        if let Some(delivery) = self.checkpoint(site) {
            self.stop(delivery, Vec::new(), site);
        }
        Ok(())
    }

    pub(super) fn open_scope(&mut self, domain: bool) -> u32 {
        self.fire(Rule::RScope);
        let owner = self.me();
        let id = least(&self.scopes);
        put(
            &mut self.scopes,
            id,
            ScopeState {
                owner,
                children: Vec::new(),
                live: 0,
                failure: None,
                domain,
                contained: false,
            },
        );
        self.task_mut(owner).open.push(id);
        id
    }

    /// `[R-SCOPE]` at the exit: wait for every child; then mark the handles exited, abandon the results no
    /// join took in spawn order, free the scope, and continue with what the exit carried.
    pub(super) fn leave(
        &mut self,
        scope: u32,
        mut pending: Pending,
        site: Site,
        mut stuck: bool,
    ) -> Stepped {
        let unwinding = matches!(pending, Pending::Signal(Signal::Fail(_)));
        if unwinding {
            let me = self.me();
            if std::mem::take(&mut self.task_mut(me).deadlocked) {
                self.fire(Rule::RDeadlock);
                let deadlock = self.failure(Kind::Deadlock, DEADLOCK.to_string(), site);
                if let Pending::Signal(Signal::Fail(primary)) = &mut pending {
                    primary.suppress(deadlock);
                }
                stuck = true;
            }
        } else {
            let left = match &pending {
                Pending::Signal(signal) => signal.site(),
                Pending::Value(_) | Pending::Eval(_) => site,
            };
            if let Some(delivery) = self.checkpoint(left) {
                self.frames.push(Frame::ScopeBody(scope, site));
                self.stop(delivery, carried(pending), left);
                return Ok(());
            }
        }
        if self.scope(scope).live > 0 && !stuck {
            self.block(
                Op::Leave {
                    scope,
                    pending,
                    site,
                    stuck,
                },
                Wait::Scope(scope),
            );
            return Ok(());
        }
        self.fire(Rule::RScope);
        let me = self.me();
        if self.task(me).open.last() != Some(&scope) {
            return Err(self.no_rule(Rule::RScope, "a scope left out of order"));
        }
        self.task_mut(me).open.pop();
        let plan = self.abandon_results(scope);
        if self.scope(scope).live > 0 {
            self.task_mut(me).detached.push_back(scope);
        } else {
            let children = self.free_scope(scope, &mut pending);
            if children
                .iter()
                .any(|child| matches!(self.handles[*child as usize], Handle::Live(_)))
            {
                return Err(self.stuck(
                    Rule::RScope,
                    super::Monitor::NotQuiescent,
                    "a scope left with a child still live".to_string(),
                ));
            }
        }
        self.run_plan(plan, site, pending);
        Ok(())
    }

    /// `[R-DROP]`: the results no join took, in spawn order; a retired child's handle is exited.
    fn abandon_results(&mut self, scope: u32) -> Vec<Entry> {
        let mut plan = Vec::new();
        for handle in self.scope(scope).children.clone() {
            let handle = &mut self.handles[handle as usize];
            if !matches!(handle, Handle::Live(_))
                && let Handle::Done(result) = std::mem::replace(handle, Handle::Exited)
            {
                plan_of(result, &mut plan);
            }
        }
        if !plan.is_empty() {
            self.fire(Rule::RDrop);
        }
        plan
    }

    /// A left scope goes, and a failure it stored joins the primary unless its `supervise` contains it; its
    /// children, if any, are the caller's.
    fn free_scope(&mut self, scope: u32, pending: &mut Pending) -> Vec<u32> {
        let state = self.scopes[scope as usize].take().expect("a left scope");
        if let Some(failure) = state.failure
            && !state.contained
            && let Pending::Signal(Signal::Fail(primary)) = pending
        {
            primary.suppress(*failure);
        }
        state.children
    }

    /// `[R-SCOPE]` before a task finishes: it waits for each detached scope in turn while any task can run.
    /// Children that still cannot run pass, with their results, to the next detached scope, or else to the
    /// scope whose child the task is; the root closes the last one's results first, and leaves its children
    /// only when nothing can run. `true` means the task may finish.
    pub(super) fn rejoin(&mut self, pending: &mut Option<Pending>, root: bool) -> bool {
        let site = self.here();
        let me = self.me();
        while let Some(&detached) = self.task(me).detached.front() {
            self.task_mut(me).deadlocked = false;
            let live = self.scope(detached).live > 0;
            if live && self.can_run(me) {
                let pending = pending
                    .take()
                    .expect("a finishing task carries its outcome");
                self.block(Op::Rejoin { pending, root }, Wait::Scope(detached));
                return false;
            }
            let task = self.task(me);
            let next = task.detached.get(1).copied().or(task.scope);
            let plan = if live && next.is_some() {
                Vec::new()
            } else {
                self.abandon_results(detached)
            };
            if !live || plan.is_empty() {
                self.task_mut(me).detached.pop_front();
                let outcome = pending
                    .as_mut()
                    .expect("a finishing task carries its outcome");
                let children = self.free_scope(detached, outcome);
                self.hand_over(children, next);
            }
            if !plan.is_empty() {
                self.frames
                    .push(if root { Frame::Main } else { Frame::TaskRoot });
                let pending = pending
                    .take()
                    .expect("a finishing task carries its outcome");
                self.run_plan(plan, site, pending);
                return false;
            }
        }
        true
    }

    fn hand_over(&mut self, children: Vec<u32>, to: Option<u32>) {
        for handle in children {
            let live = match self.handles[handle as usize] {
                Handle::Live(child) => {
                    self.task_mut(child).scope = to;
                    true
                }
                Handle::Exited => continue,
                _ => false,
            };
            if let Some(to) = to {
                let adopted = self.scope_mut(to);
                adopted.children.push(handle);
                adopted.live += usize::from(live);
            }
        }
    }

    /// `[P-DRIVER]`: a finished run abandons, in submission order, the operations a deadlock left cleanups on.
    pub(super) fn abandon_left_waits(&mut self) {
        for operation in std::mem::take(&mut self.host_waits).into_keys() {
            self.fire(Rule::PDriver);
            self.driver.abandon(operation);
        }
    }

    /// A task is ready, an outstanding host operation may still complete, or `[R-DEADLOCK]` would wake an
    /// unwinding owner other than `me`.
    fn can_run(&self, me: u32) -> bool {
        !self.ready.is_empty()
            || !self.host_waits.is_empty() && self.driver.can_complete()
            || self
                .innermost_owner(Some(me))
                .is_some_and(|owner| owner != me)
    }

    /// `[R-SUPERVISE]`: a domain scope with the thunk as its one child, and the owner waits for it.
    pub(super) fn supervise(&mut self, thunk: Value, limit: u32, site: Site) -> Stepped {
        self.fire(Rule::RSupervise);
        if !self.dirty.is_empty() {
            self.refuse_park(vec![thunk], site);
            return Ok(());
        }
        if let Some(delivery) = self.checkpoint(site) {
            self.stop(delivery, vec![thunk], site);
            return Ok(());
        }
        let Value::Closure(thunk) = thunk else {
            return Err(self.no_rule(
                Rule::RSupervise,
                "a supervise of something other than a thunk",
            ));
        };
        let scope = self.open_scope(true);
        self.incarnate(scope, thunk, limit, 0, site)
    }

    fn incarnate(
        &mut self,
        scope: u32,
        thunk: Rc<Closure>,
        limit: u32,
        restarts: u32,
        site: Site,
    ) -> Stepped {
        match self.prepare(Rc::clone(&thunk), scope, site) {
            Ok(handle) => {
                self.block(
                    Op::Domain {
                        scope,
                        handle,
                        thunk,
                        limit,
                        restarts,
                        site,
                    },
                    Wait::Scope(scope),
                );
            }
            Err((thunk, failure)) => {
                self.close_domain(scope)?;
                self.raise_holding(vec![Value::Closure(thunk)], failure, site);
            }
        }
        Ok(())
    }

    fn close_domain(&mut self, scope: u32) -> Stepped {
        let state = self.scopes[scope as usize].take().expect("an open scope");
        if state.live > 0 {
            return Err(self.stuck(
                Rule::RDomainFail,
                super::Monitor::NotQuiescent,
                "a domain left with its child live".to_string(),
            ));
        }
        for handle in &state.children {
            self.handles[*handle as usize] = Handle::Exited;
        }
        let me = self.me();
        self.task_mut(me).open.pop();
        Ok(())
    }

    /// `[R-DOMAIN-FAIL]` and `[R-RESTART]` once the domain's child has retired.
    fn settle(
        &mut self,
        scope: u32,
        handle: u32,
        thunk: Rc<Closure>,
        limit: u32,
        restarts: u32,
        site: Site,
    ) -> Stepped {
        if let Some(delivery) = self.checkpoint(site) {
            self.fire(Rule::RDomainFail);
            self.frames.push(Frame::ScopeBody(scope, site));
            self.stop(delivery, Vec::new(), site);
            return Ok(());
        }
        if self.scope(scope).live > 0 {
            let op = Op::Domain {
                scope,
                handle,
                thunk,
                limit,
                restarts,
                site,
            };
            self.block(op, Wait::Scope(scope));
            return Ok(());
        }
        let result = self.program.result;
        match self.scope_mut(scope).failure.take() {
            None => {
                if let Handle::Done(value) =
                    std::mem::replace(&mut self.handles[handle as usize], Handle::Taken)
                {
                    self.close_domain(scope)?;
                    self.control = Control::Value(Value::datum(result, 0, vec![value]));
                } else {
                    let failure = Box::new(self.failure(Kind::Cancel, CANCELLED.to_string(), site));
                    self.frames.push(Frame::ScopeBody(scope, site));
                    self.raise(failure);
                }
            }
            Some(failure) if is_fault(failure.kind) => {
                self.fire(Rule::RDomainFail);
                if restarts < limit {
                    self.fire(Rule::RRestart);
                    let fresh = Rc::new(Closure::clone(&thunk));
                    return self.incarnate(scope, fresh, limit, restarts + 1, site);
                }
                self.close_domain(scope)?;
                let fault = Value::Fault(Rc::new(Fault {
                    failure: *failure,
                    restarts,
                    site,
                }));
                self.control = Control::Value(Value::datum(result, 1, vec![fault]));
            }
            Some(failure) => {
                self.fire(Rule::RDomainFail);
                self.frames.push(Frame::ScopeBody(scope, site));
                self.raise_holding(Vec::new(), failure, site);
            }
        }
        Ok(())
    }

    /// A child's root returned: its result goes to its handle, its joiners wake in order, and it retires.
    pub(super) fn finish_task(&mut self, value: Value) {
        let me = self.me();
        let handle = self.task(me).handle.expect("a child has a handle");
        self.handles[handle as usize] = Handle::Done(value);
        self.retire_task();
    }

    /// A child's unwind reached its root: `[R-CHILD-FAIL]`, or the termination primary, or a cancellation the
    /// scope that asked for it swallows.
    pub(super) fn task_failed(&mut self, signal: Signal) -> Stepped {
        let Signal::Fail(failure) = signal else {
            return Err(self.no_rule(Rule::RCall, "a break that leaves its task"));
        };
        let me = self.me();
        let task = self.task(me);
        let (scope, global) = (task.scope, task.global);
        let handle = task.handle.expect("a child has a handle");
        self.handles[handle as usize] = Handle::Cancelled;
        if global {
            let initiator = self.initiator == Some(me);
            self.terminated_with(*failure, initiator);
        } else if let Some(scope) = scope {
            let first = self.scope(scope).failure.is_none();
            // `[R-CANCEL]`: the scope swallows a cancellation; only what its cleanup raised is a child failure.
            let failed = if failure.kind == Kind::Cancel {
                let failed = !failure.suppressed.is_empty();
                for cause in failure.suppressed {
                    self.store_failure(scope, Box::new(cause), false);
                }
                failed
            } else {
                let contained = self.scope(scope).domain && is_fault(failure.kind);
                self.store_failure(scope, failure, contained);
                true
            };
            if first && failed {
                self.fire(Rule::RChildFail);
                for child in self.live_children(scope) {
                    if child != me {
                        self.cancel(child);
                    }
                }
                let owner = self.scope(scope).owner;
                self.hold(owner, scope);
            }
        }
        self.retire_task();
        Ok(())
    }

    fn store_failure(&mut self, scope: u32, failure: Box<Failure>, contained: bool) {
        let state = self.scope_mut(scope);
        if let Some(primary) = &mut state.failure {
            primary.suppress(*failure);
        } else {
            state.contained = contained;
            state.failure = Some(failure);
        }
    }

    /// `[R-CHILD-FAIL]`: a failed scope within its owner's reach takes the owner from its wait or `ready`.
    fn hold(&mut self, owner: u32, scope: u32) {
        if self.scope(scope).domain || !self.task(owner).reach().contains(&scope) {
            return;
        }
        match self.task(owner).state {
            State::Blocked(wait) => {
                self.unlink(owner, wait);
                self.task_mut(owner).state = State::Waiting(scope);
            }
            State::Ready => {
                self.ready.retain(|id| *id != owner);
                self.task_mut(owner).state = State::Waiting(scope);
            }
            State::Waiting(_) | State::Running => {}
        }
    }

    /// What a task under `[R-TERMINATE]` ends with joins the primary: a cancellation's causes, or the
    /// failure itself. Settle the original request using the initiator's unwind.
    fn terminated_with(&mut self, failure: Failure, initiator: bool) {
        if initiator {
            self.initiator = None;
            self.primary
                .as_mut()
                .expect("an initiating task has a primary exit request")
                .complete_termination(failure);
            return;
        }
        match failure.kind {
            Kind::Cancel => self.terminated.extend(failure.suppressed),
            _ => self.terminated.push(failure),
        }
    }

    fn retire_task(&mut self) {
        let me = self.me();
        let task = self.tasks[me as usize].take().expect("a live task");
        let _ = self.save();
        self.current = None;
        for joiner in task.joiners {
            self.wake(joiner);
        }
        if let Some(scope) = task.scope {
            let state = self.scope_mut(scope);
            state.live -= 1;
            if state.live == 0 {
                let owner = state.owner;
                let waits = match self.tasks[owner as usize].as_ref().map(|task| task.state) {
                    Some(State::Blocked(Wait::Scope(waited)) | State::Waiting(waited)) => {
                        waited == scope
                    }
                    _ => false,
                };
                if waits {
                    self.wake(owner);
                }
            }
        }
    }

    /// The root's unwind reached `main`'s frame: `[R-MAIN]`, with the termination primary when there is one.
    pub(super) fn root_failed(&mut self, failure: Box<Failure>) {
        let Some(mut primary) = self.primary.take() else {
            self.finish_failure(&failure);
            return;
        };
        if self.initiator == Some(0) {
            self.initiator = None;
            primary.complete_termination(*failure);
        } else {
            self.terminated_with(*failure, false);
        }
        for failure in std::mem::take(&mut self.terminated) {
            primary.suppress(failure);
        }
        self.finish_failure(&primary);
    }

    /// `Control::Retry`: the operation on top of the frames, performed again.
    pub(super) fn retry(&mut self) -> Stepped {
        let Some(Frame::Op(op)) = self.frames.pop() else {
            return Err(self.no_rule(Rule::GMachine, "a retry with no parked operation"));
        };
        match op {
            Op::Host(call) => self.finish_host(*call),
            Op::Send {
                chan,
                value,
                held,
                site,
            } => self.send(chan, value, held, site),
            Op::Receive { chan, held, site } => self.receive(chan, held, site),
            Op::Join { handle, held, site } => {
                self.join(handle, held, site);
                Ok(())
            }
            Op::Leave {
                scope,
                pending,
                site,
                stuck,
            } => self.leave(scope, pending, site, stuck),
            Op::Held { held, site } => {
                let Some(delivery) = self.checkpoint(site) else {
                    return Err(self.no_rule(Rule::RChildFail, "a held task with nothing to take"));
                };
                self.stop(delivery, held, site);
                Ok(())
            }
            Op::Rejoin { pending, root } => {
                self.frames
                    .push(if root { Frame::Main } else { Frame::TaskRoot });
                self.control = match pending {
                    Pending::Value(value) => Control::Value(value),
                    Pending::Eval(term) => Control::Eval(term),
                    Pending::Signal(signal) => Control::Signal(signal),
                };
                Ok(())
            }
            Op::Domain {
                scope,
                handle,
                thunk,
                limit,
                restarts,
                site,
            } => self.settle(scope, handle, thunk, limit, restarts, site),
        }
    }

    pub(super) fn start_host(&mut self, call: HostCall) -> Stepped {
        let action = match call.prim {
            Prim::Process(op) => self.begin_process(op, &call.values)?,
            Prim::Net(op) => self.begin_net(op, &call.values)?,
            Prim::Sleep | Prim::Through(Held::Sleep) => {
                let milliseconds = match (call.prim, call.values.as_slice()) {
                    (Prim::Sleep, [Value::Int(ms)])
                    | (
                        Prim::Through(Held::Sleep),
                        [Value::Capability(Capability::Clock), Value::Int(ms)],
                    ) => *ms,
                    _ => return Err(self.no_rule(Rule::PHost, "a malformed timer request")),
                };
                if milliseconds < 0 {
                    HostAction::Ready(Outcome::Failed {
                        fail: Fail::Panic("sleep_ms needs a duration >= 0".to_string()),
                        rest: vec![],
                    })
                } else {
                    HostAction::Pending(HostOp::Sleep {
                        ms: milliseconds as u64,
                    })
                }
            }
            Prim::ReadLine | Prim::ReadBytes | Prim::ReadUntil => {
                stdin_action(call.prim, &call.values)
            }
            Prim::Through(held @ (Held::ReadLine | Held::ReadBytes | Held::ReadUntil)) => {
                match call.values.split_first() {
                    Some((Value::Capability(Capability::Console), arguments)) => {
                        stdin_action(held.ambient(), arguments)
                    }
                    _ => HostAction::Ready(Outcome::Undefined(
                        "a call through a capability that does not hold its effect",
                    )),
                }
            }
            _ => return Err(self.no_rule(Rule::PDriver, "a primitive without a host request")),
        };
        match action {
            HostAction::Ready(outcome) => {
                self.finish_primitive(call.prim, call.writeback, call.temps, call.site, outcome)
            }
            HostAction::Pending(request) => {
                if !self.dirty.is_empty() {
                    let failure = self.failure(Kind::Panic, CALLBACK_PARKED.to_owned(), call.site);
                    self.abort_host(call, Delivery::Raise(Box::new(failure)));
                    return Ok(());
                }
                if let Some(delivery) = self.checkpoint(call.site) {
                    self.abort_host(call, delivery);
                    return Ok(());
                }
                self.fire(Rule::PDriver);
                let operation = self.driver.submit(request);
                if self.host_waits.insert(operation, self.me()).is_some() {
                    return Err(self.no_rule(Rule::PDriver, "duplicate pending operation"));
                }
                self.block(Op::Host(Box::new(call)), Wait::Host(operation));
                Ok(())
            }
        }
    }

    fn abort_host(&mut self, mut call: HostCall, delivery: Delivery) {
        call.temps.extend(call.values);
        self.stop(delivery, call.temps, call.site);
    }

    fn discard(&mut self, reply: std::io::Result<Reply>) {
        match reply {
            Ok(Reply::Socket { handle, .. } | Reply::Listening { handle, .. }) => {
                self.fire(Rule::PDriver);
                let _ = self.driver.network(NetRequest::Close { handle });
            }
            Ok(Reply::Stdin {
                octets: Some(octets),
                runs,
            }) => self.driver.restore_stdin(&runs, octets),
            _ => {}
        }
    }

    fn finish_host(&mut self, call: HostCall) -> Stepped {
        let me = self.me();
        let resume = self.task_mut(me).resume.take();
        if let Some(delivery) = self.checkpoint(call.site) {
            if let Some(Resume::Host(reply)) = resume {
                self.discard(reply);
            }
            self.abort_host(call, delivery);
            return Ok(());
        }
        let Some(Resume::Host(reply)) = resume else {
            return Err(self.no_rule(Rule::PDriver, "a host call resumed without a reply"));
        };
        let outcome = match call.prim {
            Prim::Process(op) => self.finish_process(op, &call.values, reply),
            Prim::Net(op) => self.finish_net(op, &call.values, reply),
            Prim::Sleep | Prim::Through(Held::Sleep) => match reply {
                Ok(Reply::Done) => Outcome::Done {
                    value: Value::unit(),
                    inout: vec![],
                    rest: vec![],
                },
                Err(error) => Outcome::Failed {
                    fail: Fail::Panic(format!("sleep failed: {error}")),
                    rest: vec![],
                },
                Ok(_) => Outcome::Undefined("a timer received a non-timer reply"),
            },
            Prim::ReadLine | Prim::ReadBytes | Prim::ReadUntil => {
                crate::prim::stdin_read(self.program, call.prim, reply)
            }
            Prim::Through(held @ (Held::ReadLine | Held::ReadBytes | Held::ReadUntil)) => {
                crate::prim::stdin_read(self.program, held.ambient(), reply)
            }
            _ => return Err(self.no_rule(Rule::PDriver, "a host reply for a non-host primitive")),
        };
        self.finish_primitive(call.prim, call.writeback, call.temps, call.site, outcome)
    }

    /// The primitives of section 6 and `Fault`'s builtins; `held` is what the call releases once it is done.
    pub(super) fn concurrent(
        &mut self,
        prim: Prim,
        values: Vec<Value>,
        temps: Vec<Value>,
        site: Site,
    ) -> Stepped {
        let mut values = values.into_iter();
        let first = values.next().unwrap_or(Value::Hole);
        let mut held = temps;
        let program = &*self.program;
        let done = |machine: &mut Self, value: Value, held: Vec<Value>| {
            machine.unwind_values(held, site, Pending::Value(value));
            Ok(())
        };
        match prim {
            Prim::ChanNew => {
                let Value::Int(capacity) = first else {
                    return Err(self.no_rule(Rule::RChannel, "a capacity that is no Int"));
                };
                let Ok(capacity) = usize::try_from(capacity) else {
                    let failure = Box::new(self.failure(
                        Kind::Panic,
                        format!("channel capacity {capacity} is negative"),
                        site,
                    ));
                    self.raise_holding(held, failure, site);
                    return Ok(());
                };
                let id = least(&self.chans);
                let reach = Rc::new(ChanRef(id));
                put(
                    &mut self.chans,
                    id,
                    Chan {
                        reach: Rc::downgrade(&reach),
                        capacity,
                        open: true,
                        queue: VecDeque::new(),
                        senders: VecDeque::new(),
                        receivers: VecDeque::new(),
                    },
                );
                done(self, Value::Channel(reach), held)
            }
            Prim::ChanSend | Prim::ChanReceive | Prim::ChanClose => {
                let Value::Channel(chan) = &first else {
                    return Err(self.no_rule(Rule::RSend, "a channel operation on no channel"));
                };
                let chan = Rc::clone(chan);
                held.push(first);
                match prim {
                    Prim::ChanSend => {
                        let value = values.next().unwrap_or(Value::Hole);
                        self.send(chan, Some(value), held, site)
                    }
                    Prim::ChanReceive => self.receive(chan, held, site),
                    _ => {
                        if let Some(delivery) = self.checkpoint(site) {
                            self.stop(delivery, held, site);
                            return Ok(());
                        }
                        self.close_channel(chan.0);
                        done(self, Value::unit(), held)
                    }
                }
            }
            Prim::TaskJoin => {
                let Value::Task(handle) = first else {
                    return Err(self.no_rule(Rule::RJoin, "a join of no task"));
                };
                self.join(handle, held, site);
                Ok(())
            }
            Prim::TaskCancel => {
                let Value::Task(handle) = first else {
                    return Err(self.no_rule(Rule::RCancelTask, "a cancel of no task"));
                };
                if let Some(delivery) = self.checkpoint(site) {
                    self.stop(delivery, held, site);
                    return Ok(());
                }
                if let Handle::Live(task) = self.handles[handle as usize] {
                    self.cancel(task);
                }
                done(self, Value::unit(), held)
            }
            _ => {
                let Value::Fault(fault) = &first else {
                    return Err(self.no_rule(Rule::RDomainFail, "a fault method on no fault"));
                };
                let fault = Rc::clone(fault);
                held.push(first);
                let failure = &fault.failure;
                let shown =
                    |text| Value::str(&crate::prim::redacted(self.remembered.as_deref(), text));
                let value = match prim {
                    Prim::FaultKind => {
                        let kind = match failure.kind {
                            Kind::Limit { .. } | Kind::ComponentFuel(_) => "ResourceLimit",
                            Kind::ComponentTrap => "ComponentTrap",
                            _ => "Panic",
                        };
                        let data = program.fault_kind;
                        let Some(ctor) = program.data[data as usize]
                            .ctors
                            .iter()
                            .position(|ctor| &*ctor.name == kind)
                        else {
                            return Err(
                                self.no_rule(Rule::RDomainFail, "a FaultKind without the kind")
                            );
                        };
                        Value::datum(data, ctor as u32, Vec::new())
                    }
                    Prim::FaultMessage => shown(match failure.kind {
                        Kind::Limit { .. } | Kind::ComponentFuel(_) => render::headline(failure),
                        _ => failure.message.clone(),
                    }),
                    Prim::FaultSummary => shown(render::summary(failure)),
                    Prim::FaultReport => shown(render::failure(program, failure)),
                    Prim::FaultSite => shown(render::site(program, failure.site).to_owned()),
                    Prim::FaultRestarts => Value::Int(i64::from(fault.restarts)),
                    Prim::FaultSuppressed => Value::List(
                        failure
                            .suppressed
                            .iter()
                            .filter(|cause| {
                                !matches!(cause.kind, Kind::Cancel | Kind::Terminate(_))
                            })
                            .map(|cause| {
                                Value::Fault(Rc::new(Fault {
                                    failure: cause.clone(),
                                    restarts: fault.restarts,
                                    site: fault.site,
                                }))
                            })
                            .collect(),
                    ),
                    _ => {
                        let mut raised = Box::new(failure.clone());
                        raised.stack.push((Rc::from("supervise"), fault.site));
                        self.raise_holding(held, raised, site);
                        return Ok(());
                    }
                };
                done(self, value, held)
            }
        }
    }

    /// `[R-SEND]`, a suspension point.
    fn send(
        &mut self,
        chan: Rc<ChanRef>,
        value: Option<Value>,
        mut held: Vec<Value>,
        site: Site,
    ) -> Stepped {
        let me = self.me();
        let sent = matches!(self.task_mut(me).resume.take(), Some(Resume::Sent));
        if let Some(delivery) = self.checkpoint(site) {
            held.extend(value);
            self.stop(delivery, held, site);
            return Ok(());
        }
        if sent {
            self.unwind_values(held, site, Pending::Value(Value::unit()));
            return Ok(());
        }
        let Some(value) = value else {
            return Err(self.no_rule(Rule::RSend, "a send woken with nothing to send"));
        };
        let id = chan.0;
        let Some(Some(state)) = self.chans.get_mut(id as usize) else {
            return Err(self.no_rule(Rule::RSend, "a send to a retired channel"));
        };
        if !state.open {
            held.push(value);
            let failure =
                Box::new(self.failure(Kind::Panic, "sent on a closed channel".to_string(), site));
            self.raise_holding(held, failure, site);
            return Ok(());
        }
        if let Some(receiver) = state.receivers.pop_front() {
            self.task_mut(receiver).resume = Some(Resume::Received(Some(value)));
            self.wake(receiver);
        } else if state.queue.len() < state.capacity {
            state.queue.push_back(value);
        } else if !self.dirty.is_empty() {
            held.push(value);
            self.refuse_park(held, site);
            return Ok(());
        } else {
            state.senders.push_back((me, value));
            let op = Op::Send {
                chan,
                value: None,
                held,
                site,
            };
            self.block(op, Wait::Send(id));
            return Ok(());
        }
        self.unwind_values(held, site, Pending::Value(Value::unit()));
        Ok(())
    }

    /// `[R-RECEIVE]`, a suspension point; a value already delivered is the receiver's to clean if it fails.
    fn receive(&mut self, chan: Rc<ChanRef>, mut held: Vec<Value>, site: Site) -> Stepped {
        let me = self.me();
        let resume = self.task_mut(me).resume.take();
        if let Some(delivery) = self.checkpoint(site) {
            if let Some(Resume::Received(Some(value))) = resume {
                held.push(value);
            }
            self.stop(delivery, held, site);
            return Ok(());
        }
        let option = self.program.option;
        let answer = |value: Option<Value>| match value {
            Some(value) => Value::datum(option, 0, vec![value]),
            None => Value::datum(option, 1, Vec::new()),
        };
        if let Some(Resume::Received(value)) = resume {
            self.unwind_values(held, site, Pending::Value(answer(value)));
            return Ok(());
        }
        let id = chan.0;
        let Some(Some(state)) = self.chans.get_mut(id as usize) else {
            return Err(self.no_rule(Rule::RReceive, "a receive from a retired channel"));
        };
        let (taken, sender) = if let Some(front) = state.queue.pop_front() {
            let sender = state.senders.pop_front().map(|(sender, value)| {
                state.queue.push_back(value);
                sender
            });
            (Some(front), sender)
        } else if let Some((sender, value)) = state.senders.pop_front() {
            (Some(value), Some(sender))
        } else if !state.open {
            (None, None)
        } else if !self.dirty.is_empty() {
            self.refuse_park(held, site);
            return Ok(());
        } else {
            state.receivers.push_back(me);
            self.block(Op::Receive { chan, held, site }, Wait::Receive(id));
            return Ok(());
        };
        if let Some(sender) = sender {
            self.task_mut(sender).resume = Some(Resume::Sent);
            self.wake(sender);
        }
        self.unwind_values(held, site, Pending::Value(answer(taken)));
        Ok(())
    }

    /// `[R-CLOSE-CHANNEL]`: receivers take the queue in order, then `None`; senders wake to the panic.
    fn close_channel(&mut self, id: u32) {
        let Some(Some(state)) = self.chans.get_mut(id as usize) else {
            return;
        };
        state.open = false;
        let mut receivers = Vec::new();
        while let Some(receiver) = state.receivers.pop_front() {
            receivers.push((receiver, state.queue.pop_front()));
        }
        let senders: Vec<(u32, Value)> = state.senders.drain(..).collect();
        for (receiver, value) in receivers {
            self.task_mut(receiver).resume = Some(Resume::Received(value));
            self.wake(receiver);
        }
        for (sender, value) in senders {
            self.give_back(sender, value);
            self.wake(sender);
        }
    }

    /// `[R-JOIN]`, a suspension point.
    fn join(&mut self, handle: u32, held: Vec<Value>, site: Site) {
        if let Some(delivery) = self.checkpoint(site) {
            self.stop(delivery, held, site);
            return;
        }
        let message = match &self.handles[handle as usize] {
            Handle::Done(_) => {
                let Handle::Done(result) =
                    std::mem::replace(&mut self.handles[handle as usize], Handle::Taken)
                else {
                    unreachable!("a finished handle")
                };
                self.unwind_values(held, site, Pending::Value(result));
                return;
            }
            Handle::Live(_) if !self.dirty.is_empty() => {
                self.refuse_park(held, site);
                return;
            }
            Handle::Live(task) => {
                let task = *task;
                let me = self.me();
                let target = self.task_mut(task);
                if !target.joiners.contains(&me) {
                    target.joiners.push_back(me);
                }
                let op = Op::Join { handle, held, site };
                self.block(op, Wait::Join(task));
                return;
            }
            Handle::Exited => "joined a task after the scope that started it exited",
            Handle::Cancelled => "joined a task that its scope cancelled",
            Handle::Taken => "joined a task whose result was already taken",
        };
        let failure = Box::new(self.failure(Kind::Panic, message.to_string(), site));
        self.raise_holding(held, failure, site);
    }

    /// `[R-CHANNEL]`: a channel no value reaches any more retires, and the running task abandons its
    /// queue, oldest first, as the next entries of the plan it runs, or directly after the step at `site`.
    pub(super) fn release_channels(&mut self, site: Site) {
        if matches!(self.control, Control::Idle | Control::Retry) {
            return;
        }
        let mut plan = Vec::new();
        let mut retired = 0;
        for slot in &mut self.chans {
            if slot
                .as_ref()
                .is_some_and(|chan| chan.reach.strong_count() == 0)
            {
                let chan = slot.take().expect("a live channel");
                for value in chan.queue {
                    plan_of(value, &mut plan);
                }
                retired += 1;
            }
        }
        for _ in 0..retired {
            self.fire(Rule::RChannel);
        }
        if plan.is_empty() {
            return;
        }
        self.fire(Rule::RDrop);
        if let Some(Frame::Clean(clean)) = self.frames.last_mut() {
            for entry in plan.into_iter().rev() {
                clean.plan.push_front(entry);
            }
            return;
        }
        let pending = match std::mem::replace(&mut self.control, Control::Idle) {
            Control::Value(value) => Pending::Value(value),
            Control::Eval(term) => Pending::Eval(term),
            Control::Signal(signal) => Pending::Signal(signal),
            Control::Retry | Control::Idle => unreachable!("checked above"),
        };
        self.run_plan(plan, site, pending);
    }

    /// `[R-DEADLOCK]`: nothing can run. An unwinding owner parked for its own children is woken first,
    /// innermost first; then a root parked in a wait takes the deadlock there.
    fn deadlock(&mut self) -> Stepped {
        if let Some(owner) = self.innermost_owner(None) {
            self.fire(Rule::RDeadlock);
            self.task_mut(owner).deadlocked = true;
            self.wake(owner);
            return Ok(());
        }
        if let Some(root) = self.tasks[0].as_ref()
            && matches!(root.state, State::Blocked(_) | State::Waiting(_))
        {
            if let State::Blocked(wait) = root.state {
                self.unlink(0, wait);
            }
            self.fire(Rule::RDeadlock);
            self.task_mut(0).deadlocked = true;
            self.wake(0);
            return Ok(());
        }
        Err(self.no_rule(Rule::RDeadlock, "nothing can run and no root waits"))
    }

    /// The unwinding owner, `also` among them, none of whose descendants is one.
    fn innermost_owner(&self, also: Option<u32>) -> Option<u32> {
        let owners: Vec<u32> = (0..self.tasks.len() as u32)
            .filter(|id| Some(*id) == also || self.unwinding_owner(*id))
            .collect();
        owners.iter().copied().find(|owner| {
            !owners
                .iter()
                .any(|other| other != owner && self.descends(*other, *owner))
        })
    }

    /// Parked at a scope its unwind is leaving.
    fn unwinding_owner(&self, id: u32) -> bool {
        let Some(task) = self.tasks[id as usize].as_ref() else {
            return false;
        };
        let Some(regs) = &task.regs else {
            return false;
        };
        matches!(task.state, State::Blocked(Wait::Scope(_)))
            && matches!(
                regs.frames.last(),
                Some(Frame::Op(
                    Op::Leave {
                        pending: Pending::Signal(Signal::Fail(_)),
                        stuck: false,
                        ..
                    } | Op::Rejoin { root: false, .. }
                ))
            )
    }

    /// Whether `task` was started, through scopes, by `ancestor`.
    fn descends(&self, task: u32, ancestor: u32) -> bool {
        let mut at = task;
        while let Some(scope) = self.tasks[at as usize].as_ref().and_then(|task| task.scope) {
            let Some(state) = self.scopes[scope as usize].as_ref() else {
                return false;
            };
            if state.owner == ancestor {
                return true;
            }
            at = state.owner;
        }
        false
    }

    /// The owners every task, queue, waiting sender and handle holds beside the running registers.
    pub(super) fn held_tags(&self, found: &mut Vec<Tag>) {
        for task in self.tasks.iter().flatten() {
            if let Some(regs) = &task.regs {
                registers_tags(&regs.control, &regs.frames, &regs.store, found);
            }
            if let Some(start) = &task.start {
                for captured in &start.thunk.captures {
                    if let Captured::Value(value) = captured {
                        tags(value, found);
                    }
                }
            }
            if let Some(Resume::Received(Some(value))) = &task.resume {
                tags(value, found);
            }
        }
        for chan in self.chans.iter().flatten() {
            for value in chan
                .queue
                .iter()
                .chain(chan.senders.iter().map(|(_, value)| value))
            {
                tags(value, found);
            }
        }
        for handle in &self.handles {
            if let Handle::Done(value) = handle {
                tags(value, found);
            }
        }
    }

    /// T7 when the machine finishes: every task but the root has retired, unless `[R-DEADLOCK]` left it
    /// blocked inside a shielded cleanup, or in a scope one opened.
    pub(super) fn quiescent(&self) -> Result<(), super::Stuck> {
        for task in self.tasks.iter().flatten() {
            let mut at = Some(task);
            let shielded = std::iter::from_fn(|| {
                let task = at?;
                let owner = task.scope.map(|scope| self.scope(scope).owner);
                at = owner.map(|owner| self.task(owner));
                Some(task)
            })
            .any(|task| {
                task.regs
                    .as_ref()
                    .is_some_and(|regs| shield(&regs.frames).is_some())
            });
            if task.handle.is_some()
                && !(matches!(task.state, State::Blocked(_) | State::Waiting(_)) && shielded)
            {
                return Err(self.stuck(
                    Rule::RMain,
                    super::Monitor::NotQuiescent,
                    "the machine finished with a task that could still run".to_string(),
                ));
            }
        }
        Ok(())
    }

    /// T11's exception: what a task left blocked inside a shielded cleanup holds, and what is queued in a
    /// channel only such a task reaches.
    pub(super) fn stranded(&self) -> Vec<Tag> {
        let mut found = Vec::new();
        for task in self
            .tasks
            .iter()
            .flatten()
            .filter(|task| task.handle.is_some())
        {
            if let Some(regs) = &task.regs {
                registers_tags(&regs.control, &regs.frames, &regs.store, &mut found);
            }
        }
        for scope in self.scopes.iter().flatten() {
            if self.tasks[scope.owner as usize]
                .as_ref()
                .is_some_and(|task| task.handle.is_some())
            {
                for child in &scope.children {
                    if let Handle::Done(value) = &self.handles[*child as usize] {
                        tags(value, &mut found);
                    }
                }
            }
        }
        for chan in self.chans.iter().flatten() {
            for value in chan
                .queue
                .iter()
                .chain(chan.senders.iter().map(|(_, value)| value))
            {
                tags(value, &mut found);
            }
        }
        found
    }
}
