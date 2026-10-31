use std::rc::Rc;

use crate::check::types::{EnumId, FnId, StructId};
use crate::execution::{ExecutionOptions, ExecutionProfile, FailureCause};
use crate::interp::value::WzList;
use crate::native::aggregates::{
    PackedAggregate, PackedKind, TreeAggregate, TreeField, TreeFieldPool, TreeSchema,
};
use crate::native::objects::NativeOwned;
use crate::native::tests::program as scalar_program;
use crate::native::{
    NativeOutcome, NativeValue, SLOT_INT, SLOT_TREE_BORROWED, reset_transitions, transitions,
};
use crate::span::Span;
use crate::vm::Program;
use crate::vm::code::{Callee, Mode as OperandMode, Op, Operand, Place, Root, ScalarType};

use super::*;

fn profile(limit: u32) -> ExecutionProfile {
    ExecutionOptions {
        max_call_depth: limit,
    }
    .validate()
    .expect("portable profile")
}

fn constant_call() -> Program {
    let mut caller = scalar_program(
        vec![Op::Call(0, Callee::Fn(FnId(0)), 0, 0, 0), Op::Return(0)],
        1,
    );
    caller.bodies[0].name = "caller".into();
    caller.bodies[0].spans[0] = Span::new(11, 17);
    let mut target = scalar_program(vec![Op::Int(0, 42), Op::Return(0)], 1)
        .bodies
        .remove(0);
    target.name = "answer".into();
    caller.bodies.push(target);
    caller.fns.push(BodyId(1));
    caller.writebacks.push(Vec::new());
    caller
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn native_summary_admits_before_entry_fuel_yield_and_retires_after_delivery() {
    let program = constant_call();
    let native = NativeProgram::compile(&program).expect("native program");
    let mut state = native.start(BodyId(0), &[]).expect("root state");
    let mut depth = CallDepth::new(profile(2));
    let root = depth.admit().expect("root admission");
    let (chunk, fuel) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 1)
        .expect("call request");
    assert!(matches!(chunk, NativeChunk::Yielded));
    assert_eq!(fuel, 0);
    assert_eq!(depth.active(), 2);
    assert_eq!(state.body, BodyId(1));
    assert_eq!(state.pc, 0);
    assert_eq!(state.summary, Some((42, SLOT_INT)));
    let (chunk, fuel) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 8)
        .expect("resume admitted summary");
    assert!(matches!(chunk, NativeChunk::Returned(NativeValue::Int(42))));
    assert_eq!(fuel, 8);
    assert_eq!(depth.active(), 1);
    depth.retire(root);
    assert_eq!(depth.active(), 0);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn native_summary_refusal_keeps_exact_callee_owner_without_spending_fuel() {
    let program = constant_call();
    let native = NativeProgram::compile(&program).expect("native program");
    let mut state = native.start(BodyId(0), &[]).expect("root state");
    let mut depth = CallDepth::new(profile(1));
    let root = depth.admit().expect("root admission");
    let (chunk, fuel) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 1)
        .expect("refused request");
    let NativeChunk::ResourceLimit(limit) = chunk else {
        panic!("summary must be admitted")
    };
    assert_eq!((limit.limit, limit.attempted), (1, 2));
    assert_eq!(limit.task, TaskKey::ROOT);
    assert_eq!(limit.callee.name, "answer");
    assert_eq!(
        limit.site,
        FailureSite::Source {
            module: program.bodies[0].module,
            span: Span::new(11, 17)
        }
    );
    assert_eq!(fuel, 1);
    assert_eq!(depth.active(), 1);
    let mut frames = state.into_continuation().frames;
    assert_eq!(frames.len(), 2);
    let refused = frames.pop().expect("refused callee");
    assert_eq!(refused.body, BodyId(1));
    assert_eq!(refused.pc, 0);
    assert!(matches!(refused.ownership, Some(CallOwnership::Refused)));
    refused.ownership.expect("refusal owner").retire(&mut depth);
    depth.retire(root);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn native_small_recursive_calls_share_the_public_profile() {
    let mut program = scalar_program(
        vec![
            Op::Int(1, 0),
            Op::Eq(4, 0, 1),
            Op::JumpIfTrue(4, 7),
            Op::SubIntImm(1, 0, 1),
            Op::Call(2, Callee::Fn(FnId(0)), 1, 1, 0),
            Op::AddIntImm(3, 2, 1),
            Op::Return(3),
            Op::Int(1, 0),
            Op::Return(1),
        ],
        5,
    );
    program.bodies[0].params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::Counted
        };
        1
    ];
    program.bodies[0].name = "count".into();
    program.bodies[0].scalar_types[4] = Some(ScalarType::Bool);
    program.bodies[0].scalar_results[1] = Some(ScalarType::Bool);
    program.fns.push(BodyId(0));
    program.writebacks.push(Vec::new());
    let native = NativeProgram::compile(&program).expect("native recursion");
    assert!(native.supports(BodyId(0)));
    assert_eq!(
        native.run_scalar_with_profile(BodyId(0), &[NativeValue::Int(3)], profile(4)),
        Ok(NativeOutcome::Returned(NativeValue::Int(3)))
    );
    let result = native
        .run_scalar_with_profile(BodyId(0), &[NativeValue::Int(3)], profile(3))
        .expect("typed refusal");
    let NativeOutcome::ResourceLimit(limit) = result else {
        panic!("four live semantic calls require four permits")
    };
    assert_eq!((limit.limit, limit.attempted), (3, 4));
    assert_eq!(limit.callee.name, "count");
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn native_zero_profile_refuses_root_before_arithmetic() {
    let program = scalar_program(
        vec![Op::Int(0, 1), Op::DivIntImm(1, 0, 0), Op::Return(1)],
        2,
    );
    let native = NativeProgram::compile(&program).expect("native arithmetic");
    let result = native
        .run_scalar_with_profile(BodyId(0), &[], profile(0))
        .expect("typed root refusal");
    let NativeOutcome::ResourceLimit(limit) = result else {
        panic!("root is refused before body arithmetic")
    };
    assert_eq!((limit.limit, limit.attempted), (0, 1));
    assert_eq!(limit.site, FailureSite::HostEntry);
    assert!(matches!(
        native.run_scalar_with_profile(BodyId(0), &[], profile(1)),
        Ok(NativeOutcome::Trapped(NativeTrap {
            kind: NativeTrapKind::DivByZero,
            ..
        }))
    ));
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn native_traps_export_current_register_ownership() {
    let mut program = scalar_program(
        vec![
            Op::Assign(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Int(2, 7),
            Op::DivIntImm(3, 2, 0),
            Op::Return(3),
        ],
        4,
    );
    let body = &mut program.bodies[0];
    body.params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::Counted
        };
        1
    ];
    body.scalar[..2].fill(false);
    body.scalar_types[..2].fill(None);
    body.scalar_results[0] = None;
    let native = NativeProgram::compile(&program).expect("native move and arithmetic");
    assert!(native.supports_region(BodyId(0), 0));
    let mut state = native.start_region(BodyId(0)).expect("native region");
    let value = WzList::new(vec![GuestValue::Int(11)]);
    let storage = value.as_slice().as_ptr();
    state.write_native_object(0, NativeObject::Guest(GuestValue::List(value)));
    state.write(2, NativeValue::Int(3));
    state.write(3, NativeValue::Int(99));
    let mut depth = CallDepth::new(profile(1));
    let root = depth.admit().expect("root admission");
    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 8)
        .expect("compiled arithmetic trap");
    assert!(matches!(
        chunk,
        NativeChunk::Trapped(NativeTrap {
            body: BodyId(0),
            pc: 2,
            kind: NativeTrapKind::DivByZero,
        })
    ));
    let mut frames = state.into_continuation().frames;
    assert_eq!(frames.len(), 1);
    let frame = frames.pop().expect("current native frame");
    assert_eq!((frame.body, frame.pc), (BodyId(0), 2));
    assert!(frame.ownership.is_none());
    assert!(matches!(frame.slots[0], NativeSlot::Uninit));
    let NativeSlot::Owned(NativeObject::Guest(GuestValue::List(value))) = &frame.slots[1] else {
        panic!("the moved destination retains the original object")
    };
    assert_eq!(value.as_slice().as_ptr(), storage);
    assert!(matches!(value.as_slice(), [GuestValue::Int(11)]));
    // Nothing resumes at a trap, so its scalar operand and its destination
    // stay unpublished; only owners reach the unwind.
    assert!(matches!(frame.slots[2], NativeSlot::Uninit));
    assert!(matches!(frame.slots[3], NativeSlot::Uninit));
    depth.retire(root);
    assert_eq!(depth.active(), 0);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn native_sequential_calls_retire_before_the_next_admission() {
    let mut program = constant_call();
    let mut caller = scalar_program(
        vec![
            Op::Call(0, Callee::Fn(FnId(0)), 0, 0, 0),
            Op::Call(1, Callee::Fn(FnId(0)), 0, 0, 0),
            Op::AddInt(2, 0, 1),
            Op::Return(2),
        ],
        3,
    )
    .bodies
    .remove(0);
    caller.name = "sequential".into();
    program.bodies[0] = caller;
    let native = NativeProgram::compile(&program).expect("sequential native calls");
    assert_eq!(
        native.run_scalar_with_profile(BodyId(0), &[], profile(2)),
        Ok(NativeOutcome::Returned(NativeValue::Int(84)))
    );
}

