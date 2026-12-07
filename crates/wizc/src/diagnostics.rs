use std::fmt;
use std::ops::Range;

use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    Prepaid, PrepaidTextBuffer, RetirementPermit, admit_aggregate_owner, next_len,
    push_admitting_shell, retire_aggregate_owner, retire_collection, retire_owned_text,
    retire_text,
};
use crate::compiler_control::{CompilerAnswer, CompilerError, CompilerProfile, CompilerRequest};
use crate::db::phase::scan;
use crate::span::{At, Span};

const EXCERPT_WIDTH: usize = 100;

/// A failure the toolchain itself raises as an `io::Error`; a diagnostic shows its words as written.
#[derive(Debug)]
pub struct Raised(String);

impl fmt::Display for Raised {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for Raised {}

pub fn raised(kind: std::io::ErrorKind, words: impl Into<String>) -> std::io::Error {
    std::io::Error::new(kind, Raised(words.into()))
}

/// A file's bytes as its text: bytes that are not UTF-8 are `not UTF-8` on every host.
pub fn utf8(bytes: Vec<u8>) -> std::io::Result<String> {
    String::from_utf8(bytes).map_err(|_| raised(std::io::ErrorKind::InvalidData, "not UTF-8"))
}

/// A host failure as a diagnostic names it: by its kind, never by the host's own message, which differs by system and language.
pub fn io_reason(error: &std::io::Error) -> IoReason<'_> {
    IoReason {
        error,
        every_kind: true,
    }
}

/// A failure the Wizzy compiler's loader also answers, named only by the kinds `std.fs`'s `Error` tells apart, so both compilers word it alike.
pub fn fs_reason(error: &std::io::Error) -> IoReason<'_> {
    IoReason {
        error,
        every_kind: false,
    }
}

#[derive(Debug)]
pub struct IoReason<'error> {
    error: &'error std::io::Error,
    every_kind: bool,
}

impl fmt::Display for IoReason<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        use std::io::ErrorKind;
        if let Some(raised) = self
            .error
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<Raised>())
        {
            return formatter.write_str(&raised.0);
        }
        let kind = self.error.kind();
        formatter.write_str(match kind {
            ErrorKind::NotFound => "not found",
            ErrorKind::PermissionDenied => "permission denied",
            ErrorKind::Unsupported => "unsupported operation",
            _ if !self.every_kind => "I/O error",
            ErrorKind::StorageFull => "storage full",
            ErrorKind::ReadOnlyFilesystem => "read-only file system",
            ErrorKind::IsADirectory => "is a directory",
            ErrorKind::NotADirectory => "not a directory",
            ErrorKind::DirectoryNotEmpty => "directory not empty",
            ErrorKind::AlreadyExists => "already exists",
            ErrorKind::TimedOut => "timed out",
            _ => "I/O error",
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Applicability {
    MachineApplicable,
    MaybeIncorrect,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug, serde::Serialize)]
pub struct TextEdit {
    #[serde(with = "crate::span::SpanFields")]
    pub span: Span,
    pub replacement: String,
}

#[derive(Default)]
pub(super) struct EditSelection<'values> {
    values: Vec<&'values TextEdit>,
    capacity: u64,
    owner: Option<Prepaid<()>>,
}

impl<'values> EditSelection<'values> {
    pub(crate) fn push(
        &mut self,
        request: &CompilerRequest,
        edit: &'values TextEdit,
    ) -> Result<(), CompilerError> {
        if self.owner.is_none() {
            self.owner = Some(RetirementPermit::new(request.control(), 1)?.create(|| ()));
        }
        request.work(1)?;
        let required = next_len(request.control(), self.values.len())?;
        request.reserve_vec(&mut self.values, &mut self.capacity, required)?;
        let edit = RetirementPermit::new(request.control(), 1)?
            .create(|| edit)
            .into_inner();
        self.values.push(edit);
        request.poll()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    fn retire(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let retirement = retire_collection(
            request.control(),
            self.values.iter(),
            self.owner.is_some(),
            |_, _| Ok(()),
        );
        drop(self);
        retirement
    }
}

#[derive(Clone, PartialEq, Eq, Hash, Debug, serde::Serialize)]
pub struct FixIt {
    pub message: String,
    pub edits: Vec<TextEdit>,
    pub applicability: Applicability,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug, serde::Serialize)]
