use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::ast::{ClosureId, ItemId};
use crate::check::types::ModuleId;
use crate::execution::{CallDepth, ExecutionOptions, ExecutionProfile, TaskKey};
use crate::interp::value::WzList;
use crate::native::aggregates::TreeFieldPool;
use crate::native::objects::NativeStartedTask;
use crate::native::tasks::{NativeScalarTask, ScalarClosurePlan};
use crate::native::{NativeChunk, NativeProgram, SLOT_INT, continuation};
use crate::vm::code::{BodyId, Mode as OperandMode, Op, Operand, Place, Proj, Root, ScalarType};

use super::*;

const BOX: StructId = StructId(77);
const WRAPPER: StructId = StructId(78);
const NEST: StructId = StructId(79);
const PAIR: StructId = StructId(80);
const EMPTY: StructId = StructId(81);
const CHOICE: EnumId = EnumId(5);

/// A state of `registers` registers over five tree schemas: `Box { Int }`,
/// `Choice::Some(Int)`, `Wrapper { Box }` stored as a `Box`, `Nest { tree }`
/// and the fieldless `Empty`.
fn state(registers: u32) -> NativeState {
    let (int, tree) = (SLOT_INT as u8, SLOT_TREE_OBJECT as u8);
    let schemas: Rc<[TreeSchema]> = vec![
        TreeSchema::simple(PackedKind::Struct(BOX), &[int]).expect("one field"),
        TreeSchema::simple(PackedKind::Enum(CHOICE, 0), &[int]).expect("one field"),
        TreeSchema::wrapper(PackedKind::Struct(WRAPPER), 0),
        TreeSchema::simple(PackedKind::Struct(NEST), &[tree]).expect("one field"),
        TreeSchema::simple(PackedKind::Struct(EMPTY), &[]).expect("no fields"),
    ]
    .into();
    let tags: Rc<[Vec<u8>]> = vec![vec![int], vec![int], vec![tree], vec![tree], Vec::new()].into();
    let pool = Rc::new(RefCell::new(TreeFieldPool::default()));
    let mut state = NativeState::new(
        BodyId(0),
        registers,
        Rc::new(HashMap::new()),
        schemas,
        tags,
        &pool,
    );
    state.materialize_elided_allocations = false;
    state
}

fn tag(state: &NativeState, reg: Reg) -> i64 {
    state.registers[reg as usize * 2 + 1]
}

/// The value `reg` owns, taken out of the state and printed.
fn take_value(state: &mut NativeState, reg: Reg) -> String {
    format!("{:?}", state.take_owned(reg).expect("an owned value"))
}

/// Leaves `reg` naming an object slot that no longer holds its object.
fn stale(state: &mut NativeState, reg: Reg) {
    state.write_object(reg, GuestValue::Unit);
    let at = reg as usize * 2;
    let slot = [state.registers[at], state.registers[at + 1]];
    drop(state.take_owned(reg));
    state.registers[at..at + 2].copy_from_slice(&slot);
}

fn list(values: Vec<GuestValue>) -> GuestValue {
    GuestValue::List(WzList::new(values))
}

fn structure(id: StructId, fields: Vec<GuestValue>) -> GuestValue {
    GuestValue::Struct {
        id,
        fields: Heap::new(fields),
    }
}

fn guest_task(result: TaskResult) -> GuestValue {
    GuestValue::Task(Heap::new(RefCell::new(result)))
}

fn plan(captures: Vec<(Reg, bool, ScalarKind)>) -> Rc<ScalarClosurePlan> {
    Rc::new(ScalarClosurePlan {
        body: BodyId(1),
        module: ModuleId(0),
        site: ClosureId::new(ItemId::Main, 0),
        copy: false,
        captures,
        result_scalar: Some(ScalarType::Int),
    })
}

fn profile(limit: u32) -> ExecutionProfile {
    ExecutionOptions {
        max_call_depth: limit,
    }
    .validate()
    .expect("a portable profile")
}

// The helpers' safe forms, each over an exclusive borrow of a live state.

fn construct_tree_at(
    state: &mut NativeState,
    registers: *mut i64,
    register_count: u32,
    dst: u32,
    start: u32,
    count: u32,
    schema: u32,
) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call, and the
    // helper validates the register window before it touches it.
    unsafe {
        super::construct_tree_at(
            std::ptr::from_mut(state),
            registers,
            register_count,
            dst,
            start,
            count,
            schema,
        )
    }
}

fn construct_struct(state: &mut NativeState, dst: u32, start: u32, count: u32, id: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::construct_struct(std::ptr::from_mut(state), dst, start, count, id) }
}

fn construct_enum(
    state: &mut NativeState,
    dst: u32,
    start: u32,
    count: u32,
    id: u32,
    variant: u32,
) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::construct_enum(std::ptr::from_mut(state), dst, start, count, id, variant) }
}

#[allow(clippy::too_many_arguments, reason = "the helper's own arguments")]
fn construct_aggregate_pair(
    state: &mut NativeState,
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
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe {
        super::construct_aggregate_pair(
            std::ptr::from_mut(state),
            dst,
            src,
            first_dst,
            intermediate,
            first_tag,
            first_id,
            first_variant,
            second_tag,
            second_id,
            second_variant,
        )
    }
}

#[allow(clippy::too_many_arguments, reason = "the helper's own arguments")]
fn construct_project_struct(
    state: &mut NativeState,
    project: u32,
    construct: u32,
    local: u32,
    start: u32,
    count: u32,
    id: u32,
    field: u32,
) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe {
        super::construct_project_struct(
            std::ptr::from_mut(state),
            project,
            construct,
            local,
            start,
            count,
            id,
            field,
        )
    }
}

fn select_and_release(state: &mut NativeState, dst: u32, src: u32, field: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    let result = unsafe {
        super::select_field_object(
            std::ptr::from_mut(state),
            dst,
            src,
            &field as *const u32,
            1,
            1,
        )
    };
    if result == HELPER_SUCCESS {
        state.clear_register(src);
    }
    result
}

fn list_push(state: &mut NativeState, dst: u32, list: u32, value: u32, writeback: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::list_push(std::ptr::from_mut(state), dst, list, value, writeback) }
}

fn clone_object(state: &mut NativeState, dst: u32, src: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::clone_object(std::ptr::from_mut(state), dst, src) }
}

fn list_read(state: &mut NativeState, dst: u32, src: u32, index: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::list_read(std::ptr::from_mut(state), dst, src, index, 0) }
}

fn list_write(state: &mut NativeState, root: u32, index: u32, value: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::list_write(std::ptr::from_mut(state), root, index, value) }
}

fn list_new(state: &mut NativeState, dst: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::list_new(std::ptr::from_mut(state), dst) }
}

fn map_new(state: &mut NativeState, dst: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::map_new(std::ptr::from_mut(state), dst) }
}

fn map_write(state: &mut NativeState, root: u32, key: u32, value: u32, capacity: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::map_write(std::ptr::from_mut(state), root, key, value, capacity) }
}

fn map_read(state: &mut NativeState, dst: u32, src: u32, key: u32, option: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::map_read(std::ptr::from_mut(state), dst, src, key, option) }
}

fn is_variant(state: &mut NativeState, dst: u32, src: u32, id: u32, variant: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::is_variant(std::ptr::from_mut(state), dst, src, id, variant) }
}

fn release_object(state: &mut NativeState, reg: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::release_object(std::ptr::from_mut(state), reg) }
}

fn construct_closure(state: &mut NativeState, dst: u32, body: u32, captures: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::construct_closure(std::ptr::from_mut(state), dst, body, captures) }
}

fn iter_len(state: &mut NativeState, dst: u32, src: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::iter_len(std::ptr::from_mut(state), dst, src) }
}

fn iter_elem(state: &mut NativeState, dst: u32, src: u32, index: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::iter_elem(std::ptr::from_mut(state), dst, src, index) }
}

fn task_join(state: &mut NativeState, dst: u32, src: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::task_join(std::ptr::from_mut(state), dst, src) }
}

fn start_task(state: &mut NativeState, dst: u32, src: u32, pc: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { continuation::start_task(std::ptr::from_mut(state), dst, src, pc) }
}

#[allow(clippy::too_many_arguments, reason = "the helper's own arguments")]
fn stage_call(
    state: &mut NativeState,
    caller_window: *const i64,
    caller_body: u32,
    caller_registers: u32,
    call_pc: u32,
    dst: u32,
    arg_start: u32,
    arg_count: u32,
    callee_window: *const i64,
    callee_body: u32,
    callee_registers: u32,
    root: u32,
) {
    // SAFETY: the state is live and exclusively borrowed for the call, and the
    // helper reads a window only once it is the state's own or lies inside the
    // direct-call windows the caller keeps alive.
    unsafe {
        continuation::stage_call(
            std::ptr::from_mut(state),
            caller_window,
            caller_body,
            caller_registers,
            call_pc,
            dst,
            arg_start,
            arg_count,
            callee_window,
            callee_body,
            callee_registers,
            root,
        );
    }
}

#[test]
fn every_helper_refuses_a_null_state() {
    let null = std::ptr::null_mut();
    // SAFETY: every helper checks its state pointer before any other use.
    let results = unsafe {
        [
            super::construct_tree_at(null, std::ptr::null_mut(), 1, 0, 0, 0, 0),
            super::construct_struct(null, 0, 0, 0, BOX.0),
            super::construct_enum(null, 0, 0, 0, CHOICE.0, 0),
            super::construct_aggregate_pair(null, 0, 0, 0, 0, 0, BOX.0, 0, 0, BOX.0, 0),
            super::construct_project_struct(null, 0, 0, 0, 0, 1, BOX.0, 0),
            super::select_field_object(null, 0, 0, std::ptr::null(), 0, 1),
            super::list_push(null, 0, 0, 0, 0),
            super::clone_object(null, 0, 0),
            super::list_read(null, 0, 0, 0, 0),
            super::list_write(null, 0, 0, 0),
            super::list_new(null, 0),
            super::map_new(null, 0),
            super::map_write(null, 0, 0, 0, 0),
            super::map_read(null, 0, 0, 0, CHOICE.0),
            super::is_variant(null, 0, 0, CHOICE.0, 0),
            super::release_object(null, 0),
            super::construct_closure(null, 0, 1, 0),
            super::iter_len(null, 0, 0),
            super::iter_elem(null, 0, 0, 0),
            super::task_join(null, 0, 0),
            continuation::start_task(null, 0, 0, 0),
        ]
    };
    assert_eq!(results, [HELPER_FALLBACK; 21]);
    let window = std::ptr::null();
    // SAFETY: `stage_call` checks its state pointer before any other use.
    unsafe { continuation::stage_call(null, window, 0, 1, 0, 0, 0, 1, window, 1, 1, 1) };
}

