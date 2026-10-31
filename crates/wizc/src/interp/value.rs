use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::VecDeque;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::{Deref, Range};
#[cfg(not(target_family = "wasm"))]
use std::rc::Rc;

use crate::ast::{BinOp, ClosureId, FloatLit, ItemId};
use crate::check::types::{BuiltinId, EnumId, FnId, ModuleId, StructId, Ty};
use crate::check::world::World;
use crate::numeric::{
    Exact, FixedInt, FloatKind, FloatOp, IntFault, IntKind, NumOp, RawFloat, overflow_message,
    shift_message,
};

mod bytes;
mod collections;
mod render;

pub use super::heap::Heap;
pub use super::key::MapKey;
pub use crate::execution::TaskKey;
pub use bytes::WzBytes;
pub use collections::{WzMap, WzSet};
pub(crate) use collections::{
    byte_slice_string, iter_advance, iter_element, iter_len, range_slice_bounds, slice_list,
    slice_string, take_iter_element, take_list_slice,
};
pub(crate) use render::{format_value, repeat_text};
pub use render::{render_debug, render_display};

pub(crate) trait HeapPayload: Sized {
    fn drain_into(&mut self, work: &mut Vec<Value>);

    fn reset(&mut self, value: Self) {
        *self = value;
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
                let mut storage = previous.unwrap_or_else(|| Vec::with_capacity(len));
                storage.extend(values);
                storage
            },
        )
    }
}

#[derive(Clone, Debug)]
pub struct WzList {
    storage: Heap<Vec<Value>>,
    start: usize,
    len: usize,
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