#[test]
fn native_export_preserves_cross_window_borrow_origins_before_taking_owners() {
    let pool = Rc::new(RefCell::new(TreeFieldPool::default()));
    let mut state = NativeState::new(
        BodyId(0),
        3,
        Rc::new(HashMap::new()),
        Vec::<TreeSchema>::new().into(),
        Vec::<Vec<u8>>::new().into(),
        &pool,
    );
    state.write_native_object(
        0,
        NativeObject::Packed(PackedAggregate::new(PackedKind::Struct(StructId(77)))),
    );
    assert!(state.write_borrowed(1, 0));
    let mut depth = CallDepth::new(profile(2));
    let root = depth.admit().expect("root admission");
    state.enter_call(
        &NativeExit {
            pc: 2,
            dst: 2,
            start: 1,
            count: 1,
            target: 1,
            ..NativeExit::default()
        },
        2,
    );
    state.ownership = Some(CallOwnership::Guest(
        depth.admit().expect("child admission"),
    ));
    assert!(state.clone_object(1, 0));
    assert_eq!(state.call_frames[0].registers[1], SLOT_SHARED_PACKED_OBJECT);
    let mut frames = state.into_continuation().frames;
    assert!(matches!(
        frames[0].slots[0],
        NativeSlot::Owned(NativeObject::Packed(_))
    ));
    assert!(matches!(frames[0].slots[1], NativeSlot::Uninit));
    let child = frames.pop().expect("child continuation");
    assert!(matches!(
        child.slots[0],
        NativeSlot::Borrowed { frame: 0, reg: 0 }
    ));
    assert!(matches!(
        child.slots[1],
        NativeSlot::Owned(NativeObject::Packed(_))
    ));
    child.ownership.expect("child ownership").retire(&mut depth);
    depth.retire(root);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn native_borrowed_return_delivers_an_owner_before_retiring_the_callee() {
    let mut target = scalar_program(vec![Op::Return(0)], 1).bodies.remove(0);
    target.params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::Counted
        };
        1
    ];
    target.name = "identity".into();
    target.scalar.fill(false);
    target.scalar_types.fill(None);
    target.scalar_results.fill(None);
    target.result_scalar = None;
    let mut caller = scalar_program(
        vec![
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Borrow,
                },
            ),
            Op::Call(2, Callee::Fn(FnId(0)), 1, 1, 0),
            Op::Str(3, 0),
            Op::Return(3),
        ],
        4,
    )
    .bodies
    .remove(0);
    caller.params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::Counted
        };
        1
    ];
    caller.scalar.fill(false);
    caller.scalar_types.fill(None);
    caller.scalar_results.fill(None);
    caller.result_scalar = None;
    let program = Program {
        bodies: vec![caller, target],
        fns: vec![BodyId(1)],
        strings: vec!["boundary".into()],
        writebacks: vec![Vec::new()],
        ..Program::default()
    };
    let native = NativeProgram::compile(&program).expect("native borrowed call");
    let mut state = native.start_region(BodyId(0)).expect("caller region");
    state.write_native_object(
        0,
        NativeObject::Packed(PackedAggregate::new(PackedKind::Struct(StructId(77)))),
    );
    assert!(state.write_borrowed(1, 0));
    state.set_pc(1);
    let mut depth = CallDepth::new(profile(2));
    let root = depth.admit().expect("root admission");
    let (chunk, fuel) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 3)
        .expect("borrowed identity return");
    assert!(matches!(chunk, NativeChunk::VmFallback));
    assert_eq!(fuel, 2);
    assert_eq!(state.body, BodyId(0));
    assert_eq!(state.pc, 2);
    assert_eq!(depth.active(), 1);
    let frames = state.into_continuation().frames;
    assert!(matches!(
        frames[0].slots[0],
        NativeSlot::Owned(NativeObject::Packed(_))
    ));
    assert!(matches!(frames[0].slots[1], NativeSlot::Uninit));
    assert!(matches!(
        frames[0].slots[2],
        NativeSlot::Owned(NativeObject::Packed(_))
    ));
    depth.retire(root);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn native_closure_handoff_resumes_compiled_state_without_replaying_capture_preloads() {
    let program = scalar_program(
        vec![
            Op::Load(
                0,
                Operand {
                    place: Place {
                        root: Root::Capture(0),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Int(1, 0),
            Op::Int(2, 3),
            Op::JumpIfIntGe(1, 2, 6),
            Op::AddIntImm(0, 0, 1),
            Op::IncrementInt(1, 3),
            Op::Return(0),
        ],
        3,
    );
    let native = NativeProgram::compile(&program).expect("native scalar closure");
    assert!(!native.supports_region(BodyId(0), 0));
    assert!(native.supports_region(BodyId(0), 1));
    let mut state = native
        .start_closure(BodyId(0), &[NativeValue::Int(7)])
        .expect("seated captures");
    assert_eq!(state.pc, 1);
    let mut depth = CallDepth::new(profile(1));
    let root = depth.admit().expect("reserved child root");
    let (chunk, fuel) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 1)
        .expect("compiled closure yield");
    assert!(matches!(chunk, NativeChunk::Yielded));
    assert_eq!(fuel, 0);
    let mut frames = state.into_continuation().frames;
    assert_eq!(frames.len(), 1);
    let frame = frames.pop().expect("exported closure");
    assert_eq!(frame.pc, 3);
    assert!(frame.ownership.is_none());
    assert!(native.supports_region(frame.body, frame.pc as usize));
    let mut state = native.start_region(frame.body).expect("resume storage");
    state.set_pc(frame.pc as usize);
    for (reg, slot) in frame.slots.into_iter().enumerate() {
        match slot {
            NativeSlot::Uninit => {}
            NativeSlot::Scalar(value) => state.write(reg as Reg, value),
            _ => panic!("scalar closure keeps scalar slots"),
        }
    }
    let (chunk, fuel) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 4)
        .expect("compiled closure continuation");
    assert!(matches!(chunk, NativeChunk::Returned(NativeValue::Int(10))));
    assert_eq!(fuel, 2);
    assert_eq!(depth.active(), 1);
    depth.retire(root);
}

/// `Struct 77` wrapped `count` times around an empty variant, built in a loop.
fn wrapped_chain(count: i64) -> Program {
    let mut program = scalar_program(
        vec![
            Op::VariantRef(0, EnumId(0), 1),
            Op::Int(1, 0),
            Op::Int(2, count),
            Op::JumpIfIntGe(1, 2, 7),
            Op::Assign(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Call(0, Callee::Struct(StructId(77)), 3, 1, 0),
            Op::IncrementInt(1, 3),
            Op::Return(0),
        ],
        4,
    );
    program.enum_variant_arities = vec![vec![1, 0]];
    let body = &mut program.bodies[0];
    body.name = "chain".into();
    body.scalar = vec![false, true, true, false];
    body.scalar_types = vec![None, Some(ScalarType::Int), Some(ScalarType::Int), None];
    body.scalar_results = vec![
        None,
        Some(ScalarType::Int),
        Some(ScalarType::Int),
        None,
        None,
        None,
        Some(ScalarType::Int),
        None,
    ];
    body.result_scalar = None;
    program.writebacks.push(Vec::new());
    program
}

fn suspended_chain(native: &NativeProgram) -> NativeState {
    let mut state = native.start_region(BodyId(0)).expect("chain region");
    let mut depth = CallDepth::new(profile(1));
    let root = depth.admit().expect("root admission");
    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 1)
        .expect("suspend the chain");
    assert!(matches!(chunk, NativeChunk::Yielded));
    depth.retire(root);
    state
}

fn resumed_chain(native: &NativeProgram, frame: NativeContinuationFrame) -> NativeState {
    let mut state = native.start_region(frame.body).expect("resumed chain");
    state.set_pc(frame.pc as usize);
    for (reg, slot) in frame.slots.into_iter().enumerate() {
        match slot {
            NativeSlot::Uninit => {}
            NativeSlot::Scalar(value) => state.write(reg as Reg, value),
            NativeSlot::Owned(object) => state.write_native_object(reg as Reg, object),
            NativeSlot::Opaque | NativeSlot::Borrowed { .. } => {
                panic!("the chain keeps owned and scalar slots")
            }
        }
    }
    state
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_resident_continuation_keeps_tree_handles_and_a_fresh_one_refuses_before_mutation() {
    let program = wrapped_chain(3);
    let native = NativeProgram::compile(&program).expect("native tree chain");
    let mut depth = CallDepth::new(profile(1));
    let root = depth.admit().expect("root admission");

    let mut state = suspended_chain(&native);
    assert_eq!(state.pc(), 3);
    assert_eq!(state.registers[1], SLOT_TREE_OBJECT);
    let storage = Rc::clone(&state.tree_storage);
    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 8)
        .expect("resume in the arena");
    assert!(matches!(chunk, NativeChunk::VmFallback));
    assert_eq!(state.pc(), 7);
    let mut value = state.take_owned(0).expect("the finished chain");
    for _ in 0..3 {
        let GuestValue::Struct { id, fields } = value else {
            panic!("each iteration wraps the chain")
        };
        assert_eq!(id, StructId(77));
        value = fields.as_slice()[0].clone();
    }
    assert!(matches!(value, GuestValue::Enum { variant: 1, .. }));
    assert!(Rc::ptr_eq(&state.tree_storage, &storage));

    let mut frames = suspended_chain(&native).into_continuation().frames;
    assert_eq!(frames.len(), 1);
    let mut state = resumed_chain(&native, frames.pop().expect("suspended chain"));
    assert_eq!(state.registers[1], SLOT_OBJECT);
    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 8)
        .expect("resume in a fresh arena");
    assert!(matches!(chunk, NativeChunk::VmFallback));
    assert_eq!(state.pc(), 5);
    assert_eq!(state.tree_view.field_len, 0);
    assert!(state.take_owned(3).is_some());
    depth.retire(root);
}