pub struct Label {
    #[serde(with = "crate::span::SpanFields")]
    pub span: Span,
    pub message: String,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug, serde::Serialize)]
pub struct Diagnostic {
    pub code: &'static str,
    pub severity: Severity,
    #[serde(with = "crate::span::SpanFields")]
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

    #[must_use]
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

#[derive(Clone, Copy)]
pub(super) enum PositionColumns {
    Scalar,
    Utf16,
}

#[derive(Debug)]
struct WideCharacter {
    start: u32,
    end: u32,
    excess_utf16: u32,
    excess_scalar: u32,
}

impl WideCharacter {
    fn excess(&self, columns: PositionColumns) -> u32 {
        match columns {
            PositionColumns::Scalar => self.excess_scalar,
            PositionColumns::Utf16 => self.excess_utf16,
        }
    }

    fn width(&self, columns: PositionColumns) -> u32 {
        match columns {
            PositionColumns::Utf16 if self.end - self.start == 4 => 2,
            PositionColumns::Scalar | PositionColumns::Utf16 => 1,
        }
    }
}

#[derive(Debug)]
pub(super) struct SourceIndex {
    length: u32,
    newlines: Vec<u32>,
    wide: Vec<WideCharacter>,
}

impl SourceIndex {
    pub(super) fn new(budget: &dyn Budget, source: &str) -> Result<Self, CompilerError> {
        let length = u32::try_from(source.len()).map_err(|_| budget.overflow_error())?;
        admit_aggregate_owner(budget)?;
        let mut index = Self {
            length,
            newlines: Vec::new(),
            wide: Vec::new(),
        };
        let mut newline_capacity = 0;
        let mut wide_capacity = 0;
        let mut excess_utf16 = 0u32;
        let mut excess_scalar = 0u32;
        let mut offset = 0;
        while let Some(character) = scan::character(budget, source, offset)? {
            let start = u32::try_from(offset).map_err(|_| budget.overflow_error())?;
            offset = offset
                .checked_add(character.len_utf8())
                .ok_or_else(|| budget.overflow_error())?;
            let end = u32::try_from(offset).map_err(|_| budget.overflow_error())?;
            if character == '\n'
                || (character == '\r' && source.as_bytes().get(offset) != Some(&b'\n'))
            {
                push_admitting_shell(budget, &mut index.newlines, &mut newline_capacity, end)?;
            } else if !character.is_ascii() {
                excess_utf16 = excess_utf16
                    .checked_add(character.len_utf8() as u32 - character.len_utf16() as u32)
                    .ok_or_else(|| budget.overflow_error())?;
                excess_scalar = excess_scalar
                    .checked_add(character.len_utf8() as u32 - 1)
                    .ok_or_else(|| budget.overflow_error())?;
                budget.nodes(1)?;
                push_admitting_shell(
                    budget,
                    &mut index.wide,
                    &mut wide_capacity,
                    WideCharacter {
                        start,
                        end,
                        excess_utf16,
                        excess_scalar,
                    },
                )?;
            }
        }
        budget.poll()?;
        Ok(index)
    }