/// `construct_tree_at` stores a tree of any field count, scalar or nested, in
/// the state's own register window or in a direct call's window; while
/// allocations are materialized it builds the guest value instead, and only in
/// the state's own window.
#[test]
fn construct_tree_at_builds_in_its_own_or_a_direct_window() {
    let mut state = state(2);
    let registers = state.registers.as_mut_ptr();
    assert_eq!(
        construct_tree_at(&mut state, registers, 2, 0, 0, 0, 4),
        HELPER_SUCCESS
    );
    assert_eq!(tag(&state, 0), SLOT_TREE_OBJECT);
    assert_eq!(
        take_value(&mut state, 0),
        "Struct { id: StructId(81), fields: [] }"
    );

    state.write(1, NativeValue::Int(7));
    let registers = state.registers.as_mut_ptr();
    assert_eq!(
        construct_tree_at(&mut state, registers, 2, 0, 1, 1, 2),
        HELPER_SUCCESS
    );
    assert_eq!(tag(&state, 1), SLOT_UNINIT);
    assert_eq!(
        take_value(&mut state, 0),
        "Struct { id: StructId(78), fields: [Struct { id: StructId(77), fields: [Int(7)] }] }"
    );

    state.write(1, NativeValue::Int(8));
    assert_eq!(construct_struct(&mut state, 1, 1, 1, BOX.0), HELPER_SUCCESS);
    assert_eq!(tag(&state, 1), SLOT_TREE_OBJECT);
    let registers = state.registers.as_mut_ptr();
    assert_eq!(
        construct_tree_at(&mut state, registers, 2, 0, 1, 1, 3),
        HELPER_SUCCESS
    );
    assert_eq!(tag(&state, 1), SLOT_UNINIT);
    assert_eq!(
        take_value(&mut state, 0),
        "Struct { id: StructId(79), fields: [Struct { id: StructId(77), fields: [Int(8)] }] }"
    );

    let mut windows = [0, SLOT_UNINIT, 0, SLOT_UNINIT, 9, SLOT_INT, 0, SLOT_UNINIT];
    let base = windows.as_mut_ptr();
    state.machine_base = base;
    state.machine_end = base.wrapping_add(8);
    state.machine_stride = 4;
    assert_eq!(
        construct_tree_at(&mut state, base.wrapping_add(4), 2, 1, 0, 1, 0),
        HELPER_SUCCESS
    );
    assert_eq!([windows[5], windows[7]], [SLOT_UNINIT, SLOT_TREE_OBJECT]);
    state.registers[..2].copy_from_slice(&windows[6..]);
    assert_eq!(
        take_value(&mut state, 0),
        "Struct { id: StructId(77), fields: [Int(9)] }"
    );

    windows[4..].copy_from_slice(&[9, SLOT_INT, 0, SLOT_UNINIT]);
    state.materialize_elided_allocations = true;
    let base = windows.as_mut_ptr();
    assert_eq!(
        construct_tree_at(&mut state, base.wrapping_add(4), 2, 1, 0, 1, 0),
        HELPER_FALLBACK
    );
    assert_eq!(windows[4..], [9, SLOT_INT, 0, SLOT_UNINIT]);

    state.write_owned(1, structure(BOX, vec![GuestValue::Int(6)]));
    assert_eq!(tag(&state, 1), SLOT_OBJECT);
    let registers = state.registers.as_mut_ptr();
    assert_eq!(
        construct_tree_at(&mut state, registers, 2, 0, 1, 1, 3),
        HELPER_SUCCESS
    );
    assert_eq!([tag(&state, 0), tag(&state, 1)], [SLOT_OBJECT, SLOT_UNINIT]);
    assert_eq!(
        take_value(&mut state, 0),
        "Struct { id: StructId(79), fields: [Struct { id: StructId(77), fields: [Int(6)] }] }"
    );
    assert!(state.owns_nothing());
}

#[test]
fn construct_tree_at_refuses_bad_registers_schemas_and_tags_unchanged() {
    let mut state = state(2);
    state.write(1, NativeValue::Int(7));
    let before = state.registers.clone();
    for (dst, start, count, schema) in [
        (0, u32::MAX, 1, 0),
        (2, 1, 1, 0),
        (0, 1, 2, 0),
        (0, 1, 1, 9),
        (0, 0, 2, 0),
        (0, 1, 1, 3),
    ] {
        let registers = state.registers.as_mut_ptr();
        assert_eq!(
            construct_tree_at(&mut state, registers, 2, dst, start, count, schema),
            HELPER_FALLBACK
        );
        assert_eq!(state.registers, before);
    }

    state.materialize_elided_allocations = true;
    let registers = state.registers.as_mut_ptr();
    assert_eq!(
        construct_tree_at(&mut state, registers, 2, 0, 1, 1, 3),
        HELPER_FALLBACK
    );
    assert_eq!(state.registers, before);
    state.registers[..2].copy_from_slice(&[123, SLOT_OBJECT]);
    let before = state.registers.clone();
    let registers = state.registers.as_mut_ptr();
    assert_eq!(
        construct_tree_at(&mut state, registers, 2, 0, 1, 1, 0),
        HELPER_FALLBACK
    );
    assert_eq!(state.registers, before);
    assert!(state.objects.is_empty());
}

/// `construct_struct` packs a fieldless struct, wraps a packed field in place,
/// stores a struct a schema describes as a tree, and builds any other struct,
/// or any struct while allocations are materialized, as a guest value.
#[test]
fn construct_struct_packs_wraps_stores_or_builds_its_struct() {
    let mut state = state(3);
    assert_eq!(construct_struct(&mut state, 0, 0, 0, BOX.0), HELPER_SUCCESS);
    assert_eq!(tag(&state, 0), SLOT_PACKED_OBJECT);
    assert_eq!(
        construct_struct(&mut state, 1, 0, 1, WRAPPER.0),
        HELPER_SUCCESS
    );
    assert_eq!(
        [tag(&state, 0), tag(&state, 1)],
        [SLOT_UNINIT, SLOT_PACKED_OBJECT]
    );
    assert_eq!(
        take_value(&mut state, 1),
        "Struct { id: StructId(78), fields: [Struct { id: StructId(77), fields: [] }] }"
    );

    state.write(0, NativeValue::Int(7));
    assert_eq!(construct_struct(&mut state, 1, 0, 1, BOX.0), HELPER_SUCCESS);
    assert_eq!(
        [tag(&state, 0), tag(&state, 1)],
        [SLOT_UNINIT, SLOT_TREE_OBJECT]
    );
    assert_eq!(
        take_value(&mut state, 1),
        "Struct { id: StructId(77), fields: [Int(7)] }"
    );

    state.write(0, NativeValue::Int(1));
    state.write(1, NativeValue::Bool(true));
    assert_eq!(
        construct_struct(&mut state, 2, 0, 2, PAIR.0),
        HELPER_SUCCESS
    );
    assert_eq!(tag(&state, 2), SLOT_OBJECT);
    assert_eq!(
        construct_struct(&mut state, 0, 2, 1, PAIR.0),
        HELPER_SUCCESS
    );
    assert_eq!(tag(&state, 2), SLOT_UNINIT);
    assert_eq!(
        take_value(&mut state, 0),
        "Struct { id: StructId(80), fields: [Struct { id: StructId(80), fields: [Int(1), Bool(true)] }] }"
    );

    state.materialize_elided_allocations = true;
    state.write(0, NativeValue::Int(7));
    assert_eq!(construct_struct(&mut state, 1, 0, 1, BOX.0), HELPER_SUCCESS);
    assert_eq!(tag(&state, 1), SLOT_OBJECT);
    assert_eq!(
        take_value(&mut state, 1),
        "Struct { id: StructId(77), fields: [Int(7)] }"
    );
    assert!(state.owns_nothing());
}

/// `construct_enum` packs a fieldless variant, wraps a packed field in place,
/// stores a variant a schema describes as a tree, and builds any other
/// variant, or any variant while allocations are materialized, as a guest
/// value.
#[test]
fn construct_enum_packs_wraps_stores_or_builds_its_variant() {
    let mut state = state(3);
    assert_eq!(
        construct_enum(&mut state, 0, 0, 0, CHOICE.0, 1),
        HELPER_SUCCESS
    );
    assert_eq!(tag(&state, 0), SLOT_PACKED_OBJECT);
    assert_eq!(
        construct_enum(&mut state, 1, 0, 1, CHOICE.0, 0),
        HELPER_SUCCESS
    );
    assert_eq!(
        [tag(&state, 0), tag(&state, 1)],
        [SLOT_UNINIT, SLOT_PACKED_OBJECT]
    );
    assert_eq!(
        take_value(&mut state, 1),
        "Enum { id: EnumId(5), variant: 0, payload: [Enum { id: EnumId(5), variant: 1, payload: [] }] }"
    );

    state.write(0, NativeValue::Int(7));
    assert_eq!(
        construct_enum(&mut state, 1, 0, 1, CHOICE.0, 0),
        HELPER_SUCCESS
    );
    assert_eq!(
        [tag(&state, 0), tag(&state, 1)],
        [SLOT_UNINIT, SLOT_TREE_OBJECT]
    );
    assert_eq!(
        take_value(&mut state, 1),
        "Enum { id: EnumId(5), variant: 0, payload: [Int(7)] }"
    );

    state.write(0, NativeValue::Int(1));
    state.write(1, NativeValue::Bool(true));
    assert_eq!(
        construct_enum(&mut state, 2, 0, 2, CHOICE.0, 3),
        HELPER_SUCCESS
    );
    assert_eq!(tag(&state, 2), SLOT_OBJECT);
    assert_eq!(
        construct_enum(&mut state, 0, 2, 1, CHOICE.0, 4),
        HELPER_SUCCESS
    );
    assert_eq!(tag(&state, 2), SLOT_UNINIT);
    assert_eq!(
        take_value(&mut state, 0),
        "Enum { id: EnumId(5), variant: 4, payload: [Enum { id: EnumId(5), variant: 3, payload: [Int(1), Bool(true)] }] }"
    );

    state.materialize_elided_allocations = true;
    state.write(0, NativeValue::Int(7));
    assert_eq!(
        construct_enum(&mut state, 1, 0, 1, CHOICE.0, 0),
        HELPER_SUCCESS
    );
    assert_eq!(tag(&state, 1), SLOT_OBJECT);
    assert_eq!(
        take_value(&mut state, 1),
        "Enum { id: EnumId(5), variant: 0, payload: [Int(7)] }"
    );
    assert!(state.owns_nothing());
}

