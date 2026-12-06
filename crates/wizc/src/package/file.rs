use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::{self, Write as _};

use crate::compiler_control::{CompilerError, CompilerRequest};

const MAX_FILE_BYTES: usize = 1 << 20;
const MAX_STRING_BYTES: usize = 4096;
const MAX_ARRAY_ELEMENTS: usize = 256;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Pos {
    pub line: u32,
    pub col: u32,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Value {
    Str(String),
    Bool(bool),
    Array(Vec<(Pos, Self)>),
    Inline(Vec<Entry>),
}

impl Value {
    pub(super) fn kind(&self) -> &'static str {
        match self {
            Self::Str(_) => "a string",
            Self::Bool(_) => "a boolean",
            Self::Array(_) => "an array",
            Self::Inline(_) => "an inline table",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Entry {
    pub key: String,
    pub pos: Pos,
    pub value_pos: Pos,
    pub value: Value,
}

impl Entry {
    pub fn new(key: &str, value: Value) -> Self {
        Self {
            key: key.to_string(),
            pos: Pos::default(),
            value_pos: Pos::default(),
            value,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Section {
    pub name: String,
    pub array: bool,
    pub pos: Pos,
    pub entries: Vec<Entry>,
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Doc {
    pub root: Vec<Entry>,
    pub sections: Vec<Section>,
}

#[derive(Debug)]
pub struct Syntax {
    pub pos: Pos,
    pub message: String,
}

pub(super) enum Failure {
    Syntax(Syntax),
    Compiler(CompilerError),
}

impl From<CompilerError> for Failure {
    fn from(error: CompilerError) -> Self {
        Self::Compiler(error)
    }
}

impl From<Syntax> for Failure {
    fn from(syntax: Syntax) -> Self {
        Self::Syntax(syntax)
    }
}

/// One line read in place: its text is borrowed unless an escape makes a copy.
#[derive(Debug)]
pub enum Line<'text> {
    Blank,
    Header {
        name: Cow<'text, str>,
        array: bool,
        pos: Pos,
        rest: Result<(), Syntax>,
    },
    Entry(EntryLine<'text>),
}

/// An entry whose key is read and whose value is read as its reader expects it.
#[derive(Debug)]
pub struct EntryLine<'text> {
    pub key: Cow<'text, str>,
    pub pos: Pos,
    cursor: Cursor<'text>,
}

impl<'text> EntryLine<'text> {
    fn value(mut self) -> Result<Entry, Syntax> {
        let value_pos = self.cursor.pos();
        let value = self.cursor.value(0)?;
        self.cursor.end_of_line()?;
        Ok(Entry {
            key: self.key.into_owned(),
            pos: self.pos,
            value_pos,
            value,
        })
    }

    pub fn string(mut self) -> Result<Cow<'text, str>, Syntax> {
        let text = self.cursor.text()?;
        self.cursor.end_of_line()?;
        Ok(text)
    }

    pub fn strings(mut self, mut each: impl FnMut(Pos, Cow<'text, str>)) -> Result<(), Syntax> {
        self.cursor.expect('[')?;
        let mut count = 0;
        loop {
            self.cursor.skip_space();
            if self.cursor.peek() == Some(']') {
                self.cursor.at += 1;
                return self.cursor.end_of_line();
            }
            if count == MAX_ARRAY_ELEMENTS {
                return Err(syntax(
                    self.cursor.pos(),
                    format_args!("an array holds at most {MAX_ARRAY_ELEMENTS} elements"),
                ));
            }
            count += 1;
            let pos = self.cursor.pos();
            each(pos, self.cursor.text()?);
            self.cursor.skip_space();
            match self.cursor.peek() {
                Some(',') => self.cursor.at += 1,
                Some(']') => {}
                _ => {
                    return Err(syntax(
                        self.cursor.pos(),
                        format_args!("expected `,` or `]`"),
                    ));
                }
            }
        }
    }

    pub fn boolean(mut self) -> Result<bool, Syntax> {
        let value = self.cursor.boolean()?;
        self.cursor.end_of_line()?;
        Ok(value)
    }
}

pub fn read_line(raw: &str, line: u32) -> Result<Line<'_>, Syntax> {
    let raw = raw.strip_suffix('\r').unwrap_or(raw);
    let mut cursor = Cursor::new(raw, line);
    cursor.skip_space();
    if cursor.at_end() || cursor.peek() == Some('#') {
        return Ok(Line::Blank);
    }
    if cursor.peek() == Some('[') {
        let pos = cursor.pos();
        let (name, array) = cursor.header()?;
        return Ok(Line::Header {
            name,
            array,
            pos,
            rest: cursor.end_of_line(),
        });
    }
    let pos = cursor.pos();
    let key = cursor.key()?;
    cursor.skip_space();
    cursor.expect('=')?;
    cursor.skip_space();
    Ok(Line::Entry(EntryLine { key, pos, cursor }))
}

pub(super) fn parse(request: &CompilerRequest, text: &str) -> Result<Doc, Failure> {
    request.poll()?;
    if text.len() > MAX_FILE_BYTES {
        return Err(syntax(
            Pos { line: 1, col: 1 },
            format_args!("a package file is at most {MAX_FILE_BYTES} bytes"),
        )
        .into());
    }
    request.work(text.len() as u64 / 64 + 1)?;
    let mut doc = Doc::default();
    let mut tables: HashMap<String, bool> = HashMap::new();
    for (index, raw) in text.split('\n').enumerate() {
        request.work(1)?;
        if index % 256 == 255 {
            request.poll()?;
        }
        let number = u32::try_from(index + 1).unwrap_or(u32::MAX);
        match read_line(raw, number)? {
            Line::Blank => {}
            Line::Header {
                name,
                array,
                pos,
                rest,
            } => {
                request.work(name.len() as u64 / 16)?;
                if tables.get(&*name).is_some_and(|earlier| !array || !earlier) {
                    return Err(syntax(pos, format_args!("`{name}` is already a table")).into());
                }
                let name = name.into_owned();
                tables.insert(name.clone(), array);
                request.nodes(1)?;
                doc.sections.push(Section {
                    name,
                    array,
                    pos,
                    entries: Vec::new(),
                });
                rest?;
            }
            Line::Entry(entry) => {
                let entry = entry.value()?;
                request.nodes(1)?;
                let entries = match doc.sections.last_mut() {
                    Some(section) => &mut section.entries,
                    None => &mut doc.root,
                };
                entries.push(entry);
            }
        }
    }
    Ok(doc)
}

fn syntax(pos: Pos, message: fmt::Arguments<'_>) -> Syntax {
    Syntax {
        pos,
        message: message.to_string(),
    }
}

#[derive(Debug)]
struct Cursor<'text> {
    text: &'text str,
    at: usize,
    line: u32,
}

impl<'text> Cursor<'text> {
    fn new(text: &'text str, line: u32) -> Self {
        Self { text, at: 0, line }
    }

    fn pos(&self) -> Pos {
        let col = self.text[..self.at].chars().count() + 1;
        Pos {
            line: self.line,
            col: u32::try_from(col).unwrap_or(u32::MAX),
        }
    }

    fn peek(&self) -> Option<char> {
        self.text[self.at..].chars().next()
    }

    fn at_end(&self) -> bool {
        self.at >= self.text.len()
    }

    fn bump(&mut self) -> Option<char> {
        let next = self.peek()?;
        self.at += next.len_utf8();
        Some(next)
    }

    fn skip_space(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t')) {
            self.at += 1;
        }
    }

    fn expect(&mut self, wanted: char) -> Result<(), Syntax> {
        if self.peek() == Some(wanted) {
            self.at += 1;
            Ok(())
        } else {
            Err(syntax(self.pos(), format_args!("expected `{wanted}`")))
        }
    }

    fn end_of_line(&mut self) -> Result<(), Syntax> {
        self.skip_space();
        if self.at_end() || self.peek() == Some('#') {
            Ok(())
        } else {
            Err(syntax(
                self.pos(),
                format_args!("unexpected text after the value"),
            ))
        }
    }

    fn header(&mut self) -> Result<(Cow<'text, str>, bool), Syntax> {
        self.expect('[')?;
        let array = self.peek() == Some('[');
        if array {
            self.at += 1;
        }
        self.skip_space();
        let mut name = self.key()?;
        while self.peek() == Some('.') {
            self.at += 1;
            let part = self.key()?;
            let joined = name.to_mut();
            joined.push('.');
            joined.push_str(&part);
        }
        self.skip_space();
        self.expect(']')?;
        if array {
            self.expect(']')?;
        }
        Ok((name, array))
    }

    fn key(&mut self) -> Result<Cow<'text, str>, Syntax> {
        if self.peek() == Some('"') {
            return self.string();
        }
        let start = self.at;
        while matches!(self.peek(), Some(c) if c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            self.at += 1;
        }
        if start == self.at {
            return Err(syntax(self.pos(), format_args!("expected a key")));
        }
        Ok(Cow::Borrowed(&self.text[start..self.at]))
    }

    fn value(&mut self, depth: u8) -> Result<Value, Syntax> {
        match self.peek() {
            Some('"' | '\'') => Ok(Value::Str(self.text()?.into_owned())),
            Some('[') if depth < 2 => self.array(),
            Some('{') if depth == 0 => self.inline(),
            Some('t' | 'f') => self.boolean().map(Value::Bool),
            Some('[' | '{') => Err(syntax(
                self.pos(),
                format_args!("values nest no deeper than an array inside an inline table"),
            )),
            _ => Err(syntax(self.pos(), format_args!("expected a value"))),
        }
    }

    fn text(&mut self) -> Result<Cow<'text, str>, Syntax> {
        match self.peek() {
            Some('"') => self.string(),
            Some('\'') => self.literal(),
            _ => Err(syntax(self.pos(), format_args!("expected a string"))),
        }
    }

    fn boolean(&mut self) -> Result<bool, Syntax> {
        let pos = self.pos();
        for (word, value) in [("true", true), ("false", false)] {
            if self.text[self.at..].starts_with(word) {
                self.at += word.len();
                return Ok(value);
            }
        }
        Err(syntax(pos, format_args!("expected a value")))
    }

    fn literal(&mut self) -> Result<Cow<'text, str>, Syntax> {
        let pos = self.pos();
        self.expect('\'')?;
        let start = self.at;
        loop {
            match self.bump() {
                Some('\'') => break,
                Some(c) if c.is_control() && c != '\t' => {
                    return Err(syntax(pos, format_args!("control character in a string")));
                }
                Some(_) => {}
                None => return Err(syntax(pos, format_args!("unterminated string"))),
            }
        }
        bounded(pos, Cow::Borrowed(&self.text[start..self.at - 1]))
    }

    fn string(&mut self) -> Result<Cow<'text, str>, Syntax> {
        let pos = self.pos();
        self.expect('"')?;
        let start = self.at;
        loop {
            if self.at - start > MAX_STRING_BYTES {
                return bounded(pos, Cow::Borrowed(&self.text[start..self.at]));
            }
            match self.peek() {
                Some('"') => {
                    let text = &self.text[start..self.at];
                    self.at += 1;
                    return bounded(pos, Cow::Borrowed(text));
                }
                Some('\\') => break,
                Some(c) if c.is_control() && c != '\t' => {
                    return Err(syntax(pos, format_args!("control character in a string")));
                }
                Some(c) => self.at += c.len_utf8(),
                None => return Err(syntax(pos, format_args!("unterminated string"))),
            }
        }
        let mut out = self.text[start..self.at].to_string();
        loop {
            match self.bump() {
                Some('"') => return bounded(pos, Cow::Owned(out)),
                Some('\\') => {
                    let escape_pos = self.pos();
                    match self.bump() {
                        Some('"') => out.push('"'),
                        Some('\\') => out.push('\\'),
                        Some('n') => out.push('\n'),
                        Some('t') => out.push('\t'),
                        Some('r') => out.push('\r'),
                        Some('u') => {
                            let digits = self.text.get(self.at..self.at + 4).ok_or_else(|| {
                                syntax(escape_pos, format_args!("expected four hex digits"))
                            })?;
                            let code = u32::from_str_radix(digits, 16)
                                .ok()
                                .filter(|_| digits.bytes().all(|byte| byte.is_ascii_hexdigit()))
                                .and_then(char::from_u32)
                                .ok_or_else(|| {
                                    syntax(escape_pos, format_args!("not a character escape"))
                                })?;
                            self.at += 4;
                            out.push(code);
                        }
                        _ => {
                            return Err(syntax(escape_pos, format_args!("unknown string escape")));
                        }
                    }
                }
                Some(c) if c.is_control() && c != '\t' => {
                    return Err(syntax(pos, format_args!("control character in a string")));
                }
                Some(c) => out.push(c),
                None => return Err(syntax(pos, format_args!("unterminated string"))),
            }
            if out.len() > MAX_STRING_BYTES {
                return bounded(pos, Cow::Owned(out));
            }
        }
    }

    fn array(&mut self) -> Result<Value, Syntax> {
        self.expect('[')?;
        let mut items = Vec::new();
        loop {
            self.skip_space();
            if self.peek() == Some(']') {
                self.at += 1;
                return Ok(Value::Array(items));
            }
            if items.len() == MAX_ARRAY_ELEMENTS {
                return Err(syntax(
                    self.pos(),
                    format_args!("an array holds at most {MAX_ARRAY_ELEMENTS} elements"),
                ));
            }
            let pos = self.pos();
            let value = self.value(2)?;
            items.push((pos, value));
            self.skip_space();
            match self.peek() {
                Some(',') => self.at += 1,
                Some(']') => {}
                _ => return Err(syntax(self.pos(), format_args!("expected `,` or `]`"))),
            }
        }
    }

    fn inline(&mut self) -> Result<Value, Syntax> {
        self.expect('{')?;
        let mut entries = Vec::new();
        loop {
            self.skip_space();
            if self.peek() == Some('}') {
                self.at += 1;
                return Ok(Value::Inline(entries));
            }
            if entries.len() == MAX_ARRAY_ELEMENTS {
                return Err(syntax(
                    self.pos(),
                    format_args!("an inline table holds at most {MAX_ARRAY_ELEMENTS} keys"),
                ));
            }
            let pos = self.pos();
            let key = self.key()?.into_owned();
            self.skip_space();
            self.expect('=')?;
            self.skip_space();
            let value_pos = self.pos();
            let value = self.value(1)?;
            entries.push(Entry {
                key,
                pos,
                value_pos,
                value,
            });
            self.skip_space();
            match self.peek() {
                Some(',') => self.at += 1,
                Some('}') => {}
                _ => return Err(syntax(self.pos(), format_args!("expected `,` or `}}`"))),
            }
        }
    }
}

