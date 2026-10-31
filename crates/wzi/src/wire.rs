use std::io::{self, BufRead};

pub(crate) const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;

pub(crate) enum Line {
    Bytes(Vec<u8>),
    Eof,
    TooLong,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
            return if too_long || bytes.len() > limit {
                Ok(DetailedLine::TooLong)
            } else if bytes.is_empty() {
                Ok(DetailedLine::Eof)
            } else {
                Ok(DetailedLine::Bytes(bytes, LineEnding::Eof))
            };
        }

        let consumed = available
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(available.len(), |at| at + 1);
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
            let mut ending = LineEnding::Lf;
            if bytes.ends_with(b"\n") {
                bytes.pop();
                if bytes.ends_with(b"\r") {
                    bytes.pop();
                    ending = LineEnding::CrLf;
                }
            }
            if too_long || bytes.len() > limit {
                return Ok(DetailedLine::TooLong);
            }
            return Ok(DetailedLine::Bytes(bytes, ending));
        }
    }
}

#[cfg(test)]
#[path = "wire/tests.rs"]
mod tests;