#[test]
fn construct_struct_and_construct_enum_refuse_bad_registers_unchanged() {
    let mut state = state(3);
    assert_eq!(construct_struct(&mut state, 0, 0, 0, BOX.0), HELPER_SUCCESS);
    assert!(state.write_borrowed(2, 0));
    let before = state.registers.clone();
    for (dst, start, count) in [(0, u32::MAX, 1), (3, 0, 1), (0, 2, 2), (0, 1, 1), (0, 2, 1)] {
        assert_eq!(
            construct_struct(&mut state, dst, start, count, PAIR.0),
            HELPER_FALLBACK
        );
        assert_eq!(
            construct_enum(&mut state, dst, start, count, CHOICE.0, 0),
            HELPER_FALLBACK
        );
        assert_eq!(state.registers, before);
    }
}

/// `construct_aggregate_pair` wraps a packed source twice in place and any
/// other source as a guest value, clearing the two intermediate registers.
#[test]
fn construct_aggregate_pair_wraps_its_source_twice() {
    let mut state = state(4);
    assert_eq!(construct_struct(&mut state, 0, 0, 0, BOX.0), HELPER_SUCCESS);
    state.write(1, NativeValue::Int(1));
    state.write(2, NativeValue::Int(2));
    assert_eq!(
        construct_aggregate_pair(&mut state, 3, 0, 1, 2, 0, WRAPPER.0, 0, 1, CHOICE.0, 0),
        HELPER_SUCCESS
    );
    assert_eq!(
        [0, 1, 2, 3].map(|reg| tag(&state, reg)),
        [SLOT_UNINIT, SLOT_UNINIT, SLOT_UNINIT, SLOT_PACKED_OBJECT]
    );
    assert_eq!(
        take_value(&mut state, 3),
        "Enum { id: EnumId(5), variant: 0, payload: [Struct { id: StructId(78), fields: [Struct { id: StructId(77), fields: [] }] }] }"
    );

    state.write(0, NativeValue::Int(7));
    assert_eq!(
        construct_aggregate_pair(&mut state, 3, 0, 1, 2, 0, WRAPPER.0, 0, 1, CHOICE.0, 0),
        HELPER_SUCCESS
    );
    assert_eq!([tag(&state, 0), tag(&state, 3)], [SLOT_UNINIT, SLOT_OBJECT]);
    assert_eq!(
        take_value(&mut state, 3),
        "Enum { id: EnumId(5), variant: 0, payload: [Struct { id: StructId(78), fields: [Int(7)] }] }"
    );

    state.write(0, NativeValue::Int(1));
    state.write(1, NativeValue::Bool(true));
    assert_eq!(
        construct_struct(&mut state, 2, 0, 2, PAIR.0),
        HELPER_SUCCESS
    );
    assert_eq!(
        construct_aggregate_pair(&mut state, 3, 2, 0, 1, 1, CHOICE.0, 2, 0, WRAPPER.0, 0),
        HELPER_SUCCESS
    );
    assert_eq!(tag(&state, 2), SLOT_UNINIT);
    assert_eq!(
        take_value(&mut state, 3),
        "Struct { id: StructId(78), fields: [Enum { id: EnumId(5), variant: 2, payload: [Struct { id: StructId(80), fields: [Int(1), Bool(true)] }] }] }"
    );
    assert!(state.owns_nothing());
}

#[test]
fn construct_aggregate_pair_refuses_bad_registers_and_kinds_unchanged() {
    let mut state = state(4);
    state.write(0, NativeValue::Int(7));
    let before = state.registers.clone();
    for ([dst, src, first_dst, intermediate], [first, second]) in [
        ([4, 0, 1, 2], [0, 1]),
        ([3, 4, 1, 2], [0, 1]),
        ([3, 0, 4, 2], [0, 1]),
        ([3, 0, 1, 4], [0, 1]),
        ([3, 0, 1, 2], [2, 1]),
        ([3, 0, 1, 2], [0, 2]),
        ([3, 1, 0, 2], [0, 1]),
    ] {
        assert_eq!(
            construct_aggregate_pair(
                &mut state,
                dst,
                src,
                first_dst,
                intermediate,
                first,
                WRAPPER.0,
                0,
                second,
                CHOICE.0,
                0,
            ),
            HELPER_FALLBACK
        );
        assert_eq!(state.registers, before);
    }
}

/// `construct_project_struct` moves out the projected field of a struct it
/// never keeps, building and dropping the struct only while allocations are
/// materialized, and clears every other register it names.
#[test]
fn construct_project_struct_moves_the_projected_field() {
    for materialized in [false, true] {
        let mut state = state(6);
        state.materialize_elided_allocations = materialized;
        for reg in 1..3 {
            state.write(reg, NativeValue::Unit);
        }
        state.write(4, NativeValue::Int(1));
        state.write(5, NativeValue::Bool(true));
        assert_eq!(
            construct_project_struct(&mut state, 0, 1, 2, 4, 2, PAIR.0, 1),
            HELPER_SUCCESS
        );
        assert_eq!(state.read(0), Some(NativeValue::Bool(true)));
        assert!((1..6).all(|reg| tag(&state, reg) == SLOT_UNINIT));
        assert!(state.owns_nothing());
    }
}

#[test]
fn construct_project_struct_refuses_bad_registers_and_fields_unchanged() {
    let mut state = state(6);
    state.write(4, NativeValue::Int(1));
    assert_eq!(construct_struct(&mut state, 5, 0, 0, BOX.0), HELPER_SUCCESS);
    let before = state.registers.clone();
    for ([project, construct, local], start, count, field) in [
        ([0, 1, 2], u32::MAX, 1, 0),
        ([6, 1, 2], 4, 1, 0),
        ([0, 6, 2], 4, 1, 0),
        ([0, 1, 6], 4, 1, 0),
        ([0, 1, 2], 5, 2, 0),
        ([0, 1, 2], 4, 1, 1),
        ([0, 1, 2], 3, 2, 1),
        ([0, 1, 2], 4, 2, 0),
    ] {
        assert_eq!(
            construct_project_struct(
                &mut state, project, construct, local, start, count, PAIR.0, field,
            ),
            HELPER_FALLBACK
        );
        assert_eq!(state.registers, before);
    }
}

/// Selection and an explicit release retire the structural residue.
#[test]
fn select_and_release_takes_tree_and_object_fields() {
    let mut state = state(3);
    state.write(0, NativeValue::Int(7));
    let registers = state.registers.as_mut_ptr();
    assert_eq!(
        construct_tree_at(&mut state, registers, 3, 1, 0, 1, 2),
        HELPER_SUCCESS
    );
    assert_eq!(select_and_release(&mut state, 2, 1, 0), HELPER_SUCCESS);
    assert_eq!(
        [tag(&state, 1), tag(&state, 2)],
        [SLOT_UNINIT, SLOT_TREE_OBJECT]
    );
    assert_eq!(select_and_release(&mut state, 0, 2, 0), HELPER_SUCCESS);
    assert_eq!(state.read(0), Some(NativeValue::Int(7)));
    assert_eq!(tag(&state, 2), SLOT_UNINIT);

    let pair = || {
        structure(
            PAIR,
            vec![GuestValue::Int(1), structure(BOX, vec![GuestValue::Int(2)])],
        )
    };
    state.write_object(1, pair());
    assert_eq!(select_and_release(&mut state, 0, 1, 0), HELPER_SUCCESS);
    assert_eq!(state.read(0), Some(NativeValue::Int(1)));
    assert_eq!(tag(&state, 1), SLOT_UNINIT);
    state.write_object(1, pair());
    assert_eq!(select_and_release(&mut state, 0, 1, 1), HELPER_SUCCESS);
    assert_eq!(tag(&state, 0), SLOT_OBJECT);
    assert_eq!(
        take_value(&mut state, 0),
        "Struct { id: StructId(77), fields: [Int(2)] }"
    );

    assert_eq!(construct_struct(&mut state, 1, 0, 0, BOX.0), HELPER_SUCCESS);
    assert_eq!(
        construct_struct(&mut state, 2, 1, 1, WRAPPER.0),
        HELPER_SUCCESS
    );
    assert_eq!(select_and_release(&mut state, 0, 2, 0), HELPER_SUCCESS);
    assert_eq!(
        [tag(&state, 0), tag(&state, 2)],
        [SLOT_SHARED_PACKED_OBJECT, SLOT_UNINIT]
    );
    assert_eq!(
        take_value(&mut state, 0),
        "Struct { id: StructId(77), fields: [] }"
    );

    state.write_native_object(
        1,
        NativeObject::OptionalInt {
            id: CHOICE,
            value: Some(5),
        },
    );
    assert_eq!(select_and_release(&mut state, 0, 1, 0), HELPER_SUCCESS);
    assert_eq!(state.read(0), Some(NativeValue::Int(5)));
    assert!(state.owns_nothing());
}

#[test]
fn select_and_release_refuses_missing_fields_and_objects_unchanged() {
    let mut state = state(5);
    state.write(0, NativeValue::Int(7));
    assert_eq!(construct_struct(&mut state, 1, 0, 1, BOX.0), HELPER_SUCCESS);
    state.write(0, NativeValue::Int(3));
    state.registers[4..6].copy_from_slice(&[TreeAggregate::encode_handle(0, 9), SLOT_TREE_OBJECT]);
    assert_eq!(list_new(&mut state, 3), HELPER_SUCCESS);
    let before = state.registers.clone();
    for (dst, src, field) in [
        (5, 1, 0),
        (4, 5, 0),
        (4, 1, 1),
        (4, 2, 0),
        (4, 0, 0),
        (4, 3, 0),
    ] {
        assert_eq!(
            select_and_release(&mut state, dst, src, field),
            HELPER_FALLBACK
        );
        assert_eq!(state.registers, before);
    }

    state.write_object(0, structure(PAIR, vec![GuestValue::Int(1)]));
    assert_eq!(construct_struct(&mut state, 1, 0, 0, BOX.0), HELPER_SUCCESS);
    state.write_native_object(
        2,
        NativeObject::OptionalInt {
            id: CHOICE,
            value: None,
        },
    );
    stale(&mut state, 3);
    let before = state.registers.clone();
    for (src, field) in [(0, 1), (1, 0), (2, 0), (3, 0)] {
        assert_eq!(
            select_and_release(&mut state, 4, src, field),
            HELPER_FALLBACK
        );
        assert_eq!(state.registers, before);
    }
}

