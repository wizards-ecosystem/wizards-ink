use std::fmt::Display;
use std::io::{self, BufRead, Write};

pub(crate) const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;

pub(crate) const PARSE_ERROR: i32 = -32700;
pub(crate) const INVALID_REQUEST: i32 = -32600;
pub(crate) const METHOD_NOT_FOUND: i32 = -32601;
pub(crate) const INVALID_PARAMS: i32 = -32602;
pub(crate) const NOT_INITIALIZED: i32 = -32002;
pub(crate) const BACKLOG_EXCEEDED: i32 = -32000;
pub(crate) const UNSUPPORTED_PROTOCOL_VERSION: i32 = -32022;
pub(crate) const REQUEST_CANCELLED: i32 = -32800;
pub(crate) const REQUEST_FAILED: i32 = -32803;

pub(crate) enum Line {
    Bytes(Vec<u8>),
    Eof,
    TooLong,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum LineEnding {
    Lf,
    CrLf,
    Eof,
}

impl LineEnding {
    pub(crate) const fn byte_len(self) -> usize {
        match self {
            Self::Lf => 1,
            Self::CrLf => 2,
            Self::Eof => 0,
        }
    }
}

pub(crate) enum DetailedLine {
    Bytes(Vec<u8>, LineEnding),
    Eof,
    TooLong,
}

pub(crate) fn write_line<T: Display + ?Sized>(out: &mut dyn Write, payload: &T) -> io::Result<()> {
    writeln!(out, "{payload}")?;
    out.flush()
}

pub(crate) fn read_line_with_limit(input: &mut dyn BufRead, limit: usize) -> io::Result<Line> {
    Ok(match read_line_with_limit_and_ending(input, limit)? {
        DetailedLine::Bytes(bytes, _) => Line::Bytes(bytes),
        DetailedLine::Eof => Line::Eof,
        DetailedLine::TooLong => Line::TooLong,
    })
}

pub(crate) fn read_line_with_limit_and_ending(
    input: &mut dyn BufRead,
    limit: usize,
) -> io::Result<DetailedLine> {
    let mut bytes = Vec::new();
    let mut too_long = false;
    let buffered_limit = limit.saturating_add(2);
    loop {
        let available = input.fill_buf()?;
        if available.is_empty() {
            return Ok(line_at_end_of_input(bytes, too_long, limit));
        }

        let consumed = available
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(available.len(), |newline| newline + 1);
        if !too_long {
            if bytes.len().saturating_add(consumed) > buffered_limit {
                too_long = true;
                bytes.clear();
            } else {
                bytes
                    .try_reserve(consumed)
                    .map_err(|_| io::Error::from(io::ErrorKind::OutOfMemory))?;
                bytes.extend_from_slice(&available[..consumed]);
            }
        }
        let ended = available[..consumed].ends_with(b"\n");
        input.consume(consumed);
        if ended {
            return Ok(line_at_newline(bytes, too_long, limit));
        }
    }
}

fn line_at_end_of_input(bytes: Vec<u8>, too_long: bool, limit: usize) -> DetailedLine {
    if too_long || bytes.len() > limit {
        DetailedLine::TooLong
    } else if bytes.is_empty() {
        DetailedLine::Eof
    } else {
        DetailedLine::Bytes(bytes, LineEnding::Eof)
    }
}

fn line_at_newline(mut bytes: Vec<u8>, too_long: bool, limit: usize) -> DetailedLine {
    let mut ending = LineEnding::Lf;
    if bytes.ends_with(b"\n") {
        bytes.pop();
        if bytes.ends_with(b"\r") {
            bytes.pop();
            ending = LineEnding::CrLf;
        }
    }
    if too_long || bytes.len() > limit {
        return DetailedLine::TooLong;
    }
    DetailedLine::Bytes(bytes, ending)
}

#[cfg(test)]
#[path = "wire/tests.rs"]
mod tests;
