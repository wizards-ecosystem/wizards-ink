use std::cell::RefCell;
use std::collections::HashMap;
use std::ptr::NonNull;
use std::rc::Rc;

use crate::compiled::abi::{CONTEXT_FLOOR, Context};
use crate::execution::{CallOwnership, ExecutionProfile};
use crate::interp::Panic;
use crate::interp::heap::{FrameContext, deactivate_frame};
use crate::interp::value::{
    BLOCK_ENUM, Block, Capture, Heap, MapKey, PlaceError, PlaceStep, Scalar, Value as GuestValue,
    ValueProjection,
};
use crate::native::SlotTag;
use wizir::code::{BodyId, Reg, Root};
use wizir::ids::EnumId;

use super::cleanup::NativeDelivery;
use super::hosted::BuiltinBuffers;
use super::objects::{NativeCallFrame, NativeObject, NativeOwned, NativeSlot, NativeStartedTask};
use super::tasks::{NativeTaskArena, ScalarClosurePlan};
use super::{
    NativeValue, OWNED_TAGS, SLOT_BLOCK_BORROWED, SLOT_BLOCK_OBJECT, SLOT_BORROWED,
    SLOT_INT_LIST_BORROWED, SLOT_INT_LIST_OBJECT, SLOT_INT_MAP_BORROWED, SLOT_INT_MAP_OBJECT,
    SLOT_KIND_MASK, SLOT_OBJECT, SLOT_OPAQUE, SLOT_PLACE_BORROWED, SLOT_SHARED_INT_LIST_BORROWED,
    SLOT_SHARED_INT_LIST_OBJECT, SLOT_SHARED_INT_MAP_BORROWED, SLOT_SHARED_INT_MAP_OBJECT,
    SLOT_UNINIT, ScalarType, block_loan_origin,
};

pub const VIEW_DATA: i32 = std::mem::offset_of!(NativeView, data) as i32;

pub const VIEW_LEN: i32 = std::mem::offset_of!(NativeView, len) as i32;

pub const VIEW_CAPACITY: i32 = std::mem::offset_of!(NativeView, capacity) as i32;

pub const VIEW_DIRTY: i32 = std::mem::offset_of!(NativeView, dirty) as i32;

pub const STATE_RETAINS: i32 = std::mem::offset_of!(NativeState, retains) as i32;

pub const STATE_RELEASES: i32 = std::mem::offset_of!(NativeState, releases) as i32;

pub const STATE_CALL_ALLOWANCE: i32 = std::mem::offset_of!(NativeState, call_allowance) as i32;

pub const STATE_STACK_FLOOR: i32 =
    std::mem::offset_of!(NativeState, context) as i32 + CONTEXT_FLOOR;

pub const STATE_MACHINE_BASE: i32 = std::mem::offset_of!(NativeState, machine_base) as i32;
pub const STATE_FRAME_DEPTH: i32 = std::mem::offset_of!(NativeState, frame_depth) as i32;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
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

/// Each object's view at an address that stays fixed while the state lives.
///
/// Compiled code and `object_handle` reach a view through the integer `address` hands out, so
/// every slot is one allocation owned through the raw pointer `Box::into_raw` returned, every
/// access here goes through that pointer, and no reference to a view outlives its expression.
#[derive(Default, Debug)]
pub(super) struct NativeViews(Vec<NonNull<NativeView>>);

impl NativeViews {
    pub(super) fn get(&self, handle: usize) -> Option<NativeView> {
        let slot = self.0.get(handle)?;
        // SAFETY: a slot is a live allocation this type owns; nothing holds a reference to it.
        Some(unsafe { slot.as_ptr().read() })
    }

    pub(super) fn set(&mut self, handle: usize, view: NativeView) {
        if let Some(slot) = self.0.get(handle) {
            // SAFETY: a slot is a live allocation this type owns; nothing holds a reference to it.
            unsafe { slot.as_ptr().write(view) };
        } else {
            assert_eq!(handle, self.0.len(), "views grow with objects");
            let slot = Box::into_raw(Box::new(view));
            self.0
                .push(NonNull::new(slot).expect("a box is never null"));
        }
    }

