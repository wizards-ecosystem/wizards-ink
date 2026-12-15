#[cfg(not(target_family = "wasm"))]
use std::cell::OnceCell;
use std::collections::HashMap;

use crate::interp::heap::Elements;
use wizir::ids::StructId;

#[cfg(not(target_family = "wasm"))]
use super::super::key::KeyView;
#[cfg(not(target_family = "wasm"))]
use super::int_map::IntMap;
use super::{HeapPayload, MapKey, Value, buffer_fits};

#[derive(Clone, Copy, Debug)]
pub struct SliceRequest {
    start: i64,
    end: i64,
    inclusive: bool,
}

impl SliceRequest {
    pub(crate) fn new(start: i64, end: i64, inclusive: bool) -> Self {
        Self {
            start,
            end,
            inclusive,
        }
    }

    pub(crate) fn text(self, text: &str, bytes: bool) -> Result<&str, String> {
        if bytes {
            let (start, end) = self.bounds(text.len())?;
            return text
                .get(start..end)
                .ok_or_else(|| format!("byte_slice {} splits a character", self.shown()));
        }
        let Some((start, end)) = self.requested_bounds() else {
            return Err(self.invalid(text.chars().count()));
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
                return Ok(&text[byte_start.expect("the start precedes the end")..offset]);
            }
        }
        Err(self.invalid(char_count))
    }

    pub fn from_value(range: &Value, range_id: StructId) -> Option<Self> {
        let Value::Struct(fields) = range else {
            return None;
        };
        let [Value::Int(start), Value::Int(end), Value::Bool(inclusive)] = &fields[..] else {
            return None;
        };
        (fields.id() == range_id.0).then_some(Self::new(*start, *end, *inclusive))
    }

    pub(crate) fn sequence(self, value: &Value) -> Result<Value, String> {
        match value {
            Value::List(items) => {
                let (start, end) = self.bounds(items.len())?;
                Ok(Value::List(items.slice(start, end)))
            }
            Value::Bytes(bytes) => {
                let (start, end) = self.bounds(bytes.len())?;
                Ok(Value::Bytes(bytes.slice(start, end)))
            }
            _ => unreachable!("slice base type survived checking"),
        }
    }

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

    pub(crate) fn bounds(self, len: usize) -> Result<(usize, usize), String> {
        self.requested_bounds()
            .filter(|(_, end)| *end <= len)
            .ok_or_else(|| self.invalid(len))
    }

    fn invalid(self, len: usize) -> String {
        format!("slice {} is out of bounds (length {len})", self.shown())
    }

    fn shown(self) -> String {
        let operator = if self.inclusive { "..=" } else { ".." };
        format!("{}{operator}{}", self.start, self.end)
    }
}

/// Insertion-ordered map: updating a key keeps its position; removing and reinserting moves it to
/// the end (spec 03). A removed entry leaves a tombstone, so removal is O(1) ([ADR-0095]); every
/// position below `front` is dead, so the oldest entry is read without walking them ([ADR-0097]).
#[derive(Default, Debug)]
pub struct WzMap(MapStorage);

#[derive(Debug)]
enum MapStorage {
    Ordered(OrderedMap),
    #[cfg(not(target_family = "wasm"))]
    Packed(IntMap, OnceCell<Box<OrderedMap>>),
}

impl Default for MapStorage {
    fn default() -> Self {
        Self::Ordered(OrderedMap::default())
    }
}

impl Clone for WzMap {
    fn clone(&self) -> Self {
        match &self.0 {
            MapStorage::Ordered(map) => Self(MapStorage::Ordered(map.clone())),
            #[cfg(not(target_family = "wasm"))]
            MapStorage::Packed(map, _) => Self(MapStorage::Packed(map.clone(), OnceCell::new())),
        }
    }
}

