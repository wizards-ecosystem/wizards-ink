use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use cranelift::codegen::ir::MemFlagsData;

use crate::execution::{CallOwnership, ExecutionProfile};
use crate::interp::value::Value as GuestValue;
use crate::vm::code::{BodyId, Reg};

use super::aggregates::{
    PackedAggregate, PackedKind, TreeAggregate, TreeArena, TreeField, TreeFieldPool, TreeSchema,
    TreeStorage, TreeView,
};
use super::objects::{NativeCallFrame, NativeObject, NativeStartedTask};
use super::tasks::{NativeTaskArena, ScalarClosurePlan};
use super::{
    Experiment, NativeValue, OWNED_TAGS, SLOT_BORROWED, SLOT_INT_LIST_BORROWED,
    SLOT_INT_LIST_OBJECT, SLOT_INT_MAP_BORROWED, SLOT_INT_MAP_OBJECT, SLOT_OPAQUE,
    SLOT_PACKED_BORROWED, SLOT_PACKED_OBJECT, SLOT_SHARED_INT_LIST_BORROWED,
    SLOT_SHARED_INT_LIST_OBJECT, SLOT_SHARED_INT_MAP_BORROWED, SLOT_SHARED_INT_MAP_OBJECT,
    SLOT_SHARED_PACKED_BORROWED, SLOT_SHARED_PACKED_OBJECT, SLOT_TREE_BORROWED, SLOT_TREE_OBJECT,
    SLOT_UNINIT, ScalarType, count_transition,
};

pub(super) const VIEW_DATA: i32 = std::mem::offset_of!(NativeView, data) as i32;

pub(super) const VIEW_LEN: i32 = std::mem::offset_of!(NativeView, len) as i32;

pub(super) const VIEW_CAPACITY: i32 = std::mem::offset_of!(NativeView, capacity) as i32;

pub(super) const VIEW_DIRTY: i32 = std::mem::offset_of!(NativeView, dirty) as i32;

pub(super) const VIEW_ROOT: i32 = std::mem::offset_of!(NativeView, root) as i32;

pub(super) const STATE_TREE_VIEW: i32 = std::mem::offset_of!(NativeState, tree_view) as i32;

pub(super) const STATE_CALL_ALLOWANCE: i32 =
    std::mem::offset_of!(NativeState, call_allowance) as i32;

pub(super) const STATE_STACK_FLOOR: i32 = std::mem::offset_of!(NativeState, stack_floor) as i32;

pub(super) const STATE_MACHINE_BASE: i32 = std::mem::offset_of!(NativeState, machine_base) as i32;

pub(super) const STATE_FRAME_DEPTH: i32 = std::mem::offset_of!(NativeState, frame_depth) as i32;

pub(super) const STATE_REGION_MARKS: i32 = std::mem::offset_of!(NativeState, region_marks) as i32;

/// Loop headers per root body whose E-7 marks survive a suspension.
pub(super) const REGION_MARK_SLOTS: usize = 64;

pub(super) const TREE_FIELDS: i32 = std::mem::offset_of!(TreeView, fields) as i32;

pub(super) const TREE_FIELD_LEN: i32 = std::mem::offset_of!(TreeView, field_len) as i32;

pub(super) const TREE_FIELD_CAPACITY: i32 = std::mem::offset_of!(TreeView, field_capacity) as i32;

pub(super) const TREE_SCHEMAS: i32 = std::mem::offset_of!(TreeView, schemas) as i32;

pub(super) const TREE_ENABLED: i32 = std::mem::offset_of!(TreeView, enabled) as i32;

pub(super) const TREE_SCHEMA_TAG: i32 = std::mem::offset_of!(TreeSchema, tag) as i32;

pub(super) const TREE_SCHEMA_ID: i32 = std::mem::offset_of!(TreeSchema, id) as i32;

pub(super) const TREE_SCHEMA_VARIANT: i32 = std::mem::offset_of!(TreeSchema, variant) as i32;

pub(super) const TREE_SCHEMA_NESTED: i32 = std::mem::offset_of!(TreeSchema, nested) as i32;

