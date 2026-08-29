use std::cell::RefCell;
use std::collections::HashMap;
use std::mem;
use std::rc::Rc;

use cranelift::codegen::ir::{FuncRef, MemFlagsData, UserFuncName};
use cranelift::codegen::isa::CallConv;
use cranelift::frontend::{Switch, Variable};
use cranelift::jit::{JITBuilder, JITModule};
use cranelift::module::{Linkage, Module, default_libcall_names};
use cranelift::prelude::*;

use crate::ast::ClosureId;
use crate::check::types::{EnumId, ModuleId, StructId};
use crate::check::world::Builtin;
use crate::interp::value::{
    Capture, ClosureValue, Heap, MapKey, NativeIntList, TaskResult, Value as GuestValue, WzList,
    WzMap, take_field,
};
use crate::vm::Program;
use crate::vm::code::{Body, BodyId, Callee, CaptureSrc, Op, Proj, Reg, Root, ScalarType};

type NativeFn = unsafe extern "C" fn(*mut NativeState, *mut i64, *mut NativeExit);

const EXIT_VALUE: i32 = std::mem::offset_of!(NativeExit, value) as i32;
const EXIT_PC: i32 = std::mem::offset_of!(NativeExit, pc) as i32;
const EXIT_TRAP: i32 = std::mem::offset_of!(NativeExit, trap) as i32;
const EXIT_FUEL: i32 = std::mem::offset_of!(NativeExit, fuel) as i32;
const EXIT_STATUS: i32 = std::mem::offset_of!(NativeExit, status) as i32;
const EXIT_KIND: i32 = std::mem::offset_of!(NativeExit, kind) as i32;
const EXIT_TRAP_BODY: i32 = std::mem::offset_of!(NativeExit, trap_body) as i32;

const SLOT_UNINIT: i64 = 0;
const SLOT_INT: i64 = 1;
const SLOT_FLOAT: i64 = 2;
const SLOT_BOOL: i64 = 3;
const SLOT_UNIT: i64 = 4;
const SLOT_OBJECT: i64 = 5;
const SLOT_BORROWED: i64 = 6;
const SLOT_INT_LIST_OBJECT: i64 = 7;
const SLOT_INT_LIST_BORROWED: i64 = 8;
const SLOT_SHARED_INT_LIST_OBJECT: i64 = 9;
const SLOT_SHARED_INT_LIST_BORROWED: i64 = 10;
const SLOT_INT_MAP_OBJECT: i64 = 11;
const SLOT_SHARED_INT_MAP_OBJECT: i64 = 12;
const SLOT_INT_MAP_BORROWED: i64 = 13;
const SLOT_SHARED_INT_MAP_BORROWED: i64 = 14;
const SLOT_PACKED_OBJECT: i64 = 15;
const SLOT_SHARED_PACKED_OBJECT: i64 = 16;
const SLOT_PACKED_BORROWED: i64 = 17;
const SLOT_SHARED_PACKED_BORROWED: i64 = 18;
const SLOT_TREE_OBJECT: i64 = 19;
const SLOT_TREE_BORROWED: i64 = 20;
const SLOT_OPAQUE: i64 = 255;
const HELPER_SUCCESS: i32 = 0;
const HELPER_FALLBACK: i32 = 1;
const STRUCT_HELPER: &str = "wizzy_native_construct_struct";
const STRUCT_PROJECT_HELPER: &str = "wizzy_native_construct_project_struct";
const ENUM_HELPER: &str = "wizzy_native_construct_enum";
const AGGREGATE_PAIR_HELPER: &str = "wizzy_native_construct_aggregate_pair";
const TAKE_PROJECT_HELPER: &str = "wizzy_native_take_project";
const LIST_PUSH_HELPER: &str = "wizzy_native_list_push";
const CLONE_HELPER: &str = "wizzy_native_clone_object";
const LIST_READ_HELPER: &str = "wizzy_native_list_read";
const LIST_WRITE_HELPER: &str = "wizzy_native_list_write";
const LIST_NEW_HELPER: &str = "wizzy_native_list_new";
const MAP_NEW_HELPER: &str = "wizzy_native_map_new";
const MAP_READ_HELPER: &str = "wizzy_native_map_read";
const MAP_WRITE_HELPER: &str = "wizzy_native_map_write";
const IS_VARIANT_HELPER: &str = "wizzy_native_is_variant";
const RELEASE_HELPER: &str = "wizzy_native_release";
const CLOSURE_HELPER: &str = "wizzy_native_closure";
const SPAWN_HELPER: &str = "wizzy_native_spawn";
const ITER_LEN_HELPER: &str = "wizzy_native_iter_len";
const ITER_ELEM_HELPER: &str = "wizzy_native_iter_elem";
const TASK_JOIN_HELPER: &str = "wizzy_native_task_join";
const SUSPEND_CALL_HELPER: &str = "wizzy_native_suspend_call";
const RECORD_TRAP_HELPER: &str = "wizzy_native_record_trap";
const TREE_CONSTRUCT_HELPER: &str = "wizzy_native_tree_construct";
const STATUS_FINISHED: u32 = 0;
const STATUS_YIELDED: u32 = 1;
const STATUS_INVALID_PC: u32 = 2;
const STATUS_VM_FALLBACK: u32 = 3;
const NATIVE_MACHINE_DEPTH: u32 = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum NativeTrapKind {
    AddOverflow = 1,
    SubOverflow,
    MulOverflow,
    DivByZero,
    DivOverflow,
    RemByZero,
    NegOverflow,
    FloatAddOverflow,
    FloatSubOverflow,
    FloatMulOverflow,
    FloatDivOverflow,
    CallDepth,
}

impl NativeTrapKind {
    fn from_raw(raw: u32) -> Option<Self> {
        Some(match raw {
            1 => Self::AddOverflow,
            2 => Self::SubOverflow,
            3 => Self::MulOverflow,
            4 => Self::DivByZero,
            5 => Self::DivOverflow,
            6 => Self::RemByZero,
            7 => Self::NegOverflow,
            8 => Self::FloatAddOverflow,
            9 => Self::FloatSubOverflow,
            10 => Self::FloatMulOverflow,
            11 => Self::FloatDivOverflow,
            12 => Self::CallDepth,
            _ => return None,
        })
    }

    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::AddOverflow => "Int overflow in `+`",
            Self::SubOverflow => "Int overflow in `-`",
            Self::MulOverflow => "Int overflow in `*`",
            Self::DivByZero => "division by zero",
            Self::DivOverflow => "Int overflow in `/`",
            Self::RemByZero => "modulo by zero",
            Self::NegOverflow => "Int overflow in negation",
            Self::FloatAddOverflow => "Float overflow in `+`",
            Self::FloatSubOverflow => "Float overflow in `-`",
            Self::FloatMulOverflow => "Float overflow in `*`",
            Self::FloatDivOverflow => "Float overflow in `/`",
            Self::CallDepth => "call depth limit reached",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeTrap {
    pub body: BodyId,
    pub pc: u32,
    pub kind: NativeTrapKind,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NativeOutcome {
    Returned(NativeValue),
    Trapped(NativeTrap),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NativeValue {
    Int(i64),
    Float(f64),
    Bool(bool),
    Unit,
}

impl NativeValue {
    fn kind(self) -> ScalarKind {
        match self {
            NativeValue::Int(_) => ScalarKind::Int,
            NativeValue::Float(_) => ScalarKind::Float,
            NativeValue::Bool(_) => ScalarKind::Bool,
            NativeValue::Unit => ScalarKind::Unit,
        }
    }

    fn bits(self) -> i64 {
        match self {
            NativeValue::Int(value) => value,
            NativeValue::Float(value) => value.to_bits() as i64,
            NativeValue::Bool(value) => i64::from(value),
            NativeValue::Unit => 0,
        }
    }
}

#[repr(C)]
#[derive(Default)]
struct NativeExit {
    value: i64,
    pc: u32,
    trap: u32,
    fuel: u32,
    status: u32,
    kind: u32,
    trap_body: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NativeView {
    data: *mut i64,
    len: u64,
    capacity: u64,
    dirty: u64,
    handle: u64,
}

impl Default for NativeView {
    fn default() -> Self {
        Self {
            data: std::ptr::null_mut(),
            len: 0,
            capacity: 0,
            dirty: 0,
            handle: 0,
        }
    }
}

#[derive(Clone, Default)]
struct NativeIntMapData {
    entries: Vec<(i64, i64)>,
    dense: Vec<Option<usize>>,
    sparse: HashMap<i64, usize>,
}

impl NativeIntMapData {
    fn get(&self, key: i64) -> Option<i64> {
        if let Ok(at) = usize::try_from(key)
            && self.entries.get(at).is_some_and(|entry| entry.0 == key)
        {
            return Some(self.entries[at].1);
        }
        let at = usize::try_from(key)
            .ok()
            .and_then(|key| self.dense.get(key))
            .copied()
            .flatten()
            .or_else(|| self.sparse.get(&key).copied())?;
        Some(self.entries[at].1)
    }

    fn insert(&mut self, key: i64, value: i64) {
        if let Ok(at) = usize::try_from(key)
            && self.entries.get(at).is_some_and(|entry| entry.0 == key)
        {
            self.entries[at].1 = value;
            return;
        }
        let existing = usize::try_from(key)
            .ok()
            .and_then(|key| self.dense.get(key))
            .copied()
            .flatten()
            .or_else(|| self.sparse.get(&key).copied());
        if let Some(at) = existing {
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

    /// The dense index only ever grows: shrinking it would discard the
    /// positions of larger keys already indexed.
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
        debug_assert!(len <= self.entries.capacity());
        if len > start {
            unsafe { self.entries.set_len(len) };
        }
        for at in start..len {
            let key = self.entries[at].0;
            if usize::try_from(key) == Ok(at) {
                continue;
            }
            let Ok(dense_key) = usize::try_from(key) else {
                self.sparse.insert(key, at);
                continue;
            };
            self.index_dense(dense_key, at);
        }
    }
}

#[derive(Clone)]
pub(crate) struct NativeIntMap {
    storage: Heap<WzMap>,
    data: Rc<NativeIntMapData>,
}

impl NativeIntMap {
    fn new() -> Self {
        Self {
            storage: Heap::new(WzMap::default()),
            data: Rc::new(NativeIntMapData::default()),
        }
    }

    fn get(&self, key: i64) -> Option<i64> {
        self.data.get(key)
    }

    fn insert(&mut self, key: i64, value: i64, capacity: usize) {
        debug_assert_eq!(self.storage.is_unique(), Rc::strong_count(&self.data) == 1);
        if !self.storage.is_unique() {
            self.storage = Heap::new(WzMap::default());
            crate::interp::heap::record_cow_clone();
        }
        let data = Rc::make_mut(&mut self.data);
        data.entries
            .reserve(capacity.saturating_sub(data.entries.len()));
        data.insert(key, value);
    }

    fn is_unique(&self) -> bool {
        self.storage.is_unique()
    }

    fn entries(&self) -> &[(i64, i64)] {
        &self.data.entries
    }

    fn entries_mut(&mut self) -> Option<&mut Vec<(i64, i64)>> {
        Rc::get_mut(&mut self.data).map(|data| &mut data.entries)
    }

    fn sync(&mut self, len: usize) {
        Rc::get_mut(&mut self.data)
            .expect("dirty native maps are unique")
            .sync_len(len);
    }

    fn into_map(self) -> Heap<WzMap> {
        let mut map = WzMap::default();
        for (key, value) in &self.data.entries {
            let key = MapKey::of(&GuestValue::Int(*key)).expect("Int is hashable");
            map.insert(key, GuestValue::Int(*value));
        }
        unsafe { self.storage.replace_confined_payload(map) };
        self.storage
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PackedKind {
    Struct(StructId),
    Enum(EnumId, u32),
}

#[derive(Clone, Copy)]
#[repr(C)]
struct PackedNode {
    tag: u32,
    id: u32,
    variant: u32,
    child: u32,
}

impl PackedNode {
    fn new(kind: PackedKind, child: Option<u32>) -> Self {
        let (tag, id, variant) = match kind {
            PackedKind::Struct(id) => (0, id.0, 0),
            PackedKind::Enum(id, variant) => (1, id.0, variant),
        };
        Self {
            tag,
            id,
            variant,
            child: child.unwrap_or(u32::MAX),
        }
    }

    fn kind(self) -> PackedKind {
        match self.tag {
            0 => PackedKind::Struct(StructId(self.id)),
            1 => PackedKind::Enum(EnumId(self.id), self.variant),
            _ => unreachable!("packed aggregate kind is valid"),
        }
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
    root: u32,
}

impl PackedAggregate {
    fn new(kind: PackedKind) -> Self {
        Self {
            storage: Rc::new(PackedStorage {
                nodes: vec![PackedNode::new(kind, None)],
            }),
            root: 0,
        }
    }

    fn from_value(value: GuestValue) -> Result<Self, GuestValue> {
        let mut cursor = &value;
        loop {
            let fields = match cursor {
                GuestValue::Struct { fields, .. } => fields,
                GuestValue::Enum { payload, .. } => payload,
                _ => return Err(value),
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
            let (kind, count) = match &cursor {
                GuestValue::Struct { id, fields } => (PackedKind::Struct(*id), fields.len()),
                GuestValue::Enum {
                    id,
                    variant,
                    payload,
                } => (PackedKind::Enum(*id, *variant), payload.len()),
                _ => unreachable!("validated packed aggregate chain"),
            };
            kinds.push(kind);
            if count == 0 {
                break;
            }
            cursor = take_field(cursor, 0);
        }
        let mut packed = Self::new(kinds.pop().expect("a packed chain has a leaf"));
        while let Some(kind) = kinds.pop() {
            packed = packed.wrap(kind);
        }
        Ok(packed)
    }

    fn wrap(self, kind: PackedKind) -> Self {
        self.wrap_many([kind])
    }

    fn wrap_many(self, kinds: impl IntoIterator<Item = PackedKind>) -> Self {
        let child = self.root;
        let mut storage = self.storage;
        if Rc::get_mut(&mut storage).is_none() {
            storage = Rc::new((*storage).clone());
        }
        let storage_mut = Rc::get_mut(&mut storage).expect("packed aggregate storage is unique");
        let mut root = child;
        for kind in kinds {
            let next = storage_mut.nodes.len() as u32;
            storage_mut.nodes.push(PackedNode::new(kind, Some(root)));
            root = next;
        }
        Self { storage, root }
    }

    fn take_field(self, field: usize) -> Option<Self> {
        (field == 0)
            .then(|| self.storage.nodes[self.root as usize].child())
            .flatten()
            .map(|root| Self {
                storage: self.storage,
                root,
            })
    }

    fn enum_tag(&self) -> Option<(EnumId, u32)> {
        match self.storage.nodes[self.root as usize].kind() {
            PackedKind::Enum(id, variant) => Some((id, variant)),
            PackedKind::Struct(_) => None,
        }
    }

    fn is_unique(&self) -> bool {
        Rc::strong_count(&self.storage) == 1
    }

    fn nodes(&self) -> &[PackedNode] {
        &self.storage.nodes
    }

    fn nodes_mut(&mut self) -> Option<&mut Vec<PackedNode>> {
        Rc::get_mut(&mut self.storage).map(|storage| &mut storage.nodes)
    }

    fn sync(&mut self, len: usize) {
        let nodes = self
            .nodes_mut()
            .expect("dirty packed aggregates are unique");
        debug_assert!(len <= nodes.capacity());
        if len > nodes.len() {
            unsafe { nodes.set_len(len) };
        }
        self.root = len.checked_sub(1).expect("a packed aggregate has a root") as u32;
    }

    fn into_value(self) -> GuestValue {
        let mut chain = Vec::new();
        let mut at = Some(self.root);
        while let Some(index) = at {
            let node = self.storage.nodes[index as usize];
            chain.push(node.kind());
            at = node.child();
        }
        let mut value = None;
        for kind in chain.into_iter().rev() {
            let fields = Heap::from_values(value.take().into_iter());
            value = Some(match kind {
                PackedKind::Struct(id) => GuestValue::Struct { id, fields },
                PackedKind::Enum(id, variant) => GuestValue::Enum {
                    id,
                    variant,
                    payload: fields,
                },
            });
        }
        value.expect("a packed aggregate has a root")
    }
}

#[derive(Clone, Copy)]
#[repr(C)]
struct TreeField {
    value: i64,
    tag: i64,
}

impl TreeField {
    fn scalar(value: NativeValue) -> Self {
        Self {
            value: value.bits(),
            tag: value.kind().tag(),
        }
    }

    fn aggregate(handle: i64) -> Self {
        Self {
            value: handle,
            tag: SLOT_TREE_OBJECT,
        }
    }

    fn scalar_value(self) -> Option<NativeValue> {
        ScalarKind::from_tag(self.tag).map(|kind| kind.decode(self.value))
    }

    fn aggregate_handle(self) -> Option<i64> {
        (self.tag == SLOT_TREE_OBJECT).then_some(self.value)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(C)]
struct TreeSchema {
    tag: u32,
    id: u32,
    variant: u32,
    fields: u32,
    nested: u32,
}

impl TreeSchema {
    fn new(kind: PackedKind, fields: u32, nested: Option<u32>) -> Self {
        let (tag, id, variant) = match kind {
            PackedKind::Struct(id) => (0, id.0, 0),
            PackedKind::Enum(id, variant) => (1, id.0, variant),
        };
        Self {
            tag,
            id,
            variant,
            fields,
            nested: nested.unwrap_or(u32::MAX),
        }
    }

    fn kind(self) -> PackedKind {
        match self.tag {
            0 => PackedKind::Struct(StructId(self.id)),
            1 => PackedKind::Enum(EnumId(self.id), self.variant),
            _ => unreachable!("tree aggregate kind is valid"),
        }
    }
}

#[derive(Default)]
struct TreeStorage {
    fields: Vec<i64>,
}

#[repr(C)]
struct TreeView {
    fields: *mut i64,
    field_len: u64,
    field_capacity: u64,
    schemas: *const TreeSchema,
    schema_len: u64,
    enabled: u64,
}

#[derive(Clone)]
pub(crate) struct TreeAggregate {
    storage: Rc<RefCell<TreeStorage>>,
    schemas: Rc<[TreeSchema]>,
    schema_tags: Rc<[Vec<u8>]>,
    handle: i64,
}

impl TreeAggregate {
    fn encode_handle(root: u32, schema: u32) -> i64 {
        ((u64::from(schema) << 32) | u64::from(root)) as i64
    }

    fn decode_handle(handle: i64) -> (u32, u32) {
        (handle as u32, (handle as u64 >> 32) as u32)
    }

    fn simple_schema(schemas: &[TreeSchema], kind: PackedKind, fields: u32) -> Option<u32> {
        let expected = TreeSchema::new(kind, fields, None);
        schemas
            .iter()
            .position(|schema| *schema == expected)
            .and_then(|schema| u32::try_from(schema).ok())
    }

    fn storage_schema(schemas: &[TreeSchema], mut schema: u32) -> Option<u32> {
        loop {
            let value = schemas.get(schema as usize)?;
            if value.nested == u32::MAX {
                return Some(schema);
            }
            schema = value.nested;
        }
    }

    fn append(
        storage: Rc<RefCell<TreeStorage>>,
        schemas: Rc<[TreeSchema]>,
        schema_tags: Rc<[Vec<u8>]>,
        schema: u32,
        fields: impl IntoIterator<Item = TreeField>,
    ) -> Self {
        let mut data = storage.borrow_mut();
        let start = data.fields.len() as u32;
        for field in fields {
            data.fields.push(field.value);
        }
        let root = if data.fields.len() as u32 == start {
            u32::MAX
        } else {
            start
        };
        drop(data);
        Self {
            storage,
            schemas,
            schema_tags,
            handle: Self::encode_handle(root, schema),
        }
    }

    fn import_packed(
        storage: Rc<RefCell<TreeStorage>>,
        schemas: Rc<[TreeSchema]>,
        schema_tags: Rc<[Vec<u8>]>,
        value: PackedAggregate,
    ) -> Option<Self> {
        let mut chain = Vec::new();
        let mut at = Some(value.root);
        while let Some(index) = at {
            let node = value.storage.nodes[index as usize];
            chain.push(node.kind());
            at = node.child();
        }
        let mut root: Option<Self> = None;
        for kind in chain.into_iter().rev() {
            let schema = Self::simple_schema(&schemas, kind, u32::from(root.is_some()))?;
            root = Some(Self::append(
                storage.clone(),
                schemas.clone(),
                schema_tags.clone(),
                schema,
                root.into_iter()
                    .map(|value| TreeField::aggregate(value.handle)),
            ));
        }
        root
    }

    fn import_tree(
        storage: Rc<RefCell<TreeStorage>>,
        schemas: Rc<[TreeSchema]>,
        schema_tags: Rc<[Vec<u8>]>,
        value: Self,
    ) -> Option<Self> {
        if Rc::ptr_eq(&storage, &value.storage)
            && Rc::ptr_eq(&schemas, &value.schemas)
            && Rc::ptr_eq(&schema_tags, &value.schema_tags)
        {
            return Some(value);
        }
        let (_, source_schema) = Self::decode_handle(value.handle);
        if value
            .schemas
            .get(source_schema as usize)
            .is_some_and(|schema| schema.nested != u32::MAX)
        {
            return Self::import_value(storage, schemas, schema_tags, value.into_value());
        }
        fn copy_node(
            source: &TreeStorage,
            source_schemas: &[TreeSchema],
            source_schema_tags: &[Vec<u8>],
            storage: &Rc<RefCell<TreeStorage>>,
            schemas: &Rc<[TreeSchema]>,
            schema_tags: &Rc<[Vec<u8>]>,
            handle: i64,
        ) -> Option<TreeAggregate> {
            let (root, source_schema_id) = TreeAggregate::decode_handle(handle);
            let source_schema = source_schemas.get(source_schema_id as usize)?;
            let kind = source_schema.kind();
            let schema = TreeAggregate::simple_schema(schemas, kind, source_schema.fields)?;
            if root == u32::MAX {
                return Some(TreeAggregate::append(
                    storage.clone(),
                    schemas.clone(),
                    schema_tags.clone(),
                    schema,
                    std::iter::empty(),
                ));
            }
            let fields = (0..source_schema.fields)
                .map(|offset| {
                    let at = root as usize + offset as usize;
                    let field = TreeField {
                        value: source.fields[at],
                        tag: i64::from(
                            source_schema_tags[source_schema_id as usize][offset as usize],
                        ),
                    };
                    field.scalar_value().map_or_else(
                        || {
                            copy_node(
                                source,
                                source_schemas,
                                source_schema_tags,
                                storage,
                                schemas,
                                schema_tags,
                                field.aggregate_handle()?,
                            )
                            .map(|value| TreeField::aggregate(value.handle))
                        },
                        |value| Some(TreeField::scalar(value)),
                    )
                })
                .collect::<Option<Vec<_>>>()?;
            Some(TreeAggregate::append(
                storage.clone(),
                schemas.clone(),
                schema_tags.clone(),
                schema,
                fields,
            ))
        }
        let source = value.storage.borrow();
        copy_node(
            &source,
            &value.schemas,
            &value.schema_tags,
            &storage,
            &schemas,
            &schema_tags,
            value.handle,
        )
    }

    fn import_value(
        storage: Rc<RefCell<TreeStorage>>,
        schemas: Rc<[TreeSchema]>,
        schema_tags: Rc<[Vec<u8>]>,
        value: GuestValue,
    ) -> Option<Self> {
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
        let fields = fields
            .into_iter()
            .map(|field| {
                scalar_ref(&field).map(TreeField::scalar).or_else(|| {
                    Self::import_value(storage.clone(), schemas.clone(), schema_tags.clone(), field)
                        .map(|value| TreeField::aggregate(value.handle))
                })
            })
            .collect::<Option<Vec<_>>>()?;
        let schema = Self::simple_schema(&schemas, kind, fields.len() as u32)?;
        Some(Self::append(storage, schemas, schema_tags, schema, fields))
    }

    fn take_field(self, field: usize) -> Option<NativeOwned> {
        let (root, schema_id) = Self::decode_handle(self.handle);
        let schema = *self.schemas.get(schema_id as usize)?;
        if schema.nested != u32::MAX {
            return (field == 0).then(|| {
                NativeOwned::Object(NativeObject::Tree(Self {
                    storage: self.storage,
                    schemas: self.schemas,
                    schema_tags: self.schema_tags,
                    handle: Self::encode_handle(root, schema.nested),
                }))
            });
        }
        let value = {
            let storage = self.storage.borrow();
            (field < schema.fields as usize).then(|| {
                let at = root as usize + field;
                TreeField {
                    value: storage.fields[at],
                    tag: i64::from(self.schema_tags[schema_id as usize][field]),
                }
            })?
        };
        value.scalar_value().map_or_else(
            || {
                Some(NativeOwned::Object(NativeObject::Tree(Self {
                    storage: self.storage,
                    schemas: self.schemas,
                    schema_tags: self.schema_tags,
                    handle: value.aggregate_handle()?,
                })))
            },
            |value| Some(NativeOwned::Scalar(value)),
        )
    }

    fn enum_tag(&self) -> Option<(EnumId, u32)> {
        let (_, schema) = Self::decode_handle(self.handle);
        match self.schemas.get(schema as usize)?.kind() {
            PackedKind::Enum(id, variant) => Some((id, variant)),
            PackedKind::Struct(_) => None,
        }
    }

    fn into_value(self) -> GuestValue {
        fn materialize(
            storage: &TreeStorage,
            schemas: &[TreeSchema],
            schema_tags: &[Vec<u8>],
            handle: i64,
        ) -> GuestValue {
            let (root, schema_id) = TreeAggregate::decode_handle(handle);
            let schema = schemas[schema_id as usize];
            let fields = if schema.nested != u32::MAX {
                Heap::from_values(std::iter::once(materialize(
                    storage,
                    schemas,
                    schema_tags,
                    TreeAggregate::encode_handle(root, schema.nested),
                )))
            } else if root == u32::MAX {
                Heap::from_values(std::iter::empty())
            } else {
                Heap::from_values((0..schema.fields).map(|offset| {
                    let at = root as usize + offset as usize;
                    let field = TreeField {
                        value: storage.fields[at],
                        tag: i64::from(schema_tags[schema_id as usize][offset as usize]),
                    };
                    field.scalar_value().map_or_else(
                        || {
                            materialize(
                                storage,
                                schemas,
                                schema_tags,
                                field.aggregate_handle().unwrap(),
                            )
                        },
                        native_value,
                    )
                }))
            };
            match schema.kind() {
                PackedKind::Struct(id) => GuestValue::Struct { id, fields },
                PackedKind::Enum(id, variant) => GuestValue::Enum {
                    id,
                    variant,
                    payload: fields,
                },
            }
        }
        materialize(
            &self.storage.borrow(),
            &self.schemas,
            &self.schema_tags,
            self.handle,
        )
    }
}

#[derive(Clone)]
struct ScalarClosurePlan {
    body: BodyId,
    module: ModuleId,
    site: ClosureId,
    captures: Vec<(Reg, bool, ScalarKind)>,
}

#[derive(Clone)]
pub(crate) struct NativeScalarClosure {
    plan: Rc<ScalarClosurePlan>,
    captures: Vec<NativeValue>,
    materialized: Option<Heap<ClosureValue>>,
}

impl NativeScalarClosure {
    fn into_value(self) -> GuestValue {
        let closure = self.materialized.unwrap_or_else(|| {
            Heap::new(ClosureValue {
                module: self.plan.module,
                site: self.plan.site,
                captures: self
                    .captures
                    .iter()
                    .copied()
                    .map(|value| Capture::Snapshot(native_value(value)))
                    .collect(),
            })
        });
        GuestValue::Closure(closure)
    }
}

#[derive(Clone, Copy)]
enum NativeTaskState {
    Running(crate::interp::value::TaskKey),
    Done(NativeValue),
    Cancelled,
}

struct NativeTaskEntry {
    state: NativeTaskState,
    materialized: Option<Heap<RefCell<TaskResult>>>,
}

#[derive(Clone)]
pub(crate) struct NativeScalarTask {
    arena: Rc<RefCell<Vec<NativeTaskEntry>>>,
    index: usize,
}

pub(crate) enum NativeTaskStatus {
    Running,
    Done(NativeValue),
    Cancelled,
}

impl NativeScalarTask {
    fn new(arena: Rc<RefCell<Vec<NativeTaskEntry>>>) -> Self {
        let mut entries = arena.borrow_mut();
        let index = entries.len();
        entries.push(NativeTaskEntry {
            state: NativeTaskState::Cancelled,
            materialized: None,
        });
        drop(entries);
        Self { arena, index }
    }

    pub(crate) fn set_running(&self, key: crate::interp::value::TaskKey) {
        self.set_state(NativeTaskState::Running(key));
    }

    pub(crate) fn set_done(&self, value: NativeValue) {
        self.set_state(NativeTaskState::Done(value));
    }

    pub(crate) fn set_cancelled(&self) {
        self.set_state(NativeTaskState::Cancelled);
    }

    pub(crate) fn status(&self) -> NativeTaskStatus {
        match self.arena.borrow()[self.index].state {
            NativeTaskState::Running(_) => NativeTaskStatus::Running,
            NativeTaskState::Done(value) => NativeTaskStatus::Done(value),
            NativeTaskState::Cancelled => NativeTaskStatus::Cancelled,
        }
    }

    fn set_state(&self, state: NativeTaskState) {
        let mut entries = self.arena.borrow_mut();
        let entry = &mut entries[self.index];
        entry.state = state;
        if let Some(handle) = &entry.materialized {
            *handle.borrow_mut() = match state {
                NativeTaskState::Running(id) => TaskResult::Running(id),
                NativeTaskState::Done(value) => TaskResult::Done(native_value(value)),
                NativeTaskState::Cancelled => TaskResult::Cancelled,
            };
        }
    }

    fn into_value(self) -> GuestValue {
        let mut entries = self.arena.borrow_mut();
        let entry = &mut entries[self.index];
        let handle = entry.materialized.get_or_insert_with(|| {
            Heap::new(RefCell::new(match entry.state {
                NativeTaskState::Running(id) => TaskResult::Running(id),
                NativeTaskState::Done(value) => TaskResult::Done(native_value(value)),
                NativeTaskState::Cancelled => TaskResult::Cancelled,
            }))
        });
        GuestValue::Task(handle.clone())
    }
}

#[derive(Clone)]
pub(crate) struct NativeTaskList {
    storage: WzList,
    tasks: Rc<Vec<NativeScalarTask>>,
}

impl NativeTaskList {
    fn from_empty(list: NativeIntList) -> Option<Self> {
        (list.values().is_empty() && list.is_unique()).then(|| Self {
            storage: list.into_list(),
            tasks: Rc::new(Vec::new()),
        })
    }

    fn push(&mut self, task: NativeScalarTask) -> bool {
        Rc::make_mut(&mut self.tasks).push(task);
        true
    }

    fn len(&self) -> usize {
        self.tasks.len()
    }

    fn get(&self, index: usize) -> Option<NativeScalarTask> {
        self.tasks.get(index).cloned()
    }

    fn into_list(mut self) -> WzList {
        for task in self.tasks.iter().cloned() {
            self.storage.push(task.into_value());
        }
        self.storage
    }
}

pub(crate) enum NativePendingHandle {
    Heap(Heap<RefCell<TaskResult>>),
    Compact(NativeScalarTask),
}

pub(crate) struct NativePendingTask {
    pub body: BodyId,
    pub captures: Vec<NativeValue>,
    pub handle: NativePendingHandle,
    pub pc: u32,
}

#[derive(Clone)]
pub(crate) enum NativeObject {
    Guest(GuestValue),
    IntList(NativeIntList),
    IntMap(NativeIntMap),
    OptionalInt { id: EnumId, value: Option<i64> },
    Packed(PackedAggregate),
    Tree(TreeAggregate),
    ScalarClosure(NativeScalarClosure),
    ScalarTask(NativeScalarTask),
    TaskList(NativeTaskList),
}

pub(crate) enum NativeOwned {
    Scalar(NativeValue),
    Object(NativeObject),
}

struct NativeCallFrame {
    body: BodyId,
    registers: Vec<i64>,
    call_pc: u32,
    pc: u32,
    dst: Reg,
}

struct SuspendedCall {
    body: BodyId,
    registers: Vec<i64>,
    pc: u32,
}

pub(crate) struct NativeTrapFrame {
    pub body: BodyId,
    pub caller: BodyId,
    pub call_pc: u32,
}

impl NativeObject {
    fn from_value(value: GuestValue) -> Self {
        let GuestValue::List(list) = value else {
            return Self::Guest(value);
        };
        match NativeIntList::from_list(list) {
            Ok(list) => Self::IntList(list),
            Err(list) => Self::Guest(GuestValue::List(list)),
        }
    }

    fn view(&mut self) -> NativeView {
        match self {
            Self::IntList(list) => {
                let len = list.values().len();
                let (data, capacity) = match list.values_mut() {
                    Some(values) => (values.as_mut_ptr(), values.capacity()),
                    None => (list.values().as_ptr().cast_mut(), len),
                };
                NativeView {
                    data,
                    len: len as u64,
                    capacity: capacity as u64,
                    dirty: 0,
                    handle: 0,
                }
            }
            Self::IntMap(map) => {
                let len = map.entries().len();
                let (data, capacity) = match map.entries_mut() {
                    Some(entries) => (entries.as_mut_ptr().cast::<i64>(), entries.capacity()),
                    None => (map.entries().as_ptr().cast_mut().cast::<i64>(), len),
                };
                NativeView {
                    data,
                    len: len as u64,
                    capacity: capacity as u64,
                    dirty: 0,
                    handle: 0,
                }
            }
            Self::Packed(value) => {
                let len = value.nodes().len();
                let (data, capacity) = match value.nodes_mut() {
                    Some(nodes) => (nodes.as_mut_ptr().cast::<i64>(), nodes.capacity()),
                    None => (value.nodes().as_ptr().cast_mut().cast::<i64>(), len),
                };
                NativeView {
                    data,
                    len: len as u64,
                    capacity: capacity as u64,
                    dirty: 0,
                    handle: 0,
                }
            }
            Self::Guest(_)
            | Self::OptionalInt { .. }
            | Self::Tree(_)
            | Self::ScalarClosure(_)
            | Self::ScalarTask(_)
            | Self::TaskList(_) => NativeView::default(),
        }
    }

    fn sync(&mut self, view: NativeView) {
        match self {
            Self::Guest(_)
            | Self::OptionalInt { .. }
            | Self::Tree(_)
            | Self::ScalarClosure(_)
            | Self::ScalarTask(_)
            | Self::TaskList(_) => {}
            Self::IntList(list) if view.dirty != 0 => {
                let len = view.len as usize;
                let values = list.values_mut().expect("dirty native lists are unique");
                debug_assert!(len <= values.capacity());
                if len > values.len() {
                    // The JIT initializes each spare slot before advancing `view.len`.
                    unsafe { values.set_len(len) };
                }
            }
            Self::IntList(_) => {}
            Self::IntMap(map) if view.dirty != 0 => map.sync(view.len as usize),
            Self::IntMap(_) => {}
            Self::Packed(value) if view.dirty != 0 => value.sync(view.len as usize),
            Self::Packed(_) => {}
        }
    }

    fn into_value_with_view(mut self, view: NativeView) -> GuestValue {
        self.sync(view);
        match self {
            Self::Guest(value) => value,
            Self::IntList(list) => GuestValue::List(list.into_list()),
            Self::IntMap(map) => GuestValue::Map(map.into_map()),
            Self::OptionalInt { id, value } => GuestValue::Enum {
                id,
                variant: u32::from(value.is_none()),
                payload: Heap::from_values(value.into_iter().map(GuestValue::Int)),
            },
            Self::Packed(value) => value.into_value(),
            Self::Tree(value) => value.into_value(),
            Self::ScalarClosure(value) => value.into_value(),
            Self::ScalarTask(value) => value.into_value(),
            Self::TaskList(value) => GuestValue::List(value.into_list()),
        }
    }

    pub(crate) fn into_value(self) -> GuestValue {
        self.into_value_with_view(NativeView::default())
    }

    pub(crate) fn take_project(self, field: usize) -> Option<NativeOwned> {
        match self {
            Self::Guest(value) => {
                match &value {
                    GuestValue::Struct { fields, .. }
                    | GuestValue::Enum {
                        payload: fields, ..
                    } if field < fields.len() => {}
                    _ => return None,
                }
                let value = take_field(value, field);
                Some(match scalar_ref(&value) {
                    Some(value) => NativeOwned::Scalar(value),
                    None => NativeOwned::Object(Self::from_value(value)),
                })
            }
            Self::OptionalInt {
                value: Some(value), ..
            } if field == 0 => Some(NativeOwned::Scalar(NativeValue::Int(value))),
            Self::Packed(value) => value
                .take_field(field)
                .map(|value| NativeOwned::Object(Self::Packed(value))),
            Self::Tree(value) => value.take_field(field),
            Self::IntList(_)
            | Self::IntMap(_)
            | Self::OptionalInt { .. }
            | Self::ScalarClosure(_)
            | Self::ScalarTask(_)
            | Self::TaskList(_) => None,
        }
    }

    fn has_field(&self, field: usize) -> bool {
        match self {
            Self::Guest(GuestValue::Struct { fields, .. })
            | Self::Guest(GuestValue::Enum {
                payload: fields, ..
            }) => field < fields.len(),
            Self::OptionalInt { value: Some(_), .. } => field == 0,
            Self::Packed(value) => {
                field == 0 && value.storage.nodes[value.root as usize].child().is_some()
            }
            Self::Tree(value) => {
                let (_, schema) = TreeAggregate::decode_handle(value.handle);
                value.schemas.get(schema as usize).is_some_and(|schema| {
                    field
                        < if schema.nested == u32::MAX {
                            schema.fields as usize
                        } else {
                            1
                        }
                })
            }
            Self::Guest(_)
            | Self::IntList(_)
            | Self::IntMap(_)
            | Self::OptionalInt { .. }
            | Self::ScalarClosure(_)
            | Self::ScalarTask(_)
            | Self::TaskList(_) => false,
        }
    }

    pub(crate) fn enum_tag(&self) -> Option<(EnumId, u32)> {
        match self {
            Self::Guest(GuestValue::Enum { id, variant, .. }) => Some((*id, *variant)),
            Self::OptionalInt { id, value } => Some((*id, u32::from(value.is_none()))),
            Self::Packed(value) => value.enum_tag(),
            Self::Tree(value) => value.enum_tag(),
            Self::Guest(_)
            | Self::IntList(_)
            | Self::IntMap(_)
            | Self::ScalarClosure(_)
            | Self::ScalarTask(_)
            | Self::TaskList(_) => None,
        }
    }

    fn push_int(&mut self, view: NativeView, value: i64) -> bool {
        self.sync(view);
        let Self::IntList(list) = self else {
            return false;
        };
        list.push(value);
        true
    }

    fn int_list(&self) -> Option<&NativeIntList> {
        match self {
            Self::IntList(list) => Some(list),
            Self::Guest(_)
            | Self::IntMap(_)
            | Self::OptionalInt { .. }
            | Self::Packed(_)
            | Self::Tree(_)
            | Self::ScalarClosure(_)
            | Self::ScalarTask(_)
            | Self::TaskList(_) => None,
        }
    }

    fn int_map(&self) -> Option<&NativeIntMap> {
        match self {
            Self::IntMap(map) => Some(map),
            Self::Guest(_)
            | Self::IntList(_)
            | Self::OptionalInt { .. }
            | Self::Packed(_)
            | Self::Tree(_)
            | Self::ScalarClosure(_)
            | Self::ScalarTask(_)
            | Self::TaskList(_) => None,
        }
    }

    fn int_map_mut(&mut self) -> Option<&mut NativeIntMap> {
        match self {
            Self::IntMap(map) => Some(map),
            Self::Guest(_)
            | Self::IntList(_)
            | Self::OptionalInt { .. }
            | Self::Packed(_)
            | Self::Tree(_)
            | Self::ScalarClosure(_)
            | Self::ScalarTask(_)
            | Self::TaskList(_) => None,
        }
    }

    fn is_packed(&self) -> bool {
        matches!(self, Self::Packed(_))
    }

    fn slot_tag(&self) -> i64 {
        match self {
            Self::Guest(_)
            | Self::OptionalInt { .. }
            | Self::Tree(_)
            | Self::ScalarClosure(_)
            | Self::ScalarTask(_)
            | Self::TaskList(_) => SLOT_OBJECT,
            Self::Packed(value) if value.is_unique() => SLOT_PACKED_OBJECT,
            Self::Packed(_) => SLOT_SHARED_PACKED_OBJECT,
            Self::IntMap(map) if map.is_unique() => SLOT_INT_MAP_OBJECT,
            Self::IntMap(_) => SLOT_SHARED_INT_MAP_OBJECT,
            Self::IntList(list) if list.is_unique() => SLOT_INT_LIST_OBJECT,
            Self::IntList(_) => SLOT_SHARED_INT_LIST_OBJECT,
        }
    }
}

#[repr(C)]
pub(crate) struct NativeState {
    root_body: BodyId,
    body: BodyId,
    closure_plans: Rc<HashMap<(u32, u32), Rc<ScalarClosurePlan>>>,
    call_frames: Vec<NativeCallFrame>,
    register_pool: Vec<Vec<i64>>,
    suspend_insert: usize,
    suspending: bool,
    suspended_call: Option<SuspendedCall>,
    trap_frames: Vec<NativeTrapFrame>,
    task_arena: Rc<RefCell<Vec<NativeTaskEntry>>>,
    tree_schemas: Rc<[TreeSchema]>,
    tree_schema_tags: Rc<[Vec<u8>]>,
    tree_storage: Rc<RefCell<TreeStorage>>,
    tree_view: Box<TreeView>,
    _machine_registers: Vec<i64>,
    machine_base: *mut i64,
    machine_end: *mut i64,
    registers: Vec<i64>,
    objects: Vec<Option<NativeObject>>,
    /// Stable addresses for list pointers held by generated code.
    #[allow(clippy::vec_box)]
    views: Vec<Box<NativeView>>,
    free_objects: Vec<usize>,
    materialize_elided_allocations: bool,
    pending_tasks: Vec<NativePendingTask>,
    pc: u32,
}

const VIEW_DATA: i32 = std::mem::offset_of!(NativeView, data) as i32;
const VIEW_LEN: i32 = std::mem::offset_of!(NativeView, len) as i32;
const VIEW_CAPACITY: i32 = std::mem::offset_of!(NativeView, capacity) as i32;
const VIEW_DIRTY: i32 = std::mem::offset_of!(NativeView, dirty) as i32;
const STATE_TREE_VIEW: i32 = std::mem::offset_of!(NativeState, tree_view) as i32;
const STATE_MACHINE_BASE: i32 = std::mem::offset_of!(NativeState, machine_base) as i32;
const STATE_MACHINE_END: i32 = std::mem::offset_of!(NativeState, machine_end) as i32;
const TREE_FIELDS: i32 = std::mem::offset_of!(TreeView, fields) as i32;
const TREE_FIELD_LEN: i32 = std::mem::offset_of!(TreeView, field_len) as i32;
const TREE_FIELD_CAPACITY: i32 = std::mem::offset_of!(TreeView, field_capacity) as i32;
const TREE_ENABLED: i32 = std::mem::offset_of!(TreeView, enabled) as i32;

impl NativeState {
    fn new(
        body: BodyId,
        registers: u32,
        closure_plans: Rc<HashMap<(u32, u32), Rc<ScalarClosurePlan>>>,
        tree_schemas: Rc<[TreeSchema]>,
        tree_schema_tags: Rc<[Vec<u8>]>,
        machine_stride: u32,
    ) -> Self {
        let mut machine_registers =
            vec![0_i64; machine_stride as usize * (NATIVE_MACHINE_DEPTH as usize + 1)];
        let machine_base = machine_registers.as_mut_ptr();
        let machine_end = unsafe { machine_base.add(machine_registers.len()) };
        Self {
            root_body: body,
            body,
            closure_plans,
            call_frames: Vec::new(),
            register_pool: Vec::new(),
            suspend_insert: 0,
            suspending: false,
            suspended_call: None,
            trap_frames: Vec::new(),
            task_arena: Rc::new(RefCell::new(Vec::new())),
            tree_schemas: tree_schemas.clone(),
            tree_schema_tags,
            tree_storage: Rc::new(RefCell::new(TreeStorage::default())),
            tree_view: Box::new(TreeView {
                fields: std::ptr::null_mut(),
                field_len: 0,
                field_capacity: 0,
                schemas: tree_schemas.as_ptr(),
                schema_len: tree_schemas.len() as u64,
                enabled: u64::from(!crate::interp::heap::tracking()),
            }),
            _machine_registers: machine_registers,
            machine_base,
            machine_end,
            registers: vec![0_i64; registers as usize * 2],
            objects: Vec::new(),
            views: Vec::new(),
            free_objects: Vec::new(),
            materialize_elided_allocations: crate::interp::heap::tracking(),
            pending_tasks: Vec::new(),
            pc: 0,
        }
    }

    pub(crate) fn root_body(&self) -> BodyId {
        self.root_body
    }

    pub(crate) fn take_pending_tasks(&mut self) -> Vec<NativePendingTask> {
        std::mem::take(&mut self.pending_tasks)
    }

    pub(crate) fn pc(&self) -> u32 {
        self.call_frames
            .first()
            .map_or(self.pc, |frame| frame.call_pc)
    }

    pub(crate) fn set_pc(&mut self, pc: usize) {
        debug_assert!(self.call_frames.is_empty());
        self.pc = pc as u32;
    }

    pub(crate) fn write(&mut self, reg: Reg, value: NativeValue) {
        self.discard_object(reg);
        let at = reg as usize * 2;
        self.registers[at] = value.bits();
        self.registers[at + 1] = value.kind().tag();
    }

    pub(crate) fn read(&self, reg: Reg) -> Option<NativeValue> {
        let at = reg as usize * 2;
        ScalarKind::from_tag(self.registers[at + 1]).map(|kind| kind.decode(self.registers[at]))
    }

    pub(crate) fn can_own(value: &GuestValue) -> bool {
        fn unary_aggregate(mut value: &GuestValue) -> bool {
            loop {
                let fields = match value {
                    GuestValue::Struct { fields, .. } => fields,
                    GuestValue::Enum { payload, .. } => payload,
                    _ => return false,
                };
                match fields.len() {
                    0 => return true,
                    1 => value = &fields[0],
                    _ => return false,
                }
            }
        }

        (match value {
            GuestValue::List(values) => values
                .as_slice()
                .iter()
                .all(|value| matches!(value, GuestValue::Int(_))),
            GuestValue::Struct { fields, .. } => fields.iter().all(guest_scalar),
            GuestValue::Enum { .. } => unary_aggregate(value),
            _ => false,
        }) || unary_aggregate(value)
    }

    pub(crate) fn opaque(&self, reg: Reg) -> bool {
        self.registers[reg as usize * 2 + 1] == SLOT_OPAQUE
    }

    pub(crate) fn owned(&self, reg: Reg) -> bool {
        matches!(
            self.registers[reg as usize * 2 + 1],
            SLOT_OBJECT
                | SLOT_INT_LIST_OBJECT
                | SLOT_SHARED_INT_LIST_OBJECT
                | SLOT_INT_MAP_OBJECT
                | SLOT_SHARED_INT_MAP_OBJECT
                | SLOT_PACKED_OBJECT
                | SLOT_SHARED_PACKED_OBJECT
                | SLOT_TREE_OBJECT
        )
    }

    pub(crate) fn borrowed(&self, reg: Reg) -> bool {
        matches!(
            self.registers[reg as usize * 2 + 1],
            SLOT_BORROWED
                | SLOT_INT_LIST_BORROWED
                | SLOT_SHARED_INT_LIST_BORROWED
                | SLOT_INT_MAP_BORROWED
                | SLOT_SHARED_INT_MAP_BORROWED
                | SLOT_PACKED_BORROWED
                | SLOT_SHARED_PACKED_BORROWED
                | SLOT_TREE_BORROWED
        )
    }

    pub(crate) fn borrow_owner(&self, reg: Reg) -> Option<Reg> {
        if !self.borrowed(reg) {
            return None;
        }
        let handle = self.registers[reg as usize * 2];
        let (slots, _) = self.registers.as_chunks::<2>();
        slots
            .iter()
            .position(|slot| {
                matches!(
                    slot[1],
                    SLOT_OBJECT
                        | SLOT_INT_LIST_OBJECT
                        | SLOT_SHARED_INT_LIST_OBJECT
                        | SLOT_INT_MAP_OBJECT
                        | SLOT_SHARED_INT_MAP_OBJECT
                        | SLOT_PACKED_OBJECT
                        | SLOT_SHARED_PACKED_OBJECT
                        | SLOT_TREE_OBJECT
                ) && slot[0] == handle
            })
            .map(|reg| reg as Reg)
    }

    pub(crate) fn mark_opaque(&mut self, reg: Reg) {
        self.discard_object(reg);
        self.registers[reg as usize * 2 + 1] = SLOT_OPAQUE;
    }

    pub(crate) fn write_owned(&mut self, reg: Reg, value: GuestValue) {
        let object = if self.materialize_elided_allocations {
            NativeObject::from_value(value)
        } else {
            match PackedAggregate::from_value(value) {
                Ok(value) => NativeObject::Packed(value),
                Err(value) => NativeObject::from_value(value),
            }
        };
        self.write_native_object(reg, object);
    }

    pub(crate) fn write_borrowed(&mut self, reg: Reg, owner: Reg) -> bool {
        if !self.owned(owner) {
            return false;
        }
        let handle = self.registers[owner as usize * 2];
        let owner_tag = self.registers[owner as usize * 2 + 1];
        let at = reg as usize * 2;
        self.registers[at] = handle;
        self.registers[at + 1] = match owner_tag {
            SLOT_INT_LIST_OBJECT => SLOT_INT_LIST_BORROWED,
            SLOT_SHARED_INT_LIST_OBJECT => SLOT_SHARED_INT_LIST_BORROWED,
            SLOT_INT_MAP_OBJECT => SLOT_INT_MAP_BORROWED,
            SLOT_SHARED_INT_MAP_OBJECT => SLOT_SHARED_INT_MAP_BORROWED,
            SLOT_PACKED_OBJECT => SLOT_PACKED_BORROWED,
            SLOT_SHARED_PACKED_OBJECT => SLOT_SHARED_PACKED_BORROWED,
            SLOT_TREE_OBJECT => SLOT_TREE_BORROWED,
            _ => SLOT_BORROWED,
        };
        true
    }

    pub(crate) fn clear_all(&mut self) {
        while let Some(frame) = self.call_frames.pop() {
            let child = std::mem::replace(&mut self.registers, frame.registers);
            self.register_pool.push(child);
        }
        self.body = self.root_body;
        self.suspend_insert = 0;
        self.suspending = false;
        self.suspended_call = None;
        self.trap_frames.clear();
        self.objects.clear();
        self.views.clear();
        self.free_objects.clear();
        self.sync_tree_storage();
        {
            let mut tree = self.tree_storage.borrow_mut();
            tree.fields.clear();
        }
        self.refresh_tree_view();
        for slot in self.registers.as_chunks_mut::<2>().0.iter_mut() {
            slot[1] = SLOT_UNINIT;
        }
    }

    pub(crate) fn take_owned(&mut self, reg: Reg) -> Option<GuestValue> {
        self.take_native_object(reg).map(NativeObject::into_value)
    }

    pub(crate) fn take_native_object(&mut self, reg: Reg) -> Option<NativeObject> {
        if self.registers[reg as usize * 2 + 1] == SLOT_TREE_OBJECT {
            let handle = self.registers[reg as usize * 2];
            self.registers[reg as usize * 2 + 1] = SLOT_UNINIT;
            self.sync_tree_storage();
            return Some(NativeObject::Tree(TreeAggregate {
                storage: self.tree_storage.clone(),
                schemas: self.tree_schemas.clone(),
                schema_tags: self.tree_schema_tags.clone(),
                handle,
            }));
        }
        let (mut object, view) = self.take_object(reg)?;
        object.sync(view);
        Some(object)
    }

    fn take_object(&mut self, reg: Reg) -> Option<(NativeObject, NativeView)> {
        if !self.owned(reg) {
            return None;
        }
        let at = reg as usize * 2;
        let handle = self.object_handle(reg)?;
        let object = self.objects.get_mut(handle)?.take()?;
        let view = std::mem::take(self.views.get_mut(handle)?.as_mut());
        self.free_objects.push(handle);
        self.registers[at + 1] = SLOT_UNINIT;
        Some((object, view))
    }

    fn object_handle(&self, reg: Reg) -> Option<usize> {
        if !self.owned(reg) && !self.borrowed(reg) {
            return None;
        }
        let at = reg as usize * 2;
        if matches!(
            self.registers[at + 1],
            SLOT_TREE_OBJECT | SLOT_TREE_BORROWED
        ) {
            return None;
        }
        if matches!(
            self.registers[at + 1],
            SLOT_INT_LIST_OBJECT
                | SLOT_INT_LIST_BORROWED
                | SLOT_SHARED_INT_LIST_OBJECT
                | SLOT_SHARED_INT_LIST_BORROWED
                | SLOT_INT_MAP_OBJECT
                | SLOT_SHARED_INT_MAP_OBJECT
                | SLOT_INT_MAP_BORROWED
                | SLOT_SHARED_INT_MAP_BORROWED
                | SLOT_PACKED_OBJECT
                | SLOT_SHARED_PACKED_OBJECT
                | SLOT_TREE_OBJECT
                | SLOT_PACKED_BORROWED
                | SLOT_SHARED_PACKED_BORROWED
        ) {
            let view = self.registers[at] as usize as *const NativeView;
            // Specialized list slots carry a stable boxed view pointer.
            let view = unsafe { view.as_ref() }?;
            usize::try_from(view.handle).ok()
        } else {
            usize::try_from(self.registers[at]).ok()
        }
    }

    fn write_object(&mut self, reg: Reg, value: GuestValue) {
        self.write_native_object(reg, NativeObject::from_value(value));
    }

    pub(crate) fn write_native_object(&mut self, reg: Reg, object: NativeObject) {
        self.discard_object(reg);
        let (value, tag) = self.insert_native_object(object);
        let at = reg as usize * 2;
        self.registers[at] = value;
        self.registers[at + 1] = tag;
    }

    fn insert_native_object(&mut self, object: NativeObject) -> (i64, i64) {
        if let NativeObject::Tree(value) = &object
            && Rc::ptr_eq(&value.storage, &self.tree_storage)
            && Rc::ptr_eq(&value.schemas, &self.tree_schemas)
            && Rc::ptr_eq(&value.schema_tags, &self.tree_schema_tags)
        {
            return (value.handle, SLOT_TREE_OBJECT);
        }
        let tag = object.slot_tag();
        let handle = match self.free_objects.pop() {
            Some(handle) => {
                self.objects[handle] = Some(object);
                handle
            }
            None => {
                let handle = self.objects.len();
                self.objects.push(Some(object));
                handle
            }
        };
        let mut view = self.objects[handle]
            .as_mut()
            .map(NativeObject::view)
            .unwrap_or_default();
        view.handle = handle as u64;
        if let Some(slot) = self.views.get_mut(handle) {
            **slot = view;
        } else {
            self.views.push(Box::new(view));
        }
        let value = if matches!(
            tag,
            SLOT_INT_LIST_OBJECT
                | SLOT_SHARED_INT_LIST_OBJECT
                | SLOT_INT_MAP_OBJECT
                | SLOT_SHARED_INT_MAP_OBJECT
                | SLOT_PACKED_OBJECT
                | SLOT_SHARED_PACKED_OBJECT
        ) {
            self.views[handle].as_mut() as *mut NativeView as usize as i64
        } else {
            handle as i64
        };
        (value, tag)
    }

    fn discard_object(&mut self, reg: Reg) {
        if self.registers[reg as usize * 2 + 1] == SLOT_TREE_OBJECT {
            self.registers[reg as usize * 2 + 1] = SLOT_UNINIT;
            return;
        }
        if self.owned(reg) {
            drop(self.take_object(reg));
        }
    }

    fn clear_scalar(&mut self, reg: Reg) {
        debug_assert!(self.read(reg).is_some());
        self.registers[reg as usize * 2 + 1] = SLOT_UNINIT;
    }

    fn clear_register(&mut self, reg: Reg) {
        self.discard_object(reg);
        self.registers[reg as usize * 2 + 1] = SLOT_UNINIT;
    }

    fn register_count(&self) -> usize {
        self.registers.len() / 2
    }

    fn move_owned(&mut self, dst: Reg, src: Reg) -> bool {
        if dst == src {
            return self.owned(src);
        }
        if !self.owned(src) {
            return false;
        }
        self.discard_object(dst);
        let src_at = src as usize * 2;
        let dst_at = dst as usize * 2;
        self.registers[dst_at] = self.registers[src_at];
        self.registers[dst_at + 1] = self.registers[src_at + 1];
        self.registers[src_at + 1] = SLOT_UNINIT;
        true
    }

    fn refresh_view(&mut self, handle: usize) {
        let mut view = self.objects[handle]
            .as_mut()
            .map(NativeObject::view)
            .unwrap_or_default();
        view.handle = handle as u64;
        *self.views[handle] = view;
    }

    fn sync_object(&mut self, handle: usize) -> bool {
        let Some(object) = self.objects.get_mut(handle).and_then(Option::as_mut) else {
            return false;
        };
        object.sync(*self.views[handle]);
        self.refresh_view(handle);
        true
    }

    fn retag_int_list(&mut self, handle: usize) {
        let Some(object) = self.objects[handle].as_ref() else {
            return;
        };
        let Some(list) = object.int_list() else {
            return;
        };
        let (owned, borrowed) = if list.is_unique() {
            (SLOT_INT_LIST_OBJECT, SLOT_INT_LIST_BORROWED)
        } else {
            (SLOT_SHARED_INT_LIST_OBJECT, SLOT_SHARED_INT_LIST_BORROWED)
        };
        let view = self.views[handle].as_mut() as *mut NativeView as usize as i64;
        for slot in self.registers.as_chunks_mut::<2>().0.iter_mut() {
            if slot[0] != view {
                continue;
            }
            slot[1] = match slot[1] {
                SLOT_INT_LIST_OBJECT | SLOT_SHARED_INT_LIST_OBJECT => owned,
                SLOT_INT_LIST_BORROWED | SLOT_SHARED_INT_LIST_BORROWED => borrowed,
                tag => tag,
            };
        }
    }

    fn retag_int_map(&mut self, handle: usize) {
        let Some(object) = self.objects[handle].as_ref() else {
            return;
        };
        let Some(map) = object.int_map() else {
            return;
        };
        let (owned, borrowed) = if map.is_unique() {
            (SLOT_INT_MAP_OBJECT, SLOT_INT_MAP_BORROWED)
        } else {
            (SLOT_SHARED_INT_MAP_OBJECT, SLOT_SHARED_INT_MAP_BORROWED)
        };
        let view = self.views[handle].as_mut() as *mut NativeView as usize as i64;
        for slot in self.registers.as_chunks_mut::<2>().0.iter_mut() {
            if slot[0] != view {
                continue;
            }
            slot[1] = match slot[1] {
                SLOT_INT_MAP_OBJECT | SLOT_SHARED_INT_MAP_OBJECT => owned,
                SLOT_INT_MAP_BORROWED | SLOT_SHARED_INT_MAP_BORROWED => borrowed,
                tag => tag,
            };
        }
    }

    fn retag_packed(&mut self, handle: usize) {
        let Some(NativeObject::Packed(value)) = self.objects[handle].as_ref() else {
            return;
        };
        let (owned, borrowed) = if value.is_unique() {
            (SLOT_PACKED_OBJECT, SLOT_PACKED_BORROWED)
        } else {
            (SLOT_SHARED_PACKED_OBJECT, SLOT_SHARED_PACKED_BORROWED)
        };
        let view = self.views[handle].as_mut() as *mut NativeView as usize as i64;
        for slot in self.registers.as_chunks_mut::<2>().0.iter_mut() {
            if slot[0] != view {
                continue;
            }
            slot[1] = match slot[1] {
                SLOT_PACKED_OBJECT | SLOT_SHARED_PACKED_OBJECT => owned,
                SLOT_PACKED_BORROWED | SLOT_SHARED_PACKED_BORROWED => borrowed,
                tag => tag,
            };
        }
    }

    fn clone_object(&mut self, dst: Reg, src: Reg) -> bool {
        if let Some(value) = self.read(src) {
            self.write(dst, value);
            return true;
        }
        if matches!(
            self.registers[src as usize * 2 + 1],
            SLOT_TREE_OBJECT | SLOT_TREE_BORROWED
        ) {
            self.discard_object(dst);
            let src_at = src as usize * 2;
            let dst_at = dst as usize * 2;
            self.registers[dst_at] = self.registers[src_at];
            self.registers[dst_at + 1] = SLOT_TREE_OBJECT;
            return true;
        }
        let Some(handle) = self.object_handle(src) else {
            return false;
        };
        let view = *self.views[handle];
        let Some(object) = self.objects[handle].as_mut() else {
            return false;
        };
        object.sync(view);
        let cloned = object.clone();
        self.refresh_view(handle);
        self.write_native_object(dst, cloned);
        if self.objects.get(handle).is_some_and(Option::is_some) {
            self.refresh_view(handle);
            self.retag_int_list(handle);
            self.retag_int_map(handle);
            self.retag_packed(handle);
        }
        true
    }

    fn can_tree_field(&self, reg: Reg) -> bool {
        if self.read(reg).is_some() {
            return true;
        }
        if matches!(
            self.registers[reg as usize * 2 + 1],
            SLOT_TREE_OBJECT | SLOT_TREE_BORROWED
        ) {
            return true;
        }
        self.object_handle(reg)
            .and_then(|handle| self.objects[handle].as_ref())
            .is_some_and(|object| {
                matches!(
                    object,
                    NativeObject::Packed(_)
                        | NativeObject::Tree(_)
                        | NativeObject::Guest(GuestValue::Struct { .. })
                        | NativeObject::Guest(GuestValue::Enum { .. })
                )
            })
    }

    fn take_tree_field(&mut self, reg: Reg) -> Option<TreeField> {
        if let Some(value) = self.read(reg) {
            self.clear_scalar(reg);
            return Some(TreeField::scalar(value));
        }
        if matches!(
            self.registers[reg as usize * 2 + 1],
            SLOT_TREE_OBJECT | SLOT_TREE_BORROWED
        ) {
            let handle = self.registers[reg as usize * 2];
            self.registers[reg as usize * 2 + 1] = SLOT_UNINIT;
            return Some(TreeField::aggregate(handle));
        }
        let aggregate = match self.take_native_object(reg)? {
            NativeObject::Packed(value) => TreeAggregate::import_packed(
                self.tree_storage.clone(),
                self.tree_schemas.clone(),
                self.tree_schema_tags.clone(),
                value,
            )?,
            NativeObject::Tree(value) => TreeAggregate::import_tree(
                self.tree_storage.clone(),
                self.tree_schemas.clone(),
                self.tree_schema_tags.clone(),
                value,
            )?,
            NativeObject::Guest(value) => TreeAggregate::import_value(
                self.tree_storage.clone(),
                self.tree_schemas.clone(),
                self.tree_schema_tags.clone(),
                value,
            )?,
            _ => return None,
        };
        Some(TreeField::aggregate(aggregate.handle))
    }

    fn construct_tree(&mut self, dst: Reg, start: Reg, count: u32, kind: PackedKind) -> bool {
        self.sync_tree_storage();
        let Some(end) = start.checked_add(count) else {
            return false;
        };
        if (start..end).any(|reg| !self.can_tree_field(reg)) {
            return false;
        }
        let fields = (start..end)
            .map(|reg| {
                self.take_tree_field(reg)
                    .expect("validated aggregate field")
            })
            .collect::<Vec<_>>();
        let Some(schema) = TreeAggregate::simple_schema(&self.tree_schemas, kind, count) else {
            return false;
        };
        let value = TreeAggregate::append(
            self.tree_storage.clone(),
            self.tree_schemas.clone(),
            self.tree_schema_tags.clone(),
            schema,
            fields,
        );
        self.refresh_tree_view();
        self.discard_object(dst);
        let at = dst as usize * 2;
        self.registers[at] = value.handle;
        self.registers[at + 1] = SLOT_TREE_OBJECT;
        true
    }

    fn refresh_tree_view(&mut self) {
        let tree = self.tree_storage.borrow();
        self.tree_view.fields = tree.fields.as_ptr().cast_mut();
        self.tree_view.field_len = tree.fields.len() as u64;
        self.tree_view.field_capacity = tree.fields.capacity() as u64;
    }

    fn sync_tree_storage(&mut self) {
        let mut tree = self.tree_storage.borrow_mut();
        if tree.fields.len() as u64 == self.tree_view.field_len {
            return;
        }
        debug_assert_eq!(tree.fields.as_ptr(), self.tree_view.fields);
        debug_assert!(self.tree_view.field_len <= self.tree_view.field_capacity);
        unsafe {
            tree.fields.set_len(self.tree_view.field_len as usize);
        }
    }

    fn finish_call(&mut self, value: i64, tag: i64) -> bool {
        let Some(frame) = self.call_frames.pop() else {
            return false;
        };
        let (slots, _) = self.registers.as_chunks_mut::<2>();
        if let Some(slot) = slots
            .iter_mut()
            .find(|slot| slot[0] == value && slot[1] == tag)
        {
            slot[1] = SLOT_UNINIT;
        }
        let (slots, _) = self.registers.as_chunks::<2>();
        if slots.iter().any(|slot| slot[1] != SLOT_UNINIT) {
            for reg in 0..self.register_count() as Reg {
                self.clear_register(reg);
            }
        }
        let child = std::mem::replace(&mut self.registers, frame.registers);
        self.register_pool.push(child);
        self.body = frame.body;
        self.pc = frame.pc;
        self.discard_object(frame.dst);
        let at = frame.dst as usize * 2;
        self.registers[at] = value;
        self.registers[at + 1] = tag;
        true
    }

    fn abandon_calls_for_vm_fallback(&mut self) {
        let mut frames = std::mem::take(&mut self.call_frames).into_iter();
        let Some(root) = frames.next() else {
            return;
        };
        let active = std::mem::replace(&mut self.registers, root.registers);
        self.register_pool.push(active);
        self.register_pool
            .extend(frames.map(|frame| frame.registers));
        self.body = root.body;
        self.pc = root.call_pc;
    }

    fn prepare_trap_frames(&mut self) {
        let active = self.body;
        let mut suspended = self
            .call_frames
            .iter()
            .enumerate()
            .map(|(index, frame)| NativeTrapFrame {
                body: self
                    .call_frames
                    .get(index + 1)
                    .map_or(active, |next| next.body),
                caller: frame.body,
                call_pc: frame.call_pc,
            })
            .collect::<Vec<_>>();
        suspended.append(&mut self.trap_frames);
        self.trap_frames = suspended;
    }

    pub(crate) fn take_trap_frames(&mut self) -> Vec<NativeTrapFrame> {
        std::mem::take(&mut self.trap_frames)
    }
}

unsafe extern "C" fn suspend_direct_call(
    state: *mut NativeState,
    parent_registers: *const i64,
    child_registers: *const i64,
    parent_register_count: u32,
    child_register_count: u32,
    parent_body: u32,
    child_body: u32,
    child_pc: u32,
    dst: u32,
    continuation: u32,
) -> i32 {
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if parent_registers.is_null()
        || child_registers.is_null()
        || state.call_frames.len() >= crate::interp::eval::MAX_CALL_DEPTH
    {
        return HELPER_FALLBACK;
    }
    let parent_len = parent_register_count as usize * 2;
    let child_len = child_register_count as usize * 2;
    let parent = unsafe { std::slice::from_raw_parts(parent_registers, parent_len) }.to_vec();
    if !state.suspending {
        let child = unsafe { std::slice::from_raw_parts(child_registers, child_len) }.to_vec();
        state.suspended_call = Some(SuspendedCall {
            body: BodyId(child_body),
            registers: child,
            pc: child_pc,
        });
        state.suspending = true;
    }
    if state.suspend_insert > state.call_frames.len() {
        return HELPER_FALLBACK;
    }
    state.call_frames.insert(
        state.suspend_insert,
        NativeCallFrame {
            body: BodyId(parent_body),
            registers: parent,
            call_pc: continuation.saturating_sub(1),
            pc: continuation,
            dst,
        },
    );
    HELPER_SUCCESS
}

unsafe extern "C" fn record_direct_trap(
    state: *mut NativeState,
    parent_body: u32,
    child_body: u32,
    call_pc: u32,
) -> i32 {
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    state.trap_frames.insert(
        0,
        NativeTrapFrame {
            body: BodyId(child_body),
            caller: BodyId(parent_body),
            call_pc,
        },
    );
    HELPER_SUCCESS
}

fn take_materialized_slot(
    state: &mut NativeState,
    registers: &mut [i64],
    reg: Reg,
) -> Option<GuestValue> {
    let at = reg as usize * 2;
    let value = registers[at];
    let tag = registers[at + 1];
    if let Some(kind) = ScalarKind::from_tag(tag) {
        registers[at + 1] = SLOT_UNINIT;
        return Some(native_value(kind.decode(value)));
    }
    if tag == SLOT_TREE_OBJECT {
        registers[at + 1] = SLOT_UNINIT;
        state.sync_tree_storage();
        return Some(
            TreeAggregate {
                storage: state.tree_storage.clone(),
                schemas: state.tree_schemas.clone(),
                schema_tags: state.tree_schema_tags.clone(),
                handle: value,
            }
            .into_value(),
        );
    }
    let handle = if matches!(
        tag,
        SLOT_INT_LIST_OBJECT
            | SLOT_SHARED_INT_LIST_OBJECT
            | SLOT_INT_MAP_OBJECT
            | SLOT_SHARED_INT_MAP_OBJECT
            | SLOT_PACKED_OBJECT
            | SLOT_SHARED_PACKED_OBJECT
    ) {
        let view = unsafe { (value as usize as *const NativeView).as_ref() }?;
        usize::try_from(view.handle).ok()?
    } else if tag == SLOT_OBJECT {
        usize::try_from(value).ok()?
    } else {
        return None;
    };
    let object = state.objects.get_mut(handle)?.take()?;
    let view = std::mem::take(state.views.get_mut(handle)?.as_mut());
    state.free_objects.push(handle);
    registers[at + 1] = SLOT_UNINIT;
    Some(object.into_value_with_view(view))
}

fn materialize_tree_construction(
    state: &mut NativeState,
    registers: &mut [i64],
    dst: Reg,
    start: Reg,
    count: u32,
    schema: u32,
) -> bool {
    let mut chain = Vec::new();
    let mut at = schema;
    loop {
        let Some(value) = state.tree_schemas.get(at as usize).copied() else {
            return false;
        };
        chain.push(value);
        if value.nested == u32::MAX {
            break;
        }
        at = value.nested;
    }
    let Some(storage) = chain.last().copied() else {
        return false;
    };
    if storage.fields != count {
        return false;
    }
    let Some(end) = start.checked_add(count) else {
        return false;
    };
    let Some(fields) = (start..end)
        .map(|reg| take_materialized_slot(state, registers, reg))
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    let construct = |schema: TreeSchema, fields: Vec<GuestValue>| {
        let fields = Heap::from_values(fields.into_iter());
        match schema.kind() {
            PackedKind::Struct(id) => GuestValue::Struct { id, fields },
            PackedKind::Enum(id, variant) => GuestValue::Enum {
                id,
                variant,
                payload: fields,
            },
        }
    };
    let mut value = construct(storage, fields);
    for wrapper in chain[..chain.len() - 1].iter().copied().rev() {
        value = construct(wrapper, vec![value]);
    }
    let dst_at = dst as usize * 2;
    if registers[dst_at + 1] != SLOT_UNINIT
        && take_materialized_slot(state, registers, dst).is_none()
    {
        return false;
    }
    let (value, tag) = state.insert_native_object(NativeObject::from_value(value));
    registers[dst_at] = value;
    registers[dst_at + 1] = tag;
    true
}

unsafe extern "C" fn construct_tree_at(
    state: *mut NativeState,
    registers: *mut i64,
    register_count: u32,
    dst: u32,
    start: u32,
    count: u32,
    schema: u32,
) -> i32 {
    let (Some(state), false) = (unsafe { state.as_mut() }, registers.is_null()) else {
        return HELPER_FALLBACK;
    };
    let Some(end) = start.checked_add(count) else {
        return HELPER_FALLBACK;
    };
    if dst >= register_count || end > register_count {
        return HELPER_FALLBACK;
    }
    let registers =
        unsafe { std::slice::from_raw_parts_mut(registers, register_count as usize * 2) };
    let Some(storage_schema) = TreeAggregate::storage_schema(&state.tree_schemas, schema) else {
        return HELPER_FALLBACK;
    };
    if state.tree_schemas[storage_schema as usize].fields != count {
        return HELPER_FALLBACK;
    }
    let expected_tags = &state.tree_schema_tags[storage_schema as usize];
    if (start..end).zip(expected_tags).any(|(reg, expected)| {
        let actual = registers[reg as usize * 2 + 1];
        if state.materialize_elided_allocations && *expected == SLOT_TREE_OBJECT as u8 {
            !matches!(
                actual,
                SLOT_OBJECT | SLOT_PACKED_OBJECT | SLOT_SHARED_PACKED_OBJECT | SLOT_TREE_OBJECT
            )
        } else {
            actual != i64::from(*expected)
        }
    }) {
        return HELPER_FALLBACK;
    }
    if state.materialize_elided_allocations {
        return if materialize_tree_construction(state, registers, dst, start, count, schema) {
            HELPER_SUCCESS
        } else {
            HELPER_FALLBACK
        };
    }
    state.sync_tree_storage();
    let root = {
        let mut tree = state.tree_storage.borrow_mut();
        let field_start = tree.fields.len() as u32;
        for reg in start..end {
            let at = reg as usize * 2;
            tree.fields.push(registers[at]);
        }
        if count == 0 { u32::MAX } else { field_start }
    };
    for reg in start..end {
        registers[reg as usize * 2 + 1] = SLOT_UNINIT;
    }
    state.refresh_tree_view();
    let at = dst as usize * 2;
    registers[at] = TreeAggregate::encode_handle(root, schema);
    registers[at + 1] = SLOT_TREE_OBJECT;
    HELPER_SUCCESS
}

unsafe extern "C" fn construct_struct(
    state: *mut NativeState,
    dst: u32,
    start: u32,
    count: u32,
    id: u32,
) -> i32 {
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    let Some(end) = start.checked_add(count) else {
        return HELPER_FALLBACK;
    };
    if dst as usize >= state.register_count() || end as usize > state.register_count() {
        return HELPER_FALLBACK;
    }
    if (start..end).any(|reg| state.read(reg).is_none() && !state.owned(reg)) {
        return HELPER_FALLBACK;
    }
    if !state.materialize_elided_allocations {
        if count == 0 {
            state.write_native_object(
                dst,
                NativeObject::Packed(PackedAggregate::new(PackedKind::Struct(StructId(id)))),
            );
            return HELPER_SUCCESS;
        }
        if count == 1
            && state
                .object_handle(start)
                .and_then(|handle| state.objects[handle].as_ref())
                .is_some_and(NativeObject::is_packed)
        {
            let NativeObject::Packed(value) = state
                .take_native_object(start)
                .expect("validated packed struct field is owned")
            else {
                unreachable!()
            };
            state.write_native_object(
                dst,
                NativeObject::Packed(value.wrap(PackedKind::Struct(StructId(id)))),
            );
            return HELPER_SUCCESS;
        }
        if state.construct_tree(dst, start, count, PackedKind::Struct(StructId(id))) {
            return HELPER_SUCCESS;
        }
    }
    let fields = Heap::from_values((start..end).map(|reg| {
        if let Some(value) = state.read(reg) {
            state.clear_scalar(reg);
            native_value(value)
        } else {
            state
                .take_owned(reg)
                .expect("validated native aggregate field is owned")
        }
    }));
    state.write_object(
        dst,
        GuestValue::Struct {
            id: StructId(id),
            fields,
        },
    );
    HELPER_SUCCESS
}

unsafe extern "C" fn construct_enum(
    state: *mut NativeState,
    dst: u32,
    start: u32,
    count: u32,
    id: u32,
    variant: u32,
) -> i32 {
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    let Some(end) = start.checked_add(count) else {
        return HELPER_FALLBACK;
    };
    if dst as usize >= state.register_count()
        || end as usize > state.register_count()
        || (start..end).any(|reg| state.read(reg).is_none() && !state.owned(reg))
    {
        return HELPER_FALLBACK;
    }
    if !state.materialize_elided_allocations {
        if count == 0 {
            state.write_native_object(
                dst,
                NativeObject::Packed(PackedAggregate::new(PackedKind::Enum(EnumId(id), variant))),
            );
            return HELPER_SUCCESS;
        }
        if count == 1
            && state
                .object_handle(start)
                .and_then(|handle| state.objects[handle].as_ref())
                .is_some_and(NativeObject::is_packed)
        {
            let NativeObject::Packed(value) = state
                .take_native_object(start)
                .expect("validated packed enum field is owned")
            else {
                unreachable!()
            };
            state.write_native_object(
                dst,
                NativeObject::Packed(value.wrap(PackedKind::Enum(EnumId(id), variant))),
            );
            return HELPER_SUCCESS;
        }
        if state.construct_tree(dst, start, count, PackedKind::Enum(EnumId(id), variant)) {
            return HELPER_SUCCESS;
        }
    }
    let payload = Heap::from_values((start..end).map(|reg| {
        if let Some(value) = state.read(reg) {
            state.clear_scalar(reg);
            native_value(value)
        } else {
            state
                .take_owned(reg)
                .expect("validated native enum field is owned")
        }
    }));
    state.write_object(
        dst,
        GuestValue::Enum {
            id: EnumId(id),
            variant,
            payload,
        },
    );
    HELPER_SUCCESS
}

fn packed_kind(tag: u32, id: u32, variant: u32) -> Option<PackedKind> {
    match tag {
        0 => Some(PackedKind::Struct(StructId(id))),
        1 => Some(PackedKind::Enum(EnumId(id), variant)),
        _ => None,
    }
}

fn wrap_guest(kind: PackedKind, value: GuestValue) -> GuestValue {
    let fields = Heap::from_values(std::iter::once(value));
    match kind {
        PackedKind::Struct(id) => GuestValue::Struct { id, fields },
        PackedKind::Enum(id, variant) => GuestValue::Enum {
            id,
            variant,
            payload: fields,
        },
    }
}

unsafe extern "C" fn construct_aggregate_pair(
    state: *mut NativeState,
    dst: u32,
    src: u32,
    first_dst: u32,
    intermediate: u32,
    first_tag: u32,
    first_id: u32,
    first_variant: u32,
    second_tag: u32,
    second_id: u32,
    second_variant: u32,
) -> i32 {
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if [dst, src, first_dst, intermediate]
        .into_iter()
        .any(|reg| reg as usize >= state.register_count())
    {
        return HELPER_FALLBACK;
    }
    let (Some(first), Some(second)) = (
        packed_kind(first_tag, first_id, first_variant),
        packed_kind(second_tag, second_id, second_variant),
    ) else {
        return HELPER_FALLBACK;
    };
    if state.read(src).is_none() && !state.owned(src) {
        return HELPER_FALLBACK;
    }

    if !state.materialize_elided_allocations
        && state
            .object_handle(src)
            .and_then(|handle| state.objects[handle].as_ref())
            .is_some_and(NativeObject::is_packed)
    {
        let NativeObject::Packed(value) = state
            .take_native_object(src)
            .expect("validated packed aggregate source is owned")
        else {
            unreachable!()
        };
        state.clear_register(first_dst);
        state.clear_register(intermediate);
        state.write_native_object(dst, NativeObject::Packed(value.wrap_many([first, second])));
        return HELPER_SUCCESS;
    }

    let value = if let Some(value) = state.read(src) {
        state.clear_scalar(src);
        native_value(value)
    } else {
        state
            .take_owned(src)
            .expect("validated aggregate source is owned")
    };
    let value = wrap_guest(second, wrap_guest(first, value));
    state.clear_register(first_dst);
    state.clear_register(intermediate);
    state.write_object(dst, value);
    HELPER_SUCCESS
}

unsafe extern "C" fn construct_project_struct(
    state: *mut NativeState,
    project: u32,
    construct: u32,
    local: u32,
    taken: u32,
    start: u32,
    count: u32,
    id: u32,
    field: u32,
) -> i32 {
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    let Some(end) = start.checked_add(count) else {
        return HELPER_FALLBACK;
    };
    if [project, construct, local, taken]
        .into_iter()
        .any(|reg| reg as usize >= state.register_count())
        || end as usize > state.register_count()
        || field >= count
        || (start..end).any(|reg| state.read(reg).is_none())
    {
        return HELPER_FALLBACK;
    }

    let projected = state
        .read(start + field)
        .expect("validated native struct fields are scalar");
    let object = state.materialize_elided_allocations.then(|| {
        let fields = Heap::from_values(
            (start..end).map(|reg| native_value(state.read(reg).unwrap_or(NativeValue::Unit))),
        );
        GuestValue::Struct {
            id: StructId(id),
            fields,
        }
    });
    for reg in start..end {
        state.clear_scalar(reg);
    }
    state.clear_register(construct);
    state.clear_register(local);
    state.clear_register(taken);
    if let Some(object) = object {
        drop(take_field(object, field as usize));
    }
    state.write(project, projected);
    HELPER_SUCCESS
}

unsafe extern "C" fn take_project_object(
    state: *mut NativeState,
    dst: u32,
    src: u32,
    field: u32,
) -> i32 {
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if dst as usize >= state.register_count() || src as usize >= state.register_count() {
        return HELPER_FALLBACK;
    }
    let field = field as usize;
    if matches!(
        state.registers[src as usize * 2 + 1],
        SLOT_TREE_OBJECT | SLOT_TREE_BORROWED
    ) {
        let handle = state.registers[src as usize * 2];
        let value = TreeAggregate {
            storage: state.tree_storage.clone(),
            schemas: state.tree_schemas.clone(),
            schema_tags: state.tree_schema_tags.clone(),
            handle,
        };
        let (_, schema) = TreeAggregate::decode_handle(handle);
        let Some(schema) = value.schemas.get(schema as usize) else {
            return HELPER_FALLBACK;
        };
        let fields = if schema.nested == u32::MAX {
            schema.fields
        } else {
            1
        };
        if field >= fields as usize {
            return HELPER_FALLBACK;
        }
        state.registers[src as usize * 2 + 1] = SLOT_UNINIT;
        match value.take_field(field).expect("validated tree field") {
            NativeOwned::Scalar(value) => state.write(dst, value),
            NativeOwned::Object(value) => state.write_native_object(dst, value),
        }
        return HELPER_SUCCESS;
    }
    let Some(handle) = state.object_handle(src) else {
        return HELPER_FALLBACK;
    };
    if !state.objects[handle]
        .as_ref()
        .is_some_and(|object| object.has_field(field))
    {
        return HELPER_FALLBACK;
    }
    let value = state
        .take_native_object(src)
        .and_then(|object| object.take_project(field))
        .expect("validated native aggregate field");
    match value {
        NativeOwned::Scalar(value) => state.write(dst, value),
        NativeOwned::Object(value) => state.write_native_object(dst, value),
    }
    HELPER_SUCCESS
}

unsafe extern "C" fn list_push(
    state: *mut NativeState,
    dst: u32,
    list: u32,
    value: u32,
    writeback: u32,
) -> i32 {
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if [dst, list, value, writeback]
        .into_iter()
        .any(|reg| reg as usize >= state.register_count())
    {
        return HELPER_FALLBACK;
    }
    let Some(handle) = state.object_handle(list) else {
        return HELPER_FALLBACK;
    };
    if !state.owned(list) {
        return HELPER_FALLBACK;
    }
    let Some(NativeValue::Int(value_to_push)) = state.read(value) else {
        if !state.owned(value) || !state.sync_object(handle) {
            return HELPER_FALLBACK;
        }
        let compact_task = matches!(
            state.objects[state
                .object_handle(value)
                .expect("an owned value has a handle")]
            .as_ref(),
            Some(NativeObject::ScalarTask(_))
        );
        let compact_list = matches!(
            state.objects[handle].as_ref(),
            Some(NativeObject::IntList(items)) if items.values().is_empty()
        ) || matches!(
            state.objects[handle].as_ref(),
            Some(NativeObject::TaskList(_))
        );
        if compact_task && compact_list {
            let Some(NativeObject::ScalarTask(task)) = state.take_native_object(value) else {
                unreachable!("validated compact task")
            };
            let Some(list) = state.take_native_object(list) else {
                return HELPER_FALLBACK;
            };
            let mut list = match list {
                NativeObject::IntList(list) => {
                    NativeTaskList::from_empty(list).expect("validated empty list")
                }
                NativeObject::TaskList(list) => list,
                _ => unreachable!("validated compact task list"),
            };
            list.push(task);
            state.write_native_object(writeback, NativeObject::TaskList(list));
            state.write(dst, NativeValue::Unit);
            return HELPER_SUCCESS;
        }
        let list_is_supported = matches!(
            state.objects[handle].as_ref(),
            Some(NativeObject::IntList(items)) if items.values().is_empty()
        ) || matches!(
            state.objects[handle].as_ref(),
            Some(NativeObject::Guest(GuestValue::List(_)) | NativeObject::TaskList(_))
        );
        if !list_is_supported {
            return HELPER_FALLBACK;
        }
        let Some(value) = state.take_native_object(value) else {
            return HELPER_FALLBACK;
        };
        let value = value.into_value();
        let Some(list) = state.take_native_object(list) else {
            return HELPER_FALLBACK;
        };
        let mut list = match list {
            NativeObject::IntList(list) => list.into_list(),
            NativeObject::Guest(GuestValue::List(list)) => list,
            NativeObject::TaskList(list) => list.into_list(),
            _ => unreachable!("validated native list"),
        };
        list.push(value);
        state.write_object(writeback, GuestValue::List(list));
        state.write(dst, NativeValue::Unit);
        return HELPER_SUCCESS;
    };
    let view = *state.views[handle];
    let Some(object) = state.objects[handle].as_mut() else {
        return HELPER_FALLBACK;
    };
    if !object.push_int(view, value_to_push) {
        return HELPER_FALLBACK;
    }
    state.refresh_view(handle);
    state.retag_int_list(handle);
    state.clear_scalar(value);
    if !state.move_owned(writeback, list) {
        return HELPER_FALLBACK;
    }
    state.write(dst, NativeValue::Unit);
    HELPER_SUCCESS
}

unsafe extern "C" fn clone_object(state: *mut NativeState, dst: u32, src: u32) -> i32 {
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if dst as usize >= state.register_count() || src as usize >= state.register_count() {
        return HELPER_FALLBACK;
    }
    if state.clone_object(dst, src) {
        HELPER_SUCCESS
    } else {
        HELPER_FALLBACK
    }
}

unsafe extern "C" fn list_read(state: *mut NativeState, dst: u32, src: u32, index: u32) -> i32 {
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if [dst, src, index]
        .into_iter()
        .any(|reg| reg as usize >= state.register_count())
    {
        return HELPER_FALLBACK;
    }
    let Some(NativeValue::Int(index)) = state.read(index) else {
        return HELPER_FALLBACK;
    };
    let Ok(index) = usize::try_from(index) else {
        return HELPER_FALLBACK;
    };
    let Some(handle) = state.object_handle(src) else {
        return HELPER_FALLBACK;
    };
    if !state.sync_object(handle) {
        return HELPER_FALLBACK;
    }
    let value = match state.objects[handle].as_ref() {
        Some(NativeObject::Guest(GuestValue::List(list))) => list.get(index).and_then(scalar_ref),
        Some(NativeObject::IntList(list)) => {
            list.values().get(index).copied().map(NativeValue::Int)
        }
        _ => None,
    };
    let Some(value) = value else {
        return HELPER_FALLBACK;
    };
    if state.owned(src) {
        let Some((object, view)) = state.take_object(src) else {
            return HELPER_FALLBACK;
        };
        match object {
            NativeObject::Guest(value) => drop(take_field(value, index)),
            NativeObject::IntList(_) => debug_assert_eq!(view.dirty, 0),
            NativeObject::IntMap(_)
            | NativeObject::OptionalInt { .. }
            | NativeObject::Packed(_)
            | NativeObject::Tree(_)
            | NativeObject::ScalarClosure(_)
            | NativeObject::ScalarTask(_)
            | NativeObject::TaskList(_) => {
                unreachable!("validated native list")
            }
        }
    } else if state.borrowed(src) {
        state.registers[src as usize * 2 + 1] = SLOT_UNINIT;
    } else {
        return HELPER_FALLBACK;
    }
    state.write(dst, value);
    HELPER_SUCCESS
}

unsafe extern "C" fn list_write(state: *mut NativeState, root: u32, index: u32, value: u32) -> i32 {
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if [root, index, value]
        .into_iter()
        .any(|reg| reg as usize >= state.register_count())
    {
        return HELPER_FALLBACK;
    }
    let (Some(NativeValue::Int(index)), Some(NativeValue::Int(new_value))) =
        (state.read(index), state.read(value))
    else {
        return HELPER_FALLBACK;
    };
    let Ok(index) = usize::try_from(index) else {
        return HELPER_FALLBACK;
    };
    let Some(handle) = state.object_handle(root) else {
        return HELPER_FALLBACK;
    };
    if !state.owned(root) || !state.sync_object(handle) {
        return HELPER_FALLBACK;
    }
    let written = match state.objects[handle].as_mut() {
        Some(NativeObject::Guest(GuestValue::List(list))) if index < list.len() => {
            list.as_mut_slice()[index] = GuestValue::Int(new_value);
            true
        }
        Some(NativeObject::IntList(list)) => list.write(index, new_value),
        _ => false,
    };
    if !written {
        return HELPER_FALLBACK;
    }
    state.refresh_view(handle);
    state.retag_int_list(handle);
    state.clear_scalar(value);
    HELPER_SUCCESS
}

unsafe extern "C" fn list_new(state: *mut NativeState, dst: u32) -> i32 {
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if dst as usize >= state.register_count() {
        return HELPER_FALLBACK;
    }
    state.write_native_object(dst, NativeObject::IntList(NativeIntList::new()));
    HELPER_SUCCESS
}

unsafe extern "C" fn map_new(state: *mut NativeState, dst: u32) -> i32 {
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if dst as usize >= state.register_count() {
        return HELPER_FALLBACK;
    }
    state.write_native_object(dst, NativeObject::IntMap(NativeIntMap::new()));
    HELPER_SUCCESS
}

unsafe extern "C" fn map_write(
    state: *mut NativeState,
    root: u32,
    key: u32,
    value: u32,
    capacity: u32,
) -> i32 {
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if [root, key, value]
        .into_iter()
        .any(|reg| reg as usize >= state.register_count())
    {
        return HELPER_FALLBACK;
    }
    let (Some(NativeValue::Int(key)), Some(NativeValue::Int(value_to_write))) =
        (state.read(key), state.read(value))
    else {
        return HELPER_FALLBACK;
    };
    let Some(handle) = state.object_handle(root) else {
        return HELPER_FALLBACK;
    };
    if !state.owned(root) || !state.sync_object(handle) {
        return HELPER_FALLBACK;
    }
    let Some(map) = state.objects[handle]
        .as_mut()
        .and_then(NativeObject::int_map_mut)
    else {
        return HELPER_FALLBACK;
    };
    map.insert(key, value_to_write, capacity as usize);
    state.refresh_view(handle);
    state.retag_int_map(handle);
    state.clear_scalar(value);
    HELPER_SUCCESS
}

unsafe extern "C" fn map_read(
    state: *mut NativeState,
    dst: u32,
    src: u32,
    key: u32,
    option: u32,
) -> i32 {
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if [dst, src, key]
        .into_iter()
        .any(|reg| reg as usize >= state.register_count())
    {
        return HELPER_FALLBACK;
    }
    let Some(NativeValue::Int(key)) = state.read(key) else {
        return HELPER_FALLBACK;
    };
    let Some(handle) = state.object_handle(src) else {
        return HELPER_FALLBACK;
    };
    if !state.owned(src) || !state.sync_object(handle) {
        return HELPER_FALLBACK;
    }
    let Some(map) = state.objects[handle]
        .as_ref()
        .and_then(NativeObject::int_map)
    else {
        return HELPER_FALLBACK;
    };
    let value = map.get(key);
    let Some((object, _)) = state.take_object(src) else {
        return HELPER_FALLBACK;
    };
    drop(object);
    let id = EnumId(option);
    let object = if state.materialize_elided_allocations {
        NativeObject::Guest(GuestValue::Enum {
            id,
            variant: u32::from(value.is_none()),
            payload: Heap::from_values(value.into_iter().map(GuestValue::Int)),
        })
    } else {
        NativeObject::OptionalInt { id, value }
    };
    state.write_native_object(dst, object);
    HELPER_SUCCESS
}

unsafe extern "C" fn is_variant(
    state: *mut NativeState,
    dst: u32,
    src: u32,
    id: u32,
    variant: u32,
) -> i32 {
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if dst as usize >= state.register_count() || src as usize >= state.register_count() {
        return HELPER_FALLBACK;
    }
    let matches = if matches!(
        state.registers[src as usize * 2 + 1],
        SLOT_TREE_OBJECT | SLOT_TREE_BORROWED
    ) {
        let (_, schema) = TreeAggregate::decode_handle(state.registers[src as usize * 2]);
        state
            .tree_schemas
            .get(schema as usize)
            .and_then(|schema| match schema.kind() {
                PackedKind::Enum(actual, actual_variant) => {
                    Some(actual.0 == id && actual_variant == variant)
                }
                PackedKind::Struct(_) => None,
            })
    } else {
        state
            .object_handle(src)
            .and_then(|handle| {
                let object = state.objects[handle].as_ref()?;
                if state.materialize_elided_allocations {
                    drop(object.clone());
                }
                object.enum_tag()
            })
            .map(|(actual, actual_variant)| actual.0 == id && actual_variant == variant)
    };
    let Some(matches) = matches else {
        return HELPER_FALLBACK;
    };
    state.write(dst, NativeValue::Bool(matches));
    HELPER_SUCCESS
}

unsafe extern "C" fn release_object(state: *mut NativeState, reg: u32) -> i32 {
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if reg as usize >= state.register_count()
        || state.registers[reg as usize * 2 + 1] == SLOT_OPAQUE
    {
        return HELPER_FALLBACK;
    }
    state.clear_register(reg);
    HELPER_SUCCESS
}

unsafe extern "C" fn construct_closure(
    state: *mut NativeState,
    dst: u32,
    body: u32,
    captures: u32,
) -> i32 {
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if state.materialize_elided_allocations {
        return HELPER_FALLBACK;
    }
    if dst as usize >= state.register_count() {
        return HELPER_FALLBACK;
    }
    let Some(plan) = state.closure_plans.get(&(body, captures)).cloned() else {
        return HELPER_FALLBACK;
    };
    let Some(values) = plan
        .captures
        .iter()
        .map(|(reg, _, _)| state.read(*reg))
        .collect::<Option<Vec<_>>>()
    else {
        return HELPER_FALLBACK;
    };
    let materialized = state.materialize_elided_allocations.then(|| {
        Heap::new(ClosureValue {
            module: plan.module,
            site: plan.site,
            captures: values
                .iter()
                .copied()
                .map(|value| Capture::Snapshot(native_value(value)))
                .collect(),
        })
    });
    for (reg, moved, _) in &plan.captures {
        if *moved {
            state.clear_scalar(*reg);
        }
    }
    state.write_native_object(
        dst,
        NativeObject::ScalarClosure(NativeScalarClosure {
            plan,
            captures: values,
            materialized,
        }),
    );
    HELPER_SUCCESS
}

unsafe extern "C" fn spawn_task(state: *mut NativeState, dst: u32, src: u32, pc: u32) -> i32 {
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if [dst, src]
        .into_iter()
        .any(|reg| reg as usize >= state.register_count())
    {
        return HELPER_FALLBACK;
    }
    if !state
        .object_handle(src)
        .and_then(|handle| state.objects[handle].as_ref())
        .is_some_and(|object| matches!(object, NativeObject::ScalarClosure(_)))
    {
        return HELPER_FALLBACK;
    }
    if state.materialize_elided_allocations {
        let handle = Heap::new(RefCell::new(TaskResult::Cancelled));
        let Some(NativeObject::ScalarClosure(closure)) = state.take_native_object(src) else {
            unreachable!("validated scalar closure")
        };
        state.pending_tasks.push(NativePendingTask {
            body: closure.plan.body,
            captures: closure.captures,
            handle: NativePendingHandle::Heap(handle.clone()),
            pc,
        });
        state.write_object(dst, GuestValue::Task(handle));
        return HELPER_SUCCESS;
    }
    let task = NativeScalarTask::new(state.task_arena.clone());
    let Some(NativeObject::ScalarClosure(closure)) = state.take_native_object(src) else {
        unreachable!("validated scalar closure")
    };
    state.pending_tasks.push(NativePendingTask {
        body: closure.plan.body,
        captures: closure.captures,
        handle: NativePendingHandle::Compact(task.clone()),
        pc,
    });
    state.write_native_object(dst, NativeObject::ScalarTask(task));
    HELPER_SUCCESS
}

unsafe extern "C" fn iter_len(state: *mut NativeState, dst: u32, src: u32) -> i32 {
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if state.materialize_elided_allocations {
        return HELPER_FALLBACK;
    }
    if [dst, src]
        .into_iter()
        .any(|reg| reg as usize >= state.register_count())
    {
        return HELPER_FALLBACK;
    }
    let Some(handle) = state.object_handle(src) else {
        return HELPER_FALLBACK;
    };
    if !state.sync_object(handle) {
        return HELPER_FALLBACK;
    }
    let len = match state.objects[handle].as_ref() {
        Some(NativeObject::Guest(GuestValue::List(list))) => Some(list.len()),
        Some(NativeObject::IntList(list)) => Some(list.values().len()),
        Some(NativeObject::TaskList(list)) => Some(list.len()),
        _ => None,
    };
    let Some(len) = len.and_then(|len| i64::try_from(len).ok()) else {
        return HELPER_FALLBACK;
    };
    state.write(dst, NativeValue::Int(len));
    HELPER_SUCCESS
}

unsafe extern "C" fn iter_elem(state: *mut NativeState, dst: u32, src: u32, index: u32) -> i32 {
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if state.materialize_elided_allocations {
        return HELPER_FALLBACK;
    }
    if [dst, src, index]
        .into_iter()
        .any(|reg| reg as usize >= state.register_count())
    {
        return HELPER_FALLBACK;
    }
    let Some(NativeValue::Int(index)) = state.read(index) else {
        return HELPER_FALLBACK;
    };
    let Ok(index) = usize::try_from(index) else {
        return HELPER_FALLBACK;
    };
    let Some(handle) = state.object_handle(src) else {
        return HELPER_FALLBACK;
    };
    if !state.sync_object(handle) {
        return HELPER_FALLBACK;
    }
    let value = match state.objects[handle].as_ref() {
        Some(NativeObject::Guest(GuestValue::List(list))) => {
            list.get(index).cloned().map(NativeObject::from_value)
        }
        Some(NativeObject::IntList(list)) => list
            .values()
            .get(index)
            .copied()
            .map(|value| NativeObject::Guest(GuestValue::Int(value))),
        Some(NativeObject::TaskList(list)) => list.get(index).map(NativeObject::ScalarTask),
        _ => None,
    };
    let Some(value) = value else {
        return HELPER_FALLBACK;
    };
    match value {
        NativeObject::Guest(value) if let Some(value) = scalar_ref(&value) => {
            state.write(dst, value)
        }
        value => state.write_native_object(dst, value),
    }
    HELPER_SUCCESS
}

unsafe extern "C" fn task_join(state: *mut NativeState, dst: u32, src: u32) -> i32 {
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if state.materialize_elided_allocations {
        return HELPER_FALLBACK;
    }
    if [dst, src]
        .into_iter()
        .any(|reg| reg as usize >= state.register_count())
    {
        return HELPER_FALLBACK;
    }
    let Some(handle) = state.object_handle(src) else {
        return HELPER_FALLBACK;
    };
    let result = match state.objects[handle].as_ref() {
        Some(NativeObject::Guest(GuestValue::Task(task))) => match &*task.borrow() {
            TaskResult::Done(value) => scalar_ref(value),
            TaskResult::Running(_) | TaskResult::Cancelled => None,
        },
        Some(NativeObject::ScalarTask(task)) => match task.status() {
            NativeTaskStatus::Done(value) => Some(value),
            NativeTaskStatus::Running | NativeTaskStatus::Cancelled => None,
        },
        _ => None,
    };
    let Some(result) = result else {
        return HELPER_FALLBACK;
    };
    state.write(dst, result);
    HELPER_SUCCESS
}

fn scalar_ref(value: &GuestValue) -> Option<NativeValue> {
    Some(match value {
        GuestValue::Int(value) => NativeValue::Int(*value),
        GuestValue::Float(value) => NativeValue::Float(*value),
        GuestValue::Bool(value) => NativeValue::Bool(*value),
        GuestValue::Unit => NativeValue::Unit,
        _ => return None,
    })
}

fn guest_scalar(value: &GuestValue) -> bool {
    scalar_ref(value).is_some()
}

fn native_value(value: NativeValue) -> GuestValue {
    match value {
        NativeValue::Int(value) => GuestValue::Int(value),
        NativeValue::Float(value) => GuestValue::Float(value),
        NativeValue::Bool(value) => GuestValue::Bool(value),
        NativeValue::Unit => GuestValue::Unit,
    }
}

pub(crate) enum NativeChunk {
    Returned(NativeValue),
    Trapped(NativeTrap),
    Yielded,
    VmFallback,
}

struct CompiledBody {
    entry: NativeFn,
    params: Vec<ScalarKind>,
    registers: u32,
    result: Option<ScalarKind>,
    complete: bool,
    closure_complete: bool,
    captures: Vec<ScalarKind>,
    capture_preloads: Vec<(Reg, usize)>,
    entries: Vec<bool>,
}

struct NativeHelpers {
    construct_struct: cranelift::module::FuncId,
    construct_project: cranelift::module::FuncId,
    construct_enum: cranelift::module::FuncId,
    construct_pair: cranelift::module::FuncId,
    take_project: cranelift::module::FuncId,
    list_push: cranelift::module::FuncId,
    clone_object: cranelift::module::FuncId,
    list_read: cranelift::module::FuncId,
    list_write: cranelift::module::FuncId,
    list_new: cranelift::module::FuncId,
    map_new: cranelift::module::FuncId,
    map_read: cranelift::module::FuncId,
    map_write: cranelift::module::FuncId,
    is_variant: cranelift::module::FuncId,
    release: cranelift::module::FuncId,
    closure: cranelift::module::FuncId,
    spawn: cranelift::module::FuncId,
    iter_len: cranelift::module::FuncId,
    iter_elem: cranelift::module::FuncId,
    task_join: cranelift::module::FuncId,
    suspend_call: cranelift::module::FuncId,
    record_trap: cranelift::module::FuncId,
    tree_construct: cranelift::module::FuncId,
}

#[derive(Clone, Copy)]
struct NativeHelperRefs {
    construct_struct: FuncRef,
    construct_project: FuncRef,
    construct_enum: FuncRef,
    construct_pair: FuncRef,
    take_project: FuncRef,
    list_push: FuncRef,
    clone_object: FuncRef,
    list_read: FuncRef,
    list_write: FuncRef,
    list_new: FuncRef,
    map_new: FuncRef,
    map_read: FuncRef,
    map_write: FuncRef,
    is_variant: FuncRef,
    release: FuncRef,
    closure: FuncRef,
    spawn: FuncRef,
    iter_len: FuncRef,
    iter_elem: FuncRef,
    task_join: FuncRef,
    suspend_call: FuncRef,
    record_trap: FuncRef,
    tree_construct: FuncRef,
}

#[derive(Clone, Copy)]
struct EmitContext<'a> {
    state: Value,
    regs: &'a NativeRegisters,
    exit: Value,
    body_id: BodyId,
    machine_registers: Option<Value>,
    helpers: NativeHelperRefs,
    body: &'a Body,
    guarded_lists: &'a [Option<Reg>],
    guarded_borrows: &'a [bool],
    program: &'a Program,
    tree_schemas: &'a [TreeSchema],
    tree_schema_tags: &'a [Vec<u8>],
    direct_parameter_kinds: &'a [Vec<DirectParameterKind>],
    direct_aggregate_states: &'a [Vec<Option<Vec<bool>>>],
    machine_stride: u32,
    guarded_returns: &'a [Vec<DirectGuardedReturn>],
    kinds: &'a [Option<ScalarKind>],
    spill_at: &'a [Vec<bool>],
    fused_structs: &'a [Option<FusedStruct>],
    fused_pairs: &'a [Option<FusedAggregatePair>],
    fused_tree_wrappers: &'a [Option<FusedTreeWrapper>],
    body_functions: &'a [Option<FuncRef>],
    direct: bool,
}

#[derive(Clone, Copy)]
struct FusedStruct {
    project: Reg,
    construct: Reg,
    local: Reg,
    taken: Reg,
    start: Reg,
    count: u32,
    id: StructId,
    field: u32,
}

#[derive(Clone, Copy)]
struct FusedAggregatePair {
    first_dst: Reg,
    intermediate: Reg,
    final_dst: Reg,
    source: Reg,
    first: PackedKind,
    second: PackedKind,
}

#[derive(Clone, Copy)]
struct FusedTreeWrapper {
    inner_dst: Reg,
    intermediate: Reg,
    final_dst: Reg,
    start: Reg,
    count: u32,
    schema: u32,
}

#[derive(Clone, Copy, PartialEq)]
enum DirectPredicate {
    ScalarEq {
        param: u32,
        value: NativeValue,
    },
    Variant {
        param: u32,
        id: EnumId,
        variant: u32,
    },
}

#[derive(Clone, Copy, PartialEq)]
enum DirectConstant {
    Scalar(NativeValue),
    EmptyTree(u32),
}

#[derive(Clone, PartialEq)]
struct DirectGuardedReturn {
    conditions: Vec<DirectCondition>,
    path_conditions: Vec<DirectCondition>,
    result: DirectConstant,
}

#[derive(Clone, Copy, PartialEq)]
struct DirectCondition {
    branch: usize,
    predicate: DirectPredicate,
    expected: bool,
}

#[derive(Clone, Copy)]
enum DirectAbstract {
    Unknown,
    Param(u32),
    Scalar(NativeValue),
    EmptyTree(u32),
    Predicate(DirectPredicate),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DirectParameterKind {
    Scalar(ScalarKind),
    Tree,
    Tagged,
}

struct NativeRegisters {
    base: Value,
    values: Vec<Variable>,
    tags: Vec<Variable>,
    fuel: Variable,
    body_id: BodyId,
    specialized_direct: bool,
}

struct NativeRegisterInit<'a> {
    base: Value,
    exit: Value,
    body_id: BodyId,
    count: u32,
    params: u32,
    specialized_direct: bool,
    direct_fuel: Option<Value>,
    direct_parameters: &'a [Value],
    parameter_kinds: &'a [DirectParameterKind],
}

impl NativeRegisters {
    fn new(builder: &mut FunctionBuilder<'_>, init: NativeRegisterInit<'_>) -> Self {
        let NativeRegisterInit {
            base,
            exit,
            body_id,
            count,
            params,
            specialized_direct,
            direct_fuel,
            direct_parameters,
            parameter_kinds,
        } = init;
        let mut values = Vec::with_capacity(count as usize);
        let mut tags = Vec::with_capacity(count as usize);
        for _ in 0..count {
            values.push(builder.declare_var(types::I64));
            tags.push(builder.declare_var(types::I64));
        }
        let fuel = builder.declare_var(types::I32);
        let initialize = |builder: &mut FunctionBuilder<'_>| {
            let mut direct_parameter = 0;
            for reg in 0..count {
                let (value, tag) = if specialized_direct {
                    if reg < params {
                        let value = direct_parameters[direct_parameter];
                        direct_parameter += 1;
                        let tag = match parameter_kinds[reg as usize] {
                            DirectParameterKind::Scalar(kind) => {
                                builder.ins().iconst(types::I64, kind.tag())
                            }
                            DirectParameterKind::Tree => {
                                builder.ins().iconst(types::I64, SLOT_TREE_OBJECT)
                            }
                            DirectParameterKind::Tagged => {
                                let tag = direct_parameters[direct_parameter];
                                direct_parameter += 1;
                                tag
                            }
                        };
                        (value, tag)
                    } else {
                        (
                            builder.ins().iconst(types::I64, 0),
                            builder.ins().iconst(types::I64, SLOT_UNINIT),
                        )
                    }
                } else {
                    (
                        builder.ins().load(
                            types::I64,
                            MemFlagsData::trusted(),
                            base,
                            register_offset(reg),
                        ),
                        builder.ins().load(
                            types::I64,
                            MemFlagsData::trusted(),
                            base,
                            initialized_offset(reg),
                        ),
                    )
                };
                builder.def_var(values[reg as usize], value);
                builder.def_var(tags[reg as usize], tag);
            }
            let initial_fuel = direct_fuel.unwrap_or_else(|| {
                builder
                    .ins()
                    .load(types::I32, MemFlagsData::trusted(), exit, EXIT_FUEL)
            });
            builder.def_var(fuel, initial_fuel);
        };
        initialize(builder);
        Self {
            base,
            values,
            tags,
            fuel,
            body_id,
            specialized_direct,
        }
    }

    fn value(&self, builder: &mut FunctionBuilder<'_>, reg: Reg) -> Value {
        builder.use_var(self.values[reg as usize])
    }

    fn tag(&self, builder: &mut FunctionBuilder<'_>, reg: Reg) -> Value {
        builder.use_var(self.tags[reg as usize])
    }

    fn set(&self, builder: &mut FunctionBuilder<'_>, reg: Reg, value: Value, tag: Value) {
        builder.def_var(self.values[reg as usize], value);
        builder.def_var(self.tags[reg as usize], tag);
    }

    fn clear(&self, builder: &mut FunctionBuilder<'_>, reg: Reg) {
        let tag = builder.ins().iconst(types::I64, SLOT_UNINIT);
        builder.def_var(self.tags[reg as usize], tag);
    }

    fn spill(&self, builder: &mut FunctionBuilder<'_>, selected: impl IntoIterator<Item = Reg>) {
        let mut seen = vec![false; self.values.len()];
        for reg in selected {
            if std::mem::replace(&mut seen[reg as usize], true) {
                continue;
            }
            let value = self.value(builder, reg);
            let tag = self.tag(builder, reg);
            builder.ins().store(
                MemFlagsData::trusted(),
                value,
                self.base,
                register_offset(reg),
            );
            builder.ins().store(
                MemFlagsData::trusted(),
                tag,
                self.base,
                initialized_offset(reg),
            );
        }
    }

    fn spill_all(&self, builder: &mut FunctionBuilder<'_>) {
        self.spill(builder, 0..self.values.len() as Reg);
    }

    fn spill_live(&self, builder: &mut FunctionBuilder<'_>, live: &[bool]) {
        debug_assert_eq!(live.len(), self.values.len());
        for (reg, live) in live.iter().copied().enumerate() {
            if live {
                self.spill(builder, [reg as Reg]);
            } else {
                let tag = builder.ins().iconst(types::I64, SLOT_UNINIT);
                builder.ins().store(
                    MemFlagsData::trusted(),
                    tag,
                    self.base,
                    initialized_offset(reg as Reg),
                );
            }
        }
    }

    fn spill_return(&self, builder: &mut FunctionBuilder<'_>, live: &[bool]) {
        if self.specialized_direct {
            return;
        }
        self.spill_live(builder, live);
    }

    fn return_control(&self, builder: &mut FunctionBuilder<'_>) {
        if self.specialized_direct {
            let value = builder.ins().iconst(types::I64, 0);
            let sentinel = builder.ins().iconst(types::I64, SLOT_OPAQUE);
            builder.ins().return_(&[value, sentinel]);
        } else {
            builder.ins().return_(&[]);
        }
    }

    fn return_value(&self, builder: &mut FunctionBuilder<'_>, value: Value, tag: Value) {
        debug_assert!(self.specialized_direct);
        let fuel = self.fuel(builder);
        let fuel = builder.ins().uextend(types::I64, fuel);
        let fuel = builder.ins().ishl_imm_u(fuel, 32);
        let metadata = builder.ins().bor(tag, fuel);
        builder.ins().return_(&[value, metadata]);
    }

    fn store_trap_body(&self, builder: &mut FunctionBuilder<'_>, exit: Value) {
        let body = builder.ins().iconst(types::I32, self.body_id.0 as i64);
        store_exit(builder, exit, EXIT_TRAP_BODY, body);
    }

    fn reload(&self, builder: &mut FunctionBuilder<'_>, selected: impl IntoIterator<Item = Reg>) {
        let mut seen = vec![false; self.values.len()];
        for reg in selected {
            if std::mem::replace(&mut seen[reg as usize], true) {
                continue;
            }
            let value = builder.ins().load(
                types::I64,
                MemFlagsData::trusted(),
                self.base,
                register_offset(reg),
            );
            let tag = builder.ins().load(
                types::I64,
                MemFlagsData::trusted(),
                self.base,
                initialized_offset(reg),
            );
            builder.def_var(self.values[reg as usize], value);
            builder.def_var(self.tags[reg as usize], tag);
        }
    }

    fn fuel(&self, builder: &mut FunctionBuilder<'_>) -> Value {
        builder.use_var(self.fuel)
    }

    fn set_fuel(&self, builder: &mut FunctionBuilder<'_>, value: Value) {
        builder.def_var(self.fuel, value);
    }

    fn specialized_direct(&self) -> bool {
        self.specialized_direct
    }

    fn spill_fuel(&self, builder: &mut FunctionBuilder<'_>, exit: Value) {
        let fuel = self.fuel(builder);
        store_exit(builder, exit, EXIT_FUEL, fuel);
    }
}

pub struct NativeProgram {
    _module: JITModule,
    bodies: Vec<Option<CompiledBody>>,
    hot_loop_complete: Vec<bool>,
    direct_bodies: Vec<bool>,
    closure_plans: Rc<HashMap<(u32, u32), Rc<ScalarClosurePlan>>>,
    tree_schemas: Rc<[TreeSchema]>,
    tree_schema_tags: Rc<[Vec<u8>]>,
    machine_stride: u32,
}

impl NativeProgram {
    pub fn compile(program: &Program) -> Result<Self, String> {
        let mut flags = settings::builder();
        flags
            .set("use_colocated_libcalls", "false")
            .map_err(|error| error.to_string())?;
        flags
            .set("is_pic", "false")
            .map_err(|error| error.to_string())?;
        flags
            .set("opt_level", "speed")
            .map_err(|error| error.to_string())?;
        let isa = cranelift::native::builder()
            .map_err(|error| error.to_string())?
            .finish(settings::Flags::new(flags))
            .map_err(|error| error.to_string())?;
        let mut jit = JITBuilder::with_isa(isa, default_libcall_names());
        jit.symbol(STRUCT_HELPER, construct_struct as *const u8);
        jit.symbol(STRUCT_PROJECT_HELPER, construct_project_struct as *const u8);
        jit.symbol(ENUM_HELPER, construct_enum as *const u8);
        jit.symbol(AGGREGATE_PAIR_HELPER, construct_aggregate_pair as *const u8);
        jit.symbol(TAKE_PROJECT_HELPER, take_project_object as *const u8);
        jit.symbol(LIST_PUSH_HELPER, list_push as *const u8);
        jit.symbol(CLONE_HELPER, clone_object as *const u8);
        jit.symbol(LIST_READ_HELPER, list_read as *const u8);
        jit.symbol(LIST_WRITE_HELPER, list_write as *const u8);
        jit.symbol(LIST_NEW_HELPER, list_new as *const u8);
        jit.symbol(MAP_NEW_HELPER, map_new as *const u8);
        jit.symbol(MAP_READ_HELPER, map_read as *const u8);
        jit.symbol(MAP_WRITE_HELPER, map_write as *const u8);
        jit.symbol(IS_VARIANT_HELPER, is_variant as *const u8);
        jit.symbol(RELEASE_HELPER, release_object as *const u8);
        jit.symbol(CLOSURE_HELPER, construct_closure as *const u8);
        jit.symbol(SPAWN_HELPER, spawn_task as *const u8);
        jit.symbol(ITER_LEN_HELPER, iter_len as *const u8);
        jit.symbol(ITER_ELEM_HELPER, iter_elem as *const u8);
        jit.symbol(TASK_JOIN_HELPER, task_join as *const u8);
        jit.symbol(SUSPEND_CALL_HELPER, suspend_direct_call as *const u8);
        jit.symbol(RECORD_TRAP_HELPER, record_direct_trap as *const u8);
        jit.symbol(TREE_CONSTRUCT_HELPER, construct_tree_at as *const u8);
        let mut module = JITModule::new(jit);
        let helpers = declare_helpers(&mut module)?;
        let closure_plans = Rc::new(
            program
                .bodies
                .iter()
                .flat_map(|outer| {
                    outer
                        .code
                        .iter()
                        .copied()
                        .enumerate()
                        .filter_map(|(pc, op)| match op {
                            Op::Closure(_, body, captures) => {
                                scalar_closure_plan(outer, pc, body, captures, program)
                                    .map(|plan| ((body.0, captures), Rc::new(plan)))
                            }
                            _ => None,
                        })
                })
                .collect(),
        );
        let (tree_schemas, tree_schema_tags) = collect_tree_schemas(program);
        let tree_schemas: Rc<[TreeSchema]> = tree_schemas.into();
        let tree_schema_tags: Rc<[Vec<u8>]> = tree_schema_tags.into();
        let guarded_returns = program
            .bodies
            .iter()
            .map(|body| direct_guarded_returns(body, &tree_schemas))
            .collect::<Vec<_>>();
        let mut prepared = Vec::with_capacity(program.bodies.len());
        let mut hot_loop_complete = Vec::with_capacity(program.bodies.len());
        let direct_bodies = direct_body_candidates(program);
        let DirectParameterAnalysis {
            kinds: direct_parameter_kinds,
            aggregate_states: direct_aggregate_states,
        } = direct_parameter_analysis(program, &direct_bodies);
        let machine_stride = program
            .bodies
            .iter()
            .zip(&direct_bodies)
            .filter_map(|(body, direct)| direct.then_some(body.registers))
            .max()
            .unwrap_or(1)
            .max(1)
            .checked_mul(2)
            .expect("native machine register stride fits in u32");

        for (index, body) in program.bodies.iter().enumerate() {
            let kinds = regional_kinds(body);
            let native: Vec<_> = body
                .code
                .iter()
                .copied()
                .enumerate()
                .map(|(pc, op)| {
                    op_is_native(
                        op,
                        pc,
                        body,
                        &kinds,
                        program,
                        &direct_bodies,
                        direct_bodies[index],
                    )
                })
                .collect();
            hot_loop_complete.push(
                cyclic_instructions(body)
                    .iter()
                    .enumerate()
                    .all(|(pc, cyclic)| !cyclic || native[pc]),
            );
            if !native.iter().any(|supported| *supported) {
                prepared.push(None);
                continue;
            }
            let scalar_complete = native.iter().all(|supported| *supported)
                && body.cells.is_empty()
                && body.code.iter().copied().all(|op| {
                    native_regs(op, program)
                        .into_iter()
                        .all(|reg| body.scalar[reg as usize])
                });
            let capture_kinds = native_capture_kinds(body);
            let capture_preloads = native_capture_preloads(body);
            let complete = scalar_complete
                && capture_kinds
                    .as_ref()
                    .is_some_and(|captures| captures.is_empty());
            let closure_complete = scalar_complete
                && capture_kinds
                    .as_ref()
                    .is_some_and(|captures| !captures.is_empty())
                && capture_preloads.is_some();
            let mut entries = native_cycle_entries(body, &native);
            if complete || closure_complete || direct_bodies[index] {
                entries[0] = true;
            }
            for (pc, op) in body.code.iter().enumerate() {
                if native[pc] && matches!(op, Op::Call(_, Callee::Fn(_), _, _, 0)) {
                    entries[pc] = true;
                }
            }
            if !entries.iter().any(|entry| *entry) {
                prepared.push(None);
                continue;
            }
            prepared.push(Some((
                kinds,
                native,
                complete,
                direct_bodies[index],
                closure_complete,
                capture_kinds.unwrap_or_default(),
                capture_preloads.unwrap_or_default(),
                entries,
            )));
        }
        let mut signature = module.make_signature();
        let pointer = module.target_config().pointer_type();
        signature.params.push(AbiParam::new(pointer));
        signature.params.push(AbiParam::new(pointer));
        signature.params.push(AbiParam::new(pointer));
        let mut functions = Vec::with_capacity(prepared.len());
        let mut direct_functions = Vec::with_capacity(prepared.len());
        for (index, body) in prepared.iter().enumerate() {
            let function = if body.is_some() {
                Some(
                    module
                        .declare_function(
                            &format!("wizzy_body_{index}"),
                            Linkage::Local,
                            &signature,
                        )
                        .map_err(|error| error.to_string())?,
                )
            } else {
                None
            };
            functions.push(function);

            let direct_function = if body
                .as_ref()
                .is_some_and(|(_, _, _, direct, _, _, _, _)| *direct)
            {
                let mut direct_signature = module.make_signature();
                direct_signature.params.push(AbiParam::new(pointer));
                direct_signature.params.push(AbiParam::new(pointer));
                direct_signature.params.push(AbiParam::new(pointer));
                direct_signature.params.push(AbiParam::new(types::I32));
                for kind in &direct_parameter_kinds[index] {
                    direct_signature.params.push(AbiParam::new(types::I64));
                    if *kind == DirectParameterKind::Tagged {
                        direct_signature.params.push(AbiParam::new(types::I64));
                    }
                }
                direct_signature.returns.push(AbiParam::new(types::I64));
                direct_signature.returns.push(AbiParam::new(types::I64));
                direct_signature.call_conv = CallConv::SystemV;
                Some(
                    module
                        .declare_function(
                            &format!("wizzy_direct_{index}"),
                            Linkage::Local,
                            &direct_signature,
                        )
                        .map_err(|error| error.to_string())?,
                )
            } else {
                None
            };
            direct_functions.push(direct_function);
        }
        for (index, plan) in prepared.iter().enumerate() {
            let Some((kinds, native, _, direct, _, _, _, entries)) = plan else {
                continue;
            };
            compile_body(
                &mut module,
                &helpers,
                BodyCompile {
                    id: BodyId(index as u32),
                    function: functions[index].expect("prepared body has a function"),
                    functions: &direct_functions,
                    body: &program.bodies[index],
                    program,
                    tree_schemas: &tree_schemas,
                    tree_schema_tags: &tree_schema_tags,
                    direct_parameter_kinds: &direct_parameter_kinds,
                    direct_aggregate_states: &direct_aggregate_states,
                    machine_stride,
                    guarded_returns: &guarded_returns,
                    kinds,
                    native,
                    entries,
                    direct: *direct,
                    specialized_direct: false,
                },
            )?;
            if *direct {
                compile_body(
                    &mut module,
                    &helpers,
                    BodyCompile {
                        id: BodyId(index as u32),
                        function: direct_functions[index]
                            .expect("a direct body has a specialized function"),
                        functions: &direct_functions,
                        body: &program.bodies[index],
                        program,
                        tree_schemas: &tree_schemas,
                        tree_schema_tags: &tree_schema_tags,
                        direct_parameter_kinds: &direct_parameter_kinds,
                        direct_aggregate_states: &direct_aggregate_states,
                        machine_stride,
                        guarded_returns: &guarded_returns,
                        kinds,
                        native,
                        entries,
                        direct: true,
                        specialized_direct: true,
                    },
                )?;
            }
        }
        module
            .finalize_definitions()
            .map_err(|error| error.to_string())?;

        let bodies: Vec<Option<CompiledBody>> = prepared
            .into_iter()
            .zip(functions)
            .zip(&program.bodies)
            .map(|((compiled, function), body)| {
                compiled.map(
                    |(
                        kinds,
                        _,
                        complete,
                        _direct_complete,
                        closure_complete,
                        captures,
                        capture_preloads,
                        entries,
                    )| {
                        let params = if complete {
                            kinds[..body.params as usize]
                                .iter()
                                .copied()
                                .collect::<Option<Vec<_>>>()
                                .expect("complete native parameters have exact scalar types")
                        } else {
                            Vec::new()
                        };
                        CompiledBody {
                            entry: unsafe {
                                mem::transmute::<*const u8, NativeFn>(
                                    module.get_finalized_function(
                                        function.expect("compiled body has a function"),
                                    ),
                                )
                            },
                            params,
                            registers: body.registers,
                            result: result_kind(body, &kinds),
                            complete,
                            closure_complete,
                            captures,
                            capture_preloads,
                            entries,
                        }
                    },
                )
            })
            .collect();
        Ok(Self {
            _module: module,
            bodies,
            hot_loop_complete,
            direct_bodies,
            closure_plans,
            tree_schemas,
            tree_schema_tags,
            machine_stride,
        })
    }

    pub fn supports(&self, body: BodyId) -> bool {
        self.bodies
            .get(body.0 as usize)
            .and_then(Option::as_ref)
            .is_some_and(|body| body.complete)
    }

    pub fn require_native_hot_paths(&self, program: &Program, root: BodyId) -> Result<(), String> {
        let mut reachable = vec![false; program.bodies.len()];
        let mut work = vec![root];
        while let Some(body_id) = work.pop() {
            let index = body_id.0 as usize;
            if index >= reachable.len() || std::mem::replace(&mut reachable[index], true) {
                continue;
            }
            for op in program.body(body_id).code.iter().copied() {
                match op {
                    Op::Call(_, Callee::Fn(id), _, _, _) => {
                        if let Some(body) = program.fns.get(id.0 as usize) {
                            work.push(*body);
                        }
                    }
                    Op::Closure(_, body, _) => work.push(body),
                    _ => {}
                }
            }
        }

        let mut failures = Vec::new();
        for (index, body) in program.bodies.iter().enumerate() {
            if !reachable[index] {
                continue;
            }
            if !self.hot_loop_complete.get(index).copied().unwrap_or(false) {
                failures.push(format!(
                    "{} has a loop with a generic VM operation",
                    body.name
                ));
            }
            if !self.direct_bodies.get(index).copied().unwrap_or(false)
                && function_recurses(program, BodyId(index as u32))
            {
                failures.push(format!(
                    "{} has recursion without complete direct native lowering",
                    body.name
                ));
            }
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join("; "))
        }
    }

    pub(crate) fn supports_closure(&self, body: BodyId, captures: &[NativeValue]) -> bool {
        self.bodies
            .get(body.0 as usize)
            .and_then(Option::as_ref)
            .is_some_and(|compiled| {
                (compiled.closure_complete || compiled.complete)
                    && compiled.captures.len() == captures.len()
                    && compiled
                        .captures
                        .iter()
                        .copied()
                        .zip(captures.iter().copied().map(NativeValue::kind))
                        .all(|(expected, actual)| expected == actual)
            })
    }

    pub(crate) fn start_closure_state(&self, body: BodyId) -> Result<NativeState, String> {
        let compiled = self.compiled(body)?;
        if !compiled.closure_complete && !compiled.complete {
            return Err(format!("body {} has no native closure lowering", body.0));
        }
        Ok(NativeState::new(
            body,
            compiled.registers,
            self.closure_plans.clone(),
            self.tree_schemas.clone(),
            self.tree_schema_tags.clone(),
            self.machine_stride,
        ))
    }

    pub(crate) fn run_closure_state(
        &self,
        state: &mut NativeState,
        captures: Vec<NativeValue>,
    ) -> Result<NativeOutcome, String> {
        let body = state.body;
        if !self.supports_closure(body, &captures) {
            return Err(format!("body {} has no native closure lowering", body.0));
        }
        state.clear_all();
        state.pc = 0;
        for &(dst, capture) in &self.compiled(body)?.capture_preloads {
            state.write(dst, captures[capture]);
        }
        loop {
            let (chunk, _) = self.run_chunk(state, u32::MAX)?;
            match chunk {
                NativeChunk::Returned(value) => return Ok(NativeOutcome::Returned(value)),
                NativeChunk::Trapped(trap) => return Ok(NativeOutcome::Trapped(trap)),
                NativeChunk::Yielded => {}
                NativeChunk::VmFallback => {
                    return Err(format!(
                        "body {} exited an allegedly complete native closure lowering",
                        body.0
                    ));
                }
            }
        }
    }

    pub fn supports_region(&self, body: BodyId, pc: usize) -> bool {
        self.bodies
            .get(body.0 as usize)
            .and_then(Option::as_ref)
            .filter(|body| !body.closure_complete)
            .and_then(|body| body.entries.get(pc))
            .copied()
            .unwrap_or(false)
    }

    pub fn run_scalar(&self, body: BodyId, args: &[NativeValue]) -> Result<NativeOutcome, String> {
        let mut state = self.start(body, args)?;
        loop {
            let (chunk, _) = self.run_chunk(&mut state, u32::MAX)?;
            match chunk {
                NativeChunk::Returned(value) => return Ok(NativeOutcome::Returned(value)),
                NativeChunk::Trapped(trap) => return Ok(NativeOutcome::Trapped(trap)),
                NativeChunk::Yielded => {}
                NativeChunk::VmFallback => {
                    return Err(format!(
                        "body {} exited an allegedly complete native lowering",
                        body.0
                    ));
                }
            }
        }
    }

    pub(crate) fn start(&self, body: BodyId, args: &[NativeValue]) -> Result<NativeState, String> {
        let compiled = self.compiled(body)?;
        if !compiled.complete {
            return Err(format!("body {} has no complete native lowering", body.0));
        }
        if args.len() != compiled.params.len() {
            return Err(format!(
                "body {} takes {} arguments, got {}",
                body.0,
                compiled.params.len(),
                args.len()
            ));
        }
        if let Some((index, (expected, actual))) = compiled
            .params
            .iter()
            .copied()
            .zip(args.iter().copied().map(NativeValue::kind))
            .enumerate()
            .find(|(_, (expected, actual))| expected != actual)
        {
            return Err(format!(
                "body {} argument {index} expects {}, got {}",
                body.0,
                expected.name(),
                actual.name()
            ));
        }
        let mut state = NativeState::new(
            body,
            compiled.registers,
            self.closure_plans.clone(),
            self.tree_schemas.clone(),
            self.tree_schema_tags.clone(),
            self.machine_stride,
        );
        for (reg, value) in args.iter().copied().enumerate() {
            state.write(reg as Reg, value);
        }
        Ok(state)
    }

    pub(crate) fn start_region(&self, body: BodyId) -> Result<NativeState, String> {
        let compiled = self.compiled(body)?;
        Ok(NativeState::new(
            body,
            compiled.registers,
            self.closure_plans.clone(),
            self.tree_schemas.clone(),
            self.tree_schema_tags.clone(),
            self.machine_stride,
        ))
    }

    pub(crate) fn run_chunk(
        &self,
        state: &mut NativeState,
        fuel: u32,
    ) -> Result<(NativeChunk, u32), String> {
        if fuel == 0 {
            return Ok((NativeChunk::Yielded, 0));
        }
        let mut remaining = fuel;
        loop {
            let active = state.body;
            let compiled = self.compiled(active)?;
            let mut exit = NativeExit {
                pc: state.pc,
                fuel: remaining,
                ..NativeExit::default()
            };
            let registers = state.registers.as_mut_ptr();
            let state_ptr = std::ptr::from_mut(&mut *state);
            state.suspend_insert = state.call_frames.len();
            state.suspending = false;
            debug_assert!(state.suspended_call.is_none());
            unsafe { (compiled.entry)(state_ptr, registers, &mut exit) };
            if state.suspending && exit.status == STATUS_YIELDED {
                let suspended = state
                    .suspended_call
                    .take()
                    .expect("a suspended native call keeps its active registers");
                state.body = suspended.body;
                state.registers = suspended.registers;
                state.pc = suspended.pc;
            } else {
                state.pc = exit.pc;
            }
            remaining = exit.fuel;
            match exit.status {
                STATUS_YIELDED => return Ok((NativeChunk::Yielded, remaining)),
                STATUS_VM_FALLBACK => {
                    state.abandon_calls_for_vm_fallback();
                    return Ok((NativeChunk::VmFallback, remaining));
                }
                STATUS_INVALID_PC => {
                    return Err(format!(
                        "body {} resumed at invalid native instruction {}",
                        active.0, exit.pc
                    ));
                }
                STATUS_FINISHED => {}
                status => {
                    return Err(format!(
                        "body {} returned unknown native status {status}",
                        active.0
                    ));
                }
            }
            if let Some(kind) = NativeTrapKind::from_raw(exit.trap) {
                state.prepare_trap_frames();
                return Ok((
                    NativeChunk::Trapped(NativeTrap {
                        body: BodyId(exit.trap_body),
                        pc: exit.pc,
                        kind,
                    }),
                    remaining,
                ));
            }
            if exit.trap != 0 {
                return Err(format!(
                    "body {} returned unknown native trap {}",
                    active.0, exit.trap
                ));
            }
            if state.finish_call(exit.value, exit.kind as i64) {
                continue;
            }
            let Some(kind) = ScalarKind::from_tag(exit.kind as i64) else {
                return Ok((NativeChunk::VmFallback, remaining));
            };
            if compiled.result.is_some_and(|expected| expected != kind) {
                return Err(format!(
                    "body {} returned a different native scalar kind",
                    active.0
                ));
            }
            return Ok((NativeChunk::Returned(kind.decode(exit.value)), remaining));
        }
    }

    fn compiled(&self, body: BodyId) -> Result<&CompiledBody, String> {
        self.bodies
            .get(body.0 as usize)
            .and_then(Option::as_ref)
            .ok_or_else(|| format!("body {} has no native lowering", body.0))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScalarKind {
    Int,
    Float,
    Bool,
    Unit,
}

impl From<ScalarType> for ScalarKind {
    fn from(value: ScalarType) -> Self {
        match value {
            ScalarType::Int => ScalarKind::Int,
            ScalarType::Float => ScalarKind::Float,
            ScalarType::Bool => ScalarKind::Bool,
            ScalarType::Unit => ScalarKind::Unit,
        }
    }
}

impl ScalarKind {
    fn tag(self) -> i64 {
        match self {
            ScalarKind::Int => SLOT_INT,
            ScalarKind::Float => SLOT_FLOAT,
            ScalarKind::Bool => SLOT_BOOL,
            ScalarKind::Unit => SLOT_UNIT,
        }
    }

    fn from_tag(tag: i64) -> Option<Self> {
        Some(match tag {
            SLOT_INT => ScalarKind::Int,
            SLOT_FLOAT => ScalarKind::Float,
            SLOT_BOOL => ScalarKind::Bool,
            SLOT_UNIT => ScalarKind::Unit,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            ScalarKind::Int => "Int",
            ScalarKind::Float => "Float",
            ScalarKind::Bool => "Bool",
            ScalarKind::Unit => "Unit",
        }
    }

    fn decode(self, value: i64) -> NativeValue {
        match self {
            ScalarKind::Int => NativeValue::Int(value),
            ScalarKind::Float => NativeValue::Float(f64::from_bits(value as u64)),
            ScalarKind::Bool => NativeValue::Bool(value != 0),
            ScalarKind::Unit => NativeValue::Unit,
        }
    }
}

fn result_kind(body: &Body, kinds: &[Option<ScalarKind>]) -> Option<ScalarKind> {
    let mut result = None;
    for op in &body.code {
        let Op::Return(reg) = *op else {
            continue;
        };
        let kind = kinds[reg as usize]?;
        match result {
            Some(existing) if existing != kind => return None,
            _ => result = Some(kind),
        }
    }
    result
}

fn regional_kinds(body: &Body) -> Vec<Option<ScalarKind>> {
    let mut kinds: Vec<_> = body
        .scalar_types
        .iter()
        .copied()
        .map(|kind| kind.map(ScalarKind::from))
        .collect();
    for op in &body.code {
        let dst = match *op {
            Op::VariantRef(dst, _, _)
            | Op::TakeProject(dst, _, _)
            | Op::Call(dst, Callee::Fn(_) | Callee::Struct(_) | Callee::Variant(_, _), _, _, _) => {
                dst
            }
            _ => continue,
        };
        kinds[dst as usize] = None;
    }
    kinds
}

fn native_capture_kinds(body: &Body) -> Option<Vec<ScalarKind>> {
    let count = body
        .code
        .iter()
        .filter_map(|op| match *op {
            Op::Load(_, Root::Capture(index)) => Some(index as usize + 1),
            _ => None,
        })
        .max()
        .unwrap_or(0);
    let mut captures = vec![None; count];
    for op in &body.code {
        let Op::Load(dst, Root::Capture(index)) = *op else {
            continue;
        };
        let kind = body.scalar_types[dst as usize]?.into();
        match captures[index as usize] {
            Some(existing) if existing != kind => return None,
            _ => captures[index as usize] = Some(kind),
        }
    }
    captures.into_iter().collect()
}

fn native_capture_preloads(body: &Body) -> Option<Vec<(Reg, usize)>> {
    let mut loads = Vec::new();
    let mut prefix = true;
    for op in &body.code {
        match *op {
            Op::Load(dst, Root::Capture(index)) if prefix => loads.push((dst, index as usize)),
            Op::Load(_, Root::Capture(_)) => return None,
            _ => prefix = false,
        }
    }
    Some(loads)
}

fn scalar_closure_plan(
    outer: &Body,
    pc: usize,
    body: BodyId,
    captures: u32,
    program: &Program,
) -> Option<ScalarClosurePlan> {
    let sources = program.captures.get(captures as usize)?;
    let captures = sources
        .iter()
        .map(|source| match *source {
            CaptureSrc::LocalCopy(reg) => Some((reg, false)),
            CaptureSrc::LocalMove(reg) => Some((reg, true)),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    let captures = captures
        .into_iter()
        .map(|(reg, moved)| {
            (!outer.cells.contains(&reg))
                .then(|| scalar_kind_at(outer, pc, reg))
                .flatten()
                .map(|kind| (reg, moved, kind))
        })
        .collect::<Option<Vec<_>>>()?;
    let (module, site) = program.body(body).site?;
    Some(ScalarClosurePlan {
        body,
        module,
        site,
        captures,
    })
}

fn direct_body_candidates(program: &Program) -> Vec<bool> {
    fn shape(op: Op, body: &Body) -> bool {
        let local = |reg: Reg| !body.cells.contains(&reg);
        match op {
            Op::Int(..)
            | Op::Float(..)
            | Op::Bool(..)
            | Op::Unit(..)
            | Op::Dup(..)
            | Op::Move(..)
            | Op::Release(..)
            | Op::AddInt(..)
            | Op::SubInt(..)
            | Op::MulInt(..)
            | Op::DivInt(..)
            | Op::RemInt(..)
            | Op::AddIntImm(..)
            | Op::SubIntImm(..)
            | Op::MulIntImm(..)
            | Op::DivIntImm(..)
            | Op::RemIntImm(..)
            | Op::NegInt(..)
            | Op::AddFloat(..)
            | Op::SubFloat(..)
            | Op::MulFloat(..)
            | Op::DivFloat(..)
            | Op::NegFloat(..)
            | Op::Not(..)
            | Op::Jump(..)
            | Op::JumpIfFalse(..)
            | Op::JumpIfTrue(..)
            | Op::JumpIfIntGe(..)
            | Op::IncrementInt(..)
            | Op::Eq(..)
            | Op::Ne(..)
            | Op::Lt(..)
            | Op::Le(..)
            | Op::Gt(..)
            | Op::Ge(..) => true,
            Op::Load(_, Root::Local(src)) | Op::TakeLoad(_, Root::Local(src)) => local(src),
            Op::Store(Root::Local(dst), _) | Op::TakeStore(Root::Local(dst), _) => local(dst),
            Op::TakeProject(dst, src, _) => local(dst) && local(src),
            Op::VariantRef(dst, _, _) => local(dst),
            Op::Call(dst, Callee::Struct(_) | Callee::Variant(_, _), start, count, 0) => {
                local(dst)
                    && start
                        .checked_add(count)
                        .is_some_and(|end| (start..end).all(local))
            }
            Op::Call(dst, Callee::Fn(_), start, count, 0) => {
                local(dst)
                    && start
                        .checked_add(count)
                        .is_some_and(|end| (start..end).all(local))
            }
            Op::IsVariant(dst, src, _, _) => local(dst) && local(src),
            Op::Return(reg) => local(reg),
            _ => false,
        }
    }

    let mut direct: Vec<_> = program
        .bodies
        .iter()
        .map(|body| {
            body.cells.is_empty()
                && !body
                    .resource_masks
                    .iter()
                    .flatten()
                    .any(|resource| *resource)
                && body.code.iter().copied().all(|op| shape(op, body))
        })
        .collect();
    loop {
        let mut changed = false;
        for (index, body) in program.bodies.iter().enumerate() {
            if !direct[index] {
                continue;
            }
            let calls_supported = body.code.iter().all(|op| match *op {
                Op::Call(_, Callee::Fn(id), _, _, 0) => program
                    .fns
                    .get(id.0 as usize)
                    .is_some_and(|body| direct[body.0 as usize]),
                _ => true,
            });
            if !calls_supported {
                direct[index] = false;
                changed = true;
            }
        }
        if !changed {
            return direct;
        }
    }
}

struct DirectParameterAnalysis {
    kinds: Vec<Vec<DirectParameterKind>>,
    aggregate_states: Vec<Vec<Option<Vec<bool>>>>,
}

fn direct_parameter_analysis(program: &Program, direct_bodies: &[bool]) -> DirectParameterAnalysis {
    fn states(
        body_id: BodyId,
        program: &Program,
        parameters: &[Vec<DirectParameterKind>],
        results: &[bool],
        relaxed_projections: bool,
    ) -> Vec<Option<Vec<bool>>> {
        let body = program.body(body_id);
        let mut entry = vec![false; body.registers as usize];
        for (reg, kind) in parameters[body_id.0 as usize].iter().copied().enumerate() {
            entry[reg] = kind == DirectParameterKind::Tree;
        }
        let mut incoming = vec![None; body.code.len()];
        if !body.code.is_empty() {
            incoming[0] = Some(entry);
        }
        let mut work = (!body.code.is_empty())
            .then_some(0)
            .into_iter()
            .collect::<Vec<_>>();
        while let Some(pc) = work.pop() {
            let Some(mut outgoing) = incoming[pc].clone() else {
                continue;
            };
            match body.code[pc] {
                Op::Dup(dst, src) | Op::Load(dst, Root::Local(src)) => {
                    outgoing[dst as usize] = outgoing[src as usize];
                }
                Op::Move(dst, src) | Op::TakeLoad(dst, Root::Local(src)) => {
                    outgoing[dst as usize] = outgoing[src as usize];
                    outgoing[src as usize] = false;
                }
                Op::Store(Root::Local(dst), src) => {
                    outgoing[dst as usize] = outgoing[src as usize];
                }
                Op::TakeStore(Root::Local(dst), src) => {
                    outgoing[dst as usize] = outgoing[src as usize];
                    outgoing[src as usize] = false;
                }
                Op::Project(dst, src, _) => {
                    outgoing[dst as usize] = outgoing[src as usize]
                        && (relaxed_projections || scalar_kind_at(body, pc, dst).is_none());
                }
                Op::TakeProject(dst, src, _) => {
                    outgoing[dst as usize] = outgoing[src as usize]
                        && (relaxed_projections || scalar_kind_at(body, pc, dst).is_none());
                    outgoing[src as usize] = false;
                }
                Op::VariantRef(dst, _, _)
                | Op::Call(dst, Callee::Struct(_) | Callee::Variant(_, _), _, _, 0) => {
                    outgoing[dst as usize] = true;
                }
                Op::Call(dst, Callee::Fn(id), _, _, 0) => {
                    outgoing[dst as usize] = program
                        .fns
                        .get(id.0 as usize)
                        .is_some_and(|body| results[body.0 as usize]);
                }
                Op::Release(reg) => outgoing[reg as usize] = false,
                op => {
                    if let Some(dst) = assigned_reg(op) {
                        outgoing[dst as usize] = false;
                    }
                }
            }
            for successor in op_successors(body, pc) {
                if successor >= body.code.len() {
                    continue;
                }
                let changed = match &mut incoming[successor] {
                    Some(current) => {
                        let mut changed = false;
                        for (current, next) in current.iter_mut().zip(&outgoing) {
                            if *current && !*next {
                                *current = false;
                                changed = true;
                            }
                        }
                        changed
                    }
                    slot @ None => {
                        *slot = Some(outgoing.clone());
                        true
                    }
                };
                if changed {
                    work.push(successor);
                }
            }
        }
        incoming
    }

    fn tree_argument(
        body_id: BodyId,
        mut before: usize,
        mut reg: Reg,
        program: &Program,
        parameters: &[Vec<DirectParameterKind>],
        results: &[bool],
        visiting: &mut Vec<(BodyId, usize, Reg)>,
    ) -> bool {
        let body = program.body(body_id);
        for _ in 0..body.code.len().max(1) {
            if visiting.contains(&(body_id, before, reg)) {
                return false;
            }
            visiting.push((body_id, before, reg));
            let Some((pc, op)) = latest_assignment(body, before, reg) else {
                return (reg < body.params)
                    && parameters[body_id.0 as usize][reg as usize] == DirectParameterKind::Tree;
            };
            match op {
                Op::VariantRef(..)
                | Op::Call(_, Callee::Struct(_) | Callee::Variant(_, _), _, _, 0) => {
                    return true;
                }
                Op::Call(_, Callee::Fn(id), _, _, 0) => {
                    return program
                        .fns
                        .get(id.0 as usize)
                        .is_some_and(|body| results[body.0 as usize]);
                }
                Op::Dup(_, src) | Op::Move(_, src) | Op::TakeProject(_, src, _) => {
                    before = pc;
                    reg = src;
                }
                Op::Load(_, Root::Local(local)) | Op::TakeLoad(_, Root::Local(local)) => {
                    let Some((store_pc, source)) = body.code[..pc]
                        .iter()
                        .copied()
                        .enumerate()
                        .rev()
                        .find_map(|(at, op)| match op {
                            Op::Store(Root::Local(dst), src)
                            | Op::TakeStore(Root::Local(dst), src)
                                if dst == local =>
                            {
                                Some((at, src))
                            }
                            _ => None,
                        })
                    else {
                        return false;
                    };
                    before = store_pc;
                    reg = source;
                }
                _ => return false,
            }
        }
        false
    }

    let mut parameters = program
        .bodies
        .iter()
        .enumerate()
        .map(|(body_id, body)| {
            (0..body.params)
                .map(|reg| match body.scalar_types[reg as usize] {
                    Some(kind) => DirectParameterKind::Scalar(kind.into()),
                    None if direct_bodies[body_id] => DirectParameterKind::Tree,
                    None => DirectParameterKind::Tagged,
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let mut results = direct_bodies.to_vec();
    loop {
        let analyses = program
            .bodies
            .iter()
            .enumerate()
            .map(|(body, _)| states(BodyId(body as u32), program, &parameters, &results, false))
            .collect::<Vec<_>>();
        let mut changed = false;
        for (body_id, body) in program.bodies.iter().enumerate() {
            if results[body_id] {
                let mut saw_return = false;
                let tree_result = body.code.iter().enumerate().all(|(pc, op)| {
                    let Op::Return(reg) = *op else {
                        return true;
                    };
                    let Some(state) = analyses[body_id][pc].as_ref() else {
                        return true;
                    };
                    saw_return = true;
                    state[reg as usize]
                });
                if !saw_return || !tree_result {
                    results[body_id] = false;
                    changed = true;
                }
            }
        }
        for (target, body) in program.bodies.iter().enumerate() {
            for param in 0..body.params as usize {
                if parameters[target][param] != DirectParameterKind::Tree {
                    continue;
                }
                let mut saw_call = false;
                let mut all_tree = true;
                for (caller, caller_body) in program.bodies.iter().enumerate() {
                    for (pc, op) in caller_body.code.iter().copied().enumerate() {
                        let Op::Call(_, Callee::Fn(id), start, count, 0) = op else {
                            continue;
                        };
                        if program.fns.get(id.0 as usize) != Some(&BodyId(target as u32))
                            || param >= count as usize
                        {
                            continue;
                        }
                        if analyses[caller][pc].is_none() {
                            continue;
                        }
                        saw_call = true;
                        let argument_tree = tree_argument(
                            BodyId(caller as u32),
                            pc,
                            start + param as u32,
                            program,
                            &parameters,
                            &results,
                            &mut Vec::new(),
                        );
                        all_tree &= argument_tree;
                    }
                }
                if !saw_call || !all_tree {
                    parameters[target][param] = DirectParameterKind::Tagged;
                    changed = true;
                }
            }
        }
        if !changed {
            let relaxed = program
                .bodies
                .iter()
                .enumerate()
                .map(|(body, _)| states(BodyId(body as u32), program, &parameters, &results, true))
                .collect();
            return DirectParameterAnalysis {
                kinds: parameters,
                aggregate_states: relaxed,
            };
        }
    }
}

fn op_is_native(
    op: Op,
    pc: usize,
    body: &Body,
    kinds: &[Option<ScalarKind>],
    program: &Program,
    direct_bodies: &[bool],
    direct_body: bool,
) -> bool {
    if native_regs(op, program)
        .into_iter()
        .any(|reg| body.holds_resource(pc, reg))
    {
        return false;
    }
    let local = |reg: Reg| !body.cells.contains(&reg);
    match op {
        Op::Int(..)
        | Op::Float(..)
        | Op::Bool(..)
        | Op::Unit(..)
        | Op::Dup(..)
        | Op::Move(..)
        | Op::Release(..)
        | Op::AddInt(..)
        | Op::SubInt(..)
        | Op::MulInt(..)
        | Op::DivInt(..)
        | Op::RemInt(..)
        | Op::AddIntImm(..)
        | Op::SubIntImm(..)
        | Op::MulIntImm(..)
        | Op::DivIntImm(..)
        | Op::RemIntImm(..)
        | Op::NegInt(..)
        | Op::AddFloat(..)
        | Op::SubFloat(..)
        | Op::MulFloat(..)
        | Op::DivFloat(..)
        | Op::NegFloat(..)
        | Op::Not(..)
        | Op::Jump(..)
        | Op::JumpIfFalse(..)
        | Op::JumpIfTrue(..)
        | Op::JumpIfIntGe(..)
        | Op::IncrementInt(..) => true,
        Op::Load(_, Root::Local(src))
        | Op::Borrow(_, Root::Local(src))
        | Op::TakeLoad(_, Root::Local(src)) => local(src),
        Op::Store(Root::Local(dst), _) | Op::TakeStore(Root::Local(dst), _) => local(dst),
        Op::Load(dst, Root::Capture(_)) => {
            kinds[dst as usize].is_some() && native_capture_preloads(body).is_some()
        }
        Op::CheckPlace(Root::Local(root), path) => {
            local(root) && path_regs(program, path).is_some_and(|regs| regs.into_iter().all(local))
        }
        Op::TakePlace(dst, Root::Local(root), path) => {
            local(dst) && local(root) && path_is_empty(program, path)
        }
        Op::TakeReadPath(dst, src, path) => {
            local(dst)
                && local(src)
                && (list_index(program, path).is_some_and(local)
                    || (map_key(program, path).is_some_and(local)
                        && map_read_option(body, pc, dst).is_some()))
        }
        Op::TakeWritePath(Root::Local(root), path, value) => {
            local(root)
                && local(value)
                && (list_index(program, path).is_some_and(local)
                    || map_key(program, path).is_some_and(local))
        }
        Op::TakeProject(dst, src, _) => local(dst) && local(src),
        Op::List(dst, _, 0) => local(dst),
        Op::Closure(dst, closure, captures) => {
            local(dst) && scalar_closure_plan(body, pc, closure, captures, program).is_some()
        }
        Op::Spawn(dst, src) => local(dst) && local(src),
        Op::IterLen(dst, src) => local(dst) && local(src),
        Op::IterElem(dst, src, at) => local(dst) && local(src) && local(at),
        Op::VariantRef(dst, _, _) => local(dst),
        Op::Call(dst, Callee::Struct(_), start, count, 0) => {
            local(dst)
                && start
                    .checked_add(count)
                    .is_some_and(|end| (start..end).all(local))
        }
        Op::Call(dst, Callee::Variant(_, _), start, count, 0) => {
            local(dst)
                && start
                    .checked_add(count)
                    .is_some_and(|end| (start..end).all(local))
        }
        Op::Call(dst, Callee::Fn(id), start, count, 0) => {
            local(dst)
                && start
                    .checked_add(count)
                    .is_some_and(|end| (start..end).all(local))
                && program
                    .fns
                    .get(id.0 as usize)
                    .is_some_and(|body| direct_bodies[body.0 as usize])
        }
        Op::Call(dst, Callee::Builtin(id), start, 2, writebacks) => {
            local(dst)
                && local(start)
                && start.checked_add(1).is_some_and(local)
                && program.builtins.get(id.0 as usize) == Some(&Builtin::ListPush)
                && list_push_writeback(program, writebacks).is_some_and(local)
        }
        Op::Call(dst, Callee::Builtin(id), _, 0, 0) => {
            local(dst) && program.builtins.get(id.0 as usize) == Some(&Builtin::MapNew)
        }
        Op::Call(dst, Callee::Builtin(id), start, 1, 0) => {
            local(dst)
                && local(start)
                && program.builtins.get(id.0 as usize) == Some(&Builtin::TaskJoin)
        }
        Op::IsVariant(dst, src, _, _) => local(dst) && local(src),
        Op::Eq(..) | Op::Ne(..) | Op::Lt(..) | Op::Le(..) | Op::Gt(..) | Op::Ge(..) => true,
        Op::Return(reg) => direct_body || kinds.get(reg as usize).is_some_and(Option::is_some),
        _ => false,
    }
}

fn path_is_empty(program: &Program, path: u32) -> bool {
    program.paths.get(path as usize).is_some_and(Vec::is_empty)
}

fn list_index(program: &Program, path: u32) -> Option<Reg> {
    match program.paths.get(path as usize)?.as_slice() {
        [Proj::Index(reg)] => Some(*reg),
        _ => None,
    }
}

fn map_key(program: &Program, path: u32) -> Option<Reg> {
    match program.paths.get(path as usize)?.as_slice() {
        [Proj::Key(reg)] => Some(*reg),
        _ => None,
    }
}

fn map_read_option(body: &Body, pc: usize, result: Reg) -> Option<EnumId> {
    match body.code.get(pc + 1).copied()? {
        Op::IsVariant(_, src, id, _) if src == result => Some(id),
        _ => None,
    }
}

fn path_regs(program: &Program, path: u32) -> Option<Vec<Reg>> {
    let path = program.paths.get(path as usize)?;
    path.iter()
        .map(|projection| match projection {
            Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => Some(*reg),
            Proj::Field(_) => None,
        })
        .collect()
}

fn list_push_writeback(program: &Program, writebacks: u32) -> Option<Reg> {
    let [writeback] = program.writebacks.get(writebacks as usize)?.as_slice() else {
        return None;
    };
    let Root::Local(root) = writeback.root else {
        return None;
    };
    (writeback.param == 0 && path_is_empty(program, writeback.path)).then_some(root)
}

fn native_regs(op: Op, program: &Program) -> Vec<Reg> {
    match op {
        Op::Int(dst, _) | Op::Float(dst, _) | Op::Bool(dst, _) | Op::Unit(dst) => vec![dst],
        Op::Dup(dst, src)
        | Op::Move(dst, src)
        | Op::AddIntImm(dst, src, _)
        | Op::SubIntImm(dst, src, _)
        | Op::MulIntImm(dst, src, _)
        | Op::DivIntImm(dst, src, _)
        | Op::RemIntImm(dst, src, _)
        | Op::NegInt(dst, src)
        | Op::NegFloat(dst, src)
        | Op::Not(dst, src) => vec![dst, src],
        Op::Release(reg) => vec![reg],
        Op::Load(dst, Root::Local(src))
        | Op::Borrow(dst, Root::Local(src))
        | Op::TakeLoad(dst, Root::Local(src)) => vec![dst, src],
        Op::Load(dst, Root::Capture(_)) => vec![dst],
        Op::Store(Root::Local(dst), src) | Op::TakeStore(Root::Local(dst), src) => vec![dst, src],
        Op::CheckPlace(Root::Local(root), path) => std::iter::once(root)
            .chain(path_regs(program, path).into_iter().flatten())
            .collect(),
        Op::TakePlace(dst, Root::Local(root), _) => vec![dst, root],
        Op::TakeReadPath(dst, src, path) => std::iter::once(dst)
            .chain(std::iter::once(src))
            .chain(path_regs(program, path).into_iter().flatten())
            .collect(),
        Op::TakeWritePath(Root::Local(root), path, value) => std::iter::once(root)
            .chain(std::iter::once(value))
            .chain(path_regs(program, path).into_iter().flatten())
            .collect(),
        Op::List(dst, _, 0) => vec![dst],
        Op::Closure(dst, _, captures) => std::iter::once(dst)
            .chain(
                program
                    .captures
                    .get(captures as usize)
                    .into_iter()
                    .flatten()
                    .filter_map(|source| match source {
                        CaptureSrc::LocalCopy(reg) | CaptureSrc::LocalMove(reg) => Some(*reg),
                        _ => None,
                    }),
            )
            .collect(),
        Op::Spawn(dst, src) => vec![dst, src],
        Op::IterLen(dst, src) => vec![dst, src],
        Op::IterElem(dst, src, at) => vec![dst, src, at],
        Op::VariantRef(dst, _, _) => vec![dst],
        Op::TakeProject(dst, src, _) => vec![dst, src],
        Op::IsVariant(dst, src, _, _) => vec![dst, src],
        Op::Call(dst, Callee::Struct(_), start, count, 0) => {
            std::iter::once(dst).chain(start..start + count).collect()
        }
        Op::Call(dst, Callee::Variant(_, _), start, count, 0) => {
            std::iter::once(dst).chain(start..start + count).collect()
        }
        Op::Call(dst, Callee::Builtin(_), start, count, writebacks) => std::iter::once(dst)
            .chain(start..start + count)
            .chain(list_push_writeback(program, writebacks))
            .collect(),
        Op::AddInt(dst, a, b)
        | Op::SubInt(dst, a, b)
        | Op::MulInt(dst, a, b)
        | Op::DivInt(dst, a, b)
        | Op::RemInt(dst, a, b)
        | Op::AddFloat(dst, a, b)
        | Op::SubFloat(dst, a, b)
        | Op::MulFloat(dst, a, b)
        | Op::DivFloat(dst, a, b)
        | Op::Eq(dst, a, b)
        | Op::Ne(dst, a, b)
        | Op::Lt(dst, a, b)
        | Op::Le(dst, a, b)
        | Op::Gt(dst, a, b)
        | Op::Ge(dst, a, b) => vec![dst, a, b],
        Op::Jump(_) => Vec::new(),
        Op::JumpIfFalse(reg, _)
        | Op::JumpIfTrue(reg, _)
        | Op::IncrementInt(reg, _)
        | Op::Return(reg) => vec![reg],
        Op::JumpIfIntGe(value, limit, _) => vec![value, limit],
        _ => Vec::new(),
    }
}

fn native_cycle_entries(body: &Body, supported: &[bool]) -> Vec<bool> {
    let mut cycle = vec![false; supported.len()];
    for start in 0..supported.len() {
        if !supported[start] {
            continue;
        }
        let mut seen = vec![false; supported.len()];
        let mut work = op_successors(body, start);
        while let Some(pc) = work.pop() {
            if pc == start {
                cycle[start] = true;
                break;
            }
            if pc >= supported.len() || !supported[pc] || std::mem::replace(&mut seen[pc], true) {
                continue;
            }
            work.extend(op_successors(body, pc));
        }
    }
    let mut entries = vec![false; supported.len()];
    for (pc, &is_supported) in supported.iter().enumerate() {
        if !is_supported {
            continue;
        }
        for successor in op_successors(body, pc) {
            if successor <= pc && cycle.get(successor) == Some(&true) {
                entries[successor] = true;
            }
        }
    }
    entries
}

fn cyclic_instructions(body: &Body) -> Vec<bool> {
    let mut cycle = vec![false; body.code.len()];
    for (start, is_cyclic) in cycle.iter_mut().enumerate() {
        let mut seen = vec![false; body.code.len()];
        let mut work = op_successors(body, start);
        while let Some(pc) = work.pop() {
            if pc == start {
                *is_cyclic = true;
                break;
            }
            if pc >= body.code.len() || std::mem::replace(&mut seen[pc], true) {
                continue;
            }
            work.extend(op_successors(body, pc));
        }
    }
    cycle
}

fn function_recurses(program: &Program, start: BodyId) -> bool {
    let mut seen = vec![false; program.bodies.len()];
    let mut work = function_callees(program, start);
    while let Some(body) = work.pop() {
        if body == start {
            return true;
        }
        let index = body.0 as usize;
        if index >= seen.len() || std::mem::replace(&mut seen[index], true) {
            continue;
        }
        work.extend(function_callees(program, body));
    }
    false
}

fn function_callees(program: &Program, body: BodyId) -> Vec<BodyId> {
    program
        .body(body)
        .code
        .iter()
        .filter_map(|op| match *op {
            Op::Call(_, Callee::Fn(id), _, _, _) => program.fns.get(id.0 as usize).copied(),
            _ => None,
        })
        .collect()
}

fn op_successors(body: &Body, pc: usize) -> Vec<usize> {
    match body.code[pc] {
        Op::Jump(target) | Op::IncrementInt(_, target) => vec![target as usize],
        Op::JumpIfFalse(_, target) | Op::JumpIfTrue(_, target) | Op::JumpIfIntGe(_, _, target) => {
            vec![pc + 1, target as usize]
        }
        Op::Return(_) | Op::Panic(_) => Vec::new(),
        _ => vec![pc + 1],
    }
}

fn defined_reg(op: Op) -> Option<Reg> {
    Some(match op {
        Op::Int(dst, _)
        | Op::Float(dst, _)
        | Op::Bool(dst, _)
        | Op::Str(dst, _)
        | Op::Unit(dst)
        | Op::Dup(dst, _)
        | Op::Move(dst, _)
        | Op::Load(dst, _)
        | Op::Borrow(dst, _)
        | Op::TakeLoad(dst, _)
        | Op::AddInt(dst, _, _)
        | Op::SubInt(dst, _, _)
        | Op::MulInt(dst, _, _)
        | Op::DivInt(dst, _, _)
        | Op::RemInt(dst, _, _)
        | Op::AddIntImm(dst, _, _)
        | Op::SubIntImm(dst, _, _)
        | Op::MulIntImm(dst, _, _)
        | Op::DivIntImm(dst, _, _)
        | Op::RemIntImm(dst, _, _)
        | Op::NegInt(dst, _)
        | Op::IncrementInt(dst, _)
        | Op::Not(dst, _)
        | Op::Eq(dst, _, _)
        | Op::Ne(dst, _, _)
        | Op::Lt(dst, _, _)
        | Op::Le(dst, _, _)
        | Op::Gt(dst, _, _)
        | Op::Ge(dst, _, _) => dst,
        Op::Store(Root::Local(dst), _) | Op::TakeStore(Root::Local(dst), _) => dst,
        _ => return None,
    })
}

fn assigned_reg(op: Op) -> Option<Reg> {
    Some(match op {
        Op::Int(dst, _)
        | Op::Float(dst, _)
        | Op::Bool(dst, _)
        | Op::Str(dst, _)
        | Op::Unit(dst)
        | Op::Dup(dst, _)
        | Op::Move(dst, _)
        | Op::FnRef(dst, _)
        | Op::BuiltinRef(dst, _)
        | Op::StructCtorRef(dst, _)
        | Op::VariantRef(dst, _, _)
        | Op::ConstRef(dst, _)
        | Op::Load(dst, _)
        | Op::Borrow(dst, _)
        | Op::TakeLoad(dst, _)
        | Op::AddInt(dst, _, _)
        | Op::SubInt(dst, _, _)
        | Op::MulInt(dst, _, _)
        | Op::DivInt(dst, _, _)
        | Op::RemInt(dst, _, _)
        | Op::AddIntImm(dst, _, _)
        | Op::SubIntImm(dst, _, _)
        | Op::MulIntImm(dst, _, _)
        | Op::DivIntImm(dst, _, _)
        | Op::RemIntImm(dst, _, _)
        | Op::NegInt(dst, _)
        | Op::AddFloat(dst, _, _)
        | Op::SubFloat(dst, _, _)
        | Op::MulFloat(dst, _, _)
        | Op::DivFloat(dst, _, _)
        | Op::RemFloat(dst, _, _)
        | Op::NegFloat(dst, _)
        | Op::Not(dst, _)
        | Op::Eq(dst, _, _)
        | Op::Ne(dst, _, _)
        | Op::Lt(dst, _, _)
        | Op::Le(dst, _, _)
        | Op::Gt(dst, _, _)
        | Op::Ge(dst, _, _)
        | Op::IncrementInt(dst, _)
        | Op::List(dst, _, _)
        | Op::Tuple(dst, _, _)
        | Op::Set(dst)
        | Op::Deque(dst)
        | Op::MapLit(dst, _, _)
        | Op::Closure(dst, _, _)
        | Op::ReadPath(dst, _, _)
        | Op::TakeReadPath(dst, _, _)
        | Op::ReadPlace(dst, _, _)
        | Op::TakePlace(dst, _, _)
        | Op::Project(dst, _, _)
        | Op::TakeProject(dst, _, _)
        | Op::Call(dst, _, _, _, _)
        | Op::CallDefault(dst, _)
        | Op::Concat(dst, _, _)
        | Op::Format(dst, _, _)
        | Op::IsVariant(dst, _, _, _)
        | Op::Some(dst, _)
        | Op::TakeSome(dst, _)
        | Op::None(dst)
        | Op::IterLen(dst, _)
        | Op::IterElem(dst, _, _)
        | Op::IterTake(dst, _, _)
        | Op::Spawn(dst, _) => dst,
        Op::Store(Root::Local(dst), _) | Op::TakeStore(Root::Local(dst), _) => dst,
        _ => return None,
    })
}

fn scalar_kind_at(body: &Body, before: usize, reg: Reg) -> Option<ScalarKind> {
    fn visit(
        body: &Body,
        before: usize,
        reg: Reg,
        visiting: &mut Vec<(usize, Reg)>,
    ) -> Option<ScalarKind> {
        let shape_changes = body.code.iter().copied().any(|op| {
            matches!(
                op,
                Op::VariantRef(dst, _, _)
                    | Op::TakeProject(dst, _, _)
                    | Op::Call(dst, _, _, _, _)
                    if dst == reg
            )
        });
        if !shape_changes && let Some(kind) = body.scalar_types[reg as usize] {
            return Some(kind.into());
        }
        if visiting.contains(&(before, reg)) {
            return None;
        }
        visiting.push((before, reg));
        let definitions: Vec<_> = body
            .code
            .iter()
            .copied()
            .enumerate()
            .filter(|(at, op)| {
                *at != before
                    && assigned_reg(*op) == Some(reg)
                    && op_successors(body, *at)
                        .into_iter()
                        .any(|successor| reaches_without_assignment(body, successor, before, reg))
            })
            .collect();
        if definitions.is_empty() {
            visiting.pop();
            return (reg < body.params)
                .then(|| body.scalar_types[reg as usize].map(ScalarKind::from))
                .flatten();
        }
        let mut found = None;
        for (at, op) in definitions {
            let kind = match op {
                Op::Int(..)
                | Op::AddInt(..)
                | Op::SubInt(..)
                | Op::MulInt(..)
                | Op::DivInt(..)
                | Op::RemInt(..)
                | Op::AddIntImm(..)
                | Op::SubIntImm(..)
                | Op::MulIntImm(..)
                | Op::DivIntImm(..)
                | Op::RemIntImm(..)
                | Op::NegInt(..)
                | Op::IncrementInt(..)
                | Op::IterLen(..) => ScalarKind::Int,
                Op::Float(..)
                | Op::AddFloat(..)
                | Op::SubFloat(..)
                | Op::MulFloat(..)
                | Op::DivFloat(..)
                | Op::RemFloat(..)
                | Op::NegFloat(..) => ScalarKind::Float,
                Op::Bool(..)
                | Op::Not(..)
                | Op::Eq(..)
                | Op::Ne(..)
                | Op::Lt(..)
                | Op::Le(..)
                | Op::Gt(..)
                | Op::Ge(..)
                | Op::IsVariant(..) => ScalarKind::Bool,
                Op::Unit(..) => ScalarKind::Unit,
                Op::Dup(_, src)
                | Op::Move(_, src)
                | Op::Load(_, Root::Local(src))
                | Op::Borrow(_, Root::Local(src))
                | Op::TakeLoad(_, Root::Local(src))
                | Op::Store(Root::Local(_), src)
                | Op::TakeStore(Root::Local(_), src) => visit(body, at, src, visiting)?,
                _ => {
                    visiting.pop();
                    return None;
                }
            };
            match found {
                Some(existing) if existing != kind => {
                    visiting.pop();
                    return None;
                }
                _ => found = Some(kind),
            }
        }
        visiting.pop();
        found
    }

    visit(body, before, reg, &mut Vec::new())
}

fn reaches_without_assignment(body: &Body, from: usize, target: usize, reg: Reg) -> bool {
    let mut seen = vec![false; body.code.len()];
    let mut work = vec![from];
    while let Some(pc) = work.pop() {
        if pc == target {
            return true;
        }
        if pc >= body.code.len() || std::mem::replace(&mut seen[pc], true) {
            continue;
        }
        if assigned_reg(body.code[pc]) == Some(reg) {
            continue;
        }
        work.extend(op_successors(body, pc));
    }
    false
}

fn preserved_registers(body: &Body, program: &Program) -> Vec<Vec<bool>> {
    fn transfer(body: &Body, program: &Program, op: Op, input: &[bool]) -> Vec<bool> {
        let mut state = input.to_vec();
        if let Some(dst) = assigned_reg(op) {
            state[dst as usize] = !body.scalar[dst as usize];
        }
        match op {
            Op::Int(dst, _)
            | Op::Float(dst, _)
            | Op::Bool(dst, _)
            | Op::Unit(dst)
            | Op::AddInt(dst, _, _)
            | Op::SubInt(dst, _, _)
            | Op::MulInt(dst, _, _)
            | Op::DivInt(dst, _, _)
            | Op::RemInt(dst, _, _)
            | Op::AddIntImm(dst, _, _)
            | Op::SubIntImm(dst, _, _)
            | Op::MulIntImm(dst, _, _)
            | Op::DivIntImm(dst, _, _)
            | Op::RemIntImm(dst, _, _)
            | Op::NegInt(dst, _)
            | Op::AddFloat(dst, _, _)
            | Op::SubFloat(dst, _, _)
            | Op::MulFloat(dst, _, _)
            | Op::DivFloat(dst, _, _)
            | Op::RemFloat(dst, _, _)
            | Op::NegFloat(dst, _)
            | Op::Not(dst, _)
            | Op::Eq(dst, _, _)
            | Op::Ne(dst, _, _)
            | Op::Lt(dst, _, _)
            | Op::Le(dst, _, _)
            | Op::Gt(dst, _, _)
            | Op::Ge(dst, _, _)
            | Op::IncrementInt(dst, _)
            | Op::IterLen(dst, _) => state[dst as usize] = false,
            Op::Dup(dst, src) | Op::Load(dst, Root::Local(src)) => {
                state[dst as usize] = input[src as usize];
            }
            Op::Move(dst, src) => {
                state[dst as usize] = input[src as usize];
                state[src as usize] = false;
            }
            Op::Borrow(dst, _) => state[dst as usize] = false,
            Op::TakeLoad(dst, Root::Local(src)) => {
                state[dst as usize] = input[src as usize];
                state[src as usize] = false;
            }
            Op::Store(Root::Local(dst), src) => state[dst as usize] = input[src as usize],
            Op::TakeStore(Root::Local(dst), src) => {
                state[dst as usize] = input[src as usize];
                state[src as usize] = false;
            }
            Op::Release(reg) => state[reg as usize] = false,
            Op::List(_, start, count) | Op::Tuple(_, start, count) => {
                for reg in start..start + count {
                    state[reg as usize] = false;
                }
            }
            Op::MapLit(_, start, count) => {
                for reg in start..start + count * 2 {
                    state[reg as usize] = false;
                }
            }
            Op::Closure(_, _, captures) => {
                for source in &program.captures[captures as usize] {
                    if let CaptureSrc::LocalMove(reg) = *source {
                        state[reg as usize] = false;
                    }
                }
            }
            Op::Spawn(_, src) => state[src as usize] = false,
            Op::TakeReadPath(_, src, _) | Op::TakeProject(_, src, _) | Op::TakeSome(_, src) => {
                state[src as usize] = false;
            }
            Op::TakeWritePath(_, _, src) => state[src as usize] = false,
            Op::TakePlace(_, Root::Local(root), _) => state[root as usize] = false,
            Op::Call(_, Callee::Builtin(id), _, 1, 0)
                if program.builtins.get(id.0 as usize) == Some(&Builtin::TaskJoin) => {}
            Op::Call(_, _, start, count, writebacks) => {
                for reg in start..start + count {
                    state[reg as usize] = false;
                }
                for writeback in &program.writebacks[writebacks as usize] {
                    if let Root::Local(root) = writeback.root {
                        state[root as usize] = !body.scalar[root as usize];
                    }
                }
            }
            _ => {}
        }
        state
    }

    let registers = body.registers as usize;
    let mut states = vec![vec![false; registers]; body.code.len()];
    if states.is_empty() {
        return states;
    }
    for (slot, scalar) in states[0]
        .iter_mut()
        .zip(&body.scalar)
        .take(body.params as usize)
    {
        *slot = !*scalar;
    }
    for &reg in &body.cells {
        states[0][reg as usize] = true;
    }
    let mut out = vec![vec![false; registers]; body.code.len()];
    let mut queued = vec![false; body.code.len()];
    let mut reached = vec![false; body.code.len()];
    let mut work = std::collections::VecDeque::from([0]);
    queued[0] = true;
    reached[0] = true;
    while let Some(pc) = work.pop_front() {
        queued[pc] = false;
        let next = transfer(body, program, body.code[pc], &states[pc]);
        out[pc] = next;
        for successor in op_successors(body, pc) {
            if successor >= body.code.len() {
                continue;
            }
            let mut changed = false;
            for (slot, incoming) in states[successor].iter_mut().zip(&out[pc]) {
                changed |= *incoming && !*slot;
                *slot |= *incoming;
            }
            let first = !std::mem::replace(&mut reached[successor], true);
            if (changed || first) && !std::mem::replace(&mut queued[successor], true) {
                work.push_back(successor);
            }
        }
    }
    for state in &mut states {
        for &reg in &body.cells {
            state[reg as usize] = true;
        }
    }
    states
}

fn latest_definition(body: &Body, before: usize, reg: Reg) -> Option<(usize, Op)> {
    body.code[..before]
        .iter()
        .copied()
        .enumerate()
        .rev()
        .find(|(_, op)| defined_reg(*op) == Some(reg))
}

fn latest_assignment(body: &Body, before: usize, reg: Reg) -> Option<(usize, Op)> {
    body.code[..before]
        .iter()
        .copied()
        .enumerate()
        .rev()
        .find(|(_, op)| assigned_reg(*op) == Some(reg))
}

fn guaranteed_tree_value(
    body: &Body,
    mut before: usize,
    mut reg: Reg,
    program: &Program,
    body_functions: &[Option<FuncRef>],
) -> bool {
    for _ in 0..body.code.len() {
        let Some((pc, op)) = latest_assignment(body, before, reg) else {
            return false;
        };
        match op {
            Op::VariantRef(..)
            | Op::Call(_, Callee::Struct(_) | Callee::Variant(_, _), _, _, 0) => return true,
            Op::Call(_, Callee::Fn(id), _, _, 0) => {
                return program
                    .fns
                    .get(id.0 as usize)
                    .and_then(|body| body_functions.get(body.0 as usize))
                    .is_some_and(Option::is_some);
            }
            Op::Dup(_, src) | Op::Move(_, src) => {
                before = pc;
                reg = src;
            }
            Op::Load(_, Root::Local(local)) | Op::TakeLoad(_, Root::Local(local)) => {
                let Some((store_pc, source)) =
                    body.code[..pc].iter().copied().enumerate().rev().find_map(
                        |(at, op)| match op {
                            Op::Store(Root::Local(dst), src)
                            | Op::TakeStore(Root::Local(dst), src)
                                if dst == local =>
                            {
                                Some((at, src))
                            }
                            _ => None,
                        },
                    )
                else {
                    return false;
                };
                before = store_pc;
                reg = source;
            }
            _ => return false,
        }
    }
    false
}

fn reaches_without_definition(body: &Body, from: usize, target: usize, reg: Reg) -> bool {
    let mut seen = vec![false; body.code.len()];
    let mut work = vec![from];
    while let Some(pc) = work.pop() {
        if pc == target {
            return true;
        }
        if pc >= body.code.len() || std::mem::replace(&mut seen[pc], true) {
            continue;
        }
        if defined_reg(body.code[pc]) == Some(reg) {
            continue;
        }
        work.extend(op_successors(body, pc));
    }
    false
}

fn nonnegative_at(body: &Body, before: usize, reg: Reg) -> bool {
    fn visit(body: &Body, before: usize, reg: Reg, visiting: &mut Vec<(usize, Reg)>) -> bool {
        if visiting.contains(&(before, reg)) {
            return false;
        }
        visiting.push((before, reg));
        let Some((at, op)) = latest_definition(body, before, reg) else {
            visiting.pop();
            return false;
        };
        let later_preserves = body.code[at + 1..]
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, later)| defined_reg(*later) == Some(reg))
            .all(|(offset, later)| {
                let pc = at + 1 + offset;
                !op_successors(body, pc)
                    .into_iter()
                    .any(|successor| reaches_without_definition(body, successor, before, reg))
                    || matches!(later, Op::IncrementInt(_, _))
            });
        let result = later_preserves
            && match op {
                Op::Int(_, value) => value >= 0,
                Op::Dup(_, src)
                | Op::Move(_, src)
                | Op::Load(_, Root::Local(src))
                | Op::Borrow(_, Root::Local(src))
                | Op::TakeLoad(_, Root::Local(src))
                | Op::Store(Root::Local(_), src)
                | Op::TakeStore(Root::Local(_), src)
                | Op::IncrementInt(src, _) => visit(body, at, src, visiting),
                Op::AddInt(_, a, b) | Op::MulInt(_, a, b) => {
                    visit(body, at, a, visiting) && visit(body, at, b, visiting)
                }
                Op::AddIntImm(_, src, value) | Op::MulIntImm(_, src, value) if value >= 0 => {
                    visit(body, at, src, visiting)
                }
                Op::SubIntImm(_, src, value) if value <= 0 => visit(body, at, src, visiting),
                Op::RemIntImm(_, src, divisor) if divisor > 0 => visit(body, at, src, visiting),
                _ => false,
            };
        visiting.pop();
        result
    }

    visit(body, before, reg, &mut Vec::new())
}

fn nonnegative_remainder_bound(body: &Body, before: usize, reg: Reg) -> Option<u64> {
    fn visit(
        body: &Body,
        before: usize,
        reg: Reg,
        visiting: &mut Vec<(usize, Reg)>,
    ) -> Option<u64> {
        if visiting.contains(&(before, reg)) {
            return None;
        }
        visiting.push((before, reg));
        let (at, op) = latest_definition(body, before, reg)?;
        let result = match op {
            Op::Int(_, value) if value >= 0 => Some(value as u64),
            Op::RemIntImm(_, src, divisor) if divisor > 0 && nonnegative_at(body, at, src) => {
                Some(divisor as u64 - 1)
            }
            Op::AddIntImm(_, src, immediate) if immediate >= 0 => visit(body, at, src, visiting)
                .and_then(|bound| bound.checked_add(immediate as u64))
                .filter(|bound| *bound <= i64::MAX as u64),
            Op::MulIntImm(_, src, immediate) if immediate >= 0 => visit(body, at, src, visiting)
                .and_then(|bound| bound.checked_mul(immediate as u64))
                .filter(|bound| *bound <= i64::MAX as u64),
            Op::Dup(_, src)
            | Op::Move(_, src)
            | Op::Load(_, Root::Local(src))
            | Op::Borrow(_, Root::Local(src))
            | Op::TakeLoad(_, Root::Local(src))
            | Op::Store(Root::Local(_), src)
            | Op::TakeStore(Root::Local(_), src) => visit(body, at, src, visiting),
            _ => None,
        };
        visiting.pop();
        result
    }

    visit(body, before, reg, &mut Vec::new())
}

#[derive(Clone, Copy)]
struct ListGuard {
    owner: Reg,
    minimum_len: u64,
}

fn can_reach(body: &Body, from: usize, target: usize) -> bool {
    let mut seen = vec![false; body.code.len()];
    let mut work = vec![from];
    while let Some(pc) = work.pop() {
        if pc == target {
            return true;
        }
        if pc >= body.code.len() || std::mem::replace(&mut seen[pc], true) {
            continue;
        }
        work.extend(op_successors(body, pc));
    }
    false
}

fn borrowed_list_origin(body: &Body, before: usize, reg: Reg) -> Option<(usize, Reg)> {
    fn visit(
        body: &Body,
        before: usize,
        reg: Reg,
        visiting: &mut Vec<(usize, Reg)>,
    ) -> Option<(usize, Reg)> {
        if visiting.contains(&(before, reg)) {
            return None;
        }
        visiting.push((before, reg));
        let (at, op) = latest_definition(body, before, reg)?;
        let origin = match op {
            Op::Borrow(_, Root::Local(owner)) => Some((at, owner)),
            Op::Dup(_, src) | Op::Move(_, src) => visit(body, at, src, visiting),
            _ => None,
        };
        visiting.pop();
        origin
    }

    visit(body, before, reg, &mut Vec::new())
}

fn borrowed_list_owner(body: &Body, before: usize, reg: Reg) -> Option<Reg> {
    borrowed_list_origin(body, before, reg).map(|(_, owner)| owner)
}

fn invalidates_list_root(op: Op, owner: Reg, program: &Program) -> bool {
    match op {
        Op::Dup(_, src) | Op::Move(_, src) if src == owner => true,
        Op::Load(_, Root::Local(src)) | Op::TakeLoad(_, Root::Local(src)) if src == owner => true,
        Op::Store(Root::Local(dst), _) | Op::TakeStore(Root::Local(dst), _) if dst == owner => true,
        Op::TakePlace(_, Root::Local(root), _) if root == owner => true,
        Op::Release(reg) if reg == owner => true,
        Op::Call(_, _, _, _, writebacks) => list_push_writeback(program, writebacks) == Some(owner),
        _ => false,
    }
}

fn native_list_guards(
    body: &Body,
    program: &Program,
    entries: &[bool],
) -> (Vec<Vec<ListGuard>>, Vec<Option<Reg>>, Vec<bool>) {
    let mut guards = vec![Vec::<ListGuard>::new(); body.code.len()];
    let mut guarded = vec![None; body.code.len()];
    let mut guarded_borrows = vec![false; body.code.len()];
    for (pc, op) in body.code.iter().copied().enumerate() {
        let (owner, path) = match op {
            Op::TakeReadPath(_, src, path) => {
                let Some(owner) = borrowed_list_owner(body, pc, src) else {
                    continue;
                };
                (owner, path)
            }
            Op::TakeWritePath(Root::Local(owner), path, _) => (owner, path),
            _ => continue,
        };
        let Some(index) = list_index(program, path) else {
            continue;
        };
        let Some(minimum_len) =
            nonnegative_remainder_bound(body, pc, index).and_then(|maximum| maximum.checked_add(1))
        else {
            continue;
        };
        let Some(header) = entries
            .iter()
            .enumerate()
            .filter(|(header, entry)| {
                **entry && can_reach(body, *header, pc) && can_reach(body, pc, *header)
            })
            .map(|(header, _)| header)
            .max()
        else {
            continue;
        };
        let cycle_invalidates = body
            .code
            .iter()
            .copied()
            .enumerate()
            .any(|(at, candidate)| {
                can_reach(body, header, at)
                    && can_reach(body, at, header)
                    && invalidates_list_root(candidate, owner, program)
            });
        if cycle_invalidates {
            continue;
        }
        if let Some(guard) = guards[header].iter_mut().find(|guard| guard.owner == owner) {
            guard.minimum_len = guard.minimum_len.max(minimum_len);
        } else {
            guards[header].push(ListGuard { owner, minimum_len });
        }
        guarded[pc] = Some(owner);
        if let Op::TakeReadPath(_, borrowed, _) = op
            && let Some((at, _)) = borrowed_list_origin(body, pc, borrowed)
        {
            guarded_borrows[at] = true;
        }
    }
    (guards, guarded, guarded_borrows)
}

fn fused_aggregate_pairs(
    body: &Body,
    native: &[bool],
    entries: &[bool],
) -> (Vec<Option<FusedAggregatePair>>, Vec<bool>) {
    fn unary(op: Op) -> Option<(Reg, Reg, PackedKind)> {
        match op {
            Op::Call(dst, Callee::Struct(id), start, 1, 0) => {
                Some((dst, start, PackedKind::Struct(id)))
            }
            Op::Call(dst, Callee::Variant(id, variant), start, 1, 0) => {
                Some((dst, start, PackedKind::Enum(id, variant)))
            }
            _ => None,
        }
    }

    fn fallthrough_only(body: &Body, pc: usize) -> bool {
        body.code
            .iter()
            .enumerate()
            .filter(|(at, _)| op_successors(body, *at).contains(&pc))
            .map(|(at, _)| at)
            .eq(std::iter::once(pc - 1))
    }

    let mut fused = vec![None; body.code.len()];
    let mut skipped = vec![false; body.code.len()];
    for pc in 0..body.code.len().saturating_sub(2) {
        let Some((first_dst, source, first)) = unary(body.code[pc]) else {
            continue;
        };
        let Op::Move(intermediate, moved) = body.code[pc + 1] else {
            continue;
        };
        let Some((final_dst, second_source, second)) = unary(body.code[pc + 2]) else {
            continue;
        };
        let mut registers = [first_dst, intermediate, final_dst, source];
        registers.sort_unstable();
        if moved != first_dst
            || second_source != intermediate
            || registers.windows(2).any(|pair| pair[0] == pair[1])
            || (pc..=pc + 2).any(|at| !native[at])
            || entries[pc + 1]
            || entries[pc + 2]
            || !fallthrough_only(body, pc + 1)
            || !fallthrough_only(body, pc + 2)
        {
            continue;
        }
        fused[pc] = Some(FusedAggregatePair {
            first_dst,
            intermediate,
            final_dst,
            source,
            first,
            second,
        });
        skipped[pc + 1] = true;
        skipped[pc + 2] = true;
    }
    (fused, skipped)
}

fn aggregate_construction(op: Op) -> Option<(Reg, Reg, u32, PackedKind)> {
    match op {
        Op::Call(dst, Callee::Struct(id), start, count, 0) => {
            Some((dst, start, count, PackedKind::Struct(id)))
        }
        Op::Call(dst, Callee::Variant(id, variant), start, count, 0) => {
            Some((dst, start, count, PackedKind::Enum(id, variant)))
        }
        Op::VariantRef(dst, id, variant) => Some((dst, 0, 0, PackedKind::Enum(id, variant))),
        _ => None,
    }
}

fn collect_tree_schemas(program: &Program) -> (Vec<TreeSchema>, Vec<Vec<u8>>) {
    let mut schemas = Vec::new();
    let mut schema_tags = Vec::new();
    for body in &program.bodies {
        for (pc, op) in body.code.iter().copied().enumerate() {
            let Some((_, start, fields, kind)) = aggregate_construction(op) else {
                continue;
            };
            let schema = TreeSchema::new(kind, fields, None);
            if !schemas.contains(&schema) {
                schemas.push(schema);
                schema_tags.push(
                    (start..start + fields)
                        .map(|reg| {
                            scalar_kind_at(body, pc, reg).map_or(SLOT_TREE_OBJECT, ScalarKind::tag)
                                as u8
                        })
                        .collect(),
                );
            }
        }
    }
    for body in &program.bodies {
        for ops in body.code.windows(3) {
            let Some((inner_dst, _, inner_fields, inner_kind)) = aggregate_construction(ops[0])
            else {
                continue;
            };
            let Op::Move(intermediate, moved) = ops[1] else {
                continue;
            };
            let Some((_, outer_start, 1, outer_kind)) = aggregate_construction(ops[2]) else {
                continue;
            };
            if moved != inner_dst || outer_start != intermediate {
                continue;
            }
            let inner = TreeAggregate::simple_schema(&schemas, inner_kind, inner_fields)
                .expect("simple tree schema was collected first");
            let schema = TreeSchema::new(outer_kind, 1, Some(inner));
            if !schemas.contains(&schema) {
                schemas.push(schema);
                schema_tags.push(vec![SLOT_TREE_OBJECT as u8]);
            }
        }
    }
    (schemas, schema_tags)
}

fn fused_tree_wrappers(
    body: &Body,
    native: &[bool],
    entries: &[bool],
    schemas: &[TreeSchema],
) -> (Vec<Option<FusedTreeWrapper>>, Vec<bool>) {
    fn fallthrough_only(body: &Body, pc: usize) -> bool {
        body.code
            .iter()
            .enumerate()
            .filter(|(at, _)| op_successors(body, *at).contains(&pc))
            .map(|(at, _)| at)
            .eq(std::iter::once(pc - 1))
    }

    let mut fused = vec![None; body.code.len()];
    let mut skipped = vec![false; body.code.len()];
    for pc in 0..body.code.len().saturating_sub(2) {
        let Some((inner_dst, start, count, inner_kind)) = aggregate_construction(body.code[pc])
        else {
            continue;
        };
        let Op::Move(intermediate, moved) = body.code[pc + 1] else {
            continue;
        };
        let Some((final_dst, outer_start, 1, outer_kind)) =
            aggregate_construction(body.code[pc + 2])
        else {
            continue;
        };
        let outputs = [inner_dst, intermediate, final_dst];
        if moved != inner_dst
            || outer_start != intermediate
            || outputs[0] == outputs[1]
            || outputs[0] == outputs[2]
            || outputs[1] == outputs[2]
            || (start..start + count).any(|reg| outputs.contains(&reg))
            || (pc..=pc + 2).any(|at| !native[at])
            || entries[pc + 1]
            || entries[pc + 2]
            || !fallthrough_only(body, pc + 1)
            || !fallthrough_only(body, pc + 2)
        {
            continue;
        }
        let inner = TreeAggregate::simple_schema(schemas, inner_kind, count)
            .expect("inner tree schema exists");
        let expected = TreeSchema::new(outer_kind, 1, Some(inner));
        let schema = schemas
            .iter()
            .position(|candidate| *candidate == expected)
            .and_then(|schema| u32::try_from(schema).ok())
            .expect("fused tree schema exists");
        fused[pc] = Some(FusedTreeWrapper {
            inner_dst,
            intermediate,
            final_dst,
            start,
            count,
            schema,
        });
        skipped[pc + 1] = true;
        skipped[pc + 2] = true;
    }
    (fused, skipped)
}

fn direct_guarded_returns(body: &Body, schemas: &[TreeSchema]) -> Vec<DirectGuardedReturn> {
    #[derive(Clone)]
    struct State {
        pc: usize,
        registers: Vec<DirectAbstract>,
        locals: Vec<DirectAbstract>,
        conditions: Vec<DirectCondition>,
    }

    fn scalar_eq(a: DirectAbstract, b: DirectAbstract) -> Option<DirectPredicate> {
        match (a, b) {
            (DirectAbstract::Param(param), DirectAbstract::Scalar(value))
            | (DirectAbstract::Scalar(value), DirectAbstract::Param(param)) => {
                Some(DirectPredicate::ScalarEq { param, value })
            }
            _ => None,
        }
    }

    let mut registers = vec![DirectAbstract::Unknown; body.registers as usize];
    for param in 0..body.params {
        registers[param as usize] = DirectAbstract::Param(param);
    }
    let mut pending = vec![State {
        pc: 0,
        registers,
        locals: vec![DirectAbstract::Unknown; body.registers as usize],
        conditions: Vec::new(),
    }];
    let mut summaries = Vec::new();
    let mut transitions = 0;
    let transition_limit = body.code.len().saturating_mul(32).max(32);
    while let Some(mut state) = pending.pop() {
        while let Some(op) = body.code.get(state.pc).copied() {
            transitions += 1;
            if transitions > transition_limit || state.conditions.len() > 3 {
                break;
            }
            let next = state.pc + 1;
            match op {
                Op::Int(dst, value) => {
                    state.registers[dst as usize] = DirectAbstract::Scalar(NativeValue::Int(value));
                }
                Op::Bool(dst, value) => {
                    state.registers[dst as usize] =
                        DirectAbstract::Scalar(NativeValue::Bool(value));
                }
                Op::Unit(dst) => {
                    state.registers[dst as usize] = DirectAbstract::Scalar(NativeValue::Unit);
                }
                Op::VariantRef(dst, id, variant) => {
                    let schema =
                        TreeAggregate::simple_schema(schemas, PackedKind::Enum(id, variant), 0)
                            .expect("zero-field enum has a tree schema");
                    state.registers[dst as usize] = DirectAbstract::EmptyTree(schema);
                }
                Op::Dup(dst, src) | Op::Load(dst, Root::Local(src)) => {
                    state.registers[dst as usize] = state
                        .locals
                        .get(src as usize)
                        .copied()
                        .unwrap_or(state.registers[src as usize]);
                    if matches!(op, Op::Dup(..)) {
                        state.registers[dst as usize] = state.registers[src as usize];
                    }
                }
                Op::Move(dst, src) => {
                    state.registers[dst as usize] = state.registers[src as usize];
                    state.registers[src as usize] = DirectAbstract::Unknown;
                }
                Op::Store(Root::Local(dst), src) => {
                    state.locals[dst as usize] = state.registers[src as usize];
                }
                Op::TakeStore(Root::Local(dst), src) => {
                    state.locals[dst as usize] = state.registers[src as usize];
                    state.registers[src as usize] = DirectAbstract::Unknown;
                }
                Op::TakeLoad(dst, Root::Local(src)) => {
                    state.registers[dst as usize] = state.locals[src as usize];
                    state.locals[src as usize] = DirectAbstract::Unknown;
                }
                Op::Eq(dst, a, b) => {
                    state.registers[dst as usize] =
                        scalar_eq(state.registers[a as usize], state.registers[b as usize])
                            .map_or(DirectAbstract::Unknown, DirectAbstract::Predicate);
                }
                Op::IsVariant(dst, src, id, variant) => {
                    state.registers[dst as usize] = match state.registers[src as usize] {
                        DirectAbstract::Param(param) => {
                            DirectAbstract::Predicate(DirectPredicate::Variant {
                                param,
                                id,
                                variant,
                            })
                        }
                        _ => DirectAbstract::Unknown,
                    };
                }
                Op::Release(reg) => {
                    state.registers[reg as usize] = DirectAbstract::Unknown;
                }
                Op::Jump(target) => {
                    state.pc = target as usize;
                    continue;
                }
                Op::JumpIfFalse(reg, target) | Op::JumpIfTrue(reg, target) => {
                    let DirectAbstract::Predicate(predicate) = state.registers[reg as usize] else {
                        break;
                    };
                    let taken_value = matches!(op, Op::JumpIfTrue(..));
                    let mut taken = state.clone();
                    taken.pc = target as usize;
                    taken.conditions.push(DirectCondition {
                        branch: state.pc,
                        predicate,
                        expected: taken_value,
                    });
                    pending.push(taken);
                    state.conditions.push(DirectCondition {
                        branch: state.pc,
                        predicate,
                        expected: !taken_value,
                    });
                }
                Op::Return(reg) => {
                    let result = match state.registers[reg as usize] {
                        DirectAbstract::Scalar(value) => DirectConstant::Scalar(value),
                        DirectAbstract::EmptyTree(schema) => DirectConstant::EmptyTree(schema),
                        _ => break,
                    };
                    let path_conditions = state.conditions.clone();
                    let positive_variants = state
                        .conditions
                        .iter()
                        .filter_map(
                            |condition| match (&condition.predicate, condition.expected) {
                                (DirectPredicate::Variant { param, id, variant }, true) => {
                                    Some((*param, *id, *variant))
                                }
                                _ => None,
                            },
                        )
                        .collect::<Vec<_>>();
                    state.conditions.retain(|condition| {
                        condition.expected
                            || !matches!(
                                &condition.predicate,
                                DirectPredicate::Variant { param, id, variant }
                                    if positive_variants.iter().any(
                                        |(positive_param, positive_id, positive_variant)| {
                                            param == positive_param
                                                && id == positive_id
                                                && variant != positive_variant
                                        }
                                    )
                            )
                    });
                    let summary = DirectGuardedReturn {
                        conditions: state.conditions,
                        path_conditions,
                        result,
                    };
                    let safe_negative_variants = summary.conditions.iter().all(|condition| {
                        condition.expected
                            || !matches!(condition.predicate, DirectPredicate::Variant { .. })
                            || summary.conditions.iter().any(|positive| {
                                positive.expected
                                    && matches!(
                                        (&condition.predicate, &positive.predicate),
                                        (
                                            DirectPredicate::Variant { param, .. },
                                            DirectPredicate::Variant {
                                                param: positive,
                                                ..
                                            }
                                        ) if param == positive
                                    )
                            })
                    });
                    if safe_negative_variants && !summaries.contains(&summary) {
                        summaries.push(summary);
                    }
                    break;
                }
                _ => break,
            }
            state.pc = next;
        }
    }
    summaries
}

fn fused_struct_projects(
    body: &Body,
    native: &[bool],
    entries: &[bool],
) -> (Vec<Option<FusedStruct>>, Vec<bool>) {
    fn only_fallthrough_predecessor(body: &Body, pc: usize) -> bool {
        let predecessors: Vec<_> = body
            .code
            .iter()
            .enumerate()
            .filter_map(|(at, _)| op_successors(body, at).contains(&pc).then_some(at))
            .collect();
        predecessors.as_slice() == [pc - 1]
    }

    fn scalar_shuffle(body: &Body, pc: usize, forbidden: [Reg; 3]) -> bool {
        let (dst, src) = match body.code[pc] {
            Op::Dup(dst, src)
            | Op::Move(dst, src)
            | Op::Load(dst, Root::Local(src))
            | Op::TakeLoad(dst, Root::Local(src))
            | Op::Store(Root::Local(dst), src)
            | Op::TakeStore(Root::Local(dst), src) => (dst, src),
            _ => return false,
        };
        !forbidden.contains(&dst)
            && !forbidden.contains(&src)
            && scalar_kind_at(body, pc, src).is_some()
    }

    let mut fused = vec![None; body.code.len()];
    let mut skipped = vec![false; body.code.len()];
    for pc in 0..body.code.len() {
        if skipped[pc] {
            continue;
        }
        let Op::Call(construct, Callee::Struct(id), start, count, 0) = body.code[pc] else {
            continue;
        };
        let Some(store_pc) = pc.checked_add(1) else {
            continue;
        };
        let Some(Op::TakeStore(Root::Local(local), stored)) = body.code.get(store_pc).copied()
        else {
            continue;
        };
        if stored != construct {
            continue;
        }

        for middle in 0..=1 {
            let take_pc = pc + 2 + middle;
            let project_pc = take_pc + 1;
            let Some(Op::TakeLoad(taken, Root::Local(loaded))) = body.code.get(take_pc).copied()
            else {
                continue;
            };
            let Some(Op::TakeProject(project, source, field)) = body.code.get(project_pc).copied()
            else {
                continue;
            };
            if loaded != local || source != taken || field >= count {
                continue;
            }
            let mut transfer_regs = [project, construct, local, taken];
            transfer_regs.sort_unstable();
            if transfer_regs.windows(2).any(|pair| pair[0] == pair[1]) {
                continue;
            }
            if project_pc + 1 >= body.code.len()
                || (pc..=project_pc).any(|at| !native[at] || skipped[at])
                || (store_pc..=project_pc)
                    .any(|at| entries[at] || !only_fallthrough_predecessor(body, at))
                || (middle == 1 && !scalar_shuffle(body, pc + 2, [local, taken, project]))
            {
                continue;
            }
            fused[pc] = Some(FusedStruct {
                project,
                construct,
                local,
                taken,
                start,
                count,
                id,
                field,
            });
            skipped[store_pc] = true;
            skipped[take_pc] = true;
            skipped[project_pc] = true;
            break;
        }
    }
    (fused, skipped)
}

fn declare_helpers(module: &mut JITModule) -> Result<NativeHelpers, String> {
    let pointer = module.target_config().pointer_type();
    let mut construct = module.make_signature();
    construct.params.push(AbiParam::new(pointer));
    for _ in 0..4 {
        construct.params.push(AbiParam::new(types::I32));
    }
    construct.returns.push(AbiParam::new(types::I32));

    let mut construct_project = module.make_signature();
    construct_project.params.push(AbiParam::new(pointer));
    for _ in 0..8 {
        construct_project.params.push(AbiParam::new(types::I32));
    }
    construct_project.returns.push(AbiParam::new(types::I32));

    let mut construct_enum = module.make_signature();
    construct_enum.params.push(AbiParam::new(pointer));
    for _ in 0..5 {
        construct_enum.params.push(AbiParam::new(types::I32));
    }
    construct_enum.returns.push(AbiParam::new(types::I32));

    let mut construct_pair = module.make_signature();
    construct_pair.params.push(AbiParam::new(pointer));
    for _ in 0..10 {
        construct_pair.params.push(AbiParam::new(types::I32));
    }
    construct_pair.returns.push(AbiParam::new(types::I32));

    let mut take_project = module.make_signature();
    take_project.params.push(AbiParam::new(pointer));
    for _ in 0..3 {
        take_project.params.push(AbiParam::new(types::I32));
    }
    take_project.returns.push(AbiParam::new(types::I32));

    let mut clone_object = module.make_signature();
    clone_object.params.push(AbiParam::new(pointer));
    clone_object.params.push(AbiParam::new(types::I32));
    clone_object.params.push(AbiParam::new(types::I32));
    clone_object.returns.push(AbiParam::new(types::I32));

    let mut new_object = module.make_signature();
    new_object.params.push(AbiParam::new(pointer));
    new_object.params.push(AbiParam::new(types::I32));
    new_object.returns.push(AbiParam::new(types::I32));

    let mut suspend = module.make_signature();
    suspend.params.push(AbiParam::new(pointer));
    suspend.params.push(AbiParam::new(pointer));
    suspend.params.push(AbiParam::new(pointer));
    for _ in 0..7 {
        suspend.params.push(AbiParam::new(types::I32));
    }
    suspend.returns.push(AbiParam::new(types::I32));

    let mut record_trap = module.make_signature();
    record_trap.params.push(AbiParam::new(pointer));
    for _ in 0..3 {
        record_trap.params.push(AbiParam::new(types::I32));
    }
    record_trap.returns.push(AbiParam::new(types::I32));

    let mut tree_construct = module.make_signature();
    tree_construct.params.push(AbiParam::new(pointer));
    tree_construct.params.push(AbiParam::new(pointer));
    for _ in 0..5 {
        tree_construct.params.push(AbiParam::new(types::I32));
    }
    tree_construct.returns.push(AbiParam::new(types::I32));

    Ok(NativeHelpers {
        construct_struct: module
            .declare_function(STRUCT_HELPER, Linkage::Import, &construct)
            .map_err(|error| error.to_string())?,
        construct_project: module
            .declare_function(STRUCT_PROJECT_HELPER, Linkage::Import, &construct_project)
            .map_err(|error| error.to_string())?,
        construct_enum: module
            .declare_function(ENUM_HELPER, Linkage::Import, &construct_enum)
            .map_err(|error| error.to_string())?,
        construct_pair: module
            .declare_function(AGGREGATE_PAIR_HELPER, Linkage::Import, &construct_pair)
            .map_err(|error| error.to_string())?,
        take_project: module
            .declare_function(TAKE_PROJECT_HELPER, Linkage::Import, &take_project)
            .map_err(|error| error.to_string())?,
        list_push: module
            .declare_function(LIST_PUSH_HELPER, Linkage::Import, &construct)
            .map_err(|error| error.to_string())?,
        clone_object: module
            .declare_function(CLONE_HELPER, Linkage::Import, &clone_object)
            .map_err(|error| error.to_string())?,
        list_read: module
            .declare_function(LIST_READ_HELPER, Linkage::Import, &take_project)
            .map_err(|error| error.to_string())?,
        list_write: module
            .declare_function(LIST_WRITE_HELPER, Linkage::Import, &take_project)
            .map_err(|error| error.to_string())?,
        list_new: module
            .declare_function(LIST_NEW_HELPER, Linkage::Import, &new_object)
            .map_err(|error| error.to_string())?,
        map_new: module
            .declare_function(MAP_NEW_HELPER, Linkage::Import, &new_object)
            .map_err(|error| error.to_string())?,
        map_read: module
            .declare_function(MAP_READ_HELPER, Linkage::Import, &construct)
            .map_err(|error| error.to_string())?,
        map_write: module
            .declare_function(MAP_WRITE_HELPER, Linkage::Import, &construct)
            .map_err(|error| error.to_string())?,
        is_variant: module
            .declare_function(IS_VARIANT_HELPER, Linkage::Import, &construct)
            .map_err(|error| error.to_string())?,
        release: module
            .declare_function(RELEASE_HELPER, Linkage::Import, &new_object)
            .map_err(|error| error.to_string())?,
        closure: module
            .declare_function(CLOSURE_HELPER, Linkage::Import, &take_project)
            .map_err(|error| error.to_string())?,
        spawn: module
            .declare_function(SPAWN_HELPER, Linkage::Import, &take_project)
            .map_err(|error| error.to_string())?,
        iter_len: module
            .declare_function(ITER_LEN_HELPER, Linkage::Import, &clone_object)
            .map_err(|error| error.to_string())?,
        iter_elem: module
            .declare_function(ITER_ELEM_HELPER, Linkage::Import, &take_project)
            .map_err(|error| error.to_string())?,
        task_join: module
            .declare_function(TASK_JOIN_HELPER, Linkage::Import, &clone_object)
            .map_err(|error| error.to_string())?,
        suspend_call: module
            .declare_function(SUSPEND_CALL_HELPER, Linkage::Import, &suspend)
            .map_err(|error| error.to_string())?,
        record_trap: module
            .declare_function(RECORD_TRAP_HELPER, Linkage::Import, &record_trap)
            .map_err(|error| error.to_string())?,
        tree_construct: module
            .declare_function(TREE_CONSTRUCT_HELPER, Linkage::Import, &tree_construct)
            .map_err(|error| error.to_string())?,
    })
}

struct BodyCompile<'a> {
    id: BodyId,
    function: cranelift::module::FuncId,
    functions: &'a [Option<cranelift::module::FuncId>],
    body: &'a Body,
    program: &'a Program,
    tree_schemas: &'a [TreeSchema],
    tree_schema_tags: &'a [Vec<u8>],
    direct_parameter_kinds: &'a [Vec<DirectParameterKind>],
    direct_aggregate_states: &'a [Vec<Option<Vec<bool>>>],
    machine_stride: u32,
    guarded_returns: &'a [Vec<DirectGuardedReturn>],
    kinds: &'a [Option<ScalarKind>],
    native: &'a [bool],
    entries: &'a [bool],
    direct: bool,
    specialized_direct: bool,
}

fn compile_body(
    module: &mut JITModule,
    helpers: &NativeHelpers,
    plan: BodyCompile<'_>,
) -> Result<(), String> {
    let BodyCompile {
        id: body_id,
        function: id,
        functions,
        body,
        program,
        tree_schemas,
        tree_schema_tags,
        direct_parameter_kinds,
        direct_aggregate_states,
        machine_stride,
        guarded_returns,
        kinds,
        native,
        entries,
        direct,
        specialized_direct,
    } = plan;
    let (list_guards, guarded_lists, guarded_borrows) = native_list_guards(body, program, entries);
    let (fused_structs, struct_skipped) = fused_struct_projects(body, native, entries);
    let (fused_pairs, pair_skipped) = if direct {
        (vec![None; body.code.len()], vec![false; body.code.len()])
    } else {
        fused_aggregate_pairs(body, native, entries)
    };
    let (fused_tree_wrappers, wrapper_skipped) = if direct {
        fused_tree_wrappers(body, native, entries, tree_schemas)
    } else {
        (vec![None; body.code.len()], vec![false; body.code.len()])
    };
    let skipped: Vec<_> = struct_skipped
        .into_iter()
        .zip(pair_skipped)
        .zip(wrapper_skipped)
        .map(|((structure, pair), wrapper)| structure || pair || wrapper)
        .collect();
    let live_in = crate::vm::memory::live_in(program, body);
    let preserved = preserved_registers(body, program);
    let compact_direct = specialized_direct
        && direct_static_tree_body(body_id, direct_parameter_kinds, guarded_returns);
    let spill_at: Vec<Vec<bool>> = if compact_direct {
        live_in
    } else {
        live_in
            .iter()
            .zip(&preserved)
            .map(|(live, preserved)| {
                live.iter()
                    .zip(preserved)
                    .map(|(live, preserved)| *live || *preserved)
                    .collect()
            })
            .collect()
    };
    let pointer = module.target_config().pointer_type();
    let mut signature = module.make_signature();
    signature.params.push(AbiParam::new(pointer));
    signature.params.push(AbiParam::new(pointer));
    if specialized_direct {
        signature.params.push(AbiParam::new(pointer));
        signature.params.push(AbiParam::new(types::I32));
        for kind in &direct_parameter_kinds[body_id.0 as usize] {
            signature.params.push(AbiParam::new(types::I64));
            if *kind == DirectParameterKind::Tagged {
                signature.params.push(AbiParam::new(types::I64));
            }
        }
        signature.returns.push(AbiParam::new(types::I64));
        signature.returns.push(AbiParam::new(types::I64));
        signature.call_conv = CallConv::SystemV;
    } else {
        signature.params.push(AbiParam::new(pointer));
    }
    let mut context = module.make_context();
    context.func.signature = signature;
    context.func.name = UserFuncName::user(0, id.as_u32());
    let mut function_context = cranelift::frontend::FunctionBuilderContext::new();
    {
        let mut builder = FunctionBuilder::new(&mut context.func, &mut function_context);
        let entry = builder.create_block();
        let mut leaders = entries.to_vec();
        if !leaders.is_empty() {
            leaders[0] = true;
        }
        for (pc, op) in body.code.iter().copied().enumerate() {
            match op {
                Op::Jump(target) | Op::IncrementInt(_, target) => {
                    leaders[target as usize] = true;
                    if let Some(leader) = leaders.get_mut(pc + 1) {
                        *leader = true;
                    }
                }
                Op::JumpIfFalse(_, target)
                | Op::JumpIfTrue(_, target)
                | Op::JumpIfIntGe(_, _, target) => {
                    leaders[target as usize] = true;
                    leaders[pc + 1] = true;
                }
                Op::Return(_) | Op::Panic(_) => {
                    if let Some(leader) = leaders.get_mut(pc + 1) {
                        *leader = true;
                    }
                }
                Op::Call(_, Callee::Fn(_), _, _, 0) => {
                    if let Some(leader) = leaders.get_mut(pc + 1) {
                        *leader = true;
                    }
                }
                _ => {}
            }
            if !native[pc] {
                leaders[pc] = true;
                if let Some(leader) = leaders.get_mut(pc + 1) {
                    *leader = true;
                }
            }
        }
        for (pc, fused) in fused_tree_wrappers.iter().enumerate() {
            if fused.is_some()
                && let Some(continuation) = leaders.get_mut(pc + 3)
            {
                *continuation = true;
            }
        }
        let mut current = None;
        let blocks: Vec<_> = leaders
            .into_iter()
            .map(|leader| {
                if leader || current.is_none() {
                    current = Some(builder.create_block());
                }
                current.expect("the first instruction starts a block")
            })
            .collect();
        let mut resumable = entries.to_vec();
        for (pc, op) in body.code.iter().enumerate() {
            if native[pc]
                && matches!(op, Op::Call(_, Callee::Fn(_), _, _, 0))
                && let Some(continuation) = resumable.get_mut(pc + 1)
            {
                *continuation = true;
            }
            if native[pc]
                && let Op::Jump(target) | Op::IncrementInt(_, target) = *op
                && let Some(target) = resumable.get_mut(target as usize)
            {
                *target = true;
            }
        }
        let resume_blocks: Vec<_> = resumable
            .iter()
            .map(|entry| entry.then(|| builder.create_block()))
            .collect();
        let invalid = builder.create_block();
        builder.switch_to_block(entry);
        builder.append_block_params_for_function_params(entry);
        let state = builder.block_params(entry)[0];
        let (register_base, exit, direct_parameters, machine_registers, direct_fuel) =
            if specialized_direct {
                let exit = builder.block_params(entry)[1];
                let registers = builder.block_params(entry)[2];
                let fuel = builder.block_params(entry)[3];
                (
                    registers,
                    exit,
                    builder.block_params(entry)[4..].to_vec(),
                    Some(registers),
                    Some(fuel),
                )
            } else {
                (
                    builder.block_params(entry)[1],
                    builder.block_params(entry)[2],
                    Vec::new(),
                    None,
                    None,
                )
            };
        let regs = NativeRegisters::new(
            &mut builder,
            NativeRegisterInit {
                base: register_base,
                exit,
                body_id,
                count: body.registers,
                params: body.params,
                specialized_direct,
                direct_fuel,
                direct_parameters: &direct_parameters,
                parameter_kinds: &direct_parameter_kinds[body_id.0 as usize],
            },
        );
        let helper_refs = NativeHelperRefs {
            construct_struct: module.declare_func_in_func(helpers.construct_struct, builder.func),
            construct_project: module.declare_func_in_func(helpers.construct_project, builder.func),
            construct_enum: module.declare_func_in_func(helpers.construct_enum, builder.func),
            construct_pair: module.declare_func_in_func(helpers.construct_pair, builder.func),
            take_project: module.declare_func_in_func(helpers.take_project, builder.func),
            list_push: module.declare_func_in_func(helpers.list_push, builder.func),
            clone_object: module.declare_func_in_func(helpers.clone_object, builder.func),
            list_read: module.declare_func_in_func(helpers.list_read, builder.func),
            list_write: module.declare_func_in_func(helpers.list_write, builder.func),
            list_new: module.declare_func_in_func(helpers.list_new, builder.func),
            map_new: module.declare_func_in_func(helpers.map_new, builder.func),
            map_read: module.declare_func_in_func(helpers.map_read, builder.func),
            map_write: module.declare_func_in_func(helpers.map_write, builder.func),
            is_variant: module.declare_func_in_func(helpers.is_variant, builder.func),
            release: module.declare_func_in_func(helpers.release, builder.func),
            closure: module.declare_func_in_func(helpers.closure, builder.func),
            spawn: module.declare_func_in_func(helpers.spawn, builder.func),
            iter_len: module.declare_func_in_func(helpers.iter_len, builder.func),
            iter_elem: module.declare_func_in_func(helpers.iter_elem, builder.func),
            task_join: module.declare_func_in_func(helpers.task_join, builder.func),
            suspend_call: module.declare_func_in_func(helpers.suspend_call, builder.func),
            record_trap: module.declare_func_in_func(helpers.record_trap, builder.func),
            tree_construct: module.declare_func_in_func(helpers.tree_construct, builder.func),
        };
        let body_functions = functions
            .iter()
            .copied()
            .map(|function| {
                function.map(|function| module.declare_func_in_func(function, builder.func))
            })
            .collect::<Vec<_>>();
        let emit = EmitContext {
            state,
            regs: &regs,
            exit,
            body_id,
            machine_registers,
            helpers: helper_refs,
            body,
            guarded_lists: &guarded_lists,
            guarded_borrows: &guarded_borrows,
            program,
            tree_schemas,
            tree_schema_tags,
            direct_parameter_kinds,
            direct_aggregate_states,
            machine_stride,
            guarded_returns,
            kinds,
            spill_at: &spill_at,
            fused_structs: &fused_structs,
            fused_pairs: &fused_pairs,
            fused_tree_wrappers: &fused_tree_wrappers,
            body_functions: &body_functions,
            direct,
        };
        if blocks.is_empty() {
            return Err(format!("body {} has no instructions", body_id.0));
        }
        if specialized_direct {
            builder.ins().jump(blocks[0], &[]);
        } else {
            let pc = builder
                .ins()
                .load(types::I32, MemFlagsData::trusted(), exit, EXIT_PC);
            let mut dispatch = Switch::new();
            for (pc, resume) in resume_blocks.iter().copied().enumerate() {
                if let Some(resume) = resume {
                    dispatch.set_entry(pc as u128, resume);
                }
            }
            dispatch.emit(&mut builder, pc, invalid);
        }

        builder.switch_to_block(invalid);
        let status = builder.ins().iconst(types::I32, STATUS_INVALID_PC as i64);
        store_exit(&mut builder, exit, EXIT_STATUS, status);
        regs.return_control(&mut builder);

        for (pc, resume) in resume_blocks.iter().copied().enumerate() {
            let Some(resume) = resume else {
                continue;
            };
            builder.switch_to_block(resume);
            for guard in &list_guards[pc] {
                emit_int_list_guard(&mut builder, emit, pc, *guard);
            }
            builder.ins().jump(blocks[pc], &[]);
        }

        for (pc, op) in body.code.iter().copied().enumerate() {
            if skipped[pc] {
                continue;
            }
            if pc == 0 || blocks[pc - 1] != blocks[pc] {
                builder.switch_to_block(blocks[pc]);
            }
            if native[pc] {
                emit_op(&mut builder, op, pc, &blocks, emit)?;
            } else {
                emit_vm_fallback_live(&mut builder, &regs, exit, pc, &spill_at[pc]);
            }
        }
        builder.seal_all_blocks();
        builder.finalize(module.target_config());
    }
    module
        .define_function(id, &mut context)
        .map_err(|error| format!("{error:?}"))?;
    Ok(())
}

fn emit_op(
    builder: &mut FunctionBuilder<'_>,
    op: Op,
    pc: usize,
    blocks: &[Block],
    context: EmitContext<'_>,
) -> Result<(), String> {
    let EmitContext {
        state,
        regs,
        exit,
        helpers,
        program,
        kinds,
        fused_structs,
        ..
    } = context;
    let next = |builder: &mut FunctionBuilder<'_>| -> Result<(), String> {
        let block = blocks
            .get(pc + 1)
            .ok_or_else(|| format!("instruction {pc} falls off the end of its body"))?;
        if *block != blocks[pc] {
            builder.ins().jump(*block, &[]);
        }
        Ok(())
    };
    if let Some(fused) = context.fused_tree_wrappers[pc] {
        emit_tree_construct_schema(
            builder,
            context,
            pc,
            fused.final_dst,
            fused.start,
            fused.count,
            fused.schema,
        );
        clear_reg(builder, regs, fused.inner_dst);
        clear_reg(builder, regs, fused.intermediate);
        let continuation = blocks
            .get(pc + 3)
            .ok_or_else(|| format!("fused aggregate at {pc} falls off the end of its body"))?;
        builder.ins().jump(*continuation, &[]);
        return Ok(());
    }
    if let Some(fused) = context.fused_pairs[pc] {
        let encode = |kind| match kind {
            PackedKind::Struct(id) => (0_i64, id.0 as i64, 0_i64),
            PackedKind::Enum(id, variant) => (1_i64, id.0 as i64, variant as i64),
        };
        let (first_tag, first_id, first_variant) = encode(fused.first);
        let (second_tag, second_id, second_variant) = encode(fused.second);
        let args = [
            state,
            builder.ins().iconst(types::I32, fused.final_dst as i64),
            builder.ins().iconst(types::I32, fused.source as i64),
            builder.ins().iconst(types::I32, fused.first_dst as i64),
            builder.ins().iconst(types::I32, fused.intermediate as i64),
            builder.ins().iconst(types::I32, first_tag),
            builder.ins().iconst(types::I32, first_id),
            builder.ins().iconst(types::I32, first_variant),
            builder.ins().iconst(types::I32, second_tag),
            builder.ins().iconst(types::I32, second_id),
            builder.ins().iconst(types::I32, second_variant),
        ];
        let affected = [
            fused.final_dst,
            fused.source,
            fused.first_dst,
            fused.intermediate,
        ];
        let slow = builder.create_block();
        let candidate = builder.create_block();
        let fast = builder.create_block();
        let joined = builder.create_block();
        let tag = load_tag(builder, regs, fused.source);
        let packed = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_PACKED_OBJECT);
        builder.ins().brif(packed, candidate, &[], slow, &[]);

        builder.switch_to_block(candidate);
        let view = load_reg(builder, regs, fused.source);
        let pointer = builder.func.dfg.value_type(state);
        let view_pointer = resize_integer(builder, view, pointer);
        let len = builder
            .ins()
            .load(types::I64, MemFlagsData::trusted(), view_pointer, VIEW_LEN);
        let capacity = builder.ins().load(
            types::I64,
            MemFlagsData::trusted(),
            view_pointer,
            VIEW_CAPACITY,
        );
        let next_len = builder.ins().iadd_imm_s(len, 2);
        let room = builder
            .ins()
            .icmp(IntCC::UnsignedLessThanOrEqual, next_len, capacity);
        builder.ins().brif(room, fast, &[], slow, &[]);

        builder.switch_to_block(fast);
        let data = builder
            .ins()
            .load(pointer, MemFlagsData::trusted(), view_pointer, VIEW_DATA);
        let offset = resize_integer(builder, len, pointer);
        let offset = builder
            .ins()
            .imul_imm_s(offset, size_of::<PackedNode>() as i64);
        let first = builder.ins().iadd(data, offset);
        let second = builder
            .ins()
            .iadd_imm_s(first, size_of::<PackedNode>() as i64);
        let len32 = builder.ins().ireduce(types::I32, len);
        let first_child = builder.ins().iadd_imm_s(len32, -1);
        for (node, tag, id, variant, child) in [
            (first, first_tag, first_id, first_variant, first_child),
            (second, second_tag, second_id, second_variant, len32),
        ] {
            for (offset, value) in [
                (0, builder.ins().iconst(types::I32, tag)),
                (4, builder.ins().iconst(types::I32, id)),
                (8, builder.ins().iconst(types::I32, variant)),
                (12, child),
            ] {
                builder
                    .ins()
                    .store(MemFlagsData::trusted(), value, node, offset);
            }
        }
        builder
            .ins()
            .store(MemFlagsData::trusted(), next_len, view_pointer, VIEW_LEN);
        let dirty = builder.ins().iconst(types::I64, 1);
        builder
            .ins()
            .store(MemFlagsData::trusted(), dirty, view_pointer, VIEW_DIRTY);
        clear_reg(builder, regs, fused.source);
        clear_reg(builder, regs, fused.first_dst);
        clear_reg(builder, regs, fused.intermediate);
        let packed = builder.ins().iconst(types::I64, SLOT_PACKED_OBJECT);
        store_tagged(builder, regs, fused.final_dst, view, packed);
        builder.ins().jump(joined, &[]);

        builder.switch_to_block(slow);
        emit_helper_call(
            builder,
            regs,
            &affected,
            helpers.construct_pair,
            &args,
            exit,
            pc,
        );
        builder.ins().jump(joined, &[]);

        builder.switch_to_block(joined);
        next(builder)?;
        return Ok(());
    }
    match op {
        Op::Int(dst, value) => {
            let value = builder.ins().iconst(types::I64, value);
            store_reg(builder, regs, dst, value, ScalarKind::Int);
            next(builder)?;
        }
        Op::Float(dst, value) => {
            let value = builder.ins().iconst(types::I64, value.to_bits() as i64);
            store_reg(builder, regs, dst, value, ScalarKind::Float);
            next(builder)?;
        }
        Op::Bool(dst, value) => {
            let value = builder.ins().iconst(types::I64, i64::from(value));
            store_reg(builder, regs, dst, value, ScalarKind::Bool);
            next(builder)?;
        }
        Op::Unit(dst) => {
            let zero = builder.ins().iconst(types::I64, 0);
            store_reg(builder, regs, dst, zero, ScalarKind::Unit);
            next(builder)?;
        }
        Op::VariantRef(dst, id, variant) => {
            if context.direct {
                emit_tree_construct(
                    builder,
                    context,
                    pc,
                    dst,
                    0,
                    0,
                    PackedKind::Enum(id, variant),
                );
                next(builder)?;
                return Ok(());
            }
            let args = [
                state,
                builder.ins().iconst(types::I32, dst as i64),
                builder.ins().iconst(types::I32, 0),
                builder.ins().iconst(types::I32, 0),
                builder.ins().iconst(types::I32, id.0 as i64),
                builder.ins().iconst(types::I32, variant as i64),
            ];
            emit_helper_call(
                builder,
                regs,
                &[dst],
                helpers.construct_enum,
                &args,
                exit,
                pc,
            );
            next(builder)?;
        }
        Op::Dup(dst, src) => {
            copy_reg(builder, context, pc, dst, src, false);
            next(builder)?;
        }
        Op::Move(dst, src) => {
            copy_reg(builder, context, pc, dst, src, true);
            next(builder)?;
        }
        Op::Release(reg) => {
            if direct_aggregate_at(context, pc, reg)
                || kinds[reg as usize]
                    .or_else(|| scalar_kind_at(context.body, pc, reg))
                    .is_some()
            {
                clear_reg(builder, regs, reg);
                next(builder)?;
                return Ok(());
            }
            let tag = load_tag(builder, regs, reg);
            let tree = builder
                .ins()
                .icmp_imm_s(IntCC::Equal, tag, SLOT_TREE_OBJECT);
            let tree_borrow = builder
                .ins()
                .icmp_imm_s(IntCC::Equal, tag, SLOT_TREE_BORROWED);
            let tree = builder.ins().bor(tree, tree_borrow);
            let fast = builder.create_block();
            let slow = builder.create_block();
            let joined = builder.create_block();
            builder.ins().brif(tree, fast, &[], slow, &[]);
            builder.switch_to_block(fast);
            clear_reg(builder, regs, reg);
            builder.ins().jump(joined, &[]);
            builder.switch_to_block(slow);
            let args = [state, builder.ins().iconst(types::I32, reg as i64)];
            emit_helper_call(builder, regs, &[reg], helpers.release, &args, exit, pc);
            builder.ins().jump(joined, &[]);
            builder.switch_to_block(joined);
            next(builder)?;
        }
        Op::Load(dst, Root::Local(src)) => {
            copy_reg(builder, context, pc, dst, src, false);
            next(builder)?;
        }
        Op::Load(_, Root::Capture(_)) => {
            next(builder)?;
        }
        Op::Borrow(dst, Root::Local(src)) => {
            if kinds[src as usize].is_some() {
                copy_reg(builder, context, pc, dst, src, false);
            } else if context.guarded_borrows[pc] {
                let view = load_reg(builder, regs, src);
                let borrowed = builder.ins().iconst(types::I64, SLOT_INT_LIST_BORROWED);
                store_tagged(builder, regs, dst, view, borrowed);
            } else {
                borrow_reg(builder, regs, exit, pc, dst, src);
            }
            next(builder)?;
        }
        Op::TakeLoad(dst, Root::Local(src)) => {
            copy_reg(builder, context, pc, dst, src, true);
            next(builder)?;
        }
        Op::Store(Root::Local(dst), src) => {
            copy_reg(builder, context, pc, dst, src, false);
            next(builder)?;
        }
        Op::TakeStore(Root::Local(dst), src) => {
            copy_reg(builder, context, pc, dst, src, true);
            next(builder)?;
        }
        Op::CheckPlace(Root::Local(_), path) if path_is_empty(program, path) => {
            next(builder)?;
        }
        Op::CheckPlace(Root::Local(root), path) => {
            let index = list_index(program, path)
                .ok_or_else(|| format!("instruction {pc} lost list-place eligibility"))?;
            emit_int_list_check(builder, context, pc, root, index);
            next(builder)?;
        }
        Op::TakePlace(dst, Root::Local(src), path) if path_is_empty(program, path) => {
            copy_reg(builder, context, pc, dst, src, true);
            next(builder)?;
        }
        Op::TakeReadPath(dst, src, path) => {
            if let Some(index) = list_index(program, path) {
                emit_int_list_read(builder, context, pc, dst, src, index);
            } else {
                let key = map_key(program, path)
                    .ok_or_else(|| format!("instruction {pc} lost map-read eligibility"))?;
                let option = map_read_option(context.body, pc, dst)
                    .ok_or_else(|| format!("instruction {pc} lost its option result"))?;
                let args = [
                    state,
                    builder.ins().iconst(types::I32, dst as i64),
                    builder.ins().iconst(types::I32, src as i64),
                    builder.ins().iconst(types::I32, key as i64),
                    builder.ins().iconst(types::I32, option.0 as i64),
                ];
                emit_helper_call(
                    builder,
                    regs,
                    &[dst, src, key],
                    helpers.map_read,
                    &args,
                    exit,
                    pc,
                );
            }
            next(builder)?;
        }
        Op::TakeWritePath(Root::Local(root), path, value) => {
            if let Some(index) = list_index(program, path) {
                emit_int_list_write(builder, context, pc, root, index, value);
            } else {
                let key = map_key(program, path)
                    .ok_or_else(|| format!("instruction {pc} lost map-write eligibility"))?;
                emit_int_map_write(builder, context, pc, root, key, value);
            }
            next(builder)?;
        }
        Op::List(dst, _, 0) => {
            let args = [state, builder.ins().iconst(types::I32, dst as i64)];
            emit_helper_call(builder, regs, &[dst], helpers.list_new, &args, exit, pc);
            next(builder)?;
        }
        Op::Closure(dst, body, captures) => {
            let args = [
                state,
                builder.ins().iconst(types::I32, dst as i64),
                builder.ins().iconst(types::I32, body.0 as i64),
                builder.ins().iconst(types::I32, captures as i64),
            ];
            let affected = native_regs(op, program);
            emit_helper_call(builder, regs, &affected, helpers.closure, &args, exit, pc);
            next(builder)?;
        }
        Op::Spawn(dst, src) => {
            let args = [
                state,
                builder.ins().iconst(types::I32, dst as i64),
                builder.ins().iconst(types::I32, src as i64),
                builder.ins().iconst(types::I32, pc as i64),
            ];
            emit_helper_call(builder, regs, &[dst, src], helpers.spawn, &args, exit, pc);
            next(builder)?;
        }
        Op::IterLen(dst, src) => {
            let args = [
                state,
                builder.ins().iconst(types::I32, dst as i64),
                builder.ins().iconst(types::I32, src as i64),
            ];
            emit_helper_call(
                builder,
                regs,
                &[dst, src],
                helpers.iter_len,
                &args,
                exit,
                pc,
            );
            next(builder)?;
        }
        Op::IterElem(dst, src, at) => {
            let args = [
                state,
                builder.ins().iconst(types::I32, dst as i64),
                builder.ins().iconst(types::I32, src as i64),
                builder.ins().iconst(types::I32, at as i64),
            ];
            emit_helper_call(
                builder,
                regs,
                &[dst, src, at],
                helpers.iter_elem,
                &args,
                exit,
                pc,
            );
            next(builder)?;
        }
        Op::Call(dst, Callee::Fn(id), start, count, 0) => {
            let body = program
                .fns
                .get(id.0 as usize)
                .ok_or_else(|| format!("instruction {pc} has an invalid function"))?;
            let target = context.body_functions[body.0 as usize]
                .ok_or_else(|| format!("instruction {pc} lost its native target"))?;
            let target_body = program.body(*body);
            if target_body.params != count {
                return Err(format!("instruction {pc} has an invalid argument run"));
            }
            let continuation = *blocks
                .get(pc + 1)
                .ok_or_else(|| format!("instruction {pc} falls off the end of its body"))?;
            emit_machine_call(
                builder,
                context,
                pc,
                dst,
                start,
                count,
                target,
                *body,
                target_body.registers,
                continuation,
            );
            return Ok(());
        }
        Op::Call(dst, Callee::Struct(id), start, count, 0) => {
            if context.direct {
                emit_tree_construct(
                    builder,
                    context,
                    pc,
                    dst,
                    start,
                    count,
                    PackedKind::Struct(id),
                );
                next(builder)?;
                return Ok(());
            }
            if let Some(fused) = fused_structs[pc] {
                debug_assert_eq!(fused.construct, dst);
                debug_assert_eq!(fused.start, start);
                debug_assert_eq!(fused.count, count);
                debug_assert_eq!(fused.id, id);
                let args = [
                    state,
                    builder.ins().iconst(types::I32, fused.project as i64),
                    builder.ins().iconst(types::I32, fused.construct as i64),
                    builder.ins().iconst(types::I32, fused.local as i64),
                    builder.ins().iconst(types::I32, fused.taken as i64),
                    builder.ins().iconst(types::I32, start as i64),
                    builder.ins().iconst(types::I32, count as i64),
                    builder.ins().iconst(types::I32, id.0 as i64),
                    builder.ins().iconst(types::I32, fused.field as i64),
                ];
                let affected: Vec<_> = [fused.project, fused.construct, fused.local, fused.taken]
                    .into_iter()
                    .chain(start..start + count)
                    .collect();
                emit_helper_call(
                    builder,
                    regs,
                    &affected,
                    helpers.construct_project,
                    &args,
                    exit,
                    pc,
                );
                next(builder)?;
                return Ok(());
            }
            let args = [
                state,
                builder.ins().iconst(types::I32, dst as i64),
                builder.ins().iconst(types::I32, start as i64),
                builder.ins().iconst(types::I32, count as i64),
                builder.ins().iconst(types::I32, id.0 as i64),
            ];
            let affected: Vec<_> = std::iter::once(dst).chain(start..start + count).collect();
            emit_helper_call(
                builder,
                regs,
                &affected,
                helpers.construct_struct,
                &args,
                exit,
                pc,
            );
            next(builder)?;
        }
        Op::Call(dst, Callee::Variant(id, variant), start, count, 0) => {
            if context.direct {
                emit_tree_construct(
                    builder,
                    context,
                    pc,
                    dst,
                    start,
                    count,
                    PackedKind::Enum(id, variant),
                );
                next(builder)?;
                return Ok(());
            }
            let args = [
                state,
                builder.ins().iconst(types::I32, dst as i64),
                builder.ins().iconst(types::I32, start as i64),
                builder.ins().iconst(types::I32, count as i64),
                builder.ins().iconst(types::I32, id.0 as i64),
                builder.ins().iconst(types::I32, variant as i64),
            ];
            let affected: Vec<_> = std::iter::once(dst).chain(start..start + count).collect();
            emit_helper_call(
                builder,
                regs,
                &affected,
                helpers.construct_enum,
                &args,
                exit,
                pc,
            );
            next(builder)?;
        }
        Op::Call(dst, Callee::Builtin(_), start, 2, writebacks) => {
            let writeback = list_push_writeback(program, writebacks)
                .ok_or_else(|| format!("instruction {pc} lost list-push eligibility"))?;
            let value = start
                .checked_add(1)
                .ok_or_else(|| format!("instruction {pc} has an invalid argument run"))?;
            emit_int_list_push(
                builder,
                state,
                regs,
                exit,
                pc,
                dst,
                start,
                value,
                writeback,
                kinds[value as usize] == Some(ScalarKind::Int),
                helpers.list_push,
            );
            next(builder)?;
        }
        Op::Call(dst, Callee::Builtin(id), _, 0, 0)
            if program.builtins.get(id.0 as usize) == Some(&Builtin::MapNew) =>
        {
            let args = [state, builder.ins().iconst(types::I32, dst as i64)];
            emit_helper_call(builder, regs, &[dst], helpers.map_new, &args, exit, pc);
            next(builder)?;
        }
        Op::Call(dst, Callee::Builtin(id), start, 1, 0)
            if program.builtins.get(id.0 as usize) == Some(&Builtin::TaskJoin) =>
        {
            let args = [
                state,
                builder.ins().iconst(types::I32, dst as i64),
                builder.ins().iconst(types::I32, start as i64),
            ];
            emit_helper_call(
                builder,
                regs,
                &[dst, start],
                helpers.task_join,
                &args,
                exit,
                pc,
            );
            next(builder)?;
        }
        Op::TakeProject(dst, src, field) => {
            if direct_aggregate_at(context, pc, src) {
                emit_tree_take_project(builder, context, pc, dst, src, field);
                next(builder)?;
                return Ok(());
            }
            let source_tag = load_tag(builder, regs, src);
            let tree = builder
                .ins()
                .icmp_imm_s(IntCC::Equal, source_tag, SLOT_TREE_OBJECT);
            let fast = builder.create_block();
            let slow = builder.create_block();
            let joined = builder.create_block();
            builder.ins().brif(tree, fast, &[], slow, &[]);

            builder.switch_to_block(fast);
            emit_tree_take_project(builder, context, pc, dst, src, field);
            builder.ins().jump(joined, &[]);

            builder.switch_to_block(slow);
            let args = [
                state,
                builder.ins().iconst(types::I32, dst as i64),
                builder.ins().iconst(types::I32, src as i64),
                builder.ins().iconst(types::I32, field as i64),
            ];
            let affected = [dst, src];
            emit_helper_call(
                builder,
                regs,
                &affected,
                helpers.take_project,
                &args,
                exit,
                pc,
            );
            builder.ins().jump(joined, &[]);
            builder.switch_to_block(joined);
            next(builder)?;
        }
        Op::IsVariant(dst, src, id, variant) => {
            if direct_aggregate_at(context, pc, src) {
                emit_tree_is_variant(builder, context, dst, src, id, variant);
                next(builder)?;
                return Ok(());
            }
            let source_tag = load_tag(builder, regs, src);
            let owned = builder
                .ins()
                .icmp_imm_s(IntCC::Equal, source_tag, SLOT_TREE_OBJECT);
            let borrowed = builder
                .ins()
                .icmp_imm_s(IntCC::Equal, source_tag, SLOT_TREE_BORROWED);
            let tree = builder.ins().bor(owned, borrowed);
            let fast = builder.create_block();
            let slow = builder.create_block();
            let joined = builder.create_block();
            builder.ins().brif(tree, fast, &[], slow, &[]);

            builder.switch_to_block(fast);
            emit_tree_is_variant(builder, context, dst, src, id, variant);
            builder.ins().jump(joined, &[]);

            builder.switch_to_block(slow);
            let args = [
                state,
                builder.ins().iconst(types::I32, dst as i64),
                builder.ins().iconst(types::I32, src as i64),
                builder.ins().iconst(types::I32, id.0 as i64),
                builder.ins().iconst(types::I32, variant as i64),
            ];
            emit_helper_call(
                builder,
                regs,
                &[dst, src],
                helpers.is_variant,
                &args,
                exit,
                pc,
            );
            builder.ins().jump(joined, &[]);
            builder.switch_to_block(joined);
            next(builder)?;
        }
        Op::AddInt(dst, a, b) => {
            let a = load_reg(builder, regs, a);
            let b = load_reg(builder, regs, b);
            let (value, overflow) = builder.ins().sadd_overflow(a, b);
            trap_if(
                builder,
                regs,
                overflow,
                exit,
                pc,
                NativeTrapKind::AddOverflow,
            );
            store_reg(builder, regs, dst, value, ScalarKind::Int);
            next(builder)?;
        }
        Op::SubInt(dst, a, b) => {
            let a = load_reg(builder, regs, a);
            let b = load_reg(builder, regs, b);
            let (value, overflow) = builder.ins().ssub_overflow(a, b);
            trap_if(
                builder,
                regs,
                overflow,
                exit,
                pc,
                NativeTrapKind::SubOverflow,
            );
            store_reg(builder, regs, dst, value, ScalarKind::Int);
            next(builder)?;
        }
        Op::MulInt(dst, a, b) => {
            let a = load_reg(builder, regs, a);
            let b = load_reg(builder, regs, b);
            let (value, overflow) = builder.ins().smul_overflow(a, b);
            trap_if(
                builder,
                regs,
                overflow,
                exit,
                pc,
                NativeTrapKind::MulOverflow,
            );
            store_reg(builder, regs, dst, value, ScalarKind::Int);
            next(builder)?;
        }
        Op::AddIntImm(dst, src, immediate) => {
            let value = load_reg(builder, regs, src);
            let proven = u64::try_from(immediate).ok().is_some_and(|immediate| {
                nonnegative_remainder_bound(context.body, pc, src)
                    .and_then(|bound| bound.checked_add(immediate))
                    .is_some_and(|bound| bound <= i64::MAX as u64)
            });
            let value = if proven {
                builder.ins().iadd_imm_s(value, immediate)
            } else {
                let immediate = builder.ins().iconst(types::I64, immediate);
                let (value, overflow) = builder.ins().sadd_overflow(value, immediate);
                trap_if(
                    builder,
                    regs,
                    overflow,
                    exit,
                    pc,
                    NativeTrapKind::AddOverflow,
                );
                value
            };
            store_reg(builder, regs, dst, value, ScalarKind::Int);
            next(builder)?;
        }
        Op::SubIntImm(dst, src, immediate) => {
            let value = load_reg(builder, regs, src);
            let immediate = builder.ins().iconst(types::I64, immediate);
            let (value, overflow) = builder.ins().ssub_overflow(value, immediate);
            trap_if(
                builder,
                regs,
                overflow,
                exit,
                pc,
                NativeTrapKind::SubOverflow,
            );
            store_reg(builder, regs, dst, value, ScalarKind::Int);
            next(builder)?;
        }
        Op::MulIntImm(dst, src, immediate) => {
            let value = load_reg(builder, regs, src);
            let proven = u64::try_from(immediate).ok().is_some_and(|immediate| {
                nonnegative_remainder_bound(context.body, pc, src)
                    .and_then(|bound| bound.checked_mul(immediate))
                    .is_some_and(|bound| bound <= i64::MAX as u64)
            });
            let value = if proven {
                builder.ins().imul_imm_s(value, immediate)
            } else {
                let immediate = builder.ins().iconst(types::I64, immediate);
                let (value, overflow) = builder.ins().smul_overflow(value, immediate);
                trap_if(
                    builder,
                    regs,
                    overflow,
                    exit,
                    pc,
                    NativeTrapKind::MulOverflow,
                );
                value
            };
            store_reg(builder, regs, dst, value, ScalarKind::Int);
            next(builder)?;
        }
        Op::DivInt(dst, a, b) => {
            emit_div(builder, regs, exit, pc, dst, (a, b), false);
            next(builder)?;
        }
        Op::RemInt(dst, a, b) => {
            emit_div(builder, regs, exit, pc, dst, (a, b), true);
            next(builder)?;
        }
        Op::DivIntImm(dst, src, value) => {
            emit_div_imm(builder, context, pc, dst, (src, value), false);
            next(builder)?;
        }
        Op::RemIntImm(dst, src, value) => {
            emit_div_imm(builder, context, pc, dst, (src, value), true);
            next(builder)?;
        }
        Op::NegInt(dst, src) => {
            let value = load_reg(builder, regs, src);
            let minimum = builder.ins().iconst(types::I64, i64::MIN);
            let overflow = builder.ins().icmp(IntCC::Equal, value, minimum);
            trap_if(
                builder,
                regs,
                overflow,
                exit,
                pc,
                NativeTrapKind::NegOverflow,
            );
            let value = builder.ins().ineg(value);
            store_reg(builder, regs, dst, value, ScalarKind::Int);
            next(builder)?;
        }
        Op::AddFloat(dst, a, b) => {
            emit_float(builder, regs, exit, pc, dst, (a, b), FloatOp::Add);
            next(builder)?;
        }
        Op::SubFloat(dst, a, b) => {
            emit_float(builder, regs, exit, pc, dst, (a, b), FloatOp::Sub);
            next(builder)?;
        }
        Op::MulFloat(dst, a, b) => {
            emit_float(builder, regs, exit, pc, dst, (a, b), FloatOp::Mul);
            next(builder)?;
        }
        Op::DivFloat(dst, a, b) => {
            emit_float(builder, regs, exit, pc, dst, (a, b), FloatOp::Div);
            next(builder)?;
        }
        Op::NegFloat(dst, src) => {
            let value = load_float(builder, regs, src);
            let value = builder.ins().fneg(value);
            store_float(builder, regs, dst, value);
            next(builder)?;
        }
        Op::Not(dst, src) => {
            let value = load_reg(builder, regs, src);
            let value = builder.ins().icmp_imm_s(IntCC::Equal, value, 0);
            let value = builder.ins().uextend(types::I64, value);
            store_reg(builder, regs, dst, value, ScalarKind::Bool);
            next(builder)?;
        }
        Op::Eq(dst, a, b) | Op::Ne(dst, a, b) => {
            let value = emit_equality(builder, context, pc, a, b, matches!(op, Op::Ne(..)));
            let value = builder.ins().uextend(types::I64, value);
            store_reg(builder, regs, dst, value, ScalarKind::Bool);
            next(builder)?;
        }
        Op::Lt(dst, a, b) | Op::Le(dst, a, b) | Op::Gt(dst, a, b) | Op::Ge(dst, a, b) => {
            let (integer, float) = match op {
                Op::Lt(..) => (IntCC::SignedLessThan, FloatCC::LessThan),
                Op::Le(..) => (IntCC::SignedLessThanOrEqual, FloatCC::LessThanOrEqual),
                Op::Gt(..) => (IntCC::SignedGreaterThan, FloatCC::GreaterThan),
                Op::Ge(..) => (IntCC::SignedGreaterThanOrEqual, FloatCC::GreaterThanOrEqual),
                _ => unreachable!(),
            };
            let value = emit_ordering(builder, context, pc, a, b, integer, float);
            let value = builder.ins().uextend(types::I64, value);
            store_reg(builder, regs, dst, value, ScalarKind::Bool);
            next(builder)?;
        }
        Op::Jump(target) => {
            let target_block = block_at(blocks, target)?;
            if target as usize <= pc {
                emit_backedge(
                    builder,
                    regs,
                    exit,
                    target_block,
                    target,
                    &context.spill_at[target as usize],
                );
            } else {
                builder.ins().jump(target_block, &[]);
            }
        }
        Op::JumpIfFalse(reg, target) | Op::JumpIfTrue(reg, target) => {
            let target = block_at(blocks, target)?;
            let fallthrough = *blocks
                .get(pc + 1)
                .ok_or_else(|| format!("branch {pc} falls off the end of its body"))?;
            if let Some(value) = forced_direct_condition(context, pc) {
                let taken = if matches!(op, Op::JumpIfTrue(..)) {
                    value
                } else {
                    !value
                };
                builder
                    .ins()
                    .jump(if taken { target } else { fallthrough }, &[]);
            } else {
                let value = load_reg(builder, regs, reg);
                let condition = if matches!(op, Op::JumpIfTrue(..)) {
                    IntCC::NotEqual
                } else {
                    IntCC::Equal
                };
                let taken = builder.ins().icmp_imm_s(condition, value, 0);
                builder.ins().brif(taken, target, &[], fallthrough, &[]);
            }
        }
        Op::JumpIfIntGe(value, limit, target) => {
            let value = load_reg(builder, regs, value);
            let limit = load_reg(builder, regs, limit);
            let taken = builder
                .ins()
                .icmp(IntCC::SignedGreaterThanOrEqual, value, limit);
            let fallthrough = *blocks
                .get(pc + 1)
                .ok_or_else(|| format!("branch {pc} falls off the end of its body"))?;
            builder
                .ins()
                .brif(taken, block_at(blocks, target)?, &[], fallthrough, &[]);
        }
        Op::IncrementInt(reg, target) => {
            let value = load_reg(builder, regs, reg);
            let value = builder.ins().iadd_imm_s(value, 1);
            store_reg(builder, regs, reg, value, ScalarKind::Int);
            emit_backedge(
                builder,
                regs,
                exit,
                block_at(blocks, target)?,
                target,
                &context.spill_at[target as usize],
            );
        }
        Op::Return(reg) => {
            let value = load_reg(builder, regs, reg);
            if regs.specialized_direct() {
                let tag = load_tag(builder, regs, reg);
                regs.return_value(builder, value, tag);
                return Ok(());
            }
            regs.spill_return(builder, &context.spill_at[pc]);
            regs.spill_fuel(builder, exit);
            store_exit(builder, exit, EXIT_VALUE, value);
            let zero = builder.ins().iconst(types::I32, 0);
            store_exit(builder, exit, EXIT_TRAP, zero);
            let pc = builder.ins().iconst(types::I32, pc as i64);
            store_exit(builder, exit, EXIT_PC, pc);
            let kind = load_tag(builder, regs, reg);
            let kind = builder.ins().ireduce(types::I32, kind);
            store_exit(builder, exit, EXIT_KIND, kind);
            let status = builder.ins().iconst(types::I32, STATUS_FINISHED as i64);
            store_exit(builder, exit, EXIT_STATUS, status);
            regs.return_control(builder);
        }
        _ => return Err(format!("instruction {pc} lost scalar eligibility")),
    }
    let _ = kinds;
    Ok(())
}

fn tree_field_pointer(
    builder: &mut FunctionBuilder<'_>,
    state: Value,
    handle: Value,
    field: u32,
) -> Value {
    let pointer = builder.func.dfg.value_type(state);
    let view = builder
        .ins()
        .load(pointer, MemFlagsData::trusted(), state, STATE_TREE_VIEW);
    let fields = builder
        .ins()
        .load(pointer, MemFlagsData::trusted(), view, TREE_FIELDS);
    let start = builder.ins().ireduce(types::I32, handle);
    let index = builder.ins().iadd_imm_s(start, field as i64);
    let index = resize_integer(builder, index, pointer);
    let offset = builder.ins().imul_imm_s(index, size_of::<i64>() as i64);
    builder.ins().iadd(fields, offset)
}

fn direct_aggregate_at(context: EmitContext<'_>, pc: usize, reg: Reg) -> bool {
    context.regs.specialized_direct()
        && direct_static_tree_body(
            context.body_id,
            context.direct_parameter_kinds,
            context.guarded_returns,
        )
        && context.direct_aggregate_states[context.body_id.0 as usize]
            .get(pc)
            .and_then(Option::as_ref)
            .is_some_and(|state| state[reg as usize])
}

fn direct_static_tree_body(
    body: BodyId,
    parameters: &[Vec<DirectParameterKind>],
    guarded_returns: &[Vec<DirectGuardedReturn>],
) -> bool {
    parameters[body.0 as usize].contains(&DirectParameterKind::Tree)
        || guarded_returns[body.0 as usize]
            .iter()
            .any(|summary| matches!(summary.result, DirectConstant::EmptyTree(_)))
}

fn forced_direct_condition(context: EmitContext<'_>, pc: usize) -> Option<bool> {
    if !context.regs.specialized_direct()
        || !direct_static_tree_body(
            context.body_id,
            context.direct_parameter_kinds,
            context.guarded_returns,
        )
    {
        return None;
    }
    let [summary] = context
        .guarded_returns
        .get(context.body_id.0 as usize)?
        .as_slice()
    else {
        return None;
    };
    let [guard] = summary.conditions.as_slice() else {
        return None;
    };
    let path = summary
        .path_conditions
        .iter()
        .find(|condition| condition.branch == pc)?;
    if path.predicate == guard.predicate {
        return Some(!guard.expected);
    }
    let (
        DirectPredicate::Variant {
            param: guard_param,
            id: guard_id,
            variant: guard_variant,
        },
        DirectPredicate::Variant {
            param: path_param,
            id: path_id,
            variant: path_variant,
        },
    ) = (guard.predicate, path.predicate)
    else {
        return None;
    };
    if !guard.expected
        || guard_param != path_param
        || guard_id != path_id
        || guard_variant == path_variant
    {
        return None;
    }
    let mut saw_guard = false;
    let mut saw_path = false;
    for schema in context
        .tree_schemas
        .iter()
        .filter(|schema| matches!(schema.kind(), PackedKind::Enum(id, _) if id == guard_id))
    {
        let PackedKind::Enum(_, variant) = schema.kind() else {
            unreachable!()
        };
        if variant == guard_variant {
            saw_guard = true;
        } else if variant == path_variant {
            saw_path = true;
        } else {
            return None;
        }
    }
    (saw_guard && saw_path).then_some(!path.expected)
}

fn emit_tree_take_project(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
    field: u32,
) {
    let handle = load_reg(builder, context.regs, src);
    let schema = builder.ins().ushr_imm_u(handle, 32);
    let schema = builder.ins().ireduce(types::I32, schema);
    let mut nested = builder.ins().iconst(types::I32, u32::MAX as i64);
    for (schema_id, candidate) in context.tree_schemas.iter().enumerate() {
        if candidate.nested == u32::MAX {
            continue;
        }
        let same = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, schema, schema_id as i64);
        let candidate = builder
            .ins()
            .iconst(types::I32, i64::from(candidate.nested));
        nested = builder.ins().select(same, candidate, nested);
    }
    let has_nested = builder
        .ins()
        .icmp_imm_s(IntCC::NotEqual, nested, u32::MAX as i64);
    let project_nested = builder.create_block();
    let project_field = builder.create_block();
    let joined = builder.create_block();
    builder
        .ins()
        .brif(has_nested, project_nested, &[], project_field, &[]);

    builder.switch_to_block(project_nested);
    let root = builder.ins().band_imm_u(handle, u32::MAX as i64);
    let nested = builder.ins().uextend(types::I64, nested);
    let nested = builder.ins().ishl_imm_u(nested, 32);
    let value = builder.ins().bor(root, nested);
    let tag = builder.ins().iconst(types::I64, SLOT_TREE_OBJECT);
    clear_reg(builder, context.regs, src);
    store_tagged(builder, context.regs, dst, value, tag);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(project_field);
    let field_pointer = tree_field_pointer(builder, context.state, handle, field);
    let value = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), field_pointer, 0);
    let projected_tag = context.kinds[dst as usize]
        .or_else(|| scalar_kind_at(context.body, pc, dst))
        .map_or(SLOT_TREE_OBJECT, ScalarKind::tag);
    let tag = builder.ins().iconst(types::I64, projected_tag);
    clear_reg(builder, context.regs, src);
    store_tagged(builder, context.regs, dst, value, tag);
    builder.ins().jump(joined, &[]);
    builder.switch_to_block(joined);
}

fn emit_tree_is_variant(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    dst: Reg,
    src: Reg,
    id: EnumId,
    variant: u32,
) {
    let handle = load_reg(builder, context.regs, src);
    let schema = builder.ins().ushr_imm_u(handle, 32);
    let schema = builder.ins().ireduce(types::I32, schema);
    let mut matches = builder.ins().iconst(types::I8, 0);
    for (schema_id, candidate) in context.tree_schemas.iter().enumerate() {
        if candidate.kind() != PackedKind::Enum(id, variant) {
            continue;
        }
        let same = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, schema, schema_id as i64);
        matches = builder.ins().bor(matches, same);
    }
    let matches = builder.ins().uextend(types::I64, matches);
    store_reg(builder, context.regs, dst, matches, ScalarKind::Bool);
}

fn emit_tree_construct(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    start: Reg,
    count: u32,
    kind: PackedKind,
) {
    let schema = TreeAggregate::simple_schema(context.tree_schemas, kind, count)
        .expect("native aggregate construction has a tree schema");
    emit_tree_construct_schema(builder, context, pc, dst, start, count, schema);
}

fn emit_tree_construct_schema(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    start: Reg,
    count: u32,
    schema: u32,
) {
    let EmitContext {
        state,
        regs,
        exit,
        helpers,
        body,
        tree_schemas,
        tree_schema_tags,
        program,
        body_functions,
        ..
    } = context;
    let storage_schema =
        TreeAggregate::storage_schema(tree_schemas, schema).expect("tree storage schema exists");
    let expected_tags = &tree_schema_tags[storage_schema as usize];
    debug_assert_eq!(expected_tags.len(), count as usize);
    let pointer = builder.func.dfg.value_type(state);
    let view = builder
        .ins()
        .load(pointer, MemFlagsData::trusted(), state, STATE_TREE_VIEW);
    let field_len = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, TREE_FIELD_LEN);
    let field_capacity = builder.ins().load(
        types::I64,
        MemFlagsData::trusted(),
        view,
        TREE_FIELD_CAPACITY,
    );
    let enabled = if regs.specialized_direct()
        && direct_static_tree_body(
            context.body_id,
            context.direct_parameter_kinds,
            context.guarded_returns,
        ) {
        builder.ins().iconst(types::I8, 1)
    } else {
        let enabled = builder
            .ins()
            .load(types::I64, MemFlagsData::trusted(), view, TREE_ENABLED);
        builder.ins().icmp_imm_s(IntCC::NotEqual, enabled, 0)
    };
    let next_field_len = builder.ins().iadd_imm_s(field_len, count as i64);
    let field_room = builder.ins().icmp(
        IntCC::UnsignedLessThanOrEqual,
        next_field_len,
        field_capacity,
    );
    let mut valid = builder.ins().iconst(types::I8, 1);
    for (reg, expected) in (start..start + count).zip(expected_tags.iter().copied()) {
        if expected != SLOT_TREE_OBJECT as u8
            || guaranteed_tree_value(body, pc, reg, program, body_functions)
        {
            continue;
        }
        let tag = load_tag(builder, regs, reg);
        let field_valid = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, i64::from(expected));
        valid = builder.ins().band(valid, field_valid);
    }
    let fast_enough = builder.ins().band(field_room, valid);
    let fast_enough = builder.ins().band(fast_enough, enabled);
    let fast = builder.create_block();
    let slow = builder.create_block();
    let joined = builder.create_block();
    builder.ins().brif(fast_enough, fast, &[], slow, &[]);

    builder.switch_to_block(fast);
    let fields = builder
        .ins()
        .load(pointer, MemFlagsData::trusted(), view, TREE_FIELDS);
    for (offset, reg) in (start..start + count).enumerate() {
        let index = builder.ins().iadd_imm_s(field_len, offset as i64);
        let index = resize_integer(builder, index, pointer);
        let byte_offset = builder.ins().imul_imm_s(index, size_of::<i64>() as i64);
        let field = builder.ins().iadd(fields, byte_offset);
        let value = load_reg(builder, regs, reg);
        builder
            .ins()
            .store(MemFlagsData::trusted(), value, field, 0);
    }
    builder.ins().store(
        MemFlagsData::trusted(),
        next_field_len,
        view,
        TREE_FIELD_LEN,
    );
    for reg in start..start + count {
        clear_reg(builder, regs, reg);
    }
    let root = if count == 0 {
        builder.ins().iconst(types::I64, u32::MAX as i64)
    } else {
        field_len
    };
    let schema_bits = builder
        .ins()
        .iconst(types::I64, ((u64::from(schema)) << 32) as i64);
    let handle = builder.ins().bor(root, schema_bits);
    let tree_tag = builder.ins().iconst(types::I64, SLOT_TREE_OBJECT);
    store_tagged(builder, regs, dst, handle, tree_tag);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(slow);
    let args = [
        state,
        regs.base,
        builder.ins().iconst(types::I32, body.registers as i64),
        builder.ins().iconst(types::I32, dst as i64),
        builder.ins().iconst(types::I32, start as i64),
        builder.ins().iconst(types::I32, count as i64),
        builder.ins().iconst(types::I32, schema as i64),
    ];
    let affected: Vec<_> = std::iter::once(dst).chain(start..start + count).collect();
    emit_helper_call(
        builder,
        regs,
        &affected,
        helpers.tree_construct,
        &args,
        exit,
        pc,
    );
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(joined);
}

fn emit_direct_predicate(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    start: Reg,
    predicate: DirectPredicate,
) -> Value {
    let EmitContext {
        regs, tree_schemas, ..
    } = context;
    match predicate {
        DirectPredicate::ScalarEq { param, value } => {
            let source = start + param;
            let source_value = load_reg(builder, regs, source);
            let same_value = builder
                .ins()
                .icmp_imm_s(IntCC::Equal, source_value, value.bits());
            if context.kinds[source as usize].or_else(|| scalar_kind_at(context.body, pc, source))
                == Some(value.kind())
            {
                return same_value;
            }
            let source_tag = load_tag(builder, regs, source);
            let same_tag = builder
                .ins()
                .icmp_imm_s(IntCC::Equal, source_tag, value.kind().tag());
            builder.ins().band(same_value, same_tag)
        }
        DirectPredicate::Variant { param, id, variant } => {
            let source = start + param;
            let tree = if direct_aggregate_at(context, pc, source) {
                builder.ins().iconst(types::I8, 1)
            } else {
                let tag = load_tag(builder, regs, source);
                builder
                    .ins()
                    .icmp_imm_s(IntCC::Equal, tag, SLOT_TREE_OBJECT)
            };
            let handle = load_reg(builder, regs, source);
            let schema = builder.ins().ushr_imm_u(handle, 32);
            let schema = builder.ins().ireduce(types::I32, schema);
            let mut matches = builder.ins().iconst(types::I8, 0);
            for (schema_id, candidate) in tree_schemas.iter().enumerate() {
                if candidate.kind() != PackedKind::Enum(id, variant) {
                    continue;
                }
                let same = builder
                    .ins()
                    .icmp_imm_s(IntCC::Equal, schema, schema_id as i64);
                matches = builder.ins().bor(matches, same);
            }
            builder.ins().band(tree, matches)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_machine_call(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    start: Reg,
    count: u32,
    target: FuncRef,
    target_body: BodyId,
    target_registers: u32,
    continuation: Block,
) {
    let EmitContext {
        state,
        regs,
        exit,
        body_id,
        machine_registers,
        machine_stride,
        body,
        helpers,
        ..
    } = context;
    let pointer = builder.func.dfg.value_type(state);
    let child_exit = exit;

    if direct_static_tree_body(
        target_body,
        context.direct_parameter_kinds,
        context.guarded_returns,
    ) && !(regs.specialized_direct()
        && direct_static_tree_body(
            body_id,
            context.direct_parameter_kinds,
            context.guarded_returns,
        ))
    {
        let view = builder
            .ins()
            .load(pointer, MemFlagsData::trusted(), state, STATE_TREE_VIEW);
        let enabled = builder
            .ins()
            .load(types::I64, MemFlagsData::trusted(), view, TREE_ENABLED);
        let enabled = builder.ins().icmp_imm_s(IntCC::NotEqual, enabled, 0);
        let tree_enabled = builder.create_block();
        let tree_disabled = builder.create_block();
        builder.set_cold_block(tree_disabled);
        builder
            .ins()
            .brif(enabled, tree_enabled, &[], tree_disabled, &[]);
        builder.switch_to_block(tree_disabled);
        emit_vm_fallback(builder, regs, exit, pc);
        builder.switch_to_block(tree_enabled);
    }

    let fuel = regs.fuel(builder);
    let remaining = builder.ins().iadd_imm_s(fuel, -1);
    let has_fuel = builder.ins().icmp_imm_s(IntCC::NotEqual, remaining, 0);
    let invoke = builder.create_block();
    let yielded = builder.create_block();
    builder.set_cold_block(yielded);
    builder.ins().brif(has_fuel, invoke, &[], yielded, &[]);

    builder.switch_to_block(yielded);
    regs.spill_live(builder, &context.spill_at[pc]);
    let zero32 = builder.ins().iconst(types::I32, 0);
    store_exit(builder, exit, EXIT_TRAP, zero32);
    store_exit(builder, exit, EXIT_FUEL, remaining);
    let call_pc = builder.ins().iconst(types::I32, pc as i64);
    store_exit(builder, exit, EXIT_PC, call_pc);
    let status = builder.ins().iconst(types::I32, STATUS_YIELDED as i64);
    store_exit(builder, exit, EXIT_STATUS, status);
    regs.return_control(builder);

    builder.switch_to_block(invoke);
    let child_registers = match machine_registers {
        Some(registers) => builder.ins().iadd_imm_s(
            registers,
            i64::from(machine_stride) * size_of::<i64>() as i64,
        ),
        None => {
            let registers =
                builder
                    .ins()
                    .load(pointer, MemFlagsData::trusted(), state, STATE_MACHINE_BASE);
            builder.ins().iadd_imm_s(
                registers,
                i64::from(machine_stride) * size_of::<i64>() as i64,
            )
        }
    };
    let machine_end =
        builder
            .ins()
            .load(pointer, MemFlagsData::trusted(), state, STATE_MACHINE_END);
    let within_depth = builder
        .ins()
        .icmp(IntCC::UnsignedLessThan, child_registers, machine_end);
    let call_child = builder.create_block();
    let depth_fallback = builder.create_block();
    builder.set_cold_block(depth_fallback);
    builder
        .ins()
        .brif(within_depth, call_child, &[], depth_fallback, &[]);
    builder.switch_to_block(depth_fallback);
    emit_vm_fallback_live(builder, regs, exit, pc, &context.spill_at[pc]);

    builder.switch_to_block(call_child);
    for summary in context
        .guarded_returns
        .get(target_body.0 as usize)
        .into_iter()
        .flatten()
    {
        let returned = builder.create_block();
        let next_summary = builder.create_block();
        for condition in &summary.conditions {
            let actual = emit_direct_predicate(builder, context, pc, start, condition.predicate);
            let matches = if condition.expected {
                actual
            } else {
                builder.ins().icmp_imm_s(IntCC::Equal, actual, 0)
            };
            let next_condition = builder.create_block();
            builder
                .ins()
                .brif(matches, next_condition, &[], next_summary, &[]);
            builder.switch_to_block(next_condition);
        }
        if matches!(summary.result, DirectConstant::EmptyTree(_))
            && !(regs.specialized_direct()
                && direct_static_tree_body(
                    body_id,
                    context.direct_parameter_kinds,
                    context.guarded_returns,
                ))
        {
            let view = builder
                .ins()
                .load(pointer, MemFlagsData::trusted(), state, STATE_TREE_VIEW);
            let enabled =
                builder
                    .ins()
                    .load(types::I64, MemFlagsData::trusted(), view, TREE_ENABLED);
            let enabled = builder.ins().icmp_imm_s(IntCC::NotEqual, enabled, 0);
            builder
                .ins()
                .brif(enabled, returned, &[], next_summary, &[]);
        } else {
            builder.ins().jump(returned, &[]);
        }
        builder.switch_to_block(returned);
        let (value, tag) = match summary.result {
            DirectConstant::Scalar(value) => (
                builder.ins().iconst(types::I64, value.bits()),
                builder.ins().iconst(types::I64, value.kind().tag()),
            ),
            DirectConstant::EmptyTree(schema) => (
                builder
                    .ins()
                    .iconst(types::I64, TreeAggregate::encode_handle(u32::MAX, schema)),
                builder.ins().iconst(types::I64, SLOT_TREE_OBJECT),
            ),
        };
        for reg in start..start + count {
            clear_reg(builder, regs, reg);
        }
        store_tagged(builder, regs, dst, value, tag);
        regs.set_fuel(builder, remaining);
        builder.ins().jump(continuation, &[]);
        builder.switch_to_block(next_summary);
    }
    let mut call_args = vec![state, child_exit, child_registers, remaining];
    for offset in 0..count {
        let source = start + offset;
        call_args.push(load_reg(builder, regs, source));
        if context.direct_parameter_kinds[target_body.0 as usize][offset as usize]
            == DirectParameterKind::Tagged
        {
            call_args.push(load_tag(builder, regs, source));
        }
    }
    let call = builder.ins().call(target, &call_args);
    let results = builder.inst_results(call);
    let value = results[0];
    let metadata = results[1];
    let kind = builder.ins().band_imm_u(metadata, u32::MAX as i64);
    let child_fuel = builder.ins().ushr_imm_u(metadata, 32);
    let child_fuel = builder.ins().ireduce(types::I32, child_fuel);
    let returned = builder.ins().icmp_imm_s(IntCC::NotEqual, kind, SLOT_OPAQUE);
    let success = builder.create_block();
    let propagate = builder.create_block();
    builder.set_cold_block(propagate);
    builder.ins().brif(returned, success, &[], propagate, &[]);

    builder.switch_to_block(propagate);
    let continuation_live = context
        .spill_at
        .get(pc + 1)
        .unwrap_or(&context.spill_at[pc]);
    let propagate_live = context.spill_at[pc]
        .iter()
        .zip(continuation_live)
        .map(|(call, continuation)| *call || *continuation)
        .collect::<Vec<_>>();
    regs.spill_live(builder, &propagate_live);
    let child_status =
        builder
            .ins()
            .load(types::I32, MemFlagsData::trusted(), child_exit, EXIT_STATUS);
    let child_trap = builder
        .ins()
        .load(types::I32, MemFlagsData::trusted(), child_exit, EXIT_TRAP);
    let child_pc = builder
        .ins()
        .load(types::I32, MemFlagsData::trusted(), child_exit, EXIT_PC);
    let is_yielded = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, child_status, STATUS_YIELDED as i64);
    let suspend = builder.create_block();
    let propagated = builder.create_block();
    builder.set_cold_block(suspend);
    builder.set_cold_block(propagated);
    builder
        .ins()
        .brif(is_yielded, suspend, &[], propagated, &[]);

    builder.switch_to_block(suspend);
    let child_registers = if machine_registers.is_some() {
        builder.ins().iadd_imm_s(
            regs.base,
            i64::from(machine_stride) * size_of::<i64>() as i64,
        )
    } else {
        let machine_base =
            builder
                .ins()
                .load(pointer, MemFlagsData::trusted(), state, STATE_MACHINE_BASE);
        builder.ins().iadd_imm_s(
            machine_base,
            i64::from(machine_stride) * size_of::<i64>() as i64,
        )
    };
    let suspend_args = [
        state,
        regs.base,
        child_registers,
        builder.ins().iconst(types::I32, body.registers as i64),
        builder.ins().iconst(types::I32, target_registers as i64),
        builder.ins().iconst(types::I32, body_id.0 as i64),
        builder.ins().iconst(types::I32, target_body.0 as i64),
        child_pc,
        builder.ins().iconst(types::I32, dst as i64),
        builder.ins().iconst(types::I32, (pc + 1) as i64),
    ];
    builder.ins().call(helpers.suspend_call, &suspend_args);
    builder.ins().jump(propagated, &[]);

    builder.switch_to_block(propagated);
    let trapped = builder.ins().icmp_imm_s(IntCC::NotEqual, child_trap, 0);
    let record_trap = builder.create_block();
    let resume = builder.create_block();
    builder.set_cold_block(record_trap);
    builder.set_cold_block(resume);
    builder.ins().brif(trapped, record_trap, &[], resume, &[]);
    builder.switch_to_block(record_trap);
    let record_args = [
        state,
        builder.ins().iconst(types::I32, body_id.0 as i64),
        builder.ins().iconst(types::I32, target_body.0 as i64),
        builder.ins().iconst(types::I32, pc as i64),
    ];
    builder.ins().call(helpers.record_trap, &record_args);
    builder.ins().jump(resume, &[]);
    builder.switch_to_block(resume);
    let call_pc = builder.ins().iconst(types::I32, pc as i64);
    let resume_pc = builder.ins().select(trapped, child_pc, call_pc);
    store_exit(builder, exit, EXIT_PC, resume_pc);
    regs.return_control(builder);

    builder.switch_to_block(success);
    for reg in start..start + count {
        clear_reg(builder, regs, reg);
    }
    store_tagged(builder, regs, dst, value, kind);
    regs.set_fuel(builder, child_fuel);
    builder.ins().jump(continuation, &[]);
}

fn emit_vm_fallback(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    exit: Value,
    pc: usize,
) {
    regs.spill_all(builder);
    finish_vm_fallback(builder, regs, exit, pc);
}

fn emit_vm_fallback_live(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    exit: Value,
    pc: usize,
    live: &[bool],
) {
    regs.spill_live(builder, live);
    finish_vm_fallback(builder, regs, exit, pc);
}

fn finish_vm_fallback(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    exit: Value,
    pc: usize,
) {
    regs.spill_fuel(builder, exit);
    let pc = builder.ins().iconst(types::I32, pc as i64);
    store_exit(builder, exit, EXIT_PC, pc);
    let status = builder.ins().iconst(types::I32, STATUS_VM_FALLBACK as i64);
    store_exit(builder, exit, EXIT_STATUS, status);
    regs.return_control(builder);
}

fn emit_helper_call(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    affected: &[Reg],
    helper: FuncRef,
    args: &[Value],
    exit: Value,
    pc: usize,
) {
    regs.spill(builder, affected.iter().copied());
    let call = builder.ins().call(helper, args);
    let status = builder.inst_results(call)[0];
    let failed = builder
        .ins()
        .icmp_imm_s(IntCC::NotEqual, status, HELPER_SUCCESS as i64);
    fallback_if(builder, regs, failed, exit, pc);
    regs.reload(builder, affected.iter().copied());
}

fn emit_clone_object(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
) {
    let EmitContext {
        state,
        regs,
        exit,
        helpers,
        ..
    } = context;
    let args = [
        state,
        builder.ins().iconst(types::I32, dst as i64),
        builder.ins().iconst(types::I32, src as i64),
    ];
    let affected = [dst, src];
    emit_helper_call(
        builder,
        regs,
        &affected,
        helpers.clone_object,
        &args,
        exit,
        pc,
    );
}

fn borrow_reg(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    exit: Value,
    pc: usize,
    dst: Reg,
    src: Reg,
) {
    let tag = load_tag(builder, regs, src);
    let uninitialized = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_UNINIT);
    let opaque = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_OPAQUE);
    let unsupported = builder.ins().bor(uninitialized, opaque);
    fallback_if(builder, regs, unsupported, exit, pc);

    let object = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_OBJECT);
    let borrowed = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_BORROWED);
    let int_object = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_LIST_OBJECT);
    let int_borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_LIST_BORROWED);
    let shared_int_object =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_LIST_OBJECT);
    let shared_int_borrowed =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_LIST_BORROWED);
    let map_object = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_MAP_OBJECT);
    let map_borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_MAP_BORROWED);
    let shared_map_object = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_MAP_OBJECT);
    let shared_map_borrowed =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_MAP_BORROWED);
    let object_like = builder.ins().bor(object, borrowed);
    let int_list = builder.ins().bor(int_object, int_borrowed);
    let shared_int_list = builder.ins().bor(shared_int_object, shared_int_borrowed);
    let int_list = builder.ins().bor(int_list, shared_int_list);
    let object_like = builder.ins().bor(object_like, int_list);
    let int_map = builder.ins().bor(map_object, map_borrowed);
    let shared_map = builder.ins().bor(shared_map_object, shared_map_borrowed);
    let int_map = builder.ins().bor(int_map, shared_map);
    let object_like = builder.ins().bor(object_like, int_map);
    let objects = builder.create_block();
    let scalars = builder.create_block();
    let joined = builder.create_block();
    builder.ins().brif(object_like, objects, &[], scalars, &[]);

    builder.switch_to_block(objects);
    let handle = load_reg(builder, regs, src);
    let borrowed = builder.ins().iconst(types::I64, SLOT_BORROWED);
    let int_borrowed = builder.ins().iconst(types::I64, SLOT_INT_LIST_BORROWED);
    let shared_int_borrowed = builder
        .ins()
        .iconst(types::I64, SLOT_SHARED_INT_LIST_BORROWED);
    let map_borrowed_tag = builder.ins().iconst(types::I64, SLOT_INT_MAP_BORROWED);
    let shared_map_borrowed_tag = builder
        .ins()
        .iconst(types::I64, SLOT_SHARED_INT_MAP_BORROWED);
    let int_borrowed = builder
        .ins()
        .select(shared_int_list, shared_int_borrowed, int_borrowed);
    let borrowed = builder.ins().select(int_list, int_borrowed, borrowed);
    let map_borrowed_tag =
        builder
            .ins()
            .select(shared_map, shared_map_borrowed_tag, map_borrowed_tag);
    let borrowed = builder.ins().select(int_map, map_borrowed_tag, borrowed);
    store_tagged(builder, regs, dst, handle, borrowed);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(scalars);
    let value = load_reg(builder, regs, src);
    store_tagged(builder, regs, dst, value, tag);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(joined);
}

fn emit_list_index(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    body: &Body,
    pc: usize,
    index: Reg,
    len: Value,
) -> (Value, Value) {
    let value = load_reg(builder, regs, index);
    let out_of_bounds = match nonnegative_remainder_bound(body, pc, index) {
        Some(maximum) => {
            builder
                .ins()
                .icmp_imm_s(IntCC::UnsignedLessThanOrEqual, len, maximum as i64)
        }
        None => {
            let negative = builder.ins().icmp_imm_s(IntCC::SignedLessThan, value, 0);
            let past_end = builder
                .ins()
                .icmp(IntCC::UnsignedGreaterThanOrEqual, value, len);
            builder.ins().bor(negative, past_end)
        }
    };
    (value, out_of_bounds)
}

fn emit_int_list_guard(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    guard: ListGuard,
) {
    let EmitContext {
        state, regs, exit, ..
    } = context;
    let tag = load_tag(builder, regs, guard.owner);
    let unsupported = builder
        .ins()
        .icmp_imm_s(IntCC::NotEqual, tag, SLOT_INT_LIST_OBJECT);
    fallback_if(builder, regs, unsupported, exit, pc);
    let view = load_reg(builder, regs, guard.owner);
    let pointer = builder.func.dfg.value_type(state);
    let view = resize_integer(builder, view, pointer);
    let len = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, VIEW_LEN);
    let too_short =
        builder
            .ins()
            .icmp_imm_s(IntCC::UnsignedLessThan, len, guard.minimum_len as i64);
    fallback_if(builder, regs, too_short, exit, pc);
}

fn emit_int_list_check(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    object: Reg,
    index: Reg,
) -> (Value, Value) {
    let EmitContext {
        state,
        regs,
        exit,
        body,
        kinds,
        ..
    } = context;
    let tag = load_tag(builder, regs, object);
    let unique = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_LIST_OBJECT);
    let shared = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_LIST_OBJECT);
    let supported = builder.ins().bor(unique, shared);
    let unsupported = builder.ins().icmp_imm_s(IntCC::Equal, supported, 0);
    fallback_if(builder, regs, unsupported, exit, pc);

    if kinds[index as usize] != Some(ScalarKind::Int) {
        let index_tag = load_tag(builder, regs, index);
        let unsupported = builder
            .ins()
            .icmp_imm_s(IntCC::NotEqual, index_tag, SLOT_INT);
        fallback_if(builder, regs, unsupported, exit, pc);
    }

    let view = load_reg(builder, regs, object);
    let pointer = builder.func.dfg.value_type(state);
    let view = resize_integer(builder, view, pointer);
    let len = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, VIEW_LEN);
    let (index, out_of_bounds) = emit_list_index(builder, regs, body, pc, index, len);
    fallback_if(builder, regs, out_of_bounds, exit, pc);

    let data = builder
        .ins()
        .load(pointer, MemFlagsData::trusted(), view, VIEW_DATA);
    let index = resize_integer(builder, index, pointer);
    let offset = builder.ins().imul_imm_s(index, size_of::<i64>() as i64);
    (view, builder.ins().iadd(data, offset))
}

fn emit_int_list_read(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
    index: Reg,
) {
    let EmitContext {
        state,
        regs,
        exit,
        body,
        guarded_lists,
        helpers,
        kinds,
        ..
    } = context;
    if let Some(owner) = guarded_lists[pc] {
        let view = load_reg(builder, regs, owner);
        let pointer = builder.func.dfg.value_type(state);
        let view = resize_integer(builder, view, pointer);
        let data = builder
            .ins()
            .load(pointer, MemFlagsData::trusted(), view, VIEW_DATA);
        let index = load_reg(builder, regs, index);
        let index = resize_integer(builder, index, pointer);
        let offset = builder.ins().imul_imm_s(index, size_of::<i64>() as i64);
        let element = builder.ins().iadd(data, offset);
        let value = builder
            .ins()
            .load(types::I64, MemFlagsData::trusted(), element, 0);
        store_reg(builder, regs, dst, value, ScalarKind::Int);
        clear_reg(builder, regs, src);
        return;
    }
    let slow = builder.create_block();
    let candidate = builder.create_block();
    let fast = builder.create_block();
    let joined = builder.create_block();
    let tag = load_tag(builder, regs, src);
    let borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_LIST_BORROWED);
    let shared_borrowed =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_LIST_BORROWED);
    let borrowed = builder.ins().bor(borrowed, shared_borrowed);
    let valid = if kinds[index as usize] == Some(ScalarKind::Int) {
        borrowed
    } else {
        let index_tag = load_tag(builder, regs, index);
        let integer = builder.ins().icmp_imm_s(IntCC::Equal, index_tag, SLOT_INT);
        builder.ins().band(borrowed, integer)
    };
    builder.ins().brif(valid, candidate, &[], slow, &[]);

    builder.switch_to_block(candidate);
    let view = load_reg(builder, regs, src);
    let pointer = builder.func.dfg.value_type(state);
    let view = resize_integer(builder, view, pointer);
    let len = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, VIEW_LEN);
    let (index_value, out_of_bounds) = emit_list_index(builder, regs, body, pc, index, len);
    let ready = builder.ins().icmp_imm_s(IntCC::Equal, out_of_bounds, 0);
    builder.ins().brif(ready, fast, &[], slow, &[]);

    builder.switch_to_block(fast);
    let data = builder
        .ins()
        .load(pointer, MemFlagsData::trusted(), view, VIEW_DATA);
    let offset = resize_integer(builder, index_value, pointer);
    let offset = builder.ins().imul_imm_s(offset, size_of::<i64>() as i64);
    let element = builder.ins().iadd(data, offset);
    let value = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), element, 0);
    store_reg(builder, regs, dst, value, ScalarKind::Int);
    clear_reg(builder, regs, src);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(slow);
    let args = [
        state,
        builder.ins().iconst(types::I32, dst as i64),
        builder.ins().iconst(types::I32, src as i64),
        builder.ins().iconst(types::I32, index as i64),
    ];
    let affected = [dst, src, index];
    emit_helper_call(builder, regs, &affected, helpers.list_read, &args, exit, pc);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(joined);
}

fn emit_int_list_write(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    root: Reg,
    index: Reg,
    value: Reg,
) {
    let EmitContext {
        state,
        regs,
        exit,
        body,
        guarded_lists,
        helpers,
        kinds,
        ..
    } = context;
    if let Some(owner) = guarded_lists[pc] {
        let view = load_reg(builder, regs, owner);
        let pointer = builder.func.dfg.value_type(state);
        let view = resize_integer(builder, view, pointer);
        let data = builder
            .ins()
            .load(pointer, MemFlagsData::trusted(), view, VIEW_DATA);
        let index = load_reg(builder, regs, index);
        let index = resize_integer(builder, index, pointer);
        let offset = builder.ins().imul_imm_s(index, size_of::<i64>() as i64);
        let element = builder.ins().iadd(data, offset);
        let new_value = load_reg(builder, regs, value);
        builder
            .ins()
            .store(MemFlagsData::trusted(), new_value, element, 0);
        clear_reg(builder, regs, value);
        return;
    }
    let slow = builder.create_block();
    let candidate = builder.create_block();
    let fast = builder.create_block();
    let joined = builder.create_block();
    let tag = load_tag(builder, regs, root);
    let owned = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_LIST_OBJECT);
    let mut valid = owned;
    if kinds[index as usize] != Some(ScalarKind::Int) {
        let index_tag = load_tag(builder, regs, index);
        let integer = builder.ins().icmp_imm_s(IntCC::Equal, index_tag, SLOT_INT);
        valid = builder.ins().band(valid, integer);
    }
    if kinds[value as usize] != Some(ScalarKind::Int) {
        let value_tag = load_tag(builder, regs, value);
        let integer = builder.ins().icmp_imm_s(IntCC::Equal, value_tag, SLOT_INT);
        valid = builder.ins().band(valid, integer);
    }
    builder.ins().brif(valid, candidate, &[], slow, &[]);

    builder.switch_to_block(candidate);
    let view = load_reg(builder, regs, root);
    let pointer = builder.func.dfg.value_type(state);
    let view = resize_integer(builder, view, pointer);
    let len = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, VIEW_LEN);
    let (index_value, out_of_bounds) = emit_list_index(builder, regs, body, pc, index, len);
    let ready = builder.ins().icmp_imm_s(IntCC::Equal, out_of_bounds, 0);
    builder.ins().brif(ready, fast, &[], slow, &[]);

    builder.switch_to_block(fast);
    let data = builder
        .ins()
        .load(pointer, MemFlagsData::trusted(), view, VIEW_DATA);
    let offset = resize_integer(builder, index_value, pointer);
    let offset = builder.ins().imul_imm_s(offset, size_of::<i64>() as i64);
    let element = builder.ins().iadd(data, offset);
    let new_value = load_reg(builder, regs, value);
    builder
        .ins()
        .store(MemFlagsData::trusted(), new_value, element, 0);
    clear_reg(builder, regs, value);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(slow);
    let args = [
        state,
        builder.ins().iconst(types::I32, root as i64),
        builder.ins().iconst(types::I32, index as i64),
        builder.ins().iconst(types::I32, value as i64),
    ];
    let affected = [root, index, value];
    emit_helper_call(
        builder,
        regs,
        &affected,
        helpers.list_write,
        &args,
        exit,
        pc,
    );
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(joined);
}

fn emit_int_map_write(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    root: Reg,
    key: Reg,
    value: Reg,
) {
    let EmitContext {
        state,
        regs,
        exit,
        body,
        helpers,
        kinds,
        ..
    } = context;
    let slow = builder.create_block();
    let candidate = builder.create_block();
    let dense = builder.create_block();
    let existing = builder.create_block();
    let update = builder.create_block();
    let append = builder.create_block();
    let append_ready = builder.create_block();
    let fast_done = builder.create_block();
    let joined = builder.create_block();

    let tag = load_tag(builder, regs, root);
    let mut supported = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_MAP_OBJECT);
    for (reg, kind) in [(key, ScalarKind::Int), (value, ScalarKind::Int)] {
        if kinds[reg as usize] != Some(kind) {
            let tag = load_tag(builder, regs, reg);
            let scalar = builder.ins().icmp_imm_s(IntCC::Equal, tag, kind.tag());
            supported = builder.ins().band(supported, scalar);
        }
    }
    builder.ins().brif(supported, candidate, &[], slow, &[]);

    builder.switch_to_block(candidate);
    let view = load_reg(builder, regs, root);
    let pointer = builder.func.dfg.value_type(state);
    let view = resize_integer(builder, view, pointer);
    let len = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, VIEW_LEN);
    let key_value = load_reg(builder, regs, key);
    let negative = builder
        .ins()
        .icmp_imm_s(IntCC::SignedLessThan, key_value, 0);
    let past_dense = builder
        .ins()
        .icmp(IntCC::UnsignedGreaterThan, key_value, len);
    let invalid = builder.ins().bor(negative, past_dense);
    let ready = builder.ins().icmp_imm_s(IntCC::Equal, invalid, 0);
    builder.ins().brif(ready, dense, &[], slow, &[]);

    builder.switch_to_block(dense);
    let data = builder
        .ins()
        .load(pointer, MemFlagsData::trusted(), view, VIEW_DATA);
    let index = resize_integer(builder, key_value, pointer);
    let offset = builder.ins().imul_imm_s(index, 2 * size_of::<i64>() as i64);
    let entry = builder.ins().iadd(data, offset);
    let in_range = builder.ins().icmp(IntCC::UnsignedLessThan, key_value, len);
    builder.ins().brif(in_range, existing, &[], append, &[]);

    builder.switch_to_block(existing);
    let stored_key = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), entry, 0);
    let matching = builder.ins().icmp(IntCC::Equal, stored_key, key_value);
    builder.ins().brif(matching, update, &[], slow, &[]);

    builder.switch_to_block(update);
    let new_value = load_reg(builder, regs, value);
    builder.ins().store(
        MemFlagsData::trusted(),
        new_value,
        entry,
        size_of::<i64>() as i32,
    );
    builder.ins().jump(fast_done, &[]);

    builder.switch_to_block(append);
    let capacity = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, VIEW_CAPACITY);
    let has_capacity = builder.ins().icmp(IntCC::UnsignedLessThan, len, capacity);
    builder
        .ins()
        .brif(has_capacity, append_ready, &[], slow, &[]);

    builder.switch_to_block(append_ready);
    builder
        .ins()
        .store(MemFlagsData::trusted(), key_value, entry, 0);
    let new_value = load_reg(builder, regs, value);
    builder.ins().store(
        MemFlagsData::trusted(),
        new_value,
        entry,
        size_of::<i64>() as i32,
    );
    let next_len = builder.ins().iadd_imm_s(len, 1);
    builder
        .ins()
        .store(MemFlagsData::trusted(), next_len, view, VIEW_LEN);
    let dirty = builder.ins().iconst(types::I64, 1);
    builder
        .ins()
        .store(MemFlagsData::trusted(), dirty, view, VIEW_DIRTY);
    builder.ins().jump(fast_done, &[]);

    builder.switch_to_block(fast_done);
    clear_reg(builder, regs, value);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(slow);
    let capacity = nonnegative_remainder_bound(body, pc, key)
        .and_then(|maximum| maximum.checked_add(1))
        .unwrap_or(0);
    let args = [
        state,
        builder.ins().iconst(types::I32, root as i64),
        builder.ins().iconst(types::I32, key as i64),
        builder.ins().iconst(types::I32, value as i64),
        builder.ins().iconst(types::I32, capacity as i64),
    ];
    emit_helper_call(
        builder,
        regs,
        &[root, key, value],
        helpers.map_write,
        &args,
        exit,
        pc,
    );
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(joined);
}

#[allow(clippy::too_many_arguments)]
fn emit_int_list_push(
    builder: &mut FunctionBuilder<'_>,
    state: Value,
    regs: &NativeRegisters,
    exit: Value,
    pc: usize,
    dst: Reg,
    list: Reg,
    value: Reg,
    writeback: Reg,
    value_is_int: bool,
    helper: FuncRef,
) {
    let slow = builder.create_block();
    let candidate = builder.create_block();
    let fast = builder.create_block();
    let joined = builder.create_block();

    let list_tag = load_tag(builder, regs, list);
    let owned = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, list_tag, SLOT_INT_LIST_OBJECT);
    let valid = if value_is_int {
        owned
    } else {
        let value_tag = load_tag(builder, regs, value);
        let integer = builder.ins().icmp_imm_s(IntCC::Equal, value_tag, SLOT_INT);
        builder.ins().band(owned, integer)
    };
    builder.ins().brif(valid, candidate, &[], slow, &[]);

    builder.switch_to_block(candidate);
    let view = load_reg(builder, regs, list);
    let pointer = builder.func.dfg.value_type(state);
    let view = resize_integer(builder, view, pointer);
    let len = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, VIEW_LEN);
    let capacity = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, VIEW_CAPACITY);
    let room = builder.ins().icmp(IntCC::UnsignedLessThan, len, capacity);
    builder.ins().brif(room, fast, &[], slow, &[]);

    builder.switch_to_block(fast);
    let data = builder
        .ins()
        .load(pointer, MemFlagsData::trusted(), view, VIEW_DATA);
    let offset = resize_integer(builder, len, pointer);
    let offset = builder.ins().imul_imm_s(offset, size_of::<i64>() as i64);
    let element = builder.ins().iadd(data, offset);
    let value_bits = load_reg(builder, regs, value);
    builder
        .ins()
        .store(MemFlagsData::trusted(), value_bits, element, 0);
    let next_len = builder.ins().iadd_imm_s(len, 1);
    builder
        .ins()
        .store(MemFlagsData::trusted(), next_len, view, VIEW_LEN);
    let dirty = builder.ins().iconst(types::I64, 1);
    builder
        .ins()
        .store(MemFlagsData::trusted(), dirty, view, VIEW_DIRTY);
    if list != writeback {
        clear_reg(builder, regs, list);
        let object = builder.ins().iconst(types::I64, SLOT_INT_LIST_OBJECT);
        store_tagged(builder, regs, writeback, view, object);
    }
    clear_reg(builder, regs, value);
    let zero = builder.ins().iconst(types::I64, 0);
    store_reg(builder, regs, dst, zero, ScalarKind::Unit);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(slow);
    let args = [
        state,
        builder.ins().iconst(types::I32, dst as i64),
        builder.ins().iconst(types::I32, list as i64),
        builder.ins().iconst(types::I32, value as i64),
        builder.ins().iconst(types::I32, writeback as i64),
    ];
    let affected = [dst, list, value, writeback];
    emit_helper_call(builder, regs, &affected, helper, &args, exit, pc);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(joined);
}

fn resize_integer(builder: &mut FunctionBuilder<'_>, value: Value, ty: Type) -> Value {
    match builder.func.dfg.value_type(value).bits().cmp(&ty.bits()) {
        std::cmp::Ordering::Less => builder.ins().uextend(ty, value),
        std::cmp::Ordering::Equal => value,
        std::cmp::Ordering::Greater => builder.ins().ireduce(ty, value),
    }
}

fn emit_equality(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    a: Reg,
    b: Reg,
    negated: bool,
) -> Value {
    let EmitContext {
        regs, exit, kinds, ..
    } = context;
    let kind = kinds[a as usize];
    if let Some(kind) = kind {
        if kind == ScalarKind::Float {
            let a = load_float(builder, regs, a);
            let b = load_float(builder, regs, b);
            return builder.ins().fcmp(
                if negated {
                    FloatCC::NotEqual
                } else {
                    FloatCC::Equal
                },
                a,
                b,
            );
        }
        let a = load_reg(builder, regs, a);
        let b = load_reg(builder, regs, b);
        return builder.ins().icmp(
            if negated {
                IntCC::NotEqual
            } else {
                IntCC::Equal
            },
            a,
            b,
        );
    }
    let a_tag = load_tag(builder, regs, a);
    let b_tag = load_tag(builder, regs, b);
    let different = builder.ins().icmp(IntCC::NotEqual, a_tag, b_tag);
    let uninitialized = builder.ins().icmp_imm_s(IntCC::Equal, a_tag, SLOT_UNINIT);
    let opaque = builder.ins().icmp_imm_s(IntCC::Equal, a_tag, SLOT_OPAQUE);
    let object = builder.ins().icmp_imm_s(IntCC::Equal, a_tag, SLOT_OBJECT);
    let borrowed = builder.ins().icmp_imm_s(IntCC::Equal, a_tag, SLOT_BORROWED);
    let int_object = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, a_tag, SLOT_INT_LIST_OBJECT);
    let int_borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, a_tag, SLOT_INT_LIST_BORROWED);
    let shared_int_object =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, a_tag, SLOT_SHARED_INT_LIST_OBJECT);
    let shared_int_borrowed =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, a_tag, SLOT_SHARED_INT_LIST_BORROWED);
    let int_map_object = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, a_tag, SLOT_INT_MAP_OBJECT);
    let int_map_borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, a_tag, SLOT_INT_MAP_BORROWED);
    let shared_int_map_object =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, a_tag, SLOT_SHARED_INT_MAP_OBJECT);
    let shared_int_map_borrowed =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, a_tag, SLOT_SHARED_INT_MAP_BORROWED);
    let object = builder.ins().bor(object, int_object);
    let object = builder.ins().bor(object, shared_int_object);
    let object = builder.ins().bor(object, int_map_object);
    let object = builder.ins().bor(object, shared_int_map_object);
    let borrowed = builder.ins().bor(borrowed, int_borrowed);
    let borrowed = builder.ins().bor(borrowed, shared_int_borrowed);
    let borrowed = builder.ins().bor(borrowed, int_map_borrowed);
    let borrowed = builder.ins().bor(borrowed, shared_int_map_borrowed);
    let unsupported = builder.ins().bor(different, uninitialized);
    let unsupported = builder.ins().bor(unsupported, opaque);
    let unsupported = builder.ins().bor(unsupported, object);
    let unsupported = builder.ins().bor(unsupported, borrowed);
    fallback_if(builder, regs, unsupported, exit, pc);

    let floating = builder.ins().icmp_imm_s(IntCC::Equal, a_tag, SLOT_FLOAT);
    let floats = builder.create_block();
    let integers = builder.create_block();
    let joined = builder.create_block();
    builder.append_block_param(joined, types::I8);
    builder.ins().brif(floating, floats, &[], integers, &[]);

    builder.switch_to_block(floats);
    let a_float = load_float(builder, regs, a);
    let b_float = load_float(builder, regs, b);
    let value = builder.ins().fcmp(
        if negated {
            FloatCC::NotEqual
        } else {
            FloatCC::Equal
        },
        a_float,
        b_float,
    );
    let value = [value.into()];
    builder.ins().jump(joined, &value);

    builder.switch_to_block(integers);
    let a = load_reg(builder, regs, a);
    let b = load_reg(builder, regs, b);
    let value = builder.ins().icmp(
        if negated {
            IntCC::NotEqual
        } else {
            IntCC::Equal
        },
        a,
        b,
    );
    let value = [value.into()];
    builder.ins().jump(joined, &value);

    builder.switch_to_block(joined);
    builder.block_params(joined)[0]
}

fn emit_ordering(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    a: Reg,
    b: Reg,
    integer: IntCC,
    float: FloatCC,
) -> Value {
    let EmitContext {
        regs, exit, kinds, ..
    } = context;
    let kind = kinds[a as usize];
    match kind {
        Some(ScalarKind::Int) => {
            let a = load_reg(builder, regs, a);
            let b = load_reg(builder, regs, b);
            return builder.ins().icmp(integer, a, b);
        }
        Some(ScalarKind::Float) => {
            let a = load_float(builder, regs, a);
            let b = load_float(builder, regs, b);
            return builder.ins().fcmp(float, a, b);
        }
        _ => {}
    }
    let a_tag = load_tag(builder, regs, a);
    let b_tag = load_tag(builder, regs, b);
    let different = builder.ins().icmp(IntCC::NotEqual, a_tag, b_tag);
    let integer_tag = builder.ins().icmp_imm_s(IntCC::Equal, a_tag, SLOT_INT);
    let float_tag = builder.ins().icmp_imm_s(IntCC::Equal, a_tag, SLOT_FLOAT);
    let scalar = builder.ins().bor(integer_tag, float_tag);
    let unsupported_tag = builder.ins().icmp_imm_s(IntCC::Equal, scalar, 0);
    let unsupported = builder.ins().bor(different, unsupported_tag);
    fallback_if(builder, regs, unsupported, exit, pc);

    let floats = builder.create_block();
    let integers = builder.create_block();
    let joined = builder.create_block();
    builder.append_block_param(joined, types::I8);
    builder.ins().brif(float_tag, floats, &[], integers, &[]);

    builder.switch_to_block(floats);
    let a_float = load_float(builder, regs, a);
    let b_float = load_float(builder, regs, b);
    let value = builder.ins().fcmp(float, a_float, b_float);
    let value = [value.into()];
    builder.ins().jump(joined, &value);

    builder.switch_to_block(integers);
    let a = load_reg(builder, regs, a);
    let b = load_reg(builder, regs, b);
    let value = builder.ins().icmp(integer, a, b);
    let value = [value.into()];
    builder.ins().jump(joined, &value);

    builder.switch_to_block(joined);
    builder.block_params(joined)[0]
}

fn emit_backedge(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    exit: Value,
    target: Block,
    target_pc: u32,
    live: &[bool],
) {
    let fuel = regs.fuel(builder);
    let remaining = builder.ins().iadd_imm_s(fuel, -1);
    regs.set_fuel(builder, remaining);
    let exhausted = builder.ins().icmp_imm_s(IntCC::Equal, remaining, 0);
    let yielded = builder.create_block();
    let continued = builder.create_block();
    builder.ins().brif(exhausted, yielded, &[], continued, &[]);

    builder.switch_to_block(yielded);
    regs.spill_live(builder, live);
    regs.spill_fuel(builder, exit);
    let pc = builder.ins().iconst(types::I32, target_pc as i64);
    store_exit(builder, exit, EXIT_PC, pc);
    let status = builder.ins().iconst(types::I32, STATUS_YIELDED as i64);
    store_exit(builder, exit, EXIT_STATUS, status);
    regs.return_control(builder);

    builder.switch_to_block(continued);
    builder.ins().jump(target, &[]);
}

fn emit_div(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    exit: Value,
    pc: usize,
    dst: Reg,
    operands: (Reg, Reg),
    remainder: bool,
) {
    let (lhs, rhs) = operands;
    let lhs = load_reg(builder, regs, lhs);
    let rhs = load_reg(builder, regs, rhs);
    emit_checked_div(builder, regs, exit, pc, dst, (lhs, rhs), remainder);
}

#[derive(Clone, Copy)]
enum FloatOp {
    Add,
    Sub,
    Mul,
    Div,
}

fn emit_float(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    exit: Value,
    pc: usize,
    dst: Reg,
    operands: (Reg, Reg),
    operation: FloatOp,
) {
    let (a, b) = operands;
    let a = load_float(builder, regs, a);
    let b = load_float(builder, regs, b);
    if matches!(operation, FloatOp::Div) {
        let zero = builder.ins().f64const(Ieee64::with_bits(0));
        let zero = builder.ins().fcmp(FloatCC::Equal, b, zero);
        trap_if(builder, regs, zero, exit, pc, NativeTrapKind::DivByZero);
    }
    let value = match operation {
        FloatOp::Add => builder.ins().fadd(a, b),
        FloatOp::Sub => builder.ins().fsub(a, b),
        FloatOp::Mul => builder.ins().fmul(a, b),
        FloatOp::Div => builder.ins().fdiv(a, b),
    };
    let kind = match operation {
        FloatOp::Add => NativeTrapKind::FloatAddOverflow,
        FloatOp::Sub => NativeTrapKind::FloatSubOverflow,
        FloatOp::Mul => NativeTrapKind::FloatMulOverflow,
        FloatOp::Div => NativeTrapKind::FloatDivOverflow,
    };
    let bits = builder
        .ins()
        .bitcast(types::I64, MemFlagsData::new(), value);
    let exponent = builder
        .ins()
        .iconst(types::I64, 0x7ff0_0000_0000_0000_u64 as i64);
    let masked = builder.ins().band(bits, exponent);
    let non_finite = builder.ins().icmp(IntCC::Equal, masked, exponent);
    trap_if(builder, regs, non_finite, exit, pc, kind);
    store_reg(builder, regs, dst, bits, ScalarKind::Float);
}

fn emit_div_imm(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    operand: (Reg, i64),
    remainder: bool,
) {
    let EmitContext {
        regs, exit, body, ..
    } = context;
    let (src, immediate) = operand;
    let lhs = load_reg(builder, regs, src);
    let magnitude = immediate.unsigned_abs();
    if magnitude.is_power_of_two() {
        let mask = builder.ins().iconst(types::I64, (magnitude - 1) as i64);
        let nonnegative = nonnegative_at(body, pc, src);
        let (adjusted, bias) = if nonnegative {
            (lhs, builder.ins().iconst(types::I64, 0))
        } else {
            let shift = builder.ins().iconst(types::I64, 63);
            let sign = builder.ins().sshr(lhs, shift);
            let bias = builder.ins().band(sign, mask);
            (builder.ins().iadd(lhs, bias), bias)
        };
        let value = if remainder {
            let masked = builder.ins().band(adjusted, mask);
            builder.ins().isub(masked, bias)
        } else {
            let shift = builder
                .ins()
                .iconst(types::I64, magnitude.trailing_zeros() as i64);
            let quotient = builder.ins().sshr(adjusted, shift);
            if immediate < 0 {
                if immediate == -1 {
                    let overflow = builder.ins().icmp_imm_s(IntCC::Equal, lhs, i64::MIN);
                    trap_if(
                        builder,
                        regs,
                        overflow,
                        exit,
                        pc,
                        NativeTrapKind::DivOverflow,
                    );
                }
                builder.ins().ineg(quotient)
            } else {
                quotient
            }
        };
        store_reg(builder, regs, dst, value, ScalarKind::Int);
        return;
    }
    let rhs = builder.ins().iconst(types::I64, immediate);
    emit_checked_div(builder, regs, exit, pc, dst, (lhs, rhs), remainder);
}

fn emit_checked_div(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    exit: Value,
    pc: usize,
    dst: Reg,
    operands: (Value, Value),
    remainder: bool,
) {
    let (lhs, rhs) = operands;
    let zero = builder.ins().icmp_imm_s(IntCC::Equal, rhs, 0);
    trap_if(
        builder,
        regs,
        zero,
        exit,
        pc,
        if remainder {
            NativeTrapKind::RemByZero
        } else {
            NativeTrapKind::DivByZero
        },
    );
    let minimum = builder.ins().iconst(types::I64, i64::MIN);
    let negative_one = builder.ins().iconst(types::I64, -1);
    let minimum = builder.ins().icmp(IntCC::Equal, lhs, minimum);
    let negative_one = builder.ins().icmp(IntCC::Equal, rhs, negative_one);
    let overflow = builder.ins().band(minimum, negative_one);
    let value = if remainder {
        let wrapped = builder.create_block();
        let ordinary = builder.create_block();
        let joined = builder.create_block();
        builder.append_block_param(joined, types::I64);
        builder.ins().brif(overflow, wrapped, &[], ordinary, &[]);
        builder.switch_to_block(wrapped);
        let zero = builder.ins().iconst(types::I64, 0);
        let zero = [zero.into()];
        builder.ins().jump(joined, &zero);
        builder.switch_to_block(ordinary);
        let value = builder.ins().srem(lhs, rhs);
        let value = [value.into()];
        builder.ins().jump(joined, &value);
        builder.switch_to_block(joined);
        builder.block_params(joined)[0]
    } else {
        trap_if(
            builder,
            regs,
            overflow,
            exit,
            pc,
            NativeTrapKind::DivOverflow,
        );
        builder.ins().sdiv(lhs, rhs)
    };
    store_reg(builder, regs, dst, value, ScalarKind::Int);
}

fn trap_if(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    condition: Value,
    exit: Value,
    pc: usize,
    kind: NativeTrapKind,
) {
    let trapped = builder.create_block();
    let continued = builder.create_block();
    builder.ins().brif(condition, trapped, &[], continued, &[]);
    builder.switch_to_block(trapped);
    regs.spill_fuel(builder, exit);
    regs.store_trap_body(builder, exit);
    let kind = builder.ins().iconst(types::I32, kind as i64);
    store_exit(builder, exit, EXIT_TRAP, kind);
    let pc = builder.ins().iconst(types::I32, pc as i64);
    store_exit(builder, exit, EXIT_PC, pc);
    let status = builder.ins().iconst(types::I32, STATUS_FINISHED as i64);
    store_exit(builder, exit, EXIT_STATUS, status);
    regs.return_control(builder);
    builder.switch_to_block(continued);
}

fn fallback_if(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    condition: Value,
    exit: Value,
    pc: usize,
) {
    let fallback = builder.create_block();
    let continued = builder.create_block();
    builder.ins().brif(condition, fallback, &[], continued, &[]);
    builder.switch_to_block(fallback);
    emit_vm_fallback(builder, regs, exit, pc);
    builder.switch_to_block(continued);
}

fn copy_reg(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
    take: bool,
) {
    let EmitContext {
        regs, exit, kinds, ..
    } = context;
    if direct_aggregate_at(context, pc, src) {
        let value = load_reg(builder, regs, src);
        let tag = load_tag(builder, regs, src);
        if take {
            clear_reg(builder, regs, src);
        }
        store_tagged(builder, regs, dst, value, tag);
        return;
    }
    let kind = kinds[src as usize].or_else(|| scalar_kind_at(context.body, pc, src));
    if kind.is_none() && !take {
        let cloned = builder.create_block();
        let scalar = builder.create_block();
        let joined = builder.create_block();
        let tag = load_tag(builder, regs, src);
        let scalar_tag = builder.ins().iadd_imm_s(tag, -SLOT_INT);
        let scalar_source = builder
            .ins()
            .icmp_imm_s(IntCC::UnsignedLessThan, scalar_tag, 4);
        let tree_source = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_TREE_OBJECT);
        let direct_source = builder.ins().bor(scalar_source, tree_source);
        let dst_tag = load_tag(builder, regs, dst);
        let generic_object = builder.ins().icmp_imm_s(IntCC::Equal, dst_tag, SLOT_OBJECT);
        let int_list = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, dst_tag, SLOT_INT_LIST_OBJECT);
        let shared_int_list =
            builder
                .ins()
                .icmp_imm_s(IntCC::Equal, dst_tag, SLOT_SHARED_INT_LIST_OBJECT);
        let int_map = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, dst_tag, SLOT_INT_MAP_OBJECT);
        let shared_int_map =
            builder
                .ins()
                .icmp_imm_s(IntCC::Equal, dst_tag, SLOT_SHARED_INT_MAP_OBJECT);
        let owned = builder.ins().bor(generic_object, int_list);
        let owned = builder.ins().bor(owned, shared_int_list);
        let owned = builder.ins().bor(owned, int_map);
        let owned = builder.ins().bor(owned, shared_int_map);
        let destination_clear = builder.ins().icmp_imm_s(IntCC::Equal, owned, 0);
        let direct_source = builder.ins().band(direct_source, destination_clear);
        builder.ins().brif(direct_source, scalar, &[], cloned, &[]);

        builder.switch_to_block(scalar);
        let value = load_reg(builder, regs, src);
        store_tagged(builder, regs, dst, value, tag);
        builder.ins().jump(joined, &[]);

        builder.switch_to_block(cloned);
        emit_clone_object(builder, context, pc, dst, src);
        builder.ins().jump(joined, &[]);

        builder.switch_to_block(joined);
        return;
    }
    if let Some(kind) = kind {
        let value = load_reg(builder, regs, src);
        if take {
            clear_reg(builder, regs, src);
        }
        store_reg(builder, regs, dst, value, kind);
        return;
    }
    let tag = load_tag(builder, regs, src);
    let uninitialized = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_UNINIT);
    let opaque = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_OPAQUE);
    let unsupported = builder.ins().bor(uninitialized, opaque);
    let object = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_OBJECT);
    let borrowed = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_BORROWED);
    let int_object = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_LIST_OBJECT);
    let int_borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_LIST_BORROWED);
    let shared_int_object =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_LIST_OBJECT);
    let shared_int_borrowed =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_LIST_BORROWED);
    let int_map_object = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_MAP_OBJECT);
    let int_map_borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_MAP_BORROWED);
    let shared_int_map_object =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_MAP_OBJECT);
    let shared_int_map_borrowed =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_MAP_BORROWED);
    let tree_object = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_TREE_OBJECT);
    let tree_borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_TREE_BORROWED);
    let object = builder.ins().bor(object, int_object);
    let object = builder.ins().bor(object, shared_int_object);
    let object = builder.ins().bor(object, int_map_object);
    let object = builder.ins().bor(object, shared_int_map_object);
    let object = builder.ins().bor(object, tree_object);
    let borrowed = builder.ins().bor(borrowed, int_borrowed);
    let borrowed = builder.ins().bor(borrowed, shared_int_borrowed);
    let borrowed = builder.ins().bor(borrowed, int_map_borrowed);
    let borrowed = builder.ins().bor(borrowed, shared_int_map_borrowed);
    let borrowed = builder.ins().bor(borrowed, tree_borrowed);
    let unsupported = if take {
        builder.ins().bor(unsupported, borrowed)
    } else {
        let unsupported = builder.ins().bor(unsupported, object);
        builder.ins().bor(unsupported, borrowed)
    };
    fallback_if(builder, regs, unsupported, exit, pc);
    let value = load_reg(builder, regs, src);
    if take {
        clear_reg(builder, regs, src);
    }
    store_tagged(builder, regs, dst, value, tag);
}

fn block_at(blocks: &[Block], target: u32) -> Result<Block, String> {
    blocks
        .get(target as usize)
        .copied()
        .ok_or_else(|| format!("branch target {target} is outside its body"))
}

fn load_reg(builder: &mut FunctionBuilder<'_>, regs: &NativeRegisters, reg: Reg) -> Value {
    regs.value(builder, reg)
}

fn load_tag(builder: &mut FunctionBuilder<'_>, regs: &NativeRegisters, reg: Reg) -> Value {
    regs.tag(builder, reg)
}

fn load_float(builder: &mut FunctionBuilder<'_>, regs: &NativeRegisters, reg: Reg) -> Value {
    let bits = load_reg(builder, regs, reg);
    builder.ins().bitcast(types::F64, MemFlagsData::new(), bits)
}

fn store_float(builder: &mut FunctionBuilder<'_>, regs: &NativeRegisters, reg: Reg, value: Value) {
    let bits = builder
        .ins()
        .bitcast(types::I64, MemFlagsData::new(), value);
    store_reg(builder, regs, reg, bits, ScalarKind::Float);
}

fn store_reg(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    reg: Reg,
    value: Value,
    kind: ScalarKind,
) {
    let tag = builder.ins().iconst(types::I64, kind.tag());
    store_tagged(builder, regs, reg, value, tag);
}

fn store_tagged(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    reg: Reg,
    value: Value,
    tag: Value,
) {
    regs.set(builder, reg, value, tag);
}

fn clear_reg(builder: &mut FunctionBuilder<'_>, regs: &NativeRegisters, reg: Reg) {
    regs.clear(builder, reg);
}

fn store_exit(builder: &mut FunctionBuilder<'_>, exit: Value, offset: i32, value: Value) {
    builder
        .ins()
        .store(MemFlagsData::trusted(), value, exit, offset);
}

fn register_offset(reg: Reg) -> i32 {
    i32::try_from(reg as i64 * size_of::<i64>() as i64 * 2)
        .expect("a body register offset fits i32")
}

fn initialized_offset(reg: Reg) -> i32 {
    register_offset(reg) + size_of::<i64>() as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::types::{FnId, ModuleId};
    use crate::span::Span;
    use crate::vm::code::Body;

    #[test]
    fn int_map_data_keeps_every_key_across_non_monotonic_inserts() {
        let mut map = NativeIntMapData::default();
        for (key, value) in [
            (3, 30),
            (1, 10),
            (4, 40),
            (5, 50),
            (9, 90),
            (2, 20),
            (6, 60),
        ] {
            map.insert(key, value);
        }
        for (key, value) in [
            (3, 30),
            (1, 10),
            (4, 40),
            (5, 50),
            (9, 90),
            (2, 20),
            (6, 60),
        ] {
            assert_eq!(map.get(key), Some(value), "key {key}");
        }
        assert_eq!(map.get(0), None);
        assert_eq!(map.get(7), None);
    }

    #[test]
    fn int_map_data_updates_an_identity_positioned_key_in_place() {
        let mut map = NativeIntMapData::default();
        map.insert(0, 1);
        map.insert(5, 2);
        map.insert(0, 3);
        assert_eq!(map.get(0), Some(3));
        assert_eq!(map.get(5), Some(2));
        assert_eq!(map.entries.len(), 2);
    }

    fn program(code: Vec<Op>, registers: u32) -> Program {
        Program {
            bodies: vec![Body {
                name: "test".to_string(),
                module: ModuleId(0),
                span: Span::new(0, 0),
                site: None,
                params: 0,
                registers,
                scalar: vec![true; registers as usize],
                scalar_types: vec![Some(ScalarType::Int); registers as usize],
                resource_masks: vec![Vec::new()],
                resource_states: vec![0; code.len()],
                reuse_capacity: 0,
                cells: Vec::new(),
                spans: vec![Span::new(0, 0); code.len()],
                code,
            }],
            ..Program::default()
        }
    }

    #[test]
    fn compiles_an_integer_loop() {
        let program = program(
            vec![
                Op::Int(0, 0),
                Op::Int(1, 0),
                Op::Int(2, 10),
                Op::JumpIfIntGe(1, 2, 6),
                Op::AddInt(0, 0, 1),
                Op::IncrementInt(1, 3),
                Op::Return(0),
            ],
            3,
        );
        let native = NativeProgram::compile(&program).expect("compile native body");
        assert!(native.supports(BodyId(0)));
        assert_eq!(native.require_native_hot_paths(&program, BodyId(0)), Ok(()));
        assert_eq!(
            native.run_scalar(BodyId(0), &[]),
            Ok(NativeOutcome::Returned(NativeValue::Int(45)))
        );
    }

    #[test]
    fn yields_and_resumes_an_integer_loop_at_exact_backedge_budgets() {
        let program = program(
            vec![
                Op::Int(0, 0),
                Op::Int(1, 0),
                Op::Int(2, 10),
                Op::JumpIfIntGe(1, 2, 6),
                Op::AddInt(0, 0, 1),
                Op::IncrementInt(1, 3),
                Op::Return(0),
            ],
            3,
        );
        let native = NativeProgram::compile(&program).expect("compile native body");
        let mut state = native.start(BodyId(0), &[]).expect("start native body");
        let mut yields = 0;
        loop {
            let (chunk, fuel) = native.run_chunk(&mut state, 2).expect("run native chunk");
            match chunk {
                NativeChunk::Yielded => {
                    yields += 1;
                    assert_eq!(fuel, 0);
                    assert_eq!(state.pc(), 3);
                }
                NativeChunk::Returned(value) => {
                    assert_eq!(value, NativeValue::Int(45));
                    assert_eq!(fuel, 2);
                    break;
                }
                NativeChunk::Trapped(trap) => panic!("unexpected native trap: {trap:?}"),
                NativeChunk::VmFallback => panic!("a complete scalar loop cannot fall back"),
            }
        }
        assert_eq!(yields, 5);
    }

    #[test]
    fn integer_remainder_wrap_case_agrees_with_wizzy() {
        let program = program(
            vec![Op::Int(0, i64::MIN), Op::RemIntImm(1, 0, -1), Op::Return(1)],
            2,
        );
        let native = NativeProgram::compile(&program).expect("compile native body");
        assert_eq!(
            native.run_scalar(BodyId(0), &[]),
            Ok(NativeOutcome::Returned(NativeValue::Int(0)))
        );
    }

    #[test]
    fn power_of_two_immediate_remainders_preserve_signed_semantics() {
        for divisor in [1, -1, 2, -2, 4096, -4096, i64::MIN] {
            for value in [i64::MIN, -4097, -1, 0, 1, 4097, i64::MAX] {
                let program = program(
                    vec![
                        Op::Int(0, value),
                        Op::RemIntImm(1, 0, divisor),
                        Op::Return(1),
                    ],
                    2,
                );
                let native = NativeProgram::compile(&program).expect("compile native body");
                assert_eq!(
                    native.run_scalar(BodyId(0), &[]),
                    Ok(NativeOutcome::Returned(NativeValue::Int(
                        value.wrapping_rem(divisor)
                    )))
                );
            }
        }
    }

    #[test]
    fn rejects_an_invalid_resume_pc() {
        let program = program(vec![Op::Int(0, 1), Op::Return(0)], 1);
        let native = NativeProgram::compile(&program).expect("compile native body");
        let mut state = native.start(BodyId(0), &[]).expect("start native body");
        state.pc = 99;
        match native.run_chunk(&mut state, 1) {
            Err(error) => {
                assert_eq!(error, "body 0 resumed at invalid native instruction 99")
            }
            Ok(_) => panic!("an invalid native PC must not run"),
        }
    }

    #[test]
    fn reports_the_exact_overflow_site() {
        let program = program(
            vec![Op::Int(0, i64::MAX), Op::AddIntImm(0, 0, 1), Op::Return(0)],
            1,
        );
        let native = NativeProgram::compile(&program).expect("compile native body");
        assert_eq!(
            native.run_scalar(BodyId(0), &[]),
            Ok(NativeOutcome::Trapped(NativeTrap {
                body: BodyId(0),
                pc: 1,
                kind: NativeTrapKind::AddOverflow,
            }))
        );
    }

    #[test]
    fn rejects_a_body_with_heap_operations() {
        let mut program = program(vec![Op::Str(0, 0), Op::Return(0)], 1);
        program.strings.push("value".to_string());
        let native = NativeProgram::compile(&program).expect("build native program");
        assert!(!native.supports(BodyId(0)));
    }

    #[test]
    fn rejects_a_generic_operation_inside_a_hot_loop() {
        let mut program = program(
            vec![
                Op::Int(0, 0),
                Op::Int(1, 2),
                Op::JumpIfIntGe(0, 1, 6),
                Op::Str(2, 0),
                Op::Release(2),
                Op::IncrementInt(0, 2),
                Op::Unit(2),
                Op::Return(2),
            ],
            3,
        );
        program.strings.push("value".to_string());
        program.bodies[0].scalar[2] = false;
        program.bodies[0].scalar_types[2] = None;
        let native = NativeProgram::compile(&program).expect("build native program");
        assert_eq!(
            native.require_native_hot_paths(&program, BodyId(0)),
            Err("test has a loop with a generic VM operation".to_string())
        );
    }

    #[test]
    fn rejects_generic_recursive_execution() {
        let mut program = program(
            vec![
                Op::Str(0, 0),
                Op::Call(0, Callee::Fn(FnId(0)), 0, 0, 0),
                Op::Return(0),
            ],
            1,
        );
        program.strings.push("value".to_string());
        program.fns.push(BodyId(0));
        program.bodies[0].scalar[0] = false;
        program.bodies[0].scalar_types[0] = None;
        let native = NativeProgram::compile(&program).expect("build native program");
        assert_eq!(
            native.require_native_hot_paths(&program, BodyId(0)),
            Err("test has recursion without complete direct native lowering".to_string())
        );
    }
}
