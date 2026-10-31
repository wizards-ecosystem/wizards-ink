use super::*;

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

#[test]
fn selected_field_preserves_the_source_until_explicit_retirement() {
    let mut state = state(2);
    state.write_object(
        0,
        structure(PAIR, vec![GuestValue::Int(1), GuestValue::Int(2)]),
    );
    // SAFETY: the live state contains the declared field and destination.
    let result = unsafe {
        crate::native::helpers::select_field_object(
            std::ptr::from_mut(&mut state),
            1,
            0,
            [0u32].as_ptr(),
            1,
            1,
        )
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