pub(super) const TREE_SCHEMA_SCALAR_FIELDS: i32 =
    std::mem::offset_of!(TreeSchema, scalar_fields) as i32;

pub(super) const IMMUTABLE_MEMORY: MemFlagsData = MemFlagsData::trusted().with_readonly();

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct NativeView {
    pub(super) data: *mut i64,
    pub(super) len: u64,
    pub(super) capacity: u64,
    pub(super) dirty: u64,
    pub(super) handle: u64,
    pub(super) root: u64,
}

impl Default for NativeView {
    fn default() -> Self {
        Self {
            data: std::ptr::null_mut(),
            len: 0,
            capacity: 0,
            dirty: 0,
            handle: 0,
            root: 0,
        }
    }
}

#[repr(C)]
pub(crate) struct NativeState {
    pub(super) root_body: BodyId,
    pub(super) body: BodyId,
    pub(super) closure_plans: Rc<HashMap<(u32, u32), Rc<ScalarClosurePlan>>>,
    pub(super) call_frames: Vec<NativeCallFrame>,
    pub(super) ownership: Option<CallOwnership>,
    pub(super) summary: Option<(i64, i64)>,
    pub(super) register_pool: Vec<Vec<i64>>,
    pub(super) task_arena: Option<Rc<RefCell<NativeTaskArena>>>,
    pub(super) tree_arena: TreeArena,
    pub(super) tree_view: TreeView,
    pub(super) registers: Vec<i64>,
    pub(super) objects: Vec<Option<NativeObject>>,
    /// Stable addresses for list pointers held by generated code.
    #[expect(clippy::vec_box)]
    pub(super) views: Vec<Box<NativeView>>,
    pub(super) free_objects: Vec<usize>,
    pub(super) materialize_elided_allocations: bool,
    /// Structs and enums take the guest layout: no tree or packed representation.
    pub(super) guest_aggregates: bool,
    /// Counting with arena regions: a tree counts one allocation, freed when its region resets.
    pub(super) counted_regions: bool,
    pub(super) experiment: Experiment,
    pub(super) pc: u32,
    /// Direct calls compiled code may still admit in this entry.
    pub(super) call_allowance: u32,
    /// The lowest stack pointer at which compiled code makes a direct call.
    pub(super) stack_floor: usize,
    /// The register windows of direct calls in this entry, `machine_stride` slots each.
    pub(super) machine_base: *mut i64,
    pub(super) machine_end: *mut i64,
    pub(super) machine_stride: usize,
    /// A direct call chain leaving compiled code, innermost caller first.
    pub(super) staged: Vec<NativeCallFrame>,
    pub(super) staged_active: Option<(BodyId, Vec<i64>)>,
    /// Staged frames whose admissions compiled code counted inline.
    pub(super) inline_calls: u32,
    pub(super) staging_failed: bool,
    /// The profile each task this entry starts receives.
    pub(super) task_profile: ExecutionProfile,
    pub(super) started: Vec<NativeStartedTask>,
    /// Frames below the one compiled code runs in this entry; zero in the state's root frame.
    pub(super) frame_depth: u64,
    /// The root frame's loop marks (E-7), `u64::MAX` where unknown.
    pub(super) region_marks: [u64; REGION_MARK_SLOTS],
}

