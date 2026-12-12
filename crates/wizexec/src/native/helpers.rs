#![expect(
    clippy::missing_safety_doc,
    reason = "the helper ABI: compiled code is the only caller, passing what each helper's SAFETY comments rely on"
)]

use crate::interp::value::{
    Block, Heap, MapKey, NativeIntList, TaskResult, Value as GuestValue, WzList, WzMap,
    iter_advance, iter_element, iter_len,
};
use crate::native::SlotTag;
use wizir::ids::EnumId;

use super::aggregates::NativeIntMap;
use super::objects::{NativeObject, NativeOwned};
use super::state::{NativeState, is_block_tag};
use super::tasks::{NativeScalarClosure, NativeTaskList, NativeTaskStatus};
use super::{
    HELPER_FALLBACK, HELPER_SUCCESS, NativeValue, SLOT_BLOCK_BORROWED, SLOT_BLOCK_OBJECT,
    SLOT_KIND_MASK, SLOT_OPAQUE, SLOT_UNINIT, ScalarType, block_loan_origin,
};

/// A block built from `count` registers at `start` of a register window, into `dst` ([ADR-0216]).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_block_construct(
    state: *mut NativeState,
    registers: *mut i64,
    register_count: u32,
    dst: u32,
    start: u32,
    count: u32,
    kind: u32,
    id: u32,
    variant: u32,
) -> i32 {
    // SAFETY: callers pass either null or an aligned, live NativeState to which
    // this helper has exclusive access for the duration of the call.
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    let (Some(end), Ok(kind)) = (start.checked_add(count), u8::try_from(kind)) else {
        return HELPER_FALLBACK;
    };
    if dst >= register_count || end > register_count {
        return HELPER_FALLBACK;
    }
    let Some(register_len) = usize::try_from(register_count)
        .ok()
        .and_then(|count| count.checked_mul(2))
    else {
        return HELPER_FALLBACK;
    };
    let shape = (kind, id, variant);
    if registers == state.registers.as_mut_ptr() && register_len == state.registers.len() {
        return construct_in_registers(state, dst, start..end, shape);
    }
    if !state.is_direct_window(registers, register_len) {
        return HELPER_FALLBACK;
    }
    // SAFETY: a direct-call window lies in this entry's window buffer, which is not
    // `state.registers` and which nothing else reads or writes until this helper returns.
    let window = unsafe { std::slice::from_raw_parts_mut(registers, register_len) };
    construct_in_window(window, dst, start..end, shape)
}

/// A construction in the state's own registers, which are reached only through the state.
fn construct_in_registers(
    state: &mut NativeState,
    dst: u32,
    fields: std::ops::Range<u32>,
    (kind, id, variant): (u8, u32, u32),
) -> i32 {
    let movable = fields.clone().all(|reg| {
        let tag = state.registers[reg as usize * 2 + 1];
        ScalarType::from_tag(tag).is_some() || is_block_tag(tag) || state.owned(reg)
    });
    if !movable {
        return HELPER_FALLBACK;
    }
    let fields = fields.map(|reg| {
        let at = reg as usize * 2;
        let (value, tag) = (state.registers[at], state.registers[at + 1]);
        // SAFETY: the tag was just read beside this value in the state's registers.
        match unsafe { direct_field(value, tag) } {
            Some(field) => {
                state.registers[at + 1] = SLOT_UNINIT;
                field
            }
            None => state
                .take_owned(reg)
                .expect("validated native aggregate field is owned"),
        }
    });
    let block = Block::new(kind, id, variant, fields);
    state.write_object(dst, NativeObject::Block(block));
    HELPER_SUCCESS
}

