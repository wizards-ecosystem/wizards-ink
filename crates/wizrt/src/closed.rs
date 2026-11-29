extern crate std;

use std::io::{self, Write};
use std::process::ExitCode;

// What a shell reports for a process a closed pipe ended: 128 plus SIGPIPE.
const STATUS: u8 = 141;

/// The quiet exit of a host process whose output's reader has gone, or `None` for any other write failure.
pub fn exit_for(error: &io::Error) -> Option<ExitCode> {
    (error.kind() == io::ErrorKind::BrokenPipe).then(|| ExitCode::from(STATUS))
}

/// A program's own output stream: a failed write is the program's error, and once the run is over a reader that went away ends the process quietly.
#[derive(Debug)]
pub struct Guest<W> {
    stream: W,
    closed: Option<ExitCode>,
}

impl<W: Write> Guest<W> {
    pub fn new(stream: W) -> Self {
        Self {
            stream,
            closed: None,
        }
    }

    pub fn closed(&self) -> Option<ExitCode> {
        self.closed
    }

    fn noted<T>(&mut self, result: io::Result<T>) -> io::Result<T> {
        if let Err(error) = &result {
            self.closed = self.closed.or_else(|| exit_for(error));
        }
        result
    }
}

impl<W: Write> Write for Guest<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.stream.write(bytes);
        self.noted(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        let flushed = self.stream.flush();
        self.noted(flushed)
    }
}
