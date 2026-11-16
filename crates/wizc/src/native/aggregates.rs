use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use crate::check::types::{EnumId, StructId};
use crate::interp::value::{Heap, MapKey, Value as GuestValue, WzMap, take_field};
use crate::vm::Program;
use crate::vm::code::{Body, Mode as OperandMode, Op, Reg, local_operand};

use super::fusion::aggregate_construction;
use super::objects::{NativeObject, NativeOwned};
use super::preparation::scalar_kind_at;
use super::state::NativeView;
use super::{NativeValue, SLOT_TREE_OBJECT, ScalarType, count_transition};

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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PackedKind {
    Struct(StructId),
    Enum(EnumId, u32),
}

impl PackedKind {
    pub(super) fn from_parts(tag: u32, id: u32, variant: u32) -> Option<Self> {
        match tag {
            0 => Some(Self::Struct(StructId(id))),
            1 => Some(Self::Enum(EnumId(id), variant)),
            _ => None,
        }
    }

    pub(super) fn of_guest(value: &GuestValue) -> Option<(Self, &Heap<Vec<GuestValue>>)> {
        match value {
            GuestValue::Struct { id, fields } => Some((Self::Struct(*id), fields)),
            GuestValue::Enum {
                id,
                variant,
                payload,
            } => Some((Self::Enum(*id, *variant), payload)),
            _ => None,
        }
    }

    pub(super) fn into_guest(self, fields: Heap<Vec<GuestValue>>) -> GuestValue {
        match self {
            Self::Struct(id) => GuestValue::Struct { id, fields },
            Self::Enum(id, variant) => GuestValue::Enum {
                id,
                variant,
                payload: fields,
            },
        }
    }

    pub(super) fn parts(self) -> (u32, u32, u32) {
        match self {
            Self::Struct(id) => (0, id.0, 0),
            Self::Enum(id, variant) => (1, id.0, variant),
        }
    }
}

#[derive(Clone, Copy)]
#[repr(C)]
pub(super) struct PackedNode {
    tag: u32,
    id: u32,
    variant: u32,
    child: u32,
}

impl PackedNode {
    fn new(kind: PackedKind, child: Option<u32>) -> Self {
        let (tag, id, variant) = kind.parts();
        Self {
            tag,
            id,
            variant,
            child: child.unwrap_or(u32::MAX),
        }
    }

    fn kind(self) -> PackedKind {
        PackedKind::from_parts(self.tag, self.id, self.variant)
            .expect("a packed node with a valid kind tag")
    }

    fn child(self) -> Option<u32> {
        (self.child != u32::MAX).then_some(self.child)
    }
}

#[derive(Clone, Default)]
struct PackedStorage {
    nodes: Vec<PackedNode>,
}

#[derive(Clone)]
pub(crate) struct PackedAggregate {
    storage: Rc<PackedStorage>,
    pub(super) root: u32,
}

impl PackedAggregate {
    pub(super) fn new(kind: PackedKind) -> Self {
        Self {
            storage: Rc::new(PackedStorage {
                nodes: vec![PackedNode::new(kind, None)],
            }),
            root: 0,
        }
    }

    pub(super) fn from_value(value: GuestValue) -> Result<Self, GuestValue> {
        let mut node_count = 0usize;
        let mut cursor = &value;
        loop {
            node_count = match node_count.checked_add(1) {
                Some(count) if count_fits_u32(0, count) => count,
                _ => return Err(value),
            };
            let Some((_, fields)) = PackedKind::of_guest(cursor) else {
                return Err(value);
            };
            match fields.len() {
                0 => break,
                1 => cursor = &fields[0],
                _ => return Err(value),
            }
        }

        let mut kinds = Vec::new();
        let mut cursor = value;
        loop {
            let (kind, fields) =
                PackedKind::of_guest(&cursor).expect("a validated packed aggregate chain");
            kinds.push(kind);
            if fields.is_empty() {
                break;
            }
            cursor = take_field(cursor, 0);
        }
        let mut packed = Self::new(kinds.pop().expect("a packed chain has a leaf"));
        while let Some(kind) = kinds.pop() {
            packed = packed
                .wrap(kind)
                .expect("the validated packed chain fits its handle width");
        }
        Ok(packed)
    }

    pub(super) fn can_wrap(&self, additional: usize) -> bool {
        count_fits_u32(self.storage.nodes.len(), additional)
    }

