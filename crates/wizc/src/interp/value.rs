mod bytes;
mod cleanup;
mod collections;
mod render;
mod secret;

pub use super::heap::Heap;
pub use super::key::MapKey;
pub use crate::execution::TaskKey;
pub use bytes::WzBytes;
pub(crate) use cleanup::{argument_plan, cleanup_plan, cleanup_values};
pub use collections::{WzMap, WzSet};
pub(crate) use collections::{
    byte_slice_string, iter_advance, iter_element, iter_len, range_slice_bounds, slice_sequence,
    slice_string, take_iter_element,
};
pub(crate) use render::{format_value, render_float, repeat_text};
pub use render::{render_debug, render_display};
pub use secret::ZeroedBytes;
pub(crate) use secret::compare as compare_secrets;

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::VecDeque;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::{Deref, Range};
#[cfg(not(target_family = "wasm"))]
use std::rc::Rc;

use crate::ast::{BinOp, ClosureId, FloatLit, ItemId};
use crate::check::types::{BuiltinId, EnumId, ModuleId, StructId, Ty};
use crate::numeric::{
    Exact, FixedInt, FloatKind, FloatOp, IntFault, IntKind, NumOp, RawFloat, overflow_message,
    shift_message,
};
use crate::runtime::observations::Crossing;

pub(crate) trait HeapPayload: Sized {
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
pub struct WzList {
    storage: Heap<Vec<Value>>,
    start: usize,
    len: usize,
}

impl WzList {
    pub(crate) fn new(values: Vec<Value>) -> Self {
        let len = values.len();
        Self {
            storage: Heap::new(values),
            start: 0,
            len,
        }
    }

    pub(crate) fn from_values(values: impl ExactSizeIterator<Item = Value>) -> Self {
        let len = values.len();
        Self {
            storage: Heap::from_values(values),
            start: 0,
            len,
        }
    }

    #[must_use]
    pub(crate) fn slice(&self, start: usize, end: usize) -> Self {
        debug_assert!(start <= end && end <= self.len);
        Self {
            storage: self.storage.clone(),
            start: self.start + start,
            len: end - start,
        }
    }

    pub(crate) fn as_slice(&self) -> &[Value] {
        &self.storage[self.start..self.start + self.len]
    }

    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn is_unique(&self) -> bool {
        self.storage.is_unique()
    }

    pub(crate) fn as_mut_slice(&mut self) -> &mut [Value] {
        self.detach_visible_if_shared();
        let start = self.start;
        let end = start + self.len;
        &mut self.storage.make_mut()[start..end]
    }

    pub(crate) fn push(&mut self, value: Value) {
        self.normalize();
        self.storage.make_mut().push(value);
        self.len += 1;
    }

    pub(crate) fn pop(&mut self) -> Option<Value> {
        self.normalize();
        let value = self.storage.make_mut().pop();
        if value.is_some() {
            self.len -= 1;
        }
        value
    }

    pub(crate) fn remove(&mut self, index: usize) -> Value {
        assert!(index < self.len);
        self.detach_visible_if_shared();
        let value = self.storage.make_mut().remove(self.start + index);
        self.len -= 1;
        value
    }

    pub(super) fn sort_by(&mut self, compare: impl FnMut(&Value, &Value) -> Ordering) {
        self.as_mut_slice().sort_by(compare);
    }

    pub(crate) fn swap(&mut self, a: usize, b: usize) {
        self.as_mut_slice().swap(a, b);
    }

    pub(crate) fn replace_range(&mut self, range: Range<usize>, replacement: Self) {
        debug_assert!(range.start <= range.end && range.end <= self.len);
        let replacement = replacement.into_vec();
        self.normalize();
        let values = self.storage.make_mut();
        values.splice(range, replacement);
        self.len = values.len();
    }

    #[must_use]
    pub(crate) fn concat(mut self, other: Self) -> Self {
        let other = other.into_vec();
        self.normalize();
        let values = self.storage.make_mut();
        values.extend(other);
        self.len = values.len();
        self
    }

    fn detach_visible_if_shared(&mut self) {
        if self.storage.is_unique() {
            return;
        }
        self.storage = Heap::from_values(self.as_slice().iter().cloned());
        super::heap::record_cow_clone(self.len);
        self.start = 0;
    }