    pub(super) fn at(
        &self,
        budget: &dyn Budget,
        offset: u32,
        columns: PositionColumns,
    ) -> Result<Option<At>, CompilerError> {
        budget.work(1)?;
        if offset > self.length {
            return Ok(None);
        }
        let line = partition_index(budget, &self.newlines, |start| *start <= offset)?;
        let start = line.checked_sub(1).map_or(0, |index| self.newlines[index]);
        let before = partition_index(budget, &self.wide, |character| character.end <= offset)?;
        if let Some(character) = self.wide.get(before) {
            budget.work(1)?;
            if character.start < offset {
                return Ok(None);
            }
        }
        let line_before = partition_index(budget, &self.wide[..before], |character| {
            character.end <= start
        })?;
        let excess = |count: usize| {
            count
                .checked_sub(1)
                .map_or(0, |index| self.wide[index].excess(columns))
        };
        let column = offset - start - (excess(before) - excess(line_before));
        let line = u32::try_from(line).map_err(|_| budget.overflow_error())?;
        budget.work(1)?;
        budget.nodes(1)?;
        budget.poll()?;
        Ok(Some(At { line, column }))
    }

    pub(super) fn offset(
        &self,
        budget: &dyn Budget,
        line: u32,
        column: u32,
        columns: PositionColumns,
    ) -> Result<Option<u32>, CompilerError> {
        budget.work(1)?;
        let line = usize::try_from(line).map_err(|_| budget.overflow_error())?;
        let Some(start) = line
            .checked_sub(1)
            .map_or(Some(0), |index| self.newlines.get(index).copied())
        else {
            return Ok(None);
        };
        let first = partition_index(budget, &self.wide, |character| character.end <= start)?;
        let mut narrow = column;
        for character in &self.wide[first..] {
            budget.work(1)?;
            let actual_line =
                partition_index(budget, &self.newlines, |next| *next <= character.start)?;
            if actual_line != line {
                break;
            }
            let relative = character.start - start;
            if narrow <= relative {
                break;
            }
            let extra = (character.end - character.start)
                .checked_sub(character.width(columns))
                .ok_or_else(|| budget.overflow_error())?;
            narrow = narrow
                .checked_add(extra)
                .ok_or_else(|| budget.overflow_error())?;
        }
        let offset = start
            .checked_add(narrow)
            .ok_or_else(|| budget.overflow_error())?;
        if offset > self.length {
            return Ok(None);
        }
        let actual_line = partition_index(budget, &self.newlines, |next| *next <= offset)?;
        if actual_line != line {
            return Ok(None);
        }
        let character = partition_index(budget, &self.wide, |wide| wide.end <= offset)?;
        if self
            .wide
            .get(character)
            .is_some_and(|wide| wide.start < offset)
        {
            return Ok(None);
        }
        budget.poll()?;
        Ok(Some(offset))
    }

    pub(super) fn retire(self, budget: &dyn Budget) -> Result<(), CompilerError> {
        self.charge_retirement_walk(budget)?;
        drop(self);
        Ok(())
    }

    pub(super) fn charge_retirement_walk(&self, budget: &dyn Budget) -> Result<(), CompilerError> {
        retire_aggregate_owner(budget)?;
        retire_collection(
            budget,
            self.newlines.iter(),
            !self.newlines.is_empty(),
            |_, _| Ok(()),
        )?;
        retire_collection(budget, self.wide.iter(), !self.wide.is_empty(), |_, _| {
            Ok(())
        })
    }

    fn is_ascii(&self) -> bool {
        self.wide.is_empty()
    }

    fn line_range(
        &self,
        budget: &dyn Budget,
        line: u32,
    ) -> Result<Option<Range<u32>>, CompilerError> {
        budget.work(1)?;
        let line = usize::try_from(line).map_err(|_| budget.overflow_error())?;
        if line > self.newlines.len() {
            return Ok(None);
        }
        let start = line.checked_sub(1).map_or(0, |index| self.newlines[index]);
        let end = self.newlines.get(line).copied().unwrap_or(self.length);
        budget.poll()?;
        Ok(Some(start..end))
    }
}

/// One file, prepared to render diagnostics against.
#[derive(Debug)]
pub struct Source<'path> {
    path: &'path str,
    text: &'path str,
    index: SourceIndex,
}

