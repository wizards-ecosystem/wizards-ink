use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::mem::size_of;

use crate::execution::MemoryCharge;
use crate::interp::heap::{Elements, Heap};
use crate::interp::value::{HeapPayload, MapKey, Value};

trait Item: Clone {
    fn key(&self) -> &MapKey;
}

impl Item for (MapKey, Value) {
    fn key(&self) -> &MapKey {
        &self.0
    }
}

impl Item for MapKey {
    fn key(&self) -> &MapKey {
        self
    }
}

#[derive(Clone, Debug)]
struct Entry<T> {
    value: Option<T>,
    next: Option<usize>,
}

#[derive(Clone, Copy)]
struct Capacity {
    entries: usize,
    buckets: usize,
}

impl Capacity {
    fn initial(entries: usize) -> Self {
        Self {
            entries,
            buckets: bucket_count(entries),
        }
    }

    fn bytes<T>(self) -> usize {
        self.entries
            .saturating_mul(size_of::<Entry<T>>())
            .saturating_add(self.buckets.saturating_mul(size_of::<Option<usize>>()))
    }
}

/// Bucket chains index insertion positions. Tombstones keep cursors stable until
/// dead entries outnumber live ones. The oldest entry stays at `front`.
#[derive(Clone)]
struct Ordered<T> {
    entries: Vec<Entry<T>>,
    buckets: Vec<Option<usize>>,
    hash: RandomState,
    live: usize,
    front: usize,
}

impl<T: std::fmt::Debug> std::fmt::Debug for Ordered<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Ordered")
            .field("entries", &self.entries)
            .field("live", &self.live)
            .field("front", &self.front)
            .finish()
    }
}

impl<T> Default for Ordered<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            buckets: Vec::new(),
            hash: RandomState::new(),
            live: 0,
            front: 0,
        }
    }
}

impl<T: Item> Ordered<T> {
    fn with_capacity(capacity: Capacity) -> Self {
        Self {
            entries: Vec::with_capacity(capacity.entries),
            buckets: vec![None; capacity.buckets],
            ..Self::default()
        }
    }

    fn capacity(&self, additional: usize, shared: bool) -> Capacity {
        let required = self.entries.len().saturating_add(additional);
        let entries = if shared {
            required
        } else if required > self.entries.capacity() {
            required
                .max(self.entries.capacity().saturating_mul(2))
                .max(4)
        } else {
            self.entries.capacity()
        };
        let needed_buckets = bucket_count(self.live.saturating_add(additional));
        let buckets = if shared {
            needed_buckets
        } else {
            needed_buckets.max(self.buckets.len())
        };
        Capacity { entries, buckets }
    }

    fn storage_bytes(&self) -> usize {
        Capacity {
            entries: self.entries.capacity(),
            buckets: self.buckets.capacity(),
        }
        .bytes::<T>()
    }

    fn copy_with(&self, capacity: Capacity) -> Self {
        let mut copy = Self {
            entries: Vec::with_capacity(capacity.entries),
            buckets: vec![None; capacity.buckets],
            hash: self.hash.clone(),
            live: self.live,
            front: self.front,
        };
        copy.entries.extend(self.entries.iter().cloned());
        copy.rebuild();
        copy
    }

    fn prepare_capacity(&mut self, capacity: Capacity) {
        if self.entries.capacity() < capacity.entries {
            self.entries
                .reserve_exact(capacity.entries - self.entries.len());
        }
        if self.buckets.len() < capacity.buckets {
            self.buckets = vec![None; capacity.buckets];
            self.rebuild();
        }
    }

    fn bucket(&self, key: &MapKey) -> usize {
        (self.hash.hash_one(key) as usize) & (self.buckets.len() - 1)
    }

    fn find(&self, key: &MapKey) -> Option<usize> {
        if self.buckets.is_empty() {
            return None;
        }
        let mut at = self.buckets[self.bucket(key)];
        while let Some(index) = at {
            let entry = &self.entries[index];
            if entry.value.as_ref().is_some_and(|value| value.key() == key) {
                return Some(index);
            }
            at = entry.next;
        }
        None
    }

    fn insert(&mut self, value: T) -> Option<T> {
        if let Some(at) = self.find(value.key()) {
            return self.entries[at].value.replace(value);
        }
        self.prepare_capacity(self.capacity(1, false));
        let at = self.entries.len();
        let bucket = self.bucket(value.key());
        self.entries.push(Entry {
            value: Some(value),
            next: self.buckets[bucket],
        });
        self.buckets[bucket] = Some(at);
        self.live += 1;
        None
    }

