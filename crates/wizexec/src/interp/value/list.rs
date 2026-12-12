use std::borrow::Cow;
use std::cmp::Ordering;
use std::ops::Range;

use wizir::numeric::{FixedInt, FloatKind, IntKind, RawFloat};

use super::{Heap, HeapPayload, Value, buffer_fits};

/// The kinds of element a list stores flat, each at its own width ([ADR-0216]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scalar {
    Int,
    Float,
    Bool,
    Fixed(IntKind),
    Raw(FloatKind),
}

impl Scalar {
    pub fn of(value: &Value) -> Option<Self> {
        Some(match value {
            Value::Int(_) => Self::Int,
            Value::Float(_) => Self::Float,
            Value::Bool(_) => Self::Bool,
            Value::Fixed(value) => Self::Fixed(value.kind()),
            Value::Raw(value) => Self::Raw(value.kind()),
            _ => return None,
        })
    }

    fn bits(value: &Value) -> u128 {
        match value {
            Value::Int(value) => u128::from(*value as u64),
            Value::Float(value) => u128::from(value.to_bits()),
            Value::Bool(value) => u128::from(*value),
            Value::Fixed(value) => value.bits(),
            Value::Raw(value) => u128::from(value.bits()),
            other => unreachable!("{other:?} is not a scalar"),
        }
    }

    fn value(self, bits: u128) -> Value {
        match self {
            Self::Int => Value::Int(bits as u64 as i64),
            Self::Float => Value::Float(f64::from_bits(bits as u64)),
            Self::Bool => Value::Bool(bits != 0),
            Self::Fixed(kind) => Value::Fixed(FixedInt::wrap(kind, bits)),
            Self::Raw(kind) => Value::Raw(RawFloat::from_bits(kind, bits as u64)),
        }
    }

    fn words(self, capacity: usize) -> Words {
        let width = match self {
            Self::Bool => 1,
            Self::Fixed(kind) => kind.bits() / 8,
            Self::Raw(FloatKind::F32) => 4,
            Self::Int | Self::Float | Self::Raw(FloatKind::F64) => 8,
        };
        match width {
            1 => Words::W1(Vec::with_capacity(capacity)),
            2 => Words::W2(Vec::with_capacity(capacity)),
            4 => Words::W4(Vec::with_capacity(capacity)),
            8 => Words::W8(Vec::with_capacity(capacity)),
            _ => Words::W16(Vec::with_capacity(capacity)),
        }
    }
}

/// Flat elements at one width; a scalar's bits are zero above its width.
#[derive(Clone, Debug)]
enum Words {
    W1(Vec<u8>),
    W2(Vec<u16>),
    W4(Vec<u32>),
    W8(Vec<i64>),
    W16(Vec<u128>),
}

macro_rules! each_width {
    ($words:expr, $items:ident => $body:expr) => {
        match $words {
            Words::W1($items) => $body,
            Words::W2($items) => $body,
            Words::W4($items) => $body,
            Words::W8($items) => $body,
            Words::W16($items) => $body,
        }
    };
}

macro_rules! each_width_typed {
    ($words:expr, $items:ident, $ty:ident => $body:expr) => {
        match $words {
            Words::W1($items) => {
                type $ty = u8;
                $body
            }
            Words::W2($items) => {
                type $ty = u16;
                $body
            }
            Words::W4($items) => {
                type $ty = u32;
                $body
            }
            Words::W8($items) => {
                type $ty = i64;
                $body
            }
            Words::W16($items) => {
                type $ty = u128;
                $body
            }
        }
    };
}

impl Words {
    fn len(&self) -> usize {
        each_width!(self, items => items.len())
    }

    fn get(&self, at: usize) -> u128 {
        match self {
            Self::W1(items) => u128::from(items[at]),
            Self::W2(items) => u128::from(items[at]),
            Self::W4(items) => u128::from(items[at]),
            Self::W8(items) => u128::from(items[at] as u64),
            Self::W16(items) => items[at],
        }
    }

    fn set(&mut self, at: usize, bits: u128) {
        each_width_typed!(self, items, T => items[at] = bits as T);
    }