    pub(super) fn take(&mut self, handle: usize) -> Option<NativeView> {
        let view = self.get(handle)?;
        self.set(handle, NativeView::default());
        Some(view)
    }

    /// The address compiled code and `object_handle` read the view at.
    pub(super) fn address(&self, handle: usize) -> i64 {
        self.0[handle].as_ptr().expose_provenance() as i64
    }

    pub(super) fn clear(&mut self) {
        for slot in self.0.drain(..) {
            // SAFETY: each slot came from `Box::into_raw` and is freed only here, once.
            drop(unsafe { Box::from_raw(slot.as_ptr()) });
        }
    }
}

impl Drop for NativeViews {
    fn drop(&mut self) {
        self.clear();
    }
}

#[derive(Clone, Debug)]
struct PlaceLoan {
    frame: usize,
    root: Reg,
    path: Vec<ValueProjection>,
}

#[repr(C)]
#[derive(Debug)]
pub struct NativeState {
    pub(super) root_body: BodyId,
    pub(super) body: BodyId,
    pub(super) captures: Vec<Capture>,
    pub(super) closure_plans: Rc<HashMap<(u32, u32), Rc<ScalarClosurePlan>>>,
    pub(super) call_frames: Vec<NativeCallFrame>,
    pub(super) ownership: Option<CallOwnership>,
    pub(super) summary: Option<(i64, i64)>,
    pub(super) register_pool: Vec<Vec<i64>>,
    pub(super) task_arena: Option<Rc<RefCell<NativeTaskArena>>>,
    /// Count operations compiled code made inline since the state last reported them.
    pub(super) retains: u64,
    pub(super) releases: u64,
    pub(super) registers: Vec<i64>,
    pub(super) objects: Vec<Option<NativeObject>>,
    /// Stable addresses for list pointers held by generated code.
    pub(super) views: NativeViews,
    pub(super) free_objects: Vec<usize>,
    pub(super) pc: u32,
    pub(super) return_unwind: Option<u32>,
    /// Direct calls compiled code may still admit in this entry.
    pub(super) call_allowance: u32,
    pub(super) frame_depth: u32,
    /// Its floor is the lowest stack pointer at which compiled code makes a direct call.
    pub(super) context: Context,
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
    /// The running machine entry's `&mut dyn NativeHost`, which lives on that entry's stack and
    /// is installed only for it.
    pub(super) host: Option<NonNull<()>>,
    /// The panic a helper raised, which ends the chunk.
    pub(super) raised: Option<Box<Panic>>,
    pub(super) delivery: Option<NativeDelivery>,
    pub(super) reuse_frames: bool,
    pub(super) heap_frame: Option<FrameContext>,
    pub(super) builtin_buffers: BuiltinBuffers,
    place_loans: Vec<Option<Rc<PlaceLoan>>>,
    free_place_loans: Vec<usize>,
    collect_place_loans_at: usize,
}

impl NativeState {
    pub(super) fn new(
        body: BodyId,
        registers: u32,
        closure_plans: Rc<HashMap<(u32, u32), Rc<ScalarClosurePlan>>>,
    ) -> Self {
        Self {
            root_body: body,
            body,
            captures: Vec::new(),
            closure_plans,
            call_frames: Vec::new(),
            ownership: None,
            summary: None,
            register_pool: Vec::new(),
            task_arena: None,
            retains: 0,
            releases: 0,
            registers: vec![
                0_i64;
                (registers as usize)
                    .checked_mul(2)
                    .expect("native register storage fits the host")
            ],
            objects: Vec::new(),
            views: NativeViews::default(),
            free_objects: Vec::new(),
            pc: 0,
            return_unwind: None,
            call_allowance: 0,
            frame_depth: 0,
            context: Context::new(),
            machine_base: std::ptr::null_mut(),
            machine_end: std::ptr::null_mut(),
            machine_stride: 0,
            staged: Vec::new(),
            staged_active: None,
            inline_calls: 0,
            staging_failed: false,
            task_profile: ExecutionProfile::default(),
            started: Vec::new(),
            host: None,
            raised: None,
            delivery: None,
            reuse_frames: false,
            heap_frame: None,
            builtin_buffers: BuiltinBuffers::default(),
            place_loans: Vec::new(),
            free_place_loans: Vec::new(),
            collect_place_loans_at: 32,
        }
    }