    fn remove(&mut self, key: &MapKey) -> Option<T> {
        if self.buckets.is_empty() {
            return None;
        }
        let bucket = self.bucket(key);
        let mut previous = None;
        let mut cursor = self.buckets[bucket];
        let at = loop {
            let index = cursor?;
            let entry = &self.entries[index];
            if entry.value.as_ref().is_some_and(|value| value.key() == key) {
                break index;
            }
            previous = cursor;
            cursor = entry.next;
        };
        let next = self.entries[at].next;
        if let Some(previous) = previous {
            self.entries[previous].next = next;
        } else {
            self.buckets[bucket] = next;
        }
        let value = self.entries[at].value.take();
        self.live -= 1;
        if at == self.front {
            self.advance_front();
        }
        if self.entries.len() > self.live.saturating_mul(2) {
            self.entries.retain(|entry| entry.value.is_some());
            self.front = 0;
            self.rebuild();
        }
        value
    }

    fn advance_front(&mut self) {
        self.front = self.live_at_or_after(self.front);
    }

    fn rebuild(&mut self) {
        self.buckets.fill(None);
        for (at, entry) in self.entries.iter_mut().enumerate() {
            if let Some(value) = &entry.value {
                let bucket = (self.hash.hash_one(value.key()) as usize) & (self.buckets.len() - 1);
                entry.next = self.buckets[bucket];
                self.buckets[bucket] = Some(at);
            } else {
                entry.next = None;
            }
        }
    }

    fn live_at_or_after(&self, mut at: usize) -> usize {
        at = at.max(self.front);
        while self
            .entries
            .get(at)
            .is_some_and(|entry| entry.value.is_none())
        {
            at += 1;
        }
        at
    }

    fn reset(&mut self, mut value: Self) {
        if self.entries.capacity() < value.entries.len()
            || self.buckets.capacity() < value.buckets.len()
        {
            *self = value;
            return;
        }
        self.entries.clear();
        self.entries.append(&mut value.entries);
        self.buckets.clear();
        self.buckets.extend(value.buckets);
        self.hash = value.hash;
        self.live = value.live;
        self.front = value.front;
    }
}

fn bucket_count(live: usize) -> usize {
    if live == 0 {
        return 0;
    }
    live.saturating_mul(2)
        .max(8)
        .checked_next_power_of_two()
        .unwrap_or(1usize << (usize::BITS - 1))
}

#[derive(Clone, Default, Debug)]
pub struct WzMap {
    table: Ordered<(MapKey, Value)>,
}

impl WzMap {
    pub fn try_from_pairs<E>(
        pairs: impl ExactSizeIterator<Item = (Value, Value)>,
        cleanup_displaced: bool,
        reserve: impl FnOnce(usize) -> Result<Option<MemoryCharge>, E>,
    ) -> Result<(Heap<Self>, Vec<Value>), E> {
        let capacity = Capacity::initial(pairs.len());
        let node = Heap::<Self>::reserve_with(capacity.bytes::<(MapKey, Value)>(), reserve)?;
        let mut map = Self {
            table: Ordered::with_capacity(capacity),
        };
        let mut displaced = Vec::new();
        for (key, value) in pairs {
            let key = MapKey::of(&key).expect("the checker proved this key hashes");
            if let Some(previous) = map.insert(key, value)
                && cleanup_displaced
            {
                displaced.push(previous);
            }
        }
        Ok((node.fill(map), displaced))
    }

    pub fn get(&self, key: &MapKey) -> Option<&Value> {
        self.table.find(key).map(|at| {
            &self.table.entries[at]
                .value
                .as_ref()
                .expect("a found entry")
                .1
        })
    }

    pub fn get_mut(&mut self, key: &MapKey) -> Option<&mut Value> {
        self.entry_mut(key).map(|(_, value)| value)
    }

    pub fn entry_mut(&mut self, key: &MapKey) -> Option<(&mut MapKey, &mut Value)> {
        let at = self.table.find(key)?;
        let (key, value) = self.table.entries[at]
            .value
            .as_mut()
            .expect("a found entry");
        Some((key, value))
    }