impl<'path> Source<'path> {
    pub fn new(path: &'path str, text: &'path str) -> Result<Self, CompilerError> {
        let request = CompilerRequest::new(CompilerProfile::INTERNAL_UNBOUNDED);
        let source = Self::new_in(request.control(), path, text)?;
        source.index.charge_retirement_walk(request.control())?;
        request.try_publish()?;
        Ok(source)
    }

    pub fn new_with_request<'request>(
        request: &'request CompilerRequest,
        path: &'path str,
        text: &'path str,
    ) -> Result<SourceWithRequest<'request, 'path>, CompilerError> {
        let source = Self::new_in(request.control(), path, text)?;
        request.poll()?;
        Ok(SourceWithRequest { request, source })
    }

    pub fn render(&self, diagnostic: &Diagnostic) -> Result<String, CompilerError> {
        let request = CompilerRequest::new(CompilerProfile::INTERNAL_UNBOUNDED);
        let output = self.render_string(&request, diagnostic)?;
        request.try_publish()?;
        Ok(output)
    }

    pub fn render_into(
        &self,
        diagnostic: &Diagnostic,
        sink: &mut impl fmt::Write,
    ) -> Result<(), RenderError> {
        let request = CompilerRequest::new(CompilerProfile::INTERNAL_UNBOUNDED);
        let rendered = self.render_string(&request, diagnostic)?;
        let written = sink.write_str(&rendered);
        retire_owned_text(request.control(), rendered)?;
        request.try_publish()?;
        written.map_err(RenderError::Write)
    }

    fn new_in(
        budget: &dyn Budget,
        path: &'path str,
        text: &'path str,
    ) -> Result<Self, CompilerError> {
        Ok(Self {
            path,
            text,
            index: SourceIndex::new(budget, text)?,
        })
    }

    fn render_string(
        &self,
        request: &CompilerRequest,
        diagnostic: &Diagnostic,
    ) -> Result<String, CompilerError> {
        let mut answer = request.answer()?;
        self.render_into_answer(request, diagnostic, &mut answer)?;
        answer.finish()
    }

    fn render_into_answer(
        &self,
        request: &CompilerRequest,
        diagnostic: &Diagnostic,
        output: &mut CompilerAnswer<'_>,
    ) -> Result<(), CompilerError> {
        request.poll()?;
        let primary = Excerpt::new(request.control(), self, diagnostic.span)?;
        output.push_str(match diagnostic.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
        })?;
        output.push_str("[")?;
        output.push_str(diagnostic.code)?;
        output.push_str("]: ")?;
        push_visible(request.control(), output, &diagnostic.message)?;
        output.push_str("\n")?;
        self.push_location(request.control(), output, &primary)?;
        let primary_gutter = primary.gutter_width;
        primary.render(request.control(), output)?;
        primary.retire(request.control())?;

        for label in &diagnostic.labels {
            request.work(1)?;
            let note = Excerpt::new(request.control(), self, label.span)?;
            output.push_str("\n")?;
            push_repeated(request.control(), output, " ", note.gutter_width)?;
            output.push_str(" note: ")?;
            push_visible(request.control(), output, &label.message)?;
            output.push_str("\n")?;
            self.push_location(request.control(), output, &note)?;
            note.render(request.control(), output)?;
            note.retire(request.control())?;
        }
        for fixit in &diagnostic.fixits {
            request.work(1)?;
            output.push_str("\n")?;
            push_repeated(request.control(), output, " ", primary_gutter)?;
            output.push_str(" = help: ")?;
            push_visible(request.control(), output, &fixit.message)?;
        }
        request.poll()
    }

    fn push_location(
        &self,
        budget: &dyn Budget,
        output: &mut CompilerAnswer<'_>,
        excerpt: &Excerpt,
    ) -> Result<(), CompilerError> {
        push_repeated(budget, output, " ", excerpt.gutter_width)?;
        output.push_str("--> ")?;
        push_visible(budget, output, self.path)?;
        output.push_str(":")?;
        push_decimal(budget, output, excerpt.line_number)?;
        output.push_str(":")?;
        push_decimal(budget, output, excerpt.column_number)?;
        output.push_str("\n")
    }
}

