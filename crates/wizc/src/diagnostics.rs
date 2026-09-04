use crate::span::Span;
use line_index::LineIndex;
use serde::Serialize;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, salsa::Update)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, salsa::Update)]
#[serde(rename_all = "snake_case")]
pub enum Applicability {
    MachineApplicable,
    MaybeIncorrect,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, salsa::Update)]
pub struct TextEdit {
    pub span: Span,
    pub replacement: String,
}

/// Applies a set of edits to a source file, or `None` if they cannot be.
///
/// `None` for two overlapping edits — which of them wins would be a coin toss —
/// and for any span that is not a character boundary of this text, since a fix
/// for one file cannot be applied to another. Rightmost first, so earlier spans
/// still index the text they were measured against.
///
/// It lives here rather than in a frontend because which text a fix-it produces
/// is the compiler's answer, and every frontend is a thin client of those
/// ([docs/design/compiler-architecture.md]). `wzi fix` was the only caller, and
/// the next one would have written it again.
pub fn apply(source: &str, edits: &[TextEdit]) -> Option<String> {
    let mut edits: Vec<&TextEdit> = edits.iter().collect();
    edits.sort_by_key(|e| (e.span.start, e.span.end));
    for pair in edits.windows(2) {
        if pair[1].span.start < pair[0].span.end {
            return None;
        }
    }
    let mut out = source.to_string();
    for edit in edits.iter().rev() {
        let (start, end) = (edit.span.start as usize, edit.span.end as usize);
        if end > out.len()
            || start > end
            || !out.is_char_boundary(start)
            || !out.is_char_boundary(end)
        {
            return None;
        }
        out.replace_range(start..end, &edit.replacement);
    }
    Some(out)
}

#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, salsa::Update)]
pub struct FixIt {
    pub message: String,
    pub edits: Vec<TextEdit>,
    pub applicability: Applicability,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, salsa::Update)]
pub struct Label {
    pub span: Span,
    pub message: String,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, salsa::Update)]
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

/// One file, prepared to render diagnostics against.
///
/// Building the line index is the length of the file, so building one per
/// diagnostic costs their product — and a file that does not compile is
/// exactly the file with many diagnostics in it. Eight thousand of them on a
/// 64 KB file took three and a half seconds to print and a sixth of a second
/// to work out.
pub struct Source<'a> {
    path: &'a str,
    text: &'a str,
    index: LineIndex,
    /// Whether a character is a byte here.
    ///
    /// Asked once for the file rather than once per diagnostic per line: a
    /// column in characters is a column in bytes when it is, and when it is not
    /// the answer costs a walk of the line. Most files are ASCII, and the ones
    /// with thousands of diagnostics on one very long line are all of them.
    ascii: bool,
}

impl<'a> Source<'a> {
    pub fn new(path: &'a str, text: &'a str) -> Source<'a> {
        Source {
            path,
            text,
            index: LineIndex::new(text),
            ascii: text.is_ascii(),
        }
    }

    fn chars_in(&self, text: &str, bytes: usize) -> usize {
        if self.ascii {
            bytes.min(text.len())
        } else {
            chars_in(text, bytes)
        }
    }

    fn byte_of(&self, text: &str, n: usize) -> usize {
        if self.ascii {
            n.min(text.len())
        } else {
            byte_of(text, n)
        }
    }

    pub fn render(&self, diagnostic: &Diagnostic) -> String {
        let severity = match diagnostic.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
        };
        let path = visible(self.path);
        let (source_line, gutter) = self.excerpt(diagnostic.span);
        let mut out = format!(
            "{severity}[{code}]: {message}\n{gutter}--> {path}:{line_col}\n{source_line}",
            code = diagnostic.code,
            message = visible(&diagnostic.message),
            line_col = self.line_col(diagnostic.span),
        );
        for label in &diagnostic.labels {
            let (note, note_gutter) = self.excerpt(label.span);
            out.push_str(&format!(
                "\n{note_gutter} note: {}\n{note_gutter}--> {path}:{line_col}\n{note}",
                visible(&label.message),
                line_col = self.line_col(label.span),
            ));
        }
        for fixit in &diagnostic.fixits {
            out.push_str(&format!("\n{gutter} = help: {}", visible(&fixit.message)));
        }
        out
    }

    /// The line `line` sits on, found through the index rather than by counting
    /// lines from the top of the file — which was the other half of the same
    /// product.
    fn line_text(&self, line: u32) -> &str {
        match self.index.line(line) {
            Some(range) => {
                let start: usize = range.start().into();
                let end: usize = range.end().into();
                self.text[start..end].trim_end_matches(['\n', '\r'])
            }
            None => "",
        }
    }

    fn line_col(&self, span: Span) -> String {
        let pos = self.index.line_col(clamped(self.text, span.start));
        let line = self.line_text(pos.line);
        format!(
            "{}:{}",
            pos.line + 1,
            self.chars_in(line, pos.col as usize) + 1
        )
    }
}