/// A construction in a direct call's window, which holds only scalars and blocks.
fn construct_in_window(
    window: &mut [i64],
    dst: u32,
    fields: std::ops::Range<u32>,
    (kind, id, variant): (u8, u32, u32),
) -> i32 {
    let movable = fields.clone().all(|reg| {
        let tag = window[reg as usize * 2 + 1];
        ScalarType::from_tag(tag).is_some() || is_block_tag(tag)
    });
    if !movable {
        return HELPER_FALLBACK;
    }
    let fields = fields.map(|reg| {
        let at = reg as usize * 2;
        let (value, tag) = (window[at], window[at + 1]);
        window[at + 1] = SLOT_UNINIT;
        // SAFETY: the tag was just read beside this value in the window.
        unsafe { direct_field(value, tag) }.expect("validated direct construction field")
    });
    let block = Block::new(kind, id, variant, fields);
    let at = dst as usize * 2;
    if window[at + 1] == SLOT_BLOCK_OBJECT {
        // SAFETY: an owned block register holds the count of a live block, which the
        // overwrite gives back as the VM drops a slot's old value.
        drop(unsafe { Block::from_raw(window[at]) });
    }
    window[at] = block.into_raw();
    window[at + 1] = SLOT_BLOCK_OBJECT;
    HELPER_SUCCESS
}

/// The field a scalar or block register hands to a construction; `None` for any other register.
///
/// # Safety
///
/// `value` and `tag` are one register's two words, so a block tag sits beside a live block.
unsafe fn direct_field(value: i64, tag: i64) -> Option<GuestValue> {
    if let Some(scalar) = ScalarType::from_tag(tag) {
        return Some(scalar.decode(value).into_guest());
    }
    match tag & SLOT_KIND_MASK {
        // SAFETY: an owned block register holds the count of a live block, moved into the field.
        SLOT_BLOCK_OBJECT => Some(GuestValue::of_block(unsafe { Block::from_raw(value) })),
        // SAFETY: a borrowed block register points at a block its owner register keeps alive.
        SLOT_BLOCK_BORROWED => Some(GuestValue::of_block(unsafe { Block::retained(value) })),
        _ => None,
    }
}

