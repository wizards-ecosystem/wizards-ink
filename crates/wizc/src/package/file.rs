use std::collections::HashMap;
use std::fmt::Write as _;

pub use wizir::toml::{Entry, EntryLine, Line, Pos, Syntax, Value, read_line};

use crate::compiler_control::{CompilerError, CompilerRequest};

const MAX_FILE_BYTES: usize = 1 << 20;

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

pub(super) fn parse(request: &CompilerRequest, text: &str) -> Result<Doc, Failure> {
    request.poll()?;
    if text.len() > MAX_FILE_BYTES {
        return Err(Syntax {
            pos: Pos { line: 1, col: 1 },
            message: format!("a package file is at most {MAX_FILE_BYTES} bytes"),
        }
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
                    let message = format!("`{name}` is already a table");
                    return Err(Syntax { pos, message }.into());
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
