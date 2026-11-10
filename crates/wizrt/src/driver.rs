use alloc::vec::Vec;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Handle(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Ticket(pub u64);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Request {
    Handles,
    RingIo,
    MonotonicTime,
    Console,
    Spawn,
    Bootstrap,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum RingOp {
    Read { handle: Handle, max: usize },
    Write { handle: Handle, data: Vec<u8> },
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Completion {
    Read { ticket: Ticket, data: Vec<u8> },
    Written { ticket: Ticket, len: usize },
    Cancelled { ticket: Ticket },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fault {
    Unsupported(Request),
    UnknownHandle(Handle),
    UnknownTicket(Ticket),
    Busy(Handle),
    BadImage,
}

pub trait TargetDriver {
    type Error;

    fn stdout(&mut self, text: &str) -> Result<(), Self::Error>;
    fn stderr(&mut self, text: &str) -> Result<(), Self::Error>;

    fn close(&mut self, _handle: Handle) -> Result<(), Fault> {
        Err(Fault::Unsupported(Request::Handles))
    }

    fn submit(&mut self, _op: RingOp) -> Result<Ticket, Fault> {
        Err(Fault::Unsupported(Request::RingIo))
    }

    fn complete(&mut self) -> Result<Option<Completion>, Fault> {
        Err(Fault::Unsupported(Request::RingIo))
    }

    fn cancel(&mut self, _ticket: Ticket) -> Result<(), Fault> {
        Err(Fault::Unsupported(Request::RingIo))
    }

    fn monotonic(&mut self) -> Result<u64, Fault> {
        Err(Fault::Unsupported(Request::MonotonicTime))
    }

    fn spawn(&mut self, _image: &[u8]) -> Result<Handle, Fault> {
        Err(Fault::Unsupported(Request::Spawn))
    }

    fn bootstrap(&mut self) -> Result<Handle, Fault> {
        Err(Fault::Unsupported(Request::Bootstrap))
    }
}
