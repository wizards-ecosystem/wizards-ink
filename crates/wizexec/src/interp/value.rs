mod bytes;
mod cleanup;
mod collections;
mod host;
mod list;
mod places;
mod render;
mod secret;

pub use super::heap::{BLOCK_ENUM, BLOCK_STRUCT, BLOCK_TUPLE};
pub use super::heap::{Block, Heap};
pub use super::key::MapKey;
pub use crate::execution::TaskKey;
use crate::execution::{GuestMemory, MemoryCharge, MemoryLimit};
pub use bytes::WzBytes;
pub use cleanup::{argument_plan, cleanup_plan, cleanup_values, owned_plan, retired_leaves};
pub use collections::SliceRequest;
pub use collections::{WzMap, WzSet};
pub use collections::{
    iter_advance, iter_len, live_iteration_position, range_slice_bounds, slice_string,
    try_iter_element, try_take_iter_element,
};
pub use host::Handle;
pub(super) use host::{HostValue, Lease, NetHost};
pub use list::{Scalar, WzList};
pub use places::{INVALID_VARIANT, PlaceError, PlaceStep};
#[cfg(not(target_family = "wasm"))]
pub(crate) use render::{FormatInput, format_input};
pub use render::{format_value, render_float, repeat_text};
pub use render::{render_debug, render_display};
pub use secret::ZeroedBytes;
pub use secret::compare as compare_secrets;

use std::borrow::Cow;
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::VecDeque;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::Deref;
#[cfg(not(target_family = "wasm"))]
use std::rc::Rc;

use crate::runtime::observations::Crossing;
use wizir::code::Number;
use wizir::expr::BinOp;
use wizir::ids::{BuiltinId, EnumId, ModuleId, StructId};
use wizir::ids::{ClosureId, ItemId};
use wizir::numeric::{
    FixedInt, FloatOp, IntFault, IntKind, NumOp, RawFloat, overflow_message, shift_message,
};

pub trait HeapPayload: Sized {
    fn drain_into(&mut self, work: &mut Vec<Value>);

    fn reset(&mut self, value: Self) {
        *self = value;
    }
}

impl HeapPayload for String {
    fn drain_into(&mut self, _work: &mut Vec<Value>) {
        self.clear();
    }
}

impl HeapPayload for Vec<Value> {
    fn drain_into(&mut self, work: &mut Vec<Value>) {
        work.append(self);
    }

    fn reset(&mut self, value: Self) {
        if buffer_fits(self.capacity(), value.len()) {
            self.extend(value);
        } else {
            *self = value;
        }
    }
}

impl HeapPayload for VecDeque<Value> {
    fn drain_into(&mut self, work: &mut Vec<Value>) {
        work.extend(self.drain(..));
    }

    fn reset(&mut self, value: Self) {
        if buffer_fits(self.capacity(), value.len()) {
            self.extend(value);
        } else {
            *self = value;
        }
    }
}

/// A value adopting a pooled buffer pins all of it while the value lives, so a small value leaves a large one to be freed.
fn buffer_fits(capacity: usize, len: usize) -> bool {
    capacity <= len.max(8) * 2
}

impl<T: HeapPayload> HeapPayload for RefCell<T> {
    fn drain_into(&mut self, work: &mut Vec<Value>) {
        self.get_mut().drain_into(work);
    }

    fn reset(&mut self, value: Self) {
        self.get_mut().reset(value.into_inner());
    }
}

#[derive(Clone, Debug)]
#[cfg(not(target_family = "wasm"))]
pub struct NativeIntList {
    list: WzList,
}

/// A unique list of `Int`s that compiled code reads and appends to in place.
#[cfg(not(target_family = "wasm"))]
impl Default for NativeIntList {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(not(target_family = "wasm"))]
impl NativeIntList {
    pub fn new() -> Self {
        Self {
            list: WzList::ints(Vec::new()),
        }
    }

    pub fn from_list(mut list: WzList) -> Result<Self, WzList> {
        if !list.is_unique() || !list.adopt_ints() {
            return Err(list);
        }
        Ok(Self { list })
    }

    pub fn is_unique(&self) -> bool {
        self.list.is_unique()
    }

    pub fn values(&self) -> &[i64] {
        self.list
            .int_values()
            .expect("a native list is flat `Int`s")
    }

    pub fn write(&mut self, index: usize, value: i64) -> bool {
        if index >= self.list.len() {
            return false;
        }
        self.list.set(index, Value::Int(value));
        true
    }

    pub fn push(&mut self, value: i64) {
        self.list.push(Value::Int(value));
    }

    pub fn into_list(self) -> WzList {
        self.list
    }
}

/// Immutable UTF-8 text, with one-code-point strings stored inline.
#[derive(Clone)]
pub struct WzString {
    repr: StringRepr,
}

impl WzString {
    pub fn as_str(&self) -> &str {
        match &self.repr {
            StringRepr::Inline(text) => std::str::from_utf8(&text.bytes[..usize::from(text.len)])
                .expect("inline text came from a character"),
            StringRepr::Heap(text) => text.as_str(),
        }
    }

    fn from_char(character: char) -> Self {
        let mut bytes = [0; 4];
        let len = character.encode_utf8(&mut bytes).len() as u8;
        Self {
            repr: StringRepr::Inline(InlineString { bytes, len }),
        }
    }

    fn from_heap(text: Heap<String>) -> Self {
        Self {
            repr: StringRepr::Heap(text),
        }
    }
}

impl fmt::Display for WzString {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl Deref for WzString {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        self.as_str()
    }
}

impl AsRef<str> for WzString {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Debug for WzString {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.as_str().fmt(formatter)
    }
}

