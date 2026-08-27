use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::ops::{Deref, Range};
use std::rc::Rc;

use crate::ast::{Align, BinOp, ClosureId, FmtKind, FormatSpec, ItemId};
use crate::check::types::{BuiltinId, EnumId, ModuleId, StructId};
use crate::check::world::World;

pub use super::key::MapKey;
use super::key::{KeyRef, KeyView};

pub(crate) trait HeapPayload: Sized {
    fn drain_into(self, work: &mut Vec<Value>);
}

struct HeapNode<T> {
    value: Option<T>,
    drain: fn(T),
}

impl<T> Drop for HeapNode<T> {
    fn drop(&mut self) {
        if let Some(value) = self.value.take() {
            (self.drain)(value);
        }
    }
}

pub struct Heap<T>(Rc<HeapNode<T>>);

impl<T> Clone for Heap<T> {
    fn clone(&self) -> Self {
        Self(Rc::clone(&self.0))
    }
}

impl<T: fmt::Debug> fmt::Debug for Heap<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.deref().fmt(f)
    }
}

impl<T> Deref for Heap<T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        self.0.value.as_ref().expect("live heap payload")
    }
}

impl<T> Heap<T> {
    pub(crate) fn new(value: T) -> Self
    where
        T: HeapPayload,
    {
        Self(Rc::new(HeapNode {
            value: Some(value),
            drain: drain_payload::<T>,
        }))
    }

    pub(crate) fn make_mut(&mut self) -> &mut T
    where
        T: Clone,
    {
        if Rc::strong_count(&self.0) != 1 {
            *self = Self(Rc::new(HeapNode {
                value: Some(T::clone(&**self)),
                drain: self.0.drain,
            }));
        }
        Rc::get_mut(&mut self.0)
            .expect("a heap with one owner is mutable")
            .value
            .as_mut()
            .expect("a unique heap node has its payload")
    }

    fn strong_count(&self) -> usize {
        Rc::strong_count(&self.0)
    }

    fn try_unwrap(self) -> Result<T, Self> {
        match Rc::try_unwrap(self.0) {
            Ok(mut node) => Ok(node.value.take().expect("live heap payload")),
            Err(shared) => Err(Self(shared)),
        }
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

    pub(crate) fn slice(&self, start: usize, end: usize) -> Self {
        debug_assert!(start <= end && end <= self.len);
        Self {
            storage: self.storage.clone(),
            start: self.start + start,
            len: end - start,
        }
    }

    fn detach_visible_if_shared(&mut self) {
        if self.storage.strong_count() == 1 {
            return;
        }
        self.storage = Heap::new(self.as_slice().to_vec());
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
        Err(storage) => storage[start..start + len].to_vec(),
    }
}

#[derive(Clone, Debug)]
pub enum Value {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(Rc<str>),
    Tuple(Heap<Vec<Value>>),
    List(WzList),
    Map(Heap<WzMap>),
    Set(Heap<WzSet>),
    Deque(Heap<VecDeque<Value>>),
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

impl Value {
    pub fn unit() -> Value {
        Value::Tuple(Heap::new(Vec::new()))
    }