    pub(super) fn activate_heap_frame(&mut self, capacity: usize) {
        if !self.reuse_frames {
            return;
        }
        if let Some(frame) = &self.heap_frame {
            frame.activate();
        } else if capacity > 0 {
            self.heap_frame = Some(FrameContext::new(capacity));
        } else {
            deactivate_frame();
        }
    }

    /// Hands the count operations compiled code made inline to the runtime counters.
    pub(super) fn flush_counts(&mut self) {
        if self.retains != 0 || self.releases != 0 {
            crate::interp::heap::record_inline_counts(self.retains, self.releases);
            self.retains = 0;
            self.releases = 0;
        }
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
        self.captures.clear();
        self.registers.fill(0);
        self.objects.clear();
        self.views.clear();
        self.free_objects.clear();
        self.ownership = None;
        self.summary = None;
        self.pc = 0;
        self.return_unwind = None;
        self.delivery = None;
    }

    /// Whether a finished state holds nothing its frame must take back.
    pub fn owns_nothing(&self) -> bool {
        self.call_frames.is_empty()
            && self.captures.is_empty()
            && self.objects.iter().all(Option::is_none)
            && !holds_block(&self.registers)
    }

    /// The innermost frame's body and program point.
    pub fn current(&self) -> (BodyId, u32) {
        (self.body, self.pc)
    }

    pub fn root_pc(&self) -> u32 {
        self.call_frames
            .first()
            .map_or(self.pc, |frame| frame.call_pc)
    }

    pub fn set_captures(&mut self, captures: Vec<Capture>) {
        self.captures = captures;
    }

    pub fn set_pc(&mut self, pc: usize) {
        debug_assert!(self.call_frames.is_empty());
        self.pc = pc as u32;
    }

