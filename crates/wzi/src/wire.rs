use std::fmt::Display;
use std::io::{self, BufRead, Write};

use serde_json::Value;

pub(super) const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;

pub(super) const PARSE_ERROR: i32 = -32700;
pub(super) const INVALID_REQUEST: i32 = -32600;
pub(super) const METHOD_NOT_FOUND: i32 = -32601;
pub(super) const INVALID_PARAMS: i32 = -32602;
pub(super) const NOT_INITIALIZED: i32 = -32002;
pub(super) const BACKLOG_EXCEEDED: i32 = -32000;
pub(super) const UNSUPPORTED_PROTOCOL_VERSION: i32 = -32022;
pub(super) const REQUEST_CANCELLED: i32 = -32800;
pub(super) const REQUEST_FAILED: i32 = -32803;

pub(super) enum Line {
    Bytes(Vec<u8>),
    Eof,
    TooLong,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum LineEnding {
    Lf,
    CrLf,
    Eof,
}

impl LineEnding {
    pub(super) const fn byte_len(self) -> usize {
        match self {
            Self::Lf => 1,
            Self::CrLf => 2,
            Self::Eof => 0,
        }
    }
}

pub(super) enum DetailedLine {
    Bytes(Vec<u8>, LineEnding),
    Eof,
    TooLong,
}

pub(super) fn write_line<T: Display + ?Sized>(
    output: &mut dyn Write,
    payload: &T,
) -> io::Result<()> {
    writeln!(output, "{payload}")?;
    output.flush()
}

pub(super) fn read_line_with_limit(input: &mut dyn BufRead, limit: usize) -> io::Result<Line> {
    Ok(match read_line_with_limit_and_ending(input, limit)? {
        DetailedLine::Bytes(bytes, _) => Line::Bytes(bytes),
        DetailedLine::Eof => Line::Eof,
        DetailedLine::TooLong => Line::TooLong,
    })
}

pub(super) fn read_line_with_limit_and_ending(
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

pub(super) enum Unparsable {
    NotUtf8,
    Malformed(String),
}

impl Display for Unparsable {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotUtf8 => formatter.write_str("the message is not UTF-8"),
            Self::Malformed(why) => formatter.write_str(why),
        }
    }
}

const MAX_DEPTH: usize = 512;

/// Reads a message as std.json reads a document, with its grammar, limits and messages.
pub(super) fn parse(bytes: &[u8]) -> Result<Value, Unparsable> {
    let text = std::str::from_utf8(bytes).map_err(|_| Unparsable::NotUtf8)?;
    let mut reader = Reader { text, at: 0 };
    reader.skip_space();
    let document = reader.value(0)?;
    reader.skip_space();
    if reader.at < text.len() {
        return Err(reader.fail(&format!(
            "unexpected `{}` after the document",
            reader.current()
        )));
    }
    Ok(document)
}

struct Reader<'text> {
    text: &'text str,
    at: usize,
}