impl PartialEq for WzString {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for WzString {}

impl PartialOrd for WzString {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for WzString {
    fn cmp(&self, other: &Self) -> Ordering {
        self.as_str().cmp(other.as_str())
    }
}

impl Hash for WzString {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

#[derive(Clone)]
enum StringRepr {
    Inline(InlineString),
    Heap(Heap<String>),
}

#[derive(Clone, Copy)]
struct InlineString {
    bytes: [u8; 4],
    len: u8,
}

/// The kind byte at offset 0 and the payload at offset 8 are read by compiled code ([ADR-0216]).
#[derive(Clone, Debug)]
#[repr(C, u8)]
pub enum Value {
    Int(i64) = 0,
    Float(f64) = 1,
    /// Any integer domain but `Int`, which keeps its own variant.
    Fixed(FixedInt) = 2,
    Raw(RawFloat) = 3,
    Bool(bool) = 4,
    Unit = 5,
    Str(WzString) = 6,
    Bytes(WzBytes) = 7,
    Tuple(Block) = 8,
    List(WzList) = 9,
    Map(Heap<WzMap>) = 10,
    Set(Heap<WzSet>) = 11,
    Deque(Heap<VecDeque<Self>>) = 12,
    /// A min-heap. The outer name is the language type; the inner is the reference-counted box.
    Heap(Heap<Vec<Self>>) = 13,
    /// Its block's identity is the struct's.
    Struct(Block) = 14,
    /// Its block's identity and variant are the enum's.
    Enum(Block) = 15,
    Fn(FnValue) = 16,
    /// By its place in the language's table, which every program shares.
    Builtin(BuiltinId) = 17,
    StructCtor(StructId) = 18,
    VariantCtor(EnumId, u32) = 19,
    Closure(Heap<ClosureValue>) = 20,
    /// A handle to a green task, owning the result because the scheduler recycles its slot.
    Task(Heap<RefCell<TaskResult>>) = 21,
    /// The one reference-semantic value: how two green tasks share anything.
    Chan(Heap<RefCell<ChanState>>) = 22,
    /// What `supervise` returns for a failed body.
    Fault(Heap<Fault>) = 23,
    Host(Heap<Handle>) = 24,
    /// Bytes that show as `<redacted>` and are zeroed with their last reference.
    Secret(Heap<ZeroedBytes>) = 25,
    Callback(Callback) = 26,
}

pub const VALUE_SIZE: usize = std::mem::size_of::<Value>();
#[cfg(not(target_family = "wasm"))]
pub const VALUE_PAYLOAD: usize = 8;

const _: () = assert!(VALUE_SIZE == 32);
// Under `repr(C, u8)` the payload follows the kind byte at the enum's alignment.
#[cfg(not(target_family = "wasm"))]
const _: () = assert!(std::mem::align_of::<Value>() == VALUE_PAYLOAD);

#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Debug)]
pub struct Callback(Rc<()>);

#[cfg(target_family = "wasm")]
#[derive(Clone, Debug)]
pub enum Callback {}

#[cfg(not(target_family = "wasm"))]
impl Callback {
    pub(crate) fn new() -> Self {
        Self(Rc::new(()))
    }

    pub(crate) fn same(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    pub(crate) fn retained(&self) -> bool {
        Rc::strong_count(&self.0) > 1
    }
}

/// The kind bytes compiled code compares, which are `Value`'s discriminants.
#[cfg(not(target_family = "wasm"))]
pub mod value_kind {
    pub const INT: u8 = 0;
    pub const FLOAT: u8 = 1;
    pub const BOOL: u8 = 4;
    pub const UNIT: u8 = 5;
    pub const STRUCT: u8 = 14;
    pub const ENUM: u8 = 15;
}

impl From<Number> for Value {
    fn from(number: Number) -> Self {
        match number {
            Number::Fixed(value) => Self::Fixed(value),
            Number::Raw(value) => Self::Raw(value),
        }
    }
}

impl Value {
    pub fn is_callable(&self) -> bool {
        matches!(
            self,
            Self::Fn(_)
                | Self::Closure(_)
                | Self::Builtin(_)
                | Self::StructCtor(_)
                | Self::VariantCtor(..)
                | Self::Callback(_)
        )
    }

    /// Before publication, attach the host result's storage to this execution.
    /// An admitted aggregate always owns admitted fields, even if a later sibling fails.
    pub fn admit_host(&self, memory: &GuestMemory, task: TaskKey) -> Result<(), MemoryLimit> {
        let mut parents = Vec::new();
        let mut value = self;
        loop {
            let mut fields = value.host_fields().iter();
            if let Some(first) = fields.next() {
                parents.push((value, fields));
                value = first;
                continue;
            }
            value.admit_storage(memory, task)?;
            loop {
                let Some((parent, rest)) = parents.last_mut() else {
                    return Ok(());
                };
                if let Some(next) = rest.next() {
                    value = next;
                    break;
                }
                parent.admit_storage(memory, task)?;
                parents.pop();
            }
        }
    }

    fn host_fields(&self) -> &[Self] {
        match self {
            Self::Tuple(fields) | Self::Struct(fields) | Self::Enum(fields)
                if !fields.admitted() =>
            {
                fields
            }
            Self::List(list) => list.host_fields(),
            Self::Host(handle) if !handle.admitted() => {
                handle.delegated().map_or(&[], std::slice::from_ref)
            }
            _ => &[],
        }
    }

    fn admit_storage(&self, memory: &GuestMemory, task: TaskKey) -> Result<(), MemoryLimit> {
        match self {
            Self::Str(WzString {
                repr: StringRepr::Heap(text),
            }) => text.admit(memory, task, String::capacity),
            Self::Bytes(bytes) => bytes.admit(memory, task),
            Self::Tuple(fields) | Self::Struct(fields) | Self::Enum(fields) => {
                fields.admit(memory, task)
            }
            Self::List(list) => list.admit(memory, task),
            Self::Host(handle) => Handle::admit(handle, memory, task),
            Self::Secret(bytes) => bytes.admit(memory, task, ZeroedBytes::storage_bytes),
            _ => Ok(()),
        }
    }

    pub fn secret(bytes: Vec<u8>) -> Self {
        Self::Secret(Heap::new(ZeroedBytes::new(bytes)))
    }

    pub fn new_struct<I>(id: StructId, fields: I) -> Self
    where
        I: IntoIterator<Item = Self>,
        I::IntoIter: ExactSizeIterator,
    {
        Self::Struct(Block::new(BLOCK_STRUCT, id.0, 0, fields.into_iter()))
    }

    pub fn new_enum<I>(id: EnumId, variant: u32, payload: I) -> Self
    where
        I: IntoIterator<Item = Self>,
        I::IntoIter: ExactSizeIterator,
    {
        Self::Enum(Block::new(BLOCK_ENUM, id.0, variant, payload.into_iter()))
    }

    pub fn new_tuple<I>(values: I) -> Self
    where
        I: IntoIterator<Item = Self>,
        I::IntoIter: ExactSizeIterator,
    {
        Self::Tuple(Block::new(BLOCK_TUPLE, 0, 0, values.into_iter()))
    }

    pub fn struct_id(&self) -> Option<StructId> {
        match self {
            Self::Struct(fields) => Some(StructId(fields.id())),
            Self::Host(handle) => Some(handle.id()),
            _ => None,
        }
    }

    /// The value a block is, by what built it.
    #[cfg(not(target_family = "wasm"))]
    pub fn of_block(block: Block) -> Self {
        match block.kind() {
            BLOCK_STRUCT => Self::Struct(block),
            BLOCK_ENUM => Self::Enum(block),
            _ => Self::Tuple(block),
        }
    }

    /// An enum value's enum and variant.
    pub fn variant_of(&self) -> Option<(EnumId, u32)> {
        match self {
            Self::Enum(payload) => Some((EnumId(payload.id()), payload.variant())),
            _ => None,
        }
    }

