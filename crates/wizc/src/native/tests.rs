use std::collections::HashSet;

use cranelift::codegen::ir::UserFuncName;
use cranelift::prelude::{
    Block, FunctionBuilder, FunctionBuilderContext, InstBuilder, Signature, Type, Value, isa, types,
};

use crate::ast::ClosureId;
use crate::check::types::{EnumId, FnId, ModuleId, StructId};
use crate::check::world::Builtin;
use crate::execution::CallOwnership;
use crate::interp::value::{Heap, TaskResult, Value as GuestValue, WzList};
use crate::span::Span;
use crate::vm::code::{Body, CaptureSrc, Mode as OperandMode, Operand, Place, Proj, Root};

use super::aggregates::{
    NativeIntMap, NativeIntMapData, PackedAggregate, PackedKind, TreeAggregate, TreeField,
    TreeStorage, packed_node_count_fits, tree_field_count_fits,
};
use super::dataflow::{
    entry_reaches_without_write, op_successors, reaching_writes, unique_reaching_assignment,
};
use super::eligibility::list_index;
use super::fusion::{FusedStruct, fused_struct_projects};
use super::guards::{
    ListGuard, ListGuards, guarded_loop_entries, invalidates_list_root, native_list_guards,
    native_resume_points,
};
use super::helpers::{materialize_tree_construction, take_materialized_slot};
use super::objects::NativeCallFrame;
use super::preparation::{borrowed_list_origin, register_kinds, scalar_kind_at};
use super::regions::{guaranteed_tree_value, loop_regions};
use super::registers::{abnormal_cleanup_publication, initialized_registers, preserved_registers};
use super::sign::SignFacts;
use super::tasks::{NativeScalarClosure, NativeTaskArena};
use super::*;

fn materialized_tree_state() -> NativeState {
    let kind = PackedKind::Struct(StructId(77));
    let schemas: Rc<[TreeSchema]> =
        vec![TreeSchema::simple(kind, &[SLOT_INT as u8]).expect("one field")].into();
    let schema_tags: Rc<[Vec<u8>]> = vec![vec![SLOT_INT as u8]].into();
    let pool = Rc::new(RefCell::new(TreeFieldPool::default()));
    let mut state = NativeState::new(
        BodyId(0),
        2,
        Rc::new(HashMap::new()),
        schemas,
        schema_tags,
        &pool,
    );
    state.materialize_elided_allocations = true;
    state
}

fn returning(value: Type, isa: &dyn isa::TargetIsa) -> cranelift::codegen::ir::Function {
    let mut signature = Signature::new(isa.default_call_conv());
    signature.returns.push(AbiParam::new(types::I64));
    let mut function =
        cranelift::codegen::ir::Function::with_name_signature(UserFuncName::default(), signature);
    let mut context = FunctionBuilderContext::new();
    let mut builder = FunctionBuilder::new(&mut function, &mut context);
    let block = builder.create_block();
    builder.switch_to_block(block);
    builder.seal_block(block);
    let result = builder.ins().iconst(value, 1);
    builder.ins().return_(&[result]);
    builder.finalize(isa.frontend_config());
    function
}

#[test]
fn the_native_target_verifies_what_it_compiles_and_refuses_malformed_code() {
    let isa = native_isa().expect("the host is a native target");
    assert!(isa.flags().enable_verifier());
    let compile = |value| {
        let mut context = cranelift::codegen::Context::for_function(returning(value, &*isa));
        context
            .compile(&*isa, &mut Default::default())
            .map(|_| ())
            .map_err(|error| error.inner)
    };
    compile(types::I64).expect("a well-typed return compiles");
    let refused = compile(types::I32).expect_err("an I32 returned as I64 is malformed");
    assert!(
        matches!(refused, cranelift::codegen::CodegenError::Verifier(_)),
        "{refused:?}"
    );
}

#[test]
fn borrow_owner_does_not_confuse_object_and_tree_handles() {
    let mut state = materialized_tree_state();
    state.registers.resize(6, 0);
    for slot in state.registers.as_chunks_mut::<2>().0.iter_mut() {
        slot[1] = SLOT_UNINIT;
    }
    state.write_native_object(
        0,
        NativeObject::Guest(GuestValue::List(WzList::new(vec![GuestValue::Unit]))),
    );
    state.tree_storage.borrow_mut().fields.push(9);
    state.refresh_tree_view();
    state.registers[2] = 0;
    state.registers[3] = SLOT_TREE_OBJECT;

    assert!(state.write_borrowed(2, 1));
    assert_eq!(state.registers[5], SLOT_TREE_BORROWED);
    let frames = state.into_continuation().frames;
    assert!(matches!(
        frames[0].slots[2],
        NativeSlot::Borrowed { frame: 0, reg: 1 }
    ));
}

#[test]
fn compact_task_arena_reuses_a_slot_after_the_last_handle() {
    let arena = Rc::new(RefCell::new(NativeTaskArena::default()));
    let task = NativeScalarTask::new(arena.clone());
    let shared = task.clone();
    assert_eq!(arena.borrow().entries.len(), 1);

    drop(task);
    assert!(arena.borrow().entries[0].is_some());
    drop(shared);
    assert!(arena.borrow().entries[0].is_none());

    let reused = NativeScalarTask::new(arena.clone());
    assert_eq!(reused.handle.index, 0);
    assert_eq!(arena.borrow().entries.len(), 1);
    drop(reused);
    for _ in 0..10_000 {
        drop(NativeScalarTask::new(arena.clone()));
    }
    let arena = arena.borrow();
    assert_eq!(arena.entries.len(), 1);
    assert_eq!(arena.free, [0]);
}

#[test]
fn retiring_a_materialized_compact_task_keeps_its_guest_result() {
    let arena = Rc::new(RefCell::new(NativeTaskArena::default()));
    let task = NativeScalarTask::new(arena.clone());
    task.set_done(NativeValue::Int(42));
    let GuestValue::Task(result) = task.into_value() else {
        panic!("a compact task materializes as a guest task")
    };

    assert!(arena.borrow().entries[0].is_none());
    assert!(matches!(
        &*result.borrow(),
        TaskResult::Done(GuestValue::Int(42))
    ));
}

#[test]
fn joining_a_compact_task_consumes_its_handle() {
    let mut state = materialized_tree_state();
    state.materialize_elided_allocations = false;
    let task = NativeScalarTask::new(state.task_arena());
    task.set_done(NativeValue::Int(42));
    state.write_native_object(0, NativeObject::ScalarTask(task));
    let state_ptr = std::ptr::from_mut(&mut state);

    // SAFETY: `state_ptr` comes from the live state borrowed exclusively
    // for this helper call.
    assert_eq!(unsafe { task_join(state_ptr, 1, 0) }, HELPER_SUCCESS);
    assert_eq!(state.registers[1], SLOT_UNINIT);
    assert_eq!(state.read(1), Some(NativeValue::Int(42)));
    let arena = state
        .task_arena
        .as_ref()
        .expect("a published task")
        .borrow();
    assert!(arena.entries[0].is_none());
    assert_eq!(arena.free, [0]);
}

#[test]
fn materialized_tree_construction_replaces_an_opaque_destination() {
    let mut state = materialized_tree_state();
    state.registers = vec![7, SLOT_INT, 0, SLOT_OPAQUE];
    assert!(materialize_tree_construction(&mut state, 1, 0, 1, 0,));
    assert_eq!(state.registers[1], SLOT_UNINIT);
    let value = take_materialized_slot(&mut state, 1).expect("constructed");
    let GuestValue::Struct { id, fields } = value else {
        panic!("materialized construction returned the wrong value")
    };
    assert_eq!(id, StructId(77));
    assert!(matches!(fields.as_slice(), [GuestValue::Int(7)]));
}

#[test]
fn materialized_tree_fallback_does_not_consume_a_source() {
    let mut state = materialized_tree_state();
    state.registers = vec![123, SLOT_OBJECT, 0, SLOT_UNINIT];
    let before = state.registers.clone();
    assert!(!materialize_tree_construction(&mut state, 1, 0, 1, 0,));
    assert_eq!(state.registers, before);
    assert!(state.objects.is_empty());
}

