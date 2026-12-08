use std::cell::RefCell;
use std::rc::Rc;

use crate::interp::value::{
    Capture, ClosureValue, Heap, NativeIntList, TaskKey, TaskResult, Value as GuestValue, WzList,
};
use wizir::code::{BodyId, Reg, ScalarType};
use wizir::ids::ClosureId;
use wizir::ids::ModuleId;

use super::NativeValue;

#[derive(Clone, Debug)]
pub struct ScalarClosurePlan {
    pub body: BodyId,
    pub module: ModuleId,
    pub site: ClosureId,
    pub instance: u32,
    pub captures: Vec<ScalarCapture>,
    pub result_scalar: Option<ScalarType>,
}

#[derive(Clone, Copy, Debug)]
pub struct ScalarCapture {
    pub reg: Reg,
    pub moved: bool,
}

/// A closure of scalar captures in the VM's own closure node, which native code spawns from.
#[derive(Clone, Debug)]
pub struct NativeScalarClosure {
    pub(super) plan: Rc<ScalarClosurePlan>,
    closure: Heap<ClosureValue>,
}

impl NativeScalarClosure {
    pub(super) fn new(plan: Rc<ScalarClosurePlan>, captures: &[NativeValue]) -> Self {
        let closure = Heap::new(ClosureValue {
            module: plan.module,
            site: plan.site,
            instance: plan.instance,
            captures: captures
                .iter()
                .copied()
                .map(|value| Capture::Snapshot(NativeValue::into_guest(value)))
                .collect(),
        });
        Self { plan, closure }
    }

    pub(super) fn captures(&self) -> Vec<NativeValue> {
        self.closure
            .captures
            .iter()
            .map(|capture| {
                NativeValue::of_guest(&capture.read()).expect("a scalar closure captures scalars")
            })
            .collect()
    }

    pub(super) fn into_value(self) -> GuestValue {
        GuestValue::Closure(self.closure)
    }
}

#[derive(Clone, Copy, Debug)]
enum NativeTaskState {
    Running(TaskKey),
    Done(NativeValue),
    Cancelled,
    Exited,
}

impl NativeTaskState {
    fn result(self) -> TaskResult {
        match self {
            Self::Running(id) => TaskResult::Running(id),
            Self::Done(value) => TaskResult::Done(NativeValue::into_guest(value)),
            Self::Cancelled => TaskResult::Cancelled,
            Self::Exited => TaskResult::Exited,
        }
    }
}

#[derive(Debug)]
pub(super) struct NativeTaskEntry {
    state: NativeTaskState,
    materialized: Option<Heap<RefCell<TaskResult>>>,
}

#[derive(Default, Debug)]
pub(super) struct NativeTaskArena {
    pub(super) entries: Vec<Option<NativeTaskEntry>>,
    pub(super) free: Vec<usize>,
}

impl NativeTaskArena {
    fn entry(&self, index: usize) -> &NativeTaskEntry {
        self.entries[index]
            .as_ref()
            .expect("a live native task owns its arena entry")
    }

    fn entry_mut(&mut self, index: usize) -> &mut NativeTaskEntry {
        self.entries[index]
            .as_mut()
            .expect("a live native task owns its arena entry")
    }
}

#[derive(Debug)]
pub(super) struct NativeTaskHandle {
    arena: Rc<RefCell<NativeTaskArena>>,
    pub(super) index: usize,
}

impl Drop for NativeTaskHandle {
    fn drop(&mut self) {
        let mut arena = self.arena.borrow_mut();
        let entry = arena
            .entries
            .get_mut(self.index)
            .and_then(Option::take)
            .expect("a live native task owns its arena entry");
        arena.free.push(self.index);
        drop(arena);
        if entry.materialized.is_none() {
            // The VM's task handle is a node the compact record stands in for ([ADR-0216]).
            crate::interp::heap::record_elided_construction();
        }
        drop(entry);
    }
}

#[derive(Clone, Debug)]
pub struct NativeScalarTask {
    pub(super) handle: Rc<NativeTaskHandle>,
}