/// `list_push` appends an Int to an Int list in place, gathers compact tasks
/// into a task list, and appends any other owned value to a guest list,
/// moving the list into the write-back register.
#[test]
fn list_push_appends_ints_tasks_and_other_values() {
    let mut state = state(4);
    assert_eq!(list_new(&mut state, 0), HELPER_SUCCESS);
    state.write(1, NativeValue::Int(7));
    assert_eq!(list_push(&mut state, 2, 0, 1, 3), HELPER_SUCCESS);
    assert_eq!(state.read(2), Some(NativeValue::Unit));
    assert_eq!(
        [0, 1, 3].map(|reg| tag(&state, reg)),
        [SLOT_UNINIT, SLOT_UNINIT, SLOT_INT_LIST_OBJECT]
    );
    let Some(GuestValue::List(ints)) = state.take_owned(3) else {
        panic!("the Int list")
    };
    assert_eq!(format!("{:?}", ints.as_slice()), "[Int(7)]");

    assert_eq!(list_new(&mut state, 0), HELPER_SUCCESS);
    for result in [3, 4] {
        let task = NativeScalarTask::new(state.task_arena());
        task.set_done(NativeValue::Int(result));
        state.write_native_object(1, NativeObject::ScalarTask(task));
        assert_eq!(list_push(&mut state, 2, 0, 1, 0), HELPER_SUCCESS);
        assert_eq!(tag(&state, 1), SLOT_UNINIT);
    }
    let handle = state.object_handle(0).expect("the task list");
    assert!(matches!(
        &state.objects[handle],
        Some(NativeObject::TaskList(tasks)) if tasks.len() == 2
    ));

    for id in [BOX, PAIR] {
        state.write_object(1, structure(id, Vec::new()));
        assert_eq!(list_push(&mut state, 2, 0, 1, 0), HELPER_SUCCESS);
        assert_eq!([tag(&state, 0), tag(&state, 1)], [SLOT_OBJECT, SLOT_UNINIT]);
    }
    let Some(GuestValue::List(values)) = state.take_owned(0) else {
        panic!("the guest list")
    };
    assert_eq!(
        format!("{:?}", values.as_slice()),
        "[Task(RefCell { value: Done(Int(3)) }), Task(RefCell { value: Done(Int(4)) }), \
         Struct { id: StructId(77), fields: [] }, Struct { id: StructId(80), fields: [] }]"
    );
    assert!(state.owns_nothing());
}

#[test]
fn list_push_refuses_bad_registers_lists_and_values_unchanged() {
    let mut state = state(6);
    assert_eq!(list_new(&mut state, 0), HELPER_SUCCESS);
    state.write(1, NativeValue::Int(7));
    state.write(2, NativeValue::Bool(true));
    assert!(state.write_borrowed(3, 0));
    assert_eq!(map_new(&mut state, 4), HELPER_SUCCESS);
    stale(&mut state, 5);
    let before = state.registers.clone();
    for (dst, list, value, writeback) in [
        (6, 0, 1, 0),
        (2, 6, 1, 0),
        (2, 0, 6, 0),
        (2, 0, 1, 6),
        (2, 1, 1, 1),
        (2, 3, 1, 3),
        (2, 0, 2, 0),
        (2, 5, 4, 5),
        (2, 4, 0, 4),
        (2, 0, 5, 0),
        (2, 5, 1, 5),
        (2, 4, 1, 4),
    ] {
        assert_eq!(
            list_push(&mut state, dst, list, value, writeback),
            HELPER_FALLBACK
        );
        assert_eq!(state.registers, before);
    }

    assert_eq!(list_push(&mut state, 2, 0, 1, 0), HELPER_SUCCESS);
    let before = state.registers.clone();
    assert_eq!(list_push(&mut state, 2, 0, 4, 0), HELPER_FALLBACK);
    assert_eq!(state.registers, before);
}

/// No compiled push names one register as both its list and its value; a
/// push that does falls back once it has taken the list as the value.
#[test]
fn a_push_of_a_list_into_itself_falls_back() {
    let mut state = state(2);
    assert_eq!(list_new(&mut state, 0), HELPER_SUCCESS);
    assert_eq!(list_push(&mut state, 1, 0, 0, 0), HELPER_FALLBACK);
    assert_eq!(tag(&state, 0), SLOT_UNINIT);
    assert!(state.owns_nothing());
}

/// `clone_object` copies a scalar or a tree handle, and clones an object,
/// marking an Int list the two registers now share as shared in both.
#[test]
fn clone_object_copies_scalars_trees_and_objects() {
    let mut state = state(4);
    state.write(0, NativeValue::Int(7));
    assert_eq!(clone_object(&mut state, 1, 0), HELPER_SUCCESS);
    assert_eq!(
        [state.read(0), state.read(1)],
        [Some(NativeValue::Int(7)); 2]
    );
    assert_eq!(construct_struct(&mut state, 1, 0, 1, BOX.0), HELPER_SUCCESS);
    assert_eq!(clone_object(&mut state, 2, 1), HELPER_SUCCESS);
    assert_eq!(state.registers[2..4], state.registers[4..6]);
    assert_eq!(tag(&state, 2), SLOT_TREE_OBJECT);

    state.write_object(0, list(vec![GuestValue::Int(5)]));
    assert_eq!(tag(&state, 0), SLOT_INT_LIST_OBJECT);
    assert_eq!(clone_object(&mut state, 3, 0), HELPER_SUCCESS);
    assert_eq!(
        [tag(&state, 0), tag(&state, 3)],
        [SLOT_SHARED_INT_LIST_OBJECT; 2]
    );

    state.write_object(1, structure(PAIR, vec![GuestValue::Int(1)]));
    assert_eq!(clone_object(&mut state, 2, 1), HELPER_SUCCESS);
    assert_eq!([tag(&state, 1), tag(&state, 2)], [SLOT_OBJECT; 2]);
    for reg in [1, 2] {
        assert_eq!(
            take_value(&mut state, reg),
            "Struct { id: StructId(80), fields: [Int(1)] }"
        );
    }
}

#[test]
fn clone_object_refuses_bad_registers_and_missing_objects_unchanged() {
    let mut state = state(2);
    stale(&mut state, 1);
    let before = state.registers.clone();
    for (dst, src) in [(2, 1), (0, 2), (1, 0), (0, 1)] {
        assert_eq!(clone_object(&mut state, dst, src), HELPER_FALLBACK);
        assert_eq!(state.registers, before);
    }
}

/// `list_read` preserves the source and any borrow while selecting a scalar.
#[test]
fn list_read_reads_an_element_of_an_owned_or_borrowed_list() {
    let mut state = state(4);
    let ints = || list(vec![GuestValue::Int(5), GuestValue::Int(6)]);
    state.write(1, NativeValue::Int(1));
    state.write_object(0, ints());
    assert_eq!(list_read(&mut state, 2, 0, 1), HELPER_SUCCESS);
    assert_eq!(state.read(2), Some(NativeValue::Int(6)));
    assert_eq!(tag(&state, 0), SLOT_INT_LIST_OBJECT);

    state.write_object(0, list(vec![GuestValue::Bool(true), GuestValue::Int(4)]));
    assert_eq!(tag(&state, 0), SLOT_OBJECT);
    assert_eq!(list_read(&mut state, 2, 0, 1), HELPER_SUCCESS);
    assert_eq!(state.read(2), Some(NativeValue::Int(4)));
    assert_eq!(tag(&state, 0), SLOT_OBJECT);

    state.write_object(0, ints());
    assert!(state.write_borrowed(3, 0));
    assert_eq!(list_read(&mut state, 2, 3, 1), HELPER_SUCCESS);
    assert_eq!(state.read(2), Some(NativeValue::Int(6)));
    assert_eq!(
        [tag(&state, 3), tag(&state, 0)],
        [SLOT_INT_LIST_BORROWED, SLOT_INT_LIST_OBJECT]
    );
}

#[test]
fn fused_list_read_retires_only_after_success() {
    let mut state = state(3);
    state.write_object(0, list(vec![GuestValue::Int(5)]));
    state.write(1, NativeValue::Int(9));
    let before = state.registers.clone();
    // SAFETY: this live state is exclusively borrowed for each call.
    unsafe {
        assert_eq!(
            super::list_read(std::ptr::from_mut(&mut state), 2, 0, 1, 1),
            HELPER_FALLBACK
        );
        assert_eq!(state.registers, before);
        assert_eq!(
            super::list_read(std::ptr::from_mut(&mut state), 2, 0, 1, 2),
            HELPER_FALLBACK
        );
        assert_eq!(state.registers, before);
        state.write(1, NativeValue::Int(0));
        assert_eq!(
            super::list_read(std::ptr::from_mut(&mut state), 2, 0, 1, 1),
            HELPER_SUCCESS
        );
    }
    assert_eq!(state.read(2), Some(NativeValue::Int(5)));
    assert_eq!(tag(&state, 0), SLOT_UNINIT);
}

#[test]
fn list_read_refuses_bad_registers_indices_and_elements_unchanged() {
    let mut state = state(8);
    state.write_object(0, list(vec![GuestValue::Int(5)]));
    state.write(1, NativeValue::Int(0));
    state.write(2, NativeValue::Int(-1));
    state.write(3, NativeValue::Bool(false));
    state.write(4, NativeValue::Int(1));
    state.write_object(5, list(vec![structure(BOX, Vec::new())]));
    assert_eq!(map_new(&mut state, 6), HELPER_SUCCESS);
    stale(&mut state, 7);
    let before = state.registers.clone();
    for (dst, src, index) in [
        (8, 0, 1),
        (1, 8, 1),
        (1, 0, 8),
        (1, 0, 3),
        (1, 0, 2),
        (1, 1, 1),
        (1, 7, 1),
        (1, 0, 4),
        (1, 5, 1),
        (1, 6, 1),
    ] {
        assert_eq!(list_read(&mut state, dst, src, index), HELPER_FALLBACK);
        assert_eq!(state.registers, before);
    }
}

/// `list_write` writes an Int element of an owned Int or guest list in place.
#[test]
fn list_write_writes_an_element_in_place() {
    let mut state = state(3);
    state.write(1, NativeValue::Int(1));
    for (values, written) in [
        (
            vec![GuestValue::Int(5), GuestValue::Int(6)],
            "[Int(5), Int(9)]",
        ),
        (
            vec![GuestValue::Bool(true), GuestValue::Int(6)],
            "[Bool(true), Int(9)]",
        ),
    ] {
        state.write_object(0, list(values));
        state.write(2, NativeValue::Int(9));
        assert_eq!(list_write(&mut state, 0, 1, 2), HELPER_SUCCESS);
        assert_eq!(
            [state.read(1), state.read(2)],
            [Some(NativeValue::Int(1)), None]
        );
        let Some(GuestValue::List(values)) = state.take_owned(0) else {
            panic!("the written list")
        };
        assert_eq!(format!("{:?}", values.as_slice()), written);
    }
}