impl NativeState {
    pub(super) fn new(
        body: BodyId,
        registers: u32,
        closure_plans: Rc<HashMap<(u32, u32), Rc<ScalarClosurePlan>>>,
        tree_schemas: Rc<[TreeSchema]>,
        tree_schema_tags: Rc<[Vec<u8>]>,
        tree_field_pool: &Rc<RefCell<TreeFieldPool>>,
        experiment: Experiment,
    ) -> Self {
        let schemas = tree_schemas.as_ptr();
        let schema_len = tree_schemas.len() as u64;
        let mut state = Self {
            root_body: body,
            body,
            closure_plans,
            call_frames: Vec::new(),
            ownership: None,
            summary: None,
            register_pool: Vec::new(),
            task_arena: None,
            tree_arena: TreeArena {
                schemas: tree_schemas,
                schema_tags: tree_schema_tags,
                storage: Rc::new(RefCell::new(TreeStorage::new(tree_field_pool))),
            },
            tree_view: TreeView {
                fields: std::ptr::null_mut(),
                field_len: 0,
                field_capacity: 0,
                schemas,
                schema_len,
                enabled: 0,
            },
            registers: vec![
                0_i64;
                (registers as usize)
                    .checked_mul(2)
                    .expect("native register storage fits the host")
            ],
            objects: Vec::new(),
            views: Vec::new(),
            free_objects: Vec::new(),
            materialize_elided_allocations: false,
            guest_aggregates: false,
            counted_regions: false,
            experiment,
            pc: 0,
            call_allowance: 0,
            stack_floor: usize::MAX,
            machine_base: std::ptr::null_mut(),
            machine_end: std::ptr::null_mut(),
            machine_stride: 0,
            staged: Vec::new(),
            staged_active: None,
            inline_calls: 0,
            staging_failed: false,
            task_profile: ExecutionProfile::default(),
            started: Vec::new(),
            frame_depth: 0,
            region_marks: [u64::MAX; REGION_MARK_SLOTS],
        };
        state.refresh_tree_view();
        state.set_instruments();
        state
    }

    fn set_instruments(&mut self) {
        let tracking = crate::interp::heap::tracking();
        let regions = self.experiment == Experiment::ArenaRegions;
        self.materialize_elided_allocations = tracking;
        self.guest_aggregates = self.experiment == Experiment::GuestLayout;
        self.counted_regions = tracking && regions;
        self.tree_view.enabled = u64::from(!tracking && !self.guest_aggregates);
    }

    /// Whether a struct or enum construction leaves the guest layout for a tree.
    pub(super) fn materializes_trees(&self) -> bool {
        self.guest_aggregates || (self.materialize_elided_allocations && !self.counted_regions)
    }

    pub(super) fn task_arena(&mut self) -> Rc<RefCell<NativeTaskArena>> {
        Rc::clone(
            self.task_arena
                .get_or_insert_with(|| Rc::new(RefCell::new(NativeTaskArena::default()))),
        )
    }

    pub(super) fn restart(&mut self) {
        debug_assert!(self.owns_nothing() && self.started.is_empty());
        self.body = self.root_body;
        self.registers.fill(0);
        self.objects.clear();
        self.views.clear();
        self.free_objects.clear();
        self.ownership = None;
        self.summary = None;
        self.set_instruments();
        self.region_marks = [u64::MAX; REGION_MARK_SLOTS];
        self.pc = 0;
    }

    /// Whether a finished state holds nothing its frame must take back.
    pub(crate) fn owns_nothing(&self) -> bool {
        self.call_frames.is_empty() && self.objects.iter().all(Option::is_none)
    }

    /// The innermost frame's body and program point.
    pub(crate) fn current(&self) -> (BodyId, u32) {
        (self.body, self.pc)
    }

