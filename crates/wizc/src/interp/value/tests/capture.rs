use super::*;

#[test]
fn capture_moves_empty_the_payload_and_copy_reads_preserve_it() {
    let cell = Heap::new(RefCell::new(Value::Int(7)));
    let mut captures = [
        Capture::Cell(cell.clone()),
        Capture::Snapshot(Value::Int(9)),
    ];
    for (capture, expected) in captures.iter_mut().zip([7, 9]) {
        assert!(matches!(capture.read(), Value::Int(value) if value == expected));
        assert!(matches!(capture.take(), Value::Int(value) if value == expected));
        assert!(matches!(capture.read(), Value::Unit));
    }
    assert!(matches!(*cell.borrow(), Value::Unit));
    *cell.borrow_mut() = Value::Int(11);
    assert!(matches!(captures[0].read(), Value::Int(11)));
}
