use crate::span::Span;
use line_index::LineIndex;
use serde::Serialize;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, salsa::Update)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, salsa::Update)]
#[serde(rename_all = "snake_case")]
pub enum Applicability {
    MachineApplicable,
    MaybeIncorrect,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, salsa::Update)]
pub struct TextEdit {
    pub span: Span,
    pub replacement: String,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, salsa::Update)]
pub struct FixIt {
    pub message: String,
    pub edits: Vec<TextEdit>,
    pub applicability: Applicability,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, salsa::Update)]
pub struct Label {
    pub span: Span,
    pub message: String,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, salsa::Update)]
pub struct Diagnostic {
    pub code: &'static str,
    pub severity: Severity,
    pub span: Span,
    pub message: String,
    pub labels: Vec<Label>,
    pub fixits: Vec<FixIt>,
}

impl Diagnostic {
    pub fn error(code: &'static str, span: Span, message: impl Into<String>) -> Self {
        Self {
            code,
            severity: Severity::Error,
            span,
            message: message.into(),
            labels: Vec::new(),
            fixits: Vec::new(),
        }
    }

    pub fn with_fixit(
        mut self,
        message: impl Into<String>,
        edits: Vec<TextEdit>,
        applicability: Applicability,
    ) -> Self {
        self.fixits.push(FixIt {
            message: message.into(),
            edits,
            applicability,
        });
        self
    }
}

pub fn render(diagnostic: &Diagnostic, path: &str, source: &str) -> String {
    let index = LineIndex::new(source);
    let severity = match diagnostic.severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
    };
    let (source_line, gutter) = excerpt(&index, source, diagnostic.span);
    let mut out = format!(
        "{severity}[{code}]: {message}\n{gutter}--> {path}:{line_col}\n{source_line}",
        code = diagnostic.code,
        message = diagnostic.message,
        line_col = line_col(&index, diagnostic.span),
    );
    for label in &diagnostic.labels {
        let (note, note_gutter) = excerpt(&index, source, label.span);
        out.push_str(&format!(
            "\n{note_gutter} note: {}\n{note_gutter}--> {path}:{line_col}\n{note}",
            label.message,
            line_col = line_col(&index, label.span),
        ));
    }
    for fixit in &diagnostic.fixits {
        out.push_str(&format!("\n{gutter} = help: {}", fixit.message));
    }
    out
}

fn line_col(index: &LineIndex, span: Span) -> String {
    let pos = index.line_col(line_index::TextSize::new(span.start));
    format!("{}:{}", pos.line + 1, pos.col + 1)
}

/// The source line a span sits on, with carets under it, and the blank gutter
/// that lines up beside it.
fn excerpt(index: &LineIndex, source: &str, span: Span) -> (String, String) {
    let pos = index.line_col(line_index::TextSize::new(span.start));
    let line_text = source.lines().nth(pos.line as usize).unwrap_or("");
    let line_no = pos.line + 1;
    let col = pos.col as usize;
    let width = (span.len() as usize).clamp(1, line_text.len().saturating_sub(col).max(1));
    let gutter = " ".repeat(line_no.to_string().len());
    (
        format!(
            "{line_no} | {line_text}\n{gutter} | {caret_pad}{carets}",
            caret_pad = " ".repeat(col),
            carets = "^".repeat(width),
        ),
        gutter,
    )
}
