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
    Failed { ticket: Ticket, kind: FailureKind },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FailureKind {
    PeerClosed,
    Exhausted,
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fault {
    Unsupported(Request),
    UnknownHandle(Handle),
    UnknownTicket(Ticket),
    Busy(Handle),
    BadImage,
}

/// A console write the host could not make; the runtime panics with spec/03's text for the stream.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct WriteFailed;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WasmConsole {
    Stdout,
    Stderr,
}

impl WasmConsole {
    /// Borrow the calling module's UTF-8 bytes for the duration of one target write.
    pub fn write(
        self,
        driver: &mut dyn TargetDriver,
        memory: &[u8],
        offset: u32,
        length: u32,
    ) -> Result<(), WriteFailed> {
        let start = usize::try_from(offset).map_err(|_| WriteFailed)?;
        let len = usize::try_from(length).map_err(|_| WriteFailed)?;
        let bytes = memory
            .get(start..)
            .and_then(|tail| tail.get(..len))
            .ok_or(WriteFailed)?;
        let text = core::str::from_utf8(bytes).map_err(|_| WriteFailed)?;
        match self {
            Self::Stdout => driver.stdout(text),
            Self::Stderr => driver.stderr(text),
        }
    }
}

pub trait TargetDriver {
    fn stdout(&mut self, text: &str) -> Result<(), WriteFailed>;
    fn stderr(&mut self, text: &str) -> Result<(), WriteFailed>;

    fn close(&mut self, handle: Handle) -> Result<(), Fault>;
    fn submit(&mut self, op: RingOp) -> Result<Ticket, Fault>;
    fn complete(&mut self) -> Result<Option<Completion>, Fault>;
    fn cancel(&mut self, ticket: Ticket) -> Result<(), Fault>;
    fn monotonic(&mut self) -> Result<u64, Fault>;
    fn spawn(&mut self, image: &[u8]) -> Result<Handle, Fault>;
    fn bootstrap(&mut self) -> Result<Handle, Fault>;
}

#[macro_export]
macro_rules! refuse_all_but_console {
    () => {
        fn close(&mut self, _handle: $crate::Handle) -> Result<(), $crate::Fault> {
            Err($crate::Fault::Unsupported($crate::Request::Handles))
        }

        fn submit(&mut self, _op: $crate::RingOp) -> Result<$crate::Ticket, $crate::Fault> {
            Err($crate::Fault::Unsupported($crate::Request::RingIo))
        }

        fn complete(&mut self) -> Result<Option<$crate::Completion>, $crate::Fault> {
            Err($crate::Fault::Unsupported($crate::Request::RingIo))
        }

        fn cancel(&mut self, _ticket: $crate::Ticket) -> Result<(), $crate::Fault> {
            Err($crate::Fault::Unsupported($crate::Request::RingIo))
        }

        fn monotonic(&mut self) -> Result<u64, $crate::Fault> {
            Err($crate::Fault::Unsupported($crate::Request::MonotonicTime))
        }

        fn spawn(&mut self, _image: &[u8]) -> Result<$crate::Handle, $crate::Fault> {
            Err($crate::Fault::Unsupported($crate::Request::Spawn))
        }

        fn bootstrap(&mut self) -> Result<$crate::Handle, $crate::Fault> {
            Err($crate::Fault::Unsupported($crate::Request::Bootstrap))
        }
    };
}
