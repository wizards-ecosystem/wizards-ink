use super::At;
use crate::compiler_control::materialize::{Budget, reserve_vec};
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::db::phase::scan;
use crate::span::Span;

/// Source coordinates prepared and projected under one compiler request.
pub struct SourcePositions<'r> {
    request: &'r CompilerRequest,
    index: Index,
}

impl<'r> SourcePositions<'r> {
    pub(super) fn new(request: &'r CompilerRequest, source: &str) -> Result<Self, CompilerError> {
        let meter = request.control();
        meter.work(1)?;
        meter.nodes(1)?;
        Ok(Self {
            request,
            index: Index::new(meter, source)?,
        })
    }

    pub fn utf16_span(&self, span: Span) -> Result<(At, At), CompilerError> {
        let meter = self.request.control();
        meter.work(1)?;
        if span.start > span.end {
            return Err(meter.stop_error(CompilerError::Invalidated));
        }
        let start = self
            .index
            .at(meter, span.start, Columns::Utf16)?
            .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
        let end = self
            .index
            .at(meter, span.end, Columns::Utf16)?
            .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
        meter.poll()?;
        Ok((start, end))
    }
}

#[derive(Clone, Copy)]
pub(super) enum Columns {
    Scalar,
    Utf16,
}

struct Wide {
    start: u32,
    end: u32,
    excess_utf16: u32,
    excess_scalar: u32,
}

impl Wide {
    fn excess(&self, columns: Columns) -> u32 {
        match columns {
            Columns::Scalar => self.excess_scalar,
            Columns::Utf16 => self.excess_utf16,
        }
    }
}

pub(super) struct Index {
    length: u32,
    newlines: Vec<u32>,
    wide: Vec<Wide>,
}

impl Index {
    pub(super) fn new(meter: &dyn Budget, source: &str) -> Result<Self, CompilerError> {
        meter.work(1)?;
        meter.nodes(1)?;
        let length = u32::try_from(source.len()).map_err(|_| meter.overflow_error())?;
        let mut newlines = Vec::new();
        let mut newline_capacity = 0;
        let mut wide = Vec::new();
        let mut wide_capacity = 0;
        let mut excess_utf16 = 0;
        let mut excess_scalar = 0;
        let mut offset = 0;
        while let Some(character) = scan::character(meter, source, offset)? {
            let start = offset as u32;
            offset += character.len_utf8();
            let end = offset as u32;
            if character == '\n' {
                push(meter, &mut newlines, &mut newline_capacity, end)?;
            } else if !character.is_ascii() {
                excess_utf16 += character.len_utf8() as u32 - character.len_utf16() as u32;
                excess_scalar += character.len_utf8() as u32 - 1;
                meter.nodes(1)?;
                push(
                    meter,
                    &mut wide,
                    &mut wide_capacity,
                    Wide {
                        start,
                        end,
                        excess_utf16,
                        excess_scalar,
                    },
                )?;
            }
        }
        meter.poll()?;
        Ok(Self {
            length,
            newlines,
            wide,
        })
    }

    pub(super) fn at(
        &self,
        meter: &dyn Budget,
        offset: u32,
        columns: Columns,
    ) -> Result<Option<At>, CompilerError> {
        meter.work(1)?;
        if offset > self.length {
            return Ok(None);
        }
        let line = partition(meter, &self.newlines, |start| *start <= offset)?;
        let start = line.checked_sub(1).map_or(0, |index| self.newlines[index]);
        let before = partition(meter, &self.wide, |character| character.end <= offset)?;
        if let Some(character) = self.wide.get(before) {
            meter.work(1)?;
            if character.start < offset {
                return Ok(None);
            }
        }
        let line_before = partition(meter, &self.wide[..before], |character| {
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
        Ok(Some(At { line, column }))
    }
}

fn push<T>(
    meter: &dyn Budget,
    values: &mut Vec<T>,
    capacity: &mut u64,
    value: T,
) -> Result<(), CompilerError> {
    meter.work(1)?;
    let required = values
        .len()
        .checked_add(1)
        .ok_or_else(|| meter.overflow_error())?;
    reserve_vec(meter, values, capacity, required)?;
    values.push(value);
    Ok(())
}

fn partition<T>(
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

#[cfg(test)]
mod tests;