    fn push(&mut self, bits: u128) {
        each_width_typed!(self, items, T => items.push(bits as T));
    }

    fn remove(&mut self, at: usize) -> u128 {
        let bits = self.get(at);
        each_width!(self, items => drop(items.remove(at)));
        bits
    }

    fn pop(&mut self) -> Option<u128> {
        let last = self.len().checked_sub(1)?;
        Some(self.remove(last))
    }

    fn swap(&mut self, a: usize, b: usize) {
        each_width!(self, items => items.swap(a, b));
    }

    fn window(&self, range: Range<usize>) -> Self {
        match self {
            Self::W1(items) => Self::W1(items[range].to_vec()),
            Self::W2(items) => Self::W2(items[range].to_vec()),
            Self::W4(items) => Self::W4(items[range].to_vec()),
            Self::W8(items) => Self::W8(items[range].to_vec()),
            Self::W16(items) => Self::W16(items[range].to_vec()),
        }
    }

    fn truncate_front(&mut self, start: usize, len: usize) {
        each_width!(self, items => {
            items.truncate(start + len);
            items.drain(..start);
        });
    }

    fn splice(&mut self, range: Range<usize>, replacement: Self) {
        match (self, replacement) {
            (Self::W1(items), Self::W1(replacement)) => drop(items.splice(range, replacement)),
            (Self::W2(items), Self::W2(replacement)) => drop(items.splice(range, replacement)),
            (Self::W4(items), Self::W4(replacement)) => drop(items.splice(range, replacement)),
            (Self::W8(items), Self::W8(replacement)) => drop(items.splice(range, replacement)),
            (Self::W16(items), Self::W16(replacement)) => drop(items.splice(range, replacement)),
            _ => unreachable!("one scalar kind has one width"),
        }
    }

    fn clear(&mut self) {
        each_width!(self, items => items.clear());
    }

    fn capacity(&self) -> usize {
        each_width!(self, items => items.capacity())
    }
}

/// A list's storage: general values, or one scalar kind flat at its width.
#[derive(Clone, Debug)]
enum Elements {
    Values(Vec<Value>),
    Flat(Scalar, Words),
}

impl Elements {
    fn len(&self) -> usize {
        match self {
            Self::Values(values) => values.len(),
            Self::Flat(_, words) => words.len(),
        }
    }

