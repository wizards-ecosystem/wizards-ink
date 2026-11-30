use std::cell::RefCell;

use crate::check::types::EnumId;
use crate::execution::{CallDepth, CallOwnership};
use crate::interp::value::{
    BLOCK_ENUM, Block, Heap, NativeIntList, TaskResult, Value as GuestValue,
};
use crate::vm::code::{BodyId, Reg, ScalarType};

use super::aggregates::NativeIntMap;
use super::state::NativeView;
use super::tasks::{NativeScalarClosure, NativeScalarTask, NativeTaskList};
use super::{
    NativeValue, SLOT_BLOCK_OBJECT, SLOT_INT_LIST_OBJECT, SLOT_INT_MAP_OBJECT, SLOT_OBJECT,
    SLOT_SHARED_INT_LIST_OBJECT, SLOT_SHARED_INT_MAP_OBJECT,
};

pub(crate) enum NativePendingHandle {
    Heap(Heap<RefCell<TaskResult>>),
    Compact(NativeScalarTask),
}

#[derive(Clone)]
pub(crate) enum NativeObject {
    Guest(GuestValue),
    IntList(NativeIntList),
    IntMap(NativeIntMap),
    /// A struct or enum value, which a register holds as a pointer to its block.
    Block(Block),
    ScalarClosure(NativeScalarClosure),
    ScalarTask(NativeScalarTask),
    TaskList(NativeTaskList),
}

impl NativeObject {
    pub(super) fn from_value(value: GuestValue) -> Self {
        match value {
            GuestValue::List(list) => match NativeIntList::from_list(list) {
                Ok(list) => Self::IntList(list),
                Err(list) => Self::Guest(GuestValue::List(list)),
            },
            GuestValue::Struct(block) | GuestValue::Enum(block) => Self::Block(block),
            value => Self::Guest(value),
        }
    }

    pub(super) fn view(&mut self) -> NativeView {
        match self {
            Self::IntList(list) => {
                let len = list.values().len();
                let (data, capacity) = match list.values_mut() {
                    Some(values) => (values.as_mut_ptr(), values.capacity()),
                    None => (list.values().as_ptr().cast_mut(), len),
                };
                NativeView {
                    data,
                    len: len as u64,
                    capacity: capacity as u64,
                    ..NativeView::default()
                }
            }
            Self::IntMap(map) => {
                let len = map.entries().len();
                let supports_raw_append = map.supports_raw_append();
                let (data, capacity) = match map.entries_mut() {
                    Some(entries) => (entries.as_mut_ptr().cast::<i64>(), entries.capacity()),
                    None => (map.entries().as_ptr().cast_mut().cast::<i64>(), len),
                };
                NativeView {
                    data,
                    len: len as u64,
                    capacity: if supports_raw_append { capacity } else { len } as u64,
                    ..NativeView::default()
                }
            }
            Self::Guest(_)
            | Self::Block(_)
            | Self::ScalarClosure(_)
            | Self::ScalarTask(_)
            | Self::TaskList(_) => NativeView::default(),
        }
    }

    pub(super) fn into_value_with_view(mut self, view: NativeView) -> GuestValue {
        self.sync(view);
        match self {
            Self::Guest(value) => value,
            Self::IntList(list) => GuestValue::List(list.into_list()),
            Self::IntMap(map) => GuestValue::Map(map.into_map()),
            Self::Block(block) => GuestValue::of_block(block),
            Self::ScalarClosure(value) => value.into_value(),
            Self::ScalarTask(value) => value.into_value(),
            Self::TaskList(value) => GuestValue::List(value.into_list()),
        }
    }

    pub(crate) fn into_value(self) -> GuestValue {
        self.into_value_with_view(NativeView::default())
    }

    pub(super) fn select_fields(&mut self, path: &[u32], transfer: bool) -> Option<NativeOwned> {
        let Self::Guest(value) = self else {
            return None;
        };
        let value = if transfer {
            value.take_fields(path)?
        } else {
            value.copy_fields(path)?
        };
        Some(NativeOwned::from_value(value))
    }

    pub(crate) fn enum_tag(&self) -> Option<(EnumId, u32)> {
        match self {
            Self::Guest(value @ GuestValue::Enum(_)) => value.variant_of(),
            Self::Block(block) if block.kind() == BLOCK_ENUM => {
                Some((EnumId(block.id()), block.variant()))
            }
            Self::Guest(_)
            | Self::Block(_)
            | Self::IntList(_)
            | Self::IntMap(_)
            | Self::ScalarClosure(_)
            | Self::ScalarTask(_)
            | Self::TaskList(_) => None,
        }
    }

