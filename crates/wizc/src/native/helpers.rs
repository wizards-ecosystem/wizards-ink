#[cfg(test)]
use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;

use crate::check::types::{EnumId, StructId};
use crate::interp::value::{Heap, NativeIntList, TaskResult, Value as GuestValue, take_field};
use crate::vm::Program;
use crate::vm::code::{Body, Reg};

use super::aggregates::{NativeIntMap, PackedAggregate, PackedKind, TreeAggregate, TreeSchema};
use super::objects::{NativeObject, NativeOwned};
use super::preparation::scalar_kind_at;
use super::state::NativeState;
use super::tasks::{NativeScalarClosure, NativeTaskList, NativeTaskStatus};
use super::{
    HELPER_FALLBACK, HELPER_SUCCESS, NativeValue, SLOT_BORROWED, SLOT_INT_LIST_BORROWED,
    SLOT_INT_LIST_OBJECT, SLOT_INT_MAP_BORROWED, SLOT_INT_MAP_OBJECT, SLOT_OBJECT, SLOT_OPAQUE,
    SLOT_PACKED_BORROWED, SLOT_PACKED_OBJECT, SLOT_SHARED_INT_LIST_BORROWED,
    SLOT_SHARED_INT_LIST_OBJECT, SLOT_SHARED_INT_MAP_BORROWED, SLOT_SHARED_INT_MAP_OBJECT,
    SLOT_SHARED_PACKED_BORROWED, SLOT_SHARED_PACKED_OBJECT, SLOT_TREE_BORROWED, SLOT_TREE_OBJECT,
    SLOT_UNINIT, ScalarKind,
};

pub(super) fn take_materialized_slot(state: &mut NativeState, reg: Reg) -> Option<GuestValue> {
    let at = reg as usize * 2;
    let value = state.registers[at];
    let tag = state.registers[at + 1];
    if let Some(kind) = ScalarKind::from_tag(tag) {
        state.registers[at + 1] = SLOT_UNINIT;
        return Some(native_value(kind.decode(value)));
    }
    if tag == SLOT_TREE_OBJECT {
        state.registers[at + 1] = SLOT_UNINIT;
        state.sync_tree_storage();
        return Some(
            TreeAggregate {
                storage: Rc::clone(&state.tree_storage),
                schemas: Rc::clone(&state.tree_schemas),
                schema_tags: Rc::clone(&state.tree_schema_tags),
                handle: value,
            }
            .into_value(),
        );
    }
    let handle = materialized_slot_handle(state, value, tag)?;
    let object = state.objects.get_mut(handle)?.take()?;
    let view = std::mem::take(state.views[handle].as_mut());
    state.free_objects.push(handle);
    state.registers[at + 1] = SLOT_UNINIT;
    Some(object.into_value_with_view(view))
}

fn materialized_slot_handle(state: &NativeState, value: i64, tag: i64) -> Option<usize> {
    let handle = if matches!(
        tag,
        SLOT_INT_LIST_OBJECT
            | SLOT_SHARED_INT_LIST_OBJECT
            | SLOT_INT_MAP_OBJECT
            | SLOT_SHARED_INT_MAP_OBJECT
            | SLOT_PACKED_OBJECT
            | SLOT_SHARED_PACKED_OBJECT
    ) {
        let address = value as usize;
        state
            .views
            .iter()
            .position(|view| std::ptr::from_ref(view.as_ref()).addr() == address)?
    } else if tag == SLOT_OBJECT {
        usize::try_from(value).ok()?
    } else {
        return None;
    };
    state.objects.get(handle)?.as_ref()?;
    state.views.get(handle)?;
    Some(handle)
}