    /// The value of an integer domain; `Int` stays [`Value::Int`].
    pub fn integer(value: FixedInt) -> Self {
        match value.kind() {
            IntKind::I64 => Self::Int(value.as_i64()),
            _ => Self::Fixed(value),
        }
    }

    pub fn as_integer(&self) -> Option<FixedInt> {
        match self {
            Self::Int(value) => Some(FixedInt::from_i64(*value)),
            Self::Fixed(value) => Some(*value),
            _ => None,
        }
    }

    /// How a value crossing to another task travels when `holders` of its root's references are
    /// the crossing's own: it moves when nothing else shares the root.
    pub fn crossing(&self, holders: usize) -> Crossing {
        #[cfg(not(target_family = "wasm"))]
        if let Self::Callback(callback) = self {
            return if callback.retained() {
                Crossing::Copy
            } else {
                Crossing::Move
            };
        }
        let Some(count) = self.root_count() else {
            return Crossing::Copy;
        };
        if count <= holders {
            Crossing::Move
        } else {
            Crossing::Copy
        }
    }

    fn root_count(&self) -> Option<usize> {
        match self {
            Self::Str(text) => match &text.repr {
                StringRepr::Heap(text) => Some(text.strong_count()),
                StringRepr::Inline(_) => None,
            },
            Self::Bytes(bytes) => Some(bytes.storage_count()),
            Self::List(list) => Some(list.storage_count()),
            Self::Tuple(fields) | Self::Struct(fields) | Self::Enum(fields) => {
                Some(fields.strong_count())
            }
            Self::Heap(values) => Some(values.strong_count()),
            Self::Map(map) => Some(map.strong_count()),
            Self::Set(set) => Some(set.strong_count()),
            Self::Deque(values) => Some(values.strong_count()),
            Self::Closure(closure) => Some(closure.strong_count()),
            Self::Task(task) => Some(task.strong_count()),
            Self::Chan(channel) => Some(channel.strong_count()),
            Self::Fault(fault) => Some(fault.strong_count()),
            Self::Host(handle) => Some(handle.strong_count()),
            Self::Secret(secret) => Some(secret.strong_count()),
            Self::Callback(_)
            | Self::Int(_)
            | Self::Float(_)
            | Self::Fixed(_)
            | Self::Raw(_)
            | Self::Bool(_)
            | Self::Unit
            | Self::Fn(_)
            | Self::Builtin(_)
            | Self::StructCtor(_)
            | Self::VariantCtor(_, _) => None,
        }
    }

    fn retires_node(&self) -> bool {
        self.root_count() == Some(1)
    }

    pub fn has_selected(&self, path: &[ValueProjection]) -> bool {
        self.selected_window(path).is_some()
    }

    pub fn selected_len(&self, path: &[ValueProjection]) -> Option<usize> {
        let (value, window) = self.selected_window(path)?;
        let len = match &*value {
            Self::List(items) => items.len(),
            Self::Bytes(bytes) => bytes.len(),
            _ => return None,
        };
        Some(window.map_or(len, |(start, end)| end - start))
    }

    pub fn copy_selected(&self, path: &[ValueProjection]) -> Option<Self> {
        self.select_value(path).map(Cow::into_owned)
    }

    pub(crate) fn select_value(&self, path: &[ValueProjection]) -> Option<Cow<'_, Self>> {
        self.try_select(path, |_| Ok::<_, std::convert::Infallible>(None))
            .unwrap()
    }

    pub fn try_select<E>(
        &self,
        path: &[ValueProjection],
        reserve: impl FnOnce(usize) -> Result<Option<MemoryCharge>, E>,
    ) -> Result<Option<Cow<'_, Self>>, E> {
        let Some((value, window)) = self.selected_window(path) else {
            return Ok(None);
        };
        Ok(match (&*value, window) {
            (Self::List(items), Some((start, end))) => Some(Cow::Owned(Self::List(
                items.try_slice(start, end, reserve)?,
            ))),
            (Self::Bytes(bytes), Some((start, _)))
                if matches!(path.last(), Some(ValueProjection::Index(_))) =>
            {
                Some(Cow::Owned(Self::byte(bytes.as_slice()[start])))
            }
            (Self::Bytes(bytes), Some((start, end))) => {
                Some(Cow::Owned(Self::Bytes(bytes.slice(start, end))))
            }
            (_, None) => Some(value),
            _ => None,
        })
    }

    pub fn field(&self, field: u32) -> Option<&Self> {
        match self {
            Self::Struct(block) | Self::Enum(block) | Self::Tuple(block) => {
                block.get(field as usize)
            }
            _ => None,
        }
    }

    /// Whether it is an enum value of that variant.
    pub fn is_variant(&self, variant: u32) -> bool {
        matches!(self, Self::Enum(block) if block.variant() == variant)
    }

    /// A payload field of an enum value of that variant.
    pub fn payload(&self, variant: u32, field: u32) -> Option<&Self> {
        match self {
            Self::Enum(block) if block.variant() == variant => block.get(field as usize),
            _ => None,
        }
    }

    pub fn has_field_path(&self, fields: impl IntoIterator<Item = u32>) -> bool {
        fields.into_iter().try_fold(self, Self::field).is_some()
    }

    pub fn index_at(&self, index: i64) -> Option<Result<Cow<'_, Self>, String>> {
        let at = usize::try_from(index).ok();
        let (len, item) = match self {
            Self::List(items) => (items.len(), at.and_then(|at| items.get(at))),
            Self::Bytes(bytes) => (
                bytes.len(),
                at.and_then(|at| bytes.as_slice().get(at))
                    .map(|byte| Cow::Owned(Self::byte(*byte))),
            ),
            _ => return None,
        };
        Some(item.ok_or_else(|| format!("index {index} is out of bounds (length {len})")))
    }

    /// Select the implementation of an erased requirement and extract the dictionaries
    /// its own bounds need. The verifier checks the declarations and the largest call
    /// window. The actual dictionary is a guest value, so check it before writing any slot.
    pub fn bound_arm(
        &self,
        program: &wizir::code::Program,
        index: u32,
        count: u32,
    ) -> Result<(u32, Vec<Self>), &'static str> {
        const INVALID: &str = "invalid WIR dictionary for a bound call";
        let Some(Self::Int(conformance)) = self.copy_fields([0]) else {
            return Err(INVALID);
        };
        let id = usize::try_from(conformance).map_err(|_| INVALID)?;
        let slot = *program.conformance_slots.get(id).ok_or(INVALID)?;
        let call = &program.bound_calls[index as usize];
        let declaration = *call.arms.get(slot as usize).ok_or(INVALID)?;
        let size = program.dictionary_calls[declaration as usize].params.len() as u32;
        let bounds = (1..=size.checked_sub(count).ok_or(INVALID)?)
            .map(|field| self.copy_fields([field]).ok_or(INVALID))
            .collect::<Result<_, _>>()?;
        Ok((declaration, bounds))
    }

