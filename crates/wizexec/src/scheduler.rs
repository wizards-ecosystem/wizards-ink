use std::cell::RefCell;
use std::collections::{BTreeSet, VecDeque};
use std::ops::{Deref, DerefMut};

use crate::execution::TaskKey;
use crate::interp::value::{Heap, TaskResult, Value};
use crate::runtime::RuntimeDriver;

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

#[derive(Clone, Debug)]
pub enum TaskHandle {
    Heap(Heap<RefCell<TaskResult>>),
    #[cfg(not(target_family = "wasm"))]
    Compact(crate::native::NativeScalarTask),
}

impl TaskHandle {
    pub fn is_unique(&self) -> bool {
        match self {
            Self::Heap(handle) => handle.is_unique(),
            #[cfg(not(target_family = "wasm"))]
            Self::Compact(handle) => handle.is_unique(),
        }
    }

    pub fn set_running(&self, key: TaskKey) {
        match self {
            Self::Heap(handle) => *handle.borrow_mut() = TaskResult::Running(key),
            #[cfg(not(target_family = "wasm"))]
            Self::Compact(handle) => handle.set_running(key),
        }
    }

    pub fn set_done(&self, value: Value) {
        match self {
            Self::Heap(handle) => *handle.borrow_mut() = TaskResult::Done(value),
            #[cfg(not(target_family = "wasm"))]
            Self::Compact(handle) => handle.set_done(
                crate::native::NativeValue::of_guest(&value)
                    .unwrap_or_else(|| unreachable!("a compact scalar task returned {value:?}")),
            ),
        }
    }

    pub fn set_cancelled(&self) {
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
                matches!(handle.status(), crate::native::NativeTaskStatus::Done(_))
            }
        }
    }
}

/// A child's result, which its scope closes at exit unless a join took it.
#[derive(Debug)]
pub struct ScopeResult {
    pub handle: TaskHandle,
    pub linear: bool,
}

impl ScopeResult {
    /// Nothing is left to close and no handle can reach it.
    pub fn settled(&self) -> bool {
        self.handle.is_unique() && !(self.linear && self.handle.is_done())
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
