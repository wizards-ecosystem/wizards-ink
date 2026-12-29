pub mod channels;

use std::cell::RefCell;
use std::collections::{BTreeSet, VecDeque};
use std::ops::{Deref, DerefMut};

use wizir::ids::ModuleId;
use wizir::run_world::Locations;
use wizir::span::Span;

use crate::execution::{FailureCause, GuestMemory, MemoryCharge, MemoryLimit, TaskKey};
use crate::interp::Panic;
use crate::interp::report::{failure_location, render_with, suppressed_causes};
use crate::interp::value::{Fault, Heap, TaskResult, Value};
use crate::runtime::RuntimeDriver;

/// The first termination request owns the outcome. Its task may still be unwinding
/// while other tasks retire. Keep their failures in retirement order until that
/// unwind has supplied the complete primary failure.
#[derive(Debug)]
pub struct Termination {
    primary: Box<Panic>,
    initiator: Option<TaskKey>,
    suppressed: Vec<Panic>,
}

impl Termination {
    pub fn new(primary: Box<Panic>, initiator: Option<TaskKey>) -> Self {
        debug_assert!(primary.cause.termination().is_some());
        Self {
            primary,
            initiator,
            suppressed: Vec::new(),
        }
    }

    pub fn initiated_by(&self, key: TaskKey) -> bool {
        self.initiator == Some(key)
    }

    pub fn retire(&mut self, key: TaskKey, failure: Panic) {
        if self.initiated_by(key) {
            self.primary.complete_termination(failure);
            self.initiator = None;
        } else if failure.cause.is_cancellation() {
            self.suppressed.extend(failure.suppressed);
        } else {
            self.suppressed.push(failure);
        }
    }

    pub fn root_outcome(
        exit: Option<Self>,
        outcome: Result<Value, Box<Panic>>,
    ) -> Result<Value, Box<Panic>> {
        let Some(mut exit) = exit else {
            return outcome;
        };
        if let Err(failure) = outcome {
            exit.retire(TaskKey::ROOT, *failure);
        }
        for failure in exit.suppressed {
            exit.primary.suppress(failure);
        }
        Err(exit.primary)
    }
}

/// Task slots retain their generations when a task retires. An engine supplies each slot's continuation.
#[derive(Debug)]
pub struct TaskSlots<T> {
    slots: Vec<Option<T>>,
    generations: Vec<u64>,
    free: BTreeSet<usize>,
}

impl<T> TaskSlots<T> {
    pub fn new(root: T) -> Self {
        Self {
            slots: vec![Some(root)],
            generations: vec![0],
            free: BTreeSet::new(),
        }
    }

    pub fn allocate(&mut self) -> TaskKey {
        let (slot, generation) = if let Some(slot) = self.free.pop_first() {
            let generation = self.generations[slot]
                .checked_add(1)
                .expect("a scheduler task generation is exhausted");
            self.generations[slot] = generation;
            (slot, generation)
        } else {
            self.slots.push(None);
            self.generations.push(0);
            (self.slots.len() - 1, 0)
        };
        TaskKey {
            slot: u32::try_from(slot).expect("the scheduler supports at most u32::MAX task slots"),
            generation,
        }
    }

    pub fn retire(&mut self, slot: usize) {
        assert!(self.slots[slot].is_none());
        let was_live = self.free.insert(slot);
        assert!(was_live, "a task slot retires once");
    }

    pub fn get_task(&self, key: TaskKey) -> Option<&T> {
        let slot = key.slot as usize;
        (self.generations.get(slot) == Some(&key.generation))
            .then(|| self.slots[slot].as_ref())
            .flatten()
    }

    pub fn get_task_mut(&mut self, key: TaskKey) -> Option<&mut T> {
        let slot = key.slot as usize;
        (self.generations.get(slot) == Some(&key.generation))
            .then(|| self.slots[slot].as_mut())
            .flatten()
    }
}

impl<T> Deref for TaskSlots<T> {
    type Target = [Option<T>];

    fn deref(&self) -> &Self::Target {
        &self.slots
    }
}

impl<T> DerefMut for TaskSlots<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.slots
    }
}

/// The scheduler's ready order and driver choice sequence.
#[derive(Debug, Default)]
pub struct Ready {
    queue: VecDeque<usize>,
    queued: Vec<bool>,
    event: u64,
}

impl Ready {
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    pub fn contains(&self, slot: usize) -> bool {
        self.queued.get(slot).copied().unwrap_or(false)
    }

    pub fn enqueue(&mut self, slot: usize) -> bool {
        if self.contains(slot) {
            return false;
        }
        if slot >= self.queued.len() {
            self.queued.resize(slot + 1, false);
        }
        self.queued[slot] = true;
        self.queue.push_back(slot);
        true
    }

    pub fn remove(&mut self, slot: usize) -> bool {
        if !self.contains(slot) {
            return false;
        }
        let at = self
            .queue
            .iter()
            .position(|&queued| queued == slot)
            .expect("a queued task is present");
        self.queue.remove(at);
        self.queued[slot] = false;
        true
    }

    /// The oldest ready task, taken without a scheduling decision.
    pub fn pop(&mut self) -> Option<usize> {
        let slot = self.queue.pop_front()?;
        self.queued[slot] = false;
        Some(slot)
    }

    pub fn next(&mut self, driver: &mut dyn RuntimeDriver) -> Option<usize> {
        let last = self.queue.len().checked_sub(1)?;
        let choice = driver.choose_queued_task(&self.queue, self.event);
        self.event += 1;
        let slot = self
            .queue
            .remove(choice.min(last))
            .expect("the ready queue is nonempty");
        self.queued[slot] = false;
        Some(slot)
    }
}