    pub fn copy_fields(
        &self,
        fields: impl IntoIterator<Item = impl std::borrow::Borrow<u32>>,
    ) -> Option<Self> {
        let mut value = Cow::Borrowed(self);
        for field in fields {
            let field = *field.borrow();
            let Cow::Borrowed(current) = value else {
                return None;
            };
            value = match current {
                Self::Struct(fields) | Self::Tuple(fields) | Self::Enum(fields) => {
                    Cow::Borrowed(fields.get(field as usize)?)
                }
                Self::List(items) => items.get(field as usize)?,
                _ => return None,
            };
        }
        Some(value.into_owned())
    }

    pub fn take_fields(&mut self, path: &[u32]) -> Option<Self> {
        self.copy_fields(path)?;
        self.take_validated_fields(path)
    }

    fn take_validated_fields(&mut self, path: &[u32]) -> Option<Self> {
        let mut value = self;
        let mut remaining = path;
        while let Some((first, rest)) = remaining.split_first() {
            value = match value {
                Self::Struct(fields) | Self::Tuple(fields) | Self::Enum(fields) => {
                    if !fields.is_unique() {
                        return fields.get(*first as usize)?.copy_fields(rest);
                    }
                    fields.make_mut().get_mut(*first as usize)?
                }
                Self::List(items) if items.flat().is_some() => {
                    return rest.is_empty().then(|| items.take(*first as usize));
                }
                Self::List(items) => items.get_mut(*first as usize)?,
                _ => return None,
            };
            remaining = rest;
        }
        Some(std::mem::replace(value, Self::unit()))
    }

    pub fn decompose(self, nominal: StructId, arity: usize) -> Result<Self, Self> {
        match self {
            Self::Struct(fields) if fields.id() == nominal.0 && fields.len() == arity => {
                Ok(Self::Tuple(fields))
            }
            other => Err(other),
        }
    }

    pub fn unit() -> Self {
        Self::Unit
    }

    pub fn str(text: impl AsRef<str>) -> Self {
        Self::try_text(text.as_ref(), |_| Ok::<_, std::convert::Infallible>(None)).unwrap()
    }

    pub fn try_text<'text, E>(
        text: impl Into<Cow<'text, str>>,
        reserve: impl FnOnce(usize) -> Result<Option<MemoryCharge>, E>,
    ) -> Result<Self, E> {
        let text = text.into();
        if let Some(character) = text.chars().next()
            && character.len_utf8() == text.len()
        {
            return Ok(Self::character(character));
        }
        let capacity = match &text {
            Cow::Borrowed(slice) => slice.len(),
            Cow::Owned(buffer) => buffer.capacity(),
        };
        let node = Heap::<String>::reserve_with(capacity, reserve)?;
        Ok(Self::Str(WzString::from_heap(node.fill(text.into_owned()))))
    }

    pub(crate) fn try_build_text<E>(
        len: usize,
        reserve: impl FnOnce(usize) -> Result<Option<MemoryCharge>, E>,
        build: impl FnOnce() -> Result<String, E>,
    ) -> Result<Self, E> {
        if len <= 4 {
            return Self::try_text(build()?, reserve);
        }
        let node = Heap::<String>::reserve_with(len, reserve)?;
        let text = build()?;
        debug_assert_eq!(text.len(), len);
        Ok(Self::Str(WzString::from_heap(node.fill(text))))
    }

    pub fn try_join<'text, E>(
        parts: impl Iterator<Item = &'text str> + Clone,
        separator: &str,
        reserve: impl FnOnce(usize) -> Result<Option<MemoryCharge>, E>,
    ) -> Result<Self, E> {
        let len = parts
            .clone()
            .enumerate()
            .fold(0usize, |total, (index, part)| {
                let gap = if index == 0 { 0 } else { separator.len() };
                total.saturating_add(gap).saturating_add(part.len())
            });
        Self::try_build_text(len, reserve, || {
            let mut joined = String::with_capacity(len);
            for (index, part) in parts.enumerate() {
                if index != 0 {
                    joined.push_str(separator);
                }
                joined.push_str(part);
            }
            Ok(joined)
        })
    }

    pub fn character(character: char) -> Self {
        Self::Str(WzString::from_char(character))
    }

    pub fn interned_str(text: &str) -> Self {
        if let Some(character) = text.chars().next()
            && character.len_utf8() == text.len()
        {
            return Self::character(character);
        }
        Self::Str(WzString::from_heap(Heap::literal(text)))
    }

    fn selected_window(&self, path: &[ValueProjection]) -> Option<Selected<'_>> {
        let mut value = self;
        let mut window = None;
        for (depth, projection) in path.iter().enumerate() {
            match (projection, &value) {
                (ValueProjection::Slice(start, end), Self::List(items)) => {
                    window = Some(narrowed_window(window, items.len(), *start, *end)?);
                }
                (ValueProjection::Slice(start, end), Self::Bytes(bytes)) => {
                    window = Some(narrowed_window(window, bytes.len(), *start, *end)?);
                }
                // A byte is the last step of a path: the window is that byte.
                (ValueProjection::Index(index), Self::Bytes(bytes)) => {
                    let (offset, limit) = window.unwrap_or((0, bytes.len()));
                    if *index >= limit - offset || depth + 1 != path.len() {
                        return None;
                    }
                    window = Some((offset + index, offset + index + 1));
                }
                (
                    ValueProjection::Index(index) | ValueProjection::Field(index),
                    Self::List(items),
                ) => {
                    let (offset, limit) = window.unwrap_or((0, items.len()));
                    if *index >= limit - offset {
                        return None;
                    }
                    match items.get(offset + index)? {
                        Cow::Borrowed(item) => value = item,
                        Cow::Owned(item) => {
                            return (depth + 1 == path.len()).then_some((Cow::Owned(item), None));
                        }
                    }
                    window = None;
                }
                _ if window.is_none() => {
                    value = value.selected_step(projection)?;
                }
                _ => return None,
            }
        }
        Some((Cow::Borrowed(value), window))
    }

    fn selected_step(&self, projection: &ValueProjection) -> Option<&Self> {
        match (projection, self) {
            (
                ValueProjection::Field(index),
                Self::Struct(fields) | Self::Tuple(fields) | Self::Enum(fields),
            ) => fields.get(*index),
            (ValueProjection::Key(key), Self::Map(map)) => map.get(key),
            _ => None,
        }
    }
}

impl HeapPayload for Value {
    fn drain_into(&mut self, work: &mut Vec<Value>) {
        work.push(std::mem::replace(self, Self::Unit));
    }
}

/// A selected value, and the window over it a slice path ends in.
type Selected<'value> = (Cow<'value, Value>, Option<(usize, usize)>);