    pub(super) fn push_int(&mut self, view: NativeView, value: i64) -> bool {
        self.sync(view);
        let Self::IntList(list) = self else {
            return false;
        };
        list.push(value);
        true
    }

    pub(super) fn int_list(&self) -> Option<&NativeIntList> {
        match self {
            Self::IntList(list) => Some(list),
            Self::Guest(_)
            | Self::IntMap(_)
            | Self::Block(_)
            | Self::ScalarClosure(_)
            | Self::ScalarTask(_)
            | Self::TaskList(_) => None,
        }
    }

    pub(super) fn int_map(&self) -> Option<&NativeIntMap> {
        match self {
            Self::IntMap(map) => Some(map),
            Self::Guest(_)
            | Self::IntList(_)
            | Self::Block(_)
            | Self::ScalarClosure(_)
            | Self::ScalarTask(_)
            | Self::TaskList(_) => None,
        }
    }

    pub(super) fn int_map_mut(&mut self) -> Option<&mut NativeIntMap> {
        match self {
            Self::IntMap(map) => Some(map),
            Self::Guest(_)
            | Self::IntList(_)
            | Self::Block(_)
            | Self::ScalarClosure(_)
            | Self::ScalarTask(_)
            | Self::TaskList(_) => None,
        }
    }

    pub(super) fn slot_tag(&self) -> i64 {
        match self {
            Self::Guest(_) | Self::ScalarClosure(_) | Self::ScalarTask(_) | Self::TaskList(_) => {
                SLOT_OBJECT
            }
            Self::Block(_) => SLOT_BLOCK_OBJECT,
            Self::IntMap(map) if map.is_unique() => SLOT_INT_MAP_OBJECT,
            Self::IntMap(_) => SLOT_SHARED_INT_MAP_OBJECT,
            Self::IntList(list) if list.is_unique() => SLOT_INT_LIST_OBJECT,
            Self::IntList(_) => SLOT_SHARED_INT_LIST_OBJECT,
        }
    }
}

pub(super) enum NativeOwned {
    Scalar(NativeValue),
    Object(NativeObject),
}

impl NativeOwned {
    pub(super) fn from_value(value: GuestValue) -> Self {
        match NativeValue::of_guest(&value) {
            Some(value) => Self::Scalar(value),
            None => Self::Object(NativeObject::from_value(value)),
        }
    }
}

pub(crate) struct NativeContinuation {
    pub(crate) frames: Vec<NativeContinuationFrame>,
}

pub(crate) struct NativeContinuationFrame {
    pub(crate) body: BodyId,
    pub(crate) pc: u32,
    pub(crate) ownership: Option<CallOwnership>,
    pub(crate) caller: Option<NativeCaller>,
    pub(crate) slots: Vec<NativeSlot>,
}

#[derive(Clone, Copy)]
pub(crate) struct NativeCaller {
    pub(crate) body: BodyId,
    pub(crate) call_pc: u32,
    pub(crate) pc: u32,
    pub(crate) dst: Reg,
    pub(crate) arg_start: Reg,
    pub(crate) arg_count: u32,
}

pub(crate) enum NativeSlot {
    Uninit,
    Opaque,
    Scalar(NativeValue),
    Owned(NativeObject),
    Borrowed { frame: usize, reg: Reg },
}

#[derive(Clone, Copy)]
pub(crate) struct NativeSpawnDestination {
    pub(super) register: Reg,
    pub(super) result_scalar: Option<ScalarType>,
}

pub(crate) struct NativeSpawn {
    pub(crate) body: BodyId,
    pub(crate) captures: Vec<NativeValue>,
    pub(crate) caller_body: BodyId,
    pub(crate) pc: u32,
    pub(crate) dst: NativeSpawnDestination,
}

/// A task compiled code started; the VM registers it before it acts on the chunk that started it.
pub(crate) struct NativeStartedTask {
    pub(crate) body: BodyId,
    pub(crate) captures: Vec<NativeValue>,
    pub(crate) caller_body: BodyId,
    pub(crate) pc: u32,
    pub(crate) handle: NativePendingHandle,
    pub(crate) depth: CallDepth,
    pub(crate) ownership: CallOwnership,
}

pub(super) struct NativeCallFrame {
    pub(super) body: BodyId,
    pub(super) registers: Vec<i64>,
    pub(super) call_pc: u32,
    pub(super) pc: u32,
    pub(super) dst: Reg,
    pub(super) arg_start: Reg,
    pub(super) arg_count: u32,
    pub(super) ownership: Option<CallOwnership>,
}
