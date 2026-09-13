use crate::span::Span;
use serde::Serialize;
use std::fmt;
use std::ops::Range;

use crate::compiler_control::materialize::{
    Budget, OwnedText, Prepaid, RetirementPermit, admit_aggregate_owner, push_prepaid,
    retire_aggregate_owner, retire_collection, retire_owned_text, retire_text,
};
use crate::compiler_control::{CompilerAnswer, CompilerError, CompilerProfile, CompilerRequest};
use crate::db::phase::scan;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Applicability {
    MachineApplicable,
    MaybeIncorrect,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize)]
pub struct TextEdit {
    pub span: Span,
    pub replacement: String,
}

#[derive(Default)]
pub(crate) struct EditSelection<'a> {
    values: Vec<&'a TextEdit>,
    capacity: u64,
    owner: Option<Prepaid<()>>,
}

impl<'a> EditSelection<'a> {
    pub(crate) fn push(
        &mut self,
        request: &CompilerRequest,
        edit: &'a TextEdit,
    ) -> Result<(), CompilerError> {
        if self.owner.is_none() {
            self.owner = Some(RetirementPermit::new(request.control(), 1)?.create(|| ()));
        }
        request.work(1)?;
        let required = self
            .values
            .len()
            .checked_add(1)
            .ok_or_else(|| request.fail(CompilerError::AllocationFailed))?;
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

/// Applies a set of edits to a source file, or `Ok(None)` if they cannot be.
///
/// `None` for two overlapping edits (which of them wins would be a coin toss)
/// and for any span that is not a character boundary of this text, since a fix
/// for one file cannot be applied to another. Rightmost first, so earlier spans
/// still index the text they were measured against.
///
/// It lives here rather than in a frontend because which text a fix-it produces
/// is the compiler's answer, and every frontend is a thin client of those
/// ([docs/design/compiler-architecture.md]). `wzi fix` was the only caller, and
/// the next one would have written it again.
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

pub(crate) fn apply_selected_with_request(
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

    let mut out = request.answer()?;
    let mut copied = 0;
    for edit in &edits.values {
        request.work(1)?;
        let (start, end) = (edit.span.start as usize, edit.span.end as usize);
        out.push_str(&source[copied..start])?;
        out.push_str(&edit.replacement)?;
        copied = end;
    }
    out.push_str(&source[copied..])?;
    let out = out.finish()?;
    edits.retire(request)?;
    Ok(Some(out))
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

pub(crate) fn retire_diagnostic(
    meter: &dyn Budget,
    diagnostic: &Diagnostic,
) -> Result<(), CompilerError> {
    retire_aggregate_owner(meter)?;
    retire_diagnostic_fields(meter, diagnostic)
}

fn retire_diagnostic_fields(
    meter: &dyn Budget,
    diagnostic: &Diagnostic,
) -> Result<(), CompilerError> {
    retire_text(meter, &diagnostic.message)?;
    retire_collection(
        meter,
        diagnostic.labels.iter(),
        !diagnostic.labels.is_empty(),
        |meter, label| retire_text(meter, &label.message),
    )?;
    retire_collection(
        meter,
        diagnostic.fixits.iter(),
        !diagnostic.fixits.is_empty(),
        |meter, fixit| {
            retire_text(meter, &fixit.message)?;
            retire_collection(
                meter,
                fixit.edits.iter(),
                !fixit.edits.is_empty(),
                |meter, edit| retire_text(meter, &edit.replacement),
            )
        },
    )
}

#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize)]
pub struct FixIt {
    pub message: String,
    pub edits: Vec<TextEdit>,
    pub applicability: Applicability,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize)]
pub struct Label {
    pub span: Span,
    pub message: String,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize)]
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

#[derive(Clone, Copy)]
pub(crate) enum PositionColumns {
    Scalar,
    Utf16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SourcePosition {
    pub(crate) line: u32,
    pub(crate) column: u32,
}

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
            PositionColumns::Scalar => 1,
            PositionColumns::Utf16 if self.end - self.start == 4 => 2,
            PositionColumns::Utf16 => 1,
        }
    }
}

pub(crate) struct SourceIndex {
    length: u32,
    newlines: Vec<u32>,
    wide: Vec<WideCharacter>,
}

