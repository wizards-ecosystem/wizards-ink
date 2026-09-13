use super::At;
use crate::compiler_control::materialize::{Budget, admit_aggregate_owner, retire_aggregate_owner};
use crate::compiler_control::{CompilerError, CompilerRequest};
pub(super) use crate::diagnostics::PositionColumns as Columns;
use crate::diagnostics::{SourceIndex, SourcePosition};
use crate::span::Span;

/// Source coordinates prepared and projected under one compiler request.
///
/// Call [`SourcePositions::retire_with_request`] after the last projection and
/// before publishing the request that created this handle.
#[must_use = "retire source positions with retire_with_request before publishing the request"]
pub struct SourcePositions<'r> {
    request: &'r CompilerRequest,
    index: Index,
}

impl<'r> SourcePositions<'r> {
    pub(super) fn new(request: &'r CompilerRequest, source: &str) -> Result<Self, CompilerError> {
        let meter = request.control();
        let index = Index::new(meter, source)?;
        admit_aggregate_owner(meter)?;
        Ok(Self { request, index })
    }

    pub fn utf16_span(&self, span: Span) -> Result<(At, At), CompilerError> {
        self.span(span, Columns::Utf16)
    }

    pub fn utf16_offset(&self, line: u32, column: u32) -> Result<Option<u32>, CompilerError> {
        self.index
            .offset(self.request.control(), line, column, Columns::Utf16)
    }

    pub fn utf16_at(&self, offset: u32) -> Result<Option<At>, CompilerError> {
        self.index
            .at(self.request.control(), offset, Columns::Utf16)
    }

    pub fn scalar_offset(&self, line: u32, column: u32) -> Result<Option<u32>, CompilerError> {
        self.index
            .offset(self.request.control(), line, column, Columns::Scalar)
    }

    pub fn scalar_at(&self, offset: u32) -> Result<Option<At>, CompilerError> {
        self.index
            .at(self.request.control(), offset, Columns::Scalar)
    }

    pub(super) fn scalar_span(&self, span: Span) -> Result<(At, At), CompilerError> {
        self.span(span, Columns::Scalar)
    }

    /// Retires this handle through the request that created it.
    pub fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        if !std::ptr::eq(self.request, request) {
            return Err(self.request.fail(CompilerError::Invalidated));
        }
        let meter = request.control();
        retire_aggregate_owner(meter)?;
        self.index.retire(meter)
    }

    fn span(&self, span: Span, columns: Columns) -> Result<(At, At), CompilerError> {
        let meter = self.request.control();
        meter.work(1)?;
        if span.start > span.end {
            return Err(meter.stop_error(CompilerError::Invalidated));
        }
        let start = self
            .index
            .at(meter, span.start, columns)?
            .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
        let end = self
            .index
            .at(meter, span.end, columns)?
            .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
        meter.poll()?;
        Ok((start, end))
    }
}

pub(super) struct Index(SourceIndex);

impl Index {
    pub(super) fn new(meter: &dyn Budget, source: &str) -> Result<Self, CompilerError> {
        SourceIndex::new(meter, source).map(Self)
    }

    pub(super) fn at(
        &self,
        meter: &dyn Budget,
        offset: u32,
        columns: Columns,
    ) -> Result<Option<At>, CompilerError> {
        self.0
            .at(meter, offset, columns)
            .map(|position| position.map(at))
    }

    fn offset(
        &self,
        meter: &dyn Budget,
        line: u32,
        column: u32,
        columns: Columns,
    ) -> Result<Option<u32>, CompilerError> {
        self.0.offset(meter, line, column, columns)
    }

    pub(super) fn retire(self, meter: &dyn Budget) -> Result<(), CompilerError> {
        self.0.charge_retirement_walk(meter)?;
        drop(self);
        Ok(())
    }
}

fn at(position: SourcePosition) -> At {
    At {
        line: position.line,
        column: position.column,
    }
}

#[cfg(test)]
mod tests;