/// One prepared source whose work remains bound to its compiler request.
#[must_use = "retire the prepared source before publishing its compiler request"]
#[derive(Debug)]
pub struct SourceWithRequest<'request, 'source> {
    request: &'request CompilerRequest,
    source: Source<'source>,
}

impl SourceWithRequest<'_, '_> {
    pub fn render(&self, diagnostic: &Diagnostic) -> Result<String, CompilerError> {
        self.source.render_string(self.request, diagnostic)
    }

    pub fn render_into(
        &self,
        diagnostic: &Diagnostic,
        output: &mut CompilerAnswer<'_>,
    ) -> Result<(), CompilerError> {
        self.source
            .render_into_answer(self.request, diagnostic, output)
    }

    pub fn retire(self) -> Result<(), CompilerError> {
        let request = self.request;
        self.source
            .index
            .charge_retirement_walk(request.control())?;
        drop(self);
        request.poll()
    }
}

/// Failure while rendering into a caller-owned text sink.
#[derive(Debug)]
pub enum RenderError {
    Compiler(CompilerError),
    Write(fmt::Error),
}

impl From<CompilerError> for RenderError {
    fn from(error: CompilerError) -> Self {
        Self::Compiler(error)
    }
}

impl From<fmt::Error> for RenderError {
    fn from(error: fmt::Error) -> Self {
        Self::Write(error)
    }
}

impl fmt::Display for RenderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Compiler(error) => error.fmt(formatter),
            Self::Write(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for RenderError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Compiler(error) => Some(error),
            Self::Write(error) => Some(error),
        }
    }
}

struct ExcerptWindow {
    from: usize,
    to: usize,
    shown_column: usize,
    shown_width: usize,
}

impl ExcerptWindow {
    fn around(characters: usize, column: usize, width: usize) -> Self {
        if characters <= EXCERPT_WIDTH {
            return Self {
                from: 0,
                to: characters,
                shown_column: column,
                shown_width: width,
            };
        }
        let wanted = width.min(EXCERPT_WIDTH / 2);
        let from = column
            .saturating_sub((EXCERPT_WIDTH - wanted) / 2)
            .min(characters);
        let to = from.saturating_add(EXCERPT_WIDTH).min(characters);
        let head = usize::from(from > 0) * 3;
        Self {
            from,
            to,
            shown_column: column.saturating_sub(from).saturating_add(head),
            shown_width: wanted.min(to.saturating_sub(column.min(to))).max(1),
        }
    }
}

struct Excerpt {
    shown: String,
    before_end: usize,
    under_end: usize,
    line_number: u64,
    column_number: u64,
    gutter_width: usize,
}

impl Excerpt {
    fn new(budget: &dyn Budget, source: &Source<'_>, span: Span) -> Result<Self, CompilerError> {
        let offset = clamped(budget, source.text, span.start)?;
        let position = source
            .index
            .at(budget, offset, PositionColumns::Scalar)?
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let range = source
            .index
            .line_range(budget, position.line)?
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let line_start = usize::try_from(range.start).map_err(|_| budget.overflow_error())?;
        let line = line_text(budget, source.text, range)?;
        let byte_column = usize::try_from(offset)
            .map_err(|_| budget.overflow_error())?
            .saturating_sub(line_start)
            .min(line.len());
        let ascii = source.index.is_ascii();
        let column = chars_in(budget, line, byte_column, ascii)?;
        let rest = &line[byte_column..];
        let width = chars_in(
            budget,
            rest,
            usize::try_from(span.len()).map_err(|_| budget.overflow_error())?,
            ascii,
        )?
        .max(1);
        let characters = chars_in(budget, line, line.len(), ascii)?;
        let ExcerptWindow {
            from,
            to,
            shown_column,
            shown_width,
        } = ExcerptWindow::around(characters, column, width);
        let from_byte = byte_of(budget, line, from, ascii)?;
        let to_byte = byte_of(budget, line, to, ascii)?;
        let mut shown = PrepaidTextBuffer::default();
        if from > 0 {
            shown.append(budget, "...")?;
        }
        shown.append(budget, &line[from_byte..to_byte])?;
        if to < characters {
            shown.append(budget, "...")?;
        }
        let shown = shown.into_inner();
        let before_end = byte_of(budget, &shown, shown_column, ascii)?;
        let under_end = byte_of(
            budget,
            &shown,
            shown_column.saturating_add(shown_width),
            ascii,
        )?;
        let line_number = u64::from(position.line) + 1;
        let column_number = u64::try_from(column)
            .map_err(|_| budget.overflow_error())?
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let gutter_width = decimal_digits(line_number);
        budget.work(u64::try_from(gutter_width).map_err(|_| budget.overflow_error())?)?;
        budget.poll()?;
        Ok(Self {
            shown,
            before_end,
            under_end,
            line_number,
            column_number,
            gutter_width,
        })
    }