impl Reader<'_> {
    fn fail(&self, problem: &str) -> Unparsable {
        let mut line = 1;
        let mut column = 1;
        for &byte in &self.text.as_bytes()[..self.at] {
            if byte == b'\n' {
                line += 1;
                column = 1;
            } else if !(0x80..0xc0).contains(&byte) {
                column += 1;
            }
        }
        Unparsable::Malformed(format!("line {line}, column {column}: {problem}"))
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn sees(&self, byte: u8) -> bool {
        self.peek() == Some(byte)
    }

    fn current(&self) -> char {
        self.text
            .get(self.at..)
            .and_then(|rest| rest.chars().next())
            .unwrap_or_default()
    }

    fn skip_space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\n' | b'\r' | b'\t')) {
            self.at += 1;
        }
    }

    fn value(&mut self, depth: usize) -> Result<Value, Unparsable> {
        if depth > MAX_DEPTH {
            return Err(self.fail(&format!(
                "the document nests deeper than {MAX_DEPTH} levels"
            )));
        }
        match self.peek() {
            Some(b'{') => self.object(depth + 1),
            Some(b'[') => self.array(depth + 1),
            Some(b'"') => Ok(Value::String(self.string()?)),
            Some(b't') => self.word("true", Value::Bool(true)),
            Some(b'f') => self.word("false", Value::Bool(false)),
            Some(b'n') => self.word("null", Value::Null),
            Some(byte) if byte == b'-' || byte.is_ascii_digit() => self.number(),
            Some(_) => Err(self.fail(&format!(
                "unexpected `{}` where a value belongs",
                self.current()
            ))),
            None => Err(self.fail("the document ends where a value belongs")),
        }
    }

    fn word(&mut self, word: &str, document: Value) -> Result<Value, Unparsable> {
        for &byte in word.as_bytes() {
            if !self.sees(byte) {
                return Err(self.fail(&format!("expected `{word}`")));
            }
            self.at += 1;
        }
        Ok(document)
    }

    fn object(&mut self, depth: usize) -> Result<Value, Unparsable> {
        self.at += 1;
        let mut members = serde_json::Map::new();
        self.skip_space();
        if self.sees(b'}') {
            self.at += 1;
            return Ok(Value::Object(members));
        }
        loop {
            self.skip_space();
            if !self.sees(b'"') {
                return Err(self.fail("expected a string key"));
            }
            let start = self.at;
            let name = self.string()?;
            if members.contains_key(&name) {
                self.at = start;
                return Err(self.fail(&format!("the key `{name}` appears twice in one object")));
            }
            self.skip_space();
            if !self.sees(b':') {
                return Err(self.fail("expected `:` after a key"));
            }
            self.at += 1;
            self.skip_space();
            let item = self.value(depth)?;
            members.insert(name, item);
            self.skip_space();
            if !self.sees(b',') {
                break;
            }
            self.at += 1;
        }
        match self.peek() {
            Some(b'}') => {
                self.at += 1;
                Ok(Value::Object(members))
            }
            Some(_) => Err(self.fail("expected `,` or `}` in an object")),
            None => Err(self.fail("the document ends inside an object")),
        }
    }

    fn array(&mut self, depth: usize) -> Result<Value, Unparsable> {
        self.at += 1;
        let mut items = Vec::new();
        self.skip_space();
        if self.sees(b']') {
            self.at += 1;
            return Ok(Value::Array(items));
        }
        loop {
            self.skip_space();
            items.push(self.value(depth)?);
            self.skip_space();
            if !self.sees(b',') {
                break;
            }
            self.at += 1;
        }
        match self.peek() {
            Some(b']') => {
                self.at += 1;
                Ok(Value::Array(items))
            }
            Some(_) => Err(self.fail("expected `,` or `]` in an array")),
            None => Err(self.fail("the document ends inside an array")),
        }
    }

    fn string(&mut self) -> Result<String, Unparsable> {
        self.at += 1;
        let mut text = String::new();
        let mut run = self.at;
        loop {
            match self.peek() {
                None => return Err(self.fail("the document ends inside a string")),
                Some(b'"') => {
                    text.push_str(&self.text[run..self.at]);
                    self.at += 1;
                    return Ok(text);
                }
                Some(b'\\') => {
                    text.push_str(&self.text[run..self.at]);
                    self.at += 1;
                    if let Some(escaped) = self.escape()? {
                        text.push(escaped);
                    }
                    run = self.at;
                }
                Some(byte) if byte < 0x20 => {
                    return Err(self.fail("a control character must be escaped inside a string"));
                }
                Some(_) => self.at += 1,
            }
        }
    }

    fn escape(&mut self) -> Result<Option<char>, Unparsable> {
        let simple = match self.peek() {
            Some(b'"') => '"',
            Some(b'\\') => '\\',
            Some(b'/') => '/',
            Some(b'b') => '\u{8}',
            Some(b'f') => '\u{c}',
            Some(b'n') => '\n',
            Some(b'r') => '\r',
            Some(b't') => '\t',
            Some(b'u') => {
                self.at += 1;
                return self.unicode();
            }
            Some(_) => {
                return Err(self.fail(&format!("`\\{}` is not an escape", self.current())));
            }
            None => return Err(self.fail("the document ends inside a string")),
        };
        self.at += 1;
        Ok(Some(simple))
    }

    fn unicode(&mut self) -> Result<Option<char>, Unparsable> {
        const PAIR: &str = "a surrogate escape must be a high one followed by a low one";
        let high = self.hex4()?;
        if !(0xD800..=0xDFFF).contains(&high) {
            return Ok(char::from_u32(high));
        }
        if high > 0xDBFF || !self.sees(b'\\') {
            return Err(self.fail(PAIR));
        }
        self.at += 1;
        if !self.sees(b'u') {
            return Err(self.fail(PAIR));
        }
        self.at += 1;
        let low = self.hex4()?;
        if !(0xDC00..=0xDFFF).contains(&low) {
            return Err(self.fail(PAIR));
        }
        Ok(char::from_u32(
            0x10000 + ((high - 0xD800) << 10) + (low - 0xDC00),
        ))
    }

    fn hex4(&mut self) -> Result<u32, Unparsable> {
        let mut value = 0;
        for _ in 0..4 {
            let digit = self
                .peek()
                .and_then(|byte| char::from(byte).to_digit(16))
                .ok_or_else(|| self.fail("expected four hexadecimal digits after `\\u`"))?;
            value = value * 16 + digit;
            self.at += 1;
        }
        Ok(value)
    }

    fn number(&mut self) -> Result<Value, Unparsable> {
        let start = self.at;
        if self.sees(b'-') {
            self.at += 1;
        }
        if self.sees(b'0') {
            self.at += 1;
        } else if !self.digits() {
            return Err(self.fail("expected a digit"));
        }
        if self.sees(b'.') {
            self.at += 1;
            if !self.digits() {
                return Err(self.fail("expected a digit after `.`"));
            }
        }
        if self.sees(b'e') || self.sees(b'E') {
            self.at += 1;
            if self.sees(b'+') || self.sees(b'-') {
                self.at += 1;
            }
            if !self.digits() {
                return Err(self.fail("expected a digit in the exponent"));
            }
        }
        let token = &self.text[start..self.at];
        match token.parse::<serde_json::Number>() {
            Ok(number) => Ok(Value::Number(number)),
            Err(_) => {
                self.at = start;
                Err(self.fail(&format!("the number `{token}` is out of range")))
            }
        }
    }

    fn digits(&mut self) -> bool {
        let start = self.at;
        while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
            self.at += 1;
        }
        self.at > start
    }
}