/// One diagnostic against one file. A run of them wants a [Source].
pub fn render(diagnostic: &Diagnostic, path: &str, source: &str) -> String {
    Source::new(path, source).render(diagnostic)
}

/// How many characters of `text` start before byte `bytes`.
///
/// A column counted in bytes drifts one to the right for every extra byte of
/// every character before it on the line, which puts the caret under the
/// wrong thing in exactly the files where a reader needs it most.
///
/// The ASCII case answers without walking: counting character by character is
/// once per diagnostic and the walk is the length of the line, so a long line
/// with many diagnostics on it costs their product. `is_ascii` is a byte scan
/// and almost every source line is one.
fn chars_in(text: &str, bytes: usize) -> usize {
    let mut bytes = bytes.min(text.len());
    while !text.is_char_boundary(bytes) {
        bytes -= 1;
    }
    let prefix = &text[..bytes];
    if prefix.is_ascii() {
        bytes
    } else {
        prefix.chars().count()
    }
}

/// How much of one line an excerpt will show, in characters.
///
/// Without a bound the excerpt is as long as the line, and a file whose lines
/// are long enough to be the problem is exactly the file with a diagnostic on
/// every one of them: 105 KB of source rendered to a gigabyte of output, most
/// of it the same line reprinted under itself. A window keeps a diagnostic the
/// size of the mistake.
const EXCERPT_WIDTH: usize = 100;

/// The source line a span sits on, with carets under it, and the blank gutter
/// that lines up beside it.
///
/// A line wider than [EXCERPT_WIDTH] is windowed around the span, with `...`
/// marking each end that was cut.
impl Source<'_> {
    fn excerpt(&self, span: Span) -> (String, String) {
        let pos = self.index.line_col(clamped(self.text, span.start));
        let line_text = self.line_text(pos.line);
        let line_no = pos.line + 1;
        let col = self.chars_in(line_text, pos.col as usize);
        let rest = line_text.get(pos.col as usize..).unwrap_or("");
        let width = self.chars_in(rest, span.len() as usize).max(1);
        let gutter = " ".repeat(line_no.to_string().len());

        // Enough of the line to see the span in context, and no more. The span
        // itself is windowed too: a caret run the width of a 100 KB line says
        // nothing a bounded one does not.
        let chars = self.chars_in(line_text, line_text.len());
        let (shown, col, width) = if chars <= EXCERPT_WIDTH {
            (line_text.to_string(), col, width)
        } else {
            let want = width.min(EXCERPT_WIDTH / 2);
            let from = col.saturating_sub((EXCERPT_WIDTH - want) / 2).min(chars);
            let to = (from + EXCERPT_WIDTH).min(chars);
            let body = &line_text[self.byte_of(line_text, from)..self.byte_of(line_text, to)];
            let head = if from > 0 { "..." } else { "" };
            let tail = if to < chars { "..." } else { "" };
            (
                format!("{head}{body}{tail}"),
                col - from + head.len(),
                want.min(to - col.min(to)).max(1),
            )
        };

        // The caret line has to line up under the source line on a terminal,
        // so it is padded in *columns*: a CJK ideograph takes two of them and a
        // combining mark takes none, and counting characters put the caret four
        // columns left of what it pointed at in a line of four ideographs.
        let before: String = shown.chars().take(col).collect();
        let under: String = shown.chars().skip(col).take(width).collect();
        let after: String = shown.chars().skip(col + width).collect();
        let (before, under, after) = (visible(&before), visible(&under), visible(&after));
        (
            format!(
                "{line_no} | {before}{under}{after}\n{gutter} | {caret_pad}{carets}",
                caret_pad = " ".repeat(display_width(&before)),
                carets = "^".repeat(display_width(&under).max(1)),
            ),
            gutter,
        )
    }
}

