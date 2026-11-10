use wizrt::{Fault, Handle, Request, RingOp, TargetDriver, Ticket};

struct ConsoleOnly;

impl TargetDriver for ConsoleOnly {
    type Error = core::convert::Infallible;

    wizrt::refuse_all_but_console!();

    fn stdout(&mut self, _text: &str) -> Result<(), Self::Error> {
        Ok(())
    }

    fn stderr(&mut self, _text: &str) -> Result<(), Self::Error> {
        Ok(())
    }
}

#[test]
fn an_implementer_that_declines_a_family_refuses_it_by_name() {
    let mut driver = ConsoleOnly;
    let op = RingOp::Write {
        handle: Handle(0),
        data: Vec::new(),
    };
    assert_eq!(
        driver.close(Handle(0)),
        Err(Fault::Unsupported(Request::Handles))
    );
    assert_eq!(driver.submit(op), Err(Fault::Unsupported(Request::RingIo)));
    assert_eq!(driver.complete(), Err(Fault::Unsupported(Request::RingIo)));
    assert_eq!(
        driver.cancel(Ticket(0)),
        Err(Fault::Unsupported(Request::RingIo))
    );
    assert_eq!(
        driver.monotonic(),
        Err(Fault::Unsupported(Request::MonotonicTime))
    );
    assert_eq!(driver.spawn(&[]), Err(Fault::Unsupported(Request::Spawn)));
    assert_eq!(
        driver.bootstrap(),
        Err(Fault::Unsupported(Request::Bootstrap))
    );
}