fn call_tree_helper(
    state: &mut NativeState,
    registers: *mut i64,
    register_count: u32,
    dst: u32,
    start: u32,
    count: u32,
    schema: u32,
) -> i32 {
    // SAFETY: the state reference supplies the live exclusive state required
    // by the helper; it validates the opaque register pointer before use.
    unsafe {
        construct_tree_at(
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

#[test]
fn tree_helper_bounds_and_uses_only_state_owned_register_windows() {
    let kind = PackedKind::Struct(StructId(77));
    let schemas: Rc<[TreeSchema]> =
        vec![TreeSchema::simple(kind, &[SLOT_INT as u8]).expect("one field")].into();
    let schema_tags: Rc<[Vec<u8>]> = vec![vec![SLOT_INT as u8]].into();
    let pool = Rc::new(RefCell::new(TreeFieldPool::default()));
    let mut state = NativeState::new(
        BodyId(0),
        2,
        Rc::new(HashMap::new()),
        schemas,
        schema_tags,
        &pool,
    );
    state.materialize_elided_allocations = false;
    state.write(0, NativeValue::Int(7));
    let registers = state.registers.as_mut_ptr();
    assert_eq!(
        call_tree_helper(&mut state, registers, 2, 1, 0, 1, 0),
        HELPER_SUCCESS
    );
    assert_eq!(state.read(0), None);
    let value = state.take_owned(1).expect("constructed tree");
    let GuestValue::Struct { id, fields } = value else {
        panic!("tree helper returned the wrong value")
    };
    assert_eq!(id, StructId(77));
    assert!(matches!(fields.as_slice(), [GuestValue::Int(7)]));

    state.materialize_elided_allocations = true;
    state.write(0, NativeValue::Int(8));
    state.registers[3] = SLOT_OPAQUE;
    let registers = state.registers.as_mut_ptr();
    assert_eq!(
        call_tree_helper(&mut state, registers, 2, 1, 0, 1, 0),
        HELPER_SUCCESS
    );
    assert_eq!(state.read(0), None);
    let value = state.take_owned(1).expect("materialized tree");
    let GuestValue::Struct { id, fields } = value else {
        panic!("tree helper returned the wrong materialized value")
    };
    assert_eq!(id, StructId(77));
    assert!(matches!(fields.as_slice(), [GuestValue::Int(8)]));

    let mut alien = [0_i64; 4];
    assert_eq!(
        call_tree_helper(&mut state, alien.as_mut_ptr(), 2, 1, 0, 1, 0),
        HELPER_FALLBACK
    );
    let interior = state.registers.as_mut_ptr().wrapping_add(2);
    let before = state.registers.clone();
    assert_eq!(
        call_tree_helper(&mut state, interior, 1, 0, 0, 1, 0),
        HELPER_FALLBACK
    );
    assert_eq!(state.registers, before);
}

#[test]
fn tree_helper_rejects_inconsistent_schema_metadata() {
    let mut state = materialized_tree_state();
    state.materialize_elided_allocations = false;
    state.write(0, NativeValue::Int(7));

    state.tree_schema_tags = Vec::<Vec<u8>>::new().into();
    let registers = state.registers.as_mut_ptr();
    assert_eq!(
        call_tree_helper(&mut state, registers, 2, 1, 0, 1, 0),
        HELPER_FALLBACK
    );
    assert_eq!(state.read(0), Some(NativeValue::Int(7)));

    state.tree_schema_tags = vec![Vec::new()].into();
    let registers = state.registers.as_mut_ptr();
    assert_eq!(
        call_tree_helper(&mut state, registers, 2, 1, 0, 1, 0),
        HELPER_FALLBACK
    );
    assert_eq!(state.read(0), Some(NativeValue::Int(7)));
}

#[test]
fn cyclic_tree_schema_metadata_is_rejected() {
    let kind = PackedKind::Struct(StructId(77));
    let schemas = [TreeSchema::wrapper(kind, 0)];
    assert_eq!(TreeAggregate::storage_schema(&schemas, 0), None);
}

#[test]
fn unsupported_spawn_keeps_the_source_owner() {
    let mut state = materialized_tree_state();
    state.write(0, NativeValue::Int(41));
    let before = state.registers.clone();
    assert!(state.take_spawn(1, 0).is_none());
    assert!(state.take_spawn(2, 0).is_none());
    assert_eq!(state.registers, before);
    assert!(state.call_frames.is_empty());
}

#[test]
fn cloning_a_suspended_borrow_retags_the_saved_owner() {
    let mut state = materialized_tree_state();
    state.write_native_object(
        0,
        NativeObject::Packed(PackedAggregate::new(PackedKind::Struct(StructId(77)))),
    );
    let parent = std::mem::replace(&mut state.registers, vec![0, SLOT_UNINIT, 0, SLOT_UNINIT]);
    state.registers[0] = parent[0];
    state.registers[1] = SLOT_PACKED_BORROWED;
    state.call_frames.push(NativeCallFrame {
        body: BodyId(0),
        registers: parent,
        call_pc: 0,
        pc: 1,
        dst: 1,
        arg_start: 1,
        arg_count: 1,
        ownership: None,
    });

    assert!(state.clone_object(1, 0));
    assert_eq!(state.call_frames[0].registers[1], SLOT_SHARED_PACKED_OBJECT);
    assert_eq!(state.registers[1], SLOT_SHARED_PACKED_BORROWED);
    assert_eq!(state.registers[3], SLOT_SHARED_PACKED_OBJECT);
}

#[test]
fn native_calls_transfer_arguments_and_reuse_heap_windows() {
    let pool = Rc::new(RefCell::new(TreeFieldPool::default()));
    let mut state = NativeState::new(
        BodyId(0),
        3,
        Rc::new(HashMap::new()),
        Vec::<TreeSchema>::new().into(),
        Vec::<Vec<u8>>::new().into(),
        &pool,
    );
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    for value in 0..10_000 {
        state.write(0, NativeValue::Int(value));
        state.enter_call(
            &NativeExit {
                pc: 6,
                dst: 2,
                start: 0,
                count: 1,
                target: 1,
                ..NativeExit::default()
            },
            1,
        );
        state.ownership = Some(CallOwnership::Guest(
            depth.admit().expect("child admission"),
        ));
        assert_eq!(state.call_frames[0].registers[1], SLOT_UNINIT);
        assert_eq!(state.read(0), Some(NativeValue::Int(value)));
        state.write(0, NativeValue::Int(value + 1));
        assert!(state.finish_call(value + 1, SLOT_INT, &mut depth));
        assert_eq!(depth.active(), 1);
        assert_eq!(state.pc, 7);
        assert_eq!(state.registers[1], SLOT_UNINIT);
        assert_eq!(state.read(2), Some(NativeValue::Int(value + 1)));
        assert_eq!(state.register_pool.len(), 1);
    }
    depth.retire(root);
}

#[test]
fn exporting_a_call_keeps_the_active_callee_and_moves_its_permit() {
    let mut state = materialized_tree_state();
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    state.write(0, NativeValue::Int(41));
    state.enter_call(
        &NativeExit {
            pc: 3,
            dst: 1,
            start: 0,
            count: 1,
            target: 1,
            ..NativeExit::default()
        },
        1,
    );
    state.ownership = Some(CallOwnership::Guest(
        depth.admit().expect("child admission"),
    ));
    state.write(0, NativeValue::Int(42));
    state.pc = 5;
    let mut frames = state.into_continuation().frames;
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0].pc, 4);
    assert!(matches!(frames[0].slots[0], NativeSlot::Uninit));
    let child = frames.pop().expect("active child");
    assert_eq!(child.body, BodyId(1));
    assert_eq!(child.pc, 5);
    assert!(matches!(
        child.slots[0],
        NativeSlot::Scalar(NativeValue::Int(42))
    ));
    assert_eq!(child.caller.expect("caller").call_pc, 3);
    assert_eq!(depth.active(), 2);
    child.ownership.expect("moved ownership").retire(&mut depth);
    depth.retire(root);
}

#[test]
fn tree_fallback_preserves_an_unimportable_guest_field() {
    let inner = PackedKind::Struct(StructId(77));
    let outer = PackedKind::Struct(StructId(78));
    let schemas: Rc<[TreeSchema]> = vec![
        TreeSchema::simple(inner, &[SLOT_OBJECT as u8]).expect("one field"),
        TreeSchema::simple(outer, &[SLOT_TREE_OBJECT as u8, SLOT_INT as u8]).expect("two fields"),
    ]
    .into();
    let schema_tags: Rc<[Vec<u8>]> = vec![
        vec![SLOT_OBJECT as u8],
        vec![SLOT_TREE_OBJECT as u8, SLOT_INT as u8],
    ]
    .into();
    let pool = Rc::new(RefCell::new(TreeFieldPool::default()));
    let mut state = NativeState::new(
        BodyId(0),
        3,
        Rc::new(HashMap::new()),
        schemas,
        schema_tags,
        &pool,
    );
    state.write_native_object(
        0,
        NativeObject::Guest(GuestValue::Struct {
            id: StructId(77),
            fields: Heap::from_values(std::iter::once(GuestValue::List(WzList::new(vec![
                GuestValue::Int(1),
                GuestValue::Int(2),
            ])))),
        }),
    );
    state.write(1, NativeValue::Int(9));

    assert!(!state.construct_tree(2, 0, 2, outer));
    assert_eq!(state.read(1), Some(NativeValue::Int(9)));
    let retained = state.take_owned(0).expect("guest field remains owned");
    let GuestValue::Struct { id, fields } = retained else {
        panic!("the original guest struct remains")
    };
    assert_eq!(id, StructId(77));
    assert!(matches!(fields.as_slice(), [GuestValue::List(_)]));
    assert!(state.tree_storage.borrow().fields.is_empty());
}

#[test]
fn tree_fallback_preserves_fields_when_the_root_schema_is_missing() {
    let pool = Rc::new(RefCell::new(TreeFieldPool::default()));
    let mut state = NativeState::new(
        BodyId(0),
        2,
        Rc::new(HashMap::new()),
        Vec::<TreeSchema>::new().into(),
        Vec::<Vec<u8>>::new().into(),
        &pool,
    );
    state.write(0, NativeValue::Int(9));

    assert!(!state.construct_tree(1, 0, 1, PackedKind::Struct(StructId(77))));
    assert_eq!(state.read(0), Some(NativeValue::Int(9)));
    assert!(state.tree_storage.borrow().fields.is_empty());
}

#[test]
fn tree_field_handles_reject_counts_beyond_their_width() {
    let maximum = u32::MAX as usize;
    assert!(tree_field_count_fits(maximum, 0));
    assert!(tree_field_count_fits(maximum - 1, 1));
    assert!(!tree_field_count_fits(maximum, 1));
    assert!(!tree_field_count_fits(usize::MAX, 1));
}

#[test]
fn packed_handles_reject_counts_beyond_their_width() {
    let maximum = u32::MAX as usize;
    assert!(packed_node_count_fits(maximum, 0));
    assert!(packed_node_count_fits(maximum - 2, 2));
    assert!(!packed_node_count_fits(maximum - 1, 2));
    assert!(!packed_node_count_fits(usize::MAX, 1));
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn fused_packed_wrappers_preserve_an_interior_logical_root() {
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    let code = vec![
        Op::Call(1, Callee::Struct(StructId(12)), 0, 1, 0),
        Op::Assign(
            2,
            Operand {
                place: Place {
                    root: Root::Local(1),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        ),
        Op::Call(3, Callee::Struct(StructId(13)), 2, 1, 0),
        Op::JumpIfTrue(4, 5),
        Op::Jump(0),
        Op::Str(5, 0),
    ];
    let program = Program {
        bodies: vec![Body {
            failure_metadata: None,
            name: "interior_packed_root".to_string(),
            module: ModuleId(0),
            span: Span::new(0, 0),
            site: None,
            params: vec![
                crate::vm::code::ParamDecl {
                    mode: crate::vm::code::ParamMode::ByValue,
                    ownership: crate::vm::code::OwnershipClass::Counted
                };
                0
            ],
            captures: Vec::new(),
            registers: 6,
            scalar: vec![false, false, false, false, true, false],
            scalar_types: vec![None, None, None, None, Some(ScalarType::Bool), None],
            scalar_results: vec![None; code.len()],
            result_ownership: code
                .iter()
                .map(|op| {
                    if op.assigned_reg().is_some() && !matches!(op, Op::Store(..)) {
                        crate::vm::code::OwnershipClass::Counted
                    } else {
                        crate::vm::code::OwnershipClass::None
                    }
                })
                .collect(),
            result_scalar: None,

            unwind: vec![0; code.len()],
            reuse_capacity: 0,
            copy_calls: Vec::new(),
            retires_argument: false,
            cells: Vec::new(),
            spans: vec![Span::new(0, 0); code.len()],
            code,
        }],
        strings: vec!["fallback boundary".to_string()],
        ..Program::default()
    };
    let native = NativeProgram::compile(&program).expect("compile fused packed wrappers");
    let mut state = native
        .start_region(BodyId(0))
        .expect("start fused packed region");

    let projected = PackedAggregate::new(PackedKind::Struct(StructId(10)))
        .wrap(PackedKind::Struct(StructId(11)))
        .expect("outer wrapper fits")
        .take_field(0)
        .expect("project the original leaf");
    assert_eq!(projected.root, 0);
    assert_eq!(projected.nodes().len(), 2);
    state.write_native_object(0, NativeObject::Packed(projected));
    state.write(4, NativeValue::Bool(true));

    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 32)
        .expect("run fused packed wrappers");
    assert!(matches!(chunk, NativeChunk::VmFallback));
    let value = state
        .take_native_object(3)
        .expect("fused result remains materialized")
        .into_value();
    let mut ids = Vec::new();
    let mut cursor = value;
    loop {
        let GuestValue::Struct { id, fields } = cursor else {
            panic!("packed chain contains only structs")
        };
        ids.push(id);
        if fields.is_empty() {
            break;
        }
        let mut fields = match fields.try_unwrap() {
            Ok(fields) => fields,
            Err(fields) => fields.to_vec(),
        };
        assert_eq!(fields.len(), 1);
        cursor = fields.pop().expect("one packed child");
    }
    assert_eq!(
        ids,
        [StructId(13), StructId(12), StructId(10)],
        "the discarded StructId(11) wrapper must stay unreachable"
    );

    state.retire_calls(&mut depth);
    depth.retire(root);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn aggregate_equality_never_compares_native_handles() {
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    let code = vec![
        Op::Int(0, 7),
        Op::Call(1, Callee::Struct(StructId(77)), 0, 1, 0),
        Op::Int(2, 7),
        Op::Call(3, Callee::Struct(StructId(77)), 2, 1, 0),
        Op::Eq(4, 1, 3),
        Op::Return(4),
    ];
    let program = Program {
        bodies: vec![Body {
            failure_metadata: None,
            name: "aggregate_equality".to_string(),
            module: ModuleId(0),
            span: Span::new(0, 0),
            site: None,
            params: vec![
                crate::vm::code::ParamDecl {
                    mode: crate::vm::code::ParamMode::ByValue,
                    ownership: crate::vm::code::OwnershipClass::Counted
                };
                0
            ],
            captures: Vec::new(),
            registers: 5,
            scalar: vec![true, false, true, false, true],
            scalar_types: vec![
                Some(ScalarType::Int),
                None,
                Some(ScalarType::Int),
                None,
                Some(ScalarType::Bool),
            ],
            scalar_results: vec![
                Some(ScalarType::Int),
                None,
                Some(ScalarType::Int),
                None,
                Some(ScalarType::Bool),
                Some(ScalarType::Bool),
            ],
            result_ownership: vec![crate::vm::code::OwnershipClass::None; code.len()],
            result_scalar: Some(ScalarType::Bool),

            unwind: vec![0; code.len()],
            reuse_capacity: 0,
            copy_calls: Vec::new(),
            retires_argument: false,
            cells: Vec::new(),
            spans: vec![Span::new(0, 0); code.len()],
            code,
        }],
        ..Program::default()
    };
    let native = NativeProgram::compile(&program).expect("compile aggregate equality");
    let mut state = native
        .start_region(BodyId(0))
        .expect("start aggregate equality");

    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 32)
        .expect("run aggregate equality");
    assert!(matches!(chunk, NativeChunk::VmFallback));
    assert_eq!(state.pc(), 4);

    state.retire_calls(&mut depth);
    depth.retire(root);
}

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

#[test]
fn sparse_maps_close_the_raw_append_window() {
    let mut map = NativeIntMap::new();
    map.insert(5, 50, 6);
    let mut object = NativeObject::IntMap(map);
    let view = object.view();

    assert_eq!(view.len, 1);
    assert_eq!(view.capacity, view.len);
}

#[test]
fn int_map_preallocation_hint_cannot_force_an_unbounded_reserve() {
    let mut map = NativeIntMap::new();
    map.insert(7, 9, usize::MAX);

    assert_eq!(map.get(7), Some(9));
    assert!(map.data.entries.capacity() <= 1024);
}

#[test]
fn tree_field_pool_keeps_one_largest_cleared_buffer() {
    let mut pool = TreeFieldPool::default();
    let first = Vec::with_capacity(64);
    let first_capacity = first.capacity();
    pool.recycle(first);
    pool.recycle(Vec::new());
    assert_eq!(
        pool.buffer.as_ref().map(Vec::capacity),
        Some(first_capacity)
    );

    let larger = Vec::with_capacity(first_capacity + 1);
    let larger_capacity = larger.capacity();
    pool.recycle(larger);
    assert_eq!(
        pool.buffer.as_ref().map(Vec::capacity),
        Some(larger_capacity)
    );

    let mut buffer = pool.take();
    assert_eq!(buffer.len(), 0);
    assert_eq!(buffer.capacity(), larger_capacity);
    assert!(pool.buffer.is_none());

    buffer.extend([1, 2, 3]);
    pool.recycle(buffer);
    assert_eq!(pool.buffer.as_ref().map(Vec::len), Some(0));
}

#[test]
fn tree_field_buffer_returns_after_its_last_shared_storage_handle() {
    let pool = Rc::new(RefCell::new(TreeFieldPool::default()));
    let storage = Rc::new(RefCell::new(TreeStorage::new(&pool)));
    storage.borrow_mut().fields.reserve_exact(512);
    let shared = storage.clone();

    drop(storage);
    assert!(pool.borrow().buffer.is_none());
    drop(shared);
    assert!(
        pool.borrow()
            .buffer
            .as_ref()
            .is_some_and(|buffer| buffer.capacity() >= 512)
    );

    let reused = TreeStorage::new(&pool);
    assert!(reused.fields.capacity() >= 512);
    assert!(reused.fields.is_empty());
}

#[test]
fn tree_storage_drop_never_panics_when_the_pool_is_borrowed() {
    let pool = Rc::new(RefCell::new(TreeFieldPool::default()));
    let storage = TreeStorage::new(&pool);
    let borrowed = pool.borrow_mut();
    drop(storage);
    drop(borrowed);
    assert!(pool.borrow().buffer.is_none());
}

#[test]
fn deep_tree_transfer_and_materialization_use_bounded_host_stack() {
    std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(|| {
            const DEPTH: usize = 20_000;
            let kind = PackedKind::Struct(StructId(77));
            let schemas: Rc<[TreeSchema]> = vec![
                TreeSchema::simple(kind, &[]).expect("no fields"),
                TreeSchema::simple(kind, &[SLOT_TREE_OBJECT as u8]).expect("one field"),
            ]
            .into();
            let schema_tags: Rc<[Vec<u8>]> = vec![Vec::new(), vec![SLOT_TREE_OBJECT as u8]].into();
            let pool = Rc::new(RefCell::new(TreeFieldPool::default()));
            let source = Rc::new(RefCell::new(TreeStorage::new(&pool)));
            let mut tree = TreeAggregate::append(
                source,
                schemas.clone(),
                schema_tags.clone(),
                0,
                std::iter::empty(),
            )
            .expect("the empty tree fits");
            for _ in 0..DEPTH {
                tree = TreeAggregate::append(
                    tree.storage.clone(),
                    schemas.clone(),
                    schema_tags.clone(),
                    1,
                    std::iter::once(TreeField::aggregate(tree.handle)),
                )
                .expect("the deep tree fits");
            }

            let target = Rc::new(RefCell::new(TreeStorage::new(&pool)));
            let imported = TreeAggregate::import_tree(target, schemas, schema_tags, tree)
                .expect("the complete tree transfers");
            let mut value = imported.into_value();
            for level in 0..=DEPTH {
                let GuestValue::Struct { id, fields } = value else {
                    panic!("level {level} is a struct")
                };
                assert_eq!(id, StructId(77));
                let mut fields = match fields.try_unwrap() {
                    Ok(fields) => fields,
                    Err(fields) => fields.to_vec(),
                };
                if level == DEPTH {
                    assert!(fields.is_empty());
                    return;
                }
                assert_eq!(fields.len(), 1);
                value = fields.pop().expect("one child");
            }
            unreachable!("the last tree node returns from the loop")
        })
        .expect("a small-stack tree conversion thread")
        .join()
        .expect("deep tree conversion stays on the explicit worklists");
}

pub(super) fn program(code: Vec<Op>, registers: u32) -> Program {
    Program {
        bodies: vec![Body {
            failure_metadata: None,
            name: "test".to_string(),
            module: ModuleId(0),
            span: Span::new(0, 0),
            site: None,
            params: vec![
                crate::vm::code::ParamDecl {
                    mode: crate::vm::code::ParamMode::ByValue,
                    ownership: crate::vm::code::OwnershipClass::Counted
                };
                0
            ],
            captures: Vec::new(),
            registers,
            scalar: vec![true; registers as usize],
            scalar_types: vec![Some(ScalarType::Int); registers as usize],
            scalar_results: vec![Some(ScalarType::Int); code.len()],
            result_ownership: vec![crate::vm::code::OwnershipClass::None; code.len()],
            result_scalar: Some(ScalarType::Int),

            unwind: vec![0; code.len()],
            reuse_capacity: 0,
            copy_calls: Vec::new(),
            retires_argument: false,
            cells: Vec::new(),
            spans: vec![Span::new(0, 0); code.len()],
            code,
        }],
        ..Program::default()
    }
}

#[test]
fn flat_moving_seating_preserves_self_owners_and_clears_distinct_sources() {
    use crate::vm::code::{OwnershipClass, ParamDecl, ParamMode};
    for (class, scalar) in [
        (OwnershipClass::None, true),
        (OwnershipClass::Counted, false),
        (OwnershipClass::Linear, false),
    ] {
        for dst in [0, 1] {
            let source = Operand::local(0, OperandMode::Move);
            for op in [
                Op::Assign(dst, source),
                Op::Load(dst, source),
                Op::Store(
                    Place {
                        root: Root::Local(dst),
                        path: 0,
                    },
                    source,
                ),
            ] {
                let mut program = program(vec![op, Op::Return(dst)], 2);
                let body = &mut program.bodies[0];
                body.params = vec![ParamDecl {
                    mode: ParamMode::ByValue,
                    ownership: class,
                }];
                body.scalar.fill(scalar);
                let body = &program.bodies[0];
                let states = preserved_registers(body, &program);
                let expected = if scalar {
                    [false, false]
                } else if dst == 0 {
                    [true, false]
                } else {
                    [false, true]
                };
                assert_eq!(states[1], expected, "{class:?}, {op:?}");
            }
        }
    }
}

#[test]
fn producer_results_are_seated_after_their_overlapping_inputs() {
    use crate::vm::code::{OwnershipClass, ParamDecl, ParamMode};
    for (op, other_kept) in [
        (Op::List(0, 0, 2), false),
        (Op::Tuple(0, 0, 2), false),
        (Op::MapLit(0, 0, 1, true), false),
        (Op::Some(0, Operand::local(0, OperandMode::Move)), true),
        (Op::Closure(0, BodyId(0), 0), true),
        (Op::Spawn(0, 0), true),
        (Op::Call(0, Callee::Fn(FnId(0)), 0, 2, 0), false),
    ] {
        let mut program = program(vec![op, Op::Return(0)], 2);
        program
            .captures
            .push(vec![CaptureSrc::Snapshot(Operand::local(
                0,
                OperandMode::Move,
            ))]);
        program.bodies[0].scalar.fill(false);
        program.bodies[0].params = vec![
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: OwnershipClass::Counted
            };
            2
        ];
        let states = preserved_registers(&program.bodies[0], &program);
        assert_eq!(states[1], [true, other_kept], "{op:?}");
    }
}

#[test]
fn copied_owners_and_borrowed_values_have_distinct_preservation() {
    use crate::vm::code::{OwnershipClass, ParamDecl, ParamMode};
    for (mode, expected) in [
        (OperandMode::Copy, [true, true]),
        (OperandMode::Move, [false, true]),
        (OperandMode::Borrow, [true, false]),
    ] {
        let mut program = program(vec![Op::Load(1, Operand::local(0, mode)), Op::Return(1)], 2);
        program.bodies[0].scalar.fill(false);
        program.bodies[0].params = vec![ParamDecl {
            mode: ParamMode::ByValue,
            ownership: OwnershipClass::Counted,
        }];
        let states = preserved_registers(&program.bodies[0], &program);
        assert_eq!(states[1], expected, "{mode:?}");
    }
}

#[test]
fn direct_scalar_borrows_refuse_opaque_and_cell_candidates() {
    use crate::vm::code::{OwnershipClass, ParamDecl, ParamMode};
    let mut candidate = program(
        vec![
            Op::Load(1, Operand::local(0, OperandMode::Borrow)),
            Op::NegInt(2, 1),
            Op::Return(2),
        ],
        3,
    );
    candidate.bodies[0].params = vec![ParamDecl {
        mode: ParamMode::ByValue,
        ownership: OwnershipClass::None,
    }];
    assert_eq!(direct_body_candidates(&candidate, &[false]), [true]);
    candidate.bodies[0].scalar[0] = false;
    candidate.bodies[0].scalar[1] = false;
    candidate.bodies[0].params[0].ownership = OwnershipClass::Counted;
    assert_eq!(direct_body_candidates(&candidate, &[false]), [false]);
    candidate.bodies[0].scalar.fill(true);
    candidate.bodies[0].params[0].ownership = OwnershipClass::None;
    candidate.bodies[0].cells.push(0);
    assert_eq!(direct_body_candidates(&candidate, &[false]), [false]);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn atomic_list_push_uses_the_writeback_root_and_preserves_fallback_inputs() {
    let mut program = program(
        vec![
            Op::Call(
                3,
                Callee::Builtin(crate::check::types::BuiltinId(0)),
                1,
                2,
                1,
            ),
            Op::JumpIfTrue(4, 0),
            Op::IterLen(5, 0),
            Op::Return(5),
        ],
        6,
    );
    let body = &mut program.bodies[0];
    body.scalar = vec![false, false, false, true, true, true];
    body.scalar_types = vec![
        None,
        None,
        None,
        Some(ScalarType::Unit),
        Some(ScalarType::Bool),
        Some(ScalarType::Int),
    ];
    body.scalar_results = vec![Some(ScalarType::Unit), None, Some(ScalarType::Int), None];
    program.builtins.push(crate::vm::code::BuiltinDecl {
        kind: Builtin::ListPush,
        first_inout: true,
        first_read: false,
    });
    program.paths.push(Vec::new());
    program.writebacks = vec![
        Vec::new(),
        vec![crate::vm::code::Writeback {
            param: 0,
            ownership: crate::vm::code::OwnershipClass::Counted,
            source: crate::vm::code::Operand {
                place: crate::vm::code::Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: crate::vm::code::Mode::Move,
            },
            span: Span::new(0, 0),
            return_plan: 0,
        }],
    ];
    assert_eq!(native_regs(program.bodies[0].code[0], &program), [3, 2, 0]);
    let native = NativeProgram::compile(&program).expect("compile atomic list push");
    native
        .require_native_hot_paths(&program, BodyId(0))
        .expect("the list push and its loop branch stay native");
    for capacity in [1, 8] {
        for shared in [false, true] {
            let mut values = Vec::with_capacity(capacity);
            values.push(GuestValue::Int(3));
            let values = WzList::new(values);
            let alias = shared.then(|| values.clone());
            let mut state = native.start_region(BodyId(0)).expect("native push region");
            state.write_object(0, GuestValue::List(values));
            state.write(2, NativeValue::Int(7));
            state.write(4, NativeValue::Bool(false));
            let mut depth = CallDepth::new(ExecutionProfile::default());
            let root = depth.admit().expect("root admission");
            let (chunk, _) = native
                .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 32)
                .expect("native append completes");
            assert!(
                if shared {
                    matches!(chunk, NativeChunk::VmFallback)
                } else {
                    matches!(chunk, NativeChunk::Returned(NativeValue::Int(2)))
                },
                "chunk={}, pc={}, capacity={capacity}, shared={shared}",
                match &chunk {
                    NativeChunk::Returned(value) => format!("Returned({value:?})"),
                    NativeChunk::Trapped(_) => "Trapped".to_owned(),
                    NativeChunk::ResourceLimit(_) => "ResourceLimit".to_owned(),
                    NativeChunk::Yielded => "Yielded".to_owned(),
                    NativeChunk::VmFallback => "VmFallback".to_owned(),
                    NativeChunk::GuardFailed => "GuardFailed".to_owned(),
                    NativeChunk::Spawn { .. } => "Spawn".to_owned(),
                },
                state.pc(),
            );
            assert_eq!(state.registers[3], SLOT_UNINIT);
            let GuestValue::List(values) = state.take_owned(0).expect("updated root") else {
                panic!("push preserves the list root")
            };
            if shared {
                assert_eq!(state.pc(), 0);
                assert_eq!(state.read(2), Some(NativeValue::Int(7)));
                assert!(matches!(values.as_slice(), [GuestValue::Int(3)]));
            } else {
                assert!(matches!(
                    values.as_slice(),
                    [GuestValue::Int(3), GuestValue::Int(7)]
                ));
            }
            if let Some(alias) = alias {
                assert!(matches!(alias.as_slice(), [GuestValue::Int(3)]));
            }
            depth.retire(root);
        }
    }

    let mut state = native.start_region(BodyId(0)).expect("native push region");
    state.materialize_elided_allocations = false;
    state.write_object(0, GuestValue::List(WzList::new(Vec::new())));
    let task = NativeScalarTask::new(state.task_arena());
    task.set_done(NativeValue::Int(9));
    state.write_native_object(2, NativeObject::ScalarTask(task));
    state.write(4, NativeValue::Bool(false));
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 32)
        .expect("native task-list append completes");
    assert!(matches!(chunk, NativeChunk::Returned(NativeValue::Int(1))));
    assert_eq!(state.registers[3], SLOT_UNINIT);
    let NativeObject::TaskList(tasks) = state.take_native_object(0).expect("native task list")
    else {
        panic!("the compact task-list representation is retained")
    };
    let tasks = tasks.into_list();
    let GuestValue::Task(task) = &tasks.as_slice()[0] else {
        panic!("the list owns the completed task")
    };
    assert!(matches!(
        &*task.borrow(),
        TaskResult::Done(GuestValue::Int(9))
    ));
    depth.retire(root);

    let mut state = native.start_region(BodyId(0)).expect("native push region");
    state.write_object(
        0,
        GuestValue::List(WzList::new(vec![GuestValue::Float(1.5)])),
    );
    state.write(2, NativeValue::Float(2.5));
    state.write(4, NativeValue::Bool(false));
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 32)
        .expect("unsupported native list shape returns to the VM");
    assert!(matches!(chunk, NativeChunk::VmFallback));
    assert_eq!(state.pc(), 0);
    assert_eq!(state.registers[3], SLOT_UNINIT);
    assert_eq!(state.read(2), Some(NativeValue::Float(2.5)));
    let GuestValue::List(values) = state.take_owned(0).expect("fallback retains the root") else {
        panic!("fallback preserves the list root")
    };
    assert!(matches!(values.as_slice(), [GuestValue::Float(value)] if *value == 1.5));
    depth.retire(root);
}

