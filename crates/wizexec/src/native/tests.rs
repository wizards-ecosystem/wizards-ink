use std::rc::Rc;

use crate::interp::heap::{
    BLOCK_STRUCT, counters, deactivate_frame, reset_counters, stop_counters,
};
use crate::interp::value::Value as GuestValue;
use wizir::code::BodyId;
use wizir::ids::StructId;

use super::helpers::{wizzy_native_block_construct, wizzy_native_clone_object};
use super::objects::NativeObject;
use super::{HELPER_SUCCESS, NativeState, NativeValue};

const REGISTERS: u32 = 3;

fn construct(state: &mut NativeState, dst: u32, start: u32, count: u32) -> i32 {
    let registers = state.registers.as_mut_ptr();
    let kind = u32::from(BLOCK_STRUCT);
    // SAFETY: the window is the state's own registers, and nothing else holds the state.
    unsafe {
        wizzy_native_block_construct(state, registers, REGISTERS, dst, start, count, kind, 0, 0)
    }
}

#[test]
fn a_block_built_and_copied_through_a_borrow_of_its_owner_stays_alive() {
    let mut state = NativeState::new(BodyId(0), REGISTERS, Rc::default());
    state.write(1, NativeValue::Int(7));
    assert_eq!(construct(&mut state, 0, 1, 1), HELPER_SUCCESS);
    assert!(state.write_borrowed(1, 0));
    // SAFETY: the state is live, and nothing else holds it during the call.
    let copied = unsafe { wizzy_native_clone_object(&raw mut state, 0, 1) };
    assert_eq!(copied, HELPER_SUCCESS);
    assert!(state.write_borrowed(1, 0));
    assert_eq!(construct(&mut state, 2, 0, 2), HELPER_SUCCESS);
    let Some(NativeObject::Block(outer)) = state.take_native_object(2) else {
        panic!("a construction leaves a block");
    };
    assert_eq!(outer.len(), 2);
    for field in &outer[..] {
        let GuestValue::Struct(inner) = field else {
            panic!("each field is the first block");
        };
        assert!(!inner.is_unique());
        assert!(matches!(inner[..], [GuestValue::Int(7)]));
    }
    assert!(state.owns_nothing());
}

#[test]
fn a_decomposed_struct_stays_a_tuple_inside_a_native_construction() {
    let mut state = NativeState::new(BodyId(0), REGISTERS, Rc::default());
    let nominal = StructId(7);
    let value = GuestValue::new_struct(nominal, [GuestValue::Int(21)]);
    let fields = std::ptr::from_ref(value.field(0).expect("the struct's field"));
    let product = value.decompose(nominal, 1).expect("the matching nominal");
    state.write_value(0, product);
    assert_eq!(construct(&mut state, 1, 0, 1), HELPER_SUCCESS);

    let outer = state.take_value(1).expect("the native construction result");
    let Some(GuestValue::Tuple(block)) = outer.field(0) else {
        panic!("the inserted product keeps its tuple kind");
    };
    assert_eq!(block.as_ptr(), fields);
    assert!(matches!(block[..], [GuestValue::Int(21)]));
    assert!(state.owns_nothing());
}

#[test]
fn a_resumed_native_frame_can_reuse_its_own_released_block() {
    let mut first = NativeState::new(BodyId(0), REGISTERS, Rc::default());
    let mut second = NativeState::new(BodyId(0), REGISTERS, Rc::default());
    first.reuse_frames = true;
    second.reuse_frames = true;
    let construct_and_release = |state: &mut NativeState| {
        state.activate_heap_frame(1);
        state.write(1, NativeValue::Int(7));
        assert_eq!(construct(state, 0, 1, 1), HELPER_SUCCESS);
        drop(state.take_value(0).expect("the construction owns a block"));
        deactivate_frame();
    };

    reset_counters();
    construct_and_release(&mut first);
    construct_and_release(&mut second);
    assert_eq!(counters().reuses, 0);
    construct_and_release(&mut first);
    assert_eq!(counters().reuses, 1);
    drop((first, second));
    let after = counters();
    stop_counters();
    assert_eq!(after.pooled, 0);
    assert_eq!(after.allocations, after.logical_frees);
    assert_eq!(after.system_allocations, after.system_frees);
}