    fn get(&self, at: usize) -> Cow<'_, Value> {
        match self {
            Self::Values(values) => Cow::Borrowed(&values[at]),
            Self::Flat(kind, words) => Cow::Owned(kind.value(words.get(at))),
        }
    }

    /// The flat form a value of `kind` may be written into, after giving up a form it does not fit.
    fn fit(&mut self, value: &Value) -> Option<&mut Words> {
        let wanted = Scalar::of(value);
        match self {
            Self::Values(values) if values.is_empty() => {
                if let Some(kind) = wanted {
                    *self = Self::Flat(kind, kind.words(0));
                }
            }
            Self::Flat(kind, words) if Some(*kind) != wanted => {
                if words.len() == 0 {
                    *self = match wanted {
                        Some(kind) => Self::Flat(kind, kind.words(0)),
                        None => Self::Values(Vec::new()),
                    };
                } else {
                    self.generalize();
                }
            }
            Self::Values(_) | Self::Flat(..) => {}
        }
        match self {
            Self::Flat(_, words) => Some(words),
            Self::Values(_) => None,
        }
    }

    fn generalize(&mut self) {
        if let Self::Flat(kind, words) = self {
            let values = (0..words.len())
                .map(|at| kind.value(words.get(at)))
                .collect();
            *self = Self::Values(values);
        }
    }

    fn set(&mut self, at: usize, value: Value) {
        if let Some(words) = self.fit(&value) {
            words.set(at, Scalar::bits(&value));
            return;
        }
        let Self::Values(values) = self else {
            unreachable!("a list that does not fit a value is general")
        };
        values[at] = value;
    }

    fn push(&mut self, value: Value) {
        if let Some(words) = self.fit(&value) {
            words.push(Scalar::bits(&value));
            return;
        }
        let Self::Values(values) = self else {
            unreachable!("a list that does not fit a value is general")
        };
        values.push(value);
    }

    fn remove(&mut self, at: usize) -> Value {
        match self {
            Self::Values(values) => values.remove(at),
            Self::Flat(kind, words) => kind.value(words.remove(at)),
        }
    }

    fn pop(&mut self) -> Option<Value> {
        match self {
            Self::Values(values) => values.pop(),
            Self::Flat(kind, words) => words.pop().map(|bits| kind.value(bits)),
        }
    }

    fn take(&mut self, at: usize) -> Value {
        match self {
            Self::Values(values) => std::mem::replace(&mut values[at], Value::unit()),
            Self::Flat(kind, words) => kind.value(words.get(at)),
        }
    }

    fn window(&self, range: Range<usize>) -> Self {
        match self {
            Self::Values(values) => Self::Values(values[range].to_vec()),
            Self::Flat(kind, words) => Self::Flat(*kind, words.window(range)),
        }
    }

    fn truncate_front(&mut self, start: usize, len: usize) {
        match self {
            Self::Values(values) => {
                values.truncate(start + len);
                values.drain(..start);
            }
            Self::Flat(_, words) => words.truncate_front(start, len),
        }
    }

    fn splice(&mut self, range: Range<usize>, replacement: Self) {
        let replacement = match (&mut *self, replacement) {
            (Self::Flat(kind, words), Self::Flat(other_kind, replacement))
                if *kind == other_kind =>
            {
                words.splice(range, replacement);
                return;
            }
            (_, replacement) => replacement,
        };
        if self.len() == 0 && replacement.len() != 0 && matches!(replacement, Self::Flat(..)) {
            *self = replacement;
            return;
        }
        let replacement = replacement.into_values();
        if self.len() == 0 {
            for value in replacement {
                self.push(value);
            }
            return;
        }
        if let Self::Flat(kind, words) = self {
            if replacement
                .iter()
                .all(|value| Scalar::of(value) == Some(*kind))
            {
                each_width_typed!(words, items, T => {
                    let replacement = replacement.iter().map(|value| Scalar::bits(value) as T);
                    drop(items.splice(range, replacement));
                });
                return;
            }
            self.generalize();
        }
        let Self::Values(values) = self else {
            unreachable!("incompatible list storage uses general values")
        };
        drop(values.splice(range, replacement));
    }

    fn into_values(self) -> Vec<Value> {
        match self {
            Self::Values(values) => values,
            Self::Flat(kind, words) => (0..words.len())
                .map(|at| kind.value(words.get(at)))
                .collect(),
        }
    }
}

impl HeapPayload for Elements {
    fn drain_into(&mut self, work: &mut Vec<Value>) {
        match self {
            Self::Values(values) => work.append(values),
            Self::Flat(_, words) => words.clear(),
        }
    }

    fn reset(&mut self, value: Self) {
        let fits = match (&*self, &value) {
            (Self::Values(old), Self::Values(new)) => buffer_fits(old.capacity(), new.len()),
            (Self::Flat(old_kind, old), Self::Flat(new_kind, new)) => {
                old_kind == new_kind && buffer_fits(old.capacity(), new.len())
            }
            _ => false,
        };
        if !fits {
            *self = value;
            return;
        }
        match (self, value) {
            (Self::Values(old), Self::Values(new)) => old.extend(new),
            (Self::Flat(_, old), Self::Flat(_, new)) => match (old, new) {
                (Words::W1(old), Words::W1(new)) => old.extend(new),
                (Words::W2(old), Words::W2(new)) => old.extend(new),
                (Words::W4(old), Words::W4(new)) => old.extend(new),
                (Words::W8(old), Words::W8(new)) => old.extend(new),
                (Words::W16(old), Words::W16(new)) => old.extend(new),
                _ => unreachable!("one scalar kind has one width"),
            },
            _ => unreachable!("a fitting reset keeps its form"),
        }
    }
}

impl crate::interp::heap::Elements for Elements {
    fn elements(&self) -> usize {
        self.len()
    }
}