#[derive(Clone, Debug)]
pub enum ValueProjection {
    Field(usize),
    Index(usize),
    Key(MapKey),
    Slice(usize, usize),
}

/// What a `Task<T>` handle holds. Once the task is done its slot is gone and the answer is here.
#[derive(Debug)]
pub enum TaskResult {
    Running(TaskKey),
    Done(Value),
    Cancelled,
    /// A join moved the result out.
    Taken,
    /// The scope that started the task has exited and closed what no join took.
    Exited,
}

impl TaskResult {
    /// Why a join of a handle in this state fails; a checked program joins only a running or done one.
    pub fn join_refusal(&self) -> Option<&'static str> {
        match self {
            Self::Running(_) | Self::Done(_) => None,
            Self::Cancelled => Some("joined a task that its scope cancelled"),
            Self::Taken => Some("joined a task whose result was already taken"),
            Self::Exited => Some("joined a task after the scope that started it exited"),
        }
    }
}

impl HeapPayload for TaskResult {
    fn drain_into(&mut self, work: &mut Vec<Value>) {
        if let Self::Done(value) = std::mem::replace(self, Self::Cancelled) {
            super::heap::retire_owned(std::iter::once(value), work);
        }
    }
}

/// A supervised body's failure, the site of the `supervise` that returned it, and what the
/// accessors of `Fault` answer.
#[derive(Debug)]
pub struct Fault {
    pub panic: crate::interp::Panic,
    pub supervisor: (ModuleId, wizir::span::Span),
    pub report: String,
    pub site: String,
    pub restarts: u32,
    pub(crate) suppressed: Vec<Heap<Self>>,
}

impl Fault {
    pub(super) fn suppressed(&self) -> Vec<&Heap<Self>> {
        let mut found = Vec::new();
        let mut pending: Vec<_> = self.suppressed.iter().rev().collect();
        while let Some(child) = pending.pop() {
            if child.panic.cause.is_cancellation() {
                pending.extend(child.suppressed.iter().rev());
            } else if child.panic.cause.termination().is_none() {
                found.push(child);
            }
        }
        found
    }

    pub(super) fn propagate(
        &self,
        module: ModuleId,
        span: wizir::span::Span,
    ) -> Box<crate::interp::Panic> {
        let mut raised = Box::new(self.panic.clone());
        let mut pending = vec![(self, raised.as_mut())];
        while let Some((fault, panic)) = pending.pop() {
            panic.suppressed = fault
                .suppressed
                .iter()
                .map(|child| child.panic.clone())
                .collect();
            pending.extend(
                fault
                    .suppressed
                    .iter()
                    .map(|child| &**child)
                    .zip(&mut panic.suppressed),
            );
        }
        raised.stack.push(crate::interp::StackEntry {
            name: "supervise".into(),
            module: self.supervisor.0,
            span: self.supervisor.1,
        });
        raised.unwind_module = module;
        raised.unwind_span = span;
        raised
    }
}

impl HeapPayload for Fault {
    fn drain_into(&mut self, work: &mut Vec<Value>) {
        work.extend(self.suppressed.drain(..).map(Value::Fault));
    }
}

#[derive(Debug)]
pub struct ChanSender {
    pub task: TaskKey,
    pub value: Value,
}

#[derive(Debug)]
pub struct ChanState {
    pub id: u64,
    pub capacity: usize,
    pub queue: VecDeque<Value>,
    pub(crate) storage: Option<MemoryCharge>,
    pub closed: bool,
    pub senders: VecDeque<ChanSender>,
    pub receivers: VecDeque<TaskKey>,
}

impl HeapPayload for ChanState {
    fn drain_into(&mut self, work: &mut Vec<Value>) {
        channel_retired();
        self.storage = None;
        super::heap::retire_owned(self.queue.drain(..), work);
        // A parked sender's entry is a copy: the sender still owns its value.
        work.extend(self.senders.drain(..).map(|sender| sender.value));
        self.receivers.clear();
    }
}

#[derive(Debug)]
pub struct ClosureValue {
    pub module: ModuleId,
    pub site: ClosureId,
    /// Which body of the site: a closure inside a generic function's instances has one each.
    pub instance: u32,
    pub captures: Vec<Capture>,
}

impl HeapPayload for ClosureValue {
    fn drain_into(&mut self, work: &mut Vec<Value>) {
        for capture in self.captures.drain(..) {
            match capture {
                Capture::Cell(cell) => cell.drain_into(work),
                Capture::Snapshot(value) => work.push(value),
            }
        }
    }

    fn reset(&mut self, mut value: Self) {
        self.module = value.module;
        self.site = value.site;
        self.instance = value.instance;
        self.captures.append(&mut value.captures);
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FnValue {
    pub module: ModuleId,
    pub site: ItemId,
    pub instance: u32,
}

#[derive(Clone, Debug)]
pub enum Capture {
    /// Shared with the enclosing frame: non-escaping closures.
    Cell(Heap<RefCell<Value>>),
    /// An immutable copy taken at creation: escaping closures.
    Snapshot(Value),
}

impl Capture {
    pub fn take(&mut self) -> Value {
        match self {
            Self::Cell(cell) => std::mem::replace(&mut *cell.borrow_mut(), Value::unit()),
            Self::Snapshot(value) => std::mem::replace(value, Value::unit()),
        }
    }

    pub fn read(&self) -> Value {
        match self {
            Self::Cell(cell) => cell.borrow().clone(),
            Self::Snapshot(value) => value.clone(),
        }
    }
}

impl<T> Heap<T> {
    pub fn new(value: T) -> Self
    where
        T: HeapPayload,
    {
        Self::new_with(value, drain_payload::<T>, reset_payload::<T>)
    }
}

pub fn float_binary(op: BinOp, a: f64, b: f64) -> Result<f64, &'static str> {
    use BinOp::{Add, Div, Mul, Rem, Sub};

    if b == 0.0 {
        match op {
            Div => return Err("division by zero"),
            Rem => return Err("modulo by zero"),
            _ => {}
        }
    }
    let (value, overflow) = match op {
        Add => (a + b, "Float overflow in `+`"),
        Sub => (a - b, "Float overflow in `-`"),
        Mul => (a * b, "Float overflow in `*`"),
        Div => (a / b, "Float overflow in `/`"),
        Rem => (a % b, "Float overflow in `%`"),
        _ => unreachable!("only Float arithmetic reaches float_binary"),
    };
    checked_float(value).map_err(|()| overflow)
}

#[expect(
    clippy::result_unit_err,
    reason = "a non-finite result carries nothing; each caller raises its own failure"
)]
pub fn checked_float(value: f64) -> Result<f64, ()> {
    value.is_finite().then_some(value).ok_or(())
}

