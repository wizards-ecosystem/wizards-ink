use std::collections::HashMap;
use std::rc::Rc;

use crate::check::types::{EnumId, StructId};
use crate::interp::value::{BLOCK_ENUM, BLOCK_STRUCT, Heap, MapKey, Value as GuestValue, WzMap};

use super::objects::NativeObject;
use super::state::NativeView;

#[derive(Clone, Default)]
pub(super) struct NativeIntMapData {
    pub(super) entries: Vec<(i64, i64)>,
    dense: Vec<Option<usize>>,
    sparse: HashMap<i64, usize>,
}

impl NativeIntMapData {
    pub(super) fn get(&self, key: i64) -> Option<i64> {
        if let Ok(at) = usize::try_from(key)
            && self.entries.get(at).is_some_and(|entry| entry.0 == key)
        {
            return Some(self.entries[at].1);
        }
        Some(self.entries[self.indexed_position(key)?].1)
    }

    pub(super) fn insert(&mut self, key: i64, value: i64) {
        if let Ok(at) = usize::try_from(key)
            && self.entries.get(at).is_some_and(|entry| entry.0 == key)
        {
            self.entries[at].1 = value;
            return;
        }
        if let Some(at) = self.indexed_position(key) {
            self.entries[at].1 = value;
            return;
        }
        let at = self.entries.len();
        self.entries.push((key, value));
        let Ok(dense_key) = usize::try_from(key) else {
            self.sparse.insert(key, at);
            return;
        };
        if dense_key == at {
            return;
        }
        self.index_dense(dense_key, at);
    }

    fn indexed_position(&self, key: i64) -> Option<usize> {
        usize::try_from(key)
            .ok()
            .and_then(|key| self.dense.get(key))
            .copied()
            .flatten()
            .or_else(|| self.sparse.get(&key).copied())
    }

    fn index_dense(&mut self, dense_key: usize, at: usize) {
        if dense_key < self.dense.len() {
            self.dense[dense_key] = Some(at);
            return;
        }
        let dense_limit = self.dense.len().saturating_mul(2).max(1024);
        if dense_key <= dense_limit {
            self.dense.resize(dense_key + 1, None);
            self.dense[dense_key] = Some(at);
        } else {
            self.sparse.insert(dense_key as i64, at);
        }
    }

    fn sync_len(&mut self, len: usize) {
        let start = self.entries.len();
        assert!(
            (start..=self.entries.capacity()).contains(&len),
            "native map length stays within its initialized append window"
        );
        if len > start {
            // SAFETY: JIT-only. The JIT initializes every whole entry in
            // `start..len` before publishing `len`; the assertion bounds that
            // append window by this unique Vec's capacity.
            unsafe { self.entries.set_len(len) };
        }
        for index in start..len {
            let key = self.entries[index].0;
            if usize::try_from(key) == Ok(index) {
                continue;
            }
            let Ok(dense_key) = usize::try_from(key) else {
                self.sparse.insert(key, index);
                continue;
            };
            self.index_dense(dense_key, index);
        }
    }
}

#[derive(Clone)]
pub(crate) struct NativeIntMap {
    storage: Heap<WzMap>,
    pub(super) data: Rc<NativeIntMapData>,
}

impl NativeIntMap {
    pub(super) fn new() -> Self {
        Self {
            storage: Heap::new(WzMap::default()),
            data: Rc::new(NativeIntMapData::default()),
        }
    }

    pub(super) fn get(&self, key: i64) -> Option<i64> {
        self.data.get(key)
    }

    pub(super) fn insert(&mut self, key: i64, value: i64, capacity: usize) {
        debug_assert_eq!(self.storage.is_unique(), Rc::strong_count(&self.data) == 1);
        if !self.storage.is_unique() {
            self.storage = Heap::new(WzMap::default());
            crate::interp::heap::record_cow_clone(self.data.entries.len());
        }
        let data = Rc::make_mut(&mut self.data);
        let growth_limit = data.entries.len().saturating_mul(2).max(1024);
        let capacity = capacity.min(growth_limit);
        data.entries
            .reserve(capacity.saturating_sub(data.entries.len()));
        data.insert(key, value);
    }

    pub(super) fn is_unique(&self) -> bool {
        self.storage.is_unique()
    }

    pub(super) fn entries(&self) -> &[(i64, i64)] {
        &self.data.entries
    }

    pub(super) fn entries_mut(&mut self) -> Option<&mut Vec<(i64, i64)>> {
        Rc::get_mut(&mut self.data).map(|data| &mut data.entries)
    }

    pub(super) fn supports_raw_append(&self) -> bool {
        self.data.dense.is_empty() && self.data.sparse.is_empty()
    }

    pub(super) fn into_map(mut self) -> Heap<WzMap> {
        let mut map = WzMap::default();
        for (key, value) in &self.data.entries {
            let key = MapKey::of(&GuestValue::Int(*key)).expect("Int is hashable");
            map.insert(key, GuestValue::Int(*value));
        }
        if self.storage.is_unique() {
            *self.storage.make_mut() = map;
            self.storage
        } else {
            crate::interp::heap::record_cow_clone(map.len());
            Heap::new(map)
        }
    }

    fn sync(&mut self, len: usize) {
        Rc::get_mut(&mut self.data)
            .expect("dirty native maps are unique")
            .sync_len(len);
    }
}

/// What a construction builds: its block's kind, identity and variant.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Shape {
    Struct(StructId),
    Enum(EnumId, u32),
}

impl Shape {
    pub(super) fn parts(self) -> (u8, u32, u32) {
        match self {
            Self::Struct(id) => (BLOCK_STRUCT, id.0, 0),
            Self::Enum(id, variant) => (BLOCK_ENUM, id.0, variant),
        }
    }
}

impl NativeObject {
    pub(super) fn sync(&mut self, view: NativeView) {
        match self {
            Self::IntList(list) if view.dirty != 0 => {
                list.sync_len(usize::try_from(view.len).expect("native list length fits the host"));
            }
            Self::IntMap(map) if view.dirty != 0 => {
                assert!(
                    view.data.addr() == map.entries().as_ptr().addr(),
                    "a dirty native map view names this map's entries"
                );
                map.sync(usize::try_from(view.len).expect("native map length fits the host"));
            }
            Self::IntList(_)
            | Self::IntMap(_)
            | Self::Guest(_)
            | Self::Block(_)
            | Self::ScalarClosure(_)
            | Self::ScalarTask(_)
            | Self::TaskList(_) => {}
        }
    }
}