    pub(crate) fn slice(&self, start: usize, end: usize) -> Self {
        debug_assert!(start <= end && end <= self.len);
        Self {
            storage: self.storage.clone(),
            start: self.start + start,
            len: end - start,
        }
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

    pub(crate) fn sort_by(&mut self, compare: impl FnMut(&Value, &Value) -> Ordering) {
        self.as_mut_slice().sort_by(compare);
    }

    pub(crate) fn swap(&mut self, a: usize, b: usize) {
        self.as_mut_slice().swap(a, b);
    }

    pub(crate) fn replace_range(&mut self, range: Range<usize>, replacement: WzList) {
        debug_assert!(range.start <= range.end && range.end <= self.len);
        let replacement = replacement.into_vec();
        self.normalize();
        let values = self.storage.make_mut();
        values.splice(range, replacement);
        self.len = values.len();
    }

    pub(crate) fn concat(mut self, other: WzList) -> WzList {
        let other = other.into_vec();
        self.normalize();
        let values = self.storage.make_mut();
        values.extend(other);
        self.len = values.len();
        self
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

/// Immutable UTF-8 text, with one-code-point strings stored inline.
#[derive(Clone)]
pub struct WzString {
    repr: StringRepr,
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

impl WzString {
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

    pub fn as_str(&self) -> &str {
        match &self.repr {
            StringRepr::Inline(text) => std::str::from_utf8(&text.bytes[..usize::from(text.len)])
                .expect("inline text came from a character"),
            StringRepr::Heap(text) => text.as_str(),
        }
    }

    #[cfg(test)]
    fn is_inline(&self) -> bool {
        matches!(self.repr, StringRepr::Inline(_))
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

impl fmt::Display for WzString {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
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
    Tuple(Heap<Vec<Value>>),
    List(WzList),
    Map(Heap<WzMap>),
    Set(Heap<WzSet>),
    Deque(Heap<VecDeque<Value>>),
    /// A min-heap. The outer name is the language type; the inner is the
    /// reference-counted box every payload sits in.
    Heap(Heap<Vec<Value>>),
    Struct {
        id: StructId,
        fields: Heap<Vec<Value>>,
    },
    Enum {
        id: EnumId,
        variant: u32,
        payload: Heap<Vec<Value>>,
    },
    Fn(FnValue),
    Builtin(BuiltinId),
    StructCtor(StructId),
    VariantCtor(EnumId, u32),
    Closure(Heap<ClosureValue>),
    /// A handle to a green thread. The result outlives the thread, so the
    /// handle owns it: the scheduler's own slot is recycled the moment the
    /// thread retires.
    Task(Heap<RefCell<TaskResult>>),
    /// A channel is the one reference-semantic value in the language: it is
    /// how two green threads share anything at all.
    Chan(Heap<RefCell<ChanState>>),
}

pub(crate) fn checked_float(value: f64) -> Result<f64, ()> {
    value.is_finite().then_some(value).ok_or(())
}

pub(crate) fn float_binary(op: BinOp, a: f64, b: f64) -> Result<f64, &'static str> {
    use BinOp::*;

    if b == 0.0 {
        match op {
            Div => return Err("division by zero"),
            Rem => return Err("modulo by zero"),
            _ => {}
        }
    }
    let (value, symbol) = match op {
        Add => (a + b, "+"),
        Sub => (a - b, "-"),
        Mul => (a * b, "*"),
        Div => (a / b, "/"),
        Rem => (a % b, "%"),
        _ => unreachable!("only Float arithmetic reaches float_binary"),
    };
    checked_float(value).map_err(|()| match symbol {
        "+" => "Float overflow in `+`",
        "-" => "Float overflow in `-`",
        "*" => "Float overflow in `*`",
        "/" => "Float overflow in `/`",
        _ => "Float overflow in `%`",
    })
}

/// An arithmetic or bit operator on a fixed-width integer or raw float, or a
/// bit operator on `Int`: the one implementation the tree walker and the VM
/// share. `Err` is the panic message.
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

#[derive(Clone)]
pub(crate) enum ValueProjection {
    Field(usize),
    Index(usize),
    Key(MapKey),
    Slice(usize, usize),
}

impl Value {
    /// The value of an integer domain; `Int` stays [`Value::Int`].
    pub fn integer(value: FixedInt) -> Value {
        match value.kind() {
            IntKind::I64 => Value::Int(value.as_i64()),
            _ => Value::Fixed(value),
        }
    }

    /// The integer this value is, in its domain.
    pub fn as_integer(&self) -> Option<FixedInt> {
        match self {
            Value::Int(value) => Some(FixedInt::from_i64(*value)),
            Value::Fixed(value) => Some(*value),
            _ => None,
        }
    }

    /// An integer literal in the domain the checker selected for it.
    pub(crate) fn int_literal(value: Exact, ty: Option<&Ty>) -> Value {
        let kind = ty.and_then(Ty::int_kind).unwrap_or(IntKind::I64);
        Value::integer(
            FixedInt::from_exact(kind, value).expect("the checker admits only literals that fit"),
        )
    }

    pub(crate) fn float_literal(value: FloatLit, ty: Option<&Ty>) -> Value {
        match ty {
            Some(Ty::Raw(FloatKind::F32)) => Value::Raw(RawFloat::from_f32(
                value
                    .single
                    .expect("the checker admits only binary32 literals that fit"),
            )),
            Some(Ty::Raw(FloatKind::F64)) => Value::Raw(RawFloat::from_f64(value.double)),
            _ => Value::Float(
                checked_float(value.double).expect("lowering admits only finite Float literals"),
            ),
        }
    }

    /// How a value crossing to another task travels when `holders` of the
    /// references to its root are the crossing's own: it moves when nothing
    /// else shares the root. A value without a counted root is copied.
    pub(crate) fn crossing(&self, holders: usize) -> crate::runtime::observations::Crossing {
        use crate::runtime::observations::Crossing;
        let count = match self {
            Value::Str(text) => match &text.repr {
                StringRepr::Heap(text) => text.strong_count(),
                StringRepr::Inline(_) => return Crossing::Copy,
            },
            Value::Bytes(bytes) => bytes.storage_count(),
            Value::List(list) => list.storage.strong_count(),
            Value::Tuple(values) | Value::Heap(values) => values.strong_count(),
            Value::Struct { fields, .. } => fields.strong_count(),
            Value::Enum { payload, .. } => payload.strong_count(),
            Value::Map(map) => map.strong_count(),
            Value::Set(set) => set.strong_count(),
            Value::Deque(values) => values.strong_count(),
            Value::Closure(closure) => closure.strong_count(),
            Value::Task(task) => task.strong_count(),
            Value::Chan(channel) => channel.strong_count(),
            Value::Int(_)
            | Value::Float(_)
            | Value::Fixed(_)
            | Value::Raw(_)
            | Value::Bool(_)
            | Value::Unit
            | Value::Fn(_)
            | Value::Builtin(_)
            | Value::StructCtor(_)
            | Value::VariantCtor(_, _) => return Crossing::Copy,
        };
        if count <= holders {
            Crossing::Move
        } else {
            Crossing::Copy
        }
    }

    fn selected_ref(&self, path: &[ValueProjection]) -> Option<&Value> {
        let mut value = self;
        for projection in path {
            value = match (projection, value) {
                (
                    ValueProjection::Field(index),
                    Value::Struct { fields, .. }
                    | Value::Tuple(fields)
                    | Value::Enum {
                        payload: fields, ..
                    },
                ) => fields.get(*index)?,
                (
                    ValueProjection::Field(index) | ValueProjection::Index(index),
                    Value::List(items),
                ) => items.get(*index)?,
                (ValueProjection::Key(key), Value::Map(map)) => map.get(key)?,
                _ => return None,
            };
        }
        Some(value)
    }

    fn selected_window(
        &self,
        path: &[ValueProjection],
    ) -> Option<(&Value, Option<(usize, usize)>)> {
        let mut value = self;
        let mut window = None;
        for (at, projection) in path.iter().enumerate() {
            match (projection, &value) {
                (ValueProjection::Slice(start, end), Value::List(items)) => {
                    let (offset, limit) = window.unwrap_or((0, items.len()));
                    if start > end || *end > limit - offset {
                        return None;
                    }
                    window = Some((offset + start, offset + end));
                }
                (ValueProjection::Slice(start, end), Value::Bytes(bytes)) => {
                    let (offset, limit) = window.unwrap_or((0, bytes.len()));
                    if start > end || *end > limit - offset {
                        return None;
                    }
                    window = Some((offset + start, offset + end));
                }
                // A byte is the last step of a path: the window is that byte.
                (ValueProjection::Index(index), Value::Bytes(bytes)) => {
                    let (offset, limit) = window.unwrap_or((0, bytes.len()));
                    if *index >= limit - offset || at + 1 != path.len() {
                        return None;
                    }
                    window = Some((offset + index, offset + index + 1));
                }
                (
                    ValueProjection::Index(index) | ValueProjection::Field(index),
                    Value::List(items),
                ) => {
                    let (offset, limit) = window.unwrap_or((0, items.len()));
                    if *index >= limit - offset {
                        return None;
                    }
                    value = items.get(offset + index)?;
                    window = None;
                }
                _ if window.is_none() => {
                    value = value.selected_ref(std::slice::from_ref(projection))?
                }
                _ => return None,
            }
        }
        Some((value, window))
    }

    pub(crate) fn has_selected(&self, path: &[ValueProjection]) -> bool {
        self.selected_window(path).is_some()
    }

    /// The length of the list or `Bytes` window a path selects.
    pub(crate) fn selected_list_len(&self, path: &[ValueProjection]) -> Option<usize> {
        let (value, window) = self.selected_window(path)?;
        let len = match value {
            Value::List(items) => items.len(),
            Value::Bytes(bytes) => bytes.len(),
            _ => return None,
        };
        Some(window.map_or(len, |(start, end)| end - start))
    }

    pub(crate) fn copy_selected(&self, path: &[ValueProjection]) -> Option<Value> {
        let (value, window) = self.selected_window(path)?;
        match (value, window) {
            (Value::List(items), Some((start, end))) => Some(Value::List(items.slice(start, end))),
            (Value::Bytes(bytes), Some((start, _)))
                if matches!(path.last(), Some(ValueProjection::Index(_))) =>
            {
                Some(Value::byte(bytes.as_slice()[start]))
            }
            (Value::Bytes(bytes), Some((start, end))) => {
                Some(Value::Bytes(bytes.slice(start, end)))
            }
            (value, None) => Some(value.clone()),
            _ => None,
        }
    }

    pub(crate) fn remove_selected_vacancy(&mut self, path: &[ValueProjection]) -> bool {
        let mut value = self;
        let mut window = None;
        for (at, projection) in path.iter().enumerate() {
            match projection {
                ValueProjection::Slice(start, end) => {
                    let Value::List(items) = value else {
                        return false;
                    };
                    let (offset, limit) = window.unwrap_or((0, items.len()));
                    if start > end || *end > limit - offset {
                        return false;
                    }
                    window = Some((offset + start, offset + end));
                }
                ValueProjection::Index(index) => {
                    let Value::List(items) = value else {
                        return false;
                    };
                    let (offset, limit) = window.unwrap_or((0, items.len()));
                    if *index >= limit - offset {
                        return false;
                    }
                    if at + 1 == path.len() {
                        if !matches!(items.as_slice()[offset + index], Value::Unit) {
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
                    let fields = match value {
                        Value::Struct { fields, .. }
                        | Value::Tuple(fields)
                        | Value::Enum {
                            payload: fields, ..
                        } => fields,
                        _ => return false,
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
                    let Value::Map(map) = value else {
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

    fn field_path_ref(&self, fields: &[u32]) -> Option<&Value> {
        let mut value = self;
        for field in fields {
            value = match value {
                Value::Struct { fields, .. } | Value::Tuple(fields) => {
                    fields.get(*field as usize)?
                }
                Value::Enum { payload, .. } => payload.get(*field as usize)?,
                Value::List(items) => items.get(*field as usize)?,
                _ => return None,
            };
        }
        Some(value)
    }

    pub(crate) fn copy_fields(&self, fields: &[u32]) -> Option<Value> {
        self.field_path_ref(fields).cloned()
    }

    pub(crate) fn take_fields(&mut self, path: &[u32]) -> Option<Value> {
        self.field_path_ref(path)?;
        let mut value = self;
        let mut remaining = path;
        while let Some((first, rest)) = remaining.split_first() {
            value = match value {
                Value::Struct { fields, .. }
                | Value::Tuple(fields)
                | Value::Enum {
                    payload: fields, ..
                } => {
                    if !fields.is_unique() {
                        return fields.get(*first as usize)?.copy_fields(rest);
                    }
                    fields.make_mut().get_mut(*first as usize)?
                }
                Value::List(items) => items.as_mut_slice().get_mut(*first as usize)?,
                _ => return None,
            };
            remaining = rest;
        }
        Some(std::mem::replace(value, Value::unit()))
    }

    pub(crate) fn decompose(self, nominal: StructId, arity: usize) -> Result<Value, Value> {
        match self {
            Value::Struct { id, fields } if id == nominal && fields.len() == arity => {
                Ok(Value::Tuple(fields))
            }
            other => Err(other),
        }
    }

    pub fn unit() -> Value {
        Value::Unit
    }

    pub fn str(s: impl AsRef<str>) -> Value {
        Value::Str(WzString::new(s.as_ref()))
    }

    pub(crate) fn character(character: char) -> Value {
        Value::Str(WzString::from_char(character))
    }

    pub(crate) fn interned_str(s: &str) -> Value {
        if let Some(character) = s.chars().next()
            && character.len_utf8() == s.len()
        {
            return Self::character(character);
        }
        Value::Str(WzString::from_heap(Heap::literal(s)))
    }
}

/// A machine's literal load. The slot keeps the first load's rooted handle, so a
/// later load touches neither the root nor a count ([ADR-0146]).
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

/// The resource leaves abandoned by one value, in deterministic cleanup order.
pub(crate) fn cleanup_plan(
    value: Value,
    world: &World,
    moved: &[Vec<u32>],
) -> VecDeque<(FnId, Value)> {
    if moved.iter().any(Vec::is_empty) {
        return VecDeque::new();
    }
    let mut leaves = VecDeque::new();
    let mut work = vec![(value, moved.to_vec())];
    while let Some((value, moved)) = work.pop() {
        match value {
            Value::Tuple(values) => push_children(&mut work, values.iter(), &moved),
            Value::List(values) => push_children(&mut work, values.iter(), &[]),
            Value::Map(map) => {
                for (key, value) in map.iter() {
                    work.push((key.to_value(), Vec::new()));
                    work.push((value.clone(), Vec::new()));
                }
            }
            Value::Deque(values) => push_children(&mut work, values.iter(), &[]),
            Value::Heap(values) => push_children(&mut work, values.iter(), &[]),
            Value::Struct { id, fields } => {
                let info = world.struct_info(id);
                if info.is_resource {
                    leaves.push_back((
                        info.close.expect("checked resource close"),
                        Value::Struct { id, fields },
                    ));
                } else {
                    push_children(&mut work, fields.iter(), &moved);
                }
            }
            Value::Enum { payload, .. } => push_children(&mut work, payload.iter(), &moved),
            Value::Closure(closure) => {
                let captures: Vec<Value> = closure.captures.iter().map(Capture::read).collect();
                push_children(&mut work, captures.iter(), &[]);
            }
            Value::Int(_)
            | Value::Float(_)
            | Value::Fixed(_)
            | Value::Raw(_)
            | Value::Bool(_)
            | Value::Unit
            | Value::Str(_)
            | Value::Bytes(_)
            | Value::Set(_)
            | Value::Fn(_)
            | Value::Builtin(_)
            | Value::StructCtor(_)
            | Value::VariantCtor(_, _)
            | Value::Task(_)
            | Value::Chan(_) => {}
        }
    }
    leaves
}

/// The plan of a `close`'s own argument still whole when that `close` fails:
/// its fields', never the same `close` again.
pub(crate) fn argument_plan(value: Value, world: &World) -> VecDeque<(FnId, Value)> {
    let Value::Struct { fields, .. } = value else {
        unreachable!("a close argument is its resource's constructor")
    };
    cleanup_values(fields.to_vec(), world)
}

pub(crate) fn cleanup_values(values: Vec<Value>, world: &World) -> VecDeque<(FnId, Value)> {
    let mut leaves = VecDeque::new();
    for value in values.into_iter().rev() {
        leaves.extend(cleanup_plan(value, world, &[]));
    }
    leaves
}

fn push_children<'a>(
    work: &mut Vec<(Value, Vec<Vec<u32>>)>,
    values: impl Iterator<Item = &'a Value>,
    moved: &[Vec<u32>],
) {
    for (index, value) in values.enumerate() {
        let index = index as u32;
        if moved.iter().any(|path| path.as_slice() == [index]) {
            continue;
        }
        let below = moved
            .iter()
            .filter(|path| path.first() == Some(&index) && path.len() > 1)
            .map(|path| path[1..].to_vec())
            .collect();
        work.push((value.clone(), below));
    }
}

/// What a `Task<T>` handle holds. `Running` names one logical use of a
/// scheduler slot; once the thread is done the slot is gone and the answer
/// lives here.
#[derive(Debug)]
pub enum TaskResult {
    Running(TaskKey),
    Done(Value),
    Cancelled,
    /// The scope that started the task has exited and closed what no join took.
    Exited,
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
    pub queue: std::collections::VecDeque<Value>,
    pub closed: bool,
    pub senders: std::collections::VecDeque<ChanSender>,
    pub receivers: std::collections::VecDeque<TaskKey>,
}

#[derive(Debug)]
pub struct ClosureValue {
    pub module: ModuleId,
    pub site: ClosureId,
    pub captures: Vec<Capture>,
    /// Whether the frame that created it ran a Copy plan, which its body then runs too.
    pub copy: bool,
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
            Capture::Cell(cell) => std::mem::replace(&mut *cell.borrow_mut(), Value::unit()),
            Capture::Snapshot(value) => std::mem::replace(value, Value::unit()),
        }
    }

    pub fn read(&self) -> Value {
        match self {
            Capture::Cell(cell) => cell.borrow().clone(),
            Capture::Snapshot(value) => value.clone(),
        }
    }
}

/// The total order `Ord` supplies: numeric for `Int` and finite `Float`, byte order
/// for `String`, lexicographic for products, and declaration order for enum
/// variants. `Desc` reverses its payload's order. Maps have no order: the checker
/// rejects them.
pub fn compare_values(desc: EnumId, a: &Value, b: &Value) -> Ordering {
    // Depth-first, left to right, first difference wins, the same order the
    // recursive form had, on an explicit stack so a deep value cannot end the
    // process. `Lengths` is what `compare_all` did after its loop: two
    // sequences that agree elementwise are ordered by how many elements they
    // have, and that comparison happens *after* the elements, so it is pushed
    // first.
    enum Step<'v> {
        Pair(&'v Value, &'v Value),
        Lengths(usize, usize),
    }
    /// Reversed, because a stack pops backwards and the leftmost difference is
    /// the one that decides.
    fn push_sequence<'v>(work: &mut Vec<Step<'v>>, xs: &'v [Value], ys: &'v [Value]) {
        work.push(Step::Lengths(xs.len(), ys.len()));
        for (x, y) in xs.iter().zip(ys).rev() {
            work.push(Step::Pair(x, y));
        }
    }
    let mut work = vec![Step::Pair(a, b)];
    while let Some(step) = work.pop() {
        let ordering = match step {
            Step::Lengths(x, y) => x.cmp(&y),
            Step::Pair(a, b) => match (a, b) {
                (Value::Int(x), Value::Int(y)) => x.cmp(y),
                (Value::Float(x), Value::Float(y)) => x
                    .partial_cmp(y)
                    .expect("non-finite Float reached derived order"),
                (Value::Fixed(x), Value::Fixed(y)) => x.compare(*y),
                (Value::Raw(x), Value::Raw(y)) => x.total_key().compare(y.total_key()),
                (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
                (Value::Unit, Value::Unit) => Ordering::Equal,
                (Value::Str(x), Value::Str(y)) => x.as_ref().cmp(y.as_ref()),
                (Value::Bytes(x), Value::Bytes(y)) => x.cmp(y),
                (Value::Tuple(x), Value::Tuple(y))
                | (Value::Struct { fields: x, .. }, Value::Struct { fields: y, .. }) => {
                    push_sequence(&mut work, x, y);
                    Ordering::Equal
                }
                (Value::List(x), Value::List(y)) => {
                    push_sequence(&mut work, x.as_slice(), y.as_slice());
                    Ordering::Equal
                }
                (Value::Deque(x), Value::Deque(y)) => {
                    work.push(Step::Lengths(x.len(), y.len()));
                    for (x, y) in x.iter().zip(y.iter()).rev() {
                        work.push(Step::Pair(x, y));
                    }
                    Ordering::Equal
                }
                (
                    Value::Enum {
                        id: xid,
                        variant: xv,
                        payload: xp,
                    },
                    Value::Enum {
                        id: yid,
                        variant: yv,
                        payload: yp,
                    },
                ) => {
                    let by_variant = xv.cmp(yv);
                    if by_variant == Ordering::Equal {
                        if *xid == desc && *yid == desc {
                            push_sequence(&mut work, yp, xp);
                        } else {
                            push_sequence(&mut work, xp, yp);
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

pub(crate) fn drain_payload<T: HeapPayload>(payload: &mut T, work: &mut Vec<Value>) {
    payload.drain_into(work);
}

pub(crate) fn reset_payload<T: HeapPayload>(payload: &mut T, value: T) {
    payload.reset(value);
}

fn drain_heap<T: HeapPayload>(heap: Heap<T>, work: &mut Vec<Value>) {
    heap.drain_into(work);
}

pub(crate) fn drain_values(mut work: Vec<Value>) {
    drain_values_for(&mut work, 1024);
    if work.is_empty() {
        return;
    }
    if let Err(mut work) = super::heap::defer_values(work) {
        let drained = drain_values_for(&mut work, usize::MAX);
        super::heap::record_unbudgeted_drained(drained);
    }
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
                    Value::Str(_) | Value::Bytes(_) => {}
                    Value::Tuple(values) => drain_heap(values, work),
                    Value::List(list) => drain_heap(list.storage, work),
                    Value::Map(map) => drain_heap(map, work),
                    Value::Set(set) => drain_heap(set, work),
                    Value::Deque(values) => drain_heap(values, work),
                    Value::Heap(values) => drain_heap(values, work),
                    Value::Struct { fields, .. } => drain_heap(fields, work),
                    Value::Enum { payload, .. } => drain_heap(payload, work),
                    Value::Closure(closure) => drain_heap(closure, work),
                    Value::Task(task) => drain_heap(task, work),
                    Value::Chan(channel) => drain_heap(channel, work),
                    Value::Int(_)
                    | Value::Float(_)
                    | Value::Fixed(_)
                    | Value::Raw(_)
                    | Value::Bool(_)
                    | Value::Unit
                    | Value::Fn(_)
                    | Value::Builtin(_)
                    | Value::StructCtor(_)
                    | Value::VariantCtor(_, _) => unreachable!(),
                }
            }
        }
    }
    drained
}

pub(crate) fn drain_deferred(budget: usize) {
    let Some((mut work, orphaned)) = super::heap::take_deferred_chunk() else {
        return;
    };
    let drained = drain_values_for(&mut work, budget);
    super::heap::record_deferred_drained(drained);
    super::heap::return_deferred_chunk(work, orphaned);
}

impl HeapPayload for Value {
    fn drain_into(&mut self, work: &mut Vec<Value>) {
        work.push(std::mem::replace(self, Value::Unit));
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
        self.extend(value);
    }
}

impl HeapPayload for VecDeque<Value> {
    fn drain_into(&mut self, work: &mut Vec<Value>) {
        work.extend(self.drain(..));
    }

    fn reset(&mut self, value: Self) {
        self.extend(value);
    }
}

impl HeapPayload for ClosureValue {
    fn drain_into(&mut self, work: &mut Vec<Value>) {
        for capture in self.captures.drain(..) {
            match capture {
                Capture::Cell(cell) => drain_heap(cell, work),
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

impl HeapPayload for TaskResult {
    fn drain_into(&mut self, work: &mut Vec<Value>) {
        if let TaskResult::Done(value) = std::mem::replace(self, TaskResult::Cancelled) {
            super::heap::retire_owned(std::iter::once(value), work);
        }
    }
}

impl HeapPayload for ChanState {
    fn drain_into(&mut self, work: &mut Vec<Value>) {
        super::heap::retire_owned(self.queue.drain(..), work);
        // A parked sender's entry is a copy: the sender still owns its value.
        work.extend(self.senders.drain(..).map(|sender| sender.value));
        self.receivers.clear();
    }

    fn reset(&mut self, mut value: Self) {
        self.id = value.id;
        self.capacity = value.capacity;
        self.closed = value.closed;
        self.queue.append(&mut value.queue);
        self.senders.append(&mut value.senders);
        self.receivers.append(&mut value.receivers);
    }
}

impl<T: HeapPayload> HeapPayload for RefCell<T> {
    fn drain_into(&mut self, work: &mut Vec<Value>) {
        self.get_mut().drain_into(work);
    }

    fn reset(&mut self, value: Self) {
        self.get_mut().reset(value.into_inner());
    }
}

/// Structural equality; finite Float uses numeric equality (`-0.0 == 0.0`).
///
/// Iterative, like [compare_values] and [render_debug]. A value nests as deep
/// as the program that built it, and nothing bounds that: a hundred thousand
/// `Cons` cells build fine, and comparing two of them walked the Rust stack off
/// its end: a process abort with no Wizzy panic and no diagnostic. Building a
/// value you cannot then compare or print is not a language.
pub fn values_equal(a: &Value, b: &Value) -> bool {
    let mut work = vec![(a, b)];
    while let Some((a, b)) = work.pop() {
        let same = match (a, b) {
            (Value::Int(x), Value::Int(y)) => x == y,
            (Value::Float(x), Value::Float(y)) => x == y,
            (Value::Fixed(x), Value::Fixed(y)) => x == y,
            (Value::Raw(x), Value::Raw(y)) => x == y,
            (Value::Bool(x), Value::Bool(y)) => x == y,
            (Value::Unit, Value::Unit) => true,
            (Value::Str(x), Value::Str(y)) => x == y,
            (Value::Bytes(x), Value::Bytes(y)) => x == y,
            (Value::Tuple(x), Value::Tuple(y)) => {
                x.len() == y.len() && {
                    work.extend(x.iter().zip(y.iter()));
                    true
                }
            }
            (Value::List(x), Value::List(y)) => {
                x.len() == y.len() && {
                    work.extend(x.iter().zip(y.iter()));
                    true
                }
            }
            (Value::Deque(x), Value::Deque(y)) => {
                x.len() == y.len() && {
                    work.extend(x.iter().zip(y.iter()));
                    true
                }
            }
            // A heap's identity is the multiset it holds, not the array
            // underneath it, exactly as a Set's is not its insertion vector.
            // Canonicalising both sides needs one total order used on both and
            // nothing more: which order it is cannot change whether the two
            // multisets are equal, so `Desc` reversal is deliberately not
            // applied and this needs no `World`.
            (Value::Heap(x), Value::Heap(y)) => {
                const CANONICAL: EnumId = EnumId(u32::MAX);
                x.len() == y.len() && {
                    let mut left: Vec<&Value> = x.iter().collect();
                    let mut right: Vec<&Value> = y.iter().collect();
                    left.sort_by(|a, b| compare_values(CANONICAL, a, b));
                    right.sort_by(|a, b| compare_values(CANONICAL, a, b));
                    work.extend(left.into_iter().zip(right));
                    true
                }
            }
            (Value::Map(x), Value::Map(y)) => {
                x.len() == y.len()
                    && x.iter().all(|(k, v)| match y.get(k) {
                        Some(other) => {
                            work.push((v, other));
                            true
                        }
                        None => false,
                    })
            }
            (Value::Set(x), Value::Set(y)) => {
                x.len() == y.len() && x.iter().all(|element| y.contains(element))
            }
            (Value::Struct { id: xi, fields: xf }, Value::Struct { id: yi, fields: yf }) => {
                xi == yi && xf.len() == yf.len() && {
                    work.extend(xf.iter().zip(yf.iter()));
                    true
                }
            }
            (
                Value::Enum {
                    id: xi,
                    variant: xv,
                    payload: xp,
                },
                Value::Enum {
                    id: yi,
                    variant: yv,
                    payload: yp,
                },
            ) => {
                xi == yi && xv == yv && xp.len() == yp.len() && {
                    work.extend(xp.iter().zip(yp.iter()));
                    true
                }
            }
            _ => false,
        };
        if !same {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod vacancy_tests {
    use super::*;

    #[test]
    fn composed_vacancy_windows_mutate_the_unique_backing_in_place() {
        let list = WzList::new(vec![
            Value::Unit,
            Value::Int(1),
            Value::Unit,
            Value::Int(3),
            Value::Unit,
            Value::Int(5),
        ]);
        let allocation = list.storage.as_ptr();
        let mut root = Value::Tuple(Heap::new(vec![Value::List(list)]));
        let path = [
            ValueProjection::Field(0),
            ValueProjection::Slice(1, 5),
            ValueProjection::Slice(1, 3),
        ];
        assert_eq!(root.selected_list_len(&path), Some(2));
        let mut selected = path.to_vec();
        selected.push(ValueProjection::Index(0));
        assert!(root.remove_selected_vacancy(&selected));
        let Value::Tuple(fields) = &root else {
            unreachable!()
        };
        let Value::List(list) = &fields[0] else {
            unreachable!()
        };
        assert_eq!(allocation, list.storage.as_ptr());
        assert!(matches!(
            list.as_slice(),
            [
                Value::Unit,
                Value::Int(1),
                Value::Int(3),
                Value::Unit,
                Value::Int(5)
            ]
        ));
        assert!(!root.remove_selected_vacancy(&selected));
    }

    #[test]
    fn removing_an_exact_vacancy_preserves_real_units_and_slice_storage() {
        let whole = WzList::new(vec![
            Value::Int(9),
            Value::Unit,
            Value::Unit,
            Value::Int(2),
            Value::Int(8),
        ]);
        let mut selected = whole.slice(1, 4);
        assert!(matches!(selected.remove(1), Value::Unit));
        assert!(matches!(selected.as_slice(), [Value::Unit, Value::Int(2)]));
        assert!(matches!(
            whole.as_slice(),
            [
                Value::Int(9),
                Value::Unit,
                Value::Unit,
                Value::Int(2),
                Value::Int(8)
            ]
        ));

        let mut unique = whole;
        unique.start = 1;
        unique.len = 3;
        let allocation = unique.storage.as_ptr();
        assert!(matches!(unique.remove(1), Value::Unit));
        assert_eq!(allocation, unique.storage.as_ptr());
        assert_eq!(unique.start, 1);
        assert!(matches!(
            unique.storage.as_slice(),
            [Value::Int(9), Value::Unit, Value::Int(2), Value::Int(8)]
        ));
        assert!(matches!(unique.as_slice(), [Value::Unit, Value::Int(2)]));
    }
}

#[cfg(test)]
mod capture_tests {
    use super::*;

    #[test]
    fn capture_moves_empty_the_payload_and_copy_reads_preserve_it() {
        let cell = Heap::new(RefCell::new(Value::Int(7)));
        let mut captures = [
            Capture::Cell(cell.clone()),
            Capture::Snapshot(Value::Int(9)),
        ];
        for (capture, expected) in captures.iter_mut().zip([7, 9]) {
            assert!(matches!(capture.read(), Value::Int(value) if value == expected));
            assert!(matches!(capture.take(), Value::Int(value) if value == expected));
            assert!(matches!(capture.read(), Value::Unit));
        }
        assert!(matches!(*cell.borrow(), Value::Unit));
        *cell.borrow_mut() = Value::Int(11);
        assert!(matches!(captures[0].read(), Value::Int(11)));
    }
}

#[cfg(test)]
mod field_path_tests {
    use super::*;

    fn old_take(value: &mut Value, path: &[u32]) -> Option<Value> {
        let Some((first, rest)) = path.split_first() else {
            return Some(std::mem::replace(value, Value::unit()));
        };
        match value {
            Value::Struct { fields, .. }
            | Value::Tuple(fields)
            | Value::Enum {
                payload: fields, ..
            } => {
                if fields.is_unique() {
                    old_take(fields.make_mut().get_mut(*first as usize)?, rest)
                } else {
                    fields.get(*first as usize)?.copy_fields(rest)
                }
            }
            Value::List(items) => old_take(items.as_mut_slice().get_mut(*first as usize)?, rest),
            _ => None,
        }
    }

    fn nested() -> Value {
        Value::Tuple(Heap::new(vec![
            Value::List(WzList::new(vec![
                Value::Enum {
                    id: crate::check::types::EnumId(7),
                    variant: 0,
                    payload: Heap::new(vec![
                        Value::Struct {
                            id: crate::check::types::StructId(8),
                            fields: Heap::new(vec![Value::Int(23), Value::Int(24)]),
                        },
                        Value::Int(25),
                    ]),
                },
                Value::Int(26),
            ])),
            Value::Int(27),
        ]))
    }

    #[test]
    fn iterative_field_take_preserves_the_recursive_unique_and_shared_results() {
        for path in [vec![], vec![0], vec![0, 0], vec![0, 0, 0], vec![0, 0, 0, 0]] {
            for shared in [false, true] {
                let mut old = nested();
                let mut new = nested();
                let old_alias = shared.then(|| old.clone());
                let new_alias = shared.then(|| new.clone());
                assert_eq!(
                    format!("{:?}", old_take(&mut old, &path)),
                    format!("{:?}", new.take_fields(&path))
                );
                assert_eq!(format!("{old:?}"), format!("{new:?}"));
                assert_eq!(format!("{old_alias:?}"), format!("{new_alias:?}"));
            }
        }
        let mut value = nested();
        let selected = value.copy_fields(&[0, 0, 0, 0]);
        assert!(matches!(selected, Some(Value::Int(23))));
        assert!(matches!(
            value.take_fields(&[0, 0, 0, 0]),
            Some(Value::Int(23))
        ));
        assert!(matches!(
            value.copy_fields(&[0, 0, 0, 0]),
            Some(Value::Unit)
        ));
        assert!(matches!(
            value.copy_fields(&[0, 0, 0, 1]),
            Some(Value::Int(24))
        ));
    }

    #[test]
    fn shared_inner_list_detaches_before_the_shared_aggregate_suffix_is_copied() {
        fn list_in(value: &Value) -> &WzList {
            let Value::Tuple(fields) = value else {
                unreachable!()
            };
            let Value::List(list) = &fields[0] else {
                unreachable!()
            };
            list
        }
        let mut old = nested();
        let mut new = nested();
        let old_alias = list_in(&old).clone();
        let new_alias = list_in(&new).clone();
        let old_allocation = list_in(&old).storage.as_ptr();
        let new_allocation = list_in(&new).storage.as_ptr();
        assert!(!list_in(&new).storage.is_unique());
        let path = [0, 0, 0, 0];
        assert_eq!(
            format!("{:?}", old_take(&mut old, &path)),
            format!("{:?}", new.take_fields(&path))
        );
        assert_eq!(format!("{old:?}"), format!("{new:?}"));
        assert_eq!(format!("{old_alias:?}"), format!("{new_alias:?}"));
        assert_ne!(list_in(&old).storage.as_ptr(), old_allocation);
        assert_ne!(list_in(&new).storage.as_ptr(), new_allocation);
        assert_eq!(old_alias.storage.as_ptr(), old_allocation);
        assert_eq!(new_alias.storage.as_ptr(), new_allocation);
        assert!(matches!(new.copy_fields(&path), Some(Value::Int(23))));
    }

    #[test]
    fn invalid_field_take_does_not_detach_shared_list_or_transfer_a_prefix() {
        for path in [[0, 7].as_slice(), &[0, 0, 0, 9], &[0, 0, 0, 0, 0]] {
            let mut value = nested();
            let Value::Tuple(fields) = &value else {
                unreachable!()
            };
            let Value::List(list) = &fields[0] else {
                unreachable!()
            };
            let list_alias = list.clone();
            let allocation = list.storage.as_ptr();
            let before = format!("{value:?}");
            for _ in 0..2 {
                assert!(value.take_fields(path).is_none());
                assert_eq!(format!("{value:?}"), before);
                let Value::Tuple(fields) = &value else {
                    unreachable!()
                };
                let Value::List(list) = &fields[0] else {
                    unreachable!()
                };
                assert_eq!(list.storage.as_ptr(), allocation);
                assert!(!list.storage.is_unique());
            }
            assert_eq!(list_alias.storage.as_ptr(), allocation);
        }
    }

    #[test]
    fn long_field_paths_transfer_on_a_small_stack_without_recursive_descent() {
        std::thread::Builder::new()
            .stack_size(128 * 1024)
            .spawn(|| {
                let mut value = Value::Int(31);
                for _ in 0..4096 {
                    value = Value::Tuple(Heap::new(vec![value]));
                }
                let path = vec![0; 4096];
                assert!(matches!(value.copy_fields(&path), Some(Value::Int(31))));
                assert!(matches!(value.take_fields(&path), Some(Value::Int(31))));
                loop {
                    let Value::Tuple(mut fields) = value else {
                        break;
                    };
                    value = fields.make_mut().pop().expect("one nested field");
                }
                assert!(matches!(value, Value::Unit));
            })
            .expect("small-stack thread")
            .join()
            .expect("iterative traversal");
    }
}

#[cfg(test)]
mod tests;
