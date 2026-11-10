use wizrt::{Fault, Handle, Request, RingOp, TargetDriver, Ticket};

struct ConsoleOnly;

impl TargetDriver for ConsoleOnly {
    type Error = core::convert::Infallible;

    fn stdout(&mut self, _text: &str) -> Result<(), Self::Error> {
        Ok(())
    }

    fn stderr(&mut self, _text: &str) -> Result<(), Self::Error> {
        Ok(())
    }
}

fn family(request: Request) -> u8 {
    match request {
        Request::Handles => 0,
        Request::RingIo => 1,
        Request::MonotonicTime => 2,
        Request::Console => 3,
        Request::Spawn => 4,
        Request::Bootstrap => 5,
    }
}

#[test]
fn a_driver_without_a_family_refuses_that_family_by_name() {
    let mut driver = ConsoleOnly;
    let op = RingOp::Write {
        handle: Handle(0),
        data: Vec::new(),
    };
    let refusals = [
        driver.close(Handle(0)),
        driver.submit(op).map(drop),
        driver.complete().map(drop),
        driver.cancel(Ticket(0)),
        driver.monotonic().map(drop),
        driver.spawn(&[]).map(drop),
        driver.bootstrap().map(drop),
    ]
    .map(|result| match result {
        Err(Fault::Unsupported(request)) => family(request),
        other => panic!("expected a named refusal, found {other:?}"),
    });
    assert_eq!(refusals, [0, 1, 1, 1, 2, 4, 5]);
}