impl SourceIndex {
    pub(crate) fn new(meter: &dyn Budget, source: &str) -> Result<Self, CompilerError> {
        let length = u32::try_from(source.len()).map_err(|_| meter.overflow_error())?;
        admit_aggregate_owner(meter)?;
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
        while let Some(character) = scan::character(meter, source, offset)? {
            let start = u32::try_from(offset).map_err(|_| meter.overflow_error())?;
            offset = offset
                .checked_add(character.len_utf8())
                .ok_or_else(|| meter.overflow_error())?;
            let end = u32::try_from(offset).map_err(|_| meter.overflow_error())?;
            if character == '\n' {
                push_index_entry(meter, &mut index.newlines, &mut newline_capacity, end)?;
            } else if !character.is_ascii() {
                excess_utf16 = excess_utf16
                    .checked_add(character.len_utf8() as u32 - character.len_utf16() as u32)
                    .ok_or_else(|| meter.overflow_error())?;
                excess_scalar = excess_scalar
                    .checked_add(character.len_utf8() as u32 - 1)
                    .ok_or_else(|| meter.overflow_error())?;
                meter.nodes(1)?;
                push_index_entry(
                    meter,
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
        meter.poll()?;
        Ok(index)
    }

    pub(crate) fn at(
        &self,
        meter: &dyn Budget,
        offset: u32,
        columns: PositionColumns,
    ) -> Result<Option<SourcePosition>, CompilerError> {
        meter.work(1)?;
        if offset > self.length {
            return Ok(None);
        }
        let line = partition_index(meter, &self.newlines, |start| *start <= offset)?;
        let start = line.checked_sub(1).map_or(0, |index| self.newlines[index]);
        let before = partition_index(meter, &self.wide, |character| character.end <= offset)?;
        if let Some(character) = self.wide.get(before) {
            meter.work(1)?;
            if character.start < offset {
                return Ok(None);
            }
        }
        let line_before = partition_index(meter, &self.wide[..before], |character| {
            character.end <= start
        })?;
        let excess = |count: usize| {
            count
                .checked_sub(1)
                .map_or(0, |index| self.wide[index].excess(columns))
        };
        let column = offset - start - (excess(before) - excess(line_before));
        let line = u32::try_from(line).map_err(|_| meter.overflow_error())?;
        meter.work(1)?;
        meter.nodes(1)?;
        meter.poll()?;
        Ok(Some(SourcePosition { line, column }))
    }

    pub(crate) fn offset(
        &self,
        meter: &dyn Budget,
        line: u32,
        column: u32,
        columns: PositionColumns,
    ) -> Result<Option<u32>, CompilerError> {
        meter.work(1)?;
        let line = usize::try_from(line).map_err(|_| meter.overflow_error())?;
        let Some(start) = line
            .checked_sub(1)
            .map_or(Some(0), |index| self.newlines.get(index).copied())
        else {
            return Ok(None);
        };
        let first = partition_index(meter, &self.wide, |character| character.end <= start)?;
        let mut narrow = column;
        for character in &self.wide[first..] {
            meter.work(1)?;
            let actual_line =
                partition_index(meter, &self.newlines, |next| *next <= character.start)?;
            if actual_line != line {
                break;
            }
            let relative = character.start - start;
            if narrow > relative {
                let extra = (character.end - character.start)
                    .checked_sub(character.width(columns))
                    .ok_or_else(|| meter.overflow_error())?;
                narrow = narrow
                    .checked_add(extra)
                    .ok_or_else(|| meter.overflow_error())?;
            } else {
                break;
            }
        }
        let offset = start
            .checked_add(narrow)
            .ok_or_else(|| meter.overflow_error())?;
        if offset > self.length {
            return Ok(None);
        }
        let actual_line = partition_index(meter, &self.newlines, |next| *next <= offset)?;
        if actual_line != line {
            return Ok(None);
        }
        let character = partition_index(meter, &self.wide, |wide| wide.end <= offset)?;
        if self
            .wide
            .get(character)
            .is_some_and(|wide| wide.start < offset)
        {
            return Ok(None);
        }
        meter.poll()?;
        Ok(Some(offset))
    }

    fn line_range(
        &self,
        meter: &dyn Budget,
        line: u32,
    ) -> Result<Option<Range<u32>>, CompilerError> {
        meter.work(1)?;
        let line = usize::try_from(line).map_err(|_| meter.overflow_error())?;
        if line > self.newlines.len() {
            return Ok(None);
        }
        let start = line.checked_sub(1).map_or(0, |index| self.newlines[index]);
        let end = self.newlines.get(line).copied().unwrap_or(self.length);
        meter.poll()?;
        Ok(Some(start..end))
    }

    fn is_ascii(&self) -> bool {
        self.wide.is_empty()
    }

    pub(crate) fn charge_retirement_walk(&self, meter: &dyn Budget) -> Result<(), CompilerError> {
        retire_aggregate_owner(meter)?;
        retire_collection(
            meter,
            self.newlines.iter(),
            !self.newlines.is_empty(),
            |_, _| Ok(()),
        )?;
        retire_collection(
            meter,
            self.wide.iter(),
            !self.wide.is_empty(),
            |_, _| Ok(()),
        )
    }
}

fn push_index_entry<T>(
    meter: &dyn Budget,
    values: &mut Vec<T>,
    capacity: &mut u64,
    value: T,
) -> Result<(), CompilerError> {
    push_prepaid(meter, values, capacity, value)
}

fn partition_index<T>(
    meter: &dyn Budget,
    values: &[T],
    mut before: impl FnMut(&T) -> bool,
) -> Result<usize, CompilerError> {
    let mut left = 0;
    let mut right = values.len();
    while left < right {
        meter.work(1)?;
        let middle = left + (right - left) / 2;
        if before(&values[middle]) {
            left = middle + 1;
        } else {
            right = middle;
        }
    }
    meter.poll()?;
    Ok(left)
}

/// One file, prepared to render diagnostics against.
pub struct Source<'a> {
    path: &'a str,
    text: &'a str,
    index: SourceIndex,
}

/// One prepared source whose work remains bound to its compiler request.
///
/// Call [`SourceWithRequest::retire_with_request`] after rendering and before
/// publishing the request that created this handle.
#[must_use = "retire the prepared source before publishing its compiler request"]
pub struct SourceWithRequest<'r, 'a> {
    request: &'r CompilerRequest,
    source: Source<'a>,
}

#[derive(Debug)]
/// Failure while rendering into a caller-owned text sink.
pub enum RenderError {
    Compiler(CompilerError),
    Write(fmt::Error),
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

impl<'a> Source<'a> {
    pub fn new(path: &'a str, text: &'a str) -> Result<Self, CompilerError> {
        let request = CompilerRequest::new(CompilerProfile::INTERNAL_UNBOUNDED);
        let source = Self::new_controlled(request.control(), path, text)?;
        source.index.charge_retirement_walk(request.control())?;
        request.try_publish()?;
        Ok(source)
    }

    pub fn new_with_request<'r>(
        request: &'r CompilerRequest,
        path: &'a str,
        text: &'a str,
    ) -> Result<SourceWithRequest<'r, 'a>, CompilerError> {
        let source = Self::new_controlled(request.control(), path, text)?;
        request.poll()?;
        Ok(SourceWithRequest { request, source })
    }

    fn new_controlled(
        meter: &dyn Budget,
        path: &'a str,
        text: &'a str,
    ) -> Result<Self, CompilerError> {
        Ok(Self {
            path,
            text,
            index: SourceIndex::new(meter, text)?,
        })
    }

    pub fn render(&self, diagnostic: &Diagnostic) -> Result<String, CompilerError> {
        let request = CompilerRequest::new(CompilerProfile::INTERNAL_UNBOUNDED);
        let output = self.render_to_answer(&request, diagnostic)?;
        request.try_publish()?;
        Ok(output)
    }

    pub fn render_into(
        &self,
        diagnostic: &Diagnostic,
        out: &mut impl fmt::Write,
    ) -> Result<(), RenderError> {
        let request = CompilerRequest::new(CompilerProfile::INTERNAL_UNBOUNDED);
        let rendered = self.render_to_answer(&request, diagnostic)?;
        let result = out.write_str(&rendered);
        retire_owned_text(request.control(), rendered)?;
        request.try_publish()?;
        result.map_err(RenderError::Write)
    }

    fn render_to_answer(
        &self,
        request: &CompilerRequest,
        diagnostic: &Diagnostic,
    ) -> Result<String, CompilerError> {
        let mut answer = request.answer()?;
        self.render_controlled(request, diagnostic, &mut answer)?;
        answer.finish()
    }

    fn render_controlled(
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
        push_repeated(request.control(), output, " ", primary.gutter_width)?;
        output.push_str("--> ")?;
        push_visible(request.control(), output, self.path)?;
        output.push_str(":")?;
        push_decimal(request.control(), output, primary.line_number)?;
        output.push_str(":")?;
        push_decimal(request.control(), output, primary.column_number)?;
        output.push_str("\n")?;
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
            push_repeated(request.control(), output, " ", note.gutter_width)?;
            output.push_str("--> ")?;
            push_visible(request.control(), output, self.path)?;
            output.push_str(":")?;
            push_decimal(request.control(), output, note.line_number)?;
            output.push_str(":")?;
            push_decimal(request.control(), output, note.column_number)?;
            output.push_str("\n")?;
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
}

impl SourceWithRequest<'_, '_> {
    pub fn render_with_request(&self, diagnostic: &Diagnostic) -> Result<String, CompilerError> {
        self.source.render_to_answer(self.request, diagnostic)
    }

    pub fn render_into_with_request(
        &self,
        diagnostic: &Diagnostic,
        output: &mut CompilerAnswer<'_>,
    ) -> Result<(), CompilerError> {
        self.source
            .render_controlled(self.request, diagnostic, output)
    }

    pub fn retire_with_request(self) -> Result<(), CompilerError> {
        let request = self.request;
        self.source
            .index
            .charge_retirement_walk(request.control())?;
        drop(self);
        request.poll()
    }
}

/// One diagnostic against one file. A run of them wants a [Source].
pub fn render(diagnostic: &Diagnostic, path: &str, source: &str) -> Result<String, CompilerError> {
    Source::new(path, source)?.render(diagnostic)
}

const EXCERPT_WIDTH: usize = 100;

struct Excerpt {
    shown: String,
    before_end: usize,
    under_end: usize,
    line_number: u64,
    column_number: u64,
    gutter_width: usize,
}

impl Excerpt {
    fn new(meter: &dyn Budget, source: &Source<'_>, span: Span) -> Result<Self, CompilerError> {
        let offset = clamped_with_budget(meter, source.text, span.start)?;
        let position = source
            .index
            .at(meter, offset, PositionColumns::Scalar)?
            .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
        let range = source
            .index
            .line_range(meter, position.line)?
            .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
        let line_start = usize::try_from(range.start).map_err(|_| meter.overflow_error())?;
        let line = line_text_with_budget(meter, source.text, range)?;
        let byte_column = usize::try_from(offset)
            .map_err(|_| meter.overflow_error())?
            .saturating_sub(line_start)
            .min(line.len());
        let ascii = source.index.is_ascii();
        let column = chars_in_with_budget(meter, line, byte_column, ascii)?;
        let rest = &line[byte_column..];
        let width = chars_in_with_budget(
            meter,
            rest,
            usize::try_from(span.len()).map_err(|_| meter.overflow_error())?,
            ascii,
        )?
        .max(1);
        let characters = chars_in_with_budget(meter, line, line.len(), ascii)?;
        let (from, to, shown_column, shown_width) = if characters <= EXCERPT_WIDTH {
            (0, characters, column, width)
        } else {
            let wanted = width.min(EXCERPT_WIDTH / 2);
            let from = column
                .saturating_sub((EXCERPT_WIDTH - wanted) / 2)
                .min(characters);
            let to = from.saturating_add(EXCERPT_WIDTH).min(characters);
            let head = usize::from(from > 0) * 3;
            (
                from,
                to,
                column.saturating_sub(from).saturating_add(head),
                wanted.min(to.saturating_sub(column.min(to))).max(1),
            )
        };
        let from_byte = byte_of_with_budget(meter, line, from, ascii)?;
        let to_byte = byte_of_with_budget(meter, line, to, ascii)?;
        let mut shown = OwnedText::default();
        if from > 0 {
            shown.append(meter, "...")?;
        }
        shown.append(meter, &line[from_byte..to_byte])?;
        if to < characters {
            shown.append(meter, "...")?;
        }
        let shown = shown.into_inner();
        let before_end = byte_of_with_budget(meter, &shown, shown_column, ascii)?;
        let under_end = byte_of_with_budget(
            meter,
            &shown,
            shown_column.saturating_add(shown_width),
            ascii,
        )?;
        let line_number = u64::from(position.line) + 1;
        let column_number = u64::try_from(column)
            .map_err(|_| meter.overflow_error())?
            .checked_add(1)
            .ok_or_else(|| meter.overflow_error())?;
        let gutter_width = decimal_digits(line_number);
        meter.work(u64::try_from(gutter_width).map_err(|_| meter.overflow_error())?)?;
        meter.poll()?;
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
        meter: &dyn Budget,
        output: &mut CompilerAnswer<'_>,
    ) -> Result<(), CompilerError> {
        let before = &self.shown[..self.before_end];
        let under = &self.shown[self.before_end..self.under_end];
        let after = &self.shown[self.under_end..];
        let caret_padding = visible_width(meter, before)?;
        let carets = visible_width(meter, under)?.max(1);
        push_decimal(meter, output, self.line_number)?;
        output.push_str(" | ")?;
        push_visible(meter, output, before)?;
        push_visible(meter, output, under)?;
        push_visible(meter, output, after)?;
        output.push_str("\n")?;
        push_repeated(meter, output, " ", self.gutter_width)?;
        output.push_str(" | ")?;
        push_repeated(meter, output, " ", caret_padding)?;
        push_repeated(meter, output, "^", carets)?;
        meter.poll()
    }

    fn retire(self, meter: &dyn Budget) -> Result<(), CompilerError> {
        retire_owned_text(meter, self.shown)
    }
}

fn line_text_with_budget<'a>(
    meter: &dyn Budget,
    source: &'a str,
    range: Range<u32>,
) -> Result<&'a str, CompilerError> {
    let start = usize::try_from(range.start).map_err(|_| meter.overflow_error())?;
    let mut end = usize::try_from(range.end).map_err(|_| meter.overflow_error())?;
    if start > end || end > source.len() {
        return Err(meter.stop_error(CompilerError::Invalidated));
    }
    while end > start && matches!(source.as_bytes()[end - 1], b'\n' | b'\r') {
        meter.work(1)?;
        end -= 1;
    }
    meter.poll()?;
    Ok(&source[start..end])
}

fn chars_in_with_budget(
    meter: &dyn Budget,
    text: &str,
    bytes: usize,
    ascii: bool,
) -> Result<usize, CompilerError> {
    meter.work(1)?;
    let mut bytes = bytes.min(text.len());
    while !text.is_char_boundary(bytes) {
        meter.work(1)?;
        bytes -= 1;
    }
    if ascii {
        return Ok(bytes);
    }
    let mut offset = 0;
    let mut characters = 0usize;
    while offset < bytes {
        let character = scan::character(meter, text, offset)?
            .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
        offset = offset
            .checked_add(character.len_utf8())
            .ok_or_else(|| meter.overflow_error())?;
        characters = characters
            .checked_add(1)
            .ok_or_else(|| meter.overflow_error())?;
    }
    meter.poll()?;
    Ok(characters)
}

fn byte_of_with_budget(
    meter: &dyn Budget,
    text: &str,
    character: usize,
    ascii: bool,
) -> Result<usize, CompilerError> {
    meter.work(1)?;
    if ascii {
        return Ok(character.min(text.len()));
    }
    let mut offset = 0;
    for _ in 0..character {
        let Some(found) = scan::character(meter, text, offset)? else {
            return Ok(text.len());
        };
        offset = offset
            .checked_add(found.len_utf8())
            .ok_or_else(|| meter.overflow_error())?;
    }
    meter.poll()?;
    Ok(offset)
}

fn push_visible(
    meter: &dyn Budget,
    output: &mut CompilerAnswer<'_>,
    text: &str,
) -> Result<(), CompilerError> {
    let mut start = 0;
    let mut offset = 0;
    while let Some(character) = scan::character(meter, text, offset)? {
        let end = offset
            .checked_add(character.len_utf8())
            .ok_or_else(|| meter.overflow_error())?;
        if character.is_control() && character != '\t' {
            output.push_str(&text[start..offset])?;
            meter.work(1)?;
            output.push_format(format_args!("<U+{:04X}>", character as u32))?;
            start = end;
        }
        offset = end;
    }
    output.push_str(&text[start..])?;
    meter.poll()
}

fn visible_width(meter: &dyn Budget, text: &str) -> Result<usize, CompilerError> {
    let mut width = 0usize;
    let mut offset = 0;
    while let Some(character) = scan::character(meter, text, offset)? {
        meter.work(1)?;
        let character_width = if character.is_control() && character != '\t' {
            8
        } else {
            unicode_width::UnicodeWidthChar::width(character).unwrap_or(0)
        };
        width = width
            .checked_add(character_width)
            .ok_or_else(|| meter.overflow_error())?;
        offset = offset
            .checked_add(character.len_utf8())
            .ok_or_else(|| meter.overflow_error())?;
    }
    meter.poll()?;
    Ok(width)
}

fn push_decimal(
    meter: &dyn Budget,
    output: &mut CompilerAnswer<'_>,
    value: u64,
) -> Result<(), CompilerError> {
    meter.work(u64::try_from(decimal_digits(value)).map_err(|_| meter.overflow_error())?)?;
    output.push_format(format_args!("{value}"))
}

fn decimal_digits(mut value: u64) -> usize {
    let mut digits = 1;
    while value >= 10 {
        value /= 10;
        digits += 1;
    }
    digits
}

fn push_repeated(
    meter: &dyn Budget,
    output: &mut CompilerAnswer<'_>,
    text: &'static str,
    count: usize,
) -> Result<(), CompilerError> {
    for _ in 0..count {
        meter.work(1)?;
        output.push_str(text)?;
    }
    meter.poll()
}

fn clamped_with_budget(
    meter: &dyn Budget,
    source: &str,
    offset: u32,
) -> Result<u32, CompilerError> {
    meter.work(1)?;
    let mut offset = usize::try_from(offset)
        .map_err(|_| meter.overflow_error())?
        .min(source.len());
    while !source.is_char_boundary(offset) {
        meter.work(1)?;
        offset -= 1;
    }
    meter.poll()?;
    u32::try_from(offset).map_err(|_| meter.overflow_error())
}

#[cfg(test)]
fn chars_in(text: &str, bytes: usize) -> usize {
    let mut bytes = bytes.min(text.len());
    while !text.is_char_boundary(bytes) {
        bytes -= 1;
    }
    text[..bytes].chars().count()
}

#[cfg(test)]
fn display_width(text: &str) -> usize {
    unicode_width::UnicodeWidthStr::width(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler_control::{CompilerLimits, CompilerUsage};

    /// `é` is two bytes, so a column counted in bytes lands one past the
    /// thing it points at, and further with every character before it.
    const LINE: &str = "let s = \"hé\" + wrong";

    fn at_wrong() -> Span {
        let start = LINE.find("wrong").expect("in the line") as u32;
        Span::new(start, start + "wrong".len() as u32)
    }

    fn request_for(usage: CompilerUsage) -> CompilerRequest {
        CompilerRequest::new(
            CompilerLimits {
                work: usage.work,
                storage: usage.storage,
                answer_bytes: usage.answer_bytes,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        )
    }

    fn diagnostic_with_children(source: &str) -> Diagnostic {
        let wrong = source.find("wrong").expect("wrong in fixture") as u32;
        let note = source.find('l').expect("label in fixture") as u32;
        let mut diagnostic = Diagnostic::error(
            "render-test",
            Span::new(wrong, wrong + 5),
            "bad\u{1b} message",
        )
        .with_fixit(
            "replace\u{7f} it",
            Vec::new(),
            Applicability::MachineApplicable,
        );
        diagnostic.labels.push(Label {
            span: Span::new(note, note + 1),
            message: "look here".to_string(),
        });
        diagnostic
    }

    fn controlled_render(
        request: &CompilerRequest,
        path: &str,
        source: &str,
        diagnostic: &Diagnostic,
    ) -> Result<String, CompilerError> {
        let prepared = Source::new_with_request(request, path, source)?;
        let mut answer = request.answer()?;
        prepared.render_into_with_request(diagnostic, &mut answer)?;
        let rendered = answer.finish()?;
        prepared.retire_with_request()?;
        Ok(rendered)
    }

    #[test]
    fn excerpt_text_retirement_is_conditional_and_cancellation_safe() {
        for (source, span, expected_retirement) in
            [("", Span::new(0, 0), 0), ("x", Span::new(0, 1), 1)]
        {
            let request = CompilerRequest::new(CompilerProfile::default());
            let prepared = Source::new_with_request(&request, "main.wzi", source).unwrap();
            let excerpt = Excerpt::new(request.control(), &prepared.source, span).unwrap();
            assert_eq!(u64::from(!excerpt.shown.is_empty()), expected_retirement);
            let before = request.usage();
            excerpt.retire(request.control()).unwrap();
            assert_eq!(request.usage().work - before.work, expected_retirement);
            prepared.retire_with_request().unwrap();
            request.try_publish().unwrap();
        }

        let request = CompilerRequest::new(CompilerProfile::default());
        let prepared = Source::new_with_request(&request, "main.wzi", "x").unwrap();
        let excerpt = Excerpt::new(request.control(), &prepared.source, Span::new(0, 1)).unwrap();
        assert!(request.cancel_handle().cancel());
        assert_eq!(
            excerpt.retire(request.control()),
            Err(CompilerError::Cancelled)
        );
        drop(prepared);
        assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
    }

    #[test]
    fn controlled_rendering_matches_the_ordinary_bytes_and_reuses_its_index() {
        let source = "header\nlet value = \"h\u{e9}\" + wrong\r\nlast\n";
        let diagnostic = diagnostic_with_children(source);
        let expected = render(&diagnostic, "ma\u{1b}in.wzi", source).unwrap();
        let request = CompilerRequest::new(CompilerProfile::default());
        let prepared = Source::new_with_request(&request, "ma\u{1b}in.wzi", source).unwrap();
        let first = prepared.render_with_request(&diagnostic).unwrap();
        let second = prepared.render_with_request(&diagnostic).unwrap();
        assert_eq!(first, expected);
        assert_eq!(second, expected);
        prepared.retire_with_request().unwrap();
        request.try_publish().unwrap();
    }

    #[test]
    fn ordinary_render_into_returns_a_writer_failure() {
        struct RefusingWriter;

        impl fmt::Write for RefusingWriter {
            fn write_str(&mut self, _: &str) -> fmt::Result {
                Err(fmt::Error)
            }
        }

        let source = Source::new("main.wzi", LINE).unwrap();
        let error = source
            .render_into(
                &Diagnostic::error("test", at_wrong(), "here"),
                &mut RefusingWriter,
            )
            .unwrap_err();
        assert!(matches!(error, RenderError::Write(_)));
    }

    #[test]
    fn ordinary_render_into_unwinds_when_the_writer_panics() {
        struct PanickingWriter;

        impl fmt::Write for PanickingWriter {
            fn write_str(&mut self, _: &str) -> fmt::Result {
                panic!("writer panic")
            }
        }

        let source = Source::new("main.wzi", LINE).unwrap();
        let diagnostic = Diagnostic::error("test", at_wrong(), "here");
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = source.render_into(&diagnostic, &mut PanickingWriter);
        }));
        assert!(panic.is_err());
    }

