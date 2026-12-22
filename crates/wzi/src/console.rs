use std::fmt;
use std::io::{self, Write};
use std::process::ExitCode;

use wizexec::io::io_reason;

pub(super) use wizrt::closed::Guest;

macro_rules! out {
    ($($text:tt)*) => {
        $crate::console::stdout(format_args!($($text)*))
    };
}

macro_rules! outln {
    ($($text:tt)*) => {
        $crate::console::stdout(format_args!("{}\n", format_args!($($text)*)))
    };
}

macro_rules! eout {
    ($($text:tt)*) => {
        $crate::console::stderr(format_args!($($text)*))
    };
}

macro_rules! eoutln {
    ($($text:tt)*) => {
        $crate::console::stderr(format_args!("{}\n", format_args!($($text)*)))
    };
}

pub(super) use {eout, eoutln, out, outln};

#[derive(Debug)]
pub(super) enum WriteFailure {
    Stdout(io::Error),
    Stderr(io::Error),
}

impl fmt::Display for WriteFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stdout(error) => {
                write!(formatter, "cannot write to stdout: {}", io_reason(error))
            }
            Self::Stderr(error) => {
                write!(formatter, "cannot write to stderr: {}", io_reason(error))
            }
        }
    }
}

impl WriteFailure {
    pub(super) fn exit_code(self) -> ExitCode {
        match &self {
            Self::Stdout(error) => {
                ended(error).unwrap_or_else(|| exit(eoutln!("error: {self}"), ExitCode::FAILURE))
            }
            Self::Stderr(error) => ended(error).unwrap_or(ExitCode::FAILURE),
        }
    }
}

fn ended(error: &io::Error) -> Option<ExitCode> {
    wizrt::closed::exit_for(error).map(ExitCode::from)
}

pub(super) fn stdout(text: fmt::Arguments<'_>) -> Result<(), WriteFailure> {
    let mut stdout = io::stdout().lock();
    stdout
        .write_fmt(text)
        .and_then(|()| stdout.flush())
        .map_err(WriteFailure::Stdout)
}

pub(super) fn stderr(text: fmt::Arguments<'_>) -> Result<(), WriteFailure> {
    io::stderr()
        .lock()
        .write_fmt(text)
        .map_err(WriteFailure::Stderr)
}

pub(super) fn exit(written: Result<(), WriteFailure>, code: ExitCode) -> ExitCode {
    written.map_or_else(WriteFailure::exit_code, |()| code)
}

/// The exit of a stdio session that ended on `error`: quiet when its reader has gone.
pub(super) fn session_failed(error: &io::Error) -> ExitCode {
    ended(error).unwrap_or_else(|| exit(eoutln!("error: {}", io_reason(error)), ExitCode::FAILURE))
}
