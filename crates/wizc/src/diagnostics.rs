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
        line_col = line_col(&index, source, diagnostic.span),
    );
    for label in &diagnostic.labels {
        let (note, note_gutter) = excerpt(&index, source, label.span);
        out.push_str(&format!(
            "\n{note_gutter} note: {}\n{note_gutter}--> {path}:{line_col}\n{note}",
            label.message,
            line_col = line_col(&index, source, label.span),
        ));
    }
    for fixit in &diagnostic.fixits {
        out.push_str(&format!("\n{gutter} = help: {}", fixit.message));
    }
    out
}

fn line_col(index: &LineIndex, source: &str, span: Span) -> String {
    let pos = index.line_col(line_index::TextSize::new(span.start));
    let line = source.lines().nth(pos.line as usize).unwrap_or("");
    format!("{}:{}", pos.line + 1, chars_in(line, pos.col as usize) + 1)
}

/// How many characters of `text` start before byte `bytes`.
///
/// A column counted in bytes drifts one to the right for every extra byte of
/// every character before it on the line, which puts the caret under the
/// wrong thing in exactly the files where a reader needs it most.
fn chars_in(text: &str, bytes: usize) -> usize {
    text.char_indices().take_while(|(i, _)| *i < bytes).count()
}

/// The source line a span sits on, with carets under it, and the blank gutter
/// that lines up beside it.
fn excerpt(index: &LineIndex, source: &str, span: Span) -> (String, String) {
    let pos = index.line_col(line_index::TextSize::new(span.start));
    let line_text = source.lines().nth(pos.line as usize).unwrap_or("");
    let line_no = pos.line + 1;
    let col = chars_in(line_text, pos.col as usize);
    let rest = line_text.get(pos.col as usize..).unwrap_or("");
    let width = chars_in(rest, span.len() as usize).max(1);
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

#[cfg(test)]
mod tests {
    use super::*;

    /// `é` is two bytes, so a column counted in bytes lands one past the
    /// thing it points at — and further with every character before it.
    const LINE: &str = "let s = \"hé\" + wrong";

    fn at_wrong() -> Span {
        let start = LINE.find("wrong").expect("in the line") as u32;
        Span::new(start, start + "wrong".len() as u32)
    }

    #[test]
    fn a_column_counts_characters() {
        let rendered = render(
            &Diagnostic::error("test", at_wrong(), "here"),
            "main.wzi",
            LINE,
        );
        assert!(rendered.contains("main.wzi:1:16"), "{rendered}");
    }

    #[test]
    fn the_caret_lands_under_the_span() {
        let rendered = render(
            &Diagnostic::error("test", at_wrong(), "here"),
            "main.wzi",
            LINE,
        );
        let caret_line = rendered.lines().last().expect("a caret line");
        let source_line = rendered
            .lines()
            .find(|l| l.contains(LINE))
            .expect("the source line");
        // Characters on both sides: the caret line is ASCII and the source
        // line is not, so their byte offsets are not comparable.
        let carets = chars_in(caret_line, caret_line.find('^').expect("carets"));
        let word = chars_in(source_line, source_line.find("wrong").expect("the word"));
        assert_eq!(carets, word, "\n{rendered}");
        assert_eq!(caret_line.matches('^').count(), "wrong".len());
    }

    #[test]
    fn a_caret_is_as_wide_as_the_characters_it_covers() {
        let start = LINE.find("\"hé\"").expect("in the line") as u32;
        let span = Span::new(start, start + "\"hé\"".len() as u32);
        let rendered = render(&Diagnostic::error("test", span, "here"), "main.wzi", LINE);
        let caret_line = rendered.lines().last().expect("a caret line");
        // Four characters, five bytes.
        assert_eq!(caret_line.matches('^').count(), 4, "\n{rendered}");
    }
}