    fn normalize(&mut self) {
        if self.start == 0 && self.len == self.storage.len() {
            return;
        }
        let replacement = Heap::new(Vec::new());
        let storage = std::mem::replace(&mut self.storage, replacement);
        self.storage = Heap::new(take_window(storage, self.start, self.len));
        self.start = 0;
    }

    fn into_vec(mut self) -> Vec<Value> {
        self.normalize();
        match self.storage.try_unwrap() {
            Ok(values) => values,
            Err(storage) => storage.as_slice().to_vec(),
        }
    }
}

impl Deref for WzList {
    type Target = [Value];

    fn deref(&self) -> &Self::Target {
        self.as_slice()
    }
}

#[derive(Clone)]
#[cfg(not(target_family = "wasm"))]
pub(crate) struct NativeIntList {
    storage: Heap<Vec<Value>>,
    values: Rc<Vec<i64>>,
}

#[cfg(not(target_family = "wasm"))]
impl NativeIntList {
    pub(crate) fn new() -> Self {
        Self {
            storage: Heap::new(Vec::new()),
            values: Rc::new(Vec::new()),
        }
    }

    pub(crate) fn from_list(list: WzList) -> Result<Self, WzList> {
        if !list.is_unique() {
            return Err(list);
        }
        let Some(values) = list
            .as_slice()
            .iter()
            .map(|value| match value {
                Value::Int(value) => Some(*value),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
        else {
            return Err(list);
        };
        Ok(Self {
            storage: list.storage,
            values: Rc::new(values),
        })
    }

    pub(crate) fn is_unique(&self) -> bool {
        self.storage.is_unique()
    }

    pub(crate) fn values(&self) -> &[i64] {
        &self.values
    }

    pub(crate) fn values_mut(&mut self) -> Option<&mut Vec<i64>> {
        Rc::get_mut(&mut self.values)
    }

    pub(crate) fn write(&mut self, index: usize, value: i64) -> bool {
        if index >= self.values.len() {
            return false;
        }
        debug_assert_eq!(
            self.storage.is_unique(),
            Rc::strong_count(&self.values) == 1
        );
        if !self.storage.is_unique() {
            self.storage = Heap::from_values(std::iter::empty());
            super::heap::record_cow_clone(self.values.len());
        }
        Rc::make_mut(&mut self.values)[index] = value;
        true
    }

    pub(crate) fn push(&mut self, value: i64) {
        debug_assert_eq!(
            self.storage.is_unique(),
            Rc::strong_count(&self.values) == 1
        );
        if !self.storage.is_unique() {
            self.storage = Heap::from_values(std::iter::empty());
            super::heap::record_cow_clone(self.values.len());
        }
        Rc::make_mut(&mut self.values).push(value);
    }

    pub(crate) fn into_list(mut self) -> WzList {
        let len = self.values.len();
        let values = self.values.iter().copied().map(Value::Int);
        if self.storage.is_unique() {
            *self.storage.make_mut() = values.collect();
        } else {
            self.storage = Heap::from_values(values);
            super::heap::record_cow_clone(len);
        }
        WzList {
            storage: self.storage,
            start: 0,
            len,
        }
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

    fn new(text: &str) -> Self {
        match text.chars().next() {
            Some(character) if character.len_utf8() == text.len() => Self::from_char(character),
            _ => Self {
                repr: StringRepr::Heap(Heap::new(text.to_string())),
            },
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

/// A driver directory handle, handed back to the driver when its last reference drops.
pub struct Lease {
    handle: u64,
    released: std::rc::Rc<RefCell<Vec<u64>>>,
}

impl Lease {
    pub fn new(handle: u64, released: std::rc::Rc<RefCell<Vec<u64>>>) -> Self {
        Self { handle, released }
    }

    pub fn handle(&self) -> u64 {
        self.handle
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.released.borrow_mut().push(self.handle);
    }
}

impl fmt::Debug for Lease {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "#{}", self.handle)
    }
}

#[derive(Clone, Debug)]
pub enum Value {
    Int(i64),
    Float(f64),
    /// Any integer domain but `Int`, which keeps its own variant.
    Fixed(FixedInt),
    Raw(RawFloat),
    Bool(bool),
    Unit,
    Str(WzString),
    Bytes(WzBytes),
    Tuple(Heap<Vec<Self>>),
    List(WzList),
    Map(Heap<WzMap>),
    Set(Heap<WzSet>),
    Deque(Heap<VecDeque<Self>>),
    /// A min-heap. The outer name is the language type; the inner is the reference-counted box.
    Heap(Heap<Vec<Self>>),
    Struct {
        id: StructId,
        fields: Heap<Vec<Self>>,
    },
    Enum {
        id: EnumId,
        variant: u32,
        payload: Heap<Vec<Self>>,
    },
    Fn(FnValue),
    Builtin(BuiltinId),
    StructCtor(StructId),
    VariantCtor(EnumId, u32),
    Closure(Heap<ClosureValue>),
    /// A handle to a green task, owning the result because the scheduler recycles its slot.
    Task(Heap<RefCell<TaskResult>>),
    /// The one reference-semantic value: how two green tasks share anything.
    Chan(Heap<RefCell<ChanState>>),
    /// What `supervise` returns for a failed body.
    Fault(Heap<Fault>),
    Lease(std::rc::Rc<Lease>),
    /// Bytes that show as `<redacted>` and are zeroed with their last reference.
    Secret(Heap<ZeroedBytes>),
}

impl Value {
    pub(crate) fn secret(bytes: Vec<u8>) -> Self {
        Self::Secret(Heap::new(ZeroedBytes::new(bytes)))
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

    pub(super) fn int_literal(value: Exact, ty: Option<&Ty>) -> Self {
        let kind = ty.and_then(Ty::int_kind).unwrap_or(IntKind::I64);
        Self::integer(
            FixedInt::from_exact(kind, value).expect("the checker admits only literals that fit"),
        )
    }

    pub(super) fn float_literal(value: FloatLit, ty: Option<&Ty>) -> Self {
        match ty {
            Some(Ty::Raw(FloatKind::F32)) => Self::Raw(RawFloat::from_f32(
                value
                    .single
                    .expect("the checker admits only binary32 literals that fit"),
            )),
            Some(Ty::Raw(FloatKind::F64)) => Self::Raw(RawFloat::from_f64(value.double)),
            _ => Self::Float(
                checked_float(value.double).expect("lowering admits only finite Float literals"),
            ),
        }
    }

    /// How a value crossing to another task travels when `holders` of its root's references are
    /// the crossing's own: it moves when nothing else shares the root.
    pub(crate) fn crossing(&self, holders: usize) -> Crossing {
        let count = match self {
            Self::Str(text) => match &text.repr {
                StringRepr::Heap(text) => text.strong_count(),
                StringRepr::Inline(_) => return Crossing::Copy,
            },
            Self::Bytes(bytes) => bytes.storage_count(),
            Self::List(list) => list.storage.strong_count(),
            Self::Tuple(values) | Self::Heap(values) => values.strong_count(),
            Self::Struct { fields, .. } => fields.strong_count(),
            Self::Enum { payload, .. } => payload.strong_count(),
            Self::Map(map) => map.strong_count(),
            Self::Set(set) => set.strong_count(),
            Self::Deque(values) => values.strong_count(),
            Self::Closure(closure) => closure.strong_count(),
            Self::Task(task) => task.strong_count(),
            Self::Chan(channel) => channel.strong_count(),
            Self::Fault(fault) => fault.strong_count(),
            Self::Secret(secret) => secret.strong_count(),
            Self::Int(_)
            | Self::Float(_)
            | Self::Fixed(_)
            | Self::Raw(_)
            | Self::Bool(_)
            | Self::Unit
            | Self::Fn(_)
            | Self::Builtin(_)
            | Self::Lease(_)
            | Self::StructCtor(_)
            | Self::VariantCtor(_, _) => return Crossing::Copy,
        };
        if count <= holders {
            Crossing::Move
        } else {
            Crossing::Copy
        }
    }

    pub(crate) fn has_selected(&self, path: &[ValueProjection]) -> bool {
        self.selected_window(path).is_some()
    }

    pub(crate) fn selected_len(&self, path: &[ValueProjection]) -> Option<usize> {
        let (value, window) = self.selected_window(path)?;
        let len = match value {
            Self::List(items) => items.len(),
            Self::Bytes(bytes) => bytes.len(),
            _ => return None,
        };
        Some(window.map_or(len, |(start, end)| end - start))
    }

    pub(crate) fn copy_selected(&self, path: &[ValueProjection]) -> Option<Self> {
        let (value, window) = self.selected_window(path)?;
        match (value, window) {
            (Self::List(items), Some((start, end))) => Some(Self::List(items.slice(start, end))),
            (Self::Bytes(bytes), Some((start, _)))
                if matches!(path.last(), Some(ValueProjection::Index(_))) =>
            {
                Some(Self::byte(bytes.as_slice()[start]))
            }
            (Self::Bytes(bytes), Some((start, end))) => Some(Self::Bytes(bytes.slice(start, end))),
            (value, None) => Some(value.clone()),
            _ => None,
        }
    }

    pub(crate) fn remove_selected_vacancy(&mut self, path: &[ValueProjection]) -> bool {
        let mut value = self;
        let mut window = None;
        for (depth, projection) in path.iter().enumerate() {
            match projection {
                ValueProjection::Slice(start, end) => {
                    let Self::List(items) = value else {
                        return false;
                    };
                    let Some(narrowed) = narrowed_window(window, items.len(), *start, *end) else {
                        return false;
                    };
                    window = Some(narrowed);
                }
                ValueProjection::Index(index) => {
                    let Self::List(items) = value else {
                        return false;
                    };
                    let (offset, limit) = window.unwrap_or((0, items.len()));
                    if *index >= limit - offset {
                        return false;
                    }
                    if depth + 1 == path.len() {
                        if !matches!(items.as_slice()[offset + index], Self::Unit) {
                            return false;
                        }
                        drop(items.remove(offset + index));
                        return true;
                    }
                    value = &mut items.as_mut_slice()[offset + index];
                    window = None;
                }
                ValueProjection::Field(index) => {
                    if window.is_some() {
                        return false;
                    }
                    let (Self::Struct { fields, .. }
                    | Self::Tuple(fields)
                    | Self::Enum {
                        payload: fields, ..
                    }) = value
                    else {
                        return false;
                    };
                    let Some(selected) = fields.make_mut().get_mut(*index) else {
                        return false;
                    };
                    value = selected;
                }
                ValueProjection::Key(key) => {
                    if window.is_some() {
                        return false;
                    }
                    let Self::Map(map) = value else {
                        return false;
                    };
                    let Some(selected) = map.make_mut().get_mut(key) else {
                        return false;
                    };
                    value = selected;
                }
            }
        }
        false
    }

    pub(crate) fn copy_fields(&self, fields: &[u32]) -> Option<Self> {
        self.field_path_ref(fields).cloned()
    }

    pub(crate) fn take_fields(&mut self, path: &[u32]) -> Option<Self> {
        self.field_path_ref(path)?;
        let mut value = self;
        let mut remaining = path;
        while let Some((first, rest)) = remaining.split_first() {
            value = match value {
                Self::Struct { fields, .. }
                | Self::Tuple(fields)
                | Self::Enum {
                    payload: fields, ..
                } => {
                    if !fields.is_unique() {
                        return fields.get(*first as usize)?.copy_fields(rest);
                    }
                    fields.make_mut().get_mut(*first as usize)?
                }
                Self::List(items) => items.as_mut_slice().get_mut(*first as usize)?,
                _ => return None,
            };
            remaining = rest;
        }
        Some(std::mem::replace(value, Self::unit()))
    }

    pub(crate) fn decompose(self, nominal: StructId, arity: usize) -> Result<Self, Self> {
        match self {
            Self::Struct { id, fields } if id == nominal && fields.len() == arity => {
                Ok(Self::Tuple(fields))
            }
            other => Err(other),
        }
    }

    pub fn unit() -> Self {
        Self::Unit
    }

    pub fn str(text: impl AsRef<str>) -> Self {
        Self::Str(WzString::new(text.as_ref()))
    }

    pub(super) fn character(character: char) -> Self {
        Self::Str(WzString::from_char(character))
    }

    pub(super) fn interned_str(text: &str) -> Self {
        if let Some(character) = text.chars().next()
            && character.len_utf8() == text.len()
        {
            return Self::character(character);
        }
        Self::Str(WzString::from_heap(Heap::literal(text)))
    }

    fn selected_window(&self, path: &[ValueProjection]) -> Option<(&Self, Option<(usize, usize)>)> {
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
                    value = items.get(offset + index)?;
                    window = None;
                }
                _ if window.is_none() => {
                    value = value.selected_step(projection)?;
                }
                _ => return None,
            }
        }
        Some((value, window))
    }

    fn field_path_ref(&self, fields: &[u32]) -> Option<&Self> {
        let mut value = self;
        for field in fields {
            value = match value {
                Self::Struct { fields, .. } | Self::Tuple(fields) => fields.get(*field as usize)?,
                Self::Enum { payload, .. } => payload.get(*field as usize)?,
                Self::List(items) => items.get(*field as usize)?,
                _ => return None,
            };
        }
        Some(value)
    }

    fn selected_step(&self, projection: &ValueProjection) -> Option<&Self> {
        match (projection, self) {
            (
                ValueProjection::Field(index),
                Self::Struct { fields, .. }
                | Self::Tuple(fields)
                | Self::Enum {
                    payload: fields, ..
                },
            ) => fields.get(*index),
            (ValueProjection::Field(index) | ValueProjection::Index(index), Self::List(items)) => {
                items.get(*index)
            }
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

#[derive(Clone)]
pub(crate) enum ValueProjection {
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
    /// The scope that started the task has exited and closed what no join took.
    Exited,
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
    pub supervisor: (ModuleId, crate::span::Span),
    pub kind: u32,
    pub summary: String,
    pub report: String,
    pub site: String,
    pub restarts: u32,
    pub suppressed: Vec<Value>,
}

impl HeapPayload for Fault {
    fn drain_into(&mut self, work: &mut Vec<Value>) {
        work.append(&mut self.suppressed);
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
    pub closed: bool,
    pub senders: VecDeque<ChanSender>,
    pub receivers: VecDeque<TaskKey>,
}

impl HeapPayload for ChanState {
    fn drain_into(&mut self, work: &mut Vec<Value>) {
        channel_retired();
        super::heap::retire_owned(self.queue.drain(..), work);
        // A parked sender's entry is a copy: the sender still owns its value.
        work.extend(self.senders.drain(..).map(|sender| sender.value));
        self.receivers.clear();
    }

    fn reset(&mut self, mut value: Self) {
        if !buffer_fits(self.queue.capacity(), value.queue.len())
            || !buffer_fits(self.senders.capacity(), value.senders.len())
            || !buffer_fits(self.receivers.capacity(), value.receivers.len())
        {
            *self = value;
            return;
        }
        self.id = value.id;
        self.capacity = value.capacity;
        self.closed = value.closed;
        self.queue.append(&mut value.queue);
        self.senders.append(&mut value.senders);
        self.receivers.append(&mut value.receivers);
    }
}

#[derive(Debug)]
pub struct ClosureValue {
    pub module: ModuleId,
    pub site: ClosureId,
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
        self.captures.append(&mut value.captures);
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FnValue {
    pub module: ModuleId,
    pub site: ItemId,
}

#[derive(Clone, Debug)]
pub enum Capture {
    /// Shared with the enclosing frame: non-escaping closures.
    Cell(Heap<RefCell<Value>>),
    /// An immutable copy taken at creation: escaping closures.
    Snapshot(Value),
}

impl Capture {
    pub(crate) fn take(&mut self) -> Value {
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
    pub(crate) fn new(value: T) -> Self
    where
        T: HeapPayload,
    {
        Self::new_with(value, drain_payload::<T>, reset_payload::<T>)
    }
}

impl Heap<Vec<Value>> {
    pub(crate) fn from_values(values: impl ExactSizeIterator<Item = Value>) -> Self {
        let len = values.len();
        Self::new_built(
            drain_payload::<Vec<Value>>,
            reset_payload::<Vec<Value>>,
            |previous| {
                let mut storage = previous
                    .filter(|previous| buffer_fits(previous.capacity(), len))
                    .unwrap_or_else(|| Vec::with_capacity(len));
                storage.extend(values);
                storage
            },
        )
    }
}

pub(crate) fn float_binary(op: BinOp, a: f64, b: f64) -> Result<f64, &'static str> {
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

pub(crate) fn checked_float(value: f64) -> Result<f64, ()> {
    value.is_finite().then_some(value).ok_or(())
}

/// An arithmetic or bit operator on a fixed-width integer or raw float, or a bit operator on `Int`.
/// `Err` is the panic message.
pub(crate) fn numeric_binary(op: NumOp, a: &Value, b: &Value) -> Result<Value, String> {
    if let (Value::Raw(a), Value::Raw(b)) = (a, b) {
        let op = match op {
            NumOp::Add => FloatOp::Add,
            NumOp::Sub => FloatOp::Sub,
            NumOp::Mul => FloatOp::Mul,
            NumOp::Div => FloatOp::Div,
            NumOp::Rem => FloatOp::Rem,
            _ => unreachable!("only arithmetic reaches a raw float"),
        };
        return Ok(Value::Raw(a.binary(op, *b)));
    }
    let left = a
        .as_integer()
        .expect("an integer operand survived checking");
    let kind = left.kind();
    let answer = match op {
        NumOp::Shl | NumOp::Shr => {
            let Value::Int(count) = b else {
                unreachable!("a shift count is an Int")
            };
            let shifted = if op == NumOp::Shl {
                left.shift_left(*count)
            } else {
                left.shift_right(*count)
            };
            shifted.ok_or_else(|| shift_message(kind, *count))?
        }
        _ => {
            let right = b
                .as_integer()
                .expect("an integer operand survived checking");
            let overflow = || overflow_message(kind, &format!("`{}`", op.spelling()));
            match op {
                NumOp::Add => left.checked_add(right).ok_or_else(overflow)?,
                NumOp::Sub => left.checked_sub(right).ok_or_else(overflow)?,
                NumOp::Mul => left.checked_mul(right).ok_or_else(overflow)?,
                NumOp::Div => left.divide(right).map_err(|fault| match fault {
                    IntFault::DivideByZero => "division by zero".to_string(),
                    IntFault::Overflow => overflow(),
                })?,
                NumOp::Rem => left
                    .remainder(right)
                    .map_err(|_| "modulo by zero".to_string())?,
                NumOp::BitAnd => left.bit_and(right),
                NumOp::BitOr => left.bit_or(right),
                NumOp::BitXor => left.bit_xor(right),
                _ => unreachable!("a binary operator"),
            }
        }
    };
    Ok(Value::integer(answer))
}

/// `-` on a fixed-width or raw value, and `~` on any integer.
pub(crate) fn numeric_unary(op: NumOp, value: &Value) -> Result<Value, String> {
    if let Value::Raw(value) = value {
        debug_assert_eq!(op, NumOp::Neg);
        return Ok(Value::Raw(value.negated()));
    }
    let value = value
        .as_integer()
        .expect("an integer operand survived checking");
    Ok(Value::integer(match op {
        NumOp::Neg => value
            .checked_neg()
            .ok_or_else(|| overflow_message(value.kind(), "negation"))?,
        NumOp::BitNot => value.bit_not(),
        _ => unreachable!("a unary operator"),
    }))
}

/// A machine's literal load. The slot keeps the first load's rooted handle, so a later load
/// touches neither the root nor a count ([ADR-0146]).
pub(crate) fn load_literal(slot: &mut Option<Value>, text: &str) -> Value {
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

#[cfg(not(target_family = "wasm"))]
pub(crate) fn take_field(value: Value, at: usize) -> Value {
    fn from_values(values: Heap<Vec<Value>>, at: usize) -> Value {
        match values.try_unwrap() {
            Ok(mut values) => std::mem::replace(&mut values[at], Value::unit()),
            Err(values) => values[at].clone(),
        }
    }

    match value {
        Value::Struct { fields, .. } => from_values(fields, at),
        Value::Tuple(values) => from_values(values, at),
        Value::List(values) => match values.storage.try_unwrap() {
            Ok(mut storage) => std::mem::replace(&mut storage[values.start + at], Value::unit()),
            Err(storage) => storage[values.start + at].clone(),
        },
        Value::Enum { payload, .. } => from_values(payload, at),
        other => unreachable!("projecting field {at} from {other:?} survived checking"),
    }
}

pub(super) fn drain_payload<T: HeapPayload>(payload: &mut T, work: &mut Vec<Value>) {
    payload.drain_into(work);
}

pub(super) fn reset_payload<T: HeapPayload>(payload: &mut T, value: T) {
    payload.reset(value);
}

pub(super) fn drain_values(mut work: Vec<Value>) {
    drain_values_for(&mut work, 1024);
    if work.is_empty() {
        return;
    }
    if channels_live() {
        // A channel's queue closes where its last handle goes, never on the deferred queue.
        let (mut pending, mut visited) = (Vec::new(), Vec::new());
        let reaches: Vec<bool> = work
            .iter()
            .map(|value| value.reaches_channel_using(&mut pending, &mut visited))
            .collect();
        drop((pending, visited));
        let (mut reaching, mut kept) = (Vec::new(), Vec::new());
        for (value, reaches) in work.into_iter().zip(reaches) {
            if reaches {
                reaching.push(value);
            } else {
                kept.push(value);
            }
        }
        work = kept;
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

pub(crate) fn drain_deferred(budget: usize) {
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
    let mut work = vec![(left, right)];
    while let Some((left, right)) = work.pop() {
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
            (Value::List(left), Value::List(right)) => {
                pair_up(&mut work, left.iter(), right.iter())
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
            (
                Value::Struct {
                    id: left_id,
                    fields: left_fields,
                },
                Value::Struct {
                    id: right_id,
                    fields: right_fields,
                },
            ) => left_id == right_id && pair_up(&mut work, left_fields.iter(), right_fields.iter()),
            (
                Value::Enum {
                    id: left_id,
                    variant: left_variant,
                    payload: left_payload,
                },
                Value::Enum {
                    id: right_id,
                    variant: right_variant,
                    payload: right_payload,
                },
            ) => {
                left_id == right_id
                    && left_variant == right_variant
                    && pair_up(&mut work, left_payload.iter(), right_payload.iter())
            }
            _ => false,
        };
        if !same {
            return false;
        }
    }
    true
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
    let mut work = vec![Step::Pair(left, right)];
    while let Some(step) = work.pop() {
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
                | (Value::Struct { fields: left, .. }, Value::Struct { fields: right, .. }) => {
                    push_sequence(&mut work, left, right);
                    Ordering::Equal
                }
                (Value::List(left), Value::List(right)) => {
                    push_sequence(&mut work, left.as_slice(), right.as_slice());
                    Ordering::Equal
                }
                (Value::Deque(lefts), Value::Deque(rights)) => {
                    work.push(Step::Lengths(lefts.len(), rights.len()));
                    for (left, right) in lefts.iter().zip(rights.iter()).rev() {
                        work.push(Step::Pair(left, right));
                    }
                    Ordering::Equal
                }
                (
                    Value::Enum {
                        id: left_id,
                        variant: left_variant,
                        payload: left_payload,
                    },
                    Value::Enum {
                        id: right_id,
                        variant: right_variant,
                        payload: right_payload,
                    },
                ) => {
                    let by_variant = left_variant.cmp(right_variant);
                    if by_variant == Ordering::Equal {
                        if *left_id == desc && *right_id == desc {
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
    }
    Ordering::Equal
}

fn take_window(storage: Heap<Vec<Value>>, start: usize, len: usize) -> Vec<Value> {
    match storage.try_unwrap() {
        Ok(mut values) => {
            let mut tail = values.split_off(start);
            tail.truncate(len);
            tail
        }
        Err(storage) => {
            super::heap::record_cow_clone(len);
            storage[start..start + len].to_vec()
        }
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

fn drain_values_for(work: &mut Vec<Value>, budget: usize) -> usize {
    let mut drained = 0;
    while let Some(value) = work.pop() {
        match value {
            Value::Int(_)
            | Value::Float(_)
            | Value::Fixed(_)
            | Value::Raw(_)
            | Value::Bool(_)
            | Value::Unit
            | Value::Fn(_)
            | Value::Builtin(_)
            | Value::StructCtor(_)
            | Value::VariantCtor(_, _) => {}
            value => {
                if drained == budget {
                    work.push(value);
                    break;
                }
                drained += 1;
                match value {
                    Value::Str(_) | Value::Bytes(_) | Value::Lease(_) => {}
                    Value::Tuple(values)
                    | Value::Heap(values)
                    | Value::Struct { fields: values, .. }
                    | Value::Enum {
                        payload: values, ..
                    } => values.drain_into(work),
                    Value::List(list) => list.storage.drain_into(work),
                    Value::Map(map) => map.drain_into(work),
                    Value::Set(set) => set.drain_into(work),
                    Value::Deque(values) => values.drain_into(work),
                    Value::Closure(closure) => closure.drain_into(work),
                    Value::Task(task) => task.drain_into(work),
                    Value::Chan(channel) => channel.drain_into(work),
                    Value::Fault(fault) => fault.drain_into(work),
                    Value::Secret(secret) => secret.drain_into(work),
                    Value::Int(_)
                    | Value::Float(_)
                    | Value::Fixed(_)
                    | Value::Raw(_)
                    | Value::Bool(_)
                    | Value::Unit
                    | Value::Fn(_)
                    | Value::Builtin(_)
                    | Value::StructCtor(_)
                    | Value::VariantCtor(_, _) => unreachable!("a scalar left the outer match"),
                }
            }
        }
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
pub(crate) fn channel_opened() {
    LIVE_CHANNELS.set(LIVE_CHANNELS.get() + 1);
}

fn channel_retired() {
    LIVE_CHANNELS.set(LIVE_CHANNELS.get().saturating_sub(1));
}

pub(crate) fn channels_live() -> bool {
    LIVE_CHANNELS.get() > 0
}

const REACH_UNKNOWN: u8 = 0;
const REACH_NO: u8 = 1;
const REACH_YES: u8 = 2;

impl Value {
    /// Whether releasing this value could retire a channel, so its release is observable ([ADR-0209]).
    /// A node caches its answer until `make_mut` hands out its payload.
    pub(crate) fn reaches_channel(&self) -> bool {
        self.reaches_channel_using(&mut Vec::new(), &mut Vec::new())
    }

    /// The same answer, walking with the caller's buffers; a leaf or a cached node allocates nothing.
    pub(crate) fn reaches_channel_using<'value>(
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
                Self::Tuple(values)
                | Self::Heap(values)
                | Self::Struct { fields: values, .. }
                | Self::Enum {
                    payload: values, ..
                } => pending.extend(values.iter()),
                Self::List(list) => pending.extend(list.storage.iter()),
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
                | Self::Builtin(_)
                | Self::StructCtor(_)
                | Self::VariantCtor(..)
                | Self::Task(_)
                | Self::Fault(_)
                | Self::Lease(_)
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
            Self::Tuple(values)
            | Self::Heap(values)
            | Self::Struct { fields: values, .. }
            | Self::Enum {
                payload: values, ..
            } => Some(values.reach()),
            Self::List(list) => Some(list.storage.reach()),
            Self::Map(map) => Some(map.reach()),
            Self::Deque(values) => Some(values.reach()),
            Self::Closure(closure) => Some(closure.reach()),
            _ => None,
        }
    }

    fn set_reach(&self, reach: u8) {
        match self {
            Self::Tuple(values)
            | Self::Heap(values)
            | Self::Struct { fields: values, .. }
            | Self::Enum {
                payload: values, ..
            } => values.set_reach(reach),
            Self::List(list) => list.storage.set_reach(reach),
            Self::Map(map) => map.set_reach(reach),
            Self::Deque(values) => values.set_reach(reach),
            Self::Closure(closure) => closure.set_reach(reach),
            _ => {}
        }
    }
}