/// A list value: a window over counted storage, which slicing shares.
#[derive(Clone, Debug)]
pub struct WzList {
    storage: Heap<Elements>,
    start: usize,
    len: usize,
}

impl WzList {
    pub fn new(values: Vec<Value>) -> Self {
        if let Some(kind) = values.first().and_then(Scalar::of)
            && values[1..]
                .iter()
                .all(|value| Scalar::of(value) == Some(kind))
        {
            let mut words = kind.words(values.len());
            for value in values {
                words.push(Scalar::bits(&value));
            }
            Self::from_elements(Elements::Flat(kind, words))
        } else {
            Self::from_elements(Elements::Values(values))
        }
    }

    pub fn from_values(values: impl Iterator<Item = Value>) -> Self {
        let mut values = values.peekable();
        let Some(kind) = values.peek().and_then(Scalar::of) else {
            return Self::from_elements(Elements::Values(values.collect()));
        };
        let mut elements = Elements::Flat(kind, kind.words(values.size_hint().0));
        for value in values {
            elements.push(value);
        }
        Self::from_elements(elements)
    }

    fn from_elements(elements: Elements) -> Self {
        let len = elements.len();
        Self {
            storage: Heap::new(elements),
            start: 0,
            len,
        }
    }

    /// An empty list that is flat for `Int` from the start.
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn ints(values: Vec<i64>) -> Self {
        Self::from_elements(Elements::Flat(Scalar::Int, Words::W8(values)))
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn get(&self, at: usize) -> Option<Cow<'_, Value>> {
        (at < self.len).then(|| self.storage.get(self.start + at))
    }

    pub fn iter(
        &self,
    ) -> impl DoubleEndedIterator<Item = Cow<'_, Value>> + ExactSizeIterator + Clone + '_ {
        (self.start..self.start + self.len).map(|at| self.storage.get(at))
    }

    /// The elements as values, for a list whose element type is not a scalar.
    pub fn general(&self) -> &[Value] {
        match &*self.storage {
            Elements::Values(values) => &values[self.start..self.start + self.len],
            Elements::Flat(..) if self.len == 0 => &[],
            Elements::Flat(..) => unreachable!("a list of scalars was read as general values"),
        }
    }

    /// Every value the list's storage holds, the window's and beyond it, which the storage's cached
    /// channel answer covers; a flat list holds none.
    pub fn stored(&self) -> &[Value] {
        match &*self.storage {
            Elements::Values(values) => values,
            Elements::Flat(..) => &[],
        }
    }

    pub fn reach(&self) -> u8 {
        self.storage.reach()
    }

    pub fn set_reach(&self, reach: u8) {
        self.storage.set_reach(reach);
    }

    /// The scalar kind the list stores flat, if it does.
    pub fn flat(&self) -> Option<Scalar> {
        match &*self.storage {
            Elements::Flat(kind, _) => Some(*kind),
            Elements::Values(_) => None,
        }
    }

    pub fn to_vec(&self) -> Vec<Value> {
        self.iter().map(Cow::into_owned).collect()
    }

    pub fn is_unique(&self) -> bool {
        self.storage.is_unique()
    }

    /// A mutable element of a general list; `None` for a list of scalars, which is written whole.
    pub fn get_mut(&mut self, at: usize) -> Option<&mut Value> {
        if at >= self.len || self.flat().is_some() {
            return None;
        }
        self.detach_visible_if_shared();
        let start = self.start;
        match self.storage.make_mut() {
            Elements::Values(values) => values.get_mut(start + at),
            Elements::Flat(..) => None,
        }
    }

    pub fn set(&mut self, at: usize, value: Value) {
        assert!(at < self.len);
        self.detach_visible_if_shared();
        let start = self.start;
        self.storage.make_mut().set(start + at, value);
    }

    /// The element at `at`, leaving a hole in a general list and the scalar in a flat one.
    pub fn take(&mut self, at: usize) -> Value {
        assert!(at < self.len);
        if self.flat().is_some() {
            return self.storage.get(self.start + at).into_owned();
        }
        self.detach_visible_if_shared();
        let start = self.start;
        self.storage.make_mut().take(start + at)
    }