    pub(super) fn wrap(self, kind: PackedKind) -> Option<Self> {
        self.wrap_many([kind])
    }

    pub(super) fn wrap_many(self, kinds: impl IntoIterator<Item = PackedKind>) -> Option<Self> {
        let kinds = kinds.into_iter().collect::<Vec<_>>();
        if !self.can_wrap(kinds.len()) {
            return None;
        }
        let child = self.root;
        let mut storage = self.storage;
        if Rc::get_mut(&mut storage).is_none() {
            storage = Rc::new((*storage).clone());
        }
        let storage_mut = Rc::get_mut(&mut storage).expect("packed aggregate storage is unique");
        let mut root = child;
        for kind in kinds {
            let next = u32::try_from(storage_mut.nodes.len()).ok()?;
            storage_mut.nodes.push(PackedNode::new(kind, Some(root)));
            root = next;
        }
        Some(Self { storage, root })
    }

    pub(super) fn take_field(self, field: usize) -> Option<Self> {
        (field == 0)
            .then(|| self.storage.nodes[self.root as usize].child())
            .flatten()
            .map(|root| Self {
                storage: self.storage,
                root,
            })
    }

    pub(super) fn enum_tag(&self) -> Option<(EnumId, u32)> {
        match self.storage.nodes[self.root as usize].kind() {
            PackedKind::Enum(id, variant) => Some((id, variant)),
            PackedKind::Struct(_) => None,
        }
    }

    pub(super) fn is_unique(&self) -> bool {
        Rc::strong_count(&self.storage) == 1
    }

    pub(super) fn nodes(&self) -> &[PackedNode] {
        &self.storage.nodes
    }

    pub(super) fn nodes_mut(&mut self) -> Option<&mut Vec<PackedNode>> {
        Rc::get_mut(&mut self.storage).map(|storage| &mut storage.nodes)
    }

    pub(super) fn into_value(self) -> GuestValue {
        let mut value = None;
        for kind in self.kind_chain().into_iter().rev() {
            let fields = Heap::from_values(value.take().into_iter());
            value = Some(kind.into_guest(fields));
        }
        value.expect("a packed aggregate has a root")
    }

    fn kind_chain(&self) -> Vec<PackedKind> {
        let mut chain = Vec::new();
        let mut at = Some(self.root);
        while let Some(index) = at {
            let node = self.storage.nodes[index as usize];
            chain.push(node.kind());
            at = node.child();
        }
        chain
    }

    fn sync(&mut self, len: usize, root: usize) {
        let nodes = self
            .nodes_mut()
            .expect("dirty packed aggregates are unique");
        assert!(
            (nodes.len()..=nodes.capacity()).contains(&len),
            "packed aggregate length stays within its initialized append window"
        );
        if len > nodes.len() {
            // SAFETY: JIT-only. The JIT initializes every node below `len`
            // before publishing it; the assertion bounds that append window by
            // this unique Vec's capacity.
            unsafe { nodes.set_len(len) };
        }
        assert!(root < len, "a packed aggregate root is an initialized node");
        self.root = u32::try_from(root).expect("a packed aggregate root fits its handle");
    }
}

#[derive(Clone, Copy)]
#[repr(C)]
pub(super) struct TreeField {
    value: i64,
    tag: i64,
}

impl TreeField {
    pub(super) fn scalar(value: NativeValue) -> Self {
        Self {
            value: value.bits(),
            tag: value.kind().tag(),
        }
    }

    pub(super) fn aggregate(handle: i64) -> Self {
        Self {
            value: handle,
            tag: SLOT_TREE_OBJECT,
        }
    }

    fn scalar_value(self) -> Option<NativeValue> {
        ScalarType::from_tag(self.tag).map(|kind| kind.decode(self.value))
    }