#[test]
fn range_proofs_merge_every_control_flow_predecessor() {
    let program = program(
        vec![
            Op::Bool(1, true),
            Op::Int(0, -1),
            Op::JumpIfTrue(1, 5),
            Op::Int(0, 0),
            Op::Jump(5),
            Op::DivIntImm(2, 0, 2),
            Op::Return(2),
        ],
        3,
    );
    let facts = SignFacts::analyze(&program.bodies[0], &program);
    assert!(!facts.nonnegative_at(5, 0));
    assert_eq!(facts.upper_bound_at(5, 0), None);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn native_components_ignore_an_unreachable_terminal_fallthrough() {
    let mut program = program(
        vec![
            Op::Int(0, 7),
            Op::NegInt(1, 0),
            Op::Return(1),
            Op::Str(2, 0),
        ],
        3,
    );
    program.strings.push("unreached".into());
    program.bodies[0].scalar[2] = false;
    program.bodies[0].scalar_types[2] = None;
    program.bodies[0].scalar_results =
        vec![Some(ScalarType::Int), Some(ScalarType::Int), None, None];
    program.bodies[0].result_ownership[3] = crate::vm::code::OwnershipClass::Counted;
    let native = NativeProgram::compile(&program).expect("compile an unreachable tail");
    let mut state = native
        .start_region(BodyId(0))
        .expect("actual computation entry");
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 8)
        .unwrap();
    assert!(matches!(chunk, NativeChunk::Returned(NativeValue::Int(-7))));
    assert_eq!(state.read(2), None);
    depth.retire(root);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn list_push_transfers_an_owned_tree_after_an_atomic_fallback() {
    let mut program = program(
        vec![
            Op::Int(5, 3),
            Op::Call(2, Callee::Variant(EnumId(0), 0), 5, 1, 0),
            Op::Call(
                3,
                Callee::Builtin(crate::check::types::BuiltinId(0)),
                1,
                2,
                1,
            ),
            Op::JumpIfTrue(4, 2),
            Op::IterLen(5, 0),
            Op::Return(5),
        ],
        6,
    );
    let body = &mut program.bodies[0];
    body.scalar = vec![false, false, false, true, true, true];
    body.scalar_types = vec![
        None,
        None,
        None,
        Some(ScalarType::Unit),
        Some(ScalarType::Bool),
        Some(ScalarType::Int),
    ];
    body.scalar_results = vec![
        Some(ScalarType::Int),
        None,
        Some(ScalarType::Unit),
        None,
        Some(ScalarType::Int),
        None,
    ];
    body.result_ownership[1] = crate::vm::code::OwnershipClass::Counted;
    program.enum_variant_arities = vec![vec![1, 0]];
    program.builtins.push(crate::vm::code::BuiltinDecl {
        kind: Builtin::ListPush,
        first_inout: true,
        first_read: false,
    });
    program.writebacks.push(vec![crate::vm::code::Writeback {
        param: 0,
        ownership: crate::vm::code::OwnershipClass::Counted,
        source: Operand::local(0, OperandMode::Move),
        span: Span::new(0, 0),
        return_plan: 0,
    }]);
    let native = NativeProgram::compile(&program).expect("compile owned tree append");
    let mut state = native
        .start_region(BodyId(0))
        .expect("native tree construction");
    state.write_object(0, GuestValue::List(WzList::new(vec![GuestValue::Int(9)])));
    state.write(4, NativeValue::Bool(false));
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 32)
        .unwrap();
    assert!(matches!(chunk, NativeChunk::VmFallback));
    assert_eq!(state.pc(), 2);
    assert!(state.owned(2));
    assert_eq!(state.object_handle(2), None);
    assert_eq!(state.registers[2 * 2 + 1], SLOT_TREE_OBJECT);
    let GuestValue::List(retained) = state.take_owned(0).expect("fallback retains list") else {
        panic!("list root")
    };
    assert!(matches!(retained.as_slice(), [GuestValue::Int(9)]));
    state.write_object(0, GuestValue::List(WzList::new(Vec::new())));
    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 32)
        .unwrap();
    assert!(matches!(chunk, NativeChunk::Returned(NativeValue::Int(1))));
    assert_eq!(state.registers[2 * 2 + 1], SLOT_UNINIT);
    let GuestValue::List(values) = state.take_owned(0).expect("appended list") else {
        panic!("list root")
    };
    let [
        GuestValue::Enum {
            id,
            variant,
            payload,
        },
    ] = values.as_slice()
    else {
        panic!("the tree became one enum value")
    };
    assert_eq!(*id, EnumId(0));
    assert_eq!(*variant, 0);
    assert!(matches!(payload.as_slice(), [GuestValue::Int(3)]));
    depth.retire(root);
}

#[test]
fn reaching_writes_include_loop_backedges_and_entry_paths() {
    let loop_program = program(
        vec![
            Op::Int(0, 0),
            Op::AddIntImm(1, 0, 1),
            Op::IncrementInt(0, 1),
            Op::Return(1),
        ],
        2,
    );
    let loop_body = &loop_program.bodies[0];
    let writes = reaching_writes(loop_body, &loop_program, 1, 0)
        .into_iter()
        .map(|(pc, _)| pc)
        .collect::<Vec<_>>();
    assert_eq!(writes, [0, 2]);
    let facts = SignFacts::analyze(loop_body, &loop_program);
    assert!(facts.nonnegative_at(1, 0));
    assert_eq!(facts.upper_bound_at(1, 0), None);

    let mut branch_program = program(vec![Op::JumpIfTrue(1, 2), Op::Int(0, 0), Op::Return(0)], 2);
    branch_program.bodies[0].params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::Counted
        };
        2
    ];
    let branch_body = &branch_program.bodies[0];
    assert!(entry_reaches_without_write(
        branch_body,
        &branch_program,
        2,
        0
    ));
    assert_eq!(
        unique_reaching_assignment(branch_body, &branch_program, 2, 0),
        None
    );

    let branch_body = &mut branch_program.bodies[0];
    branch_body.scalar_types[0] = None;
    branch_body.scalar_results[1] = Some(ScalarType::Float);
    branch_body.code[1] = Op::Float(0, 0.0);
    let branch_body = &branch_program.bodies[0];
    assert!(
        scalar_kind_at(
            branch_body,
            &branch_program,
            &register_kinds(branch_body, &branch_program),
            2,
            0
        )
        .is_none()
    );
}

#[test]
fn loop_derived_remainders_keep_finite_bounds() {
    let program = program(
        vec![
            Op::Int(0, 0),
            Op::RemIntImm(1, 0, 128),
            Op::AddIntImm(2, 1, 1),
            Op::IncrementInt(0, 1),
            Op::Return(2),
        ],
        3,
    );
    let facts = SignFacts::analyze(&program.bodies[0], &program);
    assert!(facts.nonnegative_at(1, 0));
    assert_eq!(facts.upper_bound_at(2, 1), Some(127));
}

#[test]
fn borrowed_list_origins_merge_control_flow_predecessors() {
    let program = program(
        vec![
            Op::Load(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Borrow,
                },
            ),
            Op::JumpIfTrue(3, 4),
            Op::Load(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Borrow,
                },
            ),
            Op::Jump(4),
            Op::Return(2),
        ],
        4,
    );
    assert_eq!(
        borrowed_list_origin(&program.bodies[0], &program, 4, 2),
        None
    );
}

#[test]
fn tree_field_cache_requires_transitive_read_only_calls() {
    let mut recursive = program(
        vec![Op::Call(0, Callee::Fn(FnId(0)), 0, 0, 0), Op::Return(0)],
        1,
    )
    .bodies
    .pop()
    .expect("body");
    recursive.name = "recursive".to_string();
    let mut mutating = program(vec![Op::VariantRef(0, EnumId(0), 0), Op::Return(0)], 1)
        .bodies
        .pop()
        .expect("body");
    mutating.name = "mutating".to_string();
    let mut caller = program(
        vec![Op::Call(0, Callee::Fn(FnId(1)), 0, 0, 0), Op::Return(0)],
        1,
    )
    .bodies
    .pop()
    .expect("body");
    caller.name = "caller".to_string();
    let program = Program {
        bodies: vec![recursive, mutating, caller],
        fns: vec![BodyId(0), BodyId(1)],
        enum_variant_arities: vec![vec![0]],
        ..Program::default()
    };
    assert_eq!(
        direct_tree_read_only(&program, &[true, true, true]),
        vec![true, false, false]
    );
}

/// What one loop header of a generated function carries across its back
/// edges: every block parameter, and those among them that are the same on
/// every back edge, the same constant on every edge, or never read inside
/// the loop.
#[derive(Debug, PartialEq)]
struct Carried {
    params: usize,
    invariant: usize,
    constant: usize,
    unread: usize,
}

fn loop_carried(function: &cranelift::codegen::ir::Function) -> Vec<Carried> {
    use cranelift::codegen::dominator_tree::DominatorTree;
    use cranelift::codegen::flowgraph::ControlFlowGraph;
    use cranelift::codegen::ir::{BlockArg, Inst, InstructionData, Opcode, ValueDef};

    let cfg = ControlFlowGraph::with_function(function);
    let domtree = DominatorTree::with_function(function, &cfg);
    let dfg = &function.dfg;
    let argument = |inst: Inst, target: Block, index: usize| {
        dfg.insts[inst]
            .branch_destination(&dfg.jump_tables, &dfg.exception_tables)
            .iter()
            .filter(|call| call.block(&dfg.value_lists) == target)
            .map(|call| match call.args(&dfg.value_lists).nth(index) {
                Some(BlockArg::Value(value)) => dfg.resolve_aliases(value),
                other => panic!("a back edge passes a plain value, not {other:?}"),
            })
            .collect::<Vec<_>>()
    };
    let constant = |value: Value| match dfg.value_def(value) {
        ValueDef::Result(inst, 0) => match dfg.insts[inst] {
            InstructionData::UnaryImm {
                opcode: Opcode::Iconst,
                imm,
            } => Some(imm.bits()),
            _ => None,
        },
        _ => None,
    };
    let mut carried = Vec::new();
    for header in function.layout.blocks() {
        let latches: Vec<_> = cfg
            .pred_iter(header)
            .filter(|pred| domtree.dominates(header, pred.block, &function.layout))
            .collect();
        if latches.is_empty() {
            continue;
        }
        let mut members = HashSet::from([header]);
        let mut work: Vec<_> = latches.iter().map(|latch| latch.block).collect();
        while let Some(block) = work.pop() {
            if members.insert(block) {
                work.extend(cfg.pred_iter(block).map(|pred| pred.block));
            }
        }
        let params = dfg.block_params(header);
        let mut summary = Carried {
            params: params.len(),
            invariant: 0,
            constant: 0,
            unread: 0,
        };
        for (index, param) in params.iter().copied().enumerate() {
            let back: Vec<_> = latches
                .iter()
                .flat_map(|latch| argument(latch.inst, header, index))
                .collect();
            if back.iter().all(|value| *value == param) {
                summary.invariant += 1;
            }
            let incoming: Vec<_> = cfg
                .pred_iter(header)
                .flat_map(|pred| argument(pred.inst, header, index))
                .map(constant)
                .collect();
            if incoming
                .iter()
                .all(|value| value.is_some() && *value == incoming[0])
            {
                summary.constant += 1;
            }
            let read = members.iter().any(|block| {
                function.layout.block_insts(*block).any(|inst| {
                    dfg.inst_args(inst)
                        .iter()
                        .any(|value| dfg.resolve_aliases(*value) == param)
                })
            });
            if !read {
                summary.unread += 1;
            }
        }
        carried.push(summary);
    }
    carried
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_hot_native_loop_carries_only_what_it_uses() {
    let source = include_str!(
        "../../tests/fixtures/embedded/programs/memory/a_hot_native_loop_carries_only_what_it_uses-01.wzi"
    );
    let module = crate::project::analyze_source("main", "main.wzi", source.to_string())
        .expect("program analyzes");
    let session = crate::api::Session::from_modules(vec![module], 0).expect("program session");
    let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&session.checked, &units).expect("program compiles");
    let main = program
        .fn_body(session.checked.main_fn().expect("program main"))
        .expect("main body");
    let mut loops = None;
    NativeProgram::compile_observed(&program, &mut |body, function| {
        if body == main {
            loops = Some(loop_carried(function));
        }
    })
    .expect("program lowers natively");
    let loops = loops.expect("main compiles natively");
    assert!(loops.iter().any(|carried| carried.params > 0), "{loops:?}");
    for carried in &loops {
        assert_eq!(
            (carried.invariant, carried.constant, carried.unread),
            (0, 0, 0),
            "{loops:?}"
        );
    }
}

/// A body with 1,000 values live across its recursive call has a direct
/// frame of several KiB: the reserve covers it, and under a smaller frame
/// bound the body stops being direct instead.
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_direct_frame_over_the_bound_leaves_its_body_indirect() {
    let source = include_str!(
        "../../tests/fixtures/embedded/programs/native_direct_calls/deep_direct_recursion_with_large_frames_matches_the_vm-01.wzi"
    );
    let module = crate::project::analyze_source("main", "main.wzi", source.to_string())
        .expect("program analyzes");
    let session = crate::api::Session::from_modules(vec![module], 0).expect("program session");
    let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&session.checked, &units).expect("program compiles");
    let deep = program
        .bodies
        .iter()
        .position(|body| body.name == "deep")
        .expect("fixture function");
    let native = NativeProgram::compile(&program).expect("program lowers natively");
    assert!(native.direct_bodies[deep]);
    assert!(
        native.stack_reserve >= NATIVE_STACK_GUARD + NATIVE_HELPER_HEADROOM + 8 * 1000,
        "{}",
        native.stack_reserve
    );
    let bounded = NativeProgram::compile_bounded(&program, &mut |_, _| {}, 4 * 1024)
        .expect("program lowers natively");
    assert!(!bounded.direct_bodies[deep]);
    assert!(bounded.stack_reserve <= NATIVE_STACK_GUARD + NATIVE_HELPER_HEADROOM + 4 * 1024);
}

/// A direct call reaches its callee by absolute address: the JIT puts each
/// function's code wherever it allocates memory, which can lie farther than
/// a near call's 2 GiB reach once a process has compiled many programs.
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn direct_calls_reach_their_callees_at_any_distance() {
    let source = include_str!(
        "../../tests/fixtures/embedded/programs/native_direct_calls/depth_refusal_at_the_exact_limit_inside_a_nested_direct_call-01.wzi"
    );
    let module = crate::project::analyze_source("main", "main.wzi", source.to_string())
        .expect("program analyzes");
    let session = crate::api::Session::from_modules(vec![module], 0).expect("program session");
    let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&session.checked, &units).expect("program compiles");
    let mut references = 0;
    let native = NativeProgram::compile_observed(&program, &mut |_, function| {
        for (_, callee) in function.dfg.ext_funcs.iter() {
            references += 1;
            assert!(
                !callee.colocated,
                "{:?} is called as a near function",
                callee.name
            );
        }
    })
    .expect("program lowers natively");
    assert!(native.direct_bodies.iter().any(|direct| *direct));
    assert!(references > 0);
}