    #[test]
    fn controlled_rendering_has_exact_work_storage_and_answer_boundaries() {
        let source = "header\nlet value = \"h\u{e9}\" + wrong\r\nlast\n";
        let diagnostic = diagnostic_with_children(source);
        let expected = render(&diagnostic, "main.wzi", source).unwrap();
        let measured = CompilerRequest::new(CompilerProfile::default());
        let rendered = controlled_render(&measured, "main.wzi", source, &diagnostic).unwrap();
        assert_eq!(rendered, expected);
        let usage = measured.usage();
        assert!(usage.work > 0);
        assert!(usage.storage > 0);
        assert_eq!(usage.answer_bytes, u64::try_from(expected.len()).unwrap());
        measured.try_publish().unwrap();
        drop(rendered);

        let exact = request_for(usage);
        let rendered = controlled_render(&exact, "main.wzi", source, &diagnostic).unwrap();
        assert_eq!(rendered, expected);
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();
        drop(rendered);

        for limits in [
            CompilerUsage {
                work: usage.work - 1,
                ..usage
            },
            CompilerUsage {
                storage: usage.storage - 1,
                ..usage
            },
            CompilerUsage {
                answer_bytes: usage.answer_bytes - 1,
                ..usage
            },
        ] {
            let refused = request_for(limits);
            let error = controlled_render(&refused, "main.wzi", source, &diagnostic).unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(refused.poll(), Err(error.clone()));
            assert_eq!(refused.try_publish(), Err(error));
        }
    }