    fn render(
        &self,
        budget: &dyn Budget,
        output: &mut CompilerAnswer<'_>,
    ) -> Result<(), CompilerError> {
        let before = &self.shown[..self.before_end];
        let under = &self.shown[self.before_end..self.under_end];
        let after = &self.shown[self.under_end..];
        charge_visible_walk(budget, before)?;
        charge_visible_walk(budget, under)?;
        push_decimal(budget, output, self.line_number)?;
        output.push_str(" | ")?;
        push_visible(budget, output, before)?;
        push_visible(budget, output, under)?;
        push_visible(budget, output, after)?;
        output.push_str("\n")?;
        push_repeated(budget, output, " ", self.gutter_width)?;
        output.push_str(" | ")?;
        push_columns(budget, output, before, " ")?;
        budget.poll()?;
        push_carets(budget, output, under)?;
        budget.poll()
    }

    fn retire(self, budget: &dyn Budget) -> Result<(), CompilerError> {
        retire_owned_text(budget, self.shown)
    }
}

/// The source with the edits applied; `Ok(None)` when two overlap or a span is not a character boundary.
pub fn apply(source: &str, edits: &[TextEdit]) -> Result<Option<String>, CompilerError> {
    let request = CompilerRequest::new(CompilerProfile::INTERNAL_UNBOUNDED);
    let output = apply_with_request(&request, source, edits)?;
    request.try_publish()?;
    Ok(output)
}

pub fn apply_with_request(
    request: &CompilerRequest,
    source: &str,
    edits: &[TextEdit],
) -> Result<Option<String>, CompilerError> {
    let mut selected = EditSelection::default();
    for edit in edits {
        request.work(1)?;
        selected.push(request, edit)?;
    }
    apply_selected_with_request(request, source, selected)
}

pub(super) fn apply_selected_with_request(
    request: &CompilerRequest,
    source: &str,
    mut edits: EditSelection<'_>,
) -> Result<Option<String>, CompilerError> {
    let count = u64::try_from(edits.values.len())
        .map_err(|_| request.fail(CompilerError::AllocationFailed))?;
    let key_bytes = count
        .checked_mul(8)
        .ok_or_else(|| request.fail(CompilerError::AllocationFailed))?;
    request.sort(count, key_bytes)?;
    edits
        .values
        .sort_by_key(|edit| (edit.span.start, edit.span.end));
    for pair in edits.values.windows(2) {
        request.work(1)?;
        if pair[1].span.start < pair[0].span.end {
            edits.retire(request)?;
            return Ok(None);
        }
    }
    for edit in &edits.values {
        request.work(1)?;
        let (start, end) = (edit.span.start as usize, edit.span.end as usize);
        if end > source.len()
            || start > end
            || !source.is_char_boundary(start)
            || !source.is_char_boundary(end)
        {
            edits.retire(request)?;
            return Ok(None);
        }
    }

    let mut edited = request.answer()?;
    let mut copied = 0;
    for edit in &edits.values {
        request.work(1)?;
        let (start, end) = (edit.span.start as usize, edit.span.end as usize);
        edited.push_str(&source[copied..start])?;
        edited.push_str(&edit.replacement)?;
        copied = end;
    }
    edited.push_str(&source[copied..])?;
    let edited = edited.finish()?;
    edits.retire(request)?;
    Ok(Some(edited))
}

