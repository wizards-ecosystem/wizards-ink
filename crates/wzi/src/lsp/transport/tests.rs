use super::*;

fn request(id: i32) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "test", "params": {}})
}

fn cancel(id: i32) -> Value {
    json!({"jsonrpc": "2.0", "method": "$/cancelRequest", "params": {"id": id}})
}

#[test]
fn queue_overload_keeps_admitted_cancellation_responsive() {
    let cancellations = Cancellations::default();
    let (frames, writer) = frame_queue(1, 128);

    assert!(writer.deliver(Frame::Message(request(1), 32), &cancellations));
    assert!(writer.deliver(Frame::Message(request(2), 32), &cancellations));
    assert!(writer.deliver(Frame::Message(cancel(1), 32), &cancellations));

    assert!(matches!(frames.recv(), Frame::Message(message, 32) if message == request(1)));
    assert!(cancellations.dequeue(&json!(1)));
    assert!(!cancellations.dequeue(&json!(2)));
    assert!(matches!(frames.recv(), Frame::Overloaded));
    assert!(matches!(frames.recv(), Frame::Eof));
}

#[test]
fn overload_terminal_permanently_closes_admission() {
    let cancellations = Cancellations::default();
    let (frames, writer) = frame_queue(1, 128);

    assert!(writer.deliver(Frame::Message(request(1), 32), &cancellations));
    assert!(writer.deliver(Frame::Message(request(2), 32), &cancellations));
    assert!(matches!(frames.recv(), Frame::Message(_, 32)));
    assert!(matches!(frames.recv(), Frame::Overloaded));

    assert!(writer.deliver(Frame::Message(request(3), 32), &cancellations));
    assert!(!cancellations.dequeue(&json!(2)));
    assert!(!cancellations.dequeue(&json!(3)));
    assert!(!writer.deliver(Frame::Eof, &cancellations));
    assert!(matches!(frames.recv(), Frame::Eof));

    let (abandoned, writer) = frame_queue(1, 128);
    drop(abandoned);
    assert!(!writer.deliver(Frame::Message(request(4), 32), &cancellations));
    assert!(!cancellations.dequeue(&json!(4)));
    cancellations.observe(&request(5));
    assert!(!writer.deliver(Frame::Message(cancel(5), 32), &cancellations));
    assert!(!cancellations.dequeue(&json!(5)));
}

#[test]
fn queue_enforces_aggregate_message_bytes_at_the_exact_boundary() {
    let cancellations = Cancellations::default();
    let (frames, writer) = frame_queue(3, 4);

    assert!(writer.deliver(Frame::Message(request(1), 2), &cancellations));
    assert!(writer.deliver(Frame::Message(request(2), 2), &cancellations));
    assert!(writer.deliver(Frame::Message(request(3), 1), &cancellations));

    assert!(matches!(frames.recv(), Frame::Message(_, 2)));
    assert!(matches!(frames.recv(), Frame::Message(_, 2)));
    assert!(matches!(frames.recv(), Frame::Overloaded));
    assert!(!cancellations.dequeue(&json!(3)));
}

#[test]
fn only_valid_cancel_notifications_bypass_queue_admission() {
    let cancellations = Cancellations::default();
    let (frames, writer) = frame_queue(1, 128);
    let malformed = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "$/cancelRequest",
        "params": {"id": 1}
    });

    assert!(writer.deliver(Frame::Message(malformed.clone(), 32), &cancellations));
    assert!(matches!(frames.recv(), Frame::Message(message, 32) if message == malformed));

    assert!(writer.deliver(Frame::Message(request(1), 32), &cancellations));
    assert!(writer.deliver(Frame::Message(cancel(1), 32), &cancellations));
    assert!(matches!(frames.recv(), Frame::Message(_, 32)));
    assert!(cancellations.dequeue(&json!(1)));
}