    pub fn write(&mut self, reg: Reg, value: NativeValue) {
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

    pub fn read(&self, reg: Reg) -> Option<NativeValue> {
        let at = reg as usize * 2;
        ScalarType::from_tag(self.registers[at + 1]).map(|kind| kind.decode(self.registers[at]))
    }

    pub fn can_own(value: &GuestValue) -> bool {
        match value {
            GuestValue::List(values) => values.is_empty() || values.flat() == Some(Scalar::Int),
            GuestValue::Map(map) => map.integers().is_some(),
            GuestValue::Struct(_) | GuestValue::Enum(_) => true,
            GuestValue::Fixed(number) => number.kind().bits() > 64,
            _ => false,
        }
    }

    pub fn owned(&self, reg: Reg) -> bool {
        is_owned_tag(self.registers[reg as usize * 2 + 1])
    }

    pub fn borrowed(&self, reg: Reg) -> bool {
        is_borrowed_tag(self.registers[reg as usize * 2 + 1])
    }

    pub fn mark_opaque(&mut self, reg: Reg) {
        self.discard_object(reg);
        self.registers[reg as usize * 2 + 1] = SLOT_OPAQUE;
    }

    pub fn write_owned_aggregate(&mut self, reg: Reg, value: GuestValue) {
        self.write_object(reg, NativeObject::from_value(value));
    }

    pub fn write_borrowed(&mut self, reg: Reg, owner: Reg) -> bool {
        if !self.owned(owner) || self.cell(owner).is_some() {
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
            SLOT_BLOCK_OBJECT => SLOT_BLOCK_BORROWED,
            _ => SLOT_BORROWED,
        };
        true
    }

    pub(super) fn cell(&self, reg: Reg) -> Option<&Heap<RefCell<GuestValue>>> {
        match self.objects.get(self.object_handle(reg)?)?.as_ref()? {
            NativeObject::Cell(cell) => Some(cell),
            _ => None,
        }
    }

    pub(super) fn place_cell(&self, root: Root) -> Option<&Heap<RefCell<GuestValue>>> {
        match root {
            Root::Local(reg) => self.cell(reg),
            Root::Capture(index) => match self.captures.get(index as usize)? {
                Capture::Cell(cell) => Some(cell),
                Capture::Snapshot(_) => None,
            },
        }
    }

    pub(super) fn cell_writable(&self, reg: Reg) -> bool {
        self.registers[reg as usize * 2 + 1] == SLOT_UNINIT || self.cell(reg).is_some()
    }

    pub(super) fn write_cell(&mut self, reg: Reg, value: GuestValue) {
        debug_assert!(self.cell_writable(reg));
        if let Some(cell) = self.cell(reg) {
            *cell.borrow_mut() = value;
        } else {
            self.write_object(reg, NativeObject::Cell(Heap::new(RefCell::new(value))));
        }
    }

    pub fn box_parameters(&mut self, cells: &[Reg], count: u32) {
        for reg in cells.iter().copied().take_while(|reg| *reg < count) {
            if let Some(value) = self.take_value(reg) {
                self.write_cell(reg, value);
            }
        }
    }

    pub(super) fn take_owned(&mut self, reg: Reg) -> Option<GuestValue> {
        self.take_native_object(reg).map(NativeObject::into_value)
    }

    pub(super) fn take_native_object(&mut self, reg: Reg) -> Option<NativeObject> {
        if self.registers[reg as usize * 2 + 1] == SLOT_BLOCK_OBJECT {
            self.registers[reg as usize * 2 + 1] = SLOT_UNINIT;
            // SAFETY: an owned block register holds the count of a live block.
            let block = unsafe { Block::from_raw(self.registers[reg as usize * 2]) };
            return Some(NativeObject::Block(block));
        }
        let (mut object, view) = self.take_object(reg)?;
        object.sync(view);
        Some(object)
    }

    pub(super) fn object_handle(&self, reg: Reg) -> Option<usize> {
        let [value, tag] = self.registers.as_chunks::<2>().0[reg as usize];
        Self::slot_handle(value, tag)
    }

    fn slot_handle(value: i64, tag: i64) -> Option<usize> {
        if is_block_tag(tag)
            || tag == SLOT_PLACE_BORROWED
            || !is_owned_tag(tag) && !is_borrowed_tag(tag)
        {
            return None;
        }
        if matches!(
            tag,
            SLOT_INT_LIST_OBJECT
                | SLOT_INT_LIST_BORROWED
                | SLOT_SHARED_INT_LIST_OBJECT
                | SLOT_SHARED_INT_LIST_BORROWED
                | SLOT_INT_MAP_OBJECT
                | SLOT_SHARED_INT_MAP_OBJECT
                | SLOT_INT_MAP_BORROWED
                | SLOT_SHARED_INT_MAP_BORROWED
        ) {
            let view = std::ptr::with_exposed_provenance::<NativeView>(value as usize);
            // SAFETY: specialized tags are installed only beside an address `NativeViews`
            // handed out, whose allocation lives as long as this state.
            let view = unsafe { view.as_ref() }?;
            usize::try_from(view.handle).ok()
        } else {
            usize::try_from(value).ok()
        }
    }

    pub(super) fn write_guest(&mut self, reg: Reg, value: GuestValue) {
        self.write_object(reg, NativeObject::from_value(value));
    }

    pub fn write_object(&mut self, reg: Reg, object: NativeObject) {
        self.discard_object(reg);
        let (value, tag) = self.insert_native_object(object);
        let at = reg as usize * 2;
        self.registers[at] = value;
        self.registers[at + 1] = tag;
    }

    pub(super) fn insert_native_object(&mut self, object: NativeObject) -> (i64, i64) {
        let object = match object {
            NativeObject::Block(block) => return (block.into_raw(), SLOT_BLOCK_OBJECT),
            object => object,
        };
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
        self.views.set(handle, view);
        let value = if is_view_tag(tag) {
            self.views.address(handle)
        } else {
            handle as i64
        };
        (value, tag)
    }

    pub(super) fn discard_object(&mut self, reg: Reg) {
        if self.registers[reg as usize * 2 + 1] == SLOT_BLOCK_OBJECT {
            drop(self.take_native_object(reg));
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
        self.views.set(handle, view);
    }

    pub(super) fn sync_object(&mut self, handle: usize) -> bool {
        let Some(object) = self.objects.get_mut(handle).and_then(Option::as_mut) else {
            return false;
        };
        let Some(view) = self.views.get(handle) else {
            return false;
        };
        object.sync(view);
        self.refresh_view(handle);
        true
    }

    pub(super) fn insert_guest_map(&mut self, handle: usize, key: MapKey, value: GuestValue) {
        let object = &mut self.objects[handle];
        if let Some(NativeObject::Guest(GuestValue::Map(map))) = object {
            map.make_mut().insert(key, value);
            return;
        }
        let Some(NativeObject::IntMap(map)) = object.take() else {
            unreachable!("a checked native map");
        };
        let mut map = map.into_map();
        map.make_mut().insert(key, value);
        *object = Some(NativeObject::Guest(GuestValue::Map(map)));
        let address = self.views.address(handle);
        for [bits, tag] in self.registers.as_chunks_mut::<2>().0 {
            if *bits == address {
                *tag = match *tag {
                    SLOT_INT_MAP_OBJECT | SLOT_SHARED_INT_MAP_OBJECT => SLOT_OBJECT,
                    SLOT_INT_MAP_BORROWED | SLOT_SHARED_INT_MAP_BORROWED => SLOT_BORROWED,
                    _ => continue,
                };
                *bits = handle as i64;
            }
        }
        self.refresh_view(handle);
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

    pub(super) fn clone_object(&mut self, dst: Reg, src: Reg) -> bool {
        if self.borrows_place(src) {
            let Some(value) = self.copy_value(src) else {
                return false;
            };
            self.write_value(dst, value);
            return true;
        }
        if let Some(value) = self.read(src) {
            self.write(dst, value);
            return true;
        }
        if is_block_tag(self.registers[src as usize * 2 + 1]) {
            // SAFETY: a block register points at a live block.
            let block = unsafe { Block::retained(self.registers[src as usize * 2]) };
            self.write_object(dst, NativeObject::Block(block));
            return true;
        }
        let Some(handle) = self.object_handle(src) else {
            return false;
        };
        let Some(view) = self.views.get(handle) else {
            return false;
        };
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
        }
        true
    }

    /// The fields at `path` of the block in `src`, taken out of a block nothing else holds when
    /// `transfer`, as the VM selects them; `None` when `src` holds no block.
    pub(super) fn select_block_fields(
        &mut self,
        src: Reg,
        path: &[u32],
        transfer: bool,
    ) -> Option<NativeOwned> {
        let at = src as usize * 2;
        let raw = self.registers[at];
        if !is_block_tag(self.registers[at + 1]) {
            return None;
        }
        if !transfer || self.registers[at + 1] != SLOT_BLOCK_OBJECT {
            // SAFETY: a block register points at a live block; this view is never dropped, so
            // the block keeps the count its holder owns.
            let value =
                std::mem::ManuallyDrop::new(GuestValue::of_block(unsafe { Block::from_raw(raw) }));
            return value.copy_fields(path).map(NativeOwned::from_value);
        }
        // SAFETY: an owned block register holds the count of a live block, put back below.
        let mut value = GuestValue::of_block(unsafe { Block::from_raw(raw) });
        let selected = value.take_fields(path);
        let (GuestValue::Struct(block) | GuestValue::Enum(block) | GuestValue::Tuple(block)) =
            value
        else {
            unreachable!("a block stays a block")
        };
        self.registers[at] = block.into_raw();
        selected.map(NativeOwned::from_value)
    }

    pub(super) fn can_write_field_path(
        &mut self,
        root: Reg,
        fields: impl IntoIterator<Item = u32>,
    ) -> bool {
        self.owned(root)
            && self.with_value(root, |value| value.has_field_path(fields)) == Some(true)
    }

    pub(super) fn copy_field_path(
        &mut self,
        root: Reg,
        fields: impl IntoIterator<Item = u32>,
    ) -> GuestValue {
        self.with_value(root, |value| value.copy_fields(fields))
            .flatten()
            .expect("validated native field path")
    }

    pub(super) fn take_field_path(
        &mut self,
        root: Reg,
        fields: impl IntoIterator<Item = u32>,
    ) -> GuestValue {
        self.replace_field_path(root, fields, GuestValue::unit())
    }

    pub(super) fn replace_field_path(
        &mut self,
        root: Reg,
        fields: impl IntoIterator<Item = u32>,
        replacement: GuestValue,
    ) -> GuestValue {
        let mut target = self.take_owned(root).expect("validated native field root");
        let mut slot = &mut target;
        for field in fields {
            slot = slot.field_mut(field).expect("validated native field path");
        }
        let previous = std::mem::replace(slot, replacement);
        self.write_value(root, target);
        previous
    }

    /// The enum and variant of the block in `reg`; `None` when `reg` holds no enum block.
    pub(super) fn block_enum_tag(&self, reg: Reg) -> Option<(EnumId, u32)> {
        let at = reg as usize * 2;
        if !is_block_tag(self.registers[at + 1]) {
            return None;
        }
        // SAFETY: a block register points at a live block; this view is never dropped.
        let block = std::mem::ManuallyDrop::new(unsafe { Block::from_raw(self.registers[at]) });
        (block.kind() == BLOCK_ENUM).then(|| (EnumId(block.id()), block.variant()))
    }

    /// Whether `reg` holds a value a builtin can take: a scalar, or an object it owns or borrows.
    pub(super) fn holds_value(&self, reg: Reg) -> bool {
        self.read(reg).is_some() || self.owned(reg) || self.borrowed(reg)
    }

    pub(super) fn borrows_place(&self, reg: Reg) -> bool {
        self.registers[reg as usize * 2 + 1] == SLOT_PLACE_BORROWED
    }

    pub(super) fn export_place_loan(&self, reg: Reg) -> NativeSlot {
        let index = self.registers[reg as usize * 2] as usize;
        let loan = self.place_loans[index]
            .as_ref()
            .expect("a borrowed place names a retained loan");
        NativeSlot::BorrowedPlace {
            frame: loan.frame,
            reg: loan.root,
            path: loan.path.clone(),
        }
    }

    pub(super) fn lend_place(
        &mut self,
        dst: Reg,
        src: Reg,
        steps: Vec<PlaceStep>,
    ) -> Result<(), PlaceError> {
        let [value, tag] = self.registers.as_chunks::<2>().0[src as usize];
        let origin = if tag == SLOT_PLACE_BORROWED {
            let origin = self.place_loan(value).ok_or(PlaceError::Invalid)?;
            if origin.frame == self.call_frames.len() && origin.root == dst {
                return Err(PlaceError::Invalid);
            }
            if steps.is_empty() {
                self.write_slot(dst, [value, tag]);
                return Ok(());
            }
            Some(origin)
        } else {
            None
        };
        let mut path = origin
            .as_ref()
            .map_or_else(Vec::new, |loan| loan.path.clone());
        let [root_value, root_tag] = match &origin {
            Some(loan) => self.place_owner(loan).ok_or(PlaceError::Invalid)?,
            None => [value, tag],
        };
        let scalar = self
            .with_slot_value(root_value, root_tag, |root| {
                for step in steps {
                    root.extend_projection(&mut path, step)?;
                }
                if matches!(path.last(), Some(ValueProjection::Slice(..))) {
                    return Ok(None);
                }
                root.select_value(&path)
                    .map(|value| NativeValue::of_guest(&value))
                    .ok_or(PlaceError::Invalid)
            })
            .ok_or(PlaceError::Invalid)??;
        if let Some(scalar) = scalar {
            self.write(dst, scalar);
            return Ok(());
        }

        let (frame, root) = match origin {
            Some(loan) => (loan.frame, loan.root),
            None if is_owned_tag(tag) => (self.call_frames.len(), src),
            None => self
                .raw_borrow_owner(value, tag)
                .ok_or(PlaceError::Invalid)?,
        };
        if frame == self.call_frames.len() && root == dst {
            return Err(PlaceError::Invalid);
        }

        if self.free_place_loans.is_empty() && self.place_loans.len() >= self.collect_place_loans_at
        {
            self.collect_place_loans();
        }
        let index = self
            .free_place_loans
            .pop()
            .unwrap_or(self.place_loans.len());
        if index == self.place_loans.len() {
            self.place_loans.push(None);
        }
        self.place_loans[index] = Some(Rc::new(PlaceLoan { frame, root, path }));
        self.write_slot(dst, [index as i64, SLOT_PLACE_BORROWED]);
        Ok(())
    }

    fn place_loan(&self, value: i64) -> Option<Rc<PlaceLoan>> {
        self.place_loans.get(value as usize)?.clone()
    }

    fn place_owner(&self, loan: &PlaceLoan) -> Option<[i64; 2]> {
        let slot = self.frame_slot(loan.frame, loan.root)?;
        is_owned_tag(slot[1]).then_some(slot)
    }

    fn frame_slot(&self, frame: usize, reg: Reg) -> Option<[i64; 2]> {
        let window = if frame == self.call_frames.len() {
            &self.registers
        } else {
            &self.call_frames.get(frame)?.registers
        };
        window.as_chunks::<2>().0.get(reg as usize).copied()
    }

    fn raw_borrow_owner(&self, value: i64, tag: i64) -> Option<(usize, Reg)> {
        if let Some((frame, reg)) = block_loan_origin(tag) {
            return (self.frame_slot(frame, reg)? == [value, SLOT_BLOCK_OBJECT])
                .then_some((frame, reg));
        }
        let tag = super::continuation::owner_tag(tag)?;
        let mut owners = self
            .call_frames
            .iter()
            .map(|frame| frame.registers.as_slice())
            .chain(std::iter::once(self.registers.as_slice()))
            .enumerate()
            .flat_map(|(frame, window)| {
                window
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .enumerate()
                    .filter_map(move |(reg, &slot)| {
                        (slot == [value, tag]).then_some((frame, reg as Reg))
                    })
            });
        let owner = owners.next()?;
        owners.next().is_none().then_some(owner)
    }

    fn collect_place_loans(&mut self) {
        let mut live = vec![false; self.place_loans.len()];
        for window in self
            .call_frames
            .iter()
            .map(|frame| frame.registers.as_slice())
            .chain(std::iter::once(self.registers.as_slice()))
        {
            for &[value, tag] in window.as_chunks::<2>().0 {
                if tag == SLOT_PLACE_BORROWED {
                    live[value as usize] = true;
                }
            }
        }
        let mut count = 0usize;
        for (index, used) in live.into_iter().enumerate() {
            if used {
                count += 1;
            } else {
                self.place_loans[index] = None;
                self.free_place_loans.push(index);
            }
        }
        self.collect_place_loans_at = count.saturating_mul(2).saturating_add(32);
    }

    /// `read` applied to the value in `reg` as the VM holds it, which stays in `reg`.
    pub(super) fn with_value<R>(
        &mut self,
        reg: Reg,
        read: impl FnOnce(&GuestValue) -> R,
    ) -> Option<R> {
        let [value, tag] = self.registers.as_chunks::<2>().0[reg as usize];
        if tag != SLOT_PLACE_BORROWED {
            return self.with_slot_value(value, tag, read);
        }
        let loan = self.place_loan(value)?;
        let [value, tag] = self.place_owner(&loan)?;
        self.with_slot_value(value, tag, |root| {
            root.select_value(&loan.path).map(|field| read(&field))
        })?
    }

    fn with_slot_value<R>(
        &mut self,
        value: i64,
        tag: i64,
        read: impl FnOnce(&GuestValue) -> R,
    ) -> Option<R> {
        if let Some(kind) = ScalarType::from_tag(tag) {
            return Some(read(&kind.decode(value).into_guest()));
        }
        if is_block_tag(tag) {
            // SAFETY: a block register points at a live block; this view gives back no count.
            let value = std::mem::ManuallyDrop::new(GuestValue::of_block(unsafe {
                Block::from_raw(value)
            }));
            return Some(read(&value));
        }
        let handle = Self::slot_handle(value, tag)?;
        if !self.sync_object(handle) {
            return None;
        }
        let result = match self.objects[handle].as_ref()? {
            NativeObject::Guest(value) => read(value),
            NativeObject::Cell(cell) => read(&cell.borrow()),
            object => read(&object.clone().into_value()),
        };
        self.retag_int_list(handle);
        self.retag_int_map(handle);
        Some(result)
    }

    /// The value in `reg` moved out as the VM takes an argument: a borrowed register gives a copy.
    pub fn take_value(&mut self, reg: Reg) -> Option<GuestValue> {
        if let Some(value) = self.read(reg) {
            self.clear_scalar(reg);
            return Some(value.into_guest());
        }
        if self.owned(reg) {
            return self.take_owned(reg);
        }
        let value = self.with_value(reg, GuestValue::clone)?;
        self.registers[reg as usize * 2 + 1] = SLOT_UNINIT;
        Some(value)
    }

    /// A host operation inspects its arguments before it can proceed and take them.
    pub fn copy_value(&mut self, reg: Reg) -> Option<GuestValue> {
        self.with_value(reg, GuestValue::clone)
    }

    /// `value` into `reg`, a scalar as a scalar and anything else as an object.
    pub fn write_value(&mut self, reg: Reg, value: GuestValue) {
        match NativeOwned::from_value(value) {
            NativeOwned::Scalar(value) => self.write(reg, value),
            NativeOwned::Object(object) => self.write_object(reg, object),
        }
    }

    fn take_object(&mut self, reg: Reg) -> Option<(NativeObject, NativeView)> {
        if !self.owned(reg) {
            return None;
        }
        let at = reg as usize * 2;
        let handle = self.object_handle(reg)?;
        let object = self.objects.get_mut(handle)?.take()?;
        let view = self.views.take(handle)?;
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
        let view = self.views.address(handle);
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
}

impl Drop for NativeState {
    fn drop(&mut self) {
        release_blocks(&mut self.registers);
        for frame in self.call_frames.iter_mut().chain(&mut self.staged) {
            release_blocks(&mut frame.registers);
        }
        if let Some((_, registers)) = &mut self.staged_active {
            release_blocks(registers);
        }
        if let Some((value, SLOT_BLOCK_OBJECT)) = self.summary.take() {
            // SAFETY: an owned block result holds the count of a live block.
            drop(unsafe { Block::from_raw(value) });
        }
    }
}

fn holds_block(registers: &[i64]) -> bool {
    registers
        .as_chunks::<2>()
        .0
        .iter()
        .any(|slot| slot[1] == SLOT_BLOCK_OBJECT)
}

/// The counts that owned block registers still hold, given back.
fn release_blocks(registers: &mut [i64]) {
    for slot in registers.as_chunks_mut::<2>().0 {
        if slot[1] == SLOT_BLOCK_OBJECT {
            slot[1] = SLOT_UNINIT;
            // SAFETY: an owned block register holds the count of a live block.
            drop(unsafe { Block::from_raw(slot[0]) });
        }
    }
}

pub(super) fn is_owned_tag(tag: i64) -> bool {
    OWNED_TAGS.contains(&tag)
}

pub(super) fn is_borrowed_tag(tag: i64) -> bool {
    super::BORROWED_TAGS.contains(&(tag & SLOT_KIND_MASK))
}

pub(super) fn is_block_tag(tag: i64) -> bool {
    matches!(
        tag & SLOT_KIND_MASK,
        SLOT_BLOCK_OBJECT | SLOT_BLOCK_BORROWED
    )
}

pub(super) fn is_view_tag(tag: i64) -> bool {
    matches!(
        tag,
        SLOT_INT_LIST_OBJECT
            | SLOT_SHARED_INT_LIST_OBJECT
            | SLOT_INT_MAP_OBJECT
            | SLOT_SHARED_INT_MAP_OBJECT
    )
}

#[cfg(test)]
mod tests;