fn bounded(pos: Pos, text: Cow<'_, str>) -> Result<Cow<'_, str>, Syntax> {
    if text.len() > MAX_STRING_BYTES {
        Err(syntax(
            pos,
            format_args!("a string is at most {MAX_STRING_BYTES} bytes"),
        ))
    } else {
        Ok(text)
    }
}

pub fn emit(doc: &Doc) -> String {
    let mut out = String::new();
    for entry in &doc.root {
        entry_line(&mut out, entry);
    }
    for section in &doc.sections {
        if !out.is_empty() {
            out.push('\n');
        }
        let (open, close) = if section.array {
            ("[[", "]]")
        } else {
            ("[", "]")
        };
        let _ = writeln!(out, "{open}{}{close}", key_text(&section.name));
        for entry in &section.entries {
            entry_line(&mut out, entry);
        }
    }
    out
}

fn entry_line(out: &mut String, entry: &Entry) {
    out.push_str(&key_text(&entry.key));
    out.push_str(" = ");
    value_text(out, &entry.value);
    out.push('\n');
}

fn key_text(key: &str) -> String {
    let bare = !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if bare {
        key.to_string()
    } else {
        let mut quoted = String::new();
        string_text(&mut quoted, key);
        quoted
    }
}

fn value_text(out: &mut String, value: &Value) {
    match value {
        Value::Str(text) => string_text(out, text),
        Value::Bool(flag) => {
            let _ = write!(out, "{flag}");
        }
        Value::Array(items) => {
            out.push('[');
            for (index, (_, item)) in items.iter().enumerate() {
                if index != 0 {
                    out.push_str(", ");
                }
                value_text(out, item);
            }
            out.push(']');
        }
        Value::Inline(entries) => {
            out.push('{');
            for (index, entry) in entries.iter().enumerate() {
                out.push_str(if index == 0 { " " } else { ", " });
                out.push_str(&key_text(&entry.key));
                out.push_str(" = ");
                value_text(out, &entry.value);
            }
            out.push_str(if entries.is_empty() { "}" } else { " }" });
        }
    }
}

fn string_text(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
