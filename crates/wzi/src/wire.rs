use std::io::{self, BufRead};

pub const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;

pub enum Line {
    Bytes(Vec<u8>),
    Eof,
    TooLong,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    CrLf,
    Eof,
}

impl LineEnding {
    pub const fn byte_len(self) -> usize {
        match self {
            Self::Lf => 1,
            Self::CrLf => 2,
            Self::Eof => 0,
        }
    }
}

pub enum DetailedLine {
    Bytes(Vec<u8>, LineEnding),
    Eof,
    TooLong,
}

pub fn read_line_with_limit(input: &mut dyn BufRead, limit: usize) -> io::Result<Line> {
    Ok(match read_line_with_limit_and_ending(input, limit)? {
        DetailedLine::Bytes(bytes, _) => Line::Bytes(bytes),
        DetailedLine::Eof => Line::Eof,
        DetailedLine::TooLong => Line::TooLong,
    })
}

pub fn read_line_with_limit_and_ending(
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
mod tests {
    use std::io::Cursor;

    use super::{
        DetailedLine, Line, LineEnding, read_line_with_limit, read_line_with_limit_and_ending,
    };

    #[test]
    fn the_limit_counts_content_and_preserves_the_next_line() {
        let mut input = Cursor::new(b"1234\r\n12345\nnext".to_vec());
        assert!(matches!(
            read_line_with_limit(&mut input, 4).unwrap(),
            Line::Bytes(bytes) if bytes == b"1234"
        ));
        assert!(matches!(
            read_line_with_limit(&mut input, 4).unwrap(),
            Line::TooLong
        ));
        assert!(matches!(
            read_line_with_limit(&mut input, 4).unwrap(),
            Line::Bytes(bytes) if bytes == b"next"
        ));
        assert!(matches!(
            read_line_with_limit(&mut input, 4).unwrap(),
            Line::Eof
        ));
    }

    #[test]
    fn an_unterminated_oversized_line_is_drained_without_becoming_eof() {
        let mut input = Cursor::new(b"12345".to_vec());
        assert!(matches!(
            read_line_with_limit(&mut input, 4).unwrap(),
            Line::TooLong
        ));
        assert!(matches!(
            read_line_with_limit(&mut input, 4).unwrap(),
            Line::Eof
        ));
    }

    #[test]
    fn a_carriage_return_only_counts_as_content_without_a_newline() {
        let mut input = Cursor::new(b"1234\r".to_vec());
        assert!(matches!(
            read_line_with_limit(&mut input, 4).unwrap(),
            Line::TooLong
        ));
    }

    #[test]
    fn callers_that_need_framing_can_distinguish_line_endings() {
        let mut input = Cursor::new(b"crlf\r\nlf\nlast".to_vec());
        assert!(matches!(
            read_line_with_limit_and_ending(&mut input, 8).unwrap(),
            DetailedLine::Bytes(bytes, LineEnding::CrLf) if bytes == b"crlf"
        ));
        assert!(matches!(
            read_line_with_limit_and_ending(&mut input, 8).unwrap(),
            DetailedLine::Bytes(bytes, LineEnding::Lf) if bytes == b"lf"
        ));
        assert!(matches!(
            read_line_with_limit_and_ending(&mut input, 8).unwrap(),
            DetailedLine::Bytes(bytes, LineEnding::Eof) if bytes == b"last"
        ));
    }
}