    #[test]
    fn controlled_source_retirement_is_an_exact_running_boundary() {
        let source = "header\nlet value = wrong\n";
        let diagnostic = diagnostic_with_children(source);
        let measured = CompilerRequest::new(CompilerProfile::default());
        let prepared = Source::new_with_request(&measured, "main.wzi", source).unwrap();
        let rendered = prepared.render_with_request(&diagnostic).unwrap();
        let before_retirement = measured.usage();
        prepared.retire_with_request().unwrap();
        let complete = measured.usage();
        assert!(complete.work > before_retirement.work);
        measured.try_publish().unwrap();
        drop(rendered);

        let refused = request_for(CompilerUsage {
            work: complete.work - 1,
            ..complete
        });
        let prepared = Source::new_with_request(&refused, "main.wzi", source).unwrap();
        let rendered = prepared.render_with_request(&diagnostic).unwrap();
        assert_eq!(refused.usage(), before_retirement);
        let error = prepared.retire_with_request().unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(refused.try_publish(), Err(error));
        drop(rendered);
    }

    #[test]
    fn controlled_rendering_observes_cancellation_and_keeps_the_first_stop_sticky() {
        let source = "let value = wrong\n";
        let diagnostic = diagnostic_with_children(source);

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        assert!(cancelled.cancel_handle().cancel());
        let error = Source::new_with_request(&cancelled, "main.wzi", source)
            .err()
            .expect("cancelled construction");
        assert_eq!(error, CompilerError::Cancelled);
        assert_eq!(cancelled.usage(), CompilerUsage::default());
        assert_eq!(cancelled.try_publish(), Err(error));

        let request = CompilerRequest::new(CompilerProfile::default());
        let prepared = Source::new_with_request(&request, "main.wzi", source).unwrap();
        let before = request.usage();
        assert!(request.cancel_handle().cancel());
        assert_eq!(
            prepared.render_with_request(&diagnostic),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(
            prepared.retire_with_request(),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(request.usage(), before);
        assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
    }

    #[test]
    fn controlled_rendering_preserves_malformed_span_behavior() {
        let source = "let a = 1\nlet h\u{e9}llo = wrong\n";
        let middle = u32::try_from(source.find('\u{e9}').expect("wide character")).unwrap() + 1;
        for span in [
            Span::new(14, 10),
            Span::new(500, 505),
            Span::new(0, 9_999),
            Span::new(u32::MAX, u32::MAX),
            Span::new(5, 5),
            Span::new(middle, middle + 2),
        ] {
            let diagnostic = Diagnostic::error("probe", span, "boom");
            let expected = render(&diagnostic, "f.wzi", source).unwrap();
            let request = CompilerRequest::new(CompilerProfile::default());
            let rendered = controlled_render(&request, "f.wzi", source, &diagnostic).unwrap();
            assert_eq!(rendered, expected, "{span:?}");
            request.try_publish().unwrap();
        }
    }

    #[test]
    fn controlled_edits_precharge_selection_and_output_owners() {
        let edits = [
            TextEdit {
                span: Span::new(1, 2),
                replacement: "one".to_string(),
            },
            TextEdit {
                span: Span::new(3, 3),
                replacement: "two".to_string(),
            },
        ];
        let measured = CompilerRequest::new(CompilerProfile::default());
        let output = apply_with_request(&measured, "abcd", &edits)
            .unwrap()
            .unwrap();
        assert_eq!(output, "aonectwod");
        let usage = measured.usage();
        measured.try_publish().unwrap();
        drop(output);

        let exact = request_for(usage);
        let output = apply_with_request(&exact, "abcd", &edits).unwrap().unwrap();
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();
        drop(output);

        let one_under = request_for(CompilerUsage {
            work: usage.work - 1,
            ..usage
        });
        let error = apply_with_request(&one_under, "abcd", &edits).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(one_under.try_publish(), Err(error));

        let cancelled = request_for(usage);
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            apply_with_request(&cancelled, "abcd", &edits),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(cancelled.usage(), CompilerUsage::default());
    }

    #[test]
    fn a_column_counts_characters() {
        let rendered = render(
            &Diagnostic::error("test", at_wrong(), "here"),
            "main.wzi",
            LINE,
        )
        .unwrap();
        assert!(rendered.contains("main.wzi:1:16"), "{rendered}");
    }

    #[test]
    fn the_caret_lands_under_the_span() {
        let rendered = render(
            &Diagnostic::error("test", at_wrong(), "here"),
            "main.wzi",
            LINE,
        )
        .unwrap();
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
        )
        .unwrap();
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
        )
        .unwrap();
        assert!(rendered.contains("`<U+001B>` is not"), "{rendered}");
        assert!(rendered.contains("drop the <U+007F>"), "{rendered}");
    }