    /// A window shares its source's storage unless that storage holds a channel the window
    /// leaves out, which must retire with the last list that shows it ([ADR-0209]).
    #[must_use]
    pub fn slice(&self, start: usize, end: usize) -> Self {
        debug_assert!(start <= end && end <= self.len);
        let mut window = Self {
            storage: self.storage.clone(),
            start: self.start + start,
            len: end - start,
        };
        if window.len < self.storage.len()
            && super::channels_live()
            && Value::List(self.clone()).reaches_channel()
        {
            window.detach_visible_if_shared();
        }
        window
    }

    pub fn push(&mut self, value: Value) {
        self.own_exactly().push(value);
        self.len += 1;
    }

    pub fn pop(&mut self) -> Option<Value> {
        let value = self.own_exactly().pop();
        if value.is_some() {
            self.len -= 1;
        }
        value
    }

    pub fn remove(&mut self, index: usize) -> Value {
        assert!(index < self.len);
        self.detach_visible_if_shared();
        let value = self.storage.make_mut().remove(self.start + index);
        self.len -= 1;
        value
    }

    pub fn sort_by(&mut self, mut compare: impl FnMut(&Value, &Value) -> Ordering) {
        self.detach_visible_if_shared();
        let range = self.start..self.start + self.len;
        match self.storage.make_mut() {
            Elements::Values(values) => values[range].sort_by(compare),
            Elements::Flat(kind, words) => {
                let kind = *kind;
                each_width!(words, items => items[range].sort_by(|left, right| {
                    compare(
                        &kind.value(widen(*left)),
                        &kind.value(widen(*right)),
                    )
                }));
            }
        }
    }

    pub fn swap(&mut self, a: usize, b: usize) {
        assert!(a < self.len && b < self.len);
        self.detach_visible_if_shared();
        let start = self.start;
        match self.storage.make_mut() {
            Elements::Values(values) => values.swap(start + a, start + b),
            Elements::Flat(_, words) => words.swap(start + a, start + b),
        }
    }

    pub fn replace_range(&mut self, range: Range<usize>, replacement: Self) {
        debug_assert!(range.start <= range.end && range.end <= self.len);
        let replacement = replacement.into_elements();
        let elements = self.own_exactly();
        elements.splice(range, replacement);
        self.len = elements.len();
    }

    #[must_use]
    pub fn concat(mut self, other: Self) -> Self {
        self.replace_range(self.len..self.len, other);
        self
    }

    fn detach_visible_if_shared(&mut self) {
        if self.storage.is_unique() {
            return;
        }
        self.storage = Heap::new(self.storage.window(self.start..self.start + self.len));
        crate::interp::heap::record_cow_clone(self.len);
        self.start = 0;
    }

    fn own_exactly(&mut self) -> &mut Elements {
        if self.start == 0 && self.len == self.storage.len() {
            return self.storage.make_mut();
        }
        self.detach_visible_if_shared();
        let elements = self.storage.make_mut();
        if self.start != 0 || self.len != elements.len() {
            elements.truncate_front(self.start, self.len);
            self.start = 0;
        }
        elements
    }

    fn into_elements(self) -> Elements {
        match self.storage.try_unwrap() {
            Ok(mut elements) => {
                if self.start != 0 || self.len != elements.len() {
                    elements.truncate_front(self.start, self.len);
                }
                elements
            }
            Err(storage) => storage.window(self.start..self.start + self.len),
        }
    }

    pub fn into_vec(self) -> Vec<Value> {
        if !self.is_unique() {
            return self.to_vec();
        }
        self.into_elements().into_values()
    }

    pub(super) fn storage_count(&self) -> usize {
        self.storage.strong_count()
    }

    pub(super) fn drain_into(self, work: &mut Vec<Value>) {
        self.storage.drain_into(work);
    }

    /// The flat `Int` elements of a list whose window is its whole storage.
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn int_values(&self) -> Option<&[i64]> {
        match &*self.storage {
            Elements::Flat(Scalar::Int, Words::W8(values))
                if self.start == 0 && self.len == values.len() =>
            {
                Some(values)
            }
            _ => None,
        }
    }