impl NativeScalarTask {
    pub(super) fn new(arena: Rc<RefCell<NativeTaskArena>>) -> Self {
        let mut arena_ref = arena.borrow_mut();
        let entry = NativeTaskEntry {
            state: NativeTaskState::Cancelled,
            materialized: None,
        };
        let index = if let Some(index) = arena_ref.free.pop() {
            arena_ref.entries[index] = Some(entry);
            index
        } else {
            let index = arena_ref.entries.len();
            arena_ref.entries.push(Some(entry));
            index
        };
        drop(arena_ref);
        Self {
            handle: Rc::new(NativeTaskHandle { arena, index }),
        }
    }

    pub fn set_running(&self, key: TaskKey) {
        self.set_state(NativeTaskState::Running(key));
    }

    pub fn set_done(&self, value: NativeValue) {
        self.set_state(NativeTaskState::Done(value));
    }

    pub fn set_cancelled(&self) {
        self.set_state(NativeTaskState::Cancelled);
    }

    pub fn set_exited(&self) {
        self.set_state(NativeTaskState::Exited);
    }

    /// Whether nothing but the caller can still reach the result.
    pub fn is_unique(&self) -> bool {
        let arena = self.handle.arena.borrow();
        let materialized = arena.entry(self.handle.index).materialized.as_ref();
        Rc::strong_count(&self.handle) == 1 && materialized.is_none_or(Heap::is_unique)
    }

    pub fn status(&self) -> NativeTaskStatus {
        let arena = self.handle.arena.borrow();
        match arena.entry(self.handle.index).state {
            NativeTaskState::Running(_) => NativeTaskStatus::Running,
            NativeTaskState::Done(value) => NativeTaskStatus::Done(value),
            NativeTaskState::Cancelled => NativeTaskStatus::Cancelled,
            NativeTaskState::Exited => NativeTaskStatus::Exited,
        }
    }

    pub(super) fn into_value(self) -> GuestValue {
        let mut arena = self.handle.arena.borrow_mut();
        let entry = arena.entry_mut(self.handle.index);
        let handle = entry
            .materialized
            .get_or_insert_with(|| Heap::new(RefCell::new(entry.state.result())));
        let value = GuestValue::Task(handle.clone());
        drop(arena);
        value
    }

    fn set_state(&self, state: NativeTaskState) {
        let mut arena = self.handle.arena.borrow_mut();
        let entry = arena.entry_mut(self.handle.index);
        entry.state = state;
        if let Some(handle) = &entry.materialized {
            *handle.borrow_mut() = state.result();
        }
    }
}

#[derive(Debug)]
pub enum NativeTaskStatus {
    Running,
    Done(NativeValue),
    Cancelled,
    Exited,
}

#[derive(Clone, Debug)]
pub struct NativeTaskList {
    storage: WzList,
    tasks: Rc<Vec<NativeScalarTask>>,
}

impl NativeTaskList {
    pub(super) fn from_empty(list: NativeIntList) -> Option<Self> {
        (list.values().is_empty() && list.is_unique()).then(|| Self {
            storage: list.into_list(),
            tasks: Rc::new(Vec::new()),
        })
    }

    pub(super) fn push(&mut self, task: NativeScalarTask) {
        if Rc::get_mut(&mut self.tasks).is_none() {
            self.storage = WzList::new(Vec::new());
            crate::interp::heap::record_cow_clone(self.tasks.len());
        }
        Rc::make_mut(&mut self.tasks).push(task);
    }

    pub(super) fn len(&self) -> usize {
        self.tasks.len()
    }

    pub(super) fn get(&self, index: usize) -> Option<NativeScalarTask> {
        self.tasks.get(index).cloned()
    }

    pub(super) fn into_list(mut self) -> WzList {
        if !self.storage.is_unique() {
            crate::interp::heap::record_cow_clone(self.tasks.len());
            return WzList::from_values(
                self.tasks.iter().cloned().map(NativeScalarTask::into_value),
            );
        }
        for task in self.tasks.iter().cloned() {
            self.storage.push(task.into_value());
        }
        self.storage
    }
}