impl WzMap {
    pub fn from_pairs(
        pairs: impl Iterator<Item = (Value, Value)>,
        cleanup_displaced: bool,
    ) -> (Self, Vec<Value>) {
        let mut map = Self::default();
        let mut displaced = Vec::new();
        for (key, value) in pairs {
            let key = MapKey::of(&key).expect("the checker proved this key hashes");
            if let Some(previous) = map.insert(key, value)
                && cleanup_displaced
            {
                displaced.push(previous);
            }
        }
        (map, displaced)
    }

    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn packed() -> Self {
        Self(MapStorage::Packed(IntMap::default(), OnceCell::new()))
    }

    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn integers(&self) -> Option<&IntMap> {
        match &self.0 {
            MapStorage::Ordered(_) => None,
            MapStorage::Packed(map, _) => Some(map),
        }
    }

    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn integers_mut(&mut self) -> Option<&mut IntMap> {
        match &mut self.0 {
            MapStorage::Ordered(_) => None,
            MapStorage::Packed(map, ordered) => {
                ordered.take();
                Some(map)
            }
        }
    }

    fn ordered(&self) -> &OrderedMap {
        match &self.0 {
            MapStorage::Ordered(map) => map,
            #[cfg(not(target_family = "wasm"))]
            MapStorage::Packed(map, ordered) => ordered.get_or_init(|| Box::new(unpack(map))),
        }
    }

    fn ordered_mut(&mut self) -> &mut OrderedMap {
        #[cfg(not(target_family = "wasm"))]
        if let MapStorage::Packed(map, ordered) = &mut self.0 {
            let map = ordered.take().map_or_else(|| unpack(map), |map| *map);
            self.0 = MapStorage::Ordered(map);
        }
        match &mut self.0 {
            MapStorage::Ordered(map) => map,
            #[cfg(not(target_family = "wasm"))]
            MapStorage::Packed(..) => unreachable!("mutable guest access unpacks the map"),
        }
    }

    pub fn get(&self, key: &MapKey) -> Option<&Value> {
        let map = self.ordered();
        let at = *map.index.get(key)?;
        map.entries[at].as_ref().map(|(_, value)| value)
    }

    /// The value in place: rewriting a key's value keeps its position, and this cannot move it.
    pub fn get_mut(&mut self, key: &MapKey) -> Option<&mut Value> {
        self.entry_mut(key).map(|(_, value)| value)
    }

    pub fn entry_mut(&mut self, key: &MapKey) -> Option<(&mut MapKey, &mut Value)> {
        let map = self.ordered_mut();
        let at = *map.index.get(key)?;
        map.entries[at].as_mut().map(|(key, value)| (key, value))
    }

    pub fn insert(&mut self, key: MapKey, value: Value) -> Option<Value> {
        self.ordered_mut().insert(key, value)
    }

    pub fn remove(&mut self, key: &MapKey) -> Option<Value> {
        self.ordered_mut().remove(key)
    }

