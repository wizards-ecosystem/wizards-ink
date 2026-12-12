use super::{NativeView, NativeViews};

#[test]
fn a_view_reached_through_its_address_sees_the_owners_writes_and_the_owner_sees_its_own() {
    let mut views = NativeViews::default();
    views.set(
        0,
        NativeView {
            handle: 7,
            ..NativeView::default()
        },
    );
    let address = views.address(0) as usize;
    views.set(
        0,
        NativeView {
            handle: 8,
            ..NativeView::default()
        },
    );
    let seen = std::ptr::with_exposed_provenance_mut::<NativeView>(address);
    // SAFETY: the address names a live view that no reference covers, as compiled code reads it.
    assert_eq!(unsafe { (*seen).handle }, 8);
    // SAFETY: as above, written as compiled code appends.
    unsafe { (*seen).len = 3 };
    let taken = views.take(0).map(|view| (view.handle, view.len));
    assert_eq!(taken, Some((8, 3)));
    assert_eq!(views.get(0).map(|view| view.handle), Some(0));
}

#[test]
fn a_native_field_loan_follows_its_owner_without_holding_the_field() {
    use std::rc::Rc;

    use crate::interp::value::{PlaceStep, Value};
    use wizir::code::BodyId;

    let mut state = super::NativeState::new(BodyId(0), 4, Rc::default());
    state.write_value(
        0,
        Value::new_tuple([Value::new_tuple([Value::Int(7)]), Value::Int(0)]),
    );
    let Value::Tuple(before) = state.copy_value(0).expect("the owned tuple") else {
        panic!("expected a tuple");
    };

    let Value::Tuple(field) = &before[0] else {
        panic!("expected a tuple field");
    };
    state.lend_place(1, 0, vec![PlaceStep::Field(0)]).unwrap();
    state.lend_place(2, 1, vec![]).unwrap();
    assert_eq!(field.strong_count(), 1);
    state.clear_register(1);
    drop(state.replace_field_path(0, [1], Value::Int(1)));
    drop(before);

    let Value::Tuple(value) = state
        .take_value(2)
        .expect("the borrowed field in the new block")
    else {
        panic!("expected the tuple field");
    };
    assert!(matches!(value[0], Value::Int(7)));
}