pub const FOREIGN_JOIN: &str = "only the task that owns the scope can wait for its child";

#[derive(Clone, Debug)]
pub enum TaskHandle {
    Heap(Heap<RefCell<TaskResult>>),
}

impl TaskHandle {
    pub fn is_unique(&self) -> bool {
        match self {
            Self::Heap(handle) => handle.is_unique(),
        }
    }

    pub fn set_running(&self, key: TaskKey) {
        match self {
            Self::Heap(handle) => *handle.borrow_mut() = TaskResult::Running(key),
        }
    }

    pub fn set_done(&self, value: Value) {
        match self {
            Self::Heap(handle) => *handle.borrow_mut() = TaskResult::Done(value),
        }
    }

    pub fn set_cancelled(&self) {
        match self {
            Self::Heap(handle) => *handle.borrow_mut() = TaskResult::Cancelled,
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
        }
    }

    fn is_done(&self) -> bool {
        match self {
            Self::Heap(handle) => matches!(&*handle.borrow(), TaskResult::Done(_)),
        }
    }
}

/// A child's result, which its scope closes at exit unless a join took it.
#[derive(Debug)]
pub struct ScopeResult {
    pub handle: TaskHandle,
    pub record: MemoryCharge,
    /// The result's type can hold a resource, so a delivered one waits for the scope to close it.
    pub holds_resource: bool,
}

impl ScopeResult {
    /// Nothing is left to close and no handle can reach it.
    pub fn settled(&self) -> bool {
        self.handle.is_unique() && !(self.holds_resource && self.handle.is_done())
    }
}

/// The results a scope owns while its children run, in spawn order.
#[derive(Debug, Default)]
pub struct ScopeResults {
    items: Vec<ScopeResult>,
    settled_at: usize,
}

/// The result count below which a scope does not look for settled results.
const SETTLE_FLOOR: usize = 16;

impl ScopeResults {
    pub fn take(&mut self) -> Vec<ScopeResult> {
        std::mem::take(&mut self.items)
    }

    pub fn keep_result(&mut self, result: ScopeResult) {
        self.items.push(result);
        if self.items.len() > (2 * self.settled_at).max(SETTLE_FLOOR) {
            self.items.retain(|result| !result.settled());
            self.settled_at = self.items.len();
        }
    }

    /// The delivered results no join took, in spawn order.
    pub fn finished_results(&mut self) -> Vec<Value> {
        let mut finished = Vec::new();
        self.items.retain(|result| {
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
    pub fn exit_results(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.items)
            .iter()
            .filter_map(|result| result.handle.exit())
            .collect()
    }
}

/// A fault's report uses the same source locations and redaction as a propagated failure.
pub fn fault_value(
    panic: Box<Panic>,
    restarts: u32,
    supervisor: (ModuleId, Span),
    locations: &Locations,
    redact: &dyn Fn(String) -> String,
    memory: &GuestMemory,
    task: TaskKey,
) -> Result<Value, (MemoryLimit, Box<Panic>)> {
    let reserve = |panic: &Panic| {
        let report = redact(render_with(panic, locations));
        let site = redact(failure_location(panic, locations));
        let storage = report.capacity()
            + site.capacity()
            + panic.message.capacity()
            + panic.stack.capacity() * size_of::<crate::interp::StackEntry>()
            + panic.suppressed.len() * size_of::<Heap<Fault>>()
            + match &panic.cause {
                FailureCause::ResourceLimit(limit) => limit.callee.name.capacity(),
                FailureCause::ComponentTrap(trap) => trap.storage_bytes(),
                _ => 0,
            };
        let node = Heap::<Fault>::reserve(memory, task, storage)?;
        Ok::<_, MemoryLimit>((node, report, site))
    };
    let reservations = std::iter::once(&*panic)
        .chain(suppressed_causes(&panic))
        .map(reserve)
        .collect::<Result<Vec<_>, _>>();
    let mut reservations = match reservations {
        Ok(nodes) => nodes.into_iter(),
        Err(limit) => return Err((limit, panic)),
    };
    let mut snapshot = |mut panic: Panic| {
        let (node, report, site) = reservations.next().expect("one reservation per failure");
        let children = std::mem::take(&mut panic.suppressed);
        let fault = Fault {
            panic,
            supervisor,
            report,
            site,
            restarts,
            suppressed: Vec::with_capacity(children.len()),
        };
        (node, fault, children.into_iter())
    };

    let mut pending = vec![snapshot(*panic)];
    loop {
        let (_, _, children) = pending.last_mut().expect("a pending fault");
        if let Some(child) = children.next() {
            pending.push(snapshot(child));
            continue;
        }
        let (node, fault, _) = pending.pop().expect("a completed fault");
        let complete = node.fill(fault);
        let Some((_, parent, _)) = pending.last_mut() else {
            return Ok(Value::Fault(complete));
        };
        parent.suppressed.push(complete);
    }
}

/// Whether a supervisor turns the failure into a `Fault` and not an exit.
pub fn is_contained(panic: &Panic) -> bool {
    panic.cause.fault_kind().is_some()
}

/// The verifier cannot see a register's type, so a policy that is not a `Restart` traps.
pub fn restart_limit(policy: &Value) -> Option<u32> {
    match (policy, policy.copy_fields([0])) {
        (Value::Struct(_), Some(Value::Int(limit))) => u32::try_from(limit).ok(),
        _ => None,
    }
}