    #[test]
    fn a_caret_is_as_wide_as_the_characters_it_covers() {
        let start = LINE.find("\"hé\"").expect("in the line") as u32;
        let span = Span::new(start, start + "\"hé\"".len() as u32);
        let rendered = render(&Diagnostic::error("test", span, "here"), "main.wzi", LINE).unwrap();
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
        )
        .unwrap();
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
        )
        .unwrap();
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
            let rendered =
                render(&Diagnostic::error("probe", span, "boom"), "f.wzi", source).unwrap();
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
            )
            .unwrap();
        }
    }

    /// A caret lands under the thing it points at, on a terminal.
    ///
    /// Padding was counted in characters, so a line of four CJK ideographs (
    /// two columns each) put the caret four columns to the left of what it
    /// pointed at.
    #[test]
    fn a_caret_is_padded_in_columns() {
        let line = "let s = \"漢字漢字\" ; ok";
        let semi = line.find(';').expect("the semicolon") as u32;
        let rendered = render(
            &Diagnostic::error("test", Span::new(semi, semi + 1), "here"),
            "main.wzi",
            line,
        )
        .unwrap();
        let source_line = rendered.lines().nth(2).expect("the source line");
        let caret_line = rendered.lines().nth(3).expect("the caret line");
        // Columns before the mark, which is not the byte offset of it: the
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