#[test]
fn list_write_refuses_bad_registers_indices_values_and_lists_unchanged() {
    let mut state = state(9);
    state.write_object(0, list(vec![GuestValue::Int(5)]));
    state.write(1, NativeValue::Int(0));
    state.write(2, NativeValue::Int(-1));
    state.write(3, NativeValue::Bool(false));
    state.write(4, NativeValue::Int(1));
    state.write_object(5, list(vec![GuestValue::Bool(true)]));
    assert!(state.write_borrowed(6, 0));
    assert_eq!(map_new(&mut state, 7), HELPER_SUCCESS);
    stale(&mut state, 8);
    let before = state.registers.clone();
    for (root, index, value) in [
        (9, 1, 4),
        (0, 9, 4),
        (0, 1, 9),
        (0, 3, 4),
        (0, 1, 3),
        (0, 2, 4),
        (1, 1, 4),
        (6, 1, 4),
        (8, 1, 4),
        (0, 4, 4),
        (5, 4, 4),
        (7, 1, 4),
    ] {
        assert_eq!(list_write(&mut state, root, index, value), HELPER_FALLBACK);
        assert_eq!(state.registers, before);
    }
}

#[test]
fn list_new_and_map_new_write_an_empty_collection_in_range() {
    let mut state = state(2);
    assert_eq!(list_new(&mut state, 0), HELPER_SUCCESS);
    assert_eq!(map_new(&mut state, 1), HELPER_SUCCESS);
    assert_eq!(
        [tag(&state, 0), tag(&state, 1)],
        [SLOT_INT_LIST_OBJECT, SLOT_INT_MAP_OBJECT]
    );
    let before = state.registers.clone();
    assert_eq!(list_new(&mut state, 2), HELPER_FALLBACK);
    assert_eq!(map_new(&mut state, 2), HELPER_FALLBACK);
    assert_eq!(state.registers, before);
}

/// `map_write` writes an Int entry of an owned Int map in place, and
/// `map_read` preserves the map and reads an entry into an option; the option is
/// compact unless allocations are materialized.
#[test]
fn map_write_and_map_read_write_and_read_an_entry() {
    for materialized in [false, true] {
        let mut state = state(4);
        state.materialize_elided_allocations = materialized;
        state.write(1, NativeValue::Int(3));
        for (key, read) in [
            (3, "Enum { id: EnumId(5), variant: 0, payload: [Int(30)] }"),
            (4, "Enum { id: EnumId(5), variant: 1, payload: [] }"),
        ] {
            assert_eq!(map_new(&mut state, 0), HELPER_SUCCESS);
            state.write(2, NativeValue::Int(30));
            assert_eq!(map_write(&mut state, 0, 1, 2, 4), HELPER_SUCCESS);
            assert_eq!(
                [tag(&state, 0), tag(&state, 2)],
                [SLOT_INT_MAP_OBJECT, SLOT_UNINIT]
            );
            state.write(2, NativeValue::Int(key));
            assert_eq!(map_read(&mut state, 3, 0, 2, CHOICE.0), HELPER_SUCCESS);
            assert_eq!(tag(&state, 0), SLOT_INT_MAP_OBJECT);
            let handle = state.object_handle(3).expect("the option");
            let compact = matches!(
                &state.objects[handle],
                Some(NativeObject::OptionalInt { .. })
            );
            assert_eq!(compact, !materialized);
            assert_eq!(take_value(&mut state, 3), read);
        }
        state.clear_register(0);
        assert!(state.owns_nothing());
    }
}

#[test]
fn map_write_and_map_read_refuse_bad_registers_keys_and_maps_unchanged() {
    let mut state = state(7);
    assert_eq!(map_new(&mut state, 0), HELPER_SUCCESS);
    state.write(1, NativeValue::Int(3));
    state.write(2, NativeValue::Bool(false));
    assert!(state.write_borrowed(3, 0));
    assert_eq!(list_new(&mut state, 4), HELPER_SUCCESS);
    stale(&mut state, 5);
    let before = state.registers.clone();
    for (root, key, value) in [
        (7, 1, 1),
        (0, 7, 1),
        (0, 1, 7),
        (0, 2, 1),
        (0, 1, 2),
        (1, 1, 1),
        (3, 1, 1),
        (5, 1, 1),
        (4, 1, 1),
    ] {
        assert_eq!(map_write(&mut state, root, key, value, 4), HELPER_FALLBACK);
        assert_eq!(state.registers, before);
    }
    for (dst, src, key) in [
        (7, 0, 1),
        (6, 7, 1),
        (6, 0, 7),
        (6, 0, 2),
        (6, 1, 1),
        (6, 5, 1),
        (6, 4, 1),
    ] {
        assert_eq!(
            map_read(&mut state, dst, src, key, CHOICE.0),
            HELPER_FALLBACK
        );
        assert_eq!(state.registers, before);
    }
    assert_eq!(map_read(&mut state, 6, 3, 1, CHOICE.0), HELPER_SUCCESS);
    assert_eq!(&state.registers[..12], &before[..12]);
    assert_eq!(
        take_value(&mut state, 6),
        "Enum { id: EnumId(5), variant: 1, payload: [] }"
    );
}

/// `is_variant` compares the variant of an owned or borrowed tree, or of a
/// packed, guest or optional enum, without consuming it; while allocations
/// are materialized it reads the object through a clone.
#[test]
fn is_variant_compares_tree_and_object_variants() {
    let mut state = state(3);
    state.write(0, NativeValue::Int(7));
    assert_eq!(
        construct_enum(&mut state, 1, 0, 1, CHOICE.0, 0),
        HELPER_SUCCESS
    );
    assert!(state.write_borrowed(2, 1));
    for (src, variant, matched) in [(1, 0, true), (1, 1, false), (2, 0, true)] {
        assert_eq!(
            is_variant(&mut state, 0, src, CHOICE.0, variant),
            HELPER_SUCCESS
        );
        assert_eq!(state.read(0), Some(NativeValue::Bool(matched)));
    }
    assert_eq!(
        [tag(&state, 1), tag(&state, 2)],
        [SLOT_TREE_OBJECT, SLOT_TREE_BORROWED]
    );

    for (object, variant) in [
        (
            NativeObject::Packed(PackedAggregate::new(PackedKind::Enum(CHOICE, 1))),
            1,
        ),
        (
            NativeObject::Guest(GuestValue::Enum {
                id: CHOICE,
                variant: 2,
                payload: Heap::new(vec![GuestValue::Int(1), GuestValue::Int(2)]),
            }),
            2,
        ),
        (
            NativeObject::OptionalInt {
                id: CHOICE,
                value: None,
            },
            1,
        ),
    ] {
        for materialized in [false, true] {
            state.materialize_elided_allocations = materialized;
            state.write_native_object(1, object.clone());
            for (id, matched) in [(CHOICE, true), (EnumId(6), false)] {
                assert_eq!(is_variant(&mut state, 0, 1, id.0, variant), HELPER_SUCCESS);
                assert_eq!(state.read(0), Some(NativeValue::Bool(matched)));
            }
            assert!(state.owned(1));
        }
    }
}

#[test]
fn is_variant_refuses_bad_registers_schemas_and_values_that_are_no_enum_unchanged() {
    let mut state = state(7);
    state.write(0, NativeValue::Int(7));
    assert_eq!(construct_struct(&mut state, 1, 0, 1, BOX.0), HELPER_SUCCESS);
    state.registers[4..6].copy_from_slice(&[TreeAggregate::encode_handle(0, 9), SLOT_TREE_OBJECT]);
    state.write_object(3, structure(PAIR, Vec::new()));
    assert_eq!(construct_struct(&mut state, 4, 0, 0, BOX.0), HELPER_SUCCESS);
    stale(&mut state, 5);
    let before = state.registers.clone();
    for (dst, src) in [
        (7, 1),
        (6, 7),
        (6, 1),
        (6, 2),
        (6, 0),
        (6, 3),
        (6, 4),
        (6, 5),
    ] {
        assert_eq!(
            is_variant(&mut state, dst, src, CHOICE.0, 0),
            HELPER_FALLBACK
        );
        assert_eq!(state.registers, before);
    }
}

#[test]
fn release_object_clears_any_register_but_an_opaque_one() {
    let mut state = state(3);
    assert_eq!(list_new(&mut state, 0), HELPER_SUCCESS);
    state.write(1, NativeValue::Int(7));
    for reg in 0..3 {
        assert_eq!(release_object(&mut state, reg), HELPER_SUCCESS);
        assert_eq!(tag(&state, reg), SLOT_UNINIT);
    }
    assert!(state.owns_nothing());

    state.mark_opaque(0);
    let before = state.registers.clone();
    assert_eq!(release_object(&mut state, 0), HELPER_FALLBACK);
    assert_eq!(release_object(&mut state, 3), HELPER_FALLBACK);
    assert_eq!(state.registers, before);
}

/// `construct_closure` captures the registers its plan names, moving out the
/// ones the plan moves.
#[test]
fn construct_closure_captures_the_registers_its_plan_names() {
    let mut state = state(3);
    state.closure_plans = Rc::new(HashMap::from([(
        (1, 0),
        plan(vec![
            (1, true, ScalarKind::Int),
            (2, false, ScalarKind::Bool),
        ]),
    )]));
    state.write(1, NativeValue::Int(7));
    state.write(2, NativeValue::Bool(true));
    assert_eq!(construct_closure(&mut state, 0, 1, 0), HELPER_SUCCESS);
    assert_eq!([tag(&state, 0), tag(&state, 1)], [SLOT_OBJECT, SLOT_UNINIT]);
    assert_eq!(state.read(2), Some(NativeValue::Bool(true)));
    let Some(NativeObject::ScalarClosure(closure)) = state.take_native_object(0) else {
        panic!("a scalar closure")
    };
    assert_eq!(closure.plan.body, BodyId(1));
    assert_eq!(
        closure.captures,
        [NativeValue::Int(7), NativeValue::Bool(true)]
    );
}

