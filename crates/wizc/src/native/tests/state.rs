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
    let task = NativeScalarTask::new(Rc::clone(&arena));
    let shared = task.clone();
    assert_eq!(arena.borrow().entries.len(), 1);

    drop(task);
    assert!(arena.borrow().entries[0].is_some());
    drop(shared);
    assert!(arena.borrow().entries[0].is_none());

    let reused = NativeScalarTask::new(Rc::clone(&arena));
    assert_eq!(reused.handle.index, 0);
    assert_eq!(arena.borrow().entries.len(), 1);
    drop(reused);
    for _ in 0..10_000 {
        drop(NativeScalarTask::new(Rc::clone(&arena)));
    }
    let arena = arena.borrow();
    assert_eq!(arena.entries.len(), 1);
    assert_eq!(arena.free, [0]);
}

#[test]
fn retiring_a_materialized_compact_task_keeps_its_guest_result() {
    let arena = Rc::new(RefCell::new(NativeTaskArena::default()));
    let task = NativeScalarTask::new(Rc::clone(&arena));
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
    let shared = Rc::clone(&storage);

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
                Rc::clone(&schemas),
                Rc::clone(&schema_tags),
                0,
                std::iter::empty(),
            )
            .expect("the empty tree fits");
            for _ in 0..DEPTH {
                tree = TreeAggregate::append(
                    Rc::clone(&tree.storage),
                    Rc::clone(&schemas),
                    Rc::clone(&schema_tags),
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
