use super::*;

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