#[test]
fn construct_closure_refuses_a_missing_plan_or_capture_unchanged() {
    let mut state = state(3);
    state.closure_plans = Rc::new(HashMap::from([(
        (1, 0),
        plan(vec![(1, false, ScalarKind::Int)]),
    )]));
    let before = state.registers.clone();
    for (dst, body, captures) in [(3, 1, 0), (0, 2, 0), (0, 1, 1), (0, 1, 0)] {
        assert_eq!(
            construct_closure(&mut state, dst, body, captures),
            HELPER_FALLBACK
        );
        assert_eq!(state.registers, before);
    }

    state.write(1, NativeValue::Int(7));
    state.materialize_elided_allocations = true;
    let before = state.registers.clone();
    assert_eq!(construct_closure(&mut state, 0, 1, 0), HELPER_FALLBACK);
    assert_eq!(state.registers, before);
}

/// `iter_len` measures a guest list, an Int list or a task list, owned or
/// borrowed.
#[test]
fn iter_len_measures_every_list_form() {
    let mut state = state(3);
    let mut tasks = NativeTaskList::from_empty(NativeIntList::new()).expect("an empty unique list");
    assert!(tasks.push(NativeScalarTask::new(state.task_arena())));
    for (object, len) in [
        (NativeObject::from_value(list(vec![GuestValue::Unit; 3])), 3),
        (
            NativeObject::from_value(list(vec![GuestValue::Int(1), GuestValue::Int(2)])),
            2,
        ),
        (NativeObject::TaskList(tasks), 1),
    ] {
        state.write_native_object(1, object);
        assert!(state.write_borrowed(2, 1));
        for src in [1, 2] {
            assert_eq!(iter_len(&mut state, 0, src), HELPER_SUCCESS);
            assert_eq!(state.read(0), Some(NativeValue::Int(len)));
        }
    }
}

/// `iter_elem` reads an element of a guest list, an Int list or a task list,
/// as a scalar or as an object, leaving the list in place.
#[test]
fn iter_elem_reads_every_list_form() {
    let mut state = state(3);
    state.write_object(
        1,
        list(vec![
            GuestValue::Bool(true),
            structure(BOX, vec![GuestValue::Int(4)]),
        ]),
    );
    state.write(2, NativeValue::Int(0));
    assert_eq!(iter_elem(&mut state, 0, 1, 2), HELPER_SUCCESS);
    assert_eq!(state.read(0), Some(NativeValue::Bool(true)));
    state.write(2, NativeValue::Int(1));
    assert_eq!(iter_elem(&mut state, 0, 1, 2), HELPER_SUCCESS);
    assert_eq!(
        take_value(&mut state, 0),
        "Struct { id: StructId(77), fields: [Int(4)] }"
    );
    assert_eq!(tag(&state, 1), SLOT_OBJECT);

    state.write_object(1, list(vec![GuestValue::Int(5), GuestValue::Int(6)]));
    assert_eq!(iter_elem(&mut state, 0, 1, 2), HELPER_SUCCESS);
    assert_eq!(state.read(0), Some(NativeValue::Int(6)));
    assert_eq!(tag(&state, 1), SLOT_INT_LIST_OBJECT);

    let mut tasks = NativeTaskList::from_empty(NativeIntList::new()).expect("an empty unique list");
    let task = NativeScalarTask::new(state.task_arena());
    task.set_done(NativeValue::Int(8));
    assert!(tasks.push(task));
    state.write_native_object(1, NativeObject::TaskList(tasks));
    state.write(2, NativeValue::Int(0));
    assert_eq!(iter_elem(&mut state, 0, 1, 2), HELPER_SUCCESS);
    let Some(NativeObject::ScalarTask(element)) = state.take_native_object(0) else {
        panic!("a compact task")
    };
    assert!(matches!(
        element.status(),
        NativeTaskStatus::Done(NativeValue::Int(8))
    ));
    assert_eq!(tag(&state, 1), SLOT_OBJECT);
}

#[test]
fn iter_len_and_iter_elem_refuse_bad_registers_indices_and_lists_unchanged() {
    let mut state = state(6);
    state.write_object(0, list(vec![GuestValue::Int(5)]));
    state.write(1, NativeValue::Int(1));
    state.write(2, NativeValue::Int(-1));
    state.write(3, NativeValue::Bool(false));
    assert_eq!(map_new(&mut state, 4), HELPER_SUCCESS);
    stale(&mut state, 5);
    let before = state.registers.clone();
    for (dst, src) in [(6, 0), (1, 6), (1, 3), (1, 5), (1, 4)] {
        assert_eq!(iter_len(&mut state, dst, src), HELPER_FALLBACK);
        assert_eq!(state.registers, before);
    }
    for (dst, src, index) in [
        (6, 0, 1),
        (1, 6, 1),
        (1, 0, 6),
        (1, 0, 3),
        (1, 0, 2),
        (1, 3, 1),
        (1, 5, 1),
        (1, 0, 1),
        (1, 4, 1),
    ] {
        assert_eq!(iter_elem(&mut state, dst, src, index), HELPER_FALLBACK);
        assert_eq!(state.registers, before);
    }

    state.write(1, NativeValue::Int(0));
    state.materialize_elided_allocations = true;
    let before = state.registers.clone();
    assert_eq!(iter_len(&mut state, 3, 0), HELPER_FALLBACK);
    assert_eq!(iter_elem(&mut state, 3, 0, 1), HELPER_FALLBACK);
    assert_eq!(state.registers, before);
}

/// `task_join` takes the result of a finished guest task, consuming its
/// handle.
#[test]
fn task_join_takes_a_finished_guest_result() {
    let mut state = state(2);
    state.write_object(1, guest_task(TaskResult::Done(GuestValue::Int(42))));
    assert_eq!(task_join(&mut state, 0, 1), HELPER_SUCCESS);
    assert_eq!(state.read(0), Some(NativeValue::Int(42)));
    assert_eq!(tag(&state, 1), SLOT_UNINIT);
    assert!(state.owns_nothing());
}

#[test]
fn task_join_refuses_unfinished_tasks_and_other_values_unchanged() {
    let mut state = state(11);
    state.write_object(0, guest_task(TaskResult::Running(TaskKey::ROOT)));
    state.write_object(1, guest_task(TaskResult::Cancelled));
    state.write_object(2, guest_task(TaskResult::Done(GuestValue::str("done"))));
    let running = NativeScalarTask::new(state.task_arena());
    running.set_running(TaskKey::ROOT);
    state.write_native_object(3, NativeObject::ScalarTask(running));
    let cancelled = NativeScalarTask::new(state.task_arena());
    cancelled.set_cancelled();
    state.write_native_object(4, NativeObject::ScalarTask(cancelled));
    assert_eq!(list_new(&mut state, 5), HELPER_SUCCESS);
    state.write(6, NativeValue::Int(1));
    let done = NativeScalarTask::new(state.task_arena());
    done.set_done(NativeValue::Int(42));
    state.write_native_object(7, NativeObject::ScalarTask(done));
    stale(&mut state, 8);
    state.write_object(9, guest_task(TaskResult::Exited));
    let exited = NativeScalarTask::new(state.task_arena());
    exited.set_done(NativeValue::Int(7));
    exited.set_exited();
    state.write_native_object(10, NativeObject::ScalarTask(exited));
    let before = state.registers.clone();
    for (dst, src) in [
        (9, 0),
        (6, 9),
        (6, 0),
        (6, 1),
        (6, 2),
        (6, 3),
        (6, 4),
        (6, 5),
        (6, 6),
        (6, 8),
        (6, 9),
        (6, 10),
    ] {
        assert_eq!(task_join(&mut state, dst, src), HELPER_FALLBACK);
        assert_eq!(state.registers, before);
    }

    state.materialize_elided_allocations = true;
    assert_eq!(task_join(&mut state, 6, 7), HELPER_FALLBACK);
    assert_eq!(state.registers, before);
}

/// `start_task` admits a spawned closure's root in the task's own call depth,
/// publishes its handle, compact unless allocations are materialized, and
/// records the task for the VM.
#[test]
fn start_task_starts_a_closure_in_its_own_call_depth() {
    for materialized in [false, true] {
        let mut state = state(3);
        state.closure_plans = Rc::new(HashMap::from([(
            (1, 0),
            plan(vec![(2, false, ScalarKind::Int)]),
        )]));
        state.write(2, NativeValue::Int(7));
        assert_eq!(construct_closure(&mut state, 1, 1, 0), HELPER_SUCCESS);
        state.materialize_elided_allocations = materialized;
        assert_eq!(start_task(&mut state, 0, 1, 9), HELPER_SUCCESS);
        assert_eq!([tag(&state, 0), tag(&state, 1)], [SLOT_OBJECT, SLOT_UNINIT]);
        let handle = state.object_handle(0).expect("the task handle");
        let compact = matches!(&state.objects[handle], Some(NativeObject::ScalarTask(_)));
        assert_eq!(compact, !materialized);

        let mut started = state.take_started_tasks();
        let NativeStartedTask {
            body,
            captures,
            pc,
            mut depth,
            ownership,
            ..
        } = started.pop().expect("one started task");
        assert!(started.is_empty());
        assert_eq!(
            (body, captures, pc),
            (BodyId(1), vec![NativeValue::Int(7)], 9)
        );
        assert_eq!(depth.active(), 1);
        ownership.retire(&mut depth);
        assert_eq!(depth.active(), 0);
    }
}

#[test]
fn start_task_refuses_a_refused_root_or_a_source_that_is_no_closure_unchanged() {
    let mut state = state(3);
    state.closure_plans = Rc::new(HashMap::from([((1, 0), plan(Vec::new()))]));
    assert_eq!(construct_closure(&mut state, 1, 1, 0), HELPER_SUCCESS);
    state.write(2, NativeValue::Int(7));
    let before = state.registers.clone();
    state.task_profile = profile(0);
    assert_eq!(start_task(&mut state, 0, 1, 9), HELPER_FALLBACK);
    state.task_profile = profile(1);
    for (dst, src) in [(3, 1), (0, 3), (0, 2), (0, 0)] {
        assert_eq!(start_task(&mut state, dst, src, 9), HELPER_FALLBACK);
    }
    assert_eq!(state.registers, before);
    assert!(state.take_started_tasks().is_empty());
}

