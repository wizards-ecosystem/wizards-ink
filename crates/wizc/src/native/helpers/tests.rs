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

mod collections;
mod construction;
mod field_paths;
mod tasks;

pub(super) const BOX: StructId = StructId(77);
pub(super) const WRAPPER: StructId = StructId(78);
pub(super) const NEST: StructId = StructId(79);
pub(super) const PAIR: StructId = StructId(80);
pub(super) const EMPTY: StructId = StructId(81);
pub(super) const CHOICE: EnumId = EnumId(5);

/// A state of `registers` registers over five tree schemas: `Box { Int }`,
/// `Choice::Some(Int)`, `Wrapper { Box }` stored as a `Box`, `Nest { tree }`
/// and the fieldless `Empty`.
pub(super) fn state(registers: u32) -> NativeState {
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

pub(super) fn tag(state: &NativeState, reg: Reg) -> i64 {
    state.registers[reg as usize * 2 + 1]
}

/// The value `reg` owns, taken out of the state and printed.
pub(super) fn take_value(state: &mut NativeState, reg: Reg) -> String {
    format!("{:?}", state.take_owned(reg).expect("an owned value"))
}

/// Leaves `reg` naming an object slot that no longer holds its object.
pub(super) fn stale(state: &mut NativeState, reg: Reg) {
    state.write_object(reg, GuestValue::Unit);
    let at = reg as usize * 2;
    let slot = [state.registers[at], state.registers[at + 1]];
    drop(state.take_owned(reg));
    state.registers[at..at + 2].copy_from_slice(&slot);
}

pub(super) fn list(values: Vec<GuestValue>) -> GuestValue {
    GuestValue::List(WzList::new(values))
}

pub(super) fn structure(id: StructId, fields: Vec<GuestValue>) -> GuestValue {
    GuestValue::Struct {
        id,
        fields: Heap::new(fields),
    }
}

pub(super) fn guest_task(result: TaskResult) -> GuestValue {
    GuestValue::Task(Heap::new(RefCell::new(result)))
}

pub(super) fn plan(captures: Vec<(Reg, bool, ScalarKind)>) -> Rc<ScalarClosurePlan> {
    Rc::new(ScalarClosurePlan {
        body: BodyId(1),
        module: ModuleId(0),
        site: ClosureId::new(ItemId::Main, 0),
        copy: false,
        captures,
        result_scalar: Some(ScalarType::Int),
    })
}

pub(super) fn profile(limit: u32) -> ExecutionProfile {
    ExecutionOptions {
        max_call_depth: limit,
    }
    .validate()
    .expect("a portable profile")
}

// The helpers' safe forms, each over an exclusive borrow of a live state.

pub(super) fn construct_tree_at(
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

pub(super) fn construct_struct(
    state: &mut NativeState,
    dst: u32,
    start: u32,
    count: u32,
    id: u32,
) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::construct_struct(std::ptr::from_mut(state), dst, start, count, id) }
}

pub(super) fn construct_enum(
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
pub(super) fn construct_aggregate_pair(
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
pub(super) fn construct_project_struct(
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

pub(super) fn select_and_release(state: &mut NativeState, dst: u32, src: u32, field: u32) -> i32 {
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

pub(super) fn list_push(
    state: &mut NativeState,
    dst: u32,
    list: u32,
    value: u32,
    writeback: u32,
) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::list_push(std::ptr::from_mut(state), dst, list, value, writeback) }
}

pub(super) fn clone_object(state: &mut NativeState, dst: u32, src: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::clone_object(std::ptr::from_mut(state), dst, src) }
}

pub(super) fn list_read(state: &mut NativeState, dst: u32, src: u32, index: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::list_read(std::ptr::from_mut(state), dst, src, index, 0) }
}

pub(super) fn list_write(state: &mut NativeState, root: u32, index: u32, value: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::list_write(std::ptr::from_mut(state), root, index, value) }
}

pub(super) fn list_new(state: &mut NativeState, dst: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::list_new(std::ptr::from_mut(state), dst) }
}

pub(super) fn map_new(state: &mut NativeState, dst: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::map_new(std::ptr::from_mut(state), dst) }
}

pub(super) fn map_write(
    state: &mut NativeState,
    root: u32,
    key: u32,
    value: u32,
    capacity: u32,
) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::map_write(std::ptr::from_mut(state), root, key, value, capacity) }
}

pub(super) fn map_read(state: &mut NativeState, dst: u32, src: u32, key: u32, option: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::map_read(std::ptr::from_mut(state), dst, src, key, option) }
}

pub(super) fn is_variant(
    state: &mut NativeState,
    dst: u32,
    src: u32,
    id: u32,
    variant: u32,
) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::is_variant(std::ptr::from_mut(state), dst, src, id, variant) }
}

pub(super) fn release_object(state: &mut NativeState, reg: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::release_object(std::ptr::from_mut(state), reg) }
}

pub(super) fn construct_closure(
    state: &mut NativeState,
    dst: u32,
    body: u32,
    captures: u32,
) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::construct_closure(std::ptr::from_mut(state), dst, body, captures) }
}

pub(super) fn iter_len(state: &mut NativeState, dst: u32, src: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::iter_len(std::ptr::from_mut(state), dst, src) }
}

pub(super) fn iter_elem(state: &mut NativeState, dst: u32, src: u32, index: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::iter_elem(std::ptr::from_mut(state), dst, src, index) }
}

pub(super) fn task_join(state: &mut NativeState, dst: u32, src: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { super::task_join(std::ptr::from_mut(state), dst, src) }
}

pub(super) fn start_task(state: &mut NativeState, dst: u32, src: u32, pc: u32) -> i32 {
    // SAFETY: the state is live and exclusively borrowed for the call.
    unsafe { continuation::start_task(std::ptr::from_mut(state), dst, src, pc) }
}

#[allow(clippy::too_many_arguments, reason = "the helper's own arguments")]
pub(super) fn stage_call(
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
