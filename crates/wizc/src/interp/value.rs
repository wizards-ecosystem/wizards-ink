use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::{Deref, Range};
#[cfg(not(target_family = "wasm"))]
use std::rc::Rc;

use crate::ast::{Align, BinOp, ClosureId, FloatLit, FmtKind, FormatSpec, ItemId};
use crate::check::types::{BuiltinId, EnumId, FnId, ModuleId, StructId, Ty};
use crate::check::world::World;
use crate::numeric::{
    Exact, FixedInt, FloatKind, FloatOp, IntFault, IntKind, NumOp, RawFloat, overflow_message,
    shift_message,
};

mod bytes;

pub use super::heap::Heap;
pub use super::key::MapKey;
use super::key::{KeyRef, KeyView};
pub use bytes::WzBytes;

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

pub(crate) fn range_slice_bounds(
    range: &Value,
    range_id: StructId,
    len: usize,
) -> Result<(usize, usize), String> {
    slice_request(range, range_id).bounds(len)
}

#[derive(Clone, Copy)]
struct SliceRequest {
    start: i64,
    end: i64,
    inclusive: bool,
}

impl SliceRequest {
    fn requested_bounds(self) -> Option<(usize, usize)> {
        if self.start > self.end {
            return None;
        }
        let end = if self.inclusive {
            self.end.checked_add(1)?
        } else {
            self.end
        };
        usize::try_from(self.start)
            .ok()
            .zip(usize::try_from(end).ok())
            .filter(|(start, end)| start <= end)
    }

    fn bounds(self, len: usize) -> Result<(usize, usize), String> {
        self.requested_bounds()
            .filter(|(_, end)| *end <= len)
            .ok_or_else(|| self.invalid(len))
    }

    fn invalid(self, len: usize) -> String {
        let operator = if self.inclusive { "..=" } else { ".." };
        format!(
            "slice {}{operator}{} is out of bounds (length {len})",
            self.start, self.end
        )
    }
}

fn slice_request(range: &Value, range_id: StructId) -> SliceRequest {
    let Value::Struct { id, fields } = range else {
        unreachable!("slice index type survived checking")
    };
    let [Value::Int(start), Value::Int(end), Value::Bool(inclusive)] = fields.as_slice() else {
        unreachable!("Range fields survived checking")
    };
    debug_assert_eq!(*id, range_id);
    SliceRequest {
        start: *start,
        end: *end,
        inclusive: *inclusive,
    }
}

pub(crate) fn slice_list(
    value: &Value,
    range: &Value,
    range_id: StructId,
) -> Result<Value, String> {
    match value {
        Value::List(items) => {
            let (start, end) = range_slice_bounds(range, range_id, items.len())?;
            Ok(Value::List(items.slice(start, end)))
        }
        Value::Bytes(bytes) => {
            let (start, end) = range_slice_bounds(range, range_id, bytes.len())?;
            Ok(Value::Bytes(bytes.slice(start, end)))
        }
        _ => unreachable!("slice base type survived checking"),
    }
}

pub(crate) fn take_list_slice(
    value: &mut Value,
    range: &Value,
    range_id: StructId,
) -> Result<Value, String> {
    let Value::List(items) = value else {
        unreachable!("list slice base type survived checking")
    };
    let (start, end) = range_slice_bounds(range, range_id, items.len())?;
    let selected = items.as_mut_slice()[start..end]
        .iter_mut()
        .map(|value| std::mem::replace(value, Value::unit()))
        .collect();
    Ok(Value::List(WzList::new(selected)))
}

pub(crate) fn slice_string(text: &str, range: &Value, range_id: StructId) -> Result<Value, String> {
    let request = slice_request(range, range_id);
    let Some((start, end)) = request.requested_bounds() else {
        return Err(request.invalid(text.chars().count()));
    };
    let mut byte_start = None;
    let mut char_count = 0;
    for (position, offset) in text
        .char_indices()
        .map(|(offset, _)| offset)
        .chain(std::iter::once(text.len()))
        .enumerate()
    {
        char_count = position;
        if position == start {
            byte_start = Some(offset);
        }
        if position == end {
            return Ok(Value::str(
                &text[byte_start.expect("the start precedes the end")..offset],
            ));
        }
    }
    Err(request.invalid(char_count))
}

pub(crate) fn byte_slice_string(
    text: &str,
    range: &Value,
    range_id: StructId,
) -> Result<Value, String> {
    let (start, end) = range_slice_bounds(range, range_id, text.len())?;
    if !text.is_char_boundary(start) || !text.is_char_boundary(end) {
        return Err("string byte slice does not fall on character boundaries".to_string());
    }
    Ok(Value::str(&text[start..end]))
}

pub use crate::execution::TaskKey;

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

/// Insertion-ordered map: updating a key keeps its position; removing and
/// reinserting moves it to the end (spec 03, guaranteed on every backend).
///
/// A removed entry leaves a tombstone so that every other entry keeps its
/// position and removal is O(1) ([ADR-0095]). `live` is what `len` reports;
/// `entries.len()` is the physical length, which iteration walks and nothing
/// in Wizzy can observe. Every position below `front` is dead, so the oldest
/// entry is read without walking the dead prefix ([ADR-0097]).
#[derive(Clone, Debug, Default)]
pub struct WzMap {
    entries: Vec<Option<(MapKey, Value)>>,
    index: HashMap<MapKey, usize>,
    live: usize,
    front: usize,
}

impl super::heap::Elements for WzMap {
    fn elements(&self) -> usize {
        self.len()
    }
}

impl WzMap {
    pub fn get(&self, key: &MapKey) -> Option<&Value> {
        let at = *self.index.get(key)?;
        self.entries[at].as_ref().map(|(_, value)| value)
    }

    /// The value in place, which is what taking one out of a place needs:
    /// rewriting a key's value keeps its position, and this cannot move it.
    pub fn get_mut(&mut self, key: &MapKey) -> Option<&mut Value> {
        let at = *self.index.get(key)?;
        self.entries[at].as_mut().map(|(_, value)| value)
    }

    pub fn insert(&mut self, key: MapKey, value: Value) -> Option<Value> {
        match self.index.get(&key) {
            Some(&at) => {
                let entry = self.entries[at].as_mut().expect("an indexed entry is live");
                let previous = std::mem::replace(&mut entry.1, value);
                entry.0 = key;
                Some(previous)
            }
            None => {
                self.index.insert(key.clone(), self.entries.len());
                self.entries.push(Some((key, value)));
                self.live += 1;
                None
            }
        }
    }

    pub fn remove(&mut self, key: &MapKey) -> Option<Value> {
        let at = self.index.remove(key)?;
        let (_, value) = self.entries[at].take()?;
        self.live -= 1;
        if at == self.front {
            while self.entries.get(self.front).is_some_and(Option::is_none) {
                self.front += 1;
            }
        }
        self.compact_if_mostly_dead();
        Some(value)
    }

    /// Amortizes removal by bounding the physical length at about twice the
    /// live count, which also bounds what iteration walks past.
    fn compact_if_mostly_dead(&mut self) {
        // `len > 2 * live` is exactly `dead > live`.
        if self.entries.len() <= self.live.saturating_mul(2) {
            return;
        }
        self.entries.retain(Option::is_some);
        for (at, entry) in self.entries.iter().enumerate() {
            let (key, _) = entry.as_ref().expect("compaction dropped every tombstone");
            *self.index.get_mut(key).expect("a live entry is indexed") = at;
        }
        self.front = 0;
    }