/// An arithmetic or bit operator on a fixed-width integer or raw float, or a bit operator on `Int`.
/// `Err` is the panic message.
pub fn numeric_binary(op: NumOp, a: &Value, b: &Value) -> Result<Value, String> {
    if let (Value::Raw(a), Value::Raw(b)) = (a, b) {
        return Ok(Value::Raw(raw_binary(op, *a, *b)));
    }
    let left = a
        .as_integer()
        .expect("an integer operand survived checking");
    let right = if matches!(op, NumOp::Shl | NumOp::Shr) {
        let Value::Int(count) = b else {
            unreachable!("a shift count is an Int")
        };
        FixedInt::from_i64(*count)
    } else {
        b.as_integer()
            .expect("an integer operand survived checking")
    };
    fixed_binary(op, left, right).map(Value::integer)
}

/// `-` on a fixed-width or raw value, and `~` on any integer.
pub fn numeric_unary(op: NumOp, value: &Value) -> Result<Value, String> {
    if let Value::Raw(value) = value {
        return Ok(Value::Raw(raw_unary(op, *value)));
    }
    let value = value
        .as_integer()
        .expect("an integer operand survived checking");
    fixed_unary(op, value).map(Value::integer)
}

pub(crate) fn fixed_binary(op: NumOp, left: FixedInt, right: FixedInt) -> Result<FixedInt, String> {
    let kind = left.kind();
    let overflow = || overflow_message(kind, &format!("`{}`", op.spelling()));
    match op {
        NumOp::Shl | NumOp::Shr => {
            let count = right.as_i64();
            let shifted = if op == NumOp::Shl {
                left.shift_left(count)
            } else {
                left.shift_right(count)
            };
            shifted.ok_or_else(|| shift_message(kind, count))
        }
        NumOp::Add => left.checked_add(right).ok_or_else(overflow),
        NumOp::Sub => left.checked_sub(right).ok_or_else(overflow),
        NumOp::Mul => left.checked_mul(right).ok_or_else(overflow),
        NumOp::Div => left.divide(right).map_err(|fault| match fault {
            IntFault::DivideByZero => "division by zero".to_string(),
            IntFault::Overflow => overflow(),
        }),
        NumOp::Rem => left
            .remainder(right)
            .map_err(|_| "modulo by zero".to_string()),
        NumOp::BitAnd => Ok(left.bit_and(right)),
        NumOp::BitOr => Ok(left.bit_or(right)),
        NumOp::BitXor => Ok(left.bit_xor(right)),
        _ => unreachable!("a binary operator"),
    }
}

pub(crate) fn fixed_unary(op: NumOp, value: FixedInt) -> Result<FixedInt, String> {
    Ok(match op {
        NumOp::Neg => value
            .checked_neg()
            .ok_or_else(|| overflow_message(value.kind(), "negation"))?,
        NumOp::BitNot => value.bit_not(),
        _ => unreachable!("a unary operator"),
    })
}

pub(crate) fn raw_binary(op: NumOp, left: RawFloat, right: RawFloat) -> RawFloat {
    let op = match op {
        NumOp::Add => FloatOp::Add,
        NumOp::Sub => FloatOp::Sub,
        NumOp::Mul => FloatOp::Mul,
        NumOp::Div => FloatOp::Div,
        NumOp::Rem => FloatOp::Rem,
        _ => unreachable!("only arithmetic reaches a raw float"),
    };
    left.binary(op, right)
}

pub(crate) fn raw_unary(op: NumOp, value: RawFloat) -> RawFloat {
    debug_assert_eq!(op, NumOp::Neg);
    value.negated()
}

/// A machine's literal load. The slot keeps the first load's rooted handle, so a later load
/// touches neither the root nor a count ([ADR-0146]).
pub fn load_literal(slot: &mut Option<Value>, text: &str) -> Value {
    match slot {
        Some(literal) => {
            if let Value::Str(WzString {
                repr: StringRepr::Heap(_),
            }) = literal
            {
                super::heap::record_immortal_hit();
            }
            literal.clone()
        }
        None => slot.insert(Value::interned_str(text)).clone(),
    }
}

pub fn drain_payload<T: HeapPayload>(payload: &mut T, work: &mut Vec<Value>) {
    payload.drain_into(work);
}

pub fn reset_payload<T: HeapPayload>(payload: &mut T, value: T) {
    payload.reset(value);
}

pub(crate) struct RetirementWork {
    values: Vec<Value>,
    checked: usize,
}

impl RetirementWork {
    fn new(values: Vec<Value>) -> Self {
        let mut work = Self { values, checked: 0 };
        work.compact();
        work
    }

    pub(crate) fn compact(&mut self) {
        let end = self.values.len();
        let mut write = end;
        let channels = channels_live();
        for read in (self.checked..end).rev() {
            let value = std::mem::replace(&mut self.values[read], Value::Unit);
            if value.retires_node() || channels && value.reaches_channel() {
                write -= 1;
                self.values[write] = value;
            }
        }
        let kept = end - write;
        for offset in 0..kept {
            let value = std::mem::replace(&mut self.values[write + offset], Value::Unit);
            self.values[self.checked + offset] = value;
        }
        self.checked += kept;
        self.values.truncate(self.checked);
    }

    fn pop(&mut self) -> Option<Value> {
        let value = self.values.pop()?;
        self.checked = self.checked.min(self.values.len());
        Some(value)
    }