fn reclaimable_tree_state() -> NativeState {
    let pool = Rc::new(RefCell::new(TreeFieldPool::default()));
    let mut state = NativeState::new(
        BodyId(0),
        3,
        Rc::new(HashMap::new()),
        vec![
            TreeSchema::simple(PackedKind::Struct(StructId(77)), &[SLOT_INT as u8])
                .expect("one scalar field"),
        ]
        .into(),
        vec![vec![SLOT_INT as u8]].into(),
        &pool,
    );
    {
        let mut tree = state.tree_storage.borrow_mut();
        tree.fields.reserve(8);
        tree.fields.extend([7, 11, 19]);
    }
    state.refresh_tree_view();
    reset_transitions();
    state
}

fn tree_frame(tag: i64) -> NativeCallFrame {
    NativeCallFrame {
        body: BodyId(1),
        registers: vec![0, SLOT_INT, 0, tag],
        call_pc: 7,
        pc: 8,
        dst: 0,
        arg_start: 0,
        arg_count: 0,
        ownership: None,
    }
}

fn assert_tree_arena_retained(state: &mut NativeState) {
    state.reclaim_tree_arena();
    assert_eq!(state.tree_storage.borrow().fields, [7, 11, 19]);
    assert_eq!(state.tree_view.field_len, 3);
    assert_eq!(transitions().tree_arena_resets, 0);
    assert_eq!(transitions().tree_reclaimed_fields, 0);
}

