use crate::interp::value::{BLOCK_ENUM, BLOCK_STRUCT, BLOCK_TUPLE, Block, Heap, Value, WzMap};
use wizir::ids::{EnumId, StructId};

use super::objects::NativeObject;
use super::state::NativeView;

#[derive(Clone, Debug)]
pub struct NativeIntMap {
    storage: Heap<WzMap>,
}

impl NativeIntMap {
    pub(super) fn new() -> Self {
        Self::from_map(Heap::new(WzMap::packed()))
    }

    pub(super) fn from_map(storage: Heap<WzMap>) -> Self {
        Self { storage }
    }

    pub(super) fn get(&self, key: i64) -> Option<i64> {
        self.storage
            .integers()
            .expect("a packed integer map")
            .get(key)
    }

    pub(super) fn insert(&mut self, key: i64, value: i64, capacity: usize) {
        let data = self
            .storage
            .make_mut()
            .integers_mut()
            .expect("a packed integer map");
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
        &self
            .storage
            .integers()
            .expect("a packed integer map")
            .entries
    }

    pub(super) fn entries_mut(&mut self) -> Option<&mut Vec<(i64, i64)>> {
        if !self.storage.is_unique() {
            return None;
        }
        Some(&mut self.storage.make_mut().integers_mut()?.entries)
    }

    pub(super) fn supports_raw_append(&self) -> bool {
        self.storage
            .integers()
            .expect("a packed integer map")
            .supports_raw_append()
    }

    pub(super) fn into_map(self) -> Heap<WzMap> {
        self.storage
    }

    /// # Safety
    ///
    /// Compiled code wrote every entry below `len` through this map's view before publishing `len`.
    unsafe fn sync(&mut self, len: usize) {
        assert!(self.storage.is_unique(), "dirty native maps are unique");
        let entries = self
            .storage
            .make_mut()
            .integers_mut()
            .expect("a packed integer map");
        // SAFETY: the caller's contract.
        unsafe { entries.sync_len(len) };
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shape {
    Struct(StructId),
    Enum(EnumId, u32),
    Tuple,
    Dictionary(u32),
}

impl Shape {
    const DICTIONARY: u8 = 3;

    pub fn parts(self) -> (u8, u32, u32) {
        match self {
            Self::Struct(id) => (BLOCK_STRUCT, id.0, 0),
            Self::Enum(id, variant) => (BLOCK_ENUM, id.0, variant),
            Self::Tuple => (BLOCK_TUPLE, 0, 0),
            Self::Dictionary(conformance) => (Self::DICTIONARY, conformance, 0),
        }
    }

    pub(super) fn from_parts(kind: u8, id: u32, variant: u32) -> Option<Self> {
        match (kind, id, variant) {
            (BLOCK_STRUCT, id, 0) => Some(Self::Struct(StructId(id))),
            (BLOCK_ENUM, id, variant) => Some(Self::Enum(EnumId(id), variant)),
            (BLOCK_TUPLE, 0, 0) => Some(Self::Tuple),
            (Self::DICTIONARY, conformance, 0) => Some(Self::Dictionary(conformance)),
            _ => None,
        }
    }

    pub(super) fn construct(self, fields: impl ExactSizeIterator<Item = Value>) -> Block {
        if let Self::Dictionary(conformance) = self {
            Block::dictionary(conformance, fields)
        } else {
            let (kind, id, variant) = self.parts();
            Block::new(kind, id, variant, fields)
        }
    }
}

impl NativeObject {
    pub(super) fn sync(&mut self, view: NativeView) {
        match self {
            Self::IntList(list) if view.dirty != 0 => {
                let len = usize::try_from(view.len).expect("native list length fits the host");
                // SAFETY: compiled appends write each element before publishing the new length.
                unsafe { list.sync_len(view.data, len) };
            }
            Self::IntMap(map) if view.dirty != 0 => {
                assert!(
                    view.data.addr() == map.entries().as_ptr().addr(),
                    "a dirty native map view names this map's entries"
                );
                let len = usize::try_from(view.len).expect("native map length fits the host");
                // SAFETY: compiled map appends write each entry before publishing the new length.
                unsafe { map.sync(len) };
            }
            Self::IntList(_)
            | Self::IntMap(_)
            | Self::Guest(_)
            | Self::Block(_)
            | Self::Cell(_)
            | Self::ScalarClosure(_) => {}
        }
    }
}