    pub fn len(&self) -> usize {
        match &self.0 {
            MapStorage::Ordered(map) => map.live,
            #[cfg(not(target_family = "wasm"))]
            MapStorage::Packed(map, _) => map.entries.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn contains(&self, key: &MapKey) -> bool {
        match &self.0 {
            MapStorage::Ordered(map) => map.index.contains_key(key),
            #[cfg(not(target_family = "wasm"))]
            MapStorage::Packed(map, _) => {
                matches!(key.root_ref().view(), KeyView::Int(key) if map.get(key).is_some())
            }
        }
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &(MapKey, Value)> {
        let map = self.ordered();
        map.entries[map.front..].iter().filter_map(Option::as_ref)
    }

    pub(super) fn physical_len(&self) -> usize {
        match &self.0 {
            MapStorage::Ordered(map) => map.entries.len(),
            #[cfg(not(target_family = "wasm"))]
            MapStorage::Packed(map, _) => map.entries.len(),
        }
    }

    pub(super) fn live_at_or_after(&self, at: usize) -> usize {
        match &self.0 {
            MapStorage::Ordered(map) => first_live(&map.entries, at.max(map.front)),
            #[cfg(not(target_family = "wasm"))]
            MapStorage::Packed(..) => at,
        }
    }

    pub(super) fn entry_at(&self, at: usize) -> &(MapKey, Value) {
        self.ordered().entries[at]
            .as_ref()
            .expect("a live position")
    }

    fn take_value_at(&mut self, at: usize) -> (MapKey, Value) {
        let (key, value) = self.ordered_mut().entries[at]
            .as_mut()
            .expect("a live position");
        (key.clone(), std::mem::replace(value, Value::unit()))
    }
}

#[derive(Clone, Default, Debug)]
struct OrderedMap {
    entries: Vec<Option<(MapKey, Value)>>,
    index: HashMap<MapKey, usize>,
    live: usize,
    front: usize,
}

impl OrderedMap {
    fn insert(&mut self, key: MapKey, value: Value) -> Option<Value> {
        if let Some(&at) = self.index.get(&key) {
            let entry = self.entries[at].as_mut().expect("an indexed entry is live");
            let previous = std::mem::replace(&mut entry.1, value);
            entry.0 = key;
            Some(previous)
        } else {
            self.index.insert(key.clone(), self.entries.len());
            self.entries.push(Some((key, value)));
            self.live += 1;
            None
        }
    }

    fn remove(&mut self, key: &MapKey) -> Option<Value> {
        let at = self.index.remove(key)?;
        let (_, value) = self.entries[at].take()?;
        self.live -= 1;
        if at == self.front {
            self.front = first_live(&self.entries, self.front);
        }
        self.compact_if_mostly_dead();
        Some(value)
    }

    /// The compaction that amortizes removal, bounding the physical length at about twice the live count.
    fn compact_if_mostly_dead(&mut self) {
        // `len > 2 * live` is exactly `dead > live`.
        if self.entries.len() <= self.live.saturating_mul(2) {
            return;
        }
        self.entries.retain(Option::is_some);
        for (position, entry) in self.entries.iter().enumerate() {
            let (key, _) = entry.as_ref().expect("compaction dropped every tombstone");
            *self.index.get_mut(key).expect("a live entry is indexed") = position;
        }
        self.front = 0;
    }
}

#[cfg(not(target_family = "wasm"))]
fn unpack(packed: &IntMap) -> OrderedMap {
    let mut map = OrderedMap::default();
    for &(key, value) in &packed.entries {
        let key = MapKey::of(&Value::Int(key)).expect("Int is hashable");
        map.insert(key, Value::Int(value));
    }
    map
}

impl Elements for WzMap {
    fn elements(&self) -> usize {
        self.len()
    }
}

impl HeapPayload for WzMap {
    fn drain_into(&mut self, work: &mut Vec<Value>) {
        match &mut self.0 {
            MapStorage::Ordered(map) => map.drain_into(work),
            #[cfg(not(target_family = "wasm"))]
            MapStorage::Packed(..) => self.0 = MapStorage::default(),
        }
    }

    fn reset(&mut self, value: Self) {
        match (&mut self.0, value.0) {
            (MapStorage::Ordered(map), MapStorage::Ordered(value)) => map.reset(value),
            #[cfg(not(target_family = "wasm"))]
            (_, value) => self.0 = value,
        }
    }
}

impl HeapPayload for OrderedMap {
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
        if !buffer_fits(self.entries.capacity(), value.entries.len())
            || !buffer_fits(self.index.capacity(), value.index.len())
        {
            *self = value;
            return;
        }
        self.entries.append(&mut value.entries);
        self.index.extend(value.index);
        self.live = value.live;
        self.front = value.front;
    }
}

/// Insertion-ordered hash set, with `WzMap`'s rule for removing and reinserting.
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
            self.front = first_live(&self.entries, self.front);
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
    pub(super) fn physical_len(&self) -> usize {
        self.entries.len()
    }

    pub(super) fn live_at_or_after(&self, at: usize) -> usize {
        first_live(&self.entries, at.max(self.front))
    }

    pub(super) fn element_at(&self, at: usize) -> &MapKey {
        self.entries[at].as_ref().expect("a live position")
    }

    fn compact_if_mostly_dead(&mut self) {
        if self.entries.len() <= self.live.saturating_mul(2) {
            return;
        }
        self.entries.retain(Option::is_some);
        for (position, entry) in self.entries.iter().enumerate() {
            let element = entry.as_ref().expect("compaction dropped every tombstone");
            *self
                .index
                .get_mut(element)
                .expect("a live element is indexed") = position;
        }
        self.front = 0;
    }
}

impl Elements for WzSet {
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
        if !buffer_fits(self.entries.capacity(), value.entries.len())
            || !buffer_fits(self.index.capacity(), value.index.len())
        {
            *self = value;
            return;
        }
        self.entries.append(&mut value.entries);
        self.index.extend(value.index);
        self.live = value.live;
        self.front = value.front;
    }
}

