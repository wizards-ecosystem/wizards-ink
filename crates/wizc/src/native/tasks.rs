use std::cell::RefCell;
use std::rc::Rc;

use crate::ast::ClosureId;
use crate::check::types::ModuleId;
use crate::interp::value::{
    Capture, ClosureValue, Heap, NativeIntList, TaskResult, Value as GuestValue, WzList,
};
use crate::vm::code::{BodyId, Reg, ScalarType};

use super::helpers::native_value;
use super::{NativeValue, ScalarKind};

#[derive(Clone)]
pub(super) struct ScalarClosurePlan {
    pub(super) body: BodyId,
    pub(super) module: ModuleId,
    pub(super) site: ClosureId,
    pub(super) copy: bool,
    pub(super) captures: Vec<(Reg, bool, ScalarKind)>,
    pub(super) result_scalar: Option<ScalarType>,
}

#[derive(Clone)]
pub(crate) struct NativeScalarClosure {
    pub(super) plan: Rc<ScalarClosurePlan>,
    pub(super) captures: Vec<NativeValue>,
    pub(super) materialized: Option<Heap<ClosureValue>>,
}

impl NativeScalarClosure {
    pub(super) fn into_value(self) -> GuestValue {
        let closure = self.materialized.unwrap_or_else(|| {
            Heap::new(ClosureValue {
                module: self.plan.module,
                site: self.plan.site,
                copy: self.plan.copy,
                captures: self
                    .captures
                    .iter()
                    .copied()
                    .map(|value| Capture::Snapshot(native_value(value)))
                    .collect(),
            })
        });
        GuestValue::Closure(closure)
    }
}

#[derive(Clone, Copy)]
enum NativeTaskState {
    Running(crate::interp::value::TaskKey),
    Done(NativeValue),
    Cancelled,
    Exited,
}

pub(super) struct NativeTaskEntry {
    state: NativeTaskState,
    materialized: Option<Heap<RefCell<TaskResult>>>,
}

#[derive(Default)]
pub(super) struct NativeTaskArena {
    pub(super) entries: Vec<Option<NativeTaskEntry>>,
    pub(super) free: Vec<usize>,
}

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
        drop(entry);
    }
}

#[derive(Clone)]
pub(crate) struct NativeScalarTask {
    pub(super) handle: Rc<NativeTaskHandle>,
}

impl NativeScalarTask {
    pub(super) fn new(arena: Rc<RefCell<NativeTaskArena>>) -> Self {
        let mut arena_ref = arena.borrow_mut();
        let entry = NativeTaskEntry {
            state: NativeTaskState::Cancelled,
            materialized: None,
        };
        let index = match arena_ref.free.pop() {
            Some(index) => {
                arena_ref.entries[index] = Some(entry);
                index
            }
            None => {
                let index = arena_ref.entries.len();
                arena_ref.entries.push(Some(entry));
                index
            }
        };
        drop(arena_ref);
        Self {
            handle: Rc::new(NativeTaskHandle { arena, index }),
        }
    }

    pub(crate) fn set_running(&self, key: crate::interp::value::TaskKey) {
        self.set_state(NativeTaskState::Running(key));
    }

    pub(crate) fn set_done(&self, value: NativeValue) {
        self.set_state(NativeTaskState::Done(value));
    }

    pub(crate) fn set_cancelled(&self) {
        self.set_state(NativeTaskState::Cancelled);
    }

    pub(crate) fn set_exited(&self) {
        self.set_state(NativeTaskState::Exited);
    }

    /// Whether nothing but the caller can still reach the result.
    pub(crate) fn is_unique(&self) -> bool {
        let arena = self.handle.arena.borrow();
        let materialized = arena.entries[self.handle.index]
            .as_ref()
            .expect("a live native task owns its arena entry")
            .materialized
            .as_ref();
        Rc::strong_count(&self.handle) == 1 && materialized.is_none_or(Heap::is_unique)
    }

    pub(crate) fn status(&self) -> NativeTaskStatus {
        let arena = self.handle.arena.borrow();
        let entry = arena.entries[self.handle.index]
            .as_ref()
            .expect("a live native task owns its arena entry");
        match entry.state {
            NativeTaskState::Running(_) => NativeTaskStatus::Running,
            NativeTaskState::Done(value) => NativeTaskStatus::Done(value),
            NativeTaskState::Cancelled => NativeTaskStatus::Cancelled,
            NativeTaskState::Exited => NativeTaskStatus::Exited,
        }
    }

    pub(super) fn into_value(self) -> GuestValue {
        let mut arena = self.handle.arena.borrow_mut();
        let entry = arena.entries[self.handle.index]
            .as_mut()
            .expect("a live native task owns its arena entry");
        let handle = entry.materialized.get_or_insert_with(|| {
            Heap::new(RefCell::new(match entry.state {
                NativeTaskState::Running(id) => TaskResult::Running(id),
                NativeTaskState::Done(value) => TaskResult::Done(native_value(value)),
                NativeTaskState::Cancelled => TaskResult::Cancelled,
                NativeTaskState::Exited => TaskResult::Exited,
            }))
        });
        let value = GuestValue::Task(handle.clone());
        drop(arena);
        value
    }

    fn set_state(&self, state: NativeTaskState) {
        let mut arena = self.handle.arena.borrow_mut();
        let entry = arena.entries[self.handle.index]
            .as_mut()
            .expect("a live native task owns its arena entry");
        entry.state = state;
        if let Some(handle) = &entry.materialized {
            *handle.borrow_mut() = match state {
                NativeTaskState::Running(id) => TaskResult::Running(id),
                NativeTaskState::Done(value) => TaskResult::Done(native_value(value)),
                NativeTaskState::Cancelled => TaskResult::Cancelled,
                NativeTaskState::Exited => TaskResult::Exited,
            };
        }
    }
}

pub(crate) enum NativeTaskStatus {
    Running,
    Done(NativeValue),
    Cancelled,
    Exited,
}

#[derive(Clone)]
pub(crate) struct NativeTaskList {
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

    pub(super) fn push(&mut self, task: NativeScalarTask) -> bool {
        if Rc::get_mut(&mut self.tasks).is_none() {
            self.storage = WzList::new(Vec::new());
            crate::interp::heap::record_cow_clone(self.tasks.len());
        }
        Rc::make_mut(&mut self.tasks).push(task);
        true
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