#[test]
fn tree_arena_reclamation_keeps_owned_and_borrowed_current_trees() {
    for tag in [SLOT_TREE_OBJECT, SLOT_TREE_BORROWED] {
        for slot in [1, 5] {
            let mut state = reclaimable_tree_state();
            state.registers[slot] = tag;
            assert_tree_arena_retained(&mut state);
            state.registers[slot] = SLOT_UNINIT;
            state.reclaim_tree_arena();
            assert_eq!(transitions().tree_arena_resets, 1);
            assert_eq!(transitions().tree_reclaimed_fields, 3);
        }
    }
}

#[test]
fn tree_arena_reclamation_keeps_every_outer_call_window() {
    for tag in [SLOT_TREE_OBJECT, SLOT_TREE_BORROWED] {
        for frame in 0..2 {
            for slot in [1, 3] {
                let mut state = reclaimable_tree_state();
                state.call_frames.push(tree_frame(SLOT_INT));
                state.call_frames.push(tree_frame(SLOT_INT));
                state.call_frames[frame].registers[slot] = tag;
                assert_tree_arena_retained(&mut state);
                state.call_frames[frame].registers[slot] = SLOT_UNINIT;
                state.reclaim_tree_arena();
                assert_eq!(transitions().tree_arena_resets, 1);
            }
        }
    }
}

#[test]
fn tree_arena_reclamation_keeps_every_staged_call_window() {
    for tag in [SLOT_TREE_OBJECT, SLOT_TREE_BORROWED] {
        for frame in 0..2 {
            for slot in [1, 3] {
                let mut state = reclaimable_tree_state();
                state.staged.push(tree_frame(SLOT_INT));
                state.staged.push(tree_frame(SLOT_INT));
                state.staged[frame].registers[slot] = tag;
                assert_tree_arena_retained(&mut state);
                state.staged[frame].registers[slot] = SLOT_UNINIT;
                state.reclaim_tree_arena();
                assert_eq!(transitions().tree_arena_resets, 1);
            }
        }
    }
}

#[test]
fn tree_arena_reclamation_keeps_the_staged_active_window() {
    for tag in [SLOT_TREE_OBJECT, SLOT_TREE_BORROWED] {
        for slot in [1, 3] {
            let mut state = reclaimable_tree_state();
            state.staged_active = Some((BodyId(1), vec![0, SLOT_INT, 0, SLOT_INT]));
            state.staged_active.as_mut().expect("staged active").1[slot] = tag;
            assert_tree_arena_retained(&mut state);
            state.staged_active.as_mut().expect("staged active").1[slot] = SLOT_UNINIT;
            state.reclaim_tree_arena();
            assert_eq!(transitions().tree_arena_resets, 1);
        }
    }
}