/// The floor is the higher of the entry's budget and the thread's reserve;
/// a thread whose reserve does not fit below the entry, or whose bounds are
/// unknown, makes no direct call.
#[test]
fn the_direct_stack_floor_keeps_the_budget_and_the_thread_reserve() {
    let low = 0x10_0000;
    let reserve = 96 * 1024;
    let deep = low + 4 * 1024 * 1024;
    assert_eq!(
        direct_stack_floor(deep, Some(low), reserve),
        deep - NATIVE_STACK_BUDGET
    );
    let shallow = low + 160 * 1024;
    assert_eq!(
        direct_stack_floor(shallow, Some(low), reserve),
        low + reserve
    );
    let cramped = low + 64 * 1024;
    assert!(direct_stack_floor(cramped, Some(low), reserve) >= cramped);
    assert_eq!(direct_stack_floor(deep, None, reserve), usize::MAX);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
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
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn direct_calls_reject_an_uninitialized_declared_result() {
    let target = program(vec![Op::Return(0)], 1)
        .bodies
        .pop()
        .expect("target body");
    let mut caller = program(
        vec![Op::Call(0, Callee::Fn(FnId(0)), 0, 0, 0), Op::Return(0)],
        1,
    )
    .bodies
    .pop()
    .expect("caller body");
    caller.name = "caller".to_string();
    let program = Program {
        bodies: vec![target, caller],
        fns: vec![BodyId(0)],
        ..Program::default()
    };

    let native = NativeProgram::compile(&program).expect("compile direct call");
    assert!(native.supports(BodyId(1)));
    assert_eq!(
        native.run_scalar(BodyId(1), &[]),
        Err("body 1 exited an allegedly complete native lowering".to_string())
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn direct_helpers_return_without_replaying_the_parent_call() {
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    let mut target = program(
        vec![
            Op::Assign(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Return(1),
        ],
        2,
    )
    .bodies
    .pop()
    .expect("target body");
    target.name = "target".to_string();
    target.params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::Counted
        };
        1
    ];
    target.scalar = vec![false, false];
    target.scalar_types = vec![None, None];
    target.scalar_results = vec![None; target.code.len()];
    target.result_scalar = None;

    let mut caller = program(
        vec![
            Op::Call(1, Callee::Fn(FnId(0)), 0, 1, 0),
            Op::Str(2, 0),
            Op::Return(2),
        ],
        3,
    )
    .bodies
    .pop()
    .expect("caller body");
    caller.name = "caller".to_string();
    caller.params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::Counted
        };
        1
    ];
    caller.scalar = vec![false, false, false];
    caller.scalar_types = vec![None, None, None];
    caller.scalar_results = vec![None; caller.code.len()];
    caller.result_scalar = None;

    let program = Program {
        bodies: vec![target, caller],
        fns: vec![BodyId(0)],
        strings: vec!["unused".to_string()],
        ..Program::default()
    };
    let native = NativeProgram::compile(&program).expect("compile fallback boundary");
    let mut state = native
        .start_region(BodyId(1))
        .expect("start fallback boundary");
    state.write_native_object(
        0,
        NativeObject::Guest(GuestValue::Struct {
            id: StructId(77),
            fields: Heap::from_values(std::iter::once(GuestValue::Int(9))),
        }),
    );

    let (chunk, fuel) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 17)
        .expect("run fallback boundary");
    assert!(matches!(chunk, NativeChunk::VmFallback));
    assert_eq!(fuel, 16);
    assert_eq!(state.pc(), 1);
    assert_eq!(state.registers[1], SLOT_UNINIT);
    assert_eq!(depth.active(), 1);
    let owner = state
        .take_owned(1)
        .expect("the completed call delivers its returned owner");
    let GuestValue::Struct { id, fields } = owner else {
        panic!("the returned value is the struct")
    };
    assert_eq!(id, StructId(77));
    assert!(matches!(fields.as_slice(), [GuestValue::Int(9)]));

    state.retire_calls(&mut depth);
    depth.retire(root);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn direct_tree_parameters_guard_a_vm_imported_representation() {
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    let mut target = program(vec![Op::Release(0), Op::Int(1, 7), Op::Return(1)], 2)
        .bodies
        .pop()
        .expect("target body");
    target.name = "target".to_string();
    target.params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::Counted
        };
        1
    ];
    target.scalar = vec![false, true];
    target.scalar_types = vec![None, Some(ScalarType::Int)];
    target.scalar_results = vec![None, Some(ScalarType::Int), Some(ScalarType::Int)];
    target.result_scalar = Some(ScalarType::Int);

    let mut caller = program(
        vec![
            Op::Int(0, 42),
            Op::Call(1, Callee::Struct(StructId(77)), 0, 1, 0),
            Op::Str(2, 0),
            Op::Assign(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Call(4, Callee::Fn(FnId(0)), 3, 1, 0),
            Op::Return(4),
        ],
        5,
    )
    .bodies
    .pop()
    .expect("caller body");
    caller.name = "caller".to_string();
    caller.scalar = vec![true, false, false, false, true];
    caller.scalar_types = vec![
        Some(ScalarType::Int),
        None,
        None,
        None,
        Some(ScalarType::Int),
    ];
    caller.scalar_results = vec![
        Some(ScalarType::Int),
        None,
        None,
        None,
        Some(ScalarType::Int),
        Some(ScalarType::Int),
    ];
    caller.result_scalar = Some(ScalarType::Int);

    let program = Program {
        bodies: vec![target, caller],
        fns: vec![BodyId(0)],
        strings: vec!["boundary".to_string()],
        ..Program::default()
    };
    let native = NativeProgram::compile(&program).expect("compile tree guard");
    let mut state = native
        .start_region(BodyId(1))
        .expect("start tree guard region");
    state.set_pc(4);
    state.write_native_object(
        3,
        NativeObject::Guest(GuestValue::Struct {
            id: StructId(77),
            fields: Heap::from_values(std::iter::once(GuestValue::Int(42))),
        }),
    );

    let (chunk, fuel) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 17)
        .expect("run tree guard region");
    assert!(matches!(chunk, NativeChunk::VmFallback));
    assert_eq!(fuel, 17);
    assert_eq!(state.pc(), 4);
    assert!(state.take_owned(3).is_some());

    state.retire_calls(&mut depth);
    depth.retire(root);
}

/// `node` returns `Struct 77 { leaf() }`; `leaf` returns an empty variant.
fn wrapped_call_result() -> Program {
    let mut leaf = program(vec![Op::VariantRef(0, EnumId(0), 1), Op::Return(0)], 1)
        .bodies
        .pop()
        .expect("leaf body");
    leaf.name = "leaf".to_string();
    leaf.scalar = vec![false];
    leaf.scalar_types = vec![None];
    leaf.scalar_results = vec![None; 2];
    leaf.result_scalar = None;
    let mut node = program(
        vec![
            Op::Call(0, Callee::Fn(FnId(0)), 1, 0, 0),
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
            Op::Call(2, Callee::Struct(StructId(77)), 1, 1, 0),
            Op::Return(2),
        ],
        3,
    )
    .bodies
    .pop()
    .expect("node body");
    node.name = "node".to_string();
    node.scalar = vec![false; 3];
    node.scalar_types = vec![None; 3];
    node.scalar_results = vec![None; 4];
    node.result_scalar = None;
    Program {
        bodies: vec![leaf, node],
        fns: vec![BodyId(0)],
        enum_variant_arities: vec![vec![1, 0]],
        ..Program::default()
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_call_result_the_vm_delivered_is_checked_before_tree_construction() {
    let program = wrapped_call_result();
    let native = NativeProgram::compile(&program).expect("compile wrapped call");
    assert!(native.supports_region(BodyId(1), 1));
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    let callee = native.start_region(BodyId(0)).expect("callee region");
    let delivered = TreeAggregate::import_value(
        callee.tree_storage.clone(),
        callee.tree_schemas.clone(),
        callee.tree_schema_tags.clone(),
        GuestValue::Enum {
            id: EnumId(0),
            variant: 1,
            payload: Heap::from_values(std::iter::empty()),
        },
    )
    .expect("the callee's arena holds its result");
    let mut state = native.start_region(BodyId(1)).expect("caller region");
    state.set_pc(1);
    state.write_native_object(0, NativeObject::Tree(delivered));
    assert_eq!(state.registers[1], SLOT_OBJECT);
    state.tree_storage.borrow_mut().fields.reserve(4);
    state.refresh_tree_view();

    let (chunk, fuel) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 8)
        .expect("run the resumed caller");
    assert!(matches!(chunk, NativeChunk::VmFallback));
    assert_eq!(fuel, 8);
    assert_eq!(state.pc(), 2);
    assert_eq!(state.tree_view.field_len, 0);
    assert!(matches!(
        state.take_owned(1),
        Some(GuestValue::Enum { variant: 1, .. })
    ));

    state.retire_calls(&mut depth);
    depth.retire(root);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_call_result_delivered_in_the_same_state_constructs_in_its_arena() {
    let program = wrapped_call_result();
    let native = NativeProgram::compile(&program).expect("compile wrapped call");
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    let mut state = native.start_region(BodyId(1)).expect("caller region");
    state.tree_storage.borrow_mut().fields.reserve(4);
    state.refresh_tree_view();

    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 8)
        .expect("run the caller");
    assert!(matches!(chunk, NativeChunk::VmFallback));
    assert_eq!(state.pc(), 3);
    assert_eq!(state.tree_view.field_len, 1);
    let Some(GuestValue::Struct { id, fields }) = state.take_owned(2) else {
        panic!("the caller constructs its struct natively")
    };
    assert_eq!(id, StructId(77));
    assert!(matches!(
        fields.as_slice(),
        [GuestValue::Enum { variant: 1, .. }]
    ));

    state.retire_calls(&mut depth);
    depth.retire(root);
}

/// `node` projects its struct's tree field into a register whose last
/// assignment was an `Int`; the projection has no scalar result.
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_projection_is_tagged_by_what_it_produces_not_by_its_destination() {
    let mut program = wrapped_call_result();
    let path = program.paths.len() as u32;
    program.paths.push(vec![Proj::Field(0)]);
    let node = &mut program.bodies[1];
    node.code = vec![
        Op::Call(0, Callee::Fn(FnId(0)), 1, 0, 0),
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
        Op::Call(3, Callee::Struct(StructId(77)), 1, 1, 0),
        Op::Int(2, 7),
        Op::Load(
            2,
            Operand {
                place: Place {
                    root: Root::Local(3),
                    path,
                },
                mode: OperandMode::Move,
            },
        ),
        Op::Return(2),
    ];
    node.registers = 4;
    node.scalar = vec![false; 4];
    node.scalar_types = vec![None; 4];
    node.scalar_results = vec![None, None, None, Some(ScalarType::Int), None, None];
    node.result_ownership = vec![crate::vm::code::OwnershipClass::Counted; 6];
    node.unwind = vec![0; 6];
    node.spans = vec![Span::new(0, 0); 6];
    let node = &program.bodies[1];
    assert!(
        scalar_kind_at(node, &program, &register_kinds(node, &program), 4, 2)
            == Some(ScalarKind::Int)
    );

    let native = NativeProgram::compile(&program).expect("compile projection");
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    let mut state = native.start_region(BodyId(1)).expect("caller region");
    state.tree_storage.borrow_mut().fields.reserve(4);
    state.refresh_tree_view();

    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 16)
        .expect("run the projection");
    assert!(matches!(chunk, NativeChunk::VmFallback));
    assert_eq!(state.pc(), 5);
    assert_eq!(state.registers[2 * 2 + 1], SLOT_TREE_OBJECT);
    assert!(matches!(
        state.take_owned(2),
        Some(GuestValue::Enum { variant: 1, .. })
    ));

    state.retire_calls(&mut depth);
    depth.retire(root);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn tree_proofs_stop_at_native_region_entries() {
    let mut constructed = program(
        vec![
            Op::VariantRef(0, EnumId(0), 1),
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
            Op::Call(2, Callee::Struct(StructId(77)), 1, 1, 0),
            Op::Return(2),
        ],
        3,
    );
    constructed.writebacks.push(Vec::new());
    constructed.enum_variant_arities = vec![vec![1, 0]];
    let body = &constructed.bodies[0];
    let proof = |entries: &[bool]| guaranteed_tree_value(body, &constructed, entries, 2, 1);
    assert!(proof(&[true, false, false, false]));
    assert!(!proof(&[true, true, false, false]));
    assert!(!proof(&[true, false, true, false]));

    let called = wrapped_call_result();
    let native = NativeProgram::compile(&called).expect("compile wrapped call");
    let entries = &native.bodies[1].as_ref().expect("compiled caller").entries;
    assert_eq!(entries.as_slice(), [true, true, false, false]);
    assert!(!guaranteed_tree_value(
        &called.bodies[1],
        &called,
        entries,
        2,
        1
    ));
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn borrowing_a_packed_aggregate_does_not_steal_its_owner() {
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    let mut program = program(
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
            Op::Release(1),
            Op::Jump(0),
        ],
        2,
    );
    let body = &mut program.bodies[0];
    body.scalar = vec![false, false];
    body.scalar_types = vec![None, None];
    body.scalar_results = vec![None; body.code.len()];
    body.result_scalar = None;

    let native = NativeProgram::compile(&program).expect("compile native borrow");
    let mut state = native
        .start_region(BodyId(0))
        .expect("start native borrow region");
    state.write_owned(
        0,
        GuestValue::Struct {
            id: StructId(77),
            fields: Heap::from_values(std::iter::empty()),
        },
    );
    assert_eq!(state.registers[1], SLOT_PACKED_OBJECT);

    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 1)
        .expect("run native borrow region");
    assert!(matches!(chunk, NativeChunk::Yielded));
    let owner = state.take_owned(0).expect("borrow keeps its owner");
    let GuestValue::Struct { id, fields } = owner else {
        panic!("the packed owner remains a struct")
    };
    assert_eq!(id, StructId(77));
    assert!(fields.is_empty());

    state.retire_calls(&mut depth);
    depth.retire(root);
}

#[derive(Clone, Copy, PartialEq)]
enum Shuffle {
    Absent,
    Unrelated,
    Construct,
}

impl Shuffle {
    fn destination(self) -> Reg {
        if self == Shuffle::Construct { 1 } else { 5 }
    }
}

