use std::cell::RefCell;

use crate::execution::{CallDepth, CallOwnership};
use crate::interp::heap::FrameContext;
use crate::interp::value::{
    BLOCK_ENUM, BLOCK_TUPLE, Block, Capture, Heap, NativeIntList, TaskResult, Value as GuestValue,
    ValueProjection,
};
use wizir::code::{BodyId, Reg, ScalarType};
use wizir::ids::EnumId;

use super::aggregates::NativeIntMap;
use super::state::NativeView;
use super::tasks::{NativeScalarClosure, NativeScalarTask, NativeTaskList};
use super::{
    NativeValue, SLOT_BLOCK_OBJECT, SLOT_INT_LIST_OBJECT, SLOT_INT_MAP_OBJECT, SLOT_OBJECT,
    SLOT_SHARED_INT_LIST_OBJECT, SLOT_SHARED_INT_MAP_OBJECT,
};

#[derive(Debug)]
pub enum NativePendingHandle {
    Heap(Heap<RefCell<TaskResult>>),
    Compact(NativeScalarTask),
}

#[derive(Clone, Debug)]
pub enum NativeObject {
    Guest(GuestValue),
    Cell(Heap<RefCell<GuestValue>>),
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
            GuestValue::Map(map) if map.integers().is_some() => {
                Self::IntMap(NativeIntMap::from_map(map))
            }
            GuestValue::Struct(block) | GuestValue::Enum(block) => Self::Block(block),
            GuestValue::Tuple(block) if block.kind() == BLOCK_TUPLE => Self::Block(block),
            value => Self::Guest(value),
        }
    }

    pub(super) fn view(&mut self) -> NativeView {
        match self {
            Self::IntList(list) => {
                let len = list.values().len();
                let (data, capacity) = match list.append_view() {
                    Some(view) => view,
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
            | Self::Cell(_)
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
            Self::Cell(cell) => cell.borrow().clone(),
            Self::IntList(list) => GuestValue::List(list.into_list()),
            Self::IntMap(map) => GuestValue::Map(map.into_map()),
            Self::Block(block) => GuestValue::of_block(block),
            Self::ScalarClosure(value) => value.into_value(),
            Self::ScalarTask(value) => value.into_value(),
            Self::TaskList(value) => GuestValue::List(value.into_list()),
        }
    }

    pub fn into_value(self) -> GuestValue {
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

    pub fn enum_tag(&self) -> Option<(EnumId, u32)> {
        match self {
            Self::Guest(value @ GuestValue::Enum(_)) => value.variant_of(),
            Self::Block(block) if block.kind() == BLOCK_ENUM => {
                Some((EnumId(block.id()), block.variant()))
            }
            Self::Guest(_)
            | Self::Cell(_)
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
            | Self::Cell(_)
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
            | Self::Cell(_)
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
            | Self::Cell(_)
            | Self::IntList(_)
            | Self::Block(_)
            | Self::ScalarClosure(_)
            | Self::ScalarTask(_)
            | Self::TaskList(_) => None,
        }
    }

    pub(super) fn slot_tag(&self) -> i64 {
        match self {
            Self::Guest(_)
            | Self::Cell(_)
            | Self::ScalarClosure(_)
            | Self::ScalarTask(_)
            | Self::TaskList(_) => SLOT_OBJECT,
            Self::Block(_) => SLOT_BLOCK_OBJECT,
            Self::IntMap(map) if map.is_unique() => SLOT_INT_MAP_OBJECT,
            Self::IntMap(_) => SLOT_SHARED_INT_MAP_OBJECT,
            Self::IntList(list) if list.is_unique() => SLOT_INT_LIST_OBJECT,
            Self::IntList(_) => SLOT_SHARED_INT_LIST_OBJECT,
        }
    }
}

#[derive(Debug)]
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

#[derive(Debug)]
pub struct NativeContinuation {
    pub frames: Vec<NativeContinuationFrame>,
    pub return_unwind: Option<u32>,
}

#[derive(Debug)]
pub struct NativeContinuationFrame {
    pub body: BodyId,
    pub pc: u32,
    pub ownership: Option<CallOwnership>,
    pub caller: Option<NativeCaller>,
    pub slots: Vec<NativeSlot>,
    pub captures: Vec<Capture>,
}

#[derive(Clone, Copy, Debug)]
pub struct NativeCaller {
    pub body: BodyId,
    pub call_pc: u32,
    pub pc: u32,
    pub dst: Reg,
    pub arg_start: Reg,
    pub arg_count: u32,
}

#[derive(Debug)]
pub enum NativeSlot {
    Uninit,
    Opaque,
    Scalar(NativeValue),
    Owned(NativeObject),
    Borrowed {
        frame: usize,
        reg: Reg,
    },
    BorrowedPlace {
        frame: usize,
        reg: Reg,
        path: Vec<ValueProjection>,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct NativeSpawnDestination {
    pub(super) register: Reg,
    pub(super) result_scalar: Option<ScalarType>,
}

#[derive(Debug)]
pub struct NativeSpawn {
    pub body: BodyId,
    pub captures: Vec<NativeValue>,
    pub caller_body: BodyId,
    pub pc: u32,
    pub dst: NativeSpawnDestination,
}

/// A task compiled code started; the VM registers it before it acts on the chunk that started it.
#[derive(Debug)]
pub struct NativeStartedTask {
    pub body: BodyId,
    pub captures: Vec<NativeValue>,
    pub caller_body: BodyId,
    pub pc: u32,
    pub handle: NativePendingHandle,
    pub depth: CallDepth,
    pub ownership: CallOwnership,
}

#[derive(Debug)]
pub(super) struct NativeCallFrame {
    pub(super) cache_const: Option<wizir::ids::ConstId>,
    pub(super) body: BodyId,
    pub(super) registers: Vec<i64>,
    pub(super) captures: Vec<Capture>,
    pub(super) call_pc: u32,
    pub(super) pc: u32,
    pub(super) dst: Reg,
    pub(super) arg_start: Reg,
    pub(super) arg_count: u32,
    pub(super) ownership: Option<CallOwnership>,
    pub(super) heap_frame: Option<FrameContext>,
}
