use wizrt::{
    Body, Completion, FailureKind, Fault, Handle, Image, Instruction, RingOp, TargetDriver, Ticket,
    ValueType, encode,
};
use wizrt_target_witness::BufferPlatform;

fn image() -> Vec<u8> {
    let body = Body::new(
        vec![],
        ValueType::Unit,
        1,
        vec![Instruction::Unit { dst: 0 }, Instruction::Return { src: 0 }],
    )
    .unwrap();
    encode(&Image::new(0, vec![], vec![body]).unwrap()).unwrap()
}

#[test]
fn bootstrap_channel_carries_ring_reads_and_writes() {
    let mut driver = BufferPlatform::default();
    let channel = driver.bootstrap().unwrap();
    driver.feed(channel, b"hello").unwrap();
    let read = driver
        .submit(RingOp::Read {
            handle: channel,
            max: 3,
        })
        .unwrap();
    let write = driver
        .submit(RingOp::Write {
            handle: channel,
            data: b"ok".to_vec(),
        })
        .unwrap();
    assert_eq!(
        driver.complete().unwrap(),
        Some(Completion::Read {
            ticket: read,
            data: b"hel".to_vec()
        })
    );
    assert_eq!(
        driver.complete().unwrap(),
        Some(Completion::Written {
            ticket: write,
            len: 2
        })
    );
    assert_eq!(driver.complete().unwrap(), None);
    assert_eq!(driver.sent(channel).unwrap(), b"ok");
}

#[test]
fn a_blocked_read_completes_once_cancelled_and_never_as_data() {
    let mut driver = BufferPlatform::default();
    let channel = driver.bootstrap().unwrap();
    let read = driver
        .submit(RingOp::Read {
            handle: channel,
            max: 8,
        })
        .unwrap();
    assert_eq!(driver.complete().unwrap(), None);
    assert_eq!(driver.close(channel), Err(Fault::Busy(channel)));
    driver.cancel(read).unwrap();
    driver.feed(channel, b"late").unwrap();
    assert_eq!(
        driver.complete().unwrap(),
        Some(Completion::Cancelled { ticket: read })
    );
    assert_eq!(driver.complete().unwrap(), None);
    assert_eq!(driver.cancel(read), Err(Fault::UnknownTicket(read)));
    driver.close(channel).unwrap();
    assert_eq!(driver.close(channel), Err(Fault::UnknownHandle(channel)));
}

#[test]
fn unknown_handles_are_refused() {
    let mut driver = BufferPlatform::default();
    let missing = Handle(99);
    assert_eq!(
        driver.submit(RingOp::Read {
            handle: missing,
            max: 1
        }),
        Err(Fault::UnknownHandle(missing))
    );
    assert_eq!(
        driver.cancel(Ticket(7)),
        Err(Fault::UnknownTicket(Ticket(7)))
    );
}

#[test]
fn monotonic_time_only_moves_forward() {
    let mut driver = BufferPlatform::default();
    assert_eq!(driver.monotonic().unwrap(), 0);
    driver.advance(5);
    driver.advance(u64::MAX);
    assert_eq!(driver.monotonic().unwrap(), u64::MAX);
}

#[test]
fn spawn_admits_a_valid_image_and_refuses_garbage() {
    let mut driver = BufferPlatform::default();
    let child = driver.spawn(&image()).unwrap();
    assert_ne!(child, driver.bootstrap().unwrap());
    assert_eq!(driver.spawned(), [child]);
    assert_eq!(driver.spawn(b"not an image"), Err(Fault::BadImage));
    assert_eq!(driver.spawned(), [child]);
}

#[test]
fn a_hung_up_channel_fails_ring_operations_instead_of_blocking_or_succeeding() {
    let mut driver = BufferPlatform::default();
    let channel = driver.bootstrap().unwrap();
    driver.feed(channel, b"tail").unwrap();
    driver.hang_up(channel).unwrap();
    let write = driver
        .submit(RingOp::Write {
            handle: channel,
            data: b"x".to_vec(),
        })
        .unwrap();
    let drain = driver
        .submit(RingOp::Read {
            handle: channel,
            max: 8,
        })
        .unwrap();
    let eof = driver
        .submit(RingOp::Read {
            handle: channel,
            max: 8,
        })
        .unwrap();
    let failed = |ticket| Completion::Failed {
        ticket,
        kind: FailureKind::PeerClosed,
    };
    assert_eq!(driver.complete().unwrap(), Some(failed(write)));
    assert_eq!(
        driver.complete().unwrap(),
        Some(Completion::Read {
            ticket: drain,
            data: b"tail".to_vec()
        })
    );
    assert_eq!(driver.complete().unwrap(), Some(failed(eof)));
    assert_eq!(driver.sent(channel).unwrap(), b"");
}

#[test]
fn bootstrap_is_refused_once_its_channel_is_closed() {
    let mut driver = BufferPlatform::default();
    let channel = driver.bootstrap().unwrap();
    driver.close(channel).unwrap();
    assert_eq!(driver.bootstrap(), Err(Fault::UnknownHandle(channel)));
}