    pub(crate) fn len(&self) -> usize {
        self.values.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    fn into_values(self) -> Vec<Value> {
        self.values
    }
}

pub fn drain_values(work: Vec<Value>) {
    let mut work = RetirementWork::new(work);
    drain_values_for(&mut work, 1024);
    if work.is_empty() {
        return;
    }
    if channels_live() {
        // A channel's queue closes where its last handle goes, never on the deferred queue.
        let (mut pending, mut visited) = (Vec::new(), Vec::new());
        let reaches: Vec<bool> = work
            .values
            .iter()
            .map(|value| value.reaches_channel_using(&mut pending, &mut visited))
            .collect();
        drop((pending, visited));
        let (mut reaching, mut kept) = (Vec::new(), Vec::new());
        for (value, reaches) in work.into_values().into_iter().zip(reaches) {
            if reaches {
                reaching.push(value);
            } else {
                kept.push(value);
            }
        }
        work = RetirementWork::new(kept);
        let mut reaching = RetirementWork::new(reaching);
        let drained = drain_values_for(&mut reaching, usize::MAX);
        super::heap::record_unbudgeted_drained(drained);
        if work.is_empty() {
            return;
        }
    }
    if let Err(mut work) = super::heap::defer_values(work) {
        let drained = drain_values_for(&mut work, usize::MAX);
        super::heap::record_unbudgeted_drained(drained);
    }
}

pub fn drain_deferred(budget: usize) {
    let Some((mut work, orphaned)) = super::heap::take_deferred_chunk() else {
        return;
    };
    let drained = drain_values_for(&mut work, budget);
    super::heap::record_deferred_drained(drained);
    super::heap::return_deferred_chunk(work, orphaned);
}

/// Structural equality; finite Float uses numeric equality (`-0.0 == 0.0`).
/// Iterative, because a value nests as deep as the program that built it.
pub fn values_equal(left: &Value, right: &Value) -> bool {
    let mut pair = (left, right);
    let mut work = Vec::new();
    loop {
        let (left, right) = pair;
        let same = match (left, right) {
            (Value::Int(left), Value::Int(right)) => left == right,
            #[expect(clippy::float_cmp, reason = "`Float` equality is exact and numeric")]
            (Value::Float(left), Value::Float(right)) => left == right,
            (Value::Fixed(left), Value::Fixed(right)) => left == right,
            (Value::Raw(left), Value::Raw(right)) => left == right,
            (Value::Bool(left), Value::Bool(right)) => left == right,
            (Value::Unit, Value::Unit) => true,
            (Value::Str(left), Value::Str(right)) => left == right,
            (Value::Bytes(left), Value::Bytes(right)) => left == right,
            (Value::Tuple(left), Value::Tuple(right)) => {
                pair_up(&mut work, left.iter(), right.iter())
            }
            (Value::List(left), Value::List(right))
                if left.flat().is_none() && right.flat().is_none() =>
            {
                pair_up(&mut work, left.general().iter(), right.general().iter())
            }
            (Value::List(left), Value::List(right)) => {
                left.len() == right.len()
                    && left
                        .iter()
                        .zip(right.iter())
                        .all(|(left, right)| values_equal(&left, &right))
            }
            (Value::Deque(left), Value::Deque(right)) => {
                pair_up(&mut work, left.iter(), right.iter())
            }
            // A heap's identity is the multiset it holds. Any one total order canonicalizes both
            // sides without changing whether they are equal, so `Desc` is not applied.
            (Value::Heap(left), Value::Heap(right)) => {
                left.len() == right.len() && {
                    work.extend(
                        canonical_order(left)
                            .into_iter()
                            .zip(canonical_order(right)),
                    );
                    true
                }
            }
            (Value::Map(left), Value::Map(right)) => pair_up_entries(&mut work, left, right),
            (Value::Set(left), Value::Set(right)) => {
                left.len() == right.len() && left.iter().all(|element| right.contains(element))
            }
            (Value::Struct(left), Value::Struct(right)) => {
                left.id() == right.id() && pair_up(&mut work, left.iter(), right.iter())
            }
            (Value::Enum(left), Value::Enum(right)) => {
                left.id() == right.id()
                    && left.variant() == right.variant()
                    && pair_up(&mut work, left.iter(), right.iter())
            }
            _ => false,
        };
        if !same {
            return false;
        }
        let Some(next) = work.pop() else {
            return true;
        };
        pair = next;
    }
}

/// The total order `Ord` supplies: numeric for `Int` and finite `Float`, byte order for `String`,
/// lexicographic for products, declaration order for enum variants. `Desc` reverses its payload.
/// Maps have no order: the checker rejects them.
pub fn compare_values(desc: EnumId, left: &Value, right: &Value) -> Ordering {
    // Depth-first, left to right, first difference wins. Sequences that agree elementwise are then
    // ordered by length, so `Lengths` is pushed before the elements.
    enum Step<'value> {
        Pair(&'value Value, &'value Value),
        Lengths(usize, usize),
    }
    // Reversed: a stack pops backwards and the leftmost difference decides.
    fn push_sequence<'work>(
        work: &mut Vec<Step<'work>>,
        lefts: &'work [Value],
        rights: &'work [Value],
    ) {
        work.push(Step::Lengths(lefts.len(), rights.len()));
        for (left, right) in lefts.iter().zip(rights).rev() {
            work.push(Step::Pair(left, right));
        }
    }
    let mut step = Step::Pair(left, right);
    let mut work = Vec::new();
    loop {
        let ordering = match step {
            Step::Lengths(left, right) => left.cmp(&right),
            Step::Pair(left, right) => match (left, right) {
                (Value::Int(left), Value::Int(right)) => left.cmp(right),
                (Value::Float(left), Value::Float(right)) => left
                    .partial_cmp(right)
                    .expect("non-finite Float reached derived order"),
                (Value::Fixed(left), Value::Fixed(right)) => left.compare(*right),
                (Value::Raw(left), Value::Raw(right)) => {
                    left.total_key().compare(right.total_key())
                }
                (Value::Bool(left), Value::Bool(right)) => left.cmp(right),
                (Value::Str(left), Value::Str(right)) => left.as_ref().cmp(right.as_ref()),
                (Value::Bytes(left), Value::Bytes(right)) => left.cmp(right),
                (Value::Tuple(left), Value::Tuple(right))
                | (Value::Struct(left), Value::Struct(right)) => {
                    push_sequence(&mut work, left, right);
                    Ordering::Equal
                }
                (Value::List(left), Value::List(right))
                    if left.flat().is_none() && right.flat().is_none() =>
                {
                    push_sequence(&mut work, left.general(), right.general());
                    Ordering::Equal
                }
                (Value::List(left), Value::List(right)) => left
                    .iter()
                    .zip(right.iter())
                    .map(|(left, right)| compare_values(desc, &left, &right))
                    .find(|ordering| *ordering != Ordering::Equal)
                    .unwrap_or_else(|| left.len().cmp(&right.len())),
                (Value::Deque(lefts), Value::Deque(rights)) => {
                    work.push(Step::Lengths(lefts.len(), rights.len()));
                    for (left, right) in lefts.iter().zip(rights.iter()).rev() {
                        work.push(Step::Pair(left, right));
                    }
                    Ordering::Equal
                }
                (Value::Enum(left_payload), Value::Enum(right_payload)) => {
                    let by_variant = left_payload.variant().cmp(&right_payload.variant());
                    if by_variant == Ordering::Equal {
                        if left_payload.id() == desc.0 && right_payload.id() == desc.0 {
                            push_sequence(&mut work, right_payload, left_payload);
                        } else {
                            push_sequence(&mut work, left_payload, right_payload);
                        }
                    }
                    by_variant
                }
                _ => Ordering::Equal,
            },
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
        let Some(next) = work.pop() else {
            return Ordering::Equal;
        };
        step = next;
    }
}

fn narrowed_window(
    window: Option<(usize, usize)>,
    len: usize,
    start: usize,
    end: usize,
) -> Option<(usize, usize)> {
    let (offset, limit) = window.unwrap_or((0, len));
    if start > end || end > limit - offset {
        return None;
    }
    Some((offset + start, offset + end))
}