    pub(crate) fn root_pc(&self) -> u32 {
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

    pub(super) fn scalar_slot(&self, reg: Reg) -> Option<[i64; 2]> {
        let at = reg as usize * 2;
        ScalarType::from_tag(self.registers[at + 1])?;
        Some([self.registers[at], self.registers[at + 1]])
    }

    pub(super) fn write_slot(&mut self, reg: Reg, slot: [i64; 2]) {
        self.discard_object(reg);
        let at = reg as usize * 2;
        self.registers[at..at + 2].copy_from_slice(&slot);
    }

    pub(crate) fn read(&self, reg: Reg) -> Option<NativeValue> {
        let at = reg as usize * 2;
        ScalarType::from_tag(self.registers[at + 1]).map(|kind| kind.decode(self.registers[at]))
    }

    pub(crate) fn can_own(value: &GuestValue) -> bool {
        fn unary_aggregate(mut value: &GuestValue) -> bool {
            while let Some((_, fields)) = PackedKind::of_guest(value) {
                match fields.len() {
                    0 => return true,
                    1 => value = &fields[0],
                    _ => return false,
                }
            }
            false
        }

        (match value {
            GuestValue::List(values) => values
                .as_slice()
                .iter()
                .all(|value| matches!(value, GuestValue::Int(_))),
            GuestValue::Struct { fields, .. } => fields
                .iter()
                .all(|field| NativeValue::of_guest(field).is_some()),
            _ => false,
        }) || unary_aggregate(value)
    }

    pub(crate) fn owned(&self, reg: Reg) -> bool {
        is_owned_tag(self.registers[reg as usize * 2 + 1])
    }

    pub(crate) fn borrowed(&self, reg: Reg) -> bool {
        is_borrowed_tag(self.registers[reg as usize * 2 + 1])
    }

    pub(crate) fn mark_opaque(&mut self, reg: Reg) {
        self.discard_object(reg);
        self.registers[reg as usize * 2 + 1] = SLOT_OPAQUE;
    }

    pub(crate) fn write_owned_packed(&mut self, reg: Reg, value: GuestValue) {
        let object = if self.materialize_elided_allocations || self.guest_aggregates {
            NativeObject::from_value(value)
        } else {
            match PackedAggregate::from_value(value) {
                Ok(value) => NativeObject::Packed(value),
                Err(value) => NativeObject::from_value(value),
            }
        };
        self.write_object(reg, object);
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

    pub(super) fn take_owned(&mut self, reg: Reg) -> Option<GuestValue> {
        self.take_native_object(reg).map(NativeObject::into_value)
    }

    pub(super) fn take_native_object(&mut self, reg: Reg) -> Option<NativeObject> {
        if self.registers[reg as usize * 2 + 1] == SLOT_TREE_OBJECT {
            let handle = self.registers[reg as usize * 2];
            self.registers[reg as usize * 2 + 1] = SLOT_UNINIT;
            self.sync_tree_storage();
            return Some(NativeObject::Tree(self.tree_aggregate(handle)));
        }
        let (mut object, view) = self.take_object(reg)?;
        object.sync(view);
        Some(object)
    }

    pub(super) fn object_handle(&self, reg: Reg) -> Option<usize> {
        if !self.owned(reg) && !self.borrowed(reg) {
            return None;
        }
        let at = reg as usize * 2;
        if is_tree_tag(self.registers[at + 1]) {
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
                | SLOT_PACKED_BORROWED
                | SLOT_SHARED_PACKED_BORROWED
        ) {
            let view = self.registers[at] as usize as *const NativeView;
            // SAFETY: specialized tags are installed only beside pointers to
            // boxed entries in `self.views`, whose addresses remain stable for
            // the lifetime of this state.
            let view = unsafe { view.as_ref() }?;
            usize::try_from(view.handle).ok()
        } else {
            usize::try_from(self.registers[at]).ok()
        }
    }

    pub(super) fn write_guest(&mut self, reg: Reg, value: GuestValue) {
        self.write_object(reg, NativeObject::from_value(value));
    }

    pub(crate) fn write_object(&mut self, reg: Reg, object: NativeObject) {
        self.discard_object(reg);
        let (value, tag) = self.insert_native_object(object);
        let at = reg as usize * 2;
        self.registers[at] = value;
        self.registers[at + 1] = tag;
    }

    pub(super) fn insert_native_object(&mut self, object: NativeObject) -> (i64, i64) {
        if let NativeObject::Tree(value) = &object
            && value.shares_arena(&self.tree_arena)
        {
            return (value.handle, SLOT_TREE_OBJECT);
        }
        let tag = object.slot_tag();
        let handle = if let Some(handle) = self.free_objects.pop() {
            self.objects[handle] = Some(object);
            handle
        } else {
            let handle = self.objects.len();
            self.objects.push(Some(object));
            handle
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
        let value = if is_view_tag(tag) {
            std::ptr::from_mut::<NativeView>(self.views[handle].as_mut()) as usize as i64
        } else {
            handle as i64
        };
        (value, tag)
    }

    pub(super) fn discard_object(&mut self, reg: Reg) {
        if self.registers[reg as usize * 2 + 1] == SLOT_TREE_OBJECT {
            self.registers[reg as usize * 2 + 1] = SLOT_UNINIT;
            return;
        }
        if self.owned(reg) {
            drop(self.take_object(reg));
        }
    }

    pub(super) fn clear_scalar(&mut self, reg: Reg) {
        debug_assert!(self.read(reg).is_some());
        self.registers[reg as usize * 2 + 1] = SLOT_UNINIT;
    }

    pub(super) fn clear_register(&mut self, reg: Reg) {
        self.discard_object(reg);
        self.registers[reg as usize * 2 + 1] = SLOT_UNINIT;
    }

    pub(super) fn register_count(&self) -> usize {
        self.registers.len() / 2
    }

    pub(super) fn move_owned(&mut self, dst: Reg, src: Reg) -> bool {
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

    pub(super) fn refresh_view(&mut self, handle: usize) {
        let mut view = self.objects[handle]
            .as_mut()
            .map(NativeObject::view)
            .unwrap_or_default();
        view.handle = handle as u64;
        *self.views[handle] = view;
    }

    pub(super) fn sync_object(&mut self, handle: usize) -> bool {
        let Some(object) = self.objects.get_mut(handle).and_then(Option::as_mut) else {
            return false;
        };
        object.sync(*self.views[handle]);
        self.refresh_view(handle);
        true
    }

    pub(super) fn retag_int_list(&mut self, handle: usize) {
        let Some(object) = self.objects[handle].as_ref() else {
            return;
        };
        let Some(list) = object.int_list() else {
            return;
        };
        self.retag_specialized(
            handle,
            list.is_unique(),
            [SLOT_INT_LIST_OBJECT, SLOT_SHARED_INT_LIST_OBJECT],
            [SLOT_INT_LIST_BORROWED, SLOT_SHARED_INT_LIST_BORROWED],
        );
    }

    pub(super) fn retag_int_map(&mut self, handle: usize) {
        let Some(object) = self.objects[handle].as_ref() else {
            return;
        };
        let Some(map) = object.int_map() else {
            return;
        };
        self.retag_specialized(
            handle,
            map.is_unique(),
            [SLOT_INT_MAP_OBJECT, SLOT_SHARED_INT_MAP_OBJECT],
            [SLOT_INT_MAP_BORROWED, SLOT_SHARED_INT_MAP_BORROWED],
        );
    }

    pub(super) fn retag_packed(&mut self, handle: usize) {
        let Some(NativeObject::Packed(value)) = self.objects[handle].as_ref() else {
            return;
        };
        self.retag_specialized(
            handle,
            value.is_unique(),
            [SLOT_PACKED_OBJECT, SLOT_SHARED_PACKED_OBJECT],
            [SLOT_PACKED_BORROWED, SLOT_SHARED_PACKED_BORROWED],
        );
    }

    pub(super) fn clone_object(&mut self, dst: Reg, src: Reg) -> bool {
        if let Some(value) = self.read(src) {
            self.write(dst, value);
            return true;
        }
        if is_tree_tag(self.registers[src as usize * 2 + 1]) {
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
        self.write_object(dst, cloned);
        if self.objects.get(handle).is_some_and(Option::is_some) {
            self.refresh_view(handle);
            self.retag_int_list(handle);
            self.retag_int_map(handle);
            self.retag_packed(handle);
        }
        true
    }

    pub(super) fn construct_tree(
        &mut self,
        dst: Reg,
        start: Reg,
        count: u32,
        kind: PackedKind,
    ) -> bool {
        self.sync_tree_storage();
        let Some(end) = start.checked_add(count) else {
            return false;
        };
        let tags: Vec<u8> = (start..end)
            .map(|reg| {
                self.read(reg)
                    .map_or(SLOT_TREE_OBJECT, |value| value.kind().tag()) as u8
            })
            .collect();
        let Some(schema) = TreeAggregate::simple_schema(
            &self.tree_arena.schemas,
            &self.tree_arena.schema_tags,
            kind,
            &tags,
        ) else {
            return false;
        };
        let mut fields_to_append = count as usize;
        for reg in start..end {
            let Some(imported) = self.tree_field_import_cost(reg) else {
                return false;
            };
            let Some(total) = fields_to_append.checked_add(imported) else {
                return false;
            };
            fields_to_append = total;
        }
        if !self
            .tree_arena
            .storage
            .borrow()
            .can_append(fields_to_append)
        {
            return false;
        }
        let fields = (start..end)
            .map(|reg| {
                self.take_tree_field(reg)
                    .expect("validated aggregate field")
            })
            .collect::<Vec<_>>();
        let value = TreeAggregate::append(self.tree_arena.clone(), schema, fields)
            .expect("prevalidated native tree capacity");
        self.refresh_tree_view();
        self.discard_object(dst);
        let at = dst as usize * 2;
        self.registers[at] = value.handle;
        self.registers[at + 1] = SLOT_TREE_OBJECT;
        true
    }

    /// A lexical region's end: the arena returns to `mark`, freeing what was counted above it.
    pub(super) fn reset_region(&mut self, mark: u64) {
        self.sync_tree_storage();
        let mut storage = self.tree_arena.storage.borrow_mut();
        let Ok(mark) = usize::try_from(mark) else {
            return;
        };
        if mark < storage.fields.len() {
            storage.fields.truncate(mark);
        }
        let freed = storage.free_counted(mark);
        drop(storage);
        self.refresh_tree_view();
        count_transition(|count| count.region_frees += freed);
    }

    pub(super) fn tree_aggregate(&self, handle: i64) -> TreeAggregate {
        TreeAggregate {
            arena: self.tree_arena.clone(),
            handle,
        }
    }

    pub(super) fn refresh_tree_view(&mut self) {
        let tree = self.tree_arena.storage.borrow();
        self.tree_view.fields = tree.fields.as_ptr().cast_mut();
        self.tree_view.field_len = tree.fields.len() as u64;
        self.tree_view.field_capacity = tree.fields.capacity() as u64;
    }

    pub(crate) fn reclaim_tree_arena(&mut self) {
        self.sync_tree_storage();
        let fields = self.tree_view.field_len;
        if fields == 0 || Rc::strong_count(&self.tree_arena.storage) != 1 {
            return;
        }
        let holds_tree =
            |registers: &[i64]| registers.chunks_exact(2).any(|slot| is_tree_tag(slot[1]));
        if holds_tree(&self.registers)
            || self
                .call_frames
                .iter()
                .chain(&self.staged)
                .any(|frame| holds_tree(&frame.registers))
            || self
                .staged_active
                .as_ref()
                .is_some_and(|(_, registers)| holds_tree(registers))
            || self.summary.is_some_and(|(_, tag)| is_tree_tag(tag))
        {
            return;
        }
        {
            let mut storage = self.tree_arena.storage.borrow_mut();
            storage.fields.clear();
            storage.free_all_counted();
        }
        self.refresh_tree_view();
        count_transition(|count| {
            count.tree_arena_resets += 1;
            count.tree_reclaimed_fields += fields;
        });
    }

    pub(super) fn sync_tree_storage(&mut self) {
        let mut tree = self.tree_arena.storage.borrow_mut();
        if tree.fields.len() as u64 == self.tree_view.field_len {
            return;
        }
        assert_eq!(
            tree.fields.as_ptr(),
            self.tree_view.fields,
            "the native tree append window keeps its allocation"
        );
        let len =
            usize::try_from(self.tree_view.field_len).expect("native tree length fits the host");
        if len < tree.fields.len() {
            assert_eq!(
                self.experiment,
                Experiment::ArenaRegions,
                "native tree length stays within its initialized append window"
            );
            tree.fields.truncate(len);
            return;
        }
        assert!(
            self.tree_view.field_len <= self.tree_view.field_capacity,
            "native tree length stays within its initialized append window"
        );
        // SAFETY: JIT-only. The two asserts above establish that the view
        // still describes this allocation and that `field_len` lies inside the
        // window `refresh_tree_view` published; the JIT writes each field slot
        // before advancing `field_len`, so every slot below it is initialized.
        unsafe {
            tree.fields.set_len(len);
        }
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

    fn retag_specialized(
        &mut self,
        handle: usize,
        unique: bool,
        owned: [i64; 2],
        borrowed: [i64; 2],
    ) {
        let owned_tag = owned[usize::from(!unique)];
        let borrowed_tag = borrowed[usize::from(!unique)];
        let view = std::ptr::from_mut::<NativeView>(self.views[handle].as_mut()) as usize as i64;
        let retag = |registers: &mut [i64]| {
            for slot in registers.as_chunks_mut::<2>().0 {
                if slot[0] != view {
                    continue;
                }
                slot[1] = if owned.contains(&slot[1]) {
                    owned_tag
                } else if borrowed.contains(&slot[1]) {
                    borrowed_tag
                } else {
                    slot[1]
                };
            }
        };
        retag(&mut self.registers);
        for frame in &mut self.call_frames {
            retag(&mut frame.registers);
        }
    }

    fn tree_field_import_cost(&mut self, reg: Reg) -> Option<usize> {
        if self.read(reg).is_some() {
            return Some(0);
        }
        if self.registers[reg as usize * 2 + 1] == SLOT_TREE_OBJECT {
            return Some(0);
        }
        if !self.owned(reg) {
            return None;
        }
        let handle = self.object_handle(reg)?;
        if !self.sync_object(handle) {
            return None;
        }
        match self.objects.get(handle)?.as_ref()? {
            NativeObject::Packed(value) => TreeAggregate::import_packed_field_count(
                &self.tree_arena.schemas,
                &self.tree_arena.schema_tags,
                value,
            ),
            NativeObject::Tree(value) if value.shares_arena(&self.tree_arena) => Some(0),
            NativeObject::Tree(value) => value
                .import_tree_field_count(&self.tree_arena.schemas, &self.tree_arena.schema_tags),
            NativeObject::Guest(value) => TreeAggregate::import_value_field_count(
                &self.tree_arena.schemas,
                &self.tree_arena.schema_tags,
                value,
            ),
            NativeObject::IntList(_)
            | NativeObject::IntMap(_)
            | NativeObject::OptionalInt { .. }
            | NativeObject::ScalarClosure(_)
            | NativeObject::ScalarTask(_)
            | NativeObject::TaskList(_) => None,
        }
    }

    fn take_tree_field(&mut self, reg: Reg) -> Option<TreeField> {
        if let Some(value) = self.read(reg) {
            self.clear_scalar(reg);
            return Some(TreeField::scalar(value));
        }
        if is_tree_tag(self.registers[reg as usize * 2 + 1]) {
            let handle = self.registers[reg as usize * 2];
            self.registers[reg as usize * 2 + 1] = SLOT_UNINIT;
            return Some(TreeField::aggregate(handle));
        }
        let aggregate = match self.take_native_object(reg)? {
            NativeObject::Packed(value) => TreeAggregate::import_packed(&self.tree_arena, &value)?,
            NativeObject::Tree(value) => {
                TreeAggregate::import_tree(self.tree_arena.clone(), value)?
            }
            NativeObject::Guest(value) => {
                TreeAggregate::import_value(self.tree_arena.clone(), value)?
            }
            _ => return None,
        };
        Some(TreeField::aggregate(aggregate.handle))
    }
}

pub(super) fn is_owned_tag(tag: i64) -> bool {
    OWNED_TAGS.contains(&tag)
}

pub(super) fn is_borrowed_tag(tag: i64) -> bool {
    matches!(
        tag,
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

pub(super) fn is_tree_tag(tag: i64) -> bool {
    matches!(tag, SLOT_TREE_OBJECT | SLOT_TREE_BORROWED)
}

pub(super) fn is_view_tag(tag: i64) -> bool {
    matches!(
        tag,
        SLOT_INT_LIST_OBJECT
            | SLOT_SHARED_INT_LIST_OBJECT
            | SLOT_INT_MAP_OBJECT
            | SLOT_SHARED_INT_MAP_OBJECT
            | SLOT_PACKED_OBJECT
            | SLOT_SHARED_PACKED_OBJECT
    )
}