/// `stage_call` copies a direct call chain leaving compiled code, innermost
/// callee first, from the entry's direct-call windows into the state's call
/// frames, and counts each staged frame for admission.
#[test]
fn stage_call_stages_a_chain_from_the_direct_call_windows() {
    let mut state = state(1);
    state.write(0, NativeValue::Int(31));
    let mut windows = [21, SLOT_INT, 22, SLOT_INT, 11, SLOT_INT, 12, SLOT_INT];
    let base = windows.as_mut_ptr();
    state.machine_base = base;
    state.machine_end = base.wrapping_add(8);
    state.machine_stride = 4;
    let (outer, inner) = (base.cast_const(), base.wrapping_add(4).cast_const());
    stage_call(&mut state, outer, 1, 2, 3, 0, 1, 1, inner, 2, 2, 0);
    let own = state.registers.as_ptr();
    stage_call(&mut state, own, 0, 1, 5, 0, 0, 1, outer, 1, 2, 1);

    assert!(!state.staging_failed);
    assert_eq!(state.inline_calls, 2);
    assert!(state.staged.is_empty() && state.staged_active.is_none());
    assert_eq!(state.body, BodyId(2));
    assert_eq!(state.registers, [11, SLOT_INT, 12, SLOT_INT]);
    let frames: Vec<_> = state
        .call_frames
        .iter()
        .map(|frame| {
            (
                frame.body,
                frame.registers.clone(),
                [frame.pc, frame.dst, frame.arg_start, frame.arg_count],
            )
        })
        .collect();
    assert_eq!(
        frames,
        [
            (BodyId(0), vec![31, SLOT_INT], [6, 0, 0, 1]),
            (BodyId(1), vec![21, SLOT_INT, 22, SLOT_INT], [4, 0, 1, 1]),
        ]
    );
}

/// A staging fails, and stays failed, for a stray callee or caller window, a
/// callee wider than a window, an argument range or destination outside the
/// caller, a root window that is not the state's own, or a root of another
/// body, and nothing is staged.
#[test]
fn stage_call_fails_the_staging_for_a_bad_window_range_or_root() {
    let mut windows = [0_i64; 8];
    let stray = [0_i64; 4];
    let base = windows.as_mut_ptr();
    let cases: [fn(&mut NativeState, [*const i64; 3]); 8] = [
        |state, [outer, _, stray]| stage_call(state, outer, 1, 2, 3, 0, 1, 1, stray, 2, 2, 0),
        |state, [_, inner, stray]| stage_call(state, stray, 1, 2, 3, 0, 1, 1, inner, 2, 2, 0),
        |state, [outer, inner, _]| stage_call(state, outer, 1, 2, 3, 0, 1, 1, inner, 2, 3, 0),
        |state, [outer, inner, _]| stage_call(state, outer, 1, 2, 3, 0, 2, 1, inner, 2, 2, 0),
        |state, [outer, inner, _]| stage_call(state, outer, 1, 2, 3, 2, 1, 1, inner, 2, 2, 0),
        |state, [outer, inner, _]| stage_call(state, outer, 0, 1, 5, 0, 0, 1, inner, 1, 2, 1),
        |state, [_, inner, _]| {
            let own = state.registers.as_ptr();
            stage_call(state, own, 7, 1, 5, 0, 0, 1, inner, 1, 2, 1);
        },
        |state, [_, inner, _]| {
            state.staging_failed = true;
            let own = state.registers.as_ptr();
            stage_call(state, own, 0, 1, 5, 0, 0, 1, inner, 1, 2, 1);
        },
    ];
    for case in cases {
        let mut state = state(1);
        state.machine_base = base;
        state.machine_end = base.wrapping_add(8);
        state.machine_stride = 4;
        case(
            &mut state,
            [
                base.cast_const(),
                base.wrapping_add(4).cast_const(),
                stray.as_ptr(),
            ],
        );
        assert!(state.staging_failed);
        assert!(state.staged.is_empty() && state.call_frames.is_empty());
        assert_eq!(
            (state.body, state.registers.len(), state.inline_calls),
            (BodyId(0), 2, 0)
        );
    }
}

#[test]
fn selected_field_preserves_the_source_until_explicit_retirement() {
    let mut state = state(2);
    state.write_object(
        0,
        structure(PAIR, vec![GuestValue::Int(1), GuestValue::Int(2)]),
    );
    // SAFETY: the live state contains the declared field and destination.
    let result = unsafe {
        super::select_field_object(std::ptr::from_mut(&mut state), 1, 0, [0u32].as_ptr(), 1, 1)
    };
    assert_eq!(result, HELPER_SUCCESS);
    assert_eq!(state.read(1), Some(NativeValue::Int(1)));
    assert_eq!(
        take_value(&mut state, 0),
        "Struct { id: StructId(80), fields: [Unit, Int(2)] }"
    );
}

fn select_path(
    state: &mut NativeState,
    dst: Reg,
    src: Reg,
    fields: &[u32],
    mode: OperandMode,
) -> i32 {
    // SAFETY: state and the aligned path remain live exclusively through the call.
    unsafe {
        select_field_object(
            state,
            dst,
            src,
            fields.as_ptr(),
            fields.len() as u32,
            u32::from(mode == OperandMode::Move),
        )
    }
}

fn nested_guest() -> GuestValue {
    structure(
        PAIR,
        vec![
            GuestValue::Tuple(Heap::new(vec![
                GuestValue::Enum {
                    id: CHOICE,
                    variant: 0,
                    payload: Heap::new(vec![structure(
                        BOX,
                        vec![GuestValue::Int(7), GuestValue::Int(8)],
                    )]),
                },
                GuestValue::Int(9),
            ])),
            GuestValue::Int(10),
        ],
    )
}

#[test]
fn full_field_paths_select_guest_values_and_preserve_exact_transfer_residue() {
    for mode in [OperandMode::Copy, OperandMode::Borrow, OperandMode::Move] {
        for shared in [false, true] {
            for path in [&[0, 0, 0][..], &[0, 0, 0, 0][..]] {
                let mut state = state(4);
                let source = nested_guest();
                let alias = shared.then(|| source.clone());
                state.write_object(0, source);
                let mut expected_source = nested_guest();
                let expected_alias = shared.then(|| expected_source.clone());
                let expected = if mode == OperandMode::Move {
                    expected_source.take_fields(path).unwrap()
                } else {
                    expected_source.copy_fields(path).unwrap()
                };
                state.write_object(1, structure(EMPTY, vec![]));
                assert_eq!(select_path(&mut state, 1, 0, path, mode), HELPER_SUCCESS);
                let actual = state
                    .read(1)
                    .map(native_value)
                    .unwrap_or_else(|| state.take_owned(1).unwrap());
                assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
                assert_eq!(take_value(&mut state, 0), format!("{expected_source:?}"));
                assert_eq!(format!("{alias:?}"), format!("{expected_alias:?}"));
            }
        }
    }
}

#[test]
fn full_field_paths_preserve_sources_and_destinations_on_repeated_fallback() {
    for mode in [OperandMode::Copy, OperandMode::Borrow, OperandMode::Move] {
        for path in [&[9][..], &[0, 9][..], &[0, 0, 0, 0, 0][..], &[][..]] {
            let mut state = state(3);
            state.write_object(0, nested_guest());
            state.write_object(1, structure(EMPTY, vec![]));
            let before = state.registers.clone();
            let source = format!(
                "{:?}",
                state.objects[state.object_handle(0).unwrap()]
                    .as_ref()
                    .unwrap()
                    .clone()
                    .into_value()
            );
            let target = format!(
                "{:?}",
                state.objects[state.object_handle(1).unwrap()]
                    .as_ref()
                    .unwrap()
                    .clone()
                    .into_value()
            );
            for _ in 0..2 {
                assert_eq!(select_path(&mut state, 1, 0, path, mode), HELPER_FALLBACK);
                assert_eq!(state.registers, before);
                assert_eq!(
                    format!(
                        "{:?}",
                        state.objects[state.object_handle(0).unwrap()]
                            .as_ref()
                            .unwrap()
                            .clone()
                            .into_value()
                    ),
                    source
                );
                assert_eq!(
                    format!(
                        "{:?}",
                        state.objects[state.object_handle(1).unwrap()]
                            .as_ref()
                            .unwrap()
                            .clone()
                            .into_value()
                    ),
                    target
                );
            }
        }
        let mut state = state(3);
        state.write(0, NativeValue::Int(5));
        state.write(1, NativeValue::Bool(true));
        stale(&mut state, 2);
        let before = state.registers.clone();
        for (dst, src) in [(1, 0), (1, 2), (3, 0), (1, 3), (0, 0)] {
            assert_eq!(
                select_path(&mut state, dst, src, &[0, 0], mode),
                HELPER_FALLBACK
            );
            assert_eq!(state.registers, before);
        }
    }
}