#[test]
fn tree_arena_reclamation_keeps_owned_and_borrowed_summaries() {
    for tag in [SLOT_TREE_OBJECT, SLOT_TREE_BORROWED] {
        let mut state = reclaimable_tree_state();
        state.summary = Some((0, tag));
        assert_tree_arena_retained(&mut state);
        state.summary = None;
        state.reclaim_tree_arena();
        assert_eq!(transitions().tree_arena_resets, 1);
    }
}

#[test]
fn tree_arena_reclamation_waits_for_an_exported_handle() {
    let mut state = reclaimable_tree_state();
    let exported = TreeAggregate {
        storage: Rc::clone(&state.tree_storage),
        schemas: Rc::clone(&state.tree_schemas),
        schema_tags: Rc::clone(&state.tree_schema_tags),
        handle: TreeAggregate::encode_handle(0, 0),
    };
    assert_tree_arena_retained(&mut state);
    assert!(matches!(
        exported.take_field(0),
        Some(NativeOwned::Scalar(NativeValue::Int(7)))
    ));
    assert_eq!(Rc::strong_count(&state.tree_storage), 1);
    state.reclaim_tree_arena();
    assert!(state.tree_storage.borrow().fields.is_empty());
    assert_eq!(transitions().tree_arena_resets, 1);
    assert_eq!(transitions().tree_reclaimed_fields, 3);
}

#[test]
fn tree_arena_reclamation_preserves_capacity_and_refreshes_the_view() {
    let mut state = reclaimable_tree_state();
    state.write(0, NativeValue::Int(SLOT_TREE_OBJECT));
    state.pc = 9;
    state.summary = Some((SLOT_TREE_BORROWED, SLOT_INT));
    let mut depth = CallDepth::new(profile(2));
    state.ownership = Some(CallOwnership::Guest(depth.admit().expect("root admission")));
    let capacity = state.tree_storage.borrow().fields.capacity();
    let fields = state.tree_view.fields;
    let schemas = state.tree_view.schemas;
    let schema_len = state.tree_view.schema_len;
    let enabled = state.tree_view.enabled;

    state.reclaim_tree_arena();

    let tree = state.tree_storage.borrow();
    assert!(tree.fields.is_empty());
    assert_eq!(tree.fields.capacity(), capacity);
    assert_eq!(state.tree_view.fields, fields);
    assert_eq!(state.tree_view.fields, tree.fields.as_ptr().cast_mut());
    assert_eq!(state.tree_view.field_len, 0);
    assert_eq!(state.tree_view.field_capacity, capacity as u64);
    assert_eq!(state.tree_view.schemas, schemas);
    assert_eq!(state.tree_view.schema_len, schema_len);
    assert_eq!(state.tree_view.enabled, enabled);
    assert_eq!(state.read(0), Some(NativeValue::Int(SLOT_TREE_OBJECT)));
    assert_eq!(state.pc, 9);
    assert_eq!(state.summary, Some((SLOT_TREE_BORROWED, SLOT_INT)));
    assert_eq!(depth.active(), 1);
    state
        .ownership
        .take()
        .expect("unchanged permit")
        .retire(&mut depth);
    assert_eq!(depth.active(), 0);
    assert_eq!(transitions().tree_arena_resets, 1);
    assert_eq!(transitions().tree_reclaimed_fields, 3);
}

#[test]
fn tree_arena_reclamation_skips_empty_storage() {
    let mut state = reclaimable_tree_state();
    state.tree_storage.borrow_mut().fields.clear();
    state.refresh_tree_view();
    let capacity = state.tree_view.field_capacity;
    state.registers[5] = SLOT_TREE_OBJECT;
    state.summary = Some((0, SLOT_TREE_BORROWED));

    state.reclaim_tree_arena();

    assert_eq!(state.tree_view.field_len, 0);
    assert_eq!(state.tree_view.field_capacity, capacity);
    assert_eq!(transitions().tree_arena_resets, 0);
    assert_eq!(transitions().tree_reclaimed_fields, 0);
}

#[test]
fn tree_arena_reclamation_synchronizes_appends_before_testing_empty() {
    let mut state = reclaimable_tree_state();
    {
        let mut tree = state.tree_storage.borrow_mut();
        tree.fields.clear();
        for (slot, value) in tree.fields.spare_capacity_mut().iter_mut().zip([29, 31]) {
            slot.write(value);
        }
    }
    state.tree_view.field_len = 2;

    state.reclaim_tree_arena();

    assert!(state.tree_storage.borrow().fields.is_empty());
    assert_eq!(state.tree_view.field_len, 0);
    assert_eq!(transitions().tree_arena_resets, 1);
    assert_eq!(transitions().tree_reclaimed_fields, 2);
}

#[test]
fn tree_arena_reclamation_allows_repeated_storage_reuse() {
    let mut state = reclaimable_tree_state();
    let capacity = state.tree_view.field_capacity;
    let fields = state.tree_view.fields;
    state.reclaim_tree_arena();
    for value in [41, 43, 47] {
        let tree = TreeAggregate::append(
            Rc::clone(&state.tree_storage),
            Rc::clone(&state.tree_schemas),
            Rc::clone(&state.tree_schema_tags),
            0,
            [TreeField::scalar(NativeValue::Int(value))],
        )
        .expect("reused arena");
        state.refresh_tree_view();
        assert_eq!(tree.handle, TreeAggregate::encode_handle(0, 0));
        assert!(matches!(
            tree.take_field(0),
            Some(NativeOwned::Scalar(NativeValue::Int(found))) if found == value
        ));
        state.reclaim_tree_arena();
        assert!(state.tree_storage.borrow().fields.is_empty());
        assert_eq!(state.tree_view.field_len, 0);
        assert_eq!(state.tree_view.field_capacity, capacity);
        assert_eq!(state.tree_view.fields, fields);
    }
    assert_eq!(transitions().tree_arena_resets, 4);
    assert_eq!(transitions().tree_reclaimed_fields, 6);
}