#[doc(hidden)]
pub fn charge_retirement_walk_with_request(
    request: &CompilerRequest,
    diagnostics: &[Diagnostic],
) -> Result<(), CompilerError> {
    retire_collection(
        request.control(),
        diagnostics.iter(),
        !diagnostics.is_empty(),
        retire_diagnostic,
    )
}

pub(super) fn retire_diagnostic(
    budget: &dyn Budget,
    diagnostic: &Diagnostic,
) -> Result<(), CompilerError> {
    retire_aggregate_owner(budget)?;
    retire_diagnostic_fields(budget, diagnostic)
}

/// One diagnostic against one file. A run of them wants a [Source].
pub fn render(diagnostic: &Diagnostic, path: &str, source: &str) -> Result<String, CompilerError> {
    Source::new(path, source)?.render(diagnostic)
}

fn partition_index<T>(
    budget: &dyn Budget,
    values: &[T],
    mut before: impl FnMut(&T) -> bool,
) -> Result<usize, CompilerError> {
    let mut left = 0;
    let mut right = values.len();
    while left < right {
        budget.work(1)?;
        let middle = left + (right - left) / 2;
        if before(&values[middle]) {
            left = middle + 1;
        } else {
            right = middle;
        }
    }
    budget.poll()?;
    Ok(left)
}

fn push_visible(
    budget: &dyn Budget,
    output: &mut CompilerAnswer<'_>,
    text: &str,
) -> Result<(), CompilerError> {
    let mut start = 0;
    let mut offset = 0;
    while let Some(character) = scan::character(budget, text, offset)? {
        let end = offset
            .checked_add(character.len_utf8())
            .ok_or_else(|| budget.overflow_error())?;
        if character.is_control() && character != '\t' {
            output.push_str(&text[start..offset])?;
            budget.work(1)?;
            output.push_format(format_args!("<U+{:04X}>", character as u32))?;
            start = end;
        }
        offset = end;
    }
    output.push_str(&text[start..])?;
    budget.poll()
}

fn push_repeated(
    budget: &dyn Budget,
    output: &mut CompilerAnswer<'_>,
    text: &'static str,
    count: usize,
) -> Result<(), CompilerError> {
    for _ in 0..count {
        budget.work(1)?;
        output.push_str(text)?;
    }
    budget.poll()
}

fn push_decimal(
    budget: &dyn Budget,
    output: &mut CompilerAnswer<'_>,
    value: u64,
) -> Result<(), CompilerError> {
    budget.work(u64::try_from(decimal_digits(value)).map_err(|_| budget.overflow_error())?)?;
    output.push_format(format_args!("{value}"))
}

fn clamped(budget: &dyn Budget, source: &str, offset: u32) -> Result<u32, CompilerError> {
    budget.work(1)?;
    let mut offset = usize::try_from(offset)
        .map_err(|_| budget.overflow_error())?
        .min(source.len());
    while !source.is_char_boundary(offset) {
        budget.work(1)?;
        offset -= 1;
    }
    budget.poll()?;
    u32::try_from(offset).map_err(|_| budget.overflow_error())
}

fn line_text<'source>(
    budget: &dyn Budget,
    source: &'source str,
    range: Range<u32>,
) -> Result<&'source str, CompilerError> {
    let start = usize::try_from(range.start).map_err(|_| budget.overflow_error())?;
    let mut end = usize::try_from(range.end).map_err(|_| budget.overflow_error())?;
    if start > end || end > source.len() {
        return Err(budget.stop_error(CompilerError::Invalidated));
    }
    while end > start && matches!(source.as_bytes()[end - 1], b'\n' | b'\r') {
        budget.work(1)?;
        end -= 1;
    }
    budget.poll()?;
    Ok(&source[start..end])
}