    pub fn str(s: impl AsRef<str>) -> Value {
        Value::Str(Rc::from(s.as_ref()))
    }
}

pub(crate) fn range_slice_bounds(
    range: &Value,
    range_id: StructId,
    len: usize,
) -> Result<(usize, usize), String> {
    let Value::Struct { id, fields } = range else {
        unreachable!("slice index type survived checking")
    };
    let [Value::Int(start), Value::Int(end), Value::Bool(inclusive)] = fields.as_slice() else {
        unreachable!("Range fields survived checking")
    };
    debug_assert_eq!(*id, range_id);
    let invalid = || {
        let operator = if *inclusive { "..=" } else { ".." };
        format!("slice {start}{operator}{end} is out of bounds (length {len})")
    };
    if start > end {
        return Err(invalid());
    }
    let exclusive_end = if *inclusive {
        end.checked_add(1).ok_or_else(invalid)?
    } else {
        *end
    };
    let bounds = usize::try_from(*start)
        .ok()
        .zip(usize::try_from(exclusive_end).ok())
        .filter(|(start, end)| start <= end && *end <= len);
    bounds.ok_or_else(invalid)
}

pub(crate) fn slice_list(
    value: &Value,
    range: &Value,
    range_id: StructId,
) -> Result<Value, String> {
    let Value::List(items) = value else {
        unreachable!("list slice base type survived checking")
    };
    let (start, end) = range_slice_bounds(range, range_id, items.len())?;
    Ok(Value::List(items.slice(start, end)))
}

pub(crate) fn slice_string(text: &str, range: &Value, range_id: StructId) -> Result<Value, String> {
    let count = text.chars().count();
    let (start, end) = range_slice_bounds(range, range_id, count)?;
    let mut offsets = text
        .char_indices()
        .map(|(offset, _)| offset)
        .chain(std::iter::once(text.len()));
    let byte_start = offsets.nth(start).expect("range was checked");
    let byte_end = if end == start {
        byte_start
    } else {
        offsets.nth(end - start - 1).expect("range was checked")
    };
    Ok(Value::str(&text[byte_start..byte_end]))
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

/// What a `Task<T>` handle holds. `Running` names the scheduler's slot; once
/// the thread is done the slot is gone and the answer lives here.
#[derive(Debug)]
pub enum TaskResult {
    Running(u32),
    Done(Value),
    Cancelled,
}

#[derive(Debug)]
pub struct ChanState {
    pub capacity: usize,
    pub queue: std::collections::VecDeque<Value>,
    pub closed: bool,
    /// Threads parked in `send` and `receive`, by scheduler slot.
    pub senders: Vec<u32>,
    pub receivers: Vec<u32>,
}

#[derive(Debug)]
pub struct ClosureValue {
    pub module: ModuleId,
    pub site: ClosureId,
    pub captures: Vec<Capture>,
}

#[derive(Clone, Copy, Debug)]
pub struct FnValue {
    pub module: ModuleId,
    pub site: ItemId,
}

#[derive(Clone, Debug)]
pub enum Capture {
    /// Shared with the enclosing frame — non-escaping closures.
    Cell(Heap<RefCell<Value>>),
    /// An immutable copy taken at creation — escaping closures.
    Snapshot(Value),
}

impl Capture {
    pub fn read(&self) -> Value {
        match self {
            Capture::Cell(cell) => cell.borrow().clone(),
            Capture::Snapshot(value) => value.clone(),
        }
    }
}

/// The total order `Ord` supplies: numeric for `Int` and finite `Float`, byte order
/// for `String`, lexicographic for products, and declaration order for enum
/// variants. Maps have no order — the checker rejects them.
pub fn compare_values(a: &Value, b: &Value) -> Ordering {
    // Depth-first, left to right, first difference wins — the same order the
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
                (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
                (Value::Str(x), Value::Str(y)) => x.as_ref().cmp(y.as_ref()),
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
                        variant: xv,
                        payload: xp,
                        ..
                    },
                    Value::Enum {
                        variant: yv,
                        payload: yp,
                        ..
                    },
                ) => {
                    let by_variant = xv.cmp(yv);
                    if by_variant == Ordering::Equal {
                        push_sequence(&mut work, xp, yp);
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
#[derive(Clone, Debug, Default)]
pub struct WzMap {
    entries: Vec<(MapKey, Value)>,
    index: HashMap<MapKey, usize>,
}

impl WzMap {
    pub fn get(&self, key: &MapKey) -> Option<&Value> {
        self.index.get(key).map(|&i| &self.entries[i].1)
    }

    /// The value in place, which is what taking one out of a place needs:
    /// rewriting a key's value keeps its position, and this cannot move it.
    pub fn get_mut(&mut self, key: &MapKey) -> Option<&mut Value> {
        let i = *self.index.get(key)?;
        Some(&mut self.entries[i].1)
    }

    pub fn insert(&mut self, key: MapKey, value: Value) {
        match self.index.get(&key) {
            Some(&i) => self.entries[i].1 = value,
            None => {
                self.index.insert(key.clone(), self.entries.len());
                self.entries.push((key, value));
            }
        }
    }

    pub fn remove(&mut self, key: &MapKey) -> Option<Value> {
        let i = self.index.remove(key)?;
        let (_, value) = self.entries.remove(i);
        for idx in self.index.values_mut() {
            if *idx > i {
                *idx -= 1;
            }
        }
        Some(value)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn contains(&self, key: &MapKey) -> bool {
        self.index.contains_key(key)
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &(MapKey, Value)> {
        self.entries.iter()
    }
}

/// Insertion-ordered hash set. Removing and reinserting an element moves it
/// to the end, the same observable rule as Map.
#[derive(Clone, Debug, Default)]
pub struct WzSet {
    entries: Vec<MapKey>,
    index: HashSet<MapKey>,
}

impl WzSet {
    pub fn insert(&mut self, value: MapKey) -> bool {
        if !self.index.insert(value.clone()) {
            return false;
        }
        self.entries.push(value);
        true
    }

    pub fn remove(&mut self, value: &MapKey) -> bool {
        if !self.index.remove(value) {
            return false;
        }
        let at = self
            .entries
            .iter()
            .position(|entry| entry == value)
            .expect("set index and entries agree");
        self.entries.remove(at);
        true
    }

    pub fn contains(&self, value: &MapKey) -> bool {
        self.index.contains(value)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &MapKey> {
        self.entries.iter()
    }
}

fn drain_payload<T: HeapPayload>(payload: T) {
    let mut work = Vec::new();
    payload.drain_into(&mut work);
    drain_values(work);
}

fn drain_heap<T: HeapPayload>(heap: Heap<T>, work: &mut Vec<Value>) {
    if let Ok(payload) = heap.try_unwrap() {
        payload.drain_into(work);
    }
}

fn drain_values(mut work: Vec<Value>) {
    while let Some(value) = work.pop() {
        match value {
            Value::Int(_)
            | Value::Float(_)
            | Value::Bool(_)
            | Value::Str(_)
            | Value::Fn(_)
            | Value::Builtin(_)
            | Value::StructCtor(_)
            | Value::VariantCtor(_, _) => {}
            Value::Tuple(values) => drain_heap(values, &mut work),
            Value::List(list) => drain_heap(list.storage, &mut work),
            Value::Map(map) => drain_heap(map, &mut work),
            Value::Set(set) => drain_heap(set, &mut work),
            Value::Deque(values) => drain_heap(values, &mut work),
            Value::Struct { fields, .. } => drain_heap(fields, &mut work),
            Value::Enum { payload, .. } => drain_heap(payload, &mut work),
            Value::Closure(closure) => drain_heap(closure, &mut work),
            Value::Task(task) => drain_heap(task, &mut work),
            Value::Chan(channel) => drain_heap(channel, &mut work),
        }
    }
}

impl HeapPayload for Value {
    fn drain_into(self, work: &mut Vec<Value>) {
        work.push(self);
    }
}

impl HeapPayload for Vec<Value> {
    fn drain_into(mut self, work: &mut Vec<Value>) {
        work.append(&mut self);
    }
}

impl HeapPayload for VecDeque<Value> {
    fn drain_into(self, work: &mut Vec<Value>) {
        work.extend(self);
    }
}

impl HeapPayload for WzMap {
    fn drain_into(self, work: &mut Vec<Value>) {
        work.extend(self.entries.into_iter().map(|(_, value)| value));
    }
}

impl HeapPayload for WzSet {
    fn drain_into(self, _work: &mut Vec<Value>) {}
}

impl HeapPayload for ClosureValue {
    fn drain_into(self, work: &mut Vec<Value>) {
        for capture in self.captures {
            match capture {
                Capture::Cell(cell) => drain_heap(cell, work),
                Capture::Snapshot(value) => work.push(value),
            }
        }
    }
}

impl HeapPayload for TaskResult {
    fn drain_into(self, work: &mut Vec<Value>) {
        if let TaskResult::Done(value) = self {
            work.push(value);
        }
    }
}

impl HeapPayload for ChanState {
    fn drain_into(self, work: &mut Vec<Value>) {
        work.extend(self.queue);
    }
}

impl<T: HeapPayload> HeapPayload for RefCell<T> {
    fn drain_into(self, work: &mut Vec<Value>) {
        self.into_inner().drain_into(work);
    }
}

/// Structural equality; finite Float uses numeric equality (`-0.0 == 0.0`).
///
/// Iterative, like [compare_values] and [render_debug]. A value nests as deep
/// as the program that built it, and nothing bounds that: a hundred thousand
/// `Cons` cells build fine, and comparing two of them walked the Rust stack off
/// its end — a process abort with no Wizzy panic and no diagnostic. Building a
/// value you cannot then compare or print is not a language.
pub fn values_equal(a: &Value, b: &Value) -> bool {
    let mut work = vec![(a, b)];
    while let Some((a, b)) = work.pop() {
        let same = match (a, b) {
            (Value::Int(x), Value::Int(y)) => x == y,
            (Value::Float(x), Value::Float(y)) => x == y,
            (Value::Bool(x), Value::Bool(y)) => x == y,
            (Value::Str(x), Value::Str(y)) => x == y,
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
    // `format!` did — the pieces are just named now instead of nested.
    enum Piece<'v> {
        Value(&'v Value),
        Key(KeyRef<'v>),
        Owned(String),
        Text(&'static str),
    }
    /// `count` items separated by `", "`, pushed so they come back out in the
    /// order they were written — a stack pops backwards.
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
                    KeyView::Str(value) => out.push_str(&format!("{value:?}")),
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
                        let name = &world.enum_info(EnumId(id)).variants[variant as usize].0;
                        if payload.is_empty() {
                            out.push_str(name);
                        } else {
                            work.push(Piece::Text(")"));
                            push_commas(&mut work, payload.len(), |work, index| {
                                work.push(Piece::Key(key.child(payload[index])))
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
            Value::Bool(b) => out.push_str(&b.to_string()),
            Value::Str(s) => out.push_str(&format!("{:?}", s.as_ref())),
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
                let name = &world.enum_info(*id).variants[*variant as usize].0;
                if payload.is_empty() {
                    out.push_str(name);
                } else {
                    work.push(Piece::Text(")"));
                    push_commas(&mut work, payload.len(), |work, index| {
                        work.push(Piece::Value(&payload[index]))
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
/// way — and the reader of the output has no way to tell which they are looking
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

/// Applies a `{expr:spec}` format spec — `[align][sign][0][width][,][.prec][type]`.
pub fn format_value(value: &Value, spec: &FormatSpec, world: &World) -> String {
    let (mut core, suffix, negative, numeric) = match value {
        Value::Int(n) => {
            let magnitude = n.unsigned_abs();
            let digits = match spec.kind {
                Some(FmtKind::HexLower) => format!("{magnitude:x}"),
                Some(FmtKind::HexUpper) => format!("{magnitude:X}"),
                Some(FmtKind::Binary) => format!("{magnitude:b}"),
                _ => magnitude.to_string(),
            };
            (digits, "", *n < 0, true)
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
        let mut source = WzList::new((0..5).map(Value::Int).collect());
        let mut slice = source.slice(1, 4);
        let nested = slice.slice(1, 2);

        assert!(Rc::ptr_eq(&source.storage.0, &slice.storage.0));
        assert!(Rc::ptr_eq(&slice.storage.0, &nested.storage.0));
        assert_eq!(slice.start, 1);
        assert_eq!(nested.start, 2);

        source.as_mut_slice()[2] = Value::Int(20);
        assert!(!Rc::ptr_eq(&source.storage.0, &slice.storage.0));
        assert!(values_equal(
            &Value::List(slice.clone()),
            &Value::List(WzList::new(vec![
                Value::Int(1),
                Value::Int(2),
                Value::Int(3),
            ])),
        ));

        slice.as_mut_slice()[0] = Value::Int(10);
        assert!(!Rc::ptr_eq(&slice.storage.0, &nested.storage.0));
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

        assert!(values_equal(&window_value, &plain_value));
        assert_eq!(compare_values(&window_value, &plain_value), Ordering::Equal);
        assert_eq!(render_debug(&window_value, &World::new()), "[1, 2]");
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
                    actual.sort_by(compare_values);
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
    fn every_recursive_heap_payload_drops_iteratively_on_a_small_stack() {
        std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(|| {
                const DEPTH: usize = 120_000;
                let map_key = key(Value::Int(0));
                let leaf: Rc<str> = Rc::from("reclaimed");
                let reclaimed = Rc::downgrade(&leaf);
                let mut value = Value::Str(leaf);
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
                            map.insert(map_key.clone(), value);
                            Value::Map(Heap::new(map))
                        }
                        5 => Value::Deque(Heap::new(VecDeque::from([value]))),
                        6 => Value::Closure(Heap::new(ClosureValue {
                            module: ModuleId(0),
                            site: ClosureId::new(crate::ast::ItemId::Main, 0),
                            captures: vec![Capture::Snapshot(value)],
                        })),
                        7 => Value::Closure(Heap::new(ClosureValue {
                            module: ModuleId(0),
                            site: ClosureId::new(crate::ast::ItemId::Main, 0),
                            captures: vec![Capture::Cell(Heap::new(RefCell::new(value)))],
                        })),
                        8 => Value::Task(Heap::new(RefCell::new(TaskResult::Done(value)))),
                        _ => Value::Chan(Heap::new(RefCell::new(ChanState {
                            capacity: 1,
                            queue: VecDeque::from([value]),
                            closed: true,
                            senders: Vec::new(),
                            receivers: Vec::new(),
                        }))),
                    };
                }

                let shared = value.clone();
                drop(Value::Tuple(Heap::new(vec![value, shared])));
                assert!(
                    reclaimed.upgrade().is_none(),
                    "the deep graph was leaked instead of reclaimed"
                );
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
                map.insert(key.clone(), Value::Bool(true));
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

        for &left in &values {
            assert!(checked_float(left).is_ok());
            for &right in &values {
                let left = Value::Float(left);
                let right = Value::Float(right);
                let order = compare_values(&left, &right);
                assert_eq!(
                    order == Ordering::Equal,
                    values_equal(&left, &right),
                    "{left:?} versus {right:?}"
                );
                assert_eq!(order, compare_values(&right, &left).reverse());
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