#[test]
fn full_field_paths_walk_packed_and_tree_descriptors_without_consuming_ancestors() {
    for mode in [OperandMode::Copy, OperandMode::Borrow, OperandMode::Move] {
        for tree in [false, true] {
            for borrowed in [false, true] {
                let mut state = state(4);
                if tree {
                    let mut schemas = state.tree_schemas.to_vec();
                    schemas.push(
                        TreeSchema::simple(PackedKind::Struct(WRAPPER), &[SLOT_TREE_OBJECT as u8])
                            .unwrap(),
                    );
                    let mut tags = state.tree_schema_tags.to_vec();
                    tags.push(vec![SLOT_TREE_OBJECT as u8]);
                    let pool = Rc::new(RefCell::new(TreeFieldPool::default()));
                    state = NativeState::new(
                        BodyId(0),
                        4,
                        Rc::new(HashMap::new()),
                        schemas.into(),
                        tags.into(),
                        &pool,
                    );
                    state.materialize_elided_allocations = false;
                }
                let value = structure(
                    NEST,
                    vec![structure(
                        WRAPPER,
                        vec![structure(
                            BOX,
                            if tree {
                                vec![GuestValue::Int(17)]
                            } else {
                                Vec::new()
                            },
                        )],
                    )],
                );
                let object = if tree {
                    NativeObject::Tree(
                        TreeAggregate::import_value(
                            state.tree_storage.clone(),
                            state.tree_schemas.clone(),
                            state.tree_schema_tags.clone(),
                            value,
                        )
                        .unwrap(),
                    )
                } else {
                    NativeObject::Packed(PackedAggregate::from_value(value).unwrap())
                };
                state.write_native_object(0, object);
                if tree {
                    state.refresh_tree_view();
                }
                let source = if borrowed {
                    assert!(state.write_borrowed(2, 0));
                    2
                } else {
                    0
                };
                state.write(1, NativeValue::Int(99));
                assert_eq!(
                    select_path(&mut state, 1, source, &[0, 0, 0, 0], mode),
                    HELPER_FALLBACK
                );
                assert_eq!(state.read(1), Some(NativeValue::Int(99)));
                if tree {
                    assert_eq!(
                        select_path(&mut state, 1, source, &[0, 0, 0], mode),
                        HELPER_SUCCESS
                    );
                    assert_eq!(state.read(1), Some(NativeValue::Int(17)));
                }
                assert_eq!(
                    select_path(&mut state, 1, source, &[0, 0], mode),
                    HELPER_SUCCESS
                );
                if !tree {
                    assert_eq!(tag(&state, 0), SLOT_SHARED_PACKED_OBJECT);
                    if borrowed {
                        assert_eq!(tag(&state, 2), SLOT_SHARED_PACKED_BORROWED);
                    }
                }
                assert_eq!(
                    take_value(&mut state, 1),
                    if tree {
                        "Struct { id: StructId(77), fields: [Int(17)] }"
                    } else {
                        "Struct { id: StructId(77), fields: [] }"
                    }
                );
                assert_eq!(
                    take_value(&mut state, 0),
                    if tree {
                        "Struct { id: StructId(79), fields: [Struct { id: StructId(78), fields: [Struct { id: StructId(77), fields: [Int(17)] }] }] }"
                    } else {
                        "Struct { id: StructId(79), fields: [Struct { id: StructId(78), fields: [Struct { id: StructId(77), fields: [] }] }] }"
                    }
                );
            }
        }
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run JIT code")]
fn full_field_paths_are_native_for_all_modes_and_keep_module_owned_constants() {
    for mode in [OperandMode::Copy, OperandMode::Borrow, OperandMode::Move] {
        let mut program = crate::native::tests::program(
            vec![
                Op::Load(
                    1,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 1,
                        },
                        mode,
                    },
                ),
                Op::Bool(2, false),
                Op::JumpIfTrue(2, 0),
                Op::Return(1),
            ],
            3,
        );
        program.paths.push(vec![Proj::Field(0); 1024]);
        program.bodies[0].params = vec![crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::Counted,
        }];
        program.bodies[0].scalar[0] = false;
        program.bodies[0].scalar_types[0] = None;
        program.bodies[0].scalar_types[2] = Some(ScalarType::Bool);
        program.bodies[0].scalar_results[1] = Some(ScalarType::Bool);
        let mut observed_slots = Vec::new();
        let native = NativeProgram::compile_observed(&program, &mut |_, function| {
            observed_slots.push(function.sized_stack_slots.len());
        })
        .expect("compile full-path load");
        assert!(native.supports_region(BodyId(0), 0));
        assert!(observed_slots.iter().all(|slots| *slots == 0));
        drop(program);
        let mut state = native.start_region(BodyId(0)).unwrap();
        let mut value = GuestValue::Int(43);
        for _ in 0..1024 {
            value = GuestValue::Tuple(Heap::new(vec![value]));
        }
        state.write_native_object(0, NativeObject::Guest(value));
        let mut depth = CallDepth::new(ExecutionProfile::default());
        let root = depth.admit().unwrap();
        let (chunk, _) = native
            .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 32)
            .unwrap();
        assert!(matches!(chunk, NativeChunk::Returned(NativeValue::Int(43))));
        let mut residue = state.take_owned(0).unwrap();
        loop {
            let GuestValue::Tuple(mut fields) = residue else {
                break;
            };
            residue = fields.make_mut().pop().unwrap();
        }
        assert!(match mode {
            OperandMode::Move => matches!(residue, GuestValue::Unit),
            _ => matches!(residue, GuestValue::Int(43)),
        });
        depth.retire(root);
    }
}

#[test]
fn full_field_paths_refuse_an_absent_payload_without_changing_either_register() {
    for mode in [OperandMode::Copy, OperandMode::Borrow, OperandMode::Move] {
        let mut state = state(2);
        state.write_object(
            0,
            GuestValue::Enum {
                id: CHOICE,
                variant: 1,
                payload: Heap::new(Vec::new()),
            },
        );
        state.write_object(1, structure(BOX, vec![GuestValue::Int(71)]));
        let before = state.registers.clone();
        for _ in 0..2 {
            assert_eq!(
                select_path(&mut state, 1, 0, &[0, 0], mode),
                HELPER_FALLBACK
            );
            assert_eq!(state.registers, before);
        }
        assert_eq!(
            take_value(&mut state, 0),
            "Enum { id: EnumId(5), variant: 1, payload: [] }"
        );
        assert_eq!(
            take_value(&mut state, 1),
            "Struct { id: StructId(77), fields: [Int(71)] }"
        );
    }
}

#[test]
fn packed_field_publication_refreshes_source_and_borrow_alias_sharing() {
    fn source(state: &mut NativeState) {
        let value = PackedAggregate::new(PackedKind::Struct(BOX))
            .wrap(PackedKind::Struct(WRAPPER))
            .unwrap()
            .wrap(PackedKind::Struct(NEST))
            .unwrap();
        state.write_native_object(0, NativeObject::Packed(value));
        assert!(state.write_borrowed(2, 0));
        assert_eq!(tag(state, 0), SLOT_PACKED_OBJECT);
        assert_eq!(tag(state, 2), SLOT_PACKED_BORROWED);
    }
    let mut old = state(3);
    source(&mut old);
    let handle = old.object_handle(0).unwrap();
    let NativeOwned::Object(selected) = old.objects[handle]
        .as_mut()
        .unwrap()
        .select_fields(&[0], false)
        .unwrap()
    else {
        unreachable!()
    };
    old.write_native_object(1, selected);
    assert_eq!(tag(&old, 0), SLOT_PACKED_OBJECT);
    assert_eq!(tag(&old, 2), SLOT_PACKED_BORROWED);
    let Some(NativeObject::Packed(value)) = &old.objects[handle] else {
        unreachable!()
    };
    assert!(!value.is_unique());

    for path in [&[0][..], &[0, 0][..]] {
        let mut current = state(3);
        source(&mut current);
        assert_eq!(
            select_path(&mut current, 1, 0, path, OperandMode::Copy),
            HELPER_SUCCESS
        );
        assert_eq!(tag(&current, 0), SLOT_SHARED_PACKED_OBJECT);
        assert_eq!(tag(&current, 2), SLOT_SHARED_PACKED_BORROWED);
        assert_eq!(tag(&current, 1), SLOT_SHARED_PACKED_OBJECT);
    }
}

#[test]
fn dirty_packed_source_is_synchronized_before_a_failed_field_path() {
    let mut state = state(2);
    let value = PackedAggregate::new(PackedKind::Struct(BOX))
        .wrap(PackedKind::Struct(WRAPPER))
        .unwrap();
    state.write_native_object(0, NativeObject::Packed(value));
    state.write(1, NativeValue::Int(99));
    let handle = state.object_handle(0).unwrap();
    state.views[handle].root = 0;
    state.views[handle].dirty = 1;
    let before = state.registers.clone();
    for path in [&[0][..], &[0, 0][..]] {
        for _ in 0..2 {
            assert_eq!(
                select_path(&mut state, 1, 0, path, OperandMode::Move),
                HELPER_FALLBACK
            );
            assert_eq!(state.registers, before);
            assert_eq!(state.read(1), Some(NativeValue::Int(99)));
        }
    }
    assert_eq!(
        take_value(&mut state, 0),
        "Struct { id: StructId(77), fields: [] }"
    );
}

#[test]
fn field_path_refuses_to_replace_the_owner_of_a_borrowed_source() {
    for mode in [OperandMode::Copy, OperandMode::Borrow, OperandMode::Move] {
        for packed in [false, true] {
            let mut state = state(3);
            let value = if packed {
                structure(NEST, vec![structure(BOX, Vec::new())])
            } else {
                nested_guest()
            };
            if packed {
                state.write_native_object(
                    0,
                    NativeObject::Packed(PackedAggregate::from_value(value.clone()).unwrap()),
                );
            } else {
                state.write_object(0, value.clone());
            }
            assert!(state.write_borrowed(2, 0));
            let before = state.registers.clone();
            for _ in 0..2 {
                assert_eq!(select_path(&mut state, 0, 2, &[0], mode), HELPER_FALLBACK);
                assert_eq!(state.registers, before);
            }
            assert_eq!(take_value(&mut state, 0), format!("{value:?}"));
        }
        let mut tree = state(3);
        let value = structure(NEST, vec![structure(BOX, vec![GuestValue::Int(17)])]);
        let aggregate = TreeAggregate::import_value(
            tree.tree_storage.clone(),
            tree.tree_schemas.clone(),
            tree.tree_schema_tags.clone(),
            value.clone(),
        )
        .unwrap();
        tree.write_native_object(0, NativeObject::Tree(aggregate));
        tree.refresh_tree_view();
        assert!(tree.write_borrowed(2, 0));
        let before = tree.registers.clone();
        for _ in 0..2 {
            assert_eq!(select_path(&mut tree, 0, 2, &[0, 0], mode), HELPER_FALLBACK);
            assert_eq!(tree.registers, before);
        }
        assert_eq!(select_path(&mut tree, 2, 0, &[0, 0], mode), HELPER_SUCCESS);
        assert_eq!(tree.read(2), Some(NativeValue::Int(17)));
        assert_eq!(take_value(&mut tree, 0), format!("{value:?}"));
        let mut state = state(3);
        state.write_object(0, nested_guest());
        assert!(state.write_borrowed(2, 0));
        assert_eq!(
            select_path(&mut state, 2, 0, &[0, 0, 0, 0], mode),
            HELPER_SUCCESS
        );
        assert_eq!(state.read(2), Some(NativeValue::Int(7)));
        assert!(state.owned(0));
    }
}

/// The JIT maps code and data segments separately, possibly more than 2 GiB
/// apart, so no reference out of a function's own code may be PC-relative:
/// every symbol and called function is non-colocated, an absolute address.
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run JIT code")]
fn every_reference_out_of_a_function_is_absolute() {
    let mut program = crate::native::tests::program(
        vec![
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 1,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Return(1),
        ],
        2,
    );
    program.paths.push(vec![Proj::Field(0); 2]);
    program.bodies[0].params = vec![crate::vm::code::ParamDecl {
        mode: crate::vm::code::ParamMode::ByValue,
        ownership: crate::vm::code::OwnershipClass::Counted,
    }];
    program.bodies[0].scalar[0] = false;
    program.bodies[0].scalar_types[0] = None;
    program.bodies[0].scalar_results[1] = Some(ScalarType::Int);
    let mut symbols = 0;
    NativeProgram::compile_observed(&program, &mut |_, function| {
        for (_, global) in function.global_values.iter() {
            if let cranelift::codegen::ir::GlobalValueData::Symbol { colocated, .. } = global {
                symbols += 1;
                assert!(!colocated, "a data symbol is addressed PC-relative");
            }
        }
        for (_, callee) in function.dfg.ext_funcs.iter() {
            assert!(!callee.colocated, "a callee is addressed PC-relative");
        }
    })
    .expect("compile a field path");
    assert!(symbols > 0, "the field path is a data symbol");
}