/// The last release of a block compiled code held, which drains it like any other value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_block_release(raw: i64) {
    // SAFETY: compiled code calls this only with the pointer of a live block whose
    // count it held as the last one.
    drop(unsafe { Block::from_raw(raw) });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_construct_project_struct(
    state: *mut NativeState,
    project: u32,
    construct: u32,
    local: u32,
    start: u32,
    count: u32,
    field: u32,
) -> i32 {
    // SAFETY: callers pass either null or an aligned, live NativeState to which
    // this helper has exclusive access for the duration of the call.
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    let Some(end) = start.checked_add(count) else {
        return HELPER_FALLBACK;
    };
    if [project, construct, local]
        .into_iter()
        .any(|reg| reg as usize >= state.register_count())
        || end as usize > state.register_count()
        || field >= count
        || (start..end).any(|reg| state.scalar_slot(reg).is_none())
    {
        return HELPER_FALLBACK;
    }

    let projected = state
        .scalar_slot(start + field)
        .expect("validated native struct fields are scalar");
    for reg in start..end {
        state.clear_scalar(reg);
    }
    state.clear_register(construct);
    state.clear_register(local);
    crate::interp::heap::record_elided_construction();
    state.write_slot(project, projected);
    HELPER_SUCCESS
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_check_fields(
    state: *mut NativeState,
    root: u32,
    fields: *const u32,
    count: u32,
) -> i32 {
    // SAFETY: compiled callers pass exclusive access to a live state.
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if root as usize >= state.register_count() || count == 0 || fields.is_null() {
        return HELPER_FALLBACK;
    }
    // SAFETY: compiled callers keep the encoded path alive and aligned.
    let path = unsafe { std::slice::from_raw_parts(fields, count as usize) };
    match state.with_value(root, |value| value.has_field_path(path.iter().copied())) {
        Some(true) => HELPER_SUCCESS,
        _ => HELPER_FALLBACK,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_write_fields(
    state: *mut NativeState,
    root: u32,
    src: u32,
    fields: *const u32,
    count: u32,
    transfer: u32,
) -> i32 {
    // SAFETY: compiled callers pass exclusive access to a live state.
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if root as usize >= state.register_count()
        || src as usize >= state.register_count()
        || !state.owned(root)
        || (root == src && transfer != 0)
        || count == 0
        || fields.is_null()
    {
        return HELPER_FALLBACK;
    }
    // SAFETY: compiled callers keep the encoded path alive and aligned.
    let path = unsafe { std::slice::from_raw_parts(fields, count as usize) };
    if state.with_value(root, |value| value.has_field_path(path.iter().copied())) != Some(true) {
        return HELPER_FALLBACK;
    }
    let value = if transfer == 0 {
        state.with_value(src, GuestValue::clone)
    } else {
        state.take_value(src)
    };
    let Some(value) = value else {
        return HELPER_FALLBACK;
    };
    drop(state.replace_field_path(root, path.iter().copied(), value));
    HELPER_SUCCESS
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_field(
    state: *mut NativeState,
    dst: u32,
    src: u32,
    fields: *const u32,
    count: u32,
    transfer: u32,
) -> i32 {
    // SAFETY: callers pass either null or an aligned, live NativeState to which
    // this helper has exclusive access for the duration of the call.
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if dst as usize >= state.register_count()
        || src as usize >= state.register_count()
        || dst == src
    {
        return HELPER_FALLBACK;
    }
    if count == 0 || fields.is_null() {
        return HELPER_FALLBACK;
    }
    // SAFETY: the caller owns an aligned path of count indices through the call.
    let path = unsafe { std::slice::from_raw_parts(fields, count as usize) };
    if state.borrows_place(src) {
        if transfer != 0 {
            return HELPER_FALLBACK;
        }
        let Some(value) = state
            .with_value(src, |value| value.copy_fields(path))
            .flatten()
        else {
            return HELPER_FALLBACK;
        };
        state.write_value(dst, value);
        return HELPER_SUCCESS;
    }
    let source_handle = state.object_handle(src);
    if state.borrowed(src) && state.owned(dst) {
        let same_object = source_handle.is_some() && source_handle == state.object_handle(dst);
        let source_tag = state.registers[src as usize * 2 + 1];
        let same_block = if let Some((frame, reg)) = block_loan_origin(source_tag) {
            frame == state.call_frames.len() && reg == dst
        } else {
            source_tag == SLOT_BLOCK_BORROWED
                && state.registers[dst as usize * 2 + 1] == SLOT_BLOCK_OBJECT
                && state.registers[src as usize * 2] == state.registers[dst as usize * 2]
        };
        if same_object || same_block {
            return HELPER_FALLBACK;
        }
    }
    let selected = if is_block_tag(state.registers[src as usize * 2 + 1]) {
        state.select_block_fields(src, path, transfer != 0)
    } else {
        let Some(handle) = source_handle else {
            return HELPER_FALLBACK;
        };
        if !state.sync_object(handle) {
            return HELPER_FALLBACK;
        }
        state.objects[handle]
            .as_mut()
            .and_then(|object| object.select_fields(path, transfer != 0))
    };
    match selected {
        Some(NativeOwned::Scalar(value)) => state.write(dst, value),
        Some(NativeOwned::Object(value)) => state.write_object(dst, value),
        None => return HELPER_FALLBACK,
    }
    if let Some(handle) = source_handle {
        state.refresh_view(handle);
    }
    HELPER_SUCCESS
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_list_push(
    state: *mut NativeState,
    dst: u32,
    list: u32,
    value: u32,
    writeback: u32,
) -> i32 {
    // SAFETY: callers pass either null or an aligned, live NativeState to which
    // this helper has exclusive access for the duration of the call.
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
    if !state.owned(list) || !state.holds_value(value) || list == value {
        return HELPER_FALLBACK;
    }
    if let Some(NativeValue::Int(value_to_push)) = state.read(value)
        && let Some(view) = state.views.get(handle)
        && let Some(object) = state.objects[handle].as_mut()
        && object.push_int(view, value_to_push)
    {
        state.refresh_view(handle);
        state.retag_int_list(handle);
        state.clear_scalar(value);
        assert!(state.move_owned(writeback, list));
        state.write(dst, NativeValue::Unit);
        return HELPER_SUCCESS;
    }
    push_list_element(state, dst, list, value, writeback, handle)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_equality(
    state: *mut NativeState,
    dst: u32,
    left: u32,
    right: u32,
    negated: u32,
) -> i32 {
    // SAFETY: the helper ABI requires exclusive access to a live state.
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if [dst, left, right]
        .into_iter()
        .any(|reg| reg as usize >= state.register_count())
    {
        return HELPER_FALLBACK;
    }
    let Some(rhs) = state.with_value(right, GuestValue::clone) else {
        return HELPER_FALLBACK;
    };
    let equal = state.with_value(left, |lhs| crate::interp::value::values_equal(lhs, &rhs));
    drop(rhs);
    let Some(equal) = equal else {
        return HELPER_FALLBACK;
    };
    state.write(dst, NativeValue::Bool(equal ^ (negated != 0)));
    HELPER_SUCCESS
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_clone_object(
    state: *mut NativeState,
    dst: u32,
    src: u32,
) -> i32 {
    // SAFETY: callers pass either null or an aligned, live NativeState to which
    // this helper has exclusive access for the duration of the call.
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

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_read_index(
    state: *mut NativeState,
    dst: u32,
    src: u32,
    index: u32,
    retire: u32,
    pc: u32,
) -> i32 {
    // SAFETY: callers pass either null or an aligned, live NativeState to which
    // this helper has exclusive access for the duration of the call.
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if retire > 1 || (retire == 1 && (dst == src || index == src)) {
        return HELPER_FALLBACK;
    }
    if let Some(value) = list_item(state, dst, src, index) {
        state.write_value(dst, value);
    } else {
        // The fast read cannot distinguish a negative or oversized index from
        // a representation miss. Let the ordinary place operation report the
        // guest panic at the read, before the fused release can take effect.
        // SAFETY: the same machine entry lends its live state for this call.
        let status = unsafe { super::hosted::wizzy_native_indexed_place(state, pc) };
        if status != HELPER_SUCCESS {
            return status;
        }
    }
    if retire == 1 {
        state.clear_register(src);
    }
    HELPER_SUCCESS
}

fn list_item(state: &mut NativeState, dst: u32, src: u32, index: u32) -> Option<GuestValue> {
    let (handle, index) = synced_indexed_source(state, dst, src, index)?;
    match state.objects[handle].as_ref()? {
        NativeObject::Guest(GuestValue::List(list)) => {
            list.get(index).map(std::borrow::Cow::into_owned)
        }
        NativeObject::Guest(GuestValue::Bytes(bytes)) => {
            bytes.as_slice().get(index).copied().map(GuestValue::byte)
        }
        NativeObject::IntList(list) => list.values().get(index).copied().map(GuestValue::Int),
        _ => None,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_list_construct(
    state: *mut NativeState,
    dst: u32,
    start: u32,
    count: u32,
) -> i32 {
    // SAFETY: callers pass either null or an aligned, live NativeState to which
    // this helper has exclusive access for the duration of the call.
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if dst as usize >= state.register_count() {
        return HELPER_FALLBACK;
    }
    if count == 0 {
        state.write_object(dst, NativeObject::IntList(NativeIntList::new()));
        return HELPER_SUCCESS;
    }
    let Some(end) = start.checked_add(count) else {
        return HELPER_FALLBACK;
    };
    let window = start..end;
    if end as usize > state.register_count() || !window.clone().all(|reg| state.holds_value(reg)) {
        return HELPER_FALLBACK;
    }
    let items = WzList::from_values(window.map(|reg| {
        state
            .take_value(reg)
            .expect("validated native list element")
    }));
    state.write_guest(dst, GuestValue::List(items));
    HELPER_SUCCESS
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_map_new(state: *mut NativeState, dst: u32) -> i32 {
    // SAFETY: callers pass either null or an aligned, live NativeState to which
    // this helper has exclusive access for the duration of the call.
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if dst as usize >= state.register_count() {
        return HELPER_FALLBACK;
    }
    state.write_object(dst, NativeObject::IntMap(NativeIntMap::new()));
    HELPER_SUCCESS
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_map_construct(
    state: *mut NativeState,
    dst: u32,
    start: u32,
    pairs: u32,
) -> i32 {
    // SAFETY: the helper ABI requires exclusive access to a live state.
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    let Some(end) = pairs
        .checked_mul(2)
        .and_then(|count| start.checked_add(count))
    else {
        return HELPER_FALLBACK;
    };
    if dst as usize >= state.register_count() || end as usize > state.register_count() {
        return HELPER_FALLBACK;
    }
    let Some(keys) = (start..end)
        .step_by(2)
        .map(|reg| {
            state
                .with_value(reg, MapKey::of)
                .flatten()
                .filter(|_| state.holds_value(reg + 1))
        })
        .collect::<Option<Vec<_>>>()
    else {
        return HELPER_FALLBACK;
    };
    let mut map = WzMap::default();
    for (reg, key) in (start..end).step_by(2).zip(keys) {
        state.clear_register(reg);
        let value = state
            .take_value(reg + 1)
            .expect("a checked map literal operand");
        map.insert(key, value);
    }
    state.write_guest(dst, GuestValue::Map(Heap::new(map)));
    HELPER_SUCCESS
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_map_write(
    state: *mut NativeState,
    root: u32,
    key: u32,
    value: u32,
    capacity: u32,
) -> i32 {
    // SAFETY: callers pass either null or an aligned, live NativeState to which
    // this helper has exclusive access for the duration of the call.
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if [root, key, value]
        .into_iter()
        .any(|reg| reg as usize >= state.register_count())
    {
        return HELPER_FALLBACK;
    }
    let Some(handle) = state.object_handle(root) else {
        return HELPER_FALLBACK;
    };
    if root == value || !state.owned(root) || !state.sync_object(handle) {
        return HELPER_FALLBACK;
    }
    if let (Some(NativeValue::Int(key)), Some(NativeValue::Int(payload))) =
        (state.read(key), state.read(value))
        && let Some(map) = state.objects[handle]
            .as_mut()
            .and_then(NativeObject::int_map_mut)
    {
        map.insert(key, payload, capacity as usize);
        state.refresh_view(handle);
        state.retag_int_map(handle);
        state.clear_scalar(value);
        return HELPER_SUCCESS;
    }
    if !matches!(
        state.objects[handle],
        Some(NativeObject::IntMap(_) | NativeObject::Guest(GuestValue::Map(_)))
    ) {
        return HELPER_FALLBACK;
    }
    let Some(key) = state.with_value(key, MapKey::of).flatten() else {
        return HELPER_FALLBACK;
    };
    let Some(payload) = state.take_value(value) else {
        return HELPER_FALLBACK;
    };
    state.insert_guest_map(handle, key, payload);
    HELPER_SUCCESS
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_map_read(
    state: *mut NativeState,
    dst: u32,
    src: u32,
    key: u32,
    option: u32,
) -> i32 {
    // SAFETY: callers pass either null or an aligned, live NativeState to which
    // this helper has exclusive access for the duration of the call.
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if [dst, src, key]
        .into_iter()
        .any(|reg| reg as usize >= state.register_count())
    {
        return HELPER_FALLBACK;
    }
    let value = if state.borrows_place(src) {
        let Some(key) = state.with_value(key, MapKey::of).flatten() else {
            return HELPER_FALLBACK;
        };
        let Some(value) = state
            .with_value(src, |value| match value {
                GuestValue::Map(map) => Some(map.get(&key).cloned()),
                _ => None,
            })
            .flatten()
        else {
            return HELPER_FALLBACK;
        };
        value
    } else {
        let Some(handle) = state.object_handle(src) else {
            return HELPER_FALLBACK;
        };
        if !state.sync_object(handle) {
            return HELPER_FALLBACK;
        }
        if let (Some(NativeObject::IntMap(map)), Some(NativeValue::Int(key))) =
            (state.objects[handle].as_ref(), state.read(key))
        {
            map.get(key).map(GuestValue::Int)
        } else {
            let Some(key) = state.with_value(key, MapKey::of).flatten() else {
                return HELPER_FALLBACK;
            };
            match state.objects[handle].as_ref() {
                Some(NativeObject::Guest(GuestValue::Map(map))) => map.get(&key).cloned(),
                Some(NativeObject::IntMap(_)) => None,
                _ => return HELPER_FALLBACK,
            }
        }
    };
    let variant = u32::from(value.is_none());
    state.write_guest(dst, GuestValue::new_enum(EnumId(option), variant, value));
    HELPER_SUCCESS
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_is_variant(
    state: *mut NativeState,
    dst: u32,
    src: u32,
    id: u32,
    variant: u32,
) -> i32 {
    // SAFETY: callers pass either null or an aligned, live NativeState to which
    // this helper has exclusive access for the duration of the call.
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if dst as usize >= state.register_count() || src as usize >= state.register_count() {
        return HELPER_FALLBACK;
    }
    let matches = if is_block_tag(state.registers[src as usize * 2 + 1]) {
        state
            .block_enum_tag(src)
            .map(|(actual, actual_variant)| actual.0 == id && actual_variant == variant)
    } else {
        let tag = if state.borrows_place(src) {
            state.with_value(src, GuestValue::variant_of).flatten()
        } else {
            state
                .object_handle(src)
                .and_then(|handle| state.objects[handle].as_ref()?.enum_tag())
        };
        tag.map(|(actual, actual_variant)| actual.0 == id && actual_variant == variant)
    };
    let Some(matches) = matches else {
        return HELPER_FALLBACK;
    };
    state.write(dst, NativeValue::Bool(matches));
    HELPER_SUCCESS
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_release(state: *mut NativeState, reg: u32) -> i32 {
    // SAFETY: callers pass either null or an aligned, live NativeState to which
    // this helper has exclusive access for the duration of the call.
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

#[unsafe(no_mangle)]
pub extern "C" fn wizzy_native_retirements_pending() -> i32 {
    i32::from(crate::interp::heap::retirements_pending())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_shadow_release(
    state: *mut NativeState,
    reg: u32,
    shadow: u32,
) -> i32 {
    // SAFETY: compiled code passes its active state and the verified binding's two registers.
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if crate::interp::value::channels_live() {
        let value = state.with_value(reg, |value| value.reaches_channel().then(|| value.clone()));
        if let Some(Some(value)) = value {
            state.write_value(shadow, value);
        }
    }
    if state.cell(reg).is_none() {
        state.clear_register(reg);
    }
    HELPER_SUCCESS
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_closure(
    state: *mut NativeState,
    dst: u32,
    body: u32,
    captures: u32,
) -> i32 {
    // SAFETY: callers pass either null or an aligned, live NativeState to which
    // this helper has exclusive access for the duration of the call.
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if dst as usize >= state.register_count() {
        return HELPER_FALLBACK;
    }
    let Some(plan) = state.closure_plans.get(&(body, captures)).cloned() else {
        return HELPER_FALLBACK;
    };
    let Some(values) = plan
        .captures
        .iter()
        .map(|capture| state.read(capture.reg))
        .collect::<Option<Vec<_>>>()
    else {
        return HELPER_FALLBACK;
    };
    for capture in &plan.captures {
        if capture.moved {
            state.clear_scalar(capture.reg);
        }
    }
    state.write_object(
        dst,
        NativeObject::ScalarClosure(NativeScalarClosure::new(plan, &values)),
    );
    HELPER_SUCCESS
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_iter_len(state: *mut NativeState, dst: u32, src: u32) -> i32 {
    // SAFETY: callers pass either null or an aligned, live NativeState to which
    // this helper has exclusive access for the duration of the call.
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if dst as usize >= state.register_count() || src as usize >= state.register_count() {
        return HELPER_FALLBACK;
    }
    let len = if state.borrows_place(src) {
        state
            .with_value(src, |value| iterable_guest(value).then(|| iter_len(value)))
            .flatten()
    } else {
        let Some(handle) = state.object_handle(src) else {
            return HELPER_FALLBACK;
        };
        if !state.sync_object(handle) {
            return HELPER_FALLBACK;
        }
        match state.objects[handle].as_ref() {
            Some(NativeObject::Guest(value)) if iterable_guest(value) => Some(iter_len(value)),
            Some(NativeObject::IntMap(map)) => Some(map.entries().len()),
            Some(NativeObject::IntList(list)) => Some(list.values().len()),
            Some(NativeObject::TaskList(list)) => Some(list.len()),
            _ => None,
        }
    };
    let Some(len) = len.and_then(|len| i64::try_from(len).ok()) else {
        return HELPER_FALLBACK;
    };
    state.write(dst, NativeValue::Int(len));
    HELPER_SUCCESS
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_iter_advance(
    state: *mut NativeState,
    dst: u32,
    src: u32,
) -> i32 {
    // SAFETY: the helper ABI requires exclusive access to a live state.
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    let next = if let Some(index) = native_index(state, dst, src, dst)
        && state.borrows_place(src)
    {
        let Some(next) = state
            .with_value(src, |value| {
                iterable_guest(value).then(|| iter_advance(value, index))
            })
            .flatten()
        else {
            return HELPER_FALLBACK;
        };
        next
    } else {
        let Some((handle, index)) = synced_indexed_source(state, dst, src, dst) else {
            return HELPER_FALLBACK;
        };
        match state.objects[handle].as_ref() {
            Some(NativeObject::Guest(value)) if iterable_guest(value) => iter_advance(value, index),
            Some(
                NativeObject::IntMap(_) | NativeObject::IntList(_) | NativeObject::TaskList(_),
            ) => index,
            _ => return HELPER_FALLBACK,
        }
    };
    let Ok(next) = i64::try_from(next) else {
        return HELPER_FALLBACK;
    };
    state.write(dst, NativeValue::Int(next));
    HELPER_SUCCESS
}

fn iterable_guest(value: &GuestValue) -> bool {
    matches!(
        value,
        GuestValue::List(_)
            | GuestValue::Map(_)
            | GuestValue::Set(_)
            | GuestValue::Deque(_)
            | GuestValue::Bytes(_)
    )
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_iter_element(
    state: *mut NativeState,
    dst: u32,
    src: u32,
    index: u32,
) -> i32 {
    // SAFETY: callers pass either null or an aligned, live NativeState to which
    // this helper has exclusive access for the duration of the call.
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if let Some(index) = native_index(state, dst, src, index)
        && state.borrows_place(src)
    {
        let Some(value) = state
            .with_value(src, |value| {
                crate::interp::value::live_iteration_position(value, index)
                    .then(|| iter_element(value, index))
            })
            .flatten()
        else {
            return HELPER_FALLBACK;
        };
        state.write_value(dst, value);
        return HELPER_SUCCESS;
    }
    let Some((handle, index)) = synced_indexed_source(state, dst, src, index) else {
        return HELPER_FALLBACK;
    };
    let value = match state.objects[handle].as_ref() {
        Some(NativeObject::Guest(value))
            if crate::interp::value::live_iteration_position(value, index) =>
        {
            Some(NativeObject::from_value(iter_element(value, index)))
        }
        Some(NativeObject::IntMap(map)) => map.entries().get(index).map(|&(key, value)| {
            NativeObject::from_value(GuestValue::new_tuple([
                GuestValue::Int(key),
                GuestValue::Int(value),
            ]))
        }),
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
        NativeObject::Guest(value) if let Some(value) = NativeValue::of_guest(&value) => {
            state.write(dst, value);
        }
        value => state.write_object(dst, value),
    }
    HELPER_SUCCESS
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_task_join(
    state: *mut NativeState,
    dst: u32,
    src: u32,
) -> i32 {
    // SAFETY: callers pass either null or an aligned, live NativeState to which
    // this helper has exclusive access for the duration of the call.
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    let Some(handle) = elided_source_handle(state, dst, src) else {
        return HELPER_FALLBACK;
    };
    let result = match state.objects[handle].as_ref() {
        Some(NativeObject::Guest(GuestValue::Task(task))) => match &*task.borrow() {
            TaskResult::Done(value) => NativeValue::of_guest(value),
            TaskResult::Running(_) | TaskResult::Cancelled | TaskResult::Exited => None,
        },
        Some(NativeObject::ScalarTask(task)) => match task.status() {
            NativeTaskStatus::Done(value) => Some(value),
            NativeTaskStatus::Running | NativeTaskStatus::Cancelled | NativeTaskStatus::Exited => {
                None
            }
        },
        _ => None,
    };
    let Some(result) = result else {
        return HELPER_FALLBACK;
    };
    state.clear_register(src);
    state.write(dst, result);
    HELPER_SUCCESS
}

fn push_list_element(
    state: &mut NativeState,
    dst: u32,
    list: u32,
    value: u32,
    writeback: u32,
    handle: usize,
) -> i32 {
    if !state.sync_object(handle) {
        return HELPER_FALLBACK;
    }
    let compact_task = state.owned(value)
        && state.object_handle(value).is_some_and(|handle| {
            matches!(
                state.objects[handle].as_ref(),
                Some(NativeObject::ScalarTask(_))
            )
        });
    let list_object = state.objects[handle].as_ref();
    let takes_compact_task = match list_object {
        Some(NativeObject::IntList(items)) => items.values().is_empty() && items.is_unique(),
        Some(NativeObject::TaskList(_)) => true,
        _ => false,
    };
    if compact_task && takes_compact_task {
        return push_compact_task(state, dst, list, value, writeback);
    }
    let takes_guest_value = match list_object {
        Some(NativeObject::IntList(items)) => items.values().is_empty(),
        Some(NativeObject::TaskList(_) | NativeObject::Guest(GuestValue::List(_))) => true,
        _ => false,
    };
    if !takes_guest_value {
        return HELPER_FALLBACK;
    }
    push_guest_value(state, dst, list, value, writeback)
}

/// The synced handle of `src` and the index in `index`, when all three registers are in range.
#[inline]
fn synced_indexed_source(
    state: &mut NativeState,
    dst: u32,
    src: u32,
    index: u32,
) -> Option<(usize, usize)> {
    let index = native_index(state, dst, src, index)?;
    let handle = state.object_handle(src)?;
    state.sync_object(handle).then_some((handle, index))
}

#[inline]
fn native_index(state: &NativeState, dst: u32, src: u32, index: u32) -> Option<usize> {
    if [dst, src, index]
        .into_iter()
        .any(|reg| reg as usize >= state.register_count())
    {
        return None;
    }
    let NativeValue::Int(index) = state.read(index)? else {
        return None;
    };
    usize::try_from(index).ok()
}

#[inline]
fn elided_source_handle(state: &NativeState, dst: u32, src: u32) -> Option<usize> {
    if [dst, src]
        .into_iter()
        .any(|reg| reg as usize >= state.register_count())
    {
        return None;
    }
    state.object_handle(src)
}

fn push_compact_task(
    state: &mut NativeState,
    dst: u32,
    list: u32,
    value: u32,
    writeback: u32,
) -> i32 {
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
    state.write_object(writeback, NativeObject::TaskList(list));
    state.write(dst, NativeValue::Unit);
    HELPER_SUCCESS
}

fn push_guest_value(
    state: &mut NativeState,
    dst: u32,
    list: u32,
    value: u32,
    writeback: u32,
) -> i32 {
    let Some(value) = state.take_value(value) else {
        return HELPER_FALLBACK;
    };
    let list = state
        .take_native_object(list)
        .expect("validated native list");
    let mut list = match list {
        NativeObject::IntList(list) => list.into_list(),
        NativeObject::Guest(GuestValue::List(list)) => list,
        NativeObject::TaskList(list) => list.into_list(),
        _ => unreachable!("validated native list"),
    };
    list.push(value);
    state.write_guest(writeback, GuestValue::List(list));
    state.write(dst, NativeValue::Unit);
    HELPER_SUCCESS
}