fn materialized_borrowed_tag(tag: i64) -> bool {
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

fn can_take_materialized_slot(state: &NativeState, reg: Reg) -> bool {
    let at = reg as usize * 2;
    let value = state.registers[at];
    let tag = state.registers[at + 1];
    ScalarKind::from_tag(tag).is_some()
        || tag == SLOT_TREE_OBJECT
        || materialized_slot_handle(state, value, tag).is_some()
}

fn can_discard_materialized_slot(state: &NativeState, reg: Reg) -> bool {
    let at = reg as usize * 2;
    let value = state.registers[at];
    let tag = state.registers[at + 1];
    ScalarKind::from_tag(tag).is_some()
        || matches!(tag, SLOT_UNINIT | SLOT_OPAQUE | SLOT_TREE_OBJECT)
        || materialized_borrowed_tag(tag)
        || materialized_slot_handle(state, value, tag).is_some()
}

fn discard_materialized_slot(state: &mut NativeState, reg: Reg) -> bool {
    let at = reg as usize * 2;
    let value = state.registers[at];
    let tag = state.registers[at + 1];
    if materialized_slot_handle(state, value, tag).is_some() {
        return take_materialized_slot(state, reg).is_some();
    }
    if ScalarKind::from_tag(tag).is_some()
        || matches!(tag, SLOT_UNINIT | SLOT_OPAQUE | SLOT_TREE_OBJECT)
        || materialized_borrowed_tag(tag)
    {
        state.registers[at + 1] = SLOT_UNINIT;
        return true;
    }
    false
}

pub(super) fn materialize_tree_construction(
    state: &mut NativeState,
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
    if !(start..end).all(|reg| can_take_materialized_slot(state, reg))
        || !can_discard_materialized_slot(state, dst)
    {
        return false;
    }
    let destination_handle = (!(start..end).contains(&dst))
        .then(|| {
            materialized_slot_handle(
                state,
                state.registers[dst as usize * 2],
                state.registers[dst as usize * 2 + 1],
            )
        })
        .flatten();
    let mut handles = HashSet::new();
    for reg in start..end {
        let at = reg as usize * 2;
        let Some(handle) =
            materialized_slot_handle(state, state.registers[at], state.registers[at + 1])
        else {
            continue;
        };
        if !handles.insert(handle) || destination_handle == Some(handle) {
            return false;
        }
    }
    let Some(fields) = (start..end)
        .map(|reg| take_materialized_slot(state, reg))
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
    assert!(
        discard_materialized_slot(state, dst),
        "prevalidated materialized destination stays discardable"
    );
    let (value, tag) = state.insert_native_object(NativeObject::from_value(value));
    state.registers[dst_at] = value;
    state.registers[dst_at + 1] = tag;
    true
}

pub(super) unsafe extern "C" fn construct_tree_at(
    state: *mut NativeState,
    registers: *mut i64,
    register_count: u32,
    dst: u32,
    start: u32,
    count: u32,
    schema: u32,
) -> i32 {
    // SAFETY: the native entry ABI passes an exclusive pointer to its live state
    // and suspends that borrow for the complete helper call.
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    let Some(end) = start.checked_add(count) else {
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
    let own_window =
        registers == state.registers.as_mut_ptr() && register_len == state.registers.len();
    if !own_window && !state.is_direct_window(registers, register_len) {
        return HELPER_FALLBACK;
    }
    // SAFETY: the window is the state's own register vector or one of this
    // entry's direct-call windows, validated above, and nothing else reads or
    // writes it until this helper returns.
    let window = unsafe { std::slice::from_raw_parts_mut(registers, register_len) };
    let Some(storage_schema) = TreeAggregate::storage_schema(&state.tree_schemas, schema) else {
        return HELPER_FALLBACK;
    };
    let Some(storage) = state.tree_schemas.get(storage_schema as usize) else {
        return HELPER_FALLBACK;
    };
    let Some(expected_tags) = state.tree_schema_tags.get(storage_schema as usize) else {
        return HELPER_FALLBACK;
    };
    if storage.fields != count || expected_tags.len() != count as usize {
        return HELPER_FALLBACK;
    }
    if (start..end).zip(expected_tags).any(|(reg, expected)| {
        let actual = window[reg as usize * 2 + 1];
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
        if !own_window {
            return HELPER_FALLBACK;
        }
        return if materialize_tree_construction(state, dst, start, count, schema) {
            HELPER_SUCCESS
        } else {
            HELPER_FALLBACK
        };
    }
    state.sync_tree_storage();
    let root = {
        let mut tree = state.tree_storage.borrow_mut();
        if !tree.can_append(count as usize) {
            return HELPER_FALLBACK;
        }
        let Some(field_start) = u32::try_from(tree.fields.len()).ok() else {
            return HELPER_FALLBACK;
        };
        for reg in start..end {
            let at = reg as usize * 2;
            tree.fields.push(window[at]);
        }
        if count == 0 { u32::MAX } else { field_start }
    };
    for reg in start..end {
        window[reg as usize * 2 + 1] = SLOT_UNINIT;
    }
    state.refresh_tree_view();
    let at = dst as usize * 2;
    window[at] = TreeAggregate::encode_handle(root, schema);
    window[at + 1] = SLOT_TREE_OBJECT;
    HELPER_SUCCESS
}

pub(super) unsafe extern "C" fn construct_struct(
    state: *mut NativeState,
    dst: u32,
    start: u32,
    count: u32,
    id: u32,
) -> i32 {
    // SAFETY: callers pass either null or an aligned, live NativeState to which
    // this helper has exclusive access for the duration of the call.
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
                .is_some_and(
                    |object| matches!(object, NativeObject::Packed(value) if value.can_wrap(1)),
                )
        {
            let NativeObject::Packed(value) = state
                .take_native_object(start)
                .expect("validated packed struct field is owned")
            else {
                unreachable!()
            };
            state.write_native_object(
                dst,
                NativeObject::Packed(
                    value
                        .wrap(PackedKind::Struct(StructId(id)))
                        .expect("prevalidated packed struct capacity"),
                ),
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

pub(super) unsafe extern "C" fn construct_enum(
    state: *mut NativeState,
    dst: u32,
    start: u32,
    count: u32,
    id: u32,
    variant: u32,
) -> i32 {
    // SAFETY: callers pass either null or an aligned, live NativeState to which
    // this helper has exclusive access for the duration of the call.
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
                .is_some_and(
                    |object| matches!(object, NativeObject::Packed(value) if value.can_wrap(1)),
                )
        {
            let NativeObject::Packed(value) = state
                .take_native_object(start)
                .expect("validated packed enum field is owned")
            else {
                unreachable!()
            };
            state.write_native_object(
                dst,
                NativeObject::Packed(
                    value
                        .wrap(PackedKind::Enum(EnumId(id), variant))
                        .expect("prevalidated packed enum capacity"),
                ),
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

pub(super) unsafe extern "C" fn construct_aggregate_pair(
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
    // SAFETY: callers pass either null or an aligned, live NativeState to which
    // this helper has exclusive access for the duration of the call.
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
            .is_some_and(
                |object| matches!(object, NativeObject::Packed(value) if value.can_wrap(2)),
            )
    {
        let NativeObject::Packed(value) = state
            .take_native_object(src)
            .expect("validated packed aggregate source is owned")
        else {
            unreachable!()
        };
        state.clear_register(first_dst);
        state.clear_register(intermediate);
        state.write_native_object(
            dst,
            NativeObject::Packed(
                value
                    .wrap_many([first, second])
                    .expect("prevalidated packed pair capacity"),
            ),
        );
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

pub(super) unsafe extern "C" fn construct_project_struct(
    state: *mut NativeState,
    project: u32,
    construct: u32,
    local: u32,
    start: u32,
    count: u32,
    id: u32,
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
    let object = state.materialize_elided_allocations.then(|| {
        let fields = Heap::from_values((start..end).map(|reg| {
            native_value(
                state
                    .read(reg)
                    .expect("validated native struct fields are scalar"),
            )
        }));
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
    if let Some(object) = object {
        drop(take_field(object, field as usize));
    }
    state.write_slot(project, projected);
    HELPER_SUCCESS
}

pub(super) unsafe extern "C" fn select_field_object(
    state: *mut NativeState,
    dst: u32,
    src: u32,
    fields: *const u32,
    count: u32,
    transfer: u32,
) -> i32 {
    // SAFETY: the JIT passes an aligned live state with exclusive access.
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
    let source_handle = state.object_handle(src);
    if state.borrowed(src) && state.owned(dst) {
        let same_object = source_handle.is_some() && source_handle == state.object_handle(dst);
        let same_tree = state.registers[src as usize * 2 + 1] == SLOT_TREE_BORROWED
            && state.registers[dst as usize * 2 + 1] == SLOT_TREE_OBJECT
            && state.registers[src as usize * 2] == state.registers[dst as usize * 2];
        if same_object || same_tree {
            return HELPER_FALLBACK;
        }
    }
    let selected = if matches!(
        state.registers[src as usize * 2 + 1],
        SLOT_TREE_OBJECT | SLOT_TREE_BORROWED
    ) {
        state.sync_tree_storage();
        NativeObject::Tree(TreeAggregate {
            storage: Rc::clone(&state.tree_storage),
            schemas: Rc::clone(&state.tree_schemas),
            schema_tags: Rc::clone(&state.tree_schema_tags),
            handle: state.registers[src as usize * 2],
        })
        .select_fields(path, transfer != 0)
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
        Some(NativeOwned::Object(value)) => state.write_native_object(dst, value),
        None => return HELPER_FALLBACK,
    }
    if let Some(handle) = source_handle {
        state.refresh_view(handle);
        state.retag_packed(handle);
    }
    HELPER_SUCCESS
}

pub(super) unsafe extern "C" fn list_push(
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
    if !state.owned(list) {
        return HELPER_FALLBACK;
    }
    let Some(NativeValue::Int(value_to_push)) = state.read(value) else {
        if !state.owned(value) || !state.sync_object(handle) {
            return HELPER_FALLBACK;
        }
        let compact_task = state.object_handle(value).is_some_and(|handle| {
            matches!(
                state.objects[handle].as_ref(),
                Some(NativeObject::ScalarTask(_))
            )
        });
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

pub(super) unsafe extern "C" fn clone_object(state: *mut NativeState, dst: u32, src: u32) -> i32 {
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

pub(super) unsafe extern "C" fn list_read(
    state: *mut NativeState,
    dst: u32,
    src: u32,
    index: u32,
    retire: u32,
) -> i32 {
    // SAFETY: callers pass either null or an aligned, live NativeState to which
    // this helper has exclusive access for the duration of the call.
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if retire > 1 || (retire == 1 && (dst == src || index == src)) {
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
        Some(NativeObject::Guest(GuestValue::List(list))) => list.get(index).and_then(scalar_ref),
        Some(NativeObject::IntList(list)) => {
            list.values().get(index).copied().map(NativeValue::Int)
        }
        _ => None,
    };
    let Some(value) = value else {
        return HELPER_FALLBACK;
    };
    state.write(dst, value);
    if retire == 1 {
        state.clear_register(src);
    }
    HELPER_SUCCESS
}

pub(super) unsafe extern "C" fn list_write(
    state: *mut NativeState,
    root: u32,
    index: u32,
    value: u32,
) -> i32 {
    // SAFETY: callers pass either null or an aligned, live NativeState to which
    // this helper has exclusive access for the duration of the call.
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

pub(super) unsafe extern "C" fn list_new(state: *mut NativeState, dst: u32) -> i32 {
    // SAFETY: callers pass either null or an aligned, live NativeState to which
    // this helper has exclusive access for the duration of the call.
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if dst as usize >= state.register_count() {
        return HELPER_FALLBACK;
    }
    state.write_native_object(dst, NativeObject::IntList(NativeIntList::new()));
    HELPER_SUCCESS
}

pub(super) unsafe extern "C" fn map_new(state: *mut NativeState, dst: u32) -> i32 {
    // SAFETY: callers pass either null or an aligned, live NativeState to which
    // this helper has exclusive access for the duration of the call.
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    if dst as usize >= state.register_count() {
        return HELPER_FALLBACK;
    }
    state.write_native_object(dst, NativeObject::IntMap(NativeIntMap::new()));
    HELPER_SUCCESS
}

pub(super) unsafe extern "C" fn map_write(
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

pub(super) unsafe extern "C" fn map_read(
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
    let Some(NativeValue::Int(key)) = state.read(key) else {
        return HELPER_FALLBACK;
    };
    let Some(handle) = state.object_handle(src) else {
        return HELPER_FALLBACK;
    };
    if !state.sync_object(handle) {
        return HELPER_FALLBACK;
    }
    let Some(map) = state.objects[handle]
        .as_ref()
        .and_then(NativeObject::int_map)
    else {
        return HELPER_FALLBACK;
    };
    let value = map.get(key);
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

pub(super) unsafe extern "C" fn is_variant(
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

#[cfg(test)]
thread_local! {
    #[cfg_attr(all(windows, target_env = "gnu"), expect(clippy::missing_const_for_thread_local, reason = "the initializer is already const; GNU Windows TLS expansion triggers this lint"))]
    pub(super) static RELEASE_CALLS: Cell<u64> = const { Cell::new(0) };
}

pub(super) unsafe extern "C" fn release_object(state: *mut NativeState, reg: u32) -> i32 {
    #[cfg(test)]
    RELEASE_CALLS.set(RELEASE_CALLS.get() + 1);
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

pub(super) unsafe extern "C" fn construct_closure(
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
            materialized: None,
        }),
    );
    HELPER_SUCCESS
}

pub(super) unsafe extern "C" fn iter_len(state: *mut NativeState, dst: u32, src: u32) -> i32 {
    // SAFETY: callers pass either null or an aligned, live NativeState to which
    // this helper has exclusive access for the duration of the call.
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

pub(super) unsafe extern "C" fn iter_elem(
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

pub(super) unsafe extern "C" fn task_join(state: *mut NativeState, dst: u32, src: u32) -> i32 {
    // SAFETY: callers pass either null or an aligned, live NativeState to which
    // this helper has exclusive access for the duration of the call.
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

/// The native scalar a guest value is, if it is one.
pub(crate) fn scalar_ref(value: &GuestValue) -> Option<NativeValue> {
    Some(match value {
        GuestValue::Int(value) => NativeValue::Int(*value),
        GuestValue::Float(value) => NativeValue::Float(*value),
        GuestValue::Fixed(value) if value.kind().bits() <= 64 => NativeValue::Fixed(*value),
        GuestValue::Raw(value) => NativeValue::Raw(*value),
        GuestValue::Bool(value) => NativeValue::Bool(*value),
        GuestValue::Unit => NativeValue::Unit,
        _ => return None,
    })
}

/// The tree field tag a guest value would be stored under.
pub(super) fn guest_field_tag(value: &GuestValue) -> u8 {
    scalar_ref(value).map_or(SLOT_TREE_OBJECT, |value| value.kind().tag()) as u8
}

/// A packed node's field tags: none, or its one aggregate child.
pub(super) fn packed_field_tags(child: bool) -> &'static [u8] {
    const CHILD: [u8; 1] = [SLOT_TREE_OBJECT as u8];
    if child { &CHILD } else { &[] }
}

/// The field tags a construction's schema records: each field's proven scalar
/// kind at the construction, otherwise a tree.
pub(super) fn construction_tags(
    body: &Body,
    program: &Program,
    kinds: &[Option<ScalarKind>],
    pc: usize,
    start: Reg,
    count: u32,
) -> Vec<u8> {
    (start..start + count)
        .map(|reg| {
            scalar_kind_at(body, program, kinds, pc, reg).map_or(SLOT_TREE_OBJECT, ScalarKind::tag)
                as u8
        })
        .collect()
}

pub(super) fn guest_scalar(value: &GuestValue) -> bool {
    scalar_ref(value).is_some()
}

pub(crate) fn native_value(value: NativeValue) -> GuestValue {
    match value {
        NativeValue::Int(value) => GuestValue::Int(value),
        NativeValue::Float(value) => GuestValue::Float(value),
        NativeValue::Fixed(value) => GuestValue::Fixed(value),
        NativeValue::Raw(value) => GuestValue::Raw(value),
        NativeValue::Bool(value) => GuestValue::Bool(value),
        NativeValue::Unit => GuestValue::Unit,
    }
}

#[cfg(test)]
mod tests;