    /// Whether a unique list whose window is its whole storage is flat `Int`s, which an empty
    /// one becomes.
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn adopt_ints(&mut self) -> bool {
        if self.int_values().is_some() {
            return true;
        }
        if self.len != 0 || self.start != 0 || self.storage.len() != 0 || !self.storage.is_unique()
        {
            return false;
        }
        *self.storage.make_mut() = Elements::Flat(Scalar::Int, Words::W8(Vec::new()));
        true
    }

    /// The flat `Int` buffer of a unique list whose window is its whole storage.
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn int_values_mut(&mut self) -> Option<&mut Vec<i64>> {
        if !self.storage.is_unique() {
            return None;
        }
        self.int_values()?;
        match self.storage.make_mut() {
            Elements::Flat(Scalar::Int, Words::W8(values)) => Some(values),
            _ => None,
        }
    }

    /// Publishes a length compiled code wrote into the flat `Int` buffer's spare capacity.
    ///
    /// # Safety
    ///
    /// Every appended slot below `len` has been initialized through `data`.
    #[cfg(not(target_family = "wasm"))]
    pub(super) unsafe fn sync_int_len(&mut self, data: *const i64, len: usize) {
        let values = self
            .int_values_mut()
            .expect("dirty native lists are unique and flat");
        assert_eq!(
            data.addr(),
            values.as_ptr().addr(),
            "a dirty native list view names this list's elements"
        );
        assert!(
            (values.len()..=values.capacity()).contains(&len),
            "native list length stays within its initialized append window"
        );
        if len > values.len() {
            // SAFETY: the caller initializes the append window bounded above.
            unsafe { values.set_len(len) };
        }
        self.len = len;
    }
}

fn widen<T: Into<Wide>>(word: T) -> u128 {
    word.into().0
}

struct Wide(u128);

impl From<u8> for Wide {
    fn from(word: u8) -> Self {
        Self(u128::from(word))
    }
}

impl From<u16> for Wide {
    fn from(word: u16) -> Self {
        Self(u128::from(word))
    }
}

impl From<u32> for Wide {
    fn from(word: u32) -> Self {
        Self(u128::from(word))
    }
}

impl From<i64> for Wide {
    fn from(word: i64) -> Self {
        Self(u128::from(word as u64))
    }
}

impl From<u128> for Wide {
    fn from(word: u128) -> Self {
        Self(word)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interp::heap::{counters, reset_counters, stop_counters};

    #[test]
    fn resizing_a_flat_window_detaches_once_when_shared_and_reuses_unique_storage() {
        let raw = |bits| Value::Raw(RawFloat::from_bits(FloatKind::F32, bits));
        let bits = |list: &WzList| {
            list.iter()
                .map(|value| match value.as_ref() {
                    Value::Raw(raw) => raw.bits(),
                    _ => panic!("expected an F32 element"),
                })
                .collect::<Vec<_>>()
        };
        reset_counters();
        let source = WzList::new(vec![raw(0), raw(0x7fc0_0001), raw(0x8000_0000)]);
        let mut shared = source.slice(1, 2);
        let before = counters();
        shared.push(raw(0x7fc0_0002));
        assert_eq!(counters().allocations - before.allocations, 1);
        assert_eq!(counters().cow_clones - before.cow_clones, 1);
        assert_eq!(bits(&shared), [0x7fc0_0001, 0x7fc0_0002]);
        assert_eq!(bits(&source), [0, 0x7fc0_0001, 0x8000_0000]);

        let mut unique = source.slice(1, 3);
        drop(source);
        let before = counters();
        assert!(matches!(unique.pop(), Some(Value::Raw(value)) if value.bits() == 0x8000_0000));
        assert_eq!(counters().allocations, before.allocations);
        assert_eq!(counters().cow_clones, before.cow_clones);
        assert_eq!(bits(&unique), [0x7fc0_0001]);

        drop((shared, unique));
        let after = counters();
        stop_counters();
        assert_eq!(after.allocations, after.logical_frees);
        assert_eq!(after.releases, after.retains + after.logical_frees);
    }
}