/// The explicit residue retirement ends immediately before a jump target.
fn fused_projection_before_a_jump_target(shuffle: Shuffle, cell_source: bool) -> (Program, usize) {
    let mut code = vec![
        Op::JumpIfIntGe(9, 10, 0),
        Op::Bool(8, false),
        Op::JumpIfTrue(8, 0),
        Op::Int(0, 41),
        Op::Int(6, 1),
    ];
    if shuffle == Shuffle::Absent {
        code.push(Op::Int(5, 1));
    }
    let construct = code.len();
    code.extend([
        Op::Call(1, Callee::Struct(StructId(77)), 0, 1, 0),
        Op::Store(
            Place {
                root: Root::Local(2),
                path: 0,
            },
            Operand {
                place: Place {
                    root: Root::Local(1),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        ),
    ]);
    if shuffle != Shuffle::Absent {
        code.push(Op::Assign(
            shuffle.destination(),
            Operand {
                place: Place {
                    root: Root::Local(6),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        ));
    }
    code.extend([
        Op::Load(
            4,
            Operand {
                place: Place {
                    root: Root::Local(2),
                    path: 1,
                },
                mode: OperandMode::Move,
            },
        ),
        Op::Release(2),
    ]);
    let after = code.len();
    code.extend([
        Op::AddInt(7, 4, shuffle.destination()),
        Op::IncrementInt(9, 0),
        Op::Return(7),
        Op::List(11, 0, 0),
        Op::Return(7),
    ]);
    code[0] = Op::JumpIfIntGe(9, 10, after as u32 + 2);
    code[2] = Op::JumpIfTrue(8, after as u32);
    let mut program = program(code, 12);
    program.paths.push(vec![Proj::Field(0)]);
    let body = &mut program.bodies[0];
    body.scalar = (0..12).map(|reg| ![1, 2, 3, 11].contains(&reg)).collect();
    body.scalar_types = (0..12)
        .map(|reg| match reg {
            1..=3 | 11 => None,
            8 => Some(ScalarType::Bool),
            _ => Some(ScalarType::Int),
        })
        .collect();
    body.scalar_results = body
        .code
        .iter()
        .map(|op| match op {
            Op::Bool(..) => Some(ScalarType::Bool),
            Op::Call(..)
            | Op::Store(
                _,
                Operand {
                    mode: OperandMode::Move,
                    ..
                },
            )
            | Op::Load(
                _,
                Operand {
                    mode: OperandMode::Move,
                    ..
                },
            )
            | Op::List(..) => None,
            _ => Some(ScalarType::Int),
        })
        .collect();
    body.result_scalar = Some(ScalarType::Int);
    if cell_source {
        body.cells.push(6);
    }
    (program, construct)
}

fn fused_projections(program: &Program) -> (NativeProgram, Vec<Option<FusedStruct>>, Vec<bool>) {
    let body = &program.bodies[0];
    let direct = direct_body_candidates(program, &vec![false; program.bodies.len()]);
    assert!(!direct[0], "the body is one the VM runs");
    let native = NativeProgram::compile(program).expect("compile the fused projection");
    let kinds = regional_kinds(body, program);
    let ownership = crate::vm::memory::OwnershipFlow::new(program, body);
    let supported: Vec<_> = body
        .code
        .iter()
        .enumerate()
        .map(|(pc, _)| {
            op_is_native(
                pc,
                body,
                &kinds,
                program,
                &direct,
                false,
                &ownership.state_before(program, body, pc),
            )
        })
        .collect();
    let entries = &native.bodies[0].as_ref().expect("compiled body").entries;
    let mut covered = vec![false; body.code.len()];
    let (fused, skipped) =
        fused_struct_projects(body, program, &kinds, &supported, entries, &mut covered);
    (native, fused, skipped)
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_fused_struct_projection_continues_at_a_jump_target_after_its_shuffle() {
    for shuffle in [Shuffle::Construct, Shuffle::Unrelated, Shuffle::Absent] {
        let (program, construct) = fused_projection_before_a_jump_target(shuffle, false);
        let (native, fused, skipped) = fused_projections(&program);
        let fused = fused[construct].expect("compilation fuses the construction");
        let shuffled = shuffle != Shuffle::Absent;
        let after = construct + if shuffled { 5 } else { 4 };
        assert_eq!(fused.shuffle, shuffled.then_some(construct + 2));
        assert_eq!(fused.next, after);
        assert!(skipped[construct + 1..after].iter().all(|skipped| *skipped));

        let mut depth = CallDepth::new(ExecutionProfile::default());
        let root = depth.admit().expect("root admission");
        let mut state = native.start_region(BodyId(0)).expect("loop region");
        state.write(9, NativeValue::Int(0));
        state.write(10, NativeValue::Int(3));
        state.write(7, NativeValue::Int(0));
        let (chunk, _) = native
            .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 1_000)
            .expect("run the loop");
        assert!(
            matches!(chunk, NativeChunk::Returned(NativeValue::Int(42))),
            "shuffle {shuffled}"
        );
        state.retire_calls(&mut depth);
        depth.retire(root);
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_struct_projection_does_not_fuse_a_shuffle_from_a_captured_slot() {
    let (program, construct) = fused_projection_before_a_jump_target(Shuffle::Unrelated, true);
    let (_, fused, _) = fused_projections(&program);
    assert!(fused[construct].is_none());
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn yields_and_resumes_an_integer_loop_at_exact_backedge_budgets() {
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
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
        let (chunk, fuel) = native
            .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 2)
            .expect("run native chunk");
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
            NativeChunk::VmFallback | NativeChunk::GuardFailed => {
                panic!("a complete scalar loop cannot fall back")
            }
            NativeChunk::ResourceLimit(limit) => panic!("unexpected limit: {limit:?}"),
            NativeChunk::Spawn { .. } => panic!("a scalar loop cannot spawn"),
        }
    }
    assert_eq!(yields, 5);

    state.retire_calls(&mut depth);
    depth.retire(root);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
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
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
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
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn rejects_an_invalid_resume_pc() {
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    let program = program(vec![Op::Int(0, 1), Op::Return(0)], 1);
    let native = NativeProgram::compile(&program).expect("compile native body");
    let mut state = native.start(BodyId(0), &[]).expect("start native body");
    state.pc = 99;
    match native.run_chunk(&mut state, &mut depth, TaskKey::ROOT, 1) {
        Err(error) => {
            assert_eq!(error, "body 0 resumed at invalid native instruction 99")
        }
        Ok(_) => panic!("an invalid native PC must not run"),
    }

    state.retire_calls(&mut depth);
    depth.retire(root);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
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
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn rejects_a_body_with_heap_operations() {
    let mut program = program(vec![Op::Str(0, 0), Op::Return(0)], 1);
    program.strings.push("value".to_string());
    let native = NativeProgram::compile(&program).expect("build native program");
    assert!(!native.supports(BodyId(0)));
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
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
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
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

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
#[allow(
    clippy::print_stdout,
    reason = "the compile timings are this test's report under --nocapture"
)]
fn memory_workloads_compile_natively_with_hot_paths() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../benchmarks/memory");
    let repetitions = if cfg!(debug_assertions) { 1 } else { 5 };
    for case in [
        "alloc_churn",
        "cow_unique",
        "cow_shared",
        "green_fanout",
        "deep_drop",
        "frame_reuse",
        "list_map_churn",
    ] {
        let path = root.join(format!("{case}.wzi"));
        let source = std::fs::read_to_string(&path).expect("workload source");
        let module = crate::project::analyze_source("main", &path.to_string_lossy(), source)
            .expect("workload analyzes");
        let session = crate::api::Session::from_modules(vec![module], 0).expect("workload session");
        assert!(
            session.diagnostics().expect("diagnostics").is_empty(),
            "{case} checks"
        );
        let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
        let program = crate::vm::compile(&session.checked, &units).expect("workload compiles");
        let mut samples = Vec::new();
        let mut native = None;
        for _ in 0..repetitions {
            let started = std::time::Instant::now();
            let compiled = NativeProgram::compile(&program).expect("workload lowers natively");
            samples.push(started.elapsed());
            native = Some(compiled);
        }
        samples.sort();
        let main = session.checked.main_fn().expect("workload main");
        let main_body = program.fn_body(main).expect("workload main body");
        native
            .expect("at least one compile")
            .require_native_hot_paths(&program, main_body)
            .unwrap_or_else(|error| panic!("{case}: {error}"));
        println!(
            "{case}: NativeProgram::compile median {:?} over {repetitions} runs",
            samples[samples.len() / 2]
        );
    }
}

/// The module function index of every helper call on a cycle of `function`.
fn helper_calls_in_loops(function: &cranelift::codegen::ir::Function) -> Vec<u32> {
    use cranelift::codegen::flowgraph::ControlFlowGraph;
    use cranelift::codegen::ir::{ExternalName, InstructionData};

    let cfg = ControlFlowGraph::with_function(function);
    let dfg = &function.dfg;
    let on_cycle = |block: Block| {
        let mut seen = HashSet::new();
        let mut work: Vec<_> = cfg.succ_iter(block).collect();
        while let Some(next) = work.pop() {
            if next == block {
                return true;
            }
            if seen.insert(next) {
                work.extend(cfg.succ_iter(next));
            }
        }
        false
    };
    function
        .layout
        .blocks()
        .filter(|block| on_cycle(*block))
        .flat_map(|block| function.layout.block_insts(block))
        .filter_map(|inst| match dfg.insts[inst] {
            InstructionData::Call { func_ref, .. } => match dfg.ext_funcs[func_ref].name {
                ExternalName::User(name) => Some(function.params.user_named_funcs()[name].index),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn memory_workload_loops_call_only_the_helpers_their_operations_need() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../benchmarks/memory");
    let mut helper_module = JITModule::new(JITBuilder::with_isa(
        native_isa().expect("native isa"),
        default_libcall_names(),
    ));
    let helpers = declare_helpers(&mut helper_module).expect("declare helpers");
    for case in ["frame_reuse", "cow_unique"] {
        let path = root.join(format!("{case}.wzi"));
        let source = std::fs::read_to_string(&path).expect("workload source");
        let module = crate::project::analyze_source("main", &path.to_string_lossy(), source)
            .expect("workload analyzes");
        let session = crate::api::Session::from_modules(vec![module], 0).expect("workload session");
        let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
        let program = crate::vm::compile(&session.checked, &units).expect("workload compiles");
        let main = program
            .fn_body(session.checked.main_fn().expect("workload main"))
            .expect("workload main body");
        let mut calls = None;
        NativeProgram::compile_observed(&program, &mut |body, function| {
            if body == main {
                calls = Some(helper_calls_in_loops(function));
            }
        })
        .expect("workload lowers natively");
        let calls = calls.expect("main compiles natively");
        assert!(
            !calls.contains(&helpers.release.as_u32()),
            "{case}: {calls:?}"
        );
        if case == "frame_reuse" {
            assert_eq!(calls, [helpers.construct_project.as_u32()], "{case}");
        } else {
            for helper in [helpers.list_push, helpers.list_write] {
                assert!(calls.contains(&helper.as_u32()), "{case}: {calls:?}");
            }
        }
    }
}

/// Programs whose loops existing tests run with unchecked list accesses,
/// relative to this crate.
const ELIDING_PROGRAMS: [&str; 4] = [
    "../../benchmarks/memory/cow_unique.wzi",
    "tests/fixtures/embedded/programs/vm/native_regions_mutate_unique_integer_lists_with_exact_counters-01.wzi",
    "tests/fixtures/embedded/programs/vm/native_regions_preserve_scheduler_turns_across_vm_exits-01.wzi",
    "tests/fixtures/embedded/programs/vm/native_scalar_regions_cross_generic_vm_boundaries-01.wzi",
];

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_direct_scalar_relay_retains_call_fuel_and_trap_continuations() {
    let program = compile_file(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/embedded/programs/guest_depth_vm/native-trap-handback-02.wzi"),
    );
    let named = |name| {
        BodyId(
            program
                .bodies
                .iter()
                .position(|body| body.name == name)
                .unwrap() as u32,
        )
    };
    let relay = named("relay");
    let divide = named("divide");
    let native = NativeProgram::compile(&program).unwrap();
    assert!(native.direct_bodies[relay.0 as usize]);
    assert!(native.direct_bodies[divide.0 as usize]);
    assert!(native.supports(relay) && native.supports(divide));
    let call_pc = program.body(relay).code.iter().position(|op| {
            matches!(*op, Op::Call(_, Callee::Fn(id), _, _, 0) if program.fns[id.0 as usize] == divide)
        }).unwrap();
    for fuel in [1, 4000] {
        let mut depth = CallDepth::new(ExecutionProfile::default());
        let root = depth.admit().unwrap();
        let mut state = native
            .start(relay, &[NativeValue::Int(7), NativeValue::Int(0)])
            .unwrap();
        let (mut chunk, left) = native
            .run_chunk(&mut state, &mut depth, TaskKey::ROOT, fuel)
            .unwrap();
        assert_eq!(left, fuel - 1);
        assert_eq!(depth.active(), 2);
        if fuel == 1 {
            assert!(matches!(chunk, NativeChunk::Yielded));
            assert_eq!(state.current(), (divide, 0));
            let (resumed, left) = native
                .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 4000)
                .unwrap();
            assert_eq!(left, 4000);
            chunk = resumed;
        }
        let NativeChunk::Trapped(trap) = chunk else {
            panic!("the admitted relay traps")
        };
        assert_eq!(trap.kind, NativeTrapKind::DivByZero);
        assert_eq!(trap.body, divide);
        assert!(matches!(
            program.body(divide).code[trap.pc as usize],
            Op::DivInt(..)
        ));
        let mut frames = state.into_continuation().frames;
        assert_eq!(
            frames.iter().map(|frame| frame.body).collect::<Vec<_>>(),
            [relay, divide]
        );
        assert_eq!(frames[0].pc as usize, call_pc + 1);
        assert!(frames[0].caller.is_none() && frames[0].ownership.is_none());
        let child = frames.pop().unwrap();
        assert_eq!(child.pc, trap.pc);
        let caller = child.caller.unwrap();
        assert_eq!(caller.body, relay);
        assert_eq!(caller.call_pc as usize, call_pc);
        assert_eq!(caller.pc as usize, call_pc + 1);
        child.ownership.unwrap().retire(&mut depth);
        depth.retire(root);
        assert_eq!(depth.active(), 0);
    }
}

fn assert_native_fixture(relative: &str, expected: &str) {
    let source =
        std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(relative))
            .expect("checked fixture source");
    let module = crate::project::analyze_source("main", "main.wzi", source).unwrap();
    let session = crate::api::Session::from_modules(vec![module], 0).unwrap();
    assert!(session.diagnostics().unwrap().is_empty());
    let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&session.checked, &units).unwrap();
    let native = NativeProgram::compile(&program).unwrap();
    if relative.ends_with("inout_writes_back_on_every_way_out-01.wzi") {
        let (id, body) = program
            .bodies
            .iter()
            .enumerate()
            .find(|(_, body)| body.name == "errs")
            .unwrap();
        let id = BodyId(id as u32);
        assert!(
            body.code
                .iter()
                .enumerate()
                .any(|(pc, op)| matches!(op, Op::IsVariant(..)) && native.supports_region(id, pc))
        );
        assert!(
            body.code
                .iter()
                .enumerate()
                .any(|(pc, op)| matches!(op, Op::Return(..)) && !native.supports_region(id, pc))
        );
    }
    let launch = crate::authority::Launch::unflagged(&session.checked);
    let mut observations = Vec::new();
    for enabled in [false, true] {
        let mut driver = crate::runtime::SimulationDriver::new(crate::interp::eval::TEST_SEED);
        driver.strategy = crate::runtime::ScheduleStrategy::Fifo;
        let tier = enabled.then_some(crate::vm::NativeTier {
            program: &program,
            native: &native,
        });
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::vm::run_main_on(
                &session.checked,
                &units,
                &launch,
                &mut driver,
                ExecutionProfile::default(),
                tier,
            )
        }))
        .map_err(|panic| {
            panic
                .downcast_ref::<&str>()
                .map(|text| text.to_string())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_default()
        });
        observations.push((driver.stdout.clone(), driver.stderr.clone(), outcome));
    }
    assert_eq!(observations[0].0, expected);
    assert_eq!(observations[0].1, "");
    let outcome = observations[0]
        .2
        .as_ref()
        .expect("plain VM never panics the host");
    assert_eq!((outcome.code, &outcome.failure), (0, &None));
    assert_eq!(observations[1], observations[0], "{relative}");
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn inout_parameters_survive_an_aggregate_return_fallback() {
    assert_native_fixture(
        "tests/fixtures/embedded/programs/run/inout_writes_back_on_every_way_out-01.wzi",
        "1 Err(\"no\") 2 7 3\n",
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn native_enum_references_preserve_values_and_callable_constructors() {
    assert_native_fixture(
        "tests/fixtures/embedded/programs/check/bare_variants_are_local_values_and_constructors-01.wzi",
        "",
    );
    assert_native_fixture(
        "tests/fixtures/embedded/programs/vm/function_values_agree-01.wzi",
        "20\n14\n[Wrap(value: 1), Wrap(value: 2)]\n[Some(1), Some(2)]\n",
    );
    assert_native_fixture(
        "tests/fixtures/embedded/programs/vm/sort_by_key_and_desc_agree-01.wzi",
        "key Ada\nkey Lin\nkey Bea\n[Player(name: \"Lin\", score: 12), Player(name: \"Bea\", score: 12), Player(name: \"Ada\", score: 9)]\n[Player(name: \"Bea\", score: 12), Player(name: \"Lin\", score: 12), Player(name: \"Ada\", score: 9)]\n[\"c\", \"b\", \"a\"]\n[(1, 3), (1, 2), (0, 9)]\n[1, 2, 3]\nordinary enum\none\nnegative\npositive\n[1, 2]\n",
    );
    assert_native_fixture(
        "tests/fixtures/embedded/programs/vm/typed_empty_collection_constructors_agree-01.wzi",
        "",
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn native_enum_references_require_a_known_nullary_value() {
    let mut program = program(vec![Op::VariantRef(0, EnumId(0), 0), Op::Return(0)], 1);
    let body = &mut program.bodies[0];
    body.scalar.fill(false);
    body.scalar_types.fill(None);
    body.scalar_results.fill(None);
    body.result_scalar = None;
    body.result_ownership[0] = crate::vm::code::OwnershipClass::Counted;
    for declaration in [Vec::new(), vec![vec![1]]] {
        program.enum_variant_arities = declaration;
        let native = NativeProgram::compile(&program).unwrap();
        assert!(!native.supports(BodyId(0)));
        assert!(!native.supports_region(BodyId(0), 0));
    }
    program.enum_variant_arities = vec![vec![0]];
    let native = NativeProgram::compile(&program).unwrap();
    assert!(native.supports_region(BodyId(0), 0));
    let mut state = native.start_region(BodyId(0)).unwrap();
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().unwrap();
    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 8)
        .unwrap();
    assert!(matches!(chunk, NativeChunk::VmFallback));
    let GuestValue::Enum {
        id,
        variant,
        payload,
    } = state.take_owned(0).unwrap()
    else {
        panic!("nullary enum value")
    };
    assert_eq!(id, EnumId(0));
    assert_eq!(variant, 0);
    assert!(payload.is_empty());
    depth.retire(root);
    program.enum_variant_arities = vec![Vec::new()];
    assert!(NativeProgram::compile(&program).is_err());
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn inout_publication_separates_resumption_from_terminal_traps() {
    use crate::vm::code::{OwnershipClass, ParamDecl, ParamMode};
    let mut program = program(
        vec![
            Op::Int(0, -9),
            Op::NegInt(0, 0),
            Op::Call(2, Callee::Fn(FnId(0)), 4, 0, 0),
            Op::Str(3, 0),
            Op::Return(2),
        ],
        4,
    );
    let body = &mut program.bodies[0];
    body.params = vec![
        ParamDecl {
            mode: ParamMode::Inout,
            ownership: OwnershipClass::None,
        },
        ParamDecl {
            mode: ParamMode::Inout,
            ownership: OwnershipClass::Counted,
        },
    ];
    body.scalar[1] = false;
    body.scalar_types[1] = None;
    body.scalar[3] = false;
    body.scalar_types[3] = None;
    body.scalar_results[3..].fill(None);
    body.result_ownership[3] = OwnershipClass::Counted;
    program.strings.push("stop".into());
    let child = self::program(vec![Op::Int(0, 17), Op::Return(0)], 1)
        .bodies
        .pop()
        .unwrap();
    program.bodies.push(child);
    program.fns.push(BodyId(1));
    let native = NativeProgram::compile(&program).unwrap();
    for limit in [1, 2] {
        let profile = crate::execution::ExecutionOptions {
            max_call_depth: limit,
        }
        .validate()
        .unwrap();
        let mut depth = CallDepth::new(profile);
        let root = depth.admit().unwrap();
        let mut state = native.start_region(BodyId(0)).unwrap();
        state.write(0, NativeValue::Int(5));
        state.write_native_object(
            1,
            NativeObject::Guest(GuestValue::List(WzList::new(vec![GuestValue::Int(11)]))),
        );
        state.write(3, NativeValue::Int(99));
        let (chunk, fuel) = native
            .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 1)
            .unwrap();
        if limit == 1 {
            assert!(matches!(chunk, NativeChunk::ResourceLimit(_)));
            assert_eq!(fuel, 1);
            assert_eq!(depth.active(), 1);
            assert_eq!(state.current(), (BodyId(1), 0));
            let mut frames = state.into_continuation().frames;
            assert_eq!(frames.len(), 2);
            let child = frames.pop().unwrap();
            assert!(matches!(child.ownership, Some(CallOwnership::Refused)));
            assert!(matches!(child.slots[0], NativeSlot::Uninit));
            assert_eq!(child.caller.as_ref().unwrap().call_pc, 2);
            let parent = frames.pop().unwrap();
            assert!(matches!(
                parent.slots[0],
                NativeSlot::Scalar(NativeValue::Int(9))
            ));
            let NativeSlot::Owned(NativeObject::Guest(GuestValue::List(owner))) = &parent.slots[1]
            else {
                panic!("refusal retains caller cleanup owner")
            };
            assert!(matches!(owner.as_slice(), [GuestValue::Int(11)]));
            child.ownership.unwrap().retire(&mut depth);
            depth.retire(root);
            continue;
        } else {
            assert!(matches!(chunk, NativeChunk::Yielded));
            assert_eq!(fuel, 0);
            assert_eq!(depth.active(), 2);
            let caller = &state.call_frames[0];
            assert_eq!(&caller.registers[..2], &[9, SLOT_INT]);
            assert_eq!(caller.registers[7], SLOT_UNINIT);
            let (chunk, _) = native
                .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 8)
                .unwrap();
            assert!(matches!(chunk, NativeChunk::VmFallback));
            assert_eq!(state.current(), (BodyId(0), 3));
            assert_eq!(state.read(2), Some(NativeValue::Int(17)));
            assert_eq!(state.read(0), Some(NativeValue::Int(9)));
            assert_eq!(depth.active(), 1);
        }
        let GuestValue::List(owner) = state.take_owned(1).unwrap() else {
            panic!("inout owner retained")
        };
        assert!(matches!(owner.as_slice(), [GuestValue::Int(11)]));
        depth.retire(root);
    }
    let body = &mut program.bodies[0];
    body.code = vec![
        Op::Int(0, 9),
        Op::Int(2, 7),
        Op::DivIntImm(3, 2, 0),
        Op::Str(3, 0),
        Op::Return(3),
    ];
    body.scalar_results = vec![
        Some(ScalarType::Int),
        Some(ScalarType::Int),
        Some(ScalarType::Int),
        None,
        None,
    ];
    body.result_ownership = vec![OwnershipClass::None; 5];
    body.result_ownership[3] = OwnershipClass::Counted;
    body.unwind = vec![0; 5];
    body.spans = vec![Span::new(0, 0); 5];
    let native = NativeProgram::compile(&program).unwrap();
    let mut state = native.start_region(BodyId(0)).unwrap();
    state.write_native_object(
        1,
        NativeObject::Guest(GuestValue::List(WzList::new(vec![GuestValue::Int(11)]))),
    );
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().unwrap();
    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 8)
        .unwrap();
    assert!(matches!(
        chunk,
        NativeChunk::Trapped(NativeTrap {
            kind: NativeTrapKind::DivByZero,
            body: BodyId(0),
            pc: 2
        })
    ));
    let frame = state.into_continuation().frames.pop().unwrap();
    assert!(matches!(frame.slots[0], NativeSlot::Uninit));
    let NativeSlot::Owned(NativeObject::Guest(GuestValue::List(owner))) = &frame.slots[1] else {
        panic!("trap retains owner for cleanup")
    };
    assert!(matches!(owner.as_slice(), [GuestValue::Int(11)]));
    assert!(frame.caller.is_none());
    depth.retire(root);
    let body = &mut program.bodies[0];
    body.code = vec![
        Op::Int(0, 9),
        Op::NegInt(2, 0),
        Op::Assign(2, Operand::local(0, OperandMode::Move)),
        Op::Str(3, 0),
        Op::Panic(3),
    ];
    body.scalar[3] = false;
    body.scalar_types[3] = None;
    body.scalar_results = vec![
        Some(ScalarType::Int),
        Some(ScalarType::Int),
        Some(ScalarType::Int),
        None,
        None,
    ];
    body.result_ownership = vec![OwnershipClass::None; 5];
    body.result_ownership[3] = OwnershipClass::Counted;
    body.unwind = vec![0; 5];
    body.spans = vec![Span::new(0, 0); 5];
    let native = NativeProgram::compile(&program).unwrap();
    let mut state = native.start_region(BodyId(0)).unwrap();
    state.write_native_object(
        1,
        NativeObject::Guest(GuestValue::List(WzList::new(vec![GuestValue::Int(11)]))),
    );
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().unwrap();
    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 8)
        .unwrap();
    assert!(matches!(chunk, NativeChunk::VmFallback));
    assert_eq!(state.pc(), 3);
    assert_eq!(state.read(0), None);
    assert_eq!(state.registers[1], SLOT_UNINIT);
    depth.retire(root);
}

fn remaining_fixture(
    relative: &str,
    stdout: &str,
    failure: Option<&str>,
) -> (Program, NativeProgram) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);
    let source = std::fs::read_to_string(path).unwrap();
    let module = crate::project::analyze_source("main", "main.wzi", source).unwrap();
    let session = crate::api::Session::from_modules(vec![module], 0).unwrap();
    assert!(session.diagnostics().unwrap().is_empty());
    let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&session.checked, &units).unwrap();
    let native = NativeProgram::compile(&program).unwrap();
    let launch = crate::authority::Launch::unflagged(&session.checked);
    let mut observations = Vec::new();
    for enabled in [false, true] {
        let mut driver = crate::runtime::SimulationDriver::new(crate::interp::eval::TEST_SEED);
        driver.strategy = crate::runtime::ScheduleStrategy::Fifo;
        reset_transitions();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::vm::run_main_on(
                &session.checked,
                &units,
                &launch,
                &mut driver,
                ExecutionProfile::default(),
                enabled.then_some(crate::vm::NativeTier {
                    program: &program,
                    native: &native,
                }),
            )
        }));
        let outcome = outcome.expect("neither backend panics the host");
        assert_eq!(driver.stdout, stdout);
        assert_eq!(driver.stderr, "");
        match failure {
            Some(message) => {
                assert_eq!(outcome.code, 1);
                assert!(outcome.failure.as_ref().unwrap().contains(message));
            }
            None => assert_eq!((outcome.code, &outcome.failure), (0, &None)),
        }
        if enabled {
            assert!(transitions().region_starts > 0);
        }
        observations.push(outcome);
    }
    assert_eq!(observations[0], observations[1]);
    (program, native)
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
#[allow(
    clippy::print_stderr,
    reason = "the actual trap and export bind the regression receipt"
)]
fn remaining_corpus_mutating_trap_keeps_its_vacancy_position() {
    let (program, native) = remaining_fixture(
        "tests/fixtures/embedded/programs/wirm_ownership/failed_mutating_turn_closes_its_linear_binder_before_the_collection-01.wzi",
        "closed 1\nclosed 2\n",
        Some("division by zero"),
    );
    let (id, body) = program
        .bodies
        .iter()
        .enumerate()
        .find(|(_, body)| body.name == "main")
        .unwrap();
    let id = BodyId(id as u32);
    let pc = body
        .code
        .iter()
        .position(|op| matches!(op, Op::DivInt(..) | Op::DivIntImm(_, _, 0)))
        .unwrap();
    let plan = body.unwind[pc];
    let vacancies = &program.cleanups[plan as usize].vacancies;
    assert_eq!(vacancies.len(), 1);
    let path = &program.paths[vacancies[0].path as usize];
    let [Proj::Index(index)] = path.as_slice() else {
        panic!("the actual vacancy has an index")
    };
    let owners = preserved_registers(body, &program);
    let initialized = initialized_registers(body, &program);
    let mask = abnormal_cleanup_publication(body, &program, &owners, &initialized).unwrap();
    assert!(!owners[pc][*index as usize]);
    assert!(mask[pc][*index as usize]);
    let entry = (0..=pc)
        .rfind(|&entry| native.supports_region(id, entry))
        .unwrap();
    let mut state = native.start_region(id).unwrap();
    for (reg, kind) in body.scalar_types.iter().enumerate() {
        if *kind == Some(ScalarType::Int) {
            state.write(reg as Reg, NativeValue::Int(0));
        }
        if owners[entry][reg] {
            state.registers[reg * 2 + 1] = SLOT_OPAQUE;
        }
    }
    state.write(*index, NativeValue::Int(0));
    state.set_pc(entry);
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().unwrap();
    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 4000)
        .unwrap();
    let NativeChunk::Trapped(trap) = chunk else {
        panic!("actual fixture region traps")
    };
    assert_eq!(
        (trap.body, trap.pc, trap.kind),
        (id, pc as u32, NativeTrapKind::DivByZero)
    );
    let frame = state.into_continuation().frames.pop().unwrap();
    assert!(matches!(
        frame.slots[*index as usize],
        NativeSlot::Scalar(NativeValue::Int(0))
    ));
    eprintln!(
        "fixture trap body={id:?} pc={pc} entry={entry} plan={plan} vacancy={:?} path={path:?} exportedIndex={index}:Int(0)",
        vacancies[0]
    );
    depth.retire(root);
}