    pub fn len(&self) -> usize {
        self.live
    }

    pub fn is_empty(&self) -> bool {
        self.live == 0
    }

    pub fn contains(&self, key: &MapKey) -> bool {
        self.index.contains_key(key)
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &(MapKey, Value)> {
        self.entries[self.front..].iter().filter_map(Option::as_ref)
    }

    /// How many positions the iteration protocol walks, tombstones included.
    pub(crate) fn physical_len(&self) -> usize {
        self.entries.len()
    }

    /// The first live position at or after `at`, or the physical length when
    /// there is none.
    pub(crate) fn live_at_or_after(&self, at: usize) -> usize {
        let mut at = at.max(self.front);
        while self.entries.get(at).is_some_and(Option::is_none) {
            at += 1;
        }
        at
    }

    pub(crate) fn entry_at(&self, at: usize) -> &(MapKey, Value) {
        self.entries[at].as_ref().expect("a live position")
    }

    fn take_value_at(&mut self, at: usize) -> (MapKey, Value) {
        let (key, value) = self.entries[at].as_mut().expect("a live position");
        (key.clone(), std::mem::replace(value, Value::unit()))
    }
}

pub(crate) fn iter_len(value: &Value) -> usize {
    match value {
        Value::List(items) => items.len(),
        // A map and a set walk physical positions, tombstones included, and
        // `iter_advance` steps past them ([ADR-0095], [ADR-0097]).
        Value::Map(map) => map.physical_len(),
        Value::Set(set) => set.physical_len(),
        Value::Deque(items) => items.len(),
        Value::Bytes(bytes) => bytes.len(),
        other => unreachable!("iterating {other:?} survived checking"),
    }
}

/// The first position at or after `at` that holds an element. Only the two
/// tombstoned containers answer anything but `at`, and the loop calls this
/// only for those.
pub(crate) fn iter_advance(value: &Value, at: usize) -> usize {
    match value {
        Value::Map(map) => map.live_at_or_after(at),
        Value::Set(set) => set.live_at_or_after(at),
        _ => at,
    }
}

pub(crate) fn iter_element(value: &Value, at: usize) -> Value {
    match value {
        Value::List(items) => items[at].clone(),
        Value::Map(map) => {
            let (key, value) = map.entry_at(at);
            Value::Tuple(Heap::new(vec![key.to_value(), value.clone()]))
        }
        Value::Set(set) => set.element_at(at).to_value(),
        Value::Deque(items) => items[at].clone(),
        Value::Bytes(bytes) => Value::byte(bytes.as_slice()[at]),
        other => unreachable!("iterating {other:?} survived checking"),
    }
}

pub(crate) fn take_iter_element(value: &mut Value, at: usize) -> Value {
    match value {
        Value::List(items) => std::mem::replace(&mut items.as_mut_slice()[at], Value::unit()),
        Value::Map(map) => {
            let (key, value) = map.make_mut().take_value_at(at);
            Value::Tuple(Heap::new(vec![key.to_value(), value]))
        }
        Value::Deque(items) => std::mem::replace(&mut items.make_mut()[at], Value::unit()),
        Value::Set(_) | Value::Bytes(_) => iter_element(value, at),
        other => unreachable!("iterating {other:?} survived checking"),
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

/// Insertion-ordered hash set. Removing and reinserting an element moves it
/// to the end, the same observable rule as Map.
#[derive(Clone, Debug, Default)]
pub struct WzSet {
    entries: Vec<Option<MapKey>>,
    index: HashMap<MapKey, usize>,
    live: usize,
    front: usize,
}

impl super::heap::Elements for WzSet {
    fn elements(&self) -> usize {
        self.len()
    }
}

impl WzSet {
    pub fn insert(&mut self, value: MapKey) -> bool {
        if self.index.contains_key(&value) {
            return false;
        }
        self.index.insert(value.clone(), self.entries.len());
        self.entries.push(Some(value));
        self.live += 1;
        true
    }

    pub fn remove(&mut self, value: &MapKey) -> bool {
        let Some(at) = self.index.remove(value) else {
            return false;
        };
        self.entries[at] = None;
        self.live -= 1;
        if at == self.front {
            while self.entries.get(self.front).is_some_and(Option::is_none) {
                self.front += 1;
            }
        }
        self.compact_if_mostly_dead();
        true
    }

    fn compact_if_mostly_dead(&mut self) {
        if self.entries.len() <= self.live.saturating_mul(2) {
            return;
        }
        self.entries.retain(Option::is_some);
        for (at, entry) in self.entries.iter().enumerate() {
            let element = entry.as_ref().expect("compaction dropped every tombstone");
            *self
                .index
                .get_mut(element)
                .expect("a live element is indexed") = at;
        }
        self.front = 0;
    }

    pub fn contains(&self, value: &MapKey) -> bool {
        self.index.contains_key(value)
    }

    pub fn len(&self) -> usize {
        self.live
    }

    pub fn is_empty(&self) -> bool {
        self.live == 0
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &MapKey> {
        self.entries[self.front..].iter().filter_map(Option::as_ref)
    }

    /// How many positions the iteration protocol walks, tombstones included.
    pub(crate) fn physical_len(&self) -> usize {
        self.entries.len()
    }

    /// The first live position at or after `at`, or the physical length when
    /// there is none.
    pub(crate) fn live_at_or_after(&self, at: usize) -> usize {
        let mut at = at.max(self.front);
        while self.entries.get(at).is_some_and(Option::is_none) {
            at += 1;
        }
        at
    }

    pub(crate) fn element_at(&self, at: usize) -> &MapKey {
        self.entries[at].as_ref().expect("a live position")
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

impl HeapPayload for WzMap {
    fn drain_into(&mut self, work: &mut Vec<Value>) {
        work.extend(
            self.entries
                .drain(..)
                .filter_map(|entry| entry.map(|(_, value)| value)),
        );
        self.index.clear();
        self.live = 0;
        self.front = 0;
    }

    fn reset(&mut self, mut value: Self) {
        self.entries.append(&mut value.entries);
        self.index.extend(value.index);
        self.live = value.live;
        self.front = value.front;
    }
}

impl HeapPayload for WzSet {
    fn drain_into(&mut self, _work: &mut Vec<Value>) {
        self.entries.clear();
        self.index.clear();
        self.live = 0;
        self.front = 0;
    }

    fn reset(&mut self, mut value: Self) {
        self.entries.append(&mut value.entries);
        self.index.extend(value.index);
        self.live = value.live;
        self.front = value.front;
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

/// Top-level text form: strings appear raw. Used by interpolation holes.
pub fn render_display(value: &Value, world: &World) -> String {
    match value {
        Value::Str(s) => s.to_string(),
        _ => render_debug(value, world),
    }
}

/// Nested text form: strings appear quoted. Used inside collections.
///
/// Iterative for the reason [values_equal] is: a value nests as deep as the
/// program that built it, and printing one a hundred thousand deep walked the
/// Rust stack off its end.
pub fn render_debug(value: &Value, world: &World) -> String {
    // Everything still to write, innermost last. A composite value expands into
    // its own punctuation and its children, which is what the recursive form's
    // `format!` did: the pieces are just named now instead of nested.
    enum Piece<'v> {
        Value(&'v Value),
        Key(KeyRef<'v>),
        Owned(String),
        Text(&'static str),
    }
    /// `count` items separated by `", "`, pushed so they come back out in the
    /// order they were written: a stack pops backwards.
    fn push_commas<'v>(
        work: &mut Vec<Piece<'v>>,
        count: usize,
        mut push: impl FnMut(&mut Vec<Piece<'v>>, usize),
    ) {
        for index in (0..count).rev() {
            push(work, index);
            if index > 0 {
                work.push(Piece::Text(", "));
            }
        }
    }
    let mut out = String::new();
    let mut work = vec![Piece::Value(value)];
    while let Some(piece) = work.pop() {
        let value = match piece {
            Piece::Text(text) => {
                out.push_str(text);
                continue;
            }
            Piece::Owned(text) => {
                out.push_str(&text);
                continue;
            }
            Piece::Key(key) => {
                match key.view() {
                    KeyView::Int(value) => out.push_str(&value.to_string()),
                    KeyView::Fixed(value) => out.push_str(&value.to_string()),
                    KeyView::Str(value) => out.push_str(&format!("{value:?}")),
                    KeyView::Bytes(value) => out.push_str(&value.to_string()),
                    KeyView::Bool(value) => out.push_str(&value.to_string()),
                    KeyView::Tuple(items) => {
                        work.push(Piece::Text(")"));
                        push_commas(&mut work, items.len(), |work, index| {
                            work.push(Piece::Key(key.child(items[index])))
                        });
                        work.push(Piece::Text("("));
                    }
                    KeyView::List(items) => {
                        work.push(Piece::Text("]"));
                        push_commas(&mut work, items.len(), |work, index| {
                            work.push(Piece::Key(key.child(items[index])))
                        });
                        work.push(Piece::Text("["));
                    }
                    KeyView::Deque(items) => {
                        work.push(Piece::Text("])"));
                        push_commas(&mut work, items.len(), |work, index| {
                            work.push(Piece::Key(key.child(items[index])))
                        });
                        work.push(Piece::Text("Deque(["));
                    }
                    KeyView::Struct(id, fields) => {
                        let info = world.struct_info(StructId(id));
                        work.push(Piece::Text(")"));
                        push_commas(
                            &mut work,
                            fields.len().min(info.fields.len()),
                            |work, index| {
                                work.push(Piece::Key(key.child(fields[index])));
                                work.push(Piece::Owned(format!("{}: ", info.fields[index].0)));
                            },
                        );
                        work.push(Piece::Owned(format!("{}(", info.name)));
                    }
                    KeyView::Enum(id, variant, payload) => {
                        let info = world.enum_info(EnumId(id));
                        let name = &info.variants[variant as usize].0;
                        let labels = info.variant_labels(variant);
                        if payload.is_empty() {
                            out.push_str(name);
                        } else {
                            work.push(Piece::Text(")"));
                            push_commas(&mut work, payload.len(), |work, index| {
                                work.push(Piece::Key(key.child(payload[index])));
                                if let Some(label) = labels.get(index) {
                                    work.push(Piece::Owned(format!("{label}: ")));
                                }
                            });
                            work.push(Piece::Owned(format!("{name}(")));
                        }
                    }
                    KeyView::Map(entries) => {
                        if entries.is_empty() {
                            out.push_str("[:]");
                        } else {
                            work.push(Piece::Text("]"));
                            push_commas(&mut work, entries.len(), |work, index| {
                                let (entry_key, value) = entries[index];
                                work.push(Piece::Key(key.child(value)));
                                work.push(Piece::Text(": "));
                                work.push(Piece::Key(key.child(entry_key)));
                            });
                            work.push(Piece::Text("["));
                        }
                    }
                    KeyView::Set(items) => {
                        work.push(Piece::Text("])"));
                        push_commas(&mut work, items.len(), |work, index| {
                            work.push(Piece::Key(key.child(items[index])))
                        });
                        work.push(Piece::Text("Set(["));
                    }
                }
                continue;
            }
            Piece::Value(value) => value,
        };
        match value {
            Value::Int(n) => out.push_str(&n.to_string()),
            Value::Float(f) => out.push_str(&render_float(*f)),
            Value::Fixed(n) => out.push_str(&n.to_string()),
            Value::Raw(f) => out.push_str(&f.to_string()),
            Value::Bool(b) => out.push_str(&b.to_string()),
            Value::Unit => out.push_str("()"),
            Value::Str(s) => out.push_str(&format!("{:?}", s.as_ref())),
            Value::Bytes(bytes) => out.push_str(&bytes.to_string()),
            Value::Tuple(elems) => {
                work.push(Piece::Text(")"));
                push_commas(&mut work, elems.len(), |work, index| {
                    work.push(Piece::Value(&elems[index]))
                });
                work.push(Piece::Text("("));
            }
            Value::List(elems) => {
                work.push(Piece::Text("]"));
                push_commas(&mut work, elems.len(), |work, index| {
                    work.push(Piece::Value(&elems[index]))
                });
                work.push(Piece::Text("["));
            }
            Value::Map(map) => {
                if map.is_empty() {
                    out.push_str("[:]");
                    continue;
                }
                let entries: Vec<&(MapKey, Value)> = map.iter().collect();
                work.push(Piece::Text("]"));
                push_commas(&mut work, entries.len(), |work, index| {
                    let (key, entry) = entries[index];
                    work.push(Piece::Value(entry));
                    work.push(Piece::Text(": "));
                    work.push(Piece::Key(key.root_ref()));
                });
                work.push(Piece::Text("["));
            }
            Value::Set(set) => {
                work.push(Piece::Text("])"));
                let elements: Vec<&MapKey> = set.iter().collect();
                push_commas(&mut work, elements.len(), |work, index| {
                    work.push(Piece::Key(elements[index].root_ref()))
                });
                work.push(Piece::Text("Set(["));
            }
            // A heap's only observable order is the order things leave it in,
            // so that is the order it renders in ([ADR-0094]).
            Value::Heap(values) => {
                let mut ordered: Vec<&Value> = values.iter().collect();
                ordered.sort_by(|left, right| compare_values(world.desc, left, right));
                work.push(Piece::Text("])"));
                push_commas(&mut work, ordered.len(), |work, index| {
                    work.push(Piece::Value(ordered[index]))
                });
                work.push(Piece::Text("Heap(["));
            }
            Value::Deque(deque) => {
                work.push(Piece::Text("])"));
                push_commas(&mut work, deque.len(), |work, index| {
                    work.push(Piece::Value(&deque[index]))
                });
                work.push(Piece::Text("Deque(["));
            }
            Value::Struct { id, fields } => {
                let info = world.struct_info(*id);
                work.push(Piece::Text(")"));
                push_commas(&mut work, fields.len().min(info.fields.len()), |work, i| {
                    work.push(Piece::Value(&fields[i]));
                    work.push(Piece::Owned(format!("{}: ", info.fields[i].0)));
                });
                work.push(Piece::Owned(format!("{}(", info.name)));
            }
            Value::Enum {
                id,
                variant,
                payload,
            } => {
                let info = world.enum_info(*id);
                let name = &info.variants[*variant as usize].0;
                let labels = info.variant_labels(*variant);
                if payload.is_empty() {
                    out.push_str(name);
                } else {
                    work.push(Piece::Text(")"));
                    push_commas(&mut work, payload.len(), |work, index| {
                        work.push(Piece::Value(&payload[index]));
                        if let Some(label) = labels.get(index) {
                            work.push(Piece::Owned(format!("{label}: ")));
                        }
                    });
                    work.push(Piece::Owned(format!("{name}(")));
                }
            }
            Value::Fn(value) => out.push_str(&format!(
                "fn {}",
                world.fn_info(world.fn_id(value.module, value.site)).name
            )),
            Value::Builtin(id) => out.push_str(&format!("fn {}", world.builtin(*id).name)),
            Value::StructCtor(id) => out.push_str(&world.struct_info(*id).name),
            Value::VariantCtor(id, idx) => {
                out.push_str(&world.enum_info(*id).variants[*idx as usize].0)
            }
            Value::Closure(_) => out.push_str("fn(..)"),
            Value::Task(_) => out.push_str("task"),
            Value::Chan(_) => out.push_str("channel"),
        }
    }
    out
}

/// A `Float`, shown so that it cannot be mistaken for an `Int`.
///
/// `Int` and `Float` never mix implicitly ([spec/03](../../../../docs/spec/03-types.md)),
/// so a language that prints `2.0` as `2` prints two different types the same
/// way, and the reader of the output has no way to tell which they are looking
/// at. A finite `Float` always carries a point or an exponent.
///
/// Rust's `Debug` for `f64` is that shape and its `Display` is not: it keeps
/// the point on an integral value, and switches to an exponent rather than
/// writing the three hundred digits `1e300` used to print.
fn render_float(f: f64) -> String {
    debug_assert!(f.is_finite(), "non-finite Float reached Show");
    format!("{f:?}")
}

fn render_percent(magnitude: f64, precision: Option<u32>) -> String {
    debug_assert!(magnitude.is_finite() && !magnitude.is_sign_negative());
    match precision {
        Some(precision) => render_percent_fixed(magnitude, precision),
        None => render_percent_shortest(magnitude),
    }
}

fn render_percent_fixed(magnitude: f64, precision: u32) -> String {
    let precision = precision as usize;
    // Rounding x at p + 2 places is rounding 100x at p places.
    let source = format!("{magnitude:.*}", precision + 2);
    let (integer, fraction) = source
        .split_once('.')
        .expect("percent source has two fractional digits");
    let mut shifted = format!("{integer}{}", &fraction[..2]);
    let first_digit = shifted
        .bytes()
        .position(|digit| digit != b'0')
        .unwrap_or(shifted.len() - 1);
    shifted.drain(..first_digit);
    if precision > 0 {
        shifted.push('.');
        shifted.push_str(&fraction[2..]);
    }
    shifted
}

fn render_percent_shortest(magnitude: f64) -> String {
    if magnitude == 0.0 {
        return "0.0".to_string();
    }
    let scientific = format!("{magnitude:e}");
    let (mantissa, exponent) = scientific
        .split_once('e')
        .expect("finite scientific Float has an exponent");
    let exponent = exponent
        .parse::<i32>()
        .expect("Float exponent is an integer")
        + 2;
    let digits = mantissa.replace('.', "");

    // The same fixed/scientific boundary `render_float` uses, after scaling.
    if !(-4..16).contains(&exponent) {
        let mut out = String::new();
        out.push(digits.as_bytes()[0] as char);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('e');
        out.push_str(&exponent.to_string());
        return out;
    }

    let point = exponent + 1;
    if point <= 0 {
        return format!("0.{}{digits}", "0".repeat((-point) as usize));
    }
    let point = point as usize;
    if point >= digits.len() {
        return format!("{}{}.0", digits, "0".repeat(point - digits.len()));
    }
    format!("{}.{}", &digits[..point], &digits[point..])
}

/// Applies a `{expr:spec}` format spec: `[align][sign][0][width][,][.prec][type]`.
pub(crate) fn format_value(value: &Value, spec: &FormatSpec, world: &World) -> String {
    let (mut core, suffix, negative, numeric) = match value {
        Value::Int(_) | Value::Fixed(_) => {
            let exact = value.as_integer().expect("an integer").exact();
            let magnitude = exact.magnitude();
            let digits = match spec.kind {
                Some(FmtKind::HexLower) => format!("{magnitude:x}"),
                Some(FmtKind::HexUpper) => format!("{magnitude:X}"),
                Some(FmtKind::Binary) => format!("{magnitude:b}"),
                _ => magnitude.to_string(),
            };
            (digits, "", exact.is_negative(), true)
        }
        Value::Float(f) => {
            let magnitude = f.abs();
            let (body, suffix) = match (spec.kind, spec.precision) {
                (Some(FmtKind::Percent), precision) => (render_percent(magnitude, precision), "%"),
                (Some(FmtKind::Scientific), Some(p)) => {
                    (format!("{magnitude:.*e}", p as usize), "")
                }
                (Some(FmtKind::Scientific), None) => (format!("{magnitude:e}"), ""),
                (_, Some(p)) => (format!("{magnitude:.*}", p as usize), ""),
                (_, None) => (render_float(magnitude), ""),
            };
            // `-0.0 < 0.0` is false, so the sign was dropped under a precision
            // spec and kept without one: `{nz:.1}` printed `0.0` where `{nz}`
            // printed `-0`. The sign bit is what says which it is.
            (body, suffix, f.is_sign_negative(), true)
        }
        other => (render_display(other, world), "", false, false),
    };

    if spec.comma && numeric {
        core = group_thousands(&core);
    }
    core.push_str(suffix);
    let sign = if negative {
        "-"
    } else if spec.plus && numeric {
        "+"
    } else {
        ""
    };

    let width = spec.width.unwrap_or(0) as usize;
    let content_len = sign.chars().count() + core.chars().count();
    if spec.zero && numeric && width > content_len {
        let zeros = "0".repeat(width - content_len);
        return format!("{sign}{zeros}{core}");
    }

    let text = format!("{sign}{core}");
    let len = text.chars().count();
    if width <= len {
        return text;
    }
    let pad = width - len;
    let align = spec
        .align
        .unwrap_or(if numeric { Align::Right } else { Align::Left });
    match align {
        Align::Left => format!("{text}{}", " ".repeat(pad)),
        Align::Right => format!("{}{text}", " ".repeat(pad)),
        Align::Center => {
            let left = pad / 2;
            format!("{}{text}{}", " ".repeat(left), " ".repeat(pad - left))
        }
    }
}

pub(crate) fn repeat_text(text: &str, times: usize) -> Result<String, &'static str> {
    let length = text
        .len()
        .checked_mul(times)
        .ok_or("repeat result is too large")?;
    if length == 0 {
        return Ok(String::new());
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| "repeat result is too large")?;
    bytes.extend_from_slice(text.as_bytes());
    while bytes.len() < length {
        let copied = bytes.len().min(length - bytes.len());
        bytes.extend_from_within(..copied);
    }
    Ok(String::from_utf8(bytes).expect("repeating UTF-8 preserves UTF-8"))
}

/// Inserts `,` every three digits of the integer part.
fn group_thousands(core: &str) -> String {
    if core.contains(['e', 'E']) {
        return core.to_string();
    }
    let (int_part, rest) = match core.find('.') {
        Some(i) => core.split_at(i),
        None => (core, ""),
    };
    let digits: Vec<char> = int_part.chars().collect();
    let mut out = String::new();
    for (i, c) in digits.iter().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(*c);
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(value: Value) -> MapKey {
        MapKey::of(&value).expect("a hashable key")
    }

    fn spec() -> FormatSpec {
        FormatSpec::default()
    }

    /// A `Map` or `Set` used as a key is canonicalized by sorting its entries,
    /// and each comparison walks the subkeys structurally. That is the cost the
    /// spec now names; this pins that it is paid on content and not on
    /// insertion history, which is the property the sort exists for.
    #[test]
    fn a_collection_key_is_canonical_regardless_of_how_it_was_built() {
        let mut forward = WzMap::default();
        forward.insert(key(Value::Int(1)), Value::Int(10));
        forward.insert(key(Value::Int(2)), Value::Int(20));

        let mut backward = WzMap::default();
        backward.insert(key(Value::Int(2)), Value::Int(20));
        backward.insert(key(Value::Int(9)), Value::Int(90));
        backward.remove(&key(Value::Int(9)));
        backward.insert(key(Value::Int(1)), Value::Int(10));

        let left = key(Value::Map(Heap::new(forward)));
        let right = key(Value::Map(Heap::new(backward)));
        assert_eq!(left, right);

        let hash = |value: &MapKey| {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            value.hash(&mut hasher);
            hasher.finish()
        };
        assert_eq!(hash(&left), hash(&right));

        let mut plain = WzSet::default();
        plain.insert(key(Value::Int(1)));
        plain.insert(key(Value::Int(2)));

        let mut churned = WzSet::default();
        churned.insert(key(Value::Int(2)));
        churned.insert(key(Value::Int(7)));
        churned.remove(&key(Value::Int(7)));
        churned.insert(key(Value::Int(1)));

        let left = key(Value::Set(Heap::new(plain)));
        let right = key(Value::Set(Heap::new(churned)));
        assert_eq!(left, right);
        assert_eq!(hash(&left), hash(&right));
    }

    #[test]
    fn one_code_point_strings_need_no_heap_cell() {
        super::super::heap::reset_counters();
        let text = "a\u{e9}\u{301}\u{1f600}";
        let characters: Vec<Value> = text.chars().map(Value::character).collect();

        assert_eq!(
            characters
                .iter()
                .map(|value| match value {
                    Value::Str(text) => {
                        assert!(text.is_inline());
                        text.as_str()
                    }
                    _ => unreachable!("chars produces strings"),
                })
                .collect::<String>(),
            text
        );
        assert_eq!(super::super::heap::counters().allocations, 0);
        drop(characters);
        assert_eq!(super::super::heap::counters().live, 0);

        let empty = Value::str("");
        let flag = Value::str("\u{1f1fa}\u{1f1f8}");
        assert_eq!(super::super::heap::counters().allocations, 2);
        drop((empty, flag));
        assert_eq!(super::super::heap::counters().live, 0);
    }

    #[test]
    fn inline_and_heap_text_have_the_same_value_laws() {
        let inline = WzString::from_char('\u{e9}');
        let heap = WzString::from_heap(Heap::new("\u{e9}".to_string()));
        let hash = |text: &WzString| {
            let mut state = std::collections::hash_map::DefaultHasher::new();
            text.hash(&mut state);
            state.finish()
        };

        assert_eq!(inline, heap);
        assert_eq!(inline.cmp(&heap), Ordering::Equal);
        assert_eq!(hash(&inline), hash(&heap));
    }

    #[test]
    fn string_repetition_checks_size_before_copying() {
        assert_eq!(repeat_text("ab", 3).unwrap(), "ababab");
        assert_eq!(repeat_text("é", 2).unwrap(), "éé");
        assert_eq!(repeat_text("", usize::MAX).unwrap(), "");
        assert_eq!(
            repeat_text("ab", usize::MAX),
            Err("repeat result is too large")
        );
    }

    /// Removal writes a tombstone rather than shifting, so the physical length
    /// runs ahead of the live count until compaction pulls it back
    /// ([ADR-0095]). What matters is that neither the order nor the index
    /// notices: every live key still finds its own value afterwards.
    #[test]
    fn a_map_compacts_once_the_dead_outnumber_the_live() {
        let int = |value: &Value| match value {
            Value::Int(n) => *n,
            other => unreachable!("an Int, not {other:?}"),
        };
        let mut map = WzMap::default();
        for n in 0..64 {
            let _ = map.insert(key(Value::Int(n)), Value::Int(n * 10));
        }
        assert_eq!(map.physical_len(), 64);

        // Level with the threshold: 32 dead against 32 live do not outnumber
        // them, so nothing has moved.
        for n in 0..32 {
            assert_eq!(
                map.remove(&key(Value::Int(n))).as_ref().map(int),
                Some(n * 10)
            );
        }
        assert_eq!(map.len(), 32);
        assert_eq!(map.physical_len(), 64);

        // The next one crosses it and the tombstones go.
        assert_eq!(
            map.remove(&key(Value::Int(32))).as_ref().map(int),
            Some(320)
        );
        assert_eq!(map.len(), 31);
        assert_eq!(map.physical_len(), 31);

        // Order survived, and so did every key's own value.
        let live: Vec<i64> = map.iter().map(|(k, _)| int(&k.to_value())).collect();
        assert_eq!(live, (33..64).collect::<Vec<i64>>());
        for n in 33..64 {
            assert_eq!(map.get(&key(Value::Int(n))).map(int), Some(n * 10));
        }
        assert!(!map.contains(&key(Value::Int(32))));

        // Reinserting a removed key puts it at the end, as the chapter says.
        let _ = map.insert(key(Value::Int(0)), Value::Int(7));
        let last = map.iter().next_back().expect("a live entry");
        assert_eq!(int(&last.1), 7);
        assert_eq!(int(&last.0.to_value()), 0);
    }

    /// The oldest entry is read without walking what removal left behind
    /// ([ADR-0097]). Retiring the front repeatedly is the eviction workload,
    /// and it is the one that grows a dead prefix in front of the answer.
    #[test]
    fn the_oldest_entry_costs_nothing_to_find() {
        let mut map = WzMap::default();
        for n in 0..64 {
            let _ = map.insert(key(Value::Int(n)), Value::Int(n));
        }

        let int = |element: &MapKey| match element.to_value() {
            Value::Int(n) => n,
            other => unreachable!("an Int, not {other:?}"),
        };

        for n in 0..32 {
            let (oldest, _) = map.iter().next().expect("a live entry");
            assert_eq!(int(oldest), n);
            // Every position below the cursor is dead, so the walk from it is
            // one step however long the prefix behind it has grown.
            assert_eq!(map.live_at_or_after(0), n as usize);
            assert_eq!(map.front, n as usize);
            assert!(map.remove(&key(Value::Int(n))).is_some());
        }

        // Thirty-two dead do not outnumber thirty-two live, so the cursor is
        // carrying the whole dead prefix on its own here.
        assert_eq!(map.front, 32);
        assert_eq!(map.physical_len(), 64);

        // The removal that crosses the threshold compacts, and compaction
        // resets the cursor rather than stranding it past the live entries.
        assert!(map.remove(&key(Value::Int(32))).is_some());
        assert_eq!(map.front, 0);
        assert_eq!(map.physical_len(), 31);
        let (oldest, _) = map.iter().next().expect("a live entry");
        assert_eq!(int(oldest), 33);
    }

    /// A set is the map one column narrower, and holds the same two
    /// properties: removal touches no other element's position, and
    /// compaction restores a dense array without disturbing the order
    /// ([ADR-0097]).
    #[test]
    fn a_set_compacts_once_the_dead_outnumber_the_live() {
        let int = |element: &MapKey| match element.to_value() {
            Value::Int(n) => n,
            other => unreachable!("an Int, not {other:?}"),
        };
        let mut set = WzSet::default();
        for n in 0..64 {
            assert!(set.insert(key(Value::Int(n))));
        }
        assert!(!set.insert(key(Value::Int(0))));
        assert_eq!(set.len(), 64);
        assert_eq!(set.physical_len(), 64);

        for n in 0..32 {
            assert!(set.remove(&key(Value::Int(n))));
            assert!(!set.remove(&key(Value::Int(n))));
        }
        assert_eq!(set.len(), 32);
        assert_eq!(set.physical_len(), 64);

        assert!(set.remove(&key(Value::Int(32))));
        assert_eq!(set.len(), 31);
        assert_eq!(set.physical_len(), 31);
        assert_eq!(set.front, 0);

        let live: Vec<i64> = set.iter().map(int).collect();
        assert_eq!(live, (33..64).collect::<Vec<i64>>());
        for n in 33..64 {
            assert!(set.contains(&key(Value::Int(n))));
        }
        assert!(!set.contains(&key(Value::Int(32))));

        // Removing and reinserting moves an element to the end; the physical
        // positions the iteration protocol walks stay in step with it.
        assert!(set.insert(key(Value::Int(0))));
        assert_eq!(int(set.iter().next_back().expect("a live element")), 0);
        let walked: Vec<i64> = (0..set.physical_len())
            .scan(0usize, |at, _| {
                let here = set.live_at_or_after(*at);
                *at = here + 1;
                (here < set.physical_len()).then(|| int(set.element_at(here)))
            })
            .collect();
        assert_eq!(walked, set.iter().map(int).collect::<Vec<i64>>());
    }

    #[test]
    fn ordered_hash_containers_match_a_dense_model_under_mixed_operations() {
        fn next(seed: &mut u64) -> u64 {
            *seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            *seed
        }

        let as_int = |key: &MapKey| match key.to_value() {
            Value::Int(value) => value,
            other => unreachable!("an Int, not {other:?}"),
        };
        let value_int = |value: &Value| match value {
            Value::Int(value) => *value,
            other => unreachable!("an Int, not {other:?}"),
        };
        let mut map = WzMap::default();
        let mut map_model = Vec::<(i64, i64)>::new();
        let mut set = WzSet::default();
        let mut set_model = Vec::<i64>::new();
        let mut seed = 0x5eed_0097_u64;

        for step in 0..20_000_i64 {
            let candidate = (next(&mut seed) % 127) as i64;
            match next(&mut seed) % 6 {
                0 | 1 => {
                    let _ = map.insert(key(Value::Int(candidate)), Value::Int(step));
                    if let Some((_, value)) =
                        map_model.iter_mut().find(|(key, _)| *key == candidate)
                    {
                        *value = step;
                    } else {
                        map_model.push((candidate, step));
                    }
                    let inserted = set.insert(key(Value::Int(candidate)));
                    let model_inserted = !set_model.contains(&candidate);
                    if model_inserted {
                        set_model.push(candidate);
                    }
                    assert_eq!(inserted, model_inserted);
                }
                2 | 3 => {
                    let removed = map.remove(&key(Value::Int(candidate)));
                    let expected = map_model
                        .iter()
                        .position(|(key, _)| *key == candidate)
                        .map(|at| map_model.remove(at).1);
                    assert_eq!(removed.as_ref().map(value_int), expected);
                    let removed = set.remove(&key(Value::Int(candidate)));
                    let expected = set_model
                        .iter()
                        .position(|key| *key == candidate)
                        .map(|at| set_model.remove(at))
                        .is_some();
                    assert_eq!(removed, expected);
                }
                4 => {
                    assert_eq!(
                        map.get(&key(Value::Int(candidate))).map(value_int),
                        map_model
                            .iter()
                            .find(|(key, _)| *key == candidate)
                            .map(|(_, value)| *value)
                    );
                    assert_eq!(
                        set.contains(&key(Value::Int(candidate))),
                        set_model.contains(&candidate)
                    );
                }
                _ => {
                    let cloned = (map.clone(), set.clone());
                    assert_eq!(
                        cloned
                            .0
                            .iter()
                            .map(|(key, _)| as_int(key))
                            .collect::<Vec<_>>(),
                        map_model.iter().map(|(key, _)| *key).collect::<Vec<_>>()
                    );
                    assert_eq!(cloned.1.iter().map(as_int).collect::<Vec<_>>(), set_model);
                }
            }

            let actual_map: Vec<_> = map
                .iter()
                .map(|(key, value)| {
                    let Value::Int(value) = value else {
                        unreachable!("model values are Int")
                    };
                    (as_int(key), *value)
                })
                .collect();
            assert_eq!(actual_map, map_model);
            assert_eq!(set.iter().map(as_int).collect::<Vec<_>>(), set_model);
            assert_eq!(map.live, map.index.len());
            assert_eq!(set.live, set.index.len());
            assert!(map.entries[..map.front].iter().all(Option::is_none));
            assert!(set.entries[..set.front].iter().all(Option::is_none));
            assert!(map.physical_len() <= 2 * map.len());
            assert!(set.physical_len() <= 2 * set.len());
            for (key, at) in &map.index {
                assert_eq!(map.entry_at(*at).0, *key);
            }
            for (element, at) in &set.index {
                assert_eq!(set.element_at(*at), element);
            }
        }
    }

    #[test]
    fn formats() {
        let world = World::new();
        let f = |v: &Value, s: FormatSpec| format_value(v, &s, &world);

        assert_eq!(
            f(
                &Value::Int(3),
                FormatSpec {
                    width: Some(5),
                    ..spec()
                }
            ),
            "    3"
        );
        assert_eq!(
            f(
                &Value::Int(3),
                FormatSpec {
                    zero: true,
                    width: Some(3),
                    ..spec()
                }
            ),
            "003"
        );
        assert_eq!(
            f(
                &Value::Int(-3),
                FormatSpec {
                    zero: true,
                    width: Some(4),
                    ..spec()
                }
            ),
            "-003"
        );
        assert_eq!(
            f(
                &Value::Int(1234567),
                FormatSpec {
                    comma: true,
                    ..spec()
                }
            ),
            "1,234,567"
        );
        assert_eq!(
            f(
                &Value::Float(19.994),
                FormatSpec {
                    precision: Some(2),
                    ..spec()
                }
            ),
            "19.99"
        );
        assert_eq!(
            f(
                &Value::Float(0.253),
                FormatSpec {
                    precision: Some(1),
                    kind: Some(FmtKind::Percent),
                    ..spec()
                }
            ),
            "25.3%"
        );
        assert_eq!(
            f(
                &Value::Int(255),
                FormatSpec {
                    kind: Some(FmtKind::HexLower),
                    ..spec()
                }
            ),
            "ff"
        );
        assert_eq!(
            f(
                &Value::str("wzi"),
                FormatSpec {
                    width: Some(6),
                    ..spec()
                }
            ),
            "wzi   "
        );
        assert_eq!(
            f(
                &Value::str("wzi"),
                FormatSpec {
                    align: Some(Align::Center),
                    width: Some(7),
                    ..spec()
                }
            ),
            "  wzi  "
        );
        assert_eq!(
            f(
                &Value::Int(7),
                FormatSpec {
                    plus: true,
                    ..spec()
                }
            ),
            "+7"
        );
    }

    #[test]
    fn percent_formatting_stays_in_the_finite_domain() {
        let world = World::new();
        let percent = |value, precision| {
            format_value(
                &Value::Float(value),
                &FormatSpec {
                    precision,
                    kind: Some(FmtKind::Percent),
                    ..spec()
                },
                &world,
            )
        };

        assert_eq!(percent(f64::MAX, None), "1.7976931348623157e310%");
        assert_eq!(percent(f64::from_bits(1), None), "5e-322%");
        assert_eq!(percent(-0.0, None), "-0.0%");
        assert_eq!(percent(-0.0, Some(2)), "-0.00%");
        assert_eq!(percent(1e-6, None), "0.0001%");
        assert_eq!(percent(1e-7, None), "1e-5%");
        assert_eq!(percent(1e13, None), "1000000000000000.0%");
        assert_eq!(percent(1e14, None), "1e16%");
        assert_eq!(percent(1.23456, Some(1)), "123.5%");
        assert_eq!(percent(0.125, Some(0)), "12%");
        let max_fixed = percent(f64::MAX, Some(0));
        assert_eq!(max_fixed.len(), 312);
        assert!(max_fixed.ends_with("00%"));

        assert_eq!(
            format_value(
                &Value::Float(f64::MAX),
                &FormatSpec {
                    comma: true,
                    kind: Some(FmtKind::Percent),
                    ..spec()
                },
                &world,
            ),
            "1.7976931348623157e310%"
        );
        assert_eq!(
            format_value(
                &Value::Float(12345.0),
                &FormatSpec {
                    comma: true,
                    precision: Some(0),
                    kind: Some(FmtKind::Percent),
                    ..spec()
                },
                &world,
            ),
            "1,234,500%"
        );
    }

    #[test]
    fn map_insertion_order() {
        let mut m = WzMap::default();
        let a = key(Value::str("a"));
        let b = key(Value::str("b"));
        m.insert(a.clone(), Value::Int(1));
        m.insert(b.clone(), Value::Int(2));
        m.insert(a.clone(), Value::Int(9));
        let keys: Vec<_> = m.iter().map(|(k, _)| k.clone()).collect();
        assert_eq!(keys, vec![a.clone(), b.clone()]);
        m.remove(&a);
        m.insert(a.clone(), Value::Int(3));
        let keys: Vec<_> = m.iter().map(|(k, _)| k.clone()).collect();
        assert_eq!(keys, vec![b, a]);
    }

    #[test]
    fn set_insertion_order_and_equality_are_distinct() {
        let mut left = WzSet::default();
        let one = key(Value::Int(1));
        let two = key(Value::Int(2));
        left.insert(two.clone());
        left.insert(one.clone());
        left.insert(two.clone());
        assert_eq!(
            left.iter().cloned().collect::<Vec<_>>(),
            vec![two.clone(), one.clone()]
        );

        let mut right = WzSet::default();
        right.insert(one);
        right.insert(two);
        assert!(values_equal(
            &Value::Set(Heap::new(left)),
            &Value::Set(Heap::new(right))
        ));
    }

    #[test]
    fn list_windows_share_then_detach_only_the_visible_value() {
        super::super::heap::reset_counters();
        let mut source = WzList::new((0..5).map(Value::Int).collect());
        let mut slice = source.slice(1, 4);
        let nested = slice.slice(1, 2);

        assert!(source.storage.ptr_eq(&slice.storage));
        assert!(slice.storage.ptr_eq(&nested.storage));
        assert_eq!(slice.start, 1);
        assert_eq!(nested.start, 2);

        source.as_mut_slice()[2] = Value::Int(20);
        assert!(!source.storage.ptr_eq(&slice.storage));
        assert!(values_equal(
            &Value::List(slice.clone()),
            &Value::List(WzList::new(vec![
                Value::Int(1),
                Value::Int(2),
                Value::Int(3),
            ])),
        ));

        slice.as_mut_slice()[0] = Value::Int(10);
        assert!(!slice.storage.ptr_eq(&nested.storage));
        assert_eq!(super::super::heap::counters().cow_clones, 2);
        assert_eq!(slice.storage.len(), slice.len());
        assert!(matches!(nested[0], Value::Int(2)));

        drop(source);
        assert!(matches!(slice[0], Value::Int(10)));
        slice.push(Value::Int(4));
        assert!(matches!(slice.pop(), Some(Value::Int(4))));
    }

    #[test]
    fn list_window_laws_ignore_hidden_storage_and_handle_aliasing() {
        let source = WzList::new(vec![
            Value::Int(99),
            Value::Int(1),
            Value::Int(2),
            Value::Int(88),
        ]);
        let window = source.slice(1, 3);
        let plain = WzList::new(vec![Value::Int(1), Value::Int(2)]);
        let window_value = Value::List(window.clone());
        let plain_value = Value::List(plain);
        let world = World::new();

        assert!(values_equal(&window_value, &plain_value));
        assert_eq!(
            compare_values(world.desc, &window_value, &plain_value),
            Ordering::Equal
        );
        assert_eq!(render_debug(&window_value, &world), "[1, 2]");
        let window_key = key(window_value);
        assert_eq!(window_key, key(plain_value.clone()));
        assert!(values_equal(&window_key.to_value(), &plain_value));

        let mut target = WzList::new((0..5).map(Value::Int).collect());
        let replacement = target.slice(1, 4);
        target.replace_range(0..2, replacement);
        assert!(values_equal(
            &Value::List(target),
            &Value::List(WzList::new(vec![
                Value::Int(1),
                Value::Int(2),
                Value::Int(3),
                Value::Int(2),
                Value::Int(3),
                Value::Int(4),
            ])),
        ));
    }

    #[test]
    fn list_windows_follow_the_vec_model_after_their_source_is_gone() {
        fn values(list: &WzList) -> Vec<i64> {
            list.iter()
                .map(|value| match value {
                    Value::Int(value) => *value,
                    _ => unreachable!("the model contains only Ints"),
                })
                .collect()
        }

        let desc = World::new().desc;
        for source_len in 0..=6 {
            for start in 0..=source_len {
                for end in start..=source_len {
                    let source = WzList::new((0..source_len as i64).map(Value::Int).collect());
                    let mut actual = source.slice(start, end);
                    let mut model: Vec<i64> = (start as i64..end as i64).collect();
                    drop(source);

                    if !model.is_empty() {
                        actual.as_mut_slice()[0] = Value::Int(20);
                        model[0] = 20;
                    }
                    assert_eq!(values(&actual), model);

                    actual.push(Value::Int(9));
                    model.push(9);
                    assert_eq!(values(&actual), model);
                    assert_eq!(actual.start, 0);
                    assert_eq!(actual.storage.len(), actual.len());

                    assert!(matches!(actual.pop(), Some(Value::Int(9))));
                    assert_eq!(model.pop(), Some(9));
                    if model.len() > 1 {
                        let last = model.len() - 1;
                        actual.swap(0, last);
                        model.swap(0, last);
                    }
                    actual.sort_by(|left, right| compare_values(desc, left, right));
                    model.sort();
                    assert_eq!(values(&actual), model);

                    if !model.is_empty() {
                        let replacement = actual.slice(0, 1);
                        let replacement_model = model[0..1].to_vec();
                        let at = model.len() / 2;
                        actual.replace_range(at..at, replacement);
                        model.splice(at..at, replacement_model);
                        assert_eq!(values(&actual), model);
                    }
                }
            }
        }
    }

    #[test]
    fn concatenating_unique_lists_reuses_the_left_storage() {
        super::super::heap::reset_counters();
        let joined = WzList::new(vec![Value::Int(1), Value::Int(2)])
            .concat(WzList::new(vec![Value::Int(3), Value::Int(4)]));
        let counters = super::super::heap::counters();

        assert!(values_equal(
            &Value::List(joined),
            &Value::List(WzList::new(vec![
                Value::Int(1),
                Value::Int(2),
                Value::Int(3),
                Value::Int(4),
            ])),
        ));
        assert_eq!(counters.allocations, 2);
        assert_eq!(counters.cow_clones, 0);
    }

    #[test]
    fn every_recursive_heap_payload_drops_iteratively_on_a_small_stack() {
        std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(|| {
                const DEPTH: usize = 120_000;
                super::super::heap::reset_counters();
                let map_key = key(Value::Int(0));
                let mut value = Value::str("reclaimed");
                for depth in 0..DEPTH {
                    value = match depth % 10 {
                        0 => Value::List(WzList::new(vec![value])),
                        1 => Value::Tuple(Heap::new(vec![value])),
                        2 => Value::Struct {
                            id: StructId(0),
                            fields: Heap::new(vec![value]),
                        },
                        3 => Value::Enum {
                            id: EnumId(0),
                            variant: 0,
                            payload: Heap::new(vec![value]),
                        },
                        4 => {
                            let mut map = WzMap::default();
                            let _ = map.insert(map_key.clone(), value);
                            Value::Map(Heap::new(map))
                        }
                        5 => Value::Deque(Heap::new(VecDeque::from([value]))),
                        6 => Value::Closure(Heap::new(ClosureValue {
                            module: ModuleId(0),
                            site: ClosureId::new(crate::ast::ItemId::Main, 0),
                            captures: vec![Capture::Snapshot(value)],
                            copy: false,
                        })),
                        7 => Value::Closure(Heap::new(ClosureValue {
                            module: ModuleId(0),
                            site: ClosureId::new(crate::ast::ItemId::Main, 0),
                            captures: vec![Capture::Cell(Heap::new(RefCell::new(value)))],
                            copy: false,
                        })),
                        8 => Value::Task(Heap::new(RefCell::new(TaskResult::Done(value)))),
                        _ => Value::Chan(Heap::new(RefCell::new(ChanState {
                            id: 0,
                            capacity: 1,
                            queue: VecDeque::from([value]),
                            closed: true,
                            senders: VecDeque::new(),
                            receivers: VecDeque::new(),
                        }))),
                    };
                }

                let shared = value.clone();
                drop(Value::Tuple(Heap::new(vec![value, shared])));
                let counters = super::super::heap::counters();
                assert_eq!(counters.live, 0, "the deep graph was leaked");
                assert_eq!(counters.allocations, counters.logical_frees);
            })
            .expect("a small-stack recursive-value test thread")
            .join()
            .expect("iterative recursive-value destruction finishes");
    }

    #[test]
    fn deep_keys_convert_hash_compare_and_render_on_a_small_stack() {
        std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(|| {
                const DEPTH: usize = 25_000;

                let mut original = Value::Int(7);
                for _ in 0..DEPTH {
                    original = Value::List(WzList::new(vec![original]));
                }

                let key = MapKey::of(&original).expect("deep Lists are hashable");
                let equal = MapKey::of(&original).expect("the same key converts twice");
                assert_eq!(key, equal);
                assert_eq!(key.cmp(&equal), Ordering::Equal);

                let mut map = WzMap::default();
                let _ = map.insert(key.clone(), Value::Bool(true));
                assert!(matches!(map.get(&equal), Some(Value::Bool(true))));

                let mut set = WzSet::default();
                assert!(set.insert(key.clone()));
                assert!(set.contains(&equal));
                assert!(!set.insert(equal.clone()));

                let set_value = Value::Set(Heap::new(set));
                let shown = render_debug(&set_value, &World::new());
                assert!(shown.starts_with("Set([[["), "{shown}");
                assert!(shown.ends_with("]]])"), "{shown}");
                assert_eq!(shown.len(), DEPTH * 2 + "Set([7])".len());

                let recovered = key.to_value();
                assert!(values_equal(&original, &recovered));

                drop(set_value);
                drop(map);
                drop(key);
                drop(equal);
                drop(original);
                drop(recovered);
            })
            .expect("a small-stack key test thread")
            .join()
            .expect("deep key operations finish");
    }

    #[test]
    fn finite_float_order_agrees_with_equality_across_bit_classes() {
        let subnormal = f64::from_bits(1);
        let values = [
            -f64::MAX,
            -1.0,
            -f64::MIN_POSITIVE,
            -subnormal,
            -0.0,
            0.0,
            subnormal,
            f64::MIN_POSITIVE,
            1.0,
            f64::MAX,
        ];
        let desc = World::new().desc;

        for &left in &values {
            assert!(checked_float(left).is_ok());
            for &right in &values {
                let left = Value::Float(left);
                let right = Value::Float(right);
                let order = compare_values(desc, &left, &right);
                assert_eq!(
                    order == Ordering::Equal,
                    values_equal(&left, &right),
                    "{left:?} versus {right:?}"
                );
                assert_eq!(order, compare_values(desc, &right, &left).reverse());
            }
        }
    }

    #[test]
    fn float_render() {
        // A `Float` never prints as an `Int` would. The two never mix
        // implicitly, so a reader of the output has nothing else to go on.
        assert_eq!(render_float(99.0), "99.0");
        assert_eq!(render_float(-0.0), "-0.0");
        assert_eq!(render_float(2.5), "2.5");
        // And an exponent rather than three hundred digits.
        assert_eq!(render_float(1e300), "1e300");
        assert_eq!(render_float(5e-324), "5e-324");
    }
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