    pub fn len(&self) -> usize {
        self.table.live
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn contains(&self, key: &MapKey) -> bool {
        self.table.find(key).is_some()
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &(MapKey, Value)> {
        self.table.entries[self.table.front..]
            .iter()
            .filter_map(|entry| entry.value.as_ref())
    }

    pub(super) fn physical_len(&self) -> usize {
        self.table.entries.len()
    }

    pub(super) fn live_at_or_after(&self, at: usize) -> usize {
        self.table.live_at_or_after(at)
    }

    pub(super) fn entry_at(&self, at: usize) -> &(MapKey, Value) {
        self.table.entries[at]
            .value
            .as_ref()
            .expect("a live position")
    }

    pub(super) fn take_value_at(&mut self, at: usize) -> (MapKey, Value) {
        let (key, value) = self.table.entries[at]
            .value
            .as_mut()
            .expect("a live position");
        (key.clone(), std::mem::replace(value, Value::unit()))
    }

    pub fn insert(&mut self, key: MapKey, value: Value) -> Option<Value> {
        self.table.insert((key, value)).map(|(_, value)| value)
    }

    pub fn remove(&mut self, key: &MapKey) -> Option<Value> {
        self.table.remove(key).map(|(_, value)| value)
    }
}

impl Heap<WzMap> {
    pub fn prepare_write<E>(
        &mut self,
        additional: usize,
        reserve: impl FnOnce(usize) -> Result<Option<MemoryCharge>, E>,
    ) -> Result<(), E> {
        let shared = !self.is_unique();
        let capacity = self.table.capacity(additional, shared);
        self.prepare_storage(capacity.bytes::<(MapKey, Value)>(), reserve, |source| {
            WzMap {
                table: source.table.copy_with(capacity),
            }
        })?;
        if !shared {
            self.make_mut().table.prepare_capacity(capacity);
        }
        self.storage_committed(self.table.storage_bytes());
        Ok(())
    }
}

impl Elements for WzMap {
    fn elements(&self) -> usize {
        self.len()
    }
}

impl HeapPayload for WzMap {
    fn drain_into(&mut self, work: &mut Vec<Value>) {
        work.extend(
            self.table
                .entries
                .drain(..)
                .filter_map(|entry| entry.value.map(|(_, value)| value)),
        );
        self.table.buckets.clear();
        self.table.live = 0;
        self.table.front = 0;
    }

    fn reset(&mut self, value: Self) {
        self.table.reset(value.table);
    }
}

#[derive(Clone, Default, Debug)]
pub struct WzSet {
    table: Ordered<MapKey>,
}

impl WzSet {
    pub fn try_with_capacity<E>(
        capacity: usize,
        reserve: impl FnOnce(usize) -> Result<Option<MemoryCharge>, E>,
    ) -> Result<Heap<Self>, E> {
        let capacity = Capacity::initial(capacity);
        let node = Heap::<Self>::reserve_with(capacity.bytes::<MapKey>(), reserve)?;
        Ok(node.fill(Self {
            table: Ordered::with_capacity(capacity),
        }))
    }

    pub fn insert(&mut self, value: MapKey) -> bool {
        if self.contains(&value) {
            return false;
        }
        let replaced = self.table.insert(value);
        debug_assert!(replaced.is_none());
        true
    }

    pub fn remove(&mut self, value: &MapKey) -> bool {
        self.table.remove(value).is_some()
    }

    pub fn contains(&self, value: &MapKey) -> bool {
        self.table.find(value).is_some()
    }

    pub fn len(&self) -> usize {
        self.table.live
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &MapKey> {
        self.table.entries[self.table.front..]
            .iter()
            .filter_map(|entry| entry.value.as_ref())
    }

    pub(super) fn physical_len(&self) -> usize {
        self.table.entries.len()
    }

    pub(super) fn live_at_or_after(&self, at: usize) -> usize {
        self.table.live_at_or_after(at)
    }

    pub(super) fn element_at(&self, at: usize) -> &MapKey {
        self.table.entries[at]
            .value
            .as_ref()
            .expect("a live position")
    }
}

impl Heap<WzSet> {
    pub fn prepare_write<E>(
        &mut self,
        additional: usize,
        reserve: impl FnOnce(usize) -> Result<Option<MemoryCharge>, E>,
    ) -> Result<(), E> {
        let shared = !self.is_unique();
        let capacity = self.table.capacity(additional, shared);
        self.prepare_storage(capacity.bytes::<MapKey>(), reserve, |source| WzSet {
            table: source.table.copy_with(capacity),
        })?;
        if !shared {
            self.make_mut().table.prepare_capacity(capacity);
        }
        self.storage_committed(self.table.storage_bytes());
        Ok(())
    }
}

impl Elements for WzSet {
    fn elements(&self) -> usize {
        self.len()
    }
}

impl HeapPayload for WzSet {
    fn drain_into(&mut self, _work: &mut Vec<Value>) {
        self.table.entries.clear();
        self.table.buckets.clear();
        self.table.live = 0;
        self.table.front = 0;
    }

    fn reset(&mut self, value: Self) {
        self.table.reset(value.table);
    }
}