fn chars_in(
    budget: &dyn Budget,
    text: &str,
    bytes: usize,
    ascii: bool,
) -> Result<usize, CompilerError> {
    budget.work(1)?;
    let mut bytes = bytes.min(text.len());
    while !text.is_char_boundary(bytes) {
        budget.work(1)?;
        bytes -= 1;
    }
    if ascii {
        return Ok(bytes);
    }
    let mut offset = 0;
    let mut characters = 0usize;
    while offset < bytes {
        let character = scan::character(budget, text, offset)?
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        offset = offset
            .checked_add(character.len_utf8())
            .ok_or_else(|| budget.overflow_error())?;
        characters = characters
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
    }
    budget.poll()?;
    Ok(characters)
}

fn byte_of(
    budget: &dyn Budget,
    text: &str,
    character: usize,
    ascii: bool,
) -> Result<usize, CompilerError> {
    budget.work(1)?;
    if ascii {
        return Ok(character.min(text.len()));
    }
    let mut offset = 0;
    for _ in 0..character {
        let Some(found) = scan::character(budget, text, offset)? else {
            return Ok(text.len());
        };
        offset = offset
            .checked_add(found.len_utf8())
            .ok_or_else(|| budget.overflow_error())?;
    }
    budget.poll()?;
    Ok(offset)
}

fn decimal_digits(mut value: u64) -> usize {
    let mut digits = 1;
    while value >= 10 {
        value /= 10;
        digits += 1;
    }
    digits
}

fn charge_visible_walk(budget: &dyn Budget, text: &str) -> Result<(), CompilerError> {
    let mut offset = 0;
    while let Some(character) = scan::character(budget, text, offset)? {
        budget.work(1)?;
        offset = offset
            .checked_add(character.len_utf8())
            .ok_or_else(|| budget.overflow_error())?;
    }
    budget.poll()
}

fn push_columns(
    budget: &dyn Budget,
    output: &mut CompilerAnswer<'_>,
    text: &str,
    mark: &'static str,
) -> Result<(), CompilerError> {
    for character in text.chars() {
        let cell = if character == '\t' { "\t" } else { mark };
        for _ in 0..character_columns(character) {
            budget.work(1)?;
            output.push_str(cell)?;
        }
    }
    Ok(())
}

fn push_carets(
    budget: &dyn Budget,
    output: &mut CompilerAnswer<'_>,
    under: &str,
) -> Result<(), CompilerError> {
    let visible = under
        .chars()
        .any(|character| character != '\t' && character_columns(character) != 0);
    if visible {
        push_columns(budget, output, under, "^")?;
    } else {
        budget.work(1)?;
        output.push_str("^")?;
    }
    budget.poll()
}

fn retire_diagnostic_fields(
    budget: &dyn Budget,
    diagnostic: &Diagnostic,
) -> Result<(), CompilerError> {
    retire_text(budget, &diagnostic.message)?;
    retire_collection(
        budget,
        diagnostic.labels.iter(),
        !diagnostic.labels.is_empty(),
        |budget, label| retire_text(budget, &label.message),
    )?;
    retire_collection(
        budget,
        diagnostic.fixits.iter(),
        !diagnostic.fixits.is_empty(),
        |budget, fixit| {
            retire_text(budget, &fixit.message)?;
            retire_collection(
                budget,
                fixit.edits.iter(),
                !fixit.edits.is_empty(),
                |budget, edit| retire_text(budget, &edit.replacement),
            )
        },
    )
}

fn character_columns(character: char) -> usize {
    match character {
        '\t' => 1,
        control if control.is_control() => 8,
        _ => unicode_width::UnicodeWidthChar::width(character).unwrap_or(0),
    }
}