/// `text` with every control character spelled out as `<U+001B>`.
///
/// A diagnostic quotes the line it is about, and the line is whatever the
/// file holds. A raw escape in it reaches the terminal as an instruction: one
/// short line could erase the diagnostic above it and print `ok` in its
/// place. Tabs stay, because a file indented with them is not an attack.
fn visible(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.chars().any(|c| c.is_control() && c != '\t') {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 8);
    for c in text.chars() {
        if c.is_control() && c != '\t' {
            out.push_str(&format!("<U+{:04X}>", c as u32));
        } else {
            out.push(c);
        }
    }
    std::borrow::Cow::Owned(out)
}

/// How many terminal columns `text` occupies (UAX #11).
///
/// A caret has to land under the thing it points at, and that is a question
/// about columns: a CJK ideograph takes two and a combining mark takes none.
fn display_width(text: &str) -> usize {
    unicode_width::UnicodeWidthStr::width(text)
}

/// Where character `n` of `text` begins, in bytes. The inverse of [chars_in],
/// with the same reason for its fast path.
fn byte_of(text: &str, n: usize) -> usize {
    if text.is_ascii() {
        n.min(text.len())
    } else {
        text.char_indices()
            .nth(n)
            .map_or(text.len(), |(index, _)| index)
    }
}