#[test]
fn remaining_corpus_cleanup_masks_walk_mixed_paths_and_refuse_dead_operands() {
    use crate::vm::code::{CleanupPlan, PlanKind};
    let mut program = program(
        vec![
            Op::Int(0, 7),
            Op::Int(1, 8),
            Op::Int(2, 9),
            Op::Int(3, 99),
            Op::Return(0),
        ],
        5,
    );
    program.paths.push(vec![
        Proj::Field(0),
        Proj::Key(0),
        Proj::Slice(1),
        Proj::Index(2),
    ]);
    program.cleanups.push(CleanupPlan {
        retiring: None,
        vacancies: vec![Place {
            root: Root::Local(4),
            path: 1,
        }],
        entries: Vec::new(),
        kind: PlanKind::Scope,
    });
    program.bodies[0].unwind[4] = 1;
    let owners = preserved_registers(&program.bodies[0], &program);
    let initialized = initialized_registers(&program.bodies[0], &program);
    let mask =
        abnormal_cleanup_publication(&program.bodies[0], &program, &owners, &initialized).unwrap();
    assert_eq!(mask[4], [true, true, true, false, false]);
    assert!(initialized[4].as_ref().unwrap()[3]);
    for (operand, at) in [(0, 0), (1, 1), (2, 2)] {
        let mut bad = program;
        bad.bodies[0].unwind[4] = 0;
        bad.bodies[0].unwind[at] = 1;
        let owners = preserved_registers(&bad.bodies[0], &bad);
        let initialized = initialized_registers(&bad.bodies[0], &bad);
        assert!(
            abnormal_cleanup_publication(&bad.bodies[0], &bad, &owners, &initialized)
                .unwrap_err()
                .contains("not initialized")
        );
        bad.bodies[0].unwind[at] = 0;
        bad.bodies[0].unwind[4] = 1;
        program = bad;
        assert!(!initialized[at].as_ref().unwrap()[operand]);
    }
    program.paths[1] = vec![Proj::Field(0), Proj::Index(5)];
    let owners = preserved_registers(&program.bodies[0], &program);
    let initialized = initialized_registers(&program.bodies[0], &program);
    assert!(
        abnormal_cleanup_publication(&program.bodies[0], &program, &owners, &initialized)
            .unwrap_err()
            .contains("operand 5")
    );
    program.paths[1] = vec![Proj::Index(1)];
    program.bodies[0].code[2] = Op::Assign(2, Operand::local(1, OperandMode::Move));
    let initialized = initialized_registers(&program.bodies[0], &program);
    assert!(
        abnormal_cleanup_publication(&program.bodies[0], &program, &owners, &initialized).is_err()
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn remaining_corpus_task_result_premises_choose_both_publication_paths() {
    use crate::ast::ItemId;
    let program = program(vec![Op::Int(0, 1), Op::Return(0)], 3);
    let native = NativeProgram::compile(&program).unwrap();
    for result_scalar in [
        None,
        Some(ScalarType::Int),
        Some(ScalarType::Float),
        Some(ScalarType::Bool),
        Some(ScalarType::Unit),
    ] {
        for materialized in [false, true] {
            for direct in [false, true] {
                let mut state = native.start_region(BodyId(0)).unwrap();
                state.closure_plans = Rc::new(HashMap::from([(
                    (1, 0),
                    Rc::new(ScalarClosurePlan {
                        body: BodyId(1),
                        module: ModuleId(0),
                        site: ClosureId::new(ItemId::Main, 0),
                        copy: false,
                        captures: vec![(2, false, ScalarKind::Int)],
                        result_scalar,
                    }),
                )]));
                state.write(2, NativeValue::Int(7));
                state.write_native_object(
                    1,
                    NativeObject::ScalarClosure(NativeScalarClosure {
                        plan: state.closure_plans[&(1, 0)].clone(),
                        captures: vec![NativeValue::Int(7)],
                        materialized: None,
                    }),
                );
                state.materialize_elided_allocations = materialized;
                let handle = if direct {
                    assert_eq!(state.start_task(0, 1, 9), HELPER_SUCCESS);
                    let mut tasks = state.take_started_tasks();
                    assert_eq!(tasks.len(), 1);
                    let mut task = tasks.pop().unwrap();
                    assert_eq!(task.captures, [NativeValue::Int(7)]);
                    assert_eq!(task.depth.active(), 1);
                    task.ownership.retire(&mut task.depth);
                    assert_eq!(task.depth.active(), 0);
                    task.handle
                } else {
                    let mut depth = CallDepth::new(ExecutionProfile::default());
                    let root = depth.admit().unwrap();
                    let spawn = state.take_spawn(0, 1).unwrap();
                    assert_eq!(spawn.dst.result_scalar, result_scalar);
                    let handle = state.publish_spawn(spawn.dst);
                    depth.retire(root);
                    handle
                };
                assert_eq!(state.registers[3], SLOT_UNINIT);
                match handle {
                    NativePendingHandle::Compact(task) => {
                        assert!(!materialized && result_scalar.is_some());
                        let value = match result_scalar.unwrap() {
                            ScalarType::Int => NativeValue::Int(17),
                            ScalarType::Float => NativeValue::Float(2.5),
                            ScalarType::Bool => NativeValue::Bool(true),
                            ScalarType::Unit => NativeValue::Unit,
                            ScalarType::Fixed(_) | ScalarType::Raw(_) => {
                                unreachable!("the fixture spawns only the four primitives")
                            }
                        };
                        task.set_done(value);
                        assert!(
                            matches!(task.status(), NativeTaskStatus::Done(actual) if actual == value)
                        );
                    }
                    NativePendingHandle::Heap(task) => {
                        assert!(materialized || result_scalar.is_none());
                        *task.borrow_mut() = TaskResult::Done(GuestValue::str("non-scalar"));
                        assert!(
                            matches!(&*task.borrow(), TaskResult::Done(GuestValue::Str(text)) if &**text == "non-scalar")
                        );
                    }
                }
            }
        }
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn remaining_corpus_unknown_task_refusal_keeps_the_closure_unpublished() {
    use crate::ast::ItemId;
    let program = program(vec![Op::Int(0, 1), Op::Return(0)], 3);
    let native = NativeProgram::compile(&program).unwrap();
    let mut state = native.start_region(BodyId(0)).unwrap();
    state.write_native_object(
        1,
        NativeObject::ScalarClosure(NativeScalarClosure {
            plan: Rc::new(ScalarClosurePlan {
                body: BodyId(1),
                module: ModuleId(0),
                site: ClosureId::new(ItemId::Main, 0),
                copy: false,
                captures: vec![(2, false, ScalarKind::Int)],
                result_scalar: None,
            }),
            captures: vec![NativeValue::Int(7)],
            materialized: None,
        }),
    );
    state.task_profile = crate::execution::ExecutionOptions { max_call_depth: 0 }
        .validate()
        .unwrap();
    let before = state.registers.clone();
    assert_eq!(state.start_task(0, 1, 9), HELPER_FALLBACK);
    assert_eq!(state.registers, before);
    assert!(!state.started_tasks());
    let handle = state.object_handle(1).unwrap();
    let Some(NativeObject::ScalarClosure(closure)) = &state.objects[handle] else {
        panic!("refusal keeps the captured owner")
    };
    assert_eq!(closure.captures, [NativeValue::Int(7)]);
    state.task_profile = crate::execution::ExecutionOptions { max_call_depth: 1 }
        .validate()
        .unwrap();
    assert_eq!(state.start_task(0, 1, 9), HELPER_SUCCESS);
    let mut tasks = state.take_started_tasks();
    let mut task = tasks.pop().unwrap();
    assert!(tasks.is_empty());
    let NativePendingHandle::Heap(handle) = task.handle else {
        panic!("unknown result has a heap handle")
    };
    *handle.borrow_mut() = TaskResult::Cancelled;
    task.ownership.retire(&mut task.depth);
    assert_eq!(task.depth.active(), 0);
    assert!(matches!(&*handle.borrow(), TaskResult::Cancelled));
    assert_eq!(state.registers[3], SLOT_UNINIT);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn remaining_corpus_concurrency_keeps_non_scalar_results_and_scalar_tasks() {
    let (program, native) = remaining_fixture(
        "../../examples/v0.2/concurrency.wzi",
        "user-4 12 11\n[1, 4, 9, 16]\n55\nA finished round 1\nB finished round 1\nA finished round 2\nB finished round 2\n",
        None,
    );
    assert!(
        native
            .closure_plans
            .values()
            .any(|plan| plan.result_scalar.is_none())
    );
    assert!(
        native
            .closure_plans
            .values()
            .any(|plan| plan.result_scalar == Some(ScalarType::Int))
    );
    for plan in native.closure_plans.values() {
        assert_eq!(plan.result_scalar, program.body(plan.body).result_scalar);
    }
    assert!(
        transitions().spawn_exits > 0 || transitions().closure_starts > 0,
        "{:?}",
        transitions()
    );
}

fn compile_file(path: &std::path::Path) -> Program {
    compile_source(path, std::fs::read_to_string(path).expect("program source"))
}

fn compile_source(path: &std::path::Path, source: String) -> Program {
    let module =
        crate::project::analyze_source("main", "main.wzi", source).expect("program analyzes");
    let session = crate::api::Session::from_modules(vec![module], 0).expect("program session");
    assert!(
        session.diagnostics().expect("diagnostics").is_empty(),
        "{} checks",
        path.display()
    );
    let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
    crate::vm::compile(&session.checked, &units)
        .unwrap_or_else(|error| panic!("{}: {error:?}", path.display()))
}

fn retained_linear_caller(dictionary: bool) -> (Program, BodyId, usize) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/embedded/programs/guest_depth_vm/native-limit-handback-01.wzi");
    let mut program = compile_source(
        &path,
        include_str!(
            "../../tests/fixtures/embedded/programs/guest_depth_vm/native-limit-handback-01.wzi"
        )
        .to_owned(),
    );
    let root = BodyId(
        program
            .bodies
            .iter()
            .position(|body| body.name == "main")
            .unwrap() as u32,
    );
    let (pc, function) = program
        .body(root)
        .code
        .iter()
        .enumerate()
        .find_map(|(pc, op)| {
            if let Op::Call(_, Callee::Fn(function), _, _, 0) = *op {
                Some((pc, function))
            } else {
                None
            }
        })
        .unwrap();
    if dictionary {
        let params = program.call_params(Callee::Fn(function)).unwrap().to_vec();
        let id = program.dictionary_calls.len() as u32;
        program
            .dictionary_calls
            .push(crate::vm::code::DictionaryCallDecl { function, params });
        let Op::Call(_, callee, _, _, _) = &mut program.bodies[root.0 as usize].code[pc] else {
            unreachable!()
        };
        *callee = Callee::Dictionary(id);
    }
    (program, root, pc)
}

#[test]
fn retained_linear_call_entries_require_an_after_dispatch_owner() {
    use crate::vm::code::{CleanupDrop, OwnershipClass, PlanKind};
    for dictionary in [false, true] {
        let (mut program, root, pc) = retained_linear_caller(dictionary);
        let body = program.body(root);
        let mut classes = Vec::new();
        crate::vm::memory::OwnershipFlow::new(&program, body).walk(&program, body, |at, facts| {
            if at == pc {
                classes = facts.to_vec();
            }
        });
        assert!(call_retains_linear_cleanup(body, &program, pc, &classes));
        let pending = body.unwind[pc] as usize;
        let PlanKind::PendingCall { resume } = program.cleanups[pending].kind else {
            panic!("the compiled call names its after-dispatch scope")
        };
        let scope = resume as usize;
        let retained = program.cleanups[scope].entries.clone();
        assert_eq!(retained.len(), 1);
        let slot = retained[0].slot as usize;
        assert_eq!(classes[slot], OwnershipClass::Linear);
        for class in [OwnershipClass::None, OwnershipClass::Counted] {
            classes[slot] = class;
            assert!(!call_retains_linear_cleanup(
                program.body(root),
                &program,
                pc,
                &classes
            ));
        }
        classes[slot] = OwnershipClass::Linear;
        program.cleanups[scope].entries.clear();
        assert!(!call_retains_linear_cleanup(
            program.body(root),
            &program,
            pc,
            &classes
        ));
        let Op::Call(_, _, start, _, _) = program.body(root).code[pc] else {
            unreachable!()
        };
        classes[start as usize] = OwnershipClass::Linear;
        program.cleanups[scope].entries.push(CleanupDrop {
            slot: start,
            moved: Vec::new(),
        });
        assert!(!call_retains_linear_cleanup(
            program.body(root),
            &program,
            pc,
            &classes
        ));
        program.cleanups[scope].entries = retained;
        program.cleanups[pending].kind = PlanKind::PendingCall { resume: u32::MAX };
        assert!(!call_retains_linear_cleanup(
            program.body(root),
            &program,
            pc,
            &classes
        ));
        program.cleanups[pending].kind = PlanKind::PendingCall { resume };
        let original = program.body(root).code[pc];
        let Op::Call(dst, callee, start, count, _) = original else {
            unreachable!()
        };
        program.bodies[root.0 as usize].code[pc] = Op::Call(dst, callee, start, count, 1);
        assert!(!call_retains_linear_cleanup(
            program.body(root),
            &program,
            pc,
            &classes
        ));
        program.bodies[root.0 as usize].code[pc] = Op::Int(dst, 0);
        assert!(!call_retains_linear_cleanup(
            program.body(root),
            &program,
            pc,
            &classes
        ));
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn retained_linear_calls_preserve_fuel_refusal_and_opaque_owners() {
    for dictionary in [false, true] {
        let (program, body, pc) = retained_linear_caller(dictionary);
        let native = NativeProgram::compile(&program).unwrap();
        assert!(native.supports_region(body, pc));
        assert!(!native.supports_region(body, pc + 1));
        let Op::Call(dst, _, start, _, _) = program.body(body).code[pc] else {
            unreachable!()
        };
        for fuel in [0, 1, 20] {
            for max_call_depth in [1, 8] {
                let profile = crate::execution::ExecutionOptions { max_call_depth }
                    .validate()
                    .unwrap();
                let mut depth = CallDepth::new(profile);
                let root = depth.admit().unwrap();
                let mut state = native.start_region(body).unwrap();
                state.mark_opaque(0);
                state.write(start, NativeValue::Int(3));
                state.set_pc(pc);
                let (chunk, remaining) = native
                    .run_chunk(&mut state, &mut depth, TaskKey::ROOT, fuel)
                    .unwrap();
                if fuel == 0 {
                    assert!(matches!(chunk, NativeChunk::Yielded));
                    assert_eq!(state.current(), (body, pc as u32));
                    assert_eq!(remaining, 0);
                    assert_eq!(depth.active(), 1);
                } else if max_call_depth == 1 {
                    let NativeChunk::ResourceLimit(refusal) = chunk else {
                        panic!("the child admission refuses")
                    };
                    assert_eq!(refusal.attempted, 2);
                    assert_eq!(depth.active(), 1);
                } else if fuel == 1 {
                    assert!(matches!(chunk, NativeChunk::Yielded));
                    assert_eq!(remaining, 0);
                    assert_eq!(depth.active(), 2);
                } else {
                    assert!(matches!(chunk, NativeChunk::VmFallback));
                    assert_eq!(state.current(), (body, pc as u32 + 1));
                    assert_eq!(state.read(dst), Some(NativeValue::Int(7)));
                    assert_eq!(depth.active(), 1);
                }
                let frames = state.into_continuation().frames;
                assert!(matches!(frames[0].slots[0], NativeSlot::Opaque));
                for frame in frames.into_iter().rev() {
                    if let Some(ownership) = frame.ownership {
                        ownership.retire(&mut depth);
                    }
                }
                assert_eq!(depth.active(), 1);
                depth.retire(root);
                assert_eq!(depth.active(), 0);
            }
        }
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn caller_regions_keep_native_callees_and_useful_continuations() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    for (fixture, expected) in [
        (
            "a_tree_consumer_reads_field_kinds_from_the_schema-01.wzi",
            2000,
        ),
        (
            "a_tree_consumer_reads_field_kinds_from_the_schema-02.wzi",
            4000,
        ),
    ] {
        let program = compile_file(
            &root
                .join("tests/fixtures/embedded/programs/native_agreement")
                .join(fixture),
        );
        let named = |name| {
            BodyId(
                program
                    .bodies
                    .iter()
                    .position(|body| body.name == name)
                    .unwrap() as u32,
            )
        };
        let main = named("main");
        let total = named("total");
        let native = NativeProgram::compile(&program).unwrap();
        assert!(native.direct_bodies[total.0 as usize]);
        assert!(native.supports_region(total, 0));
        let caller = program.body(main);
        let call = caller
            .code
            .iter()
            .position(|op| {
                matches!(op, Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), _, _, 0)
                    if program.fns[program.function(*callee).unwrap().0 as usize] == total)
            })
            .unwrap();
        assert!(matches!(caller.code[call + 1], Op::Concat(..)));
        assert!(!native.supports_region(main, call));
        assert!(!native.supports_region(main, call + 1));
        let body = program.body(total);
        let calls: Vec<_> = body
                .code
                .iter()
                .enumerate()
                .filter_map(|(pc, op)| {
                    matches!(op,
                        Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), _, _, 0)
                        if program.fns[program.function(*callee).unwrap().0 as usize] == named("boxed"))
                    .then_some(pc)
                })
                .collect();
        assert_eq!(calls.len(), 1);
        for pc in calls {
            assert!(matches!(body.code[pc + 1], Op::Assign(..)));
            assert!(native.supports_region(total, pc));
            assert!(native.supports_region(total, pc + 1));
        }
        let profile = ExecutionProfile::default();
        let mut depth = CallDepth::new(profile);
        let permit = depth.admit().unwrap();
        let mut state = native.start_region(total).unwrap();
        state.write(0, NativeValue::Int(2000));
        let mut yields = 0;
        loop {
            match native
                .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 4000)
                .unwrap()
                .0
            {
                NativeChunk::Returned(NativeValue::Int(value)) => {
                    assert_eq!(value, expected);
                    break;
                }
                NativeChunk::Yielded => {
                    yields += 1;
                    assert!(yields < 10);
                }
                _ => panic!("the schema loop must finish natively"),
            }
        }
        assert!(yields > 0);
        assert_eq!(depth.active(), 1);
        depth.retire(permit);
        assert_eq!(depth.active(), 0);
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn an_acyclic_native_argument_region_retains_its_result_and_admission() {
    let program = compile_file(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(
                "tests/fixtures/embedded/programs/native_agreement/a_match_passed_as_a_call_argument_keeps_its_arm-01.wzi",
            ),
        );
    let named = |name| {
        BodyId(
            program
                .bodies
                .iter()
                .position(|body| body.name == name)
                .unwrap() as u32,
        )
    };
    let main = named("main");
    let id = named("id");
    let body = program.body(main);
    let (call_pc, result) = body
        .code
        .iter()
        .enumerate()
        .find_map(|(pc, op)| match *op {
            Op::Call(result, Callee::Fn(function), _, _, 0)
                if program.fns[function.0 as usize] == id =>
            {
                Some((pc, result))
            }
            _ => None,
        })
        .unwrap();
    assert!(matches!(body.code[call_pc + 1], Op::Concat(..)));
    let native = NativeProgram::compile(&program).unwrap();
    assert!(native.supports_region(main, 0));
    assert!(native.direct_bodies[id.0 as usize]);
    assert!(!native.supports_region(main, call_pc));
    assert!(!native.supports_region(main, call_pc + 1));
    for max_call_depth in [1, 2] {
        for fuel in [1, 4000] {
            let profile = crate::execution::ExecutionOptions { max_call_depth }
                .validate()
                .unwrap();
            let mut depth = CallDepth::new(profile);
            let root = depth.admit().unwrap();
            let mut state = native.start_region(main).unwrap();
            let (mut chunk, left) = native
                .run_chunk(&mut state, &mut depth, TaskKey::ROOT, fuel)
                .unwrap();
            if max_call_depth == 1 {
                let NativeChunk::ResourceLimit(limit) = chunk else {
                    panic!("the new region must refuse its child at depth one")
                };
                assert_eq!(limit.limit, 1);
                assert_eq!(limit.attempted, 2);
                assert_eq!(
                    limit.site,
                    FailureSite::Source {
                        module: body.module,
                        span: body.spans[call_pc],
                    }
                );
                assert_eq!(limit.callee.name, "id");
                assert_eq!(state.current(), (id, 0));
                assert!(matches!(state.ownership, Some(CallOwnership::Refused)));
                assert_eq!(left, fuel);
            } else {
                assert_eq!(left, fuel - 1);
                if fuel == 1 {
                    assert!(matches!(chunk, NativeChunk::Yielded));
                    assert_eq!(state.current(), (id, 0));
                    assert_eq!(depth.active(), 2);
                    let (resumed, left) = native
                        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 4000)
                        .unwrap();
                    assert_eq!(left, 4000);
                    chunk = resumed;
                }
                assert!(matches!(chunk, NativeChunk::VmFallback));
                assert_eq!(state.current(), (main, (call_pc + 1) as u32));
                assert_eq!(state.read(result), Some(NativeValue::Int(7)));
            }
            assert_eq!(depth.active(), 1);
            state.retire_calls(&mut depth);
            depth.retire(root);
            assert_eq!(depth.active(), 0);
        }
    }
}

fn borrowed_component(mode: OperandMode, dictionary: bool) -> Program {
    use crate::vm::code::{DictionaryCallDecl, OwnershipClass, ParamDecl, ParamMode};
    let param = ParamDecl {
        mode: ParamMode::ByValue,
        ownership: OwnershipClass::Counted,
    };
    let mut target = program(vec![Op::Return(0)], 1).bodies.remove(0);
    target.params.push(param);
    let mut caller = program(
        vec![
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode,
                },
            ),
            Op::Call(
                2,
                if dictionary {
                    Callee::Dictionary(0)
                } else {
                    Callee::Fn(FnId(0))
                },
                1,
                1,
                0,
            ),
            Op::Str(3, 0),
            Op::Return(3),
        ],
        4,
    )
    .bodies
    .remove(0);
    caller.params.push(param);
    for body in [&mut caller, &mut target] {
        body.scalar.fill(false);
        body.scalar_types.fill(None);
        body.scalar_results.fill(None);
        body.result_scalar = None;
    }
    Program {
        bodies: vec![caller, target],
        fns: vec![BodyId(1)],
        strings: vec!["boundary".into()],
        writebacks: vec![Vec::new()],
        dictionary_calls: if dictionary {
            vec![DictionaryCallDecl {
                function: FnId(0),
                params: vec![param],
            }]
        } else {
            Vec::new()
        },
        ..Program::default()
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn borrowed_components_deliver_owners_without_fresh_call_admission() {
    for dictionary in [false, true] {
        let program = borrowed_component(OperandMode::Borrow, dictionary);
        let native = NativeProgram::compile(&program).unwrap();
        assert!(native.supports_region(BodyId(0), 0));
        assert!(!native.supports_region(BodyId(0), 1));
        for start in [0, 1] {
            for fuel in [0, 1, 3] {
                let mut depth = CallDepth::new(ExecutionProfile::default());
                let root = depth.admit().unwrap();
                let mut state = native.start_region(BodyId(0)).unwrap();
                state.write_native_object(
                    0,
                    NativeObject::Packed(PackedAggregate::new(PackedKind::Struct(StructId(77)))),
                );
                if start == 1 {
                    assert!(state.write_borrowed(1, 0));
                    state.set_pc(1);
                }
                let (mut chunk, left) = native
                    .run_chunk(&mut state, &mut depth, TaskKey::ROOT, fuel)
                    .unwrap();
                if fuel == 0 {
                    assert!(matches!(chunk, NativeChunk::Yielded));
                    assert_eq!(left, 0);
                    assert_eq!(state.current(), (BodyId(0), start as u32));
                    assert_eq!(depth.active(), 1);
                } else {
                    assert_eq!(left, fuel - 1);
                }
                if fuel <= 1 {
                    assert!(matches!(chunk, NativeChunk::Yielded));
                    let (resumed, left) = native
                        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 4)
                        .unwrap();
                    assert_eq!(left, if fuel == 0 { 3 } else { 4 });
                    chunk = resumed;
                }
                assert!(matches!(chunk, NativeChunk::VmFallback));
                assert_eq!(state.current(), (BodyId(0), 2));
                assert_eq!(depth.active(), 1);
                let frames = state.into_continuation().frames;
                assert_eq!(frames.len(), 1);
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
        }
        for mode in [OperandMode::Copy, OperandMode::Move] {
            let program = borrowed_component(mode, dictionary);
            let native = NativeProgram::compile(&program).unwrap();
            assert!(!native.supports_region(BodyId(0), 0));
            assert!(!native.supports_region(BodyId(0), 1));
            assert!(native.start_region(BodyId(0)).is_err());
        }
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn internal_borrowed_calls_keep_refused_and_guarded_owners() {
    for dictionary in [false, true] {
        let program = borrowed_component(OperandMode::Borrow, dictionary);
        let native = NativeProgram::compile(&program).unwrap();
        let profile = crate::execution::ExecutionOptions { max_call_depth: 1 }
            .validate()
            .unwrap();
        let mut depth = CallDepth::new(profile);
        let root = depth.admit().unwrap();
        let mut state = native.start_region(BodyId(0)).unwrap();
        state.write_native_object(
            0,
            NativeObject::Packed(PackedAggregate::new(PackedKind::Struct(StructId(77)))),
        );
        assert!(state.write_borrowed(1, 0));
        state.set_pc(1);
        let (chunk, left) = native
            .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 3)
            .unwrap();
        let NativeChunk::ResourceLimit(limit) = chunk else {
            panic!("guest depth refusal")
        };
        assert_eq!(limit.attempted, 2);
        assert_eq!(left, 3);
        assert_eq!(depth.active(), 1);
        let mut frames = state.into_continuation().frames;
        assert_eq!(frames.len(), 2);
        assert!(matches!(
            frames[0].slots[0],
            NativeSlot::Owned(NativeObject::Packed(_))
        ));
        assert!(matches!(frames[0].slots[1], NativeSlot::Uninit));
        assert!(matches!(frames[0].slots[2], NativeSlot::Uninit));
        let child = frames.pop().unwrap();
        assert!(matches!(child.ownership, Some(CallOwnership::Refused)));
        assert_eq!(child.pc, 0);
        assert_eq!(child.caller.unwrap().call_pc, 1);
        child.ownership.unwrap().retire(&mut depth);
        depth.retire(root);

        let mut depth = CallDepth::new(ExecutionProfile::default());
        let root = depth.admit().unwrap();
        let mut state = native.start_region(BodyId(0)).unwrap();
        state.write_native_object(
            0,
            NativeObject::Packed(PackedAggregate::new(PackedKind::Struct(StructId(77)))),
        );
        state.mark_opaque(1);
        state.set_pc(1);
        let (chunk, left) = native
            .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 3)
            .unwrap();
        assert!(matches!(chunk, NativeChunk::VmFallback));
        assert_eq!(left, 3);
        assert_eq!(state.current(), (BodyId(0), 1));
        assert_eq!(depth.active(), 1);
        let frames = state.into_continuation().frames;
        assert_eq!(frames.len(), 1);
        assert!(matches!(
            frames[0].slots[0],
            NativeSlot::Owned(NativeObject::Packed(_))
        ));
        assert!(matches!(frames[0].slots[1], NativeSlot::Opaque));
        assert!(matches!(frames[0].slots[2], NativeSlot::Uninit));
        depth.retire(root);
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn component_entries_require_a_known_capture_preload_layout() {
    let mut program = program(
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
            Op::Int(1, 2),
            Op::AddInt(2, 0, 1),
            Op::Str(3, 0),
            Op::Return(2),
        ],
        4,
    );
    program.strings.push("boundary".into());
    program.bodies[0].scalar[3] = false;
    program.bodies[0].scalar_types[3] = None;
    program.bodies[0].scalar_results[3] = None;
    assert_eq!(
        native_capture_preloads(&program.bodies[0]),
        Some(vec![(0, 0)])
    );
    let native = NativeProgram::compile(&program).unwrap();
    assert!(!native.supports_region(BodyId(0), 0));
    assert!(native.supports_region(BodyId(0), 1));
    let mut state = native.start_region(BodyId(0)).unwrap();
    state.write(0, NativeValue::Int(40));
    state.set_pc(1);
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().unwrap();
    let (chunk, left) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 3)
        .unwrap();
    assert!(matches!(chunk, NativeChunk::VmFallback));
    assert_eq!(left, 3);
    assert_eq!(state.current(), (BodyId(0), 3));
    assert_eq!(state.read(2), Some(NativeValue::Int(42)));
    depth.retire(root);

    let program = compile_file(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "tests/fixtures/embedded/programs/run/ordinary_arguments_snapshot_before_later_inout_and_callback_mutation-02.wzi",
        ));
    let native = NativeProgram::compile(&program).unwrap();
    let callback = program
        .bodies
        .iter()
        .position(|body| body.name == "fn(..)")
        .unwrap();
    assert!(native_capture_preloads(&program.bodies[callback]).is_none());
    assert!(
        !(0..program.bodies[callback].code.len())
            .any(|pc| native.supports_region(BodyId(callback as u32), pc))
    );
    let main = program
        .bodies
        .iter()
        .position(|body| body.name == "main")
        .unwrap();
    assert_eq!(
        native_capture_preloads(&program.bodies[main]),
        Some(Vec::new())
    );
    assert!(
        (0..program.bodies[main].code.len())
            .any(|pc| native.supports_region(BodyId(main as u32), pc))
    );
}

fn parameter_boundary(params: Vec<crate::vm::code::ParamDecl>, dictionary: bool) -> Program {
    use crate::vm::code::{DictionaryCallDecl, OwnershipClass};
    let count = params.len() as u32;
    let returned = params
        .iter()
        .position(|param| param.ownership == OwnershipClass::Counted)
        .unwrap() as u32;
    let mut code: Vec<_> = (0..count)
        .filter(|&reg| reg != returned)
        .map(Op::Release)
        .collect();
    code.push(Op::Return(returned));
    let mut target = program(code, count).bodies.remove(0);
    target.params = params.clone();
    let mut caller = program(
        vec![
            Op::Call(
                count,
                if dictionary {
                    Callee::Dictionary(0)
                } else {
                    Callee::Fn(FnId(0))
                },
                0,
                count,
                0,
            ),
            Op::Str(count + 1, 0),
            Op::Return(count + 1),
        ],
        count + 2,
    )
    .bodies
    .remove(0);
    caller.params = params.clone();
    for body in [&mut caller, &mut target] {
        body.scalar.fill(false);
        body.scalar_types.fill(None);
        body.scalar_results.fill(None);
        body.result_scalar = None;
        for (reg, param) in body.params.iter().enumerate() {
            if param.ownership == OwnershipClass::None {
                body.scalar[reg] = true;
                body.scalar_types[reg] = Some(ScalarType::Int);
            }
        }
    }
    Program {
        bodies: vec![caller, target],
        fns: vec![BodyId(1)],
        strings: vec!["boundary".into()],
        writebacks: vec![Vec::new()],
        dictionary_calls: if dictionary {
            vec![DictionaryCallDecl {
                function: FnId(0),
                params,
            }]
        } else {
            Vec::new()
        },
        ..Program::default()
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn counted_parameter_boundaries_move_every_declared_owner() {
    use crate::vm::code::{OwnershipClass, ParamDecl, ParamMode};
    let counted = ParamDecl {
        mode: ParamMode::ByValue,
        ownership: OwnershipClass::Counted,
    };
    let scalar = ParamDecl {
        mode: ParamMode::ByValue,
        ownership: OwnershipClass::None,
    };
    for dictionary in [false, true] {
        for params in [
            vec![counted],
            vec![counted, scalar],
            vec![scalar, counted],
            vec![counted, counted],
        ] {
            let program = parameter_boundary(params.clone(), dictionary);
            let native = NativeProgram::compile(&program).unwrap();
            assert!(native.supports_region(BodyId(0), 0));
            for fuel in [0, 1, 3] {
                let mut state = native.start_region(BodyId(0)).unwrap();
                for (reg, param) in params.iter().enumerate() {
                    if param.ownership == OwnershipClass::Counted {
                        state.write_native_object(
                            reg as u32,
                            NativeObject::Packed(PackedAggregate::new(PackedKind::Struct(
                                StructId(77 + reg as u32),
                            ))),
                        );
                    } else {
                        state.write(reg as u32, NativeValue::Int(9));
                    }
                }
                let mut depth = CallDepth::new(ExecutionProfile::default());
                let root = depth.admit().unwrap();
                let (mut chunk, left) = native
                    .run_chunk(&mut state, &mut depth, TaskKey::ROOT, fuel)
                    .unwrap();
                assert_eq!(left, fuel.saturating_sub(1));
                if fuel <= 1 {
                    assert!(matches!(chunk, NativeChunk::Yielded));
                    assert_eq!(depth.active(), if fuel == 0 { 1 } else { 2 });
                    let (next, left) = native
                        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 4)
                        .unwrap();
                    assert_eq!(left, if fuel == 0 { 3 } else { 4 });
                    chunk = next;
                }
                assert!(matches!(chunk, NativeChunk::VmFallback));
                assert_eq!(state.current(), (BodyId(0), 1));
                assert_eq!(depth.active(), 1);
                let frames = state.into_continuation().frames;
                assert_eq!(frames.len(), 1);
                assert!(
                    frames[0].slots[..params.len()]
                        .iter()
                        .all(|slot| matches!(slot, NativeSlot::Uninit))
                );
                assert!(matches!(
                    frames[0].slots[params.len()],
                    NativeSlot::Owned(NativeObject::Packed(_))
                ));
                depth.retire(root);
            }
            let mut nonmatching = parameter_boundary(params.clone(), dictionary);
            let counted_at = params
                .iter()
                .rposition(|param| param.ownership == OwnershipClass::Counted)
                .unwrap();
            nonmatching.bodies[0].params[counted_at] = scalar;
            let native = NativeProgram::compile(&nonmatching).unwrap();
            assert!(!native.supports_region(BodyId(0), 0));
            assert!(native.start_region(BodyId(0)).is_err());
        }
        let mut local = parameter_boundary(vec![counted, counted], dictionary);
        local.bodies[0].params.pop();
        local.bodies[0].code.insert(
            0,
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
        );
        local.bodies[0].spans.insert(0, Span::new(0, 0));
        local.bodies[0].unwind.insert(0, 0);
        local.bodies[0]
            .result_ownership
            .insert(0, OwnershipClass::Counted);
        local.bodies[0].scalar_results.insert(0, None);
        let native = NativeProgram::compile(&local).unwrap();
        assert!(!(0..local.bodies[0].code.len()).any(|pc| native.supports_region(BodyId(0), pc)));
        assert!(native.start_region(BodyId(0)).is_err());
        let mut inout = parameter_boundary(vec![counted], dictionary);
        inout.bodies[0].params[0].mode = ParamMode::Inout;
        let native = NativeProgram::compile(&inout).unwrap();
        assert!(!native.supports_region(BodyId(0), 0));
        assert!(native.start_region(BodyId(0)).is_err());
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn counted_parameter_admission_never_proves_a_runtime_owner() {
    use crate::vm::code::{OwnershipClass, ParamDecl, ParamMode};
    let counted = ParamDecl {
        mode: ParamMode::ByValue,
        ownership: OwnershipClass::Counted,
    };
    for dictionary in [false, true] {
        let program = parameter_boundary(vec![counted], dictionary);
        let native = NativeProgram::compile(&program).unwrap();
        for opaque in [false, true] {
            let mut state = native.start_region(BodyId(0)).unwrap();
            if opaque {
                state.mark_opaque(0);
            }
            let mut depth = CallDepth::new(ExecutionProfile::default());
            let root = depth.admit().unwrap();
            let (chunk, fuel) = native
                .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 3)
                .unwrap();
            assert!(matches!(chunk, NativeChunk::VmFallback));
            assert_eq!(fuel, 3);
            assert_eq!(depth.active(), 1);
            assert_eq!(state.current(), (BodyId(0), 0));
            let frames = state.into_continuation().frames;
            assert_eq!(frames.len(), 1);
            assert!(matches!(frames[0].slots[1], NativeSlot::Uninit));
            assert!(if opaque {
                matches!(frames[0].slots[0], NativeSlot::Opaque)
            } else {
                matches!(frames[0].slots[0], NativeSlot::Uninit)
            });
            depth.retire(root);
        }
        let mut state = native.start_region(BodyId(0)).unwrap();
        state.write_native_object(
            0,
            NativeObject::Packed(PackedAggregate::new(PackedKind::Struct(StructId(77)))),
        );
        let moved = state.take_native_object(0).unwrap();
        let mut depth = CallDepth::new(ExecutionProfile::default());
        let root = depth.admit().unwrap();
        let (chunk, fuel) = native
            .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 3)
            .unwrap();
        assert!(matches!(chunk, NativeChunk::VmFallback));
        assert_eq!(fuel, 3);
        assert_eq!(depth.active(), 1);
        assert_eq!(state.registers[1], SLOT_UNINIT);
        assert!(matches!(moved, NativeObject::Packed(_)));
        depth.retire(root);

        let mut state = native.start_region(BodyId(0)).unwrap();
        state.write_native_object(
            0,
            NativeObject::Packed(PackedAggregate::new(PackedKind::Struct(StructId(77)))),
        );
        let mut depth = CallDepth::new(
            crate::execution::ExecutionOptions { max_call_depth: 1 }
                .validate()
                .unwrap(),
        );
        let root = depth.admit().unwrap();
        let (chunk, fuel) = native
            .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 3)
            .unwrap();
        let NativeChunk::ResourceLimit(limit) = chunk else {
            panic!("counted call depth refusal")
        };
        assert_eq!((limit.limit, limit.attempted), (1, 2));
        assert_eq!(fuel, 3);
        assert_eq!(depth.active(), 1);
        let mut frames = state.into_continuation().frames;
        assert_eq!(frames.len(), 2);
        assert!(matches!(frames[0].slots[0], NativeSlot::Uninit));
        assert!(matches!(frames[0].slots[1], NativeSlot::Uninit));
        assert!(matches!(
            frames[1].slots[0],
            NativeSlot::Owned(NativeObject::Packed(_))
        ));
        let child = frames.pop().unwrap();
        assert!(matches!(child.ownership, Some(CallOwnership::Refused)));
        assert_eq!(child.caller.unwrap().call_pc, 0);
        child.ownership.unwrap().retire(&mut depth);
        depth.retire(root);
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn counted_parameter_frontiers_use_original_dictionary_erasure() {
    use crate::vm::code::{OwnershipClass, ParamDecl, ParamMode};
    let counted = ParamDecl {
        mode: ParamMode::ByValue,
        ownership: OwnershipClass::Counted,
    };
    let scalar = ParamDecl {
        mode: ParamMode::ByValue,
        ownership: OwnershipClass::None,
    };
    let mut program = parameter_boundary(vec![counted], true);
    program.bodies[1].params[0] = scalar;
    program.bodies[1].scalar[0] = true;
    program.bodies[1].scalar_types[0] = Some(ScalarType::Int);
    program.bodies[1].scalar_results[0] = Some(ScalarType::Int);
    program.bodies[1].result_scalar = Some(ScalarType::Int);
    let native = NativeProgram::compile(&program).unwrap();
    assert!(native.supports_region(BodyId(0), 0));
    let mut state = native.start_region(BodyId(0)).unwrap();
    state.write(0, NativeValue::Int(17));
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().unwrap();
    let (chunk, fuel) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 3)
        .unwrap();
    assert!(matches!(chunk, NativeChunk::VmFallback));
    assert_eq!(fuel, 2);
    assert_eq!(state.read(1), Some(NativeValue::Int(17)));
    assert_eq!(state.registers[1], SLOT_UNINIT);
    assert_eq!(depth.active(), 1);
    depth.retire(root);

    let mut erased = parameter_boundary(vec![counted], true);
    erased.dictionary_calls[0].params[0] = scalar;
    erased.bodies[0].code.insert(0, Op::Int(0, 17));
    erased.bodies[0].spans.insert(0, Span::new(0, 0));
    erased.bodies[0].unwind.insert(0, 0);
    erased.bodies[0]
        .result_ownership
        .insert(0, OwnershipClass::None);
    erased.bodies[0]
        .scalar_results
        .insert(0, Some(ScalarType::Int));
    let native = NativeProgram::compile(&erased).unwrap();
    assert!(!(0..erased.bodies[0].code.len()).any(|pc| native.supports_region(BodyId(0), pc)));
    assert!(native.start_region(BodyId(0)).is_err());

    let checked = compile_file(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "tests/fixtures/embedded/programs/interfaces/an_interface_bound_dispatches_on_every_backend-01.wzi",
        ));
    assert!(checked.dictionary_calls.iter().any(|decl| {
        decl.params
            .iter()
            .zip(&checked.body(checked.fn_body(decl.function).unwrap()).params)
            .any(|(erased, concrete)| {
                erased.ownership == OwnershipClass::Counted
                    && concrete.ownership == OwnershipClass::None
            })
    }));
}

pub(super) fn native_instructions(program: &Program, index: usize) -> Vec<bool> {
    let direct_bodies = direct_body_candidates(program, &vec![false; program.bodies.len()]);
    let body = &program.bodies[index];
    let kinds = regional_kinds(body, program);
    let ownership = crate::vm::memory::OwnershipFlow::new(program, body);
    body.code
        .iter()
        .copied()
        .enumerate()
        .map(|(pc, _)| {
            op_is_native(
                pc,
                body,
                &kinds,
                program,
                &direct_bodies,
                direct_bodies[index],
                &ownership.state_before(program, body, pc),
            )
        })
        .collect()
}

fn list_guards_of(program: &Program, index: usize) -> ListGuards {
    let body = &program.bodies[index];
    let native = native_instructions(program, index);
    native_list_guards(body, program, &native, &SignFacts::analyze(body, program))
}

/// The native list reads and writes through an index inside a loop.
fn loop_list_accesses(program: &Program, index: usize, guards: &ListGuards) -> Vec<usize> {
    let body = &program.bodies[index];
    let native = native_instructions(program, index);
    body.code
        .iter()
        .enumerate()
        .filter(|(pc, op)| {
            let path = match **op {
                Op::ReadPath(
                    _,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(_),
                                path,
                            },
                        mode: OperandMode::Copy,
                    },
                )
                | Op::WritePath(
                    Place {
                        root: Root::Local(_),
                        path,
                    },
                    Operand {
                        place:
                            Place {
                                root: Root::Local(_),
                                path: 0,
                            },
                        mode: OperandMode::Move,
                    },
                ) => path,
                _ => return false,
            };
            native[*pc]
                && list_index(program, path).is_some()
                && guards
                    .regions
                    .iter()
                    .filter(|region| **region == guards.regions[*pc])
                    .count()
                    > 1
        })
        .map(|(pc, _)| pc)
        .collect()
}

