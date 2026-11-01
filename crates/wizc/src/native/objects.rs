use std::cell::RefCell;

use crate::check::types::EnumId;
use crate::execution::{CallDepth, CallOwnership};
use crate::interp::value::{Heap, NativeIntList, TaskResult, Value as GuestValue, take_field};
use crate::vm::code::{BodyId, Reg, ScalarType};

use super::aggregates::{NativeIntMap, PackedAggregate, TreeAggregate};
use super::state::NativeView;
use super::tasks::{NativeScalarClosure, NativeScalarTask, NativeTaskList};
use super::{
    NativeValue, SLOT_INT_LIST_OBJECT, SLOT_INT_MAP_OBJECT, SLOT_OBJECT, SLOT_PACKED_OBJECT,
    SLOT_SHARED_INT_LIST_OBJECT, SLOT_SHARED_INT_MAP_OBJECT, SLOT_SHARED_PACKED_OBJECT,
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
    OptionalInt { id: EnumId, value: Option<i64> },
    Packed(PackedAggregate),
    Tree(TreeAggregate),
    ScalarClosure(NativeScalarClosure),
    ScalarTask(NativeScalarTask),
    TaskList(NativeTaskList),
}

impl NativeObject {
    pub(super) fn from_value(value: GuestValue) -> Self {
        let GuestValue::List(list) = value else {
            return Self::Guest(value);
        };
        match NativeIntList::from_list(list) {
            Ok(list) => Self::IntList(list),
            Err(list) => Self::Guest(GuestValue::List(list)),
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
            Self::Packed(value) => {
                let len = value.nodes().len();
                let root = value.root;
                #[expect(
                    clippy::cast_ptr_alignment,
                    reason = "emitted code reads a packed node at its own width"
                )]
                let (data, capacity) = match value.nodes_mut() {
                    Some(nodes) => (nodes.as_mut_ptr().cast::<i64>(), nodes.capacity()),
                    None => (value.nodes().as_ptr().cast_mut().cast::<i64>(), len),
                };
                NativeView {
                    data,
                    len: len as u64,
                    capacity: capacity as u64,
                    root: u64::from(root),
                    ..NativeView::default()
                }
            }
            Self::Guest(_)
            | Self::OptionalInt { .. }
            | Self::Tree(_)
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
            Self::OptionalInt { id, value } => GuestValue::Enum {
                id,
                variant: u32::from(value.is_none()),
                payload: Heap::from_values(value.into_iter().map(GuestValue::Int)),
            },
            Self::Packed(value) => value.into_value(),
            Self::Tree(value) => value.into_value(),
            Self::ScalarClosure(value) => value.into_value(),
            Self::ScalarTask(value) => value.into_value(),
            Self::TaskList(value) => GuestValue::List(value.into_list()),
        }
    }

    pub(crate) fn into_value(self) -> GuestValue {
        self.into_value_with_view(NativeView::default())
    }

    pub(super) fn select_fields(&mut self, path: &[u32], transfer: bool) -> Option<NativeOwned> {
        if let Self::Guest(value) = self {
            let value = if transfer {
                value.take_fields(path)?
            } else {
                value.copy_fields(path)?
            };
            return Some(NativeOwned::from_value(value));
        }
        let mut selected = NativeOwned::Object(self.clone());
        for field in path {
            let NativeOwned::Object(value) = selected else {
                return None;
            };
            selected = value.take_project(*field as usize)?;
        }
        Some(selected)
    }

    pub(crate) fn enum_tag(&self) -> Option<(EnumId, u32)> {
        match self {
            Self::Guest(GuestValue::Enum { id, variant, .. }) => Some((*id, *variant)),
            Self::OptionalInt { id, value } => Some((*id, u32::from(value.is_none()))),
            Self::Packed(value) => value.enum_tag(),
            Self::Tree(value) => value.enum_tag(),
            Self::Guest(_)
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
            | Self::OptionalInt { .. }
            | Self::Packed(_)
            | Self::Tree(_)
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
            | Self::OptionalInt { .. }
            | Self::Packed(_)
            | Self::Tree(_)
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
            | Self::OptionalInt { .. }
            | Self::Packed(_)
            | Self::Tree(_)
            | Self::ScalarClosure(_)
            | Self::ScalarTask(_)
            | Self::TaskList(_) => None,
        }
    }

    pub(super) fn slot_tag(&self) -> i64 {
        match self {
            Self::Guest(_)
            | Self::OptionalInt { .. }
            | Self::Tree(_)
            | Self::ScalarClosure(_)
            | Self::ScalarTask(_)
            | Self::TaskList(_) => SLOT_OBJECT,
            Self::Packed(value) if value.is_unique() => SLOT_PACKED_OBJECT,
            Self::Packed(_) => SLOT_SHARED_PACKED_OBJECT,
            Self::IntMap(map) if map.is_unique() => SLOT_INT_MAP_OBJECT,
            Self::IntMap(_) => SLOT_SHARED_INT_MAP_OBJECT,
            Self::IntList(list) if list.is_unique() => SLOT_INT_LIST_OBJECT,
            Self::IntList(_) => SLOT_SHARED_INT_LIST_OBJECT,
        }
    }

    fn take_project(self, field: usize) -> Option<NativeOwned> {
        match self {
            Self::Guest(value) => {
                match &value {
                    GuestValue::Struct { fields, .. }
                    | GuestValue::Enum {
                        payload: fields, ..
                    } if field < fields.len() => {}
                    _ => return None,
                }
                Some(NativeOwned::from_value(take_field(value, field)))
            }
            Self::OptionalInt {
                value: Some(value), ..
            } if field == 0 => Some(NativeOwned::Scalar(NativeValue::Int(value))),
            Self::Packed(value) => value
                .take_field(field)
                .map(|value| NativeOwned::Object(Self::Packed(value))),
            Self::Tree(value) => value.take_field(field),
            Self::IntList(_)
            | Self::IntMap(_)
            | Self::OptionalInt { .. }
            | Self::ScalarClosure(_)
            | Self::ScalarTask(_)
            | Self::TaskList(_) => None,
        }
    }
}

pub(super) enum NativeOwned {
    Scalar(NativeValue),
    Object(NativeObject),
}

impl NativeOwned {
    fn from_value(value: GuestValue) -> Self {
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
