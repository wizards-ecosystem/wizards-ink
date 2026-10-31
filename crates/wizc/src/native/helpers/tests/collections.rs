use super::*;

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
            crate::native::helpers::list_read(std::ptr::from_mut(&mut state), 2, 0, 1, 1),
            HELPER_FALLBACK
        );
        assert_eq!(state.registers, before);
        assert_eq!(
            crate::native::helpers::list_read(std::ptr::from_mut(&mut state), 2, 0, 1, 2),
            HELPER_FALLBACK
        );
        assert_eq!(state.registers, before);
        state.write(1, NativeValue::Int(0));
        assert_eq!(
            crate::native::helpers::list_read(std::ptr::from_mut(&mut state), 2, 0, 1, 1),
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