pub fn slice_sequence(value: &Value, range: &Value, range_id: StructId) -> Result<Value, String> {
    slice_request(range, range_id).sequence(value)
}

pub fn slice_string(text: &str, range: &Value, range_id: StructId) -> Result<Value, String> {
    slice_request(range, range_id)
        .text(text, false)
        .map(Value::str)
}

pub fn byte_slice_string(text: &str, range: &Value, range_id: StructId) -> Result<Value, String> {
    slice_request(range, range_id)
        .text(text, true)
        .map(Value::str)
}

pub fn range_slice_bounds(
    range: &Value,
    range_id: StructId,
    len: usize,
) -> Result<(usize, usize), String> {
    slice_request(range, range_id).bounds(len)
}

pub fn iter_len(value: &Value) -> usize {
    match value {
        Value::List(items) => items.len(),
        // A map and a set walk physical positions; `iter_advance` skips tombstones ([ADR-0095]).
        Value::Map(map) => map.physical_len(),
        Value::Set(set) => set.physical_len(),
        Value::Deque(items) => items.len(),
        Value::Bytes(bytes) => bytes.len(),
        other => unreachable!("iterating {other:?} survived checking"),
    }
}

pub fn live_iteration_position(value: &Value, at: usize) -> bool {
    matches!(
        value,
        Value::List(_) | Value::Map(_) | Value::Set(_) | Value::Deque(_) | Value::Bytes(_)
    ) && at < iter_len(value)
        && iter_advance(value, at) == at
}

/// The first position at or after `at` that holds an element, which only the tombstoned
/// containers answer with anything but `at`.
pub fn iter_advance(value: &Value, at: usize) -> usize {
    match value {
        Value::Map(map) => map.live_at_or_after(at),
        Value::Set(set) => set.live_at_or_after(at),
        _ => at,
    }
}

pub fn take_iter_element(value: &mut Value, at: usize) -> Value {
    match value {
        Value::List(items) => items.take(at),
        Value::Map(map) => {
            let (key, value) = map.make_mut().take_value_at(at);
            Value::new_tuple([key.to_value(), value])
        }
        Value::Deque(items) => std::mem::replace(&mut items.make_mut()[at], Value::unit()),
        Value::Set(_) | Value::Bytes(_) => iter_element(value, at),
        other => unreachable!("iterating {other:?} survived checking"),
    }
}

pub fn iter_element(value: &Value, at: usize) -> Value {
    match value {
        Value::List(items) => items.get(at).expect("an iterated position").into_owned(),
        Value::Map(map) => {
            let (key, value) = map.entry_at(at);
            Value::new_tuple([key.to_value(), value.clone()])
        }
        Value::Set(set) => set.element_at(at).to_value(),
        Value::Deque(items) => items[at].clone(),
        Value::Bytes(bytes) => Value::byte(bytes.as_slice()[at]),
        other => unreachable!("iterating {other:?} survived checking"),
    }
}

fn first_live<T>(entries: &[Option<T>], mut at: usize) -> usize {
    while entries.get(at).is_some_and(Option::is_none) {
        at += 1;
    }
    at
}

fn slice_request(range: &Value, range_id: StructId) -> SliceRequest {
    SliceRequest::from_value(range, range_id).expect("slice index type survived checking")
}
