//! `make_mut` on a shared handle: the copy-on-write arm detaches a counted copy.

use super::super::*;

#[test]
fn make_mut_on_a_shared_handle_detaches_a_counted_copy_and_records_the_clone() {
    reset_counters();
    let mut writer = Heap::new(vec![Value::Int(1), Value::Int(2)]);
    let reader = writer.clone();
    assert!(!writer.is_unique());
    assert_eq!(counters().retains, 1);

    writer.make_mut().push(Value::Int(3));

    assert!(
        !writer.ptr_eq(&reader),
        "the writer detached into its own node"
    );
    assert!(writer.is_unique());
    assert_eq!(
        reader.strong_count(),
        1,
        "the original keeps the reader's count"
    );
    assert!(matches!(reader.as_slice(), [Value::Int(1), Value::Int(2)]));
    assert!(matches!(
        writer.as_slice(),
        [Value::Int(1), Value::Int(2), Value::Int(3)]
    ));
    let detached = counters();
    assert_eq!(detached.cow_clones, 1);
    assert_eq!(detached.allocations, 2);
    assert_eq!((detached.retains, detached.releases), (1, 1));
    assert_eq!(detached.live, 2);

    writer.make_mut().push(Value::Int(4));
    assert_eq!(
        counters().cow_clones,
        1,
        "a unique handle is written in place"
    );
    drop(writer);
    drop(reader);
    assert_eq!(counters().live, 0);
}

#[test]
fn a_detached_copy_carries_the_drain_and_reset_hooks_of_its_source() {
    reset_counters();
    let mut frame = FrameContext::new(1);
    let mut writer = Heap::new(vec![Value::Int(1)]);
    let reader = writer.clone();
    writer.make_mut().push(Value::Tuple(Heap::new(Vec::new())));
    let node = writer.ptr;
    let storage = writer.as_ptr();
    assert_eq!(counters().live, 3);

    drop(writer);
    assert_eq!(
        counters().live,
        1,
        "the copy's drain hook retired the child with the copy"
    );

    let reused = Heap::new(vec![Value::Int(9)]);
    assert_eq!(reused.ptr, node);
    assert_eq!(
        reused.as_ptr(),
        storage,
        "the copy's reset hook kept the payload storage on reuse"
    );
    assert!(matches!(reused.as_slice(), [Value::Int(9)]));
    assert!(matches!(reader.as_slice(), [Value::Int(1)]));
    drop(reused);
    drop(reader);
    frame.finish();
    assert_eq!(counters().live, 0);
}