#[test]
fn tree_arena_reclamation_ignores_retired_register_windows() {
    let mut state = reclaimable_tree_state();
    state
        .register_pool
        .push(vec![0, SLOT_TREE_OBJECT, 0, SLOT_TREE_BORROWED]);

    state.reclaim_tree_arena();

    assert!(state.tree_storage.borrow().fields.is_empty());
    assert_eq!(state.register_pool.len(), 1);
    assert_eq!(transitions().tree_arena_resets, 1);
    assert_eq!(transitions().tree_reclaimed_fields, 3);
}

const LINEAR_TEMPLATE: &str = include_str!(
    "../../../tests/fixtures/embedded/templates/memory/a_tree_loop_that_outlives_its_quantum_stays_linear-01.wzi"
);

fn template(links: u32, depth: u32, calls: u32) -> String {
    LINEAR_TEMPLATE
        .replace("__COUNT__", &links.to_string())
        .replace("__DEPTH__", &depth.to_string())
        .replace("__CALLS__", &calls.to_string())
}

/// What a run through the VM shows, and the capacity of the largest tree
/// arena buffer its native program got back. Without the arena handoff every
/// resume starts a fresh arena, so no arena outgrows one quantum's trees.
#[derive(PartialEq, Eq, Debug)]
struct Run {
    stdout: String,
    failure: Option<String>,
    arena_capacity: usize,
}

fn run_through_vm(source: &str, profile: ExecutionProfile, native_tier: bool) -> Run {
    let module =
        crate::project::analyze_source("main", "main.wzi", source.to_string()).expect("analyzes");
    let session = crate::api::Session::from_modules(vec![module], 0).expect("program session");
    let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&session.checked, &units).expect("program compiles");
    let native = NativeProgram::compile(&program).expect("program lowers natively");
    let main = session.checked.main_fn().expect("program main");
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let failure = {
        let mut driver = crate::runtime::ProductionDriver::new(
            Vec::new(),
            crate::interp::eval::TEST_SEED,
            &mut stdout,
            &mut stderr,
        );
        let mut vm = if native_tier {
            crate::vm::Vm::new_native_with_profile(
                &program,
                &session.checked,
                &mut driver,
                &native,
                profile,
            )
        } else {
            crate::vm::Vm::new_with_profile(&program, &session.checked, &mut driver, profile)
        }
        .expect("program matches its check");
        vm.call_named_fn(main)
            .err()
            .map(|panic| crate::interp::render_panic(&panic, &units))
    };
    let arena_capacity = native
        .tree_field_pool
        .borrow()
        .buffer
        .as_ref()
        .map_or(0, Vec::capacity);
    Run {
        stdout: String::from_utf8(stdout).expect("utf-8 output"),
        failure,
        arena_capacity,
    }
}