/// A byte offset that is certainly inside `source`.
///
/// `render` is public and takes a span the caller chose, so a span from another
/// file — or one built by hand — reaches it. Answering about the wrong place is
/// a poor diagnostic; killing the process is not a diagnostic at all.
fn clamped(source: &str, offset: u32) -> line_index::TextSize {
    let mut offset = (offset as usize).min(source.len());
    while !source.is_char_boundary(offset) {
        offset -= 1;
    }
    line_index::TextSize::new(offset as u32)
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

    /// Byte-checked rather than eyeballed: a terminal renders an escape
    /// sequence as nothing, which is exactly why one in the output is a
    /// problem.
    #[test]
    fn a_control_character_in_the_source_is_spelled_out_not_emitted() {
        let line = "let s = \"\u{1b}[2K\u{1b}[Gspoof.wzi: ok\" + wrong";
        let start = line.find("wrong").expect("in the line") as u32;
        let span = Span::new(start, start + "wrong".len() as u32);
        let rendered = render(
            &Diagnostic::error("test", span, "here"),
            "ma\u{1b}in.wzi",
            line,
        );
        assert!(
            !rendered.chars().any(|c| c.is_control() && c != '\n'),
            "{rendered:?}"
        );
        assert!(rendered.contains("<U+001B>[2K"), "{rendered}");
        assert!(rendered.contains("ma<U+001B>in.wzi"), "{rendered}");
        // And the caret still lands under the span, counting the spelled-out
        // form's columns rather than the invisible original's.
        let caret_line = rendered.lines().last().expect("a caret line");
        let source_line = rendered
            .lines()
            .find(|l| l.contains("spoof.wzi"))
            .expect("the source line");
        assert_eq!(
            caret_line.find('^').expect("carets"),
            source_line.find("wrong").expect("the word"),
            "\n{rendered}"
        );
    }

    #[test]
    fn a_control_character_in_a_message_is_spelled_out_too() {
        let rendered = render(
            &Diagnostic::error("test", at_wrong(), "`\u{1b}` is not part of the syntax")
                .with_fixit("drop the \u{7f}", vec![], Applicability::MachineApplicable),
            "main.wzi",
            LINE,
        );
        assert!(rendered.contains("`<U+001B>` is not"), "{rendered}");
        assert!(rendered.contains("drop the <U+007F>"), "{rendered}");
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
    /// A diagnostic is the size of the mistake, not the size of the line.
    ///
    /// Every diagnostic reprints its line and pads a caret across to it, so a
    /// file of long lines with a diagnostic on each rendered to roughly the
    /// square of its own size: 105 KB of source became a gigabyte of output.
    #[test]
    fn a_long_line_is_windowed_around_the_span() {
        let line = format!("let x = {}wrong", " ".repeat(4000));
        let start = line.find("wrong").expect("in the line") as u32;
        let rendered = render(
            &Diagnostic::error("test", Span::new(start, start + 5), "here"),
            "main.wzi",
            &line,
        );
        for shown in rendered.lines() {
            assert!(
                shown.chars().count() < EXCERPT_WIDTH + 40,
                "{shown:?} is {} characters",
                shown.chars().count()
            );
        }
        // Windowed, and still pointing at the thing.
        let source_line = rendered.lines().nth(2).expect("the source line");
        let caret_line = rendered.lines().nth(3).expect("the caret line");
        assert!(
            source_line.contains("wrong"),
            "
{rendered}"
        );
        assert_eq!(
            caret_line.matches('^').count(),
            5,
            "
{rendered}"
        );
        assert_eq!(
            caret_line.find('^'),
            source_line.find("wrong"),
            "
{rendered}"
        );
    }

    /// A caret run as wide as the span is as long as the span, and a span can
    /// cover the whole file.
    #[test]
    fn a_caret_run_is_bounded_too() {
        let line = format!("let x = {}", "a".repeat(50_000));
        let rendered = render(
            &Diagnostic::error("test", Span::new(8, 50_008), "here"),
            "main.wzi",
            &line,
        );
        let caret_line = rendered.lines().nth(3).expect("the caret line");
        assert!(
            caret_line.matches('^').count() <= EXCERPT_WIDTH,
            "{} carets",
            caret_line.matches('^').count()
        );
    }

    /// `render` is public and takes whatever span it is given. Answering about
    /// the wrong place is a poor diagnostic; aborting is not a diagnostic.
    #[test]
    fn a_span_from_somewhere_else_does_not_abort() {
        let source = "let a = 1
let bcd = 2
";
        for span in [
            Span::new(14, 10),
            Span::new(500, 505),
            Span::new(0, 9_999),
            Span::new(u32::MAX, u32::MAX),
            Span::new(5, 5),
        ] {
            let rendered = render(&Diagnostic::error("probe", span, "boom"), "f.wzi", source);
            assert!(rendered.contains("probe"), "{span:?}");
        }
        // The same, mid-character.
        let unicode = "let s = \"héllo\"
";
        for start in 0..unicode.len() as u32 + 4 {
            let _ = render(
                &Diagnostic::error("probe", Span::new(start, start + 2), "boom"),
                "f.wzi",
                unicode,
            );
        }
    }

    /// A caret lands under the thing it points at, on a terminal.
    ///
    /// Padding was counted in characters, so a line of four CJK ideographs —
    /// two columns each — put the caret four columns to the left of what it
    /// pointed at.
    #[test]
    fn a_caret_is_padded_in_columns() {
        let line = "let s = \"漢字漢字\" ; ok";
        let semi = line.find(';').expect("the semicolon") as u32;
        let rendered = render(
            &Diagnostic::error("test", Span::new(semi, semi + 1), "here"),
            "main.wzi",
            line,
        );
        let source_line = rendered.lines().nth(2).expect("the source line");
        let caret_line = rendered.lines().nth(3).expect("the caret line");
        // Columns before the mark, which is not the byte offset of it — the
        // source line is where those two differ, and that is the whole point.
        let columns_before =
            |text: &str, mark: char| display_width(&text[..text.find(mark).expect("the mark")]);
        assert_eq!(
            columns_before(caret_line, '^'),
            columns_before(source_line, ';'),
            "\n{rendered}"
        );
    }

    #[test]
    fn a_reversed_span_has_no_length() {
        assert_eq!(Span::new(5, 2).len(), 0);
        assert_eq!(Span::new(2, 5).len(), 3);
    }
}
