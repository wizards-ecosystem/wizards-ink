use std::rc::Rc;

use crate::interp::heap::BLOCK_STRUCT;
use crate::interp::value::Value as GuestValue;
use wizir::code::BodyId;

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