fn drain_values_for(work: &mut RetirementWork, budget: usize) -> usize {
    let mut drained = 0;
    while let Some(value) = work.pop() {
        if !value.retires_node() {
            continue;
        }
        if drained == budget {
            work.values.push(value);
            work.compact();
            break;
        }
        drained += 1;
        match value {
            Value::Str(_) | Value::Bytes(_) => {}
            Value::Host(handle) => handle.drain_into(&mut work.values),
            Value::Tuple(fields) | Value::Struct(fields) | Value::Enum(fields) => {
                fields.drain_into(&mut work.values);
            }
            Value::Heap(values) => values.drain_into(&mut work.values),
            Value::List(list) => list.drain_into(&mut work.values),
            Value::Map(map) => map.drain_into(&mut work.values),
            Value::Set(set) => set.drain_into(&mut work.values),
            Value::Deque(values) => values.drain_into(&mut work.values),
            Value::Closure(closure) => closure.drain_into(&mut work.values),
            Value::Task(task) => task.drain_into(&mut work.values),
            Value::Chan(channel) => channel.drain_into(&mut work.values),
            Value::Fault(fault) => fault.drain_into(&mut work.values),
            Value::Secret(secret) => secret.drain_into(&mut work.values),
            Value::Int(_)
            | Value::Float(_)
            | Value::Fixed(_)
            | Value::Raw(_)
            | Value::Bool(_)
            | Value::Unit
            | Value::Fn(_)
            | Value::Callback(_)
            | Value::Builtin(_)
            | Value::StructCtor(_)
            | Value::VariantCtor(_, _) => unreachable!("a scalar has no node to retire"),
        }
        work.compact();
    }
    drained
}

#[inline]
fn pair_up<'value>(
    work: &mut Vec<(&'value Value, &'value Value)>,
    left: impl ExactSizeIterator<Item = &'value Value>,
    right: impl ExactSizeIterator<Item = &'value Value>,
) -> bool {
    left.len() == right.len() && {
        work.extend(left.zip(right));
        true
    }
}

fn canonical_order(values: &[Value]) -> Vec<&Value> {
    const CANONICAL: EnumId = EnumId(u32::MAX);
    let mut sorted: Vec<&Value> = values.iter().collect();
    sorted.sort_by(|left, right| compare_values(CANONICAL, left, right));
    sorted
}

fn pair_up_entries<'value>(
    work: &mut Vec<(&'value Value, &'value Value)>,
    left: &'value WzMap,
    right: &'value WzMap,
) -> bool {
    left.len() == right.len()
        && left.iter().all(|(key, value)| {
            right.get(key).is_some_and(|other| {
                work.push((value, other));
                true
            })
        })
}

thread_local! {
    static LIVE_CHANNELS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Counts a channel the running machine created, until its state retires.
pub fn channel_opened() {
    LIVE_CHANNELS.set(LIVE_CHANNELS.get() + 1);
}

fn channel_retired() {
    LIVE_CHANNELS.set(LIVE_CHANNELS.get().saturating_sub(1));
}

pub fn channels_live() -> bool {
    LIVE_CHANNELS.get() > 0
}

const REACH_UNKNOWN: u8 = 0;
const REACH_NO: u8 = 1;
const REACH_YES: u8 = 2;

impl Value {
    /// Whether releasing this value could retire a channel, so its release is observable ([ADR-0209]).
    /// A node caches its answer until `make_mut` hands out its payload.
    pub fn reaches_channel(&self) -> bool {
        self.reaches_channel_using(&mut Vec::new(), &mut Vec::new())
    }

    /// The same answer, walking with the caller's buffers; a leaf or a cached node allocates nothing.
    pub fn reaches_channel_using<'value>(
        &'value self,
        pending: &mut Vec<&'value Self>,
        visited: &mut Vec<&'value Self>,
    ) -> bool {
        if !channels_live() {
            return false;
        }
        match self.reach() {
            Some(REACH_NO) => return false,
            Some(REACH_YES) => return true,
            Some(_) => {}
            None => return matches!(self, Self::Chan(_)),
        }
        pending.clear();
        visited.clear();
        pending.push(self);
        while let Some(value) = pending.pop() {
            match value.reach() {
                Some(REACH_NO) => continue,
                Some(REACH_YES) => {
                    self.set_reach(REACH_YES);
                    return true;
                }
                Some(_) => visited.push(value),
                None => {}
            }
            match value {
                Self::Chan(_) => {
                    self.set_reach(REACH_YES);
                    return true;
                }
                Self::Tuple(values) | Self::Struct(values) | Self::Enum(values) => {
                    pending.extend(values.iter());
                }
                Self::Heap(values) => pending.extend(values.iter()),
                Self::List(list) => pending.extend(list.stored()),
                Self::Map(map) => pending.extend(map.iter().map(|entry| &entry.1)),
                Self::Deque(values) => pending.extend(values.iter()),
                Self::Closure(closure) => {
                    for capture in &closure.captures {
                        match capture {
                            Capture::Snapshot(value) => pending.push(value),
                            Capture::Cell(_) => {
                                self.set_reach(REACH_YES);
                                return true;
                            }
                        }
                    }
                }
                Self::Int(_)
                | Self::Float(_)
                | Self::Fixed(_)
                | Self::Raw(_)
                | Self::Bool(_)
                | Self::Unit
                | Self::Str(_)
                | Self::Bytes(_)
                | Self::Set(_)
                | Self::Fn(_)
                | Self::Callback(_)
                | Self::Builtin(_)
                | Self::StructCtor(_)
                | Self::VariantCtor(..)
                | Self::Task(_)
                | Self::Fault(_)
                | Self::Host(_)
                | Self::Secret(_) => {}
            }
        }
        for value in visited.drain(..) {
            if value.reach() == Some(REACH_UNKNOWN) {
                value.set_reach(REACH_NO);
            }
        }
        false
    }

    fn reach(&self) -> Option<u8> {
        match self {
            Self::Tuple(values) | Self::Struct(values) | Self::Enum(values) => Some(values.reach()),
            Self::Heap(values) => Some(values.reach()),
            Self::List(list) => Some(list.reach()),
            Self::Map(map) => Some(map.reach()),
            Self::Deque(values) => Some(values.reach()),
            Self::Closure(closure) => Some(closure.reach()),
            _ => None,
        }
    }

    fn set_reach(&self, reach: u8) {
        match self {
            Self::Tuple(values) | Self::Struct(values) | Self::Enum(values) => {
                values.set_reach(reach);
            }
            Self::Heap(values) => values.set_reach(reach),
            Self::List(list) => list.set_reach(reach),
            Self::Map(map) => map.set_reach(reach),
            Self::Deque(values) => values.set_reach(reach),
            Self::Closure(closure) => closure.set_reach(reach),
            _ => {}
        }
    }
}