/// Follows every native path from a resume point, tracking whether the
/// access's guard has run since the owner was last invalidated, and returns
/// an unchecked access some path reaches without it.
fn unguarded_access(program: &Program, compiled: &NativeProgram, index: usize) -> Option<usize> {
    let body = &program.bodies[index];
    let entries = &compiled.bodies[index].as_ref()?.entries;
    let native = native_instructions(program, index);
    let sign = SignFacts::analyze(body, program);
    let guards = native_list_guards(body, program, &native, &sign);
    let resumable = native_resume_points(body, &native, entries);
    let guarded = guarded_loop_entries(body, &native, &resumable, &guards);
    for (access, owner) in guards
        .lists
        .iter()
        .enumerate()
        .filter_map(|(pc, owner)| owner.map(|owner| (pc, owner)))
    {
        let (Op::ReadPath(
            _,
            Operand {
                place:
                    Place {
                        root: Root::Local(_),
                        path,
                    },
                mode: OperandMode::Copy,
            },
        )
        | Op::WritePath(
            Place { root: _, path },
            Operand {
                place:
                    Place {
                        root: Root::Local(_),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        )) = body.code[access]
        else {
            return Some(access);
        };
        let needed = list_index(program, path)
            .and_then(|index| sign.upper_bound_at(access, index))
            .and_then(|maximum| maximum.checked_add(1))
            .expect("an unchecked access has a bounded index");
        let runs_guard = |pc: usize| {
            guarded[pc]
                && guards.guards[guards.regions[pc]]
                    .iter()
                    .any(|guard| guard.owner == owner && guard.minimum_len >= needed)
        };
        let mut seen = vec![[false; 2]; body.code.len()];
        let mut work: Vec<_> = (0..body.code.len())
            .filter(|pc| resumable[*pc])
            .map(|pc| (pc, runs_guard(pc)))
            .collect();
        while let Some((pc, holds)) = work.pop() {
            if mem::replace(&mut seen[pc][usize::from(holds)], true) {
                continue;
            }
            if pc == access && !holds {
                return Some(access);
            }
            if !native[pc]
                || matches!(
                    body.code[pc],
                    Op::Call(_, Callee::Fn(_) | Callee::Dictionary(_), _, _, 0) | Op::Spawn(..)
                )
            {
                continue;
            }
            let holds = holds && !invalidates_list_root(body.code[pc], owner, program);
            for next in op_successors(body, pc)
                .into_iter()
                .filter(|next| *next < body.code.len())
            {
                let entered = guards.regions[next] != guards.regions[pc] && runs_guard(next);
                work.push((next, holds || entered));
            }
        }
    }
    None
}

#[test]
fn loop_regions_are_the_strongly_connected_components() {
    let program = program(
        vec![
            Op::Int(0, 0),
            Op::Int(1, 10),
            Op::JumpIfIntGe(0, 1, 9),
            Op::Int(2, 0),
            Op::JumpIfIntGe(2, 1, 7),
            Op::JumpIfTrue(3, 8),
            Op::IncrementInt(2, 4),
            Op::IncrementInt(0, 2),
            Op::Jump(6),
            Op::JumpIfIntGe(2, 1, 11),
            Op::IncrementInt(2, 9),
            Op::Return(0),
        ],
        4,
    );
    let regions = loop_regions(&program.bodies[0]);
    assert!((2..=8).all(|pc| regions[pc] == regions[2]));
    assert_eq!(regions[9], regions[10]);
    let mut distinct = vec![regions[0], regions[1], regions[2], regions[9], regions[11]];
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(distinct.len(), 5);
}

#[test]
fn only_borrows_place_checks_and_element_stores_keep_a_list_guard() {
    let mut program = program(Vec::new(), 4);
    program.paths = vec![Vec::new(), vec![Proj::Index(1)], vec![Proj::Index(0)]];
    program.captures = vec![vec![CaptureSrc::Snapshot(Operand {
        place: Place {
            root: Root::Local(0),
            path: 0,
        },
        mode: OperandMode::Copy,
    })]];
    program.writebacks = vec![Vec::new()];
    let kept = [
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
        Op::CheckPlace(Root::Local(0), 1),
        Op::WritePath(
            Place {
                root: Root::Local(0),
                path: 1,
            },
            Operand {
                place: Place {
                    root: Root::Local(2),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        ),
        Op::Load(
            1,
            Operand {
                place: Place {
                    root: Root::Local(2),
                    path: 0,
                },
                mode: OperandMode::Borrow,
            },
        ),
        Op::AddInt(1, 2, 3),
        Op::ReadPath(
            1,
            Operand {
                place: Place {
                    root: Root::Local(2),
                    path: 1,
                },
                mode: OperandMode::Copy,
            },
        ),
    ];
    for op in kept {
        assert!(!invalidates_list_root(op, 0, &program), "{op:?}");
    }
    let ended = [
        Op::Assign(
            1,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: OperandMode::Copy,
            },
        ),
        Op::Load(
            1,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: OperandMode::Copy,
            },
        ),
        Op::Store(
            Place {
                root: Root::Local(1),
                path: 0,
            },
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: OperandMode::Copy,
            },
        ),
        Op::Closure(1, BodyId(0), 0),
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
        Op::Assign(
            0,
            Operand {
                place: Place {
                    root: Root::Local(1),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        ),
        Op::Load(
            0,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: OperandMode::Borrow,
            },
        ),
        Op::Load(
            1,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        ),
        Op::Store(
            Place {
                root: Root::Local(0),
                path: 0,
            },
            Operand {
                place: Place {
                    root: Root::Local(1),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        ),
        Op::List(0, 1, 0),
        Op::Release(0),
        Op::Load(
            1,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 1,
                },
                mode: OperandMode::Move,
            },
        ),
        Op::WritePath(
            Place {
                root: Root::Local(0),
                path: 0,
            },
            Operand {
                place: Place {
                    root: Root::Local(2),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        ),
        Op::WritePath(
            Place {
                root: Root::Local(0),
                path: 2,
            },
            Operand {
                place: Place {
                    root: Root::Local(1),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        ),
        Op::WritePath(
            Place {
                root: Root::Local(0),
                path: 1,
            },
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        ),
        Op::IterLen(1, 0),
        Op::Call(1, Callee::Struct(StructId(0)), 0, 1, 0),
        Op::Call(0, Callee::Fn(FnId(0)), 1, 0, 0),
    ];
    for op in ended {
        assert!(invalidates_list_root(op, 0, &program), "{op:?}");
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot open files under its isolation")]
fn loops_keep_their_unchecked_list_accesses() {
    use super::guards::tests::{
        CONTINUATION, IN_BOUNDS, NESTED, SEQUENTIAL, SHARED, SHARED_WITH_BRANCH, SHORT,
        SHORT_WITH_BRANCH, SUMMED, SUMMED_WITH_BRANCH, compile,
    };
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let existing = ELIDING_PROGRAMS.map(|path| compile_file(&root.join(path)));
    let fixtures = [
        SHORT,
        SHARED,
        SUMMED,
        SHORT_WITH_BRANCH,
        SHARED_WITH_BRANCH,
        SUMMED_WITH_BRANCH,
        NESTED,
        SEQUENTIAL,
        IN_BOUNDS,
        CONTINUATION,
    ]
    .map(|source| compile(source).1);
    for (case, program) in existing.iter().chain(&fixtures).enumerate() {
        let module = program
            .bodies
            .iter()
            .find(|body| body.name == "main")
            .expect("main body")
            .module;
        let mut accesses = 0;
        for index in
            (0..program.bodies.len()).filter(|index| program.bodies[*index].module == module)
        {
            let guards = list_guards_of(program, index);
            for pc in loop_list_accesses(program, index, &guards) {
                accesses += 1;
                assert!(
                    guards.lists[pc].is_some(),
                    "case {case}: the access at {pc} of {} keeps its checks:\n{:?}",
                    program.bodies[index].name,
                    program.bodies[index].code
                );
            }
        }
        assert!(accesses > 0, "case {case} has a loop access");
    }
    let workload = &existing[0];
    let cow_unique = workload
        .bodies
        .iter()
        .position(|body| body.name == "main")
        .expect("main body");
    let guards = list_guards_of(workload, cow_unique);
    assert_eq!(guards.lists.iter().flatten().count(), 3);
    assert_eq!(
        guards.guards.iter().flatten().copied().collect::<Vec<_>>(),
        [ListGuard {
            owner: 0,
            minimum_len: 4096
        }]
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn every_native_path_to_an_unchecked_access_runs_its_guard() {
    use super::guards::tests::{
        CONTINUATION, IN_BOUNDS, NESTED, SEQUENTIAL, SHARED, SHARED_WITH_BRANCH, SHORT,
        SHORT_WITH_BRANCH, SUMMED, SUMMED_WITH_BRANCH, compile,
    };
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut programs: Vec<_> = [
        SHORT,
        SHARED,
        SUMMED,
        SHORT_WITH_BRANCH,
        SHARED_WITH_BRANCH,
        SUMMED_WITH_BRANCH,
        NESTED,
        SEQUENTIAL,
        IN_BOUNDS,
        CONTINUATION,
    ]
    .into_iter()
    .map(|source| compile(source).1)
    .collect();
    programs.extend(
        ELIDING_PROGRAMS[1..]
            .iter()
            .map(|path| compile_file(&root.join(path))),
    );
    for directory in ["../../benchmarks/memory", "../../examples/v0.1"] {
        let mut paths: Vec<_> = std::fs::read_dir(root.join(directory))
            .expect("program directory")
            .map(|entry| entry.expect("directory entry").path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "wzi"))
            .collect();
        paths.sort();
        programs.extend(paths.iter().map(|path| compile_file(path)));
    }
    let mut unchecked = 0;
    for program in &programs {
        let compiled = NativeProgram::compile(program).expect("program lowers natively");
        for index in 0..program.bodies.len() {
            assert_eq!(unguarded_access(program, &compiled, index), None);
            unchecked += list_guards_of(program, index)
                .lists
                .iter()
                .flatten()
                .count();
        }
    }
    assert_eq!(unchecked, 20, "unchecked accesses across the programs");
}