    fn aggregate_handle(self) -> Option<i64> {
        (self.tag == SLOT_TREE_OBJECT).then_some(self.value)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub(super) struct TreeSchema {
    pub(super) tag: u32,
    pub(super) id: u32,
    pub(super) variant: u32,
    pub(super) fields: u32,
    pub(super) nested: u32,
    /// Bit `i` is set when field `i` holds a scalar; bit 63 covers every later field.
    pub(super) scalar_fields: u64,
}

impl TreeSchema {
    /// An unnested schema whose fields carry `tags`.
    pub(super) fn simple(kind: PackedKind, tags: &[u8]) -> Option<Self> {
        let scalar_fields = tags
            .iter()
            .enumerate()
            .filter(|(_, tag)| ScalarType::from_tag(i64::from(**tag)).is_some())
            .fold(0, |mask, (field, _)| mask | 1 << field.min(63));
        Some(Self::new(
            kind,
            u32::try_from(tags.len()).ok()?,
            u32::MAX,
            scalar_fields,
        ))
    }

    /// A one-field wrapper whose field is a tree stored as schema `inner`.
    pub(super) fn wrapper(kind: PackedKind, inner: u32) -> Self {
        Self::new(kind, 1, inner, 0)
    }

    pub(super) fn scalar_field(self, field: u32) -> bool {
        self.scalar_fields & (1 << field.min(63)) != 0
    }

    pub(super) fn kind(self) -> PackedKind {
        PackedKind::from_parts(self.tag, self.id, self.variant)
            .expect("a tree schema with a valid kind tag")
    }

    fn new(kind: PackedKind, fields: u32, nested: u32, scalar_fields: u64) -> Self {
        let (tag, id, variant) = kind.parts();
        Self {
            tag,
            id,
            variant,
            fields,
            nested,
            scalar_fields,
        }
    }
}

#[derive(Default)]
pub(super) struct TreeFieldPool {
    pub(super) buffer: Option<Vec<i64>>,
}

impl TreeFieldPool {
    pub(super) fn take(&mut self) -> Vec<i64> {
        self.buffer.take().unwrap_or_default()
    }

    pub(super) fn recycle(&mut self, mut buffer: Vec<i64>) {
        buffer.clear();
        if self
            .buffer
            .as_ref()
            .is_none_or(|retained| buffer.capacity() > retained.capacity())
        {
            self.buffer = Some(buffer);
        }
    }
}

pub(super) struct TreeStorage {
    pub(super) fields: Vec<i64>,
    pool: Weak<RefCell<TreeFieldPool>>,
    /// Counted trees in allocation order: field start shifted left, low bit set when fieldless.
    counted: Vec<u64>,
}

impl TreeStorage {
    pub(super) fn new(pool: &Rc<RefCell<TreeFieldPool>>) -> Self {
        let fields = pool.borrow_mut().take();
        Self {
            fields,
            pool: Rc::downgrade(pool),
            counted: Vec::new(),
        }
    }

    pub(super) fn can_append(&self, additional: usize) -> bool {
        count_fits_u32(self.fields.len(), additional)
    }

    /// One guest allocation for a tree level just appended at `root`, or fieldless at the current end.
    pub(super) fn count_construction(&mut self, root: u32) {
        self.counted.push(if root == u32::MAX {
            (self.fields.len() as u64) << 1 | 1
        } else {
            u64::from(root) << 1
        });
        crate::interp::heap::record_region_allocation();
    }

    /// Frees the counted trees a reset to `mark` discards; a fieldless tree at the mark predates it.
    pub(super) fn free_counted(&mut self, mark: usize) -> u64 {
        let mark = mark as u64;
        let mut freed = 0;
        while let Some(&entry) = self.counted.last() {
            let start = entry >> 1;
            if start < mark || (start == mark && entry & 1 == 1) {
                break;
            }
            self.counted.pop();
            freed += 1;
        }
        crate::interp::heap::record_region_frees(freed);
        freed
    }

    pub(super) fn free_all_counted(&mut self) {
        crate::interp::heap::record_region_frees(self.counted.len() as u64);
        self.counted.clear();
    }
}

impl Drop for TreeStorage {
    fn drop(&mut self) {
        self.free_all_counted();
        let Some(pool) = self.pool.upgrade() else {
            return;
        };
        let Ok(mut pool) = pool.try_borrow_mut() else {
            return;
        };
        pool.recycle(std::mem::take(&mut self.fields));
    }
}

#[repr(C)]
pub(super) struct TreeView {
    pub(super) fields: *mut i64,
    pub(super) field_len: u64,
    pub(super) field_capacity: u64,
    pub(super) schemas: *const TreeSchema,
    pub(super) schema_len: u64,
    pub(super) enabled: u64,
}

#[derive(Clone)]
pub(super) struct TreeArena {
    pub(super) schemas: Rc<[TreeSchema]>,
    pub(super) schema_tags: Rc<[Vec<u8>]>,
    pub(super) storage: Rc<RefCell<TreeStorage>>,
}

#[derive(Clone)]
pub(crate) struct TreeAggregate {
    pub(super) arena: TreeArena,
    pub(super) handle: i64,
}

impl TreeAggregate {
    pub(super) fn encode_handle(root: u32, schema: u32) -> i64 {
        ((u64::from(schema) << 32) | u64::from(root)) as i64
    }

    pub(super) fn decode_handle(handle: i64) -> (u32, u32) {
        (handle as u32, (handle as u64 >> 32) as u32)
    }

    pub(super) fn simple_schema(
        schemas: &[TreeSchema],
        schema_tags: &[Vec<u8>],
        kind: PackedKind,
        tags: &[u8],
    ) -> Option<u32> {
        schemas
            .iter()
            .zip(schema_tags)
            .position(|(schema, schema_tags)| {
                schema.nested == u32::MAX && schema.kind() == kind && schema_tags.as_slice() == tags
            })
            .and_then(|schema| u32::try_from(schema).ok())
    }

    pub(super) fn shares_arena(&self, arena: &TreeArena) -> bool {
        Rc::ptr_eq(&self.arena.storage, &arena.storage)
            && Rc::ptr_eq(&self.arena.schemas, &arena.schemas)
            && Rc::ptr_eq(&self.arena.schema_tags, &arena.schema_tags)
    }

    pub(super) fn storage_schema(schemas: &[TreeSchema], mut schema: u32) -> Option<u32> {
        for _ in 0..schemas.len() {
            let value = schemas.get(schema as usize)?;
            if value.nested == u32::MAX {
                return Some(schema);
            }
            schema = value.nested;
        }
        None
    }

    pub(super) fn append(
        arena: TreeArena,
        schema: u32,
        fields: impl IntoIterator<Item = TreeField>,
    ) -> Option<Self> {
        let fields = fields.into_iter().collect::<Vec<_>>();
        let mut data = arena.storage.borrow_mut();
        if !data.can_append(fields.len()) {
            return None;
        }
        let start = u32::try_from(data.fields.len()).ok()?;
        for field in fields {
            data.fields.push(field.value);
        }
        let end = u32::try_from(data.fields.len()).ok()?;
        let root = if end == start { u32::MAX } else { start };
        drop(data);
        Some(Self {
            arena,
            handle: Self::encode_handle(root, schema),
        })
    }

    pub(super) fn import_value_field_count(
        schemas: &[TreeSchema],
        schema_tags: &[Vec<u8>],
        value: &GuestValue,
    ) -> Option<usize> {
        let mut work = vec![value];
        let mut fields_to_append = 0usize;
        while let Some(value) = work.pop() {
            if NativeValue::of_guest(value).is_some() {
                continue;
            }
            let (kind, fields) = PackedKind::of_guest(value)?;
            let tags: Vec<u8> = fields.iter().map(guest_field_tag).collect();
            Self::simple_schema(schemas, schema_tags, kind, &tags)?;
            fields_to_append = fields_to_append.checked_add(fields.len())?;
            work.extend(fields.iter());
        }
        Some(fields_to_append)
    }

    pub(super) fn import_packed_field_count(
        schemas: &[TreeSchema],
        schema_tags: &[Vec<u8>],
        value: &PackedAggregate,
    ) -> Option<usize> {
        let mut fields_to_append = 0usize;
        let mut at = Some(value.root);
        while let Some(index) = at {
            let node = *value.storage.nodes.get(index as usize)?;
            let child = node.child();
            let tags = packed_field_tags(child.is_some());
            Self::simple_schema(schemas, schema_tags, node.kind(), tags)?;
            fields_to_append = fields_to_append.checked_add(tags.len())?;
            at = child;
        }
        Some(fields_to_append)
    }

    pub(super) fn import_tree_field_count(
        &self,
        schemas: &[TreeSchema],
        schema_tags: &[Vec<u8>],
    ) -> Option<usize> {
        let storage = self.arena.storage.borrow();
        let mut work = vec![self.handle];
        let mut fields_to_append = 0usize;
        while let Some(handle) = work.pop() {
            let (root, schema_id) = Self::decode_handle(handle);
            let schema = *self.arena.schemas.get(schema_id as usize)?;
            let (fields, imported_tags) = if schema.nested == u32::MAX {
                (
                    schema.fields,
                    self.arena.schema_tags.get(schema_id as usize)?.as_slice(),
                )
            } else {
                (1, packed_field_tags(true))
            };
            Self::simple_schema(schemas, schema_tags, schema.kind(), imported_tags)?;
            fields_to_append = fields_to_append.checked_add(fields as usize)?;
            if schema.nested != u32::MAX {
                work.push(Self::encode_handle(root, schema.nested));
                continue;
            }
            if fields == 0 {
                if root != u32::MAX {
                    return None;
                }
                continue;
            }
            if root == u32::MAX {
                return None;
            }
            let tags = self.arena.schema_tags.get(schema_id as usize)?;
            let start = root as usize;
            let end = start.checked_add(fields as usize)?;
            let values = storage.fields.get(start..end)?;
            let tags = tags.get(..fields as usize)?;
            for (&value, &tag) in values.iter().zip(tags) {
                let field = TreeField {
                    value,
                    tag: i64::from(tag),
                };
                if field.scalar_value().is_none() {
                    work.push(field.aggregate_handle()?);
                }
            }
        }
        Some(fields_to_append)
    }

    pub(super) fn import_packed(arena: &TreeArena, value: &PackedAggregate) -> Option<Self> {
        let mut root: Option<Self> = None;
        for kind in value.kind_chain().into_iter().rev() {
            let schema = Self::simple_schema(
                &arena.schemas,
                &arena.schema_tags,
                kind,
                packed_field_tags(root.is_some()),
            )?;
            root = Some(Self::append(
                arena.clone(),
                schema,
                root.into_iter()
                    .map(|value| TreeField::aggregate(value.handle)),
            )?);
        }
        root
    }

    pub(super) fn import_tree(arena: TreeArena, value: Self) -> Option<Self> {
        if value.shares_arena(&arena) {
            return Some(value);
        }
        let before = arena.storage.borrow().fields.len();
        let copy = Self::import_value(arena, value.into_value())?;
        let copied = (copy.arena.storage.borrow().fields.len() - before) as u64;
        count_transition(|count| {
            count.tree_copies += 1;
            count.tree_copied_fields += copied;
        });
        Some(copy)
    }

    pub(super) fn import_value(arena: TreeArena, value: GuestValue) -> Option<Self> {
        if !matches!(value, GuestValue::Struct { .. } | GuestValue::Enum { .. }) {
            return None;
        }
        let plan = Self::import_plan(&arena.schemas, &arena.schema_tags, value)?;
        let mut planned = Vec::with_capacity(plan.len());
        for step in plan {
            match step {
                ImportedField::Scalar(value) => planned.push(TreeField::scalar(value)),
                ImportedField::Aggregate { schema, fields } => {
                    let start = planned.len().checked_sub(fields)?;
                    let fields = planned.split_off(start);
                    let value = Self::append(arena.clone(), schema, fields)?;
                    planned.push(TreeField::aggregate(value.handle));
                }
            }
        }
        let root = planned.pop()?.aggregate_handle()?;
        planned.is_empty().then_some(Self {
            arena,
            handle: root,
        })
    }

    pub(super) fn take_field(self, field: usize) -> Option<NativeOwned> {
        let (root, schema_id) = Self::decode_handle(self.handle);
        let schema = *self.arena.schemas.get(schema_id as usize)?;
        if schema.nested != u32::MAX {
            return (field == 0).then(|| {
                NativeOwned::Object(NativeObject::Tree(Self {
                    handle: Self::encode_handle(root, schema.nested),
                    ..self
                }))
            });
        }
        if field >= schema.fields as usize {
            return None;
        }
        let value = self.field_at(&self.arena.storage.borrow().fields, root, schema_id, field);
        if let Some(value) = value.scalar_value() {
            return Some(NativeOwned::Scalar(value));
        }
        Some(NativeOwned::Object(NativeObject::Tree(Self {
            handle: value.aggregate_handle()?,
            ..self
        })))
    }

    pub(super) fn enum_tag(&self) -> Option<(EnumId, u32)> {
        let (_, schema) = Self::decode_handle(self.handle);
        match self.arena.schemas.get(schema as usize)?.kind() {
            PackedKind::Enum(id, variant) => Some((id, variant)),
            PackedKind::Struct(_) => None,
        }
    }

    pub(super) fn into_value(self) -> GuestValue {
        let storage = self.arena.storage.borrow();
        let mut work = vec![RebuildStep::Visit(self.handle)];
        let mut values = Vec::new();
        while let Some(step) = work.pop() {
            match step {
                RebuildStep::Visit(handle) => {
                    self.push_rebuild_steps(&storage.fields, handle, &mut work);
                }
                RebuildStep::Scalar(value) => values.push(NativeValue::into_guest(value)),
                RebuildStep::Finish(kind, count) => {
                    let start = values
                        .len()
                        .checked_sub(count)
                        .expect("tree schema has all of its fields");
                    let fields = Heap::from_values(values.split_off(start).into_iter());
                    values.push(kind.into_guest(fields));
                }
            }
        }
        assert_eq!(values.len(), 1, "one native tree handle has one root");
        values.pop().expect("one native tree value")
    }

    fn import_plan(
        schemas: &[TreeSchema],
        schema_tags: &[Vec<u8>],
        value: GuestValue,
    ) -> Option<Vec<ImportedField>> {
        let mut work = vec![ImportStep::Visit(value)];
        let mut plan = Vec::new();
        while let Some(step) = work.pop() {
            let value = match step {
                ImportStep::Visit(value) => value,
                ImportStep::Finish { schema, fields } => {
                    plan.push(ImportedField::Aggregate { schema, fields });
                    continue;
                }
            };
            if let Some(value) = NativeValue::of_guest(&value) {
                plan.push(ImportedField::Scalar(value));
                continue;
            }
            let (kind, fields) = match value {
                GuestValue::Struct { id, fields } => (PackedKind::Struct(id), fields),
                GuestValue::Enum {
                    id,
                    variant,
                    payload,
                } => (PackedKind::Enum(id, variant), payload),
                _ => return None,
            };
            let fields = match fields.try_unwrap() {
                Ok(fields) => fields,
                Err(fields) => fields.to_vec(),
            };
            let count = fields.len();
            let tags: Vec<u8> = fields.iter().map(guest_field_tag).collect();
            let schema = Self::simple_schema(schemas, schema_tags, kind, &tags)?;
            work.push(ImportStep::Finish {
                schema,
                fields: count,
            });
            work.extend(fields.into_iter().rev().map(ImportStep::Visit));
        }
        Some(plan)
    }

    fn field_at(&self, fields: &[i64], root: u32, schema: u32, field: usize) -> TreeField {
        TreeField {
            value: fields[root as usize + field],
            tag: i64::from(self.arena.schema_tags[schema as usize][field]),
        }
    }

    fn push_rebuild_steps(&self, fields: &[i64], handle: i64, work: &mut Vec<RebuildStep>) {
        let (root, schema_id) = Self::decode_handle(handle);
        let schema = self.arena.schemas[schema_id as usize];
        let kind = schema.kind();
        if schema.nested != u32::MAX {
            work.push(RebuildStep::Finish(kind, 1));
            work.push(RebuildStep::Visit(Self::encode_handle(root, schema.nested)));
            return;
        }
        if root == u32::MAX {
            work.push(RebuildStep::Finish(kind, 0));
            return;
        }
        work.push(RebuildStep::Finish(kind, schema.fields as usize));
        for offset in (0..schema.fields as usize).rev() {
            let field = self.field_at(fields, root, schema_id, offset);
            work.push(match field.scalar_value() {
                Some(value) => RebuildStep::Scalar(value),
                None => RebuildStep::Visit(
                    field
                        .aggregate_handle()
                        .expect("tree field schema and tag agree"),
                ),
            });
        }
    }
}

enum ImportStep {
    Visit(GuestValue),
    Finish { schema: u32, fields: usize },
}

enum ImportedField {
    Scalar(NativeValue),
    Aggregate { schema: u32, fields: usize },
}

enum RebuildStep {
    Visit(i64),
    Scalar(NativeValue),
    Finish(PackedKind, usize),
}

impl NativeObject {
    pub(super) fn sync(&mut self, view: NativeView) {
        match self {
            Self::IntList(list) if view.dirty != 0 => {
                let len = usize::try_from(view.len).expect("native list length fits the host");
                let values = list.values_mut().expect("dirty native lists are unique");
                assert!(
                    (values.len()..=values.capacity()).contains(&len),
                    "native list length stays within its initialized append window"
                );
                if len > values.len() {
                    // SAFETY: JIT-only. The JIT initializes every slot below
                    // `len` before publishing it; the assertion bounds that
                    // append window by this unique Vec's capacity.
                    unsafe { values.set_len(len) };
                }
            }
            Self::IntMap(map) if view.dirty != 0 => {
                map.sync(usize::try_from(view.len).expect("native map length fits the host"));
            }
            Self::Packed(value) if view.dirty != 0 => value.sync(
                usize::try_from(view.len).expect("packed aggregate length fits the host"),
                usize::try_from(view.root).expect("packed aggregate root fits the host"),
            ),
            Self::IntList(_)
            | Self::IntMap(_)
            | Self::Packed(_)
            | Self::Guest(_)
            | Self::OptionalInt { .. }
            | Self::Tree(_)
            | Self::ScalarClosure(_)
            | Self::ScalarTask(_)
            | Self::TaskList(_) => {}
        }
    }
}

pub(super) fn count_fits_u32(current: usize, additional: usize) -> bool {
    current
        .checked_add(additional)
        .is_some_and(|total| u32::try_from(total).is_ok())
}

pub(super) fn collect_tree_schemas(
    program: &Program,
    body_kinds: &[Vec<Option<ScalarType>>],
) -> (Vec<TreeSchema>, Vec<Vec<u8>>) {
    let mut schemas = Vec::new();
    let mut schema_tags = Vec::new();
    for (body, kinds) in program.bodies.iter().zip(body_kinds) {
        for (pc, op) in body.code.iter().copied().enumerate() {
            let Some(construction) = aggregate_construction(op, program) else {
                continue;
            };
            let tags = construction_tags(
                body,
                program,
                kinds,
                pc,
                construction.start,
                construction.fields,
            );
            if TreeAggregate::simple_schema(&schemas, &schema_tags, construction.kind, &tags)
                .is_none()
            {
                schemas
                    .push(TreeSchema::simple(construction.kind, &tags).expect("field count fits"));
                schema_tags.push(tags);
            }
        }
    }
    for (body, kinds) in program.bodies.iter().zip(body_kinds) {
        for (pc, ops) in body.code.windows(3).enumerate() {
            let Some(inner) = aggregate_construction(ops[0], program) else {
                continue;
            };
            let Op::Assign(intermediate, local_operand!(moved, OperandMode::Move)) = ops[1] else {
                continue;
            };
            let Some(outer) = aggregate_construction(ops[2], program) else {
                continue;
            };
            if outer.fields != 1 || moved != inner.dst || outer.start != intermediate {
                continue;
            }
            let tags = construction_tags(body, program, kinds, pc, inner.start, inner.fields);
            let simple = TreeAggregate::simple_schema(&schemas, &schema_tags, inner.kind, &tags)
                .expect("simple tree schema was collected first");
            let schema = TreeSchema::wrapper(outer.kind, simple);
            if !schemas.contains(&schema) {
                schemas.push(schema);
                schema_tags.push(vec![SLOT_TREE_OBJECT as u8]);
            }
        }
    }
    (schemas, schema_tags)
}

/// The field tags a construction's schema records: each field's proven scalar kind, otherwise a tree.
pub(super) fn construction_tags(
    body: &Body,
    program: &Program,
    kinds: &[Option<ScalarType>],
    pc: usize,
    start: Reg,
    count: u32,
) -> Vec<u8> {
    (start..start + count)
        .map(|reg| {
            scalar_kind_at(body, program, kinds, pc, reg).map_or(SLOT_TREE_OBJECT, ScalarType::tag)
                as u8
        })
        .collect()
}

/// The tree field tag a guest value would be stored under.
fn guest_field_tag(value: &GuestValue) -> u8 {
    NativeValue::of_guest(value).map_or(SLOT_TREE_OBJECT, |value| value.kind().tag()) as u8
}

/// A packed node's field tags: none, or its one aggregate child.
fn packed_field_tags(child: bool) -> &'static [u8] {
    const CHILD: [u8; 1] = [SLOT_TREE_OBJECT as u8];
    if child { &CHILD } else { &[] }
}
