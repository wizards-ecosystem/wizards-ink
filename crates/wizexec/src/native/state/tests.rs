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
