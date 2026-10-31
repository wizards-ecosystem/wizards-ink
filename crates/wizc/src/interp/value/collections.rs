use std::collections::HashMap;

use crate::check::types::StructId;

use super::{Heap, HeapPayload, MapKey, Value, WzList};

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

/// Insertion-ordered map: updating a key keeps its position; removing and
/// reinserting moves it to the end (spec 03, guaranteed on every backend).
///
/// A removed entry leaves a tombstone so that every other entry keeps its
/// position and removal is O(1) ([ADR-0095]). `live` is what `len` reports;
/// `entries.len()` is the physical length, which iteration walks and nothing
/// in Wizzy can observe. Every position below `front` is dead, so the oldest
/// entry is read without walking the dead prefix ([ADR-0097]).
#[derive(Clone, Default, Debug)]
pub struct WzMap {
    pub(super) entries: Vec<Option<(MapKey, Value)>>,
    pub(super) index: HashMap<MapKey, usize>,
    pub(super) live: usize,
    pub(super) front: usize,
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

    fn take_value_at(&mut self, at: usize) -> (MapKey, Value) {
        let (key, value) = self.entries[at].as_mut().expect("a live position");
        (key.clone(), std::mem::replace(value, Value::unit()))
    }
}

impl crate::interp::heap::Elements for WzMap {
    fn elements(&self) -> usize {
        self.len()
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

/// Insertion-ordered hash set. Removing and reinserting an element moves it
/// to the end, the same observable rule as Map.
#[derive(Clone, Default, Debug)]
pub struct WzSet {
    pub(super) entries: Vec<Option<MapKey>>,
    pub(super) index: HashMap<MapKey, usize>,
    pub(super) live: usize,
    pub(super) front: usize,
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
}

impl crate::interp::heap::Elements for WzSet {
    fn elements(&self) -> usize {
        self.len()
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

pub(crate) fn range_slice_bounds(
    range: &Value,
    range_id: StructId,
    len: usize,
) -> Result<(usize, usize), String> {
    slice_request(range, range_id).bounds(len)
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