/// Runs natively and on the VM, which must agree, and returns the native run.
fn agreed(source: &str, profile: ExecutionProfile) -> Run {
    let native = run_through_vm(source, profile, true);
    let vm = run_through_vm(source, profile, false);
    assert_eq!((&native.stdout, &native.failure), (&vm.stdout, &vm.failure));
    native
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_suspended_continuation_resumes_its_trees_in_their_arena() {
    let run = agreed(&template(20_000, 1, 0), ExecutionProfile::default());
    assert_eq!(run.stdout, "true 1\n");
    assert!(run.arena_capacity >= 20_000, "{run:?}");
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn every_frame_of_a_suspended_recursion_resumes_in_its_arena() {
    let run = agreed(&template(0, 15, 100), ExecutionProfile::default());
    assert_eq!(run.stdout, "false 101\n");
    assert_eq!(run.failure, None);
    assert!(run.arena_capacity >= 131_070, "{run:?}");
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_resource_limit_after_a_resumed_recursion_unwinds_in_its_arena() {
    let run = agreed(&template(0, 15, 100), profile(64));
    assert_eq!(run.stdout, "");
    let failure = run
        .failure
        .as_deref()
        .expect("the descent exceeds the limit");
    assert!(
        failure.starts_with("resource limit reached: guest-call-depth (limit 64, attempted 65)\n"),
        "{failure}"
    );
    assert!(run.arena_capacity >= 131_070, "{run:?}");
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_trap_after_a_suspended_tree_loop_unwinds_in_its_arena() {
    let run = agreed(
        include_str!(
            "../../../tests/fixtures/embedded/programs/memory/a_trap_after_a_suspended_tree_loop_matches_the_vm-01.wzi"
        ),
        ExecutionProfile::default(),
    );
    let failure = run.failure.as_deref().expect("the chain traps");
    assert!(
        failure.starts_with("panic: Int overflow in `+`\n"),
        "{failure}"
    );
    assert!(run.arena_capacity >= 20_000, "{run:?}");
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_cancelled_task_with_a_suspended_tree_loop_unwinds_in_its_arena() {
    let run = agreed(
        include_str!(
            "../../../tests/fixtures/embedded/programs/memory/a_cancelled_task_with_a_suspended_tree_loop_matches_the_vm-01.wzi"
        ),
        ExecutionProfile::default(),
    );
    let failure = run.failure.as_deref().expect("the failing child re-raises");
    assert!(
        failure.starts_with("panic: child failed after 199990000\n"),
        "{failure}"
    );
    // Without the handoff one quantum's links fit a 4,096-field buffer, and a
    // finished chain needs 2,000,001 fields.
    assert!((8_000..2_000_000).contains(&run.arena_capacity), "{run:?}");
}

/// A spawn a zero allowance refuses: a host entry with a transferred resource
/// is refused, its exempt close runs a native spawning loop, and the loop's
/// first spawn refuses the prepared child's root before anything is published.
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_spawn_refused_at_zero_allowance_publishes_nothing() {
    let source = include_str!(
        "../../../tests/fixtures/embedded/programs/native_direct_calls/a_spawn_refused_at_zero_allowance_publishes_nothing-02.wzi"
    );
    let module =
        crate::project::analyze_source("main", "main.wzi", source.to_string()).expect("analyzes");
    let session = crate::api::Session::from_modules(vec![module], 0).expect("program session");
    let checked = &session.checked;
    let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(checked, &units).expect("program compiles");
    let native = NativeProgram::compile(&program).expect("program lowers natively");
    let named = |name: &str| {
        FnId(
            checked
                .world
                .fns
                .iter()
                .position(|info| info.module == checked.entry && info.name == name)
                .expect("fixture function") as u32,
        )
    };
    let marker = StructId(
        checked
            .world
            .structs
            .iter()
            .position(|info| info.module == checked.entry && info.name == "Marker")
            .expect("fixture resource") as u32,
    );
    let run = |native_tier: bool| {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        crate::native::reset_transitions();
        let failure = {
            let mut driver = crate::runtime::ProductionDriver::new(
                Vec::new(),
                crate::interp::eval::TEST_SEED,
                &mut stdout,
                &mut stderr,
            );
            let mut vm = if native_tier {
                crate::vm::Vm::new_native_with_profile(
                    &program,
                    checked,
                    &mut driver,
                    &native,
                    profile(0),
                )
            } else {
                crate::vm::Vm::new_with_profile(&program, checked, &mut driver, profile(0))
            }
            .expect("a supported profile");
            let marker = GuestValue::Struct {
                id: marker,
                fields: Heap::new(vec![GuestValue::str("first")]),
            };
            vm.call_named_fn_with(named("own"), vec![marker])
                .expect_err("the host entry is refused")
        };
        (
            String::from_utf8(stdout).expect("utf-8 output"),
            failure,
            crate::native::transitions(),
        )
    };
    let (vm_output, vm_failure, _) = run(false);
    let (output, failure, transitions) = run(true);
    assert_eq!(output, vm_output);
    assert_eq!(failure, vm_failure);
    assert_eq!(output, "closed first\n");
    let FailureCause::ResourceLimit(entry) = &failure.cause else {
        panic!("the host entry is refused: {failure:?}")
    };
    assert_eq!((entry.limit, entry.attempted), (0, 1));
    assert_eq!(entry.site, FailureSite::HostEntry);
    let [child] = failure.suppressed.as_slice() else {
        panic!("the refused spawn is the one suppressed failure: {failure:?}")
    };
    let FailureCause::ResourceLimit(root) = &child.cause else {
        panic!("the prepared child's root is refused: {child:?}")
    };
    assert_eq!((root.limit, root.attempted), (0, 1));
    assert_ne!(root.task, TaskKey::ROOT);
    assert_eq!(transitions.spawn_exits, 1, "{transitions:?}");
}

/// Staging checks both windows a direct call hands over. A callee window
/// outside the entry's direct-call windows fails the chunk before any permit
/// is taken or any frame changes; a window inside them stages the call and
/// admits its one permit.
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn stage_call_refuses_a_window_outside_the_direct_call_windows() {
    let program = constant_call();
    let native = NativeProgram::compile(&program).expect("native program");
    let stage = |inside: bool| {
        let mut state = native.start(BodyId(0), &[]).expect("root state");
        let mut windows = vec![0_i64; 4];
        let stray = [0_i64; 2];
        state.machine_base = windows.as_mut_ptr();
        // SAFETY: one past the end of `windows`.
        state.machine_end = unsafe { state.machine_base.add(windows.len()) };
        state.machine_stride = 2;
        let caller = state.registers.as_ptr();
        let callee = if inside {
            windows.as_ptr()
        } else {
            stray.as_ptr()
        };
        // SAFETY: `state` is live and exclusively borrowed, and both windows
        // outlive the call.
        unsafe { stage_call(&raw mut state, caller, 0, 1, 0, 0, 0, 0, callee, 1, 1, 1) };
        state.machine_base = std::ptr::null_mut();
        state.machine_end = std::ptr::null_mut();
        let mut depth = CallDepth::new(profile(4));
        let root = depth.admit().expect("root admission");
        let admitted = state.admit_staged_calls(&mut depth);
        (state, depth, root, admitted)
    };

    let (mut state, mut depth, root, admitted) = stage(true);
    assert_eq!(admitted, Ok(()));
    assert_eq!(depth.active(), 2);
    assert_eq!(state.body, BodyId(1));
    assert_eq!(state.call_frames.len(), 1);
    state
        .ownership
        .take()
        .expect("the callee's permit")
        .retire(&mut depth);
    depth.retire(root);
    assert_eq!(depth.active(), 0);

    let (state, mut depth, root, admitted) = stage(false);
    assert_eq!(
        admitted,
        Err("a direct call staged an invalid register window".to_string())
    );
    assert_eq!(depth.active(), 1);
    assert_eq!(state.body, BodyId(0));
    assert!(state.call_frames.is_empty());
    assert_eq!(state.registers.len(), 2);
    depth.retire(root);
    assert_eq!(depth.active(), 0);
}

/// A captured variable lives in a cell register that a native region carries
/// from its entry to the VM: a resume entry keeps the cell's own tag, not the
/// scalar kind of what the cell holds, so the VM reads the callback's update.
/// Every native entry of `main` lies after its call to `run`, and the native run
/// starts one region and exports one state to a VM frame. Only `main`'s region
/// exports here (`first`'s returns owning nothing, and `run` and the callback
/// have no entry), so compiled code resumed `main` after the callback.
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_cell_register_keeps_its_cell_across_a_native_region() {
    let source = include_str!(
        "../../../tests/fixtures/embedded/programs/run/ordinary_arguments_snapshot_before_later_inout_and_callback_mutation-02.wzi"
    );
    let module =
        crate::project::analyze_source("main", "main.wzi", source.to_string()).expect("analyzes");
    let session = crate::api::Session::from_modules(vec![module], 0).expect("program session");
    let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&session.checked, &units).expect("program compiles");
    let native = NativeProgram::compile(&program).expect("program lowers natively");
    let body = |name: &str| {
        let index = program
            .bodies
            .iter()
            .position(|body| body.name == name)
            .expect("fixture function");
        BodyId(index as u32)
    };
    let (main, run) = (body("main"), body("run"));
    let call = program
        .body(main)
        .code
        .iter()
        .position(|op| {
            matches!(*op, Op::Call(_, Callee::Fn(id), _, _, _) if program.fn_body(id) == Some(run))
        })
        .expect("main calls run");
    let entries: Vec<_> = (0..program.body(main).code.len())
        .filter(|pc| native.supports_region(main, *pc))
        .collect();
    assert!(
        !entries.is_empty() && entries.iter().all(|pc| *pc > call),
        "{entries:?}"
    );

    crate::native::reset_transitions();
    let natively = run_through_vm(source, ExecutionProfile::default(), true);
    let transitions = crate::native::transitions();
    let vm = run_through_vm(source, ExecutionProfile::default(), false);
    assert_eq!(vm.stdout, "1\n2\n");
    assert_eq!((natively.stdout, natively.failure), (vm.stdout, vm.failure));
    assert_eq!(
        (transitions.region_starts, transitions.exports),
        (1, 1),
        "{transitions:?}"
    );
}

/// The VM runs a `match` whose value is a call's argument and native code
/// starts at the call, so the argument comes from the VM's frame; the callee
/// then overflows on the selected arm's value and traps as on the VM. Typed by
/// the match's unreachable last write, the argument reached the callee as 0,
/// which does not overflow.
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_matched_call_argument_that_overflows_traps_like_the_vm() {
    let source = "fn twice(n: Int) -> Int {\n    n * 2\n}\n\nfn main() uses io {\n    print(\"{twice(match Some(7) { Some(_) => 4611686018427387904, _ => 5 })}\")\n}\n";
    let natively = run_through_vm(source, ExecutionProfile::default(), true);
    let vm = run_through_vm(source, ExecutionProfile::default(), false);
    assert!(
        vm.failure
            .as_deref()
            .is_some_and(|failure| failure.contains("overflow")),
        "{vm:?}"
    );
    assert_eq!((natively.stdout, natively.failure), (vm.stdout, vm.failure));
}

/// Recurses in 4 KiB frames until the stack pointer is at or below `stop`, then
/// calls `run` there.
#[inline(never)]
fn below(stop: usize, run: &mut dyn FnMut()) {
    let pad = [0_u8; 4096];
    let here = std::hint::black_box(&raw const pad) as usize;
    if here <= stop {
        run();
    } else {
        below(stop, run);
    }
    std::hint::black_box(&pad);
}

/// The helpers a direct frame calls run at the stack floor with room to spare:
/// tree construction, field projection, variant tests and releases in a
/// recursive build and sum, and `stage_call` when a 297-deep chain yields in its
/// innermost loop. Each program starts ever closer to the thread's low bound
/// plus the reserve, 2 KiB at a time, until its direct calls stop; the last run
/// that still made direct calls made them down to the floor, and each run
/// matches the VM. A reserve without its guard and helper headroom overflows
/// here instead (the evidence's `c7-headroom` control).
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn helpers_called_at_the_stack_floor_fit_in_the_reserve() {
    let programs: [(&'static str, ExecutionProfile, u64); 2] = [
        (
            include_str!(
                "../../../tests/fixtures/embedded/programs/memory/a_yield_inside_nested_native_calls_returns_without_fallback-01.wzi"
            ),
            ExecutionProfile::default(),
            81_880,
        ),
        (
            include_str!(
                "../../../tests/fixtures/embedded/programs/native_direct_calls/a_yield_inside_a_nested_direct_call_resumes_with_the_same_permits-01.wzi"
            ),
            profile(300),
            297,
        ),
    ];
    for (source, profile, calls) in programs {
        let expected = run_through_vm(source, profile, false);
        std::thread::Builder::new()
            .stack_size(1024 * 1024)
            .spawn(move || {
                let module = crate::project::analyze_source("main", "main.wzi", source.to_string())
                    .expect("analyzes");
                let session =
                    crate::api::Session::from_modules(vec![module], 0).expect("program session");
                let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
                let program =
                    crate::vm::compile(&session.checked, &units).expect("program compiles");
                let native = NativeProgram::compile(&program).expect("program lowers natively");
                let main = session.checked.main_fn().expect("program main");
                let top = 0_u8;
                let top = std::hint::black_box(&raw const top) as usize;
                let low = stack::stack_low_below(top).expect("the platform reports stack bounds");
                let mut at_floor = None;
                for margin in (0..=64).rev().map(|step| step * 2 * 1024) {
                    let mut observed = None;
                    below(low + native.stack_reserve + margin, &mut || {
                        let mut stdout = Vec::new();
                        let mut stderr = Vec::new();
                        crate::native::reset_transitions();
                        let failure = {
                            let mut driver = crate::runtime::ProductionDriver::new(
                                Vec::new(),
                                crate::interp::eval::TEST_SEED,
                                &mut stdout,
                                &mut stderr,
                            );
                            let mut vm = crate::vm::Vm::new_native_with_profile(
                                &program,
                                &session.checked,
                                &mut driver,
                                &native,
                                profile,
                            )
                            .expect("program matches its check");
                            vm.call_named_fn(main)
                                .err()
                                .map(|panic| crate::interp::render_panic(&panic, &units))
                        };
                        observed = Some((
                            String::from_utf8(stdout).expect("utf-8 output"),
                            failure,
                            crate::native::transitions().call_exits,
                        ));
                    });
                    let (stdout, failure, call_exits) = observed.expect("the run was made");
                    assert_eq!(
                        (&stdout, &failure),
                        (&expected.stdout, &expected.failure),
                        "{margin}"
                    );
                    if call_exits >= calls {
                        break;
                    }
                    at_floor = Some((margin, call_exits));
                }
                let (margin, call_exits) = at_floor.expect("some run made direct calls");
                assert!(margin < 64 * 2 * 1024, "the direct calls never stopped");
                assert!(call_exits > 0, "{margin}: the floor routed no call");
            })
            .expect("a 1 MiB thread")
            .join()
            .expect("every run stays on its host stack");
    }
}
