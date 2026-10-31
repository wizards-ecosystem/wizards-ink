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
#[derive(Debug)]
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

#[derive(Debug)]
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

#[derive(Clone, Copy, Debug)]
struct RangeNode {
    span: Span,
    item: u32,
    end: u32,
}

#[derive(Debug)]
pub(super) struct Ranges(Vec<RangeNode>);

impl Ranges {
    fn new(
        meter: &dyn Budget,
        spans: impl ExactSizeIterator<Item = Span>,
        length: u32,
    ) -> Result<Self, CompilerError> {
        use crate::compiler_control::materialize::{admit_collection_growth, reserve_vec, u64_len};
        admit_aggregate_owner(meter)?;
        let mut values = Vec::new();
        let mut capacity = 0;
        admit_collection_growth(meter, 0, spans.len())?;
        reserve_vec(meter, &mut values, &mut capacity, spans.len())?;
        for (item, span) in spans.enumerate() {
            meter.work(1)?;
            if span.start > span.end || span.end > length {
                return Err(meter.stop_error(CompilerError::Invalidated));
            }
            if span.start == span.end {
                continue;
            }
            meter.admit_retirement(5)?;
            meter.nodes(1)?;
            values.push(RangeNode {
                span,
                item: u32::try_from(item).map_err(|_| meter.overflow_error())?,
                end: span.end,
            });
        }
        meter.sort(u64_len(meter, values.len())?, 8)?;
        values.sort_by_key(|node| (node.span.start, node.item));
        fn ends(meter: &dyn Budget, values: &mut [RangeNode]) -> Result<u32, CompilerError> {
            if values.is_empty() {
                return Ok(0);
            }
            meter.work(1)?;
            let middle = values.len() / 2;
            let (left, rest) = values.split_at_mut(middle);
            let (node, right) = rest.split_first_mut().expect("nonempty interval tree");
            node.end = node
                .span
                .end
                .max(ends(meter, left)?)
                .max(ends(meter, right)?);
            Ok(node.end)
        }
        ends(meter, &mut values)?;
        meter.poll()?;
        Ok(Self(values))
    }

    pub(super) fn at(&self, meter: &dyn Budget, offset: u32) -> Result<Option<u32>, CompilerError> {
        fn search(
            meter: &dyn Budget,
            values: &[RangeNode],
            offset: u32,
            best: &mut Option<(u32, u32)>,
        ) -> Result<(), CompilerError> {
            if values.is_empty() {
                return Ok(());
            }
            meter.work(1)?;
            let middle = values.len() / 2;
            let node = values[middle];
            if node.end < offset {
                return Ok(());
            }
            search(meter, &values[..middle], offset, best)?;
            if node.span.start <= offset {
                if offset <= node.span.end {
                    let width = node.span.end - node.span.start;
                    if best.is_none_or(|(item, previous)| {
                        width < previous || (width == previous && node.item > item)
                    }) {
                        *best = Some((node.item, width));
                    }
                }
                search(meter, &values[middle + 1..], offset, best)?;
            }
            Ok(())
        }
        let mut best = None;
        search(meter, &self.0, offset, &mut best)?;
        meter.poll()?;
        Ok(best.map(|(item, _)| item))
    }

    fn retire(&self, meter: &dyn Budget) -> Result<(), CompilerError> {
        use crate::compiler_control::materialize::retire_collection;
        retire_aggregate_owner(meter)?;
        retire_collection(meter, self.0.iter(), self.0.capacity() != 0, |meter, _| {
            meter.work(4)
        })
    }
}

#[derive(Debug)]
pub(super) struct ModuleIndex {
    pub(super) module: crate::project::ModuleData,
    pub(super) file: String,
    pub(super) positions: Index,
    pub(super) expressions: Ranges,
    pub(super) patterns: Ranges,
}

pub(super) fn snapshot_text_eq(
    meter: &dyn Budget,
    left: &str,
    right: &str,
) -> Result<bool, CompilerError> {
    meter.work(1)?;
    if left.len() != right.len() {
        return Ok(false);
    }
    for (left, right) in left.as_bytes().chunks(64).zip(right.as_bytes().chunks(64)) {
        meter.work((left.len() as u64) * 2)?;
        meter.poll()?;
        let difference = left
            .iter()
            .zip(right)
            .fold(0, |difference, (left, right)| difference | (left ^ right));
        if difference != 0 {
            return Ok(false);
        }
    }
    Ok(true)
}

impl ModuleIndex {
    fn matches(
        &self,
        meter: &dyn Budget,
        module: &crate::project::ModuleData,
    ) -> Result<bool, CompilerError> {
        use crate::compiler_control::materialize::text_eq;
        use std::sync::Arc;
        meter.work(4)?;
        Ok(Arc::ptr_eq(&self.module.lowered, &module.lowered)
            && Arc::ptr_eq(&self.module.lexed, &module.lexed)
            && Arc::ptr_eq(&self.module.parsed, &module.parsed)
            && snapshot_text_eq(meter, &self.module.source, &module.source)?
            && text_eq(meter, &self.module.name, &module.name)?
            && text_eq(meter, &self.module.path, &module.path)?
            && self.module.is_standard() == module.is_standard())
    }

    pub(super) fn validate_file(
        &self,
        meter: &dyn Budget,
        module: &crate::project::ModuleData,
    ) -> Result<(), CompilerError> {
        use crate::compiler_control::materialize::text_eq;
        if text_eq(meter, &self.module.path, &module.path)?
            && text_eq(meter, &self.module.name, &module.name)?
            && self.module.is_standard() == module.is_standard()
        {
            Ok(())
        } else {
            Err(meter.stop_error(CompilerError::Invalidated))
        }
    }

    pub(super) fn validate(
        &self,
        meter: &dyn Budget,
        module: &crate::project::ModuleData,
    ) -> Result<(), CompilerError> {
        if self.matches(meter, module)? {
            Ok(())
        } else {
            Err(meter.stop_error(CompilerError::Invalidated))
        }
    }

    pub(super) fn retire(&self, meter: &dyn Budget) -> Result<(), CompilerError> {
        use crate::compiler_control::materialize::retire_text;
        meter.work(9)?;
        retire_aggregate_owner(meter)?;
        retire_text(meter, &self.file)?;
        self.positions.0.charge_retirement_walk(meter)?;
        self.expressions.retire(meter)?;
        self.patterns.retire(meter)
    }
}

#[derive(Debug)]
pub(super) struct ProgramIndices {
    pub(super) values: Vec<std::sync::Arc<ModuleIndex>>,
    checked: std::sync::Weak<crate::check::Checked>,
}

impl ProgramIndices {
    pub(super) fn validate_snapshot(
        &self,
        meter: &dyn Budget,
        modules: &[crate::project::ModuleData],
        checked: &crate::check::Checked,
    ) -> Result<(), CompilerError> {
        self.validate(meter, checked)?;
        meter.work(1)?;
        if self.values.len() != modules.len() {
            return Err(meter.stop_error(CompilerError::Invalidated));
        }
        for (index, module) in self.values.iter().zip(modules) {
            meter.work(1)?;
            index.validate(meter, module)?;
        }
        Ok(())
    }

    pub(super) fn validate(
        &self,
        meter: &dyn Budget,
        checked: &crate::check::Checked,
    ) -> Result<(), CompilerError> {
        meter.work(1)?;
        if std::ptr::eq(self.checked.as_ptr(), checked) {
            Ok(())
        } else {
            Err(meter.stop_error(CompilerError::Invalidated))
        }
    }
    pub(super) fn prepare_retirement(&self, meter: &dyn Budget) -> Result<(), CompilerError> {
        use crate::compiler_control::materialize::retire_collection;
        meter.work(3)?;
        retire_collection(
            meter,
            self.values.iter(),
            self.values.capacity() != 0,
            |meter, index| {
                meter.work(1)?;
                index.retire(meter)
            },
        )
    }

    pub(super) fn get(&self, index: usize) -> Option<&std::sync::Arc<ModuleIndex>> {
        self.values.get(index)
    }
}

pub(super) fn module_indices(
    meter: &dyn Budget,
    modules: &[crate::project::ModuleData],
    previous: &[std::sync::Arc<ModuleIndex>],
    checked: &std::sync::Arc<crate::check::Checked>,
) -> Result<ProgramIndices, CompilerError> {
    use crate::compiler_control::materialize::{push_prepared, reserve_vec};
    use std::sync::Arc;
    admit_aggregate_owner(meter)?;
    if !modules.is_empty() {
        meter.admit_retirement(1)?;
    }
    let mut indices = Vec::new();
    let mut capacity = 0;
    reserve_vec(meter, &mut indices, &mut capacity, modules.len())?;
    for (index, module) in modules.iter().enumerate() {
        let reused = match previous.get(index) {
            Some(old) => old.matches(meter, module)?,
            None => false,
        };
        let prepared = if reused {
            meter.admit_retirement(2)?;
            Arc::clone(&previous[index])
        } else {
            meter.admit_retirement(9)?;
            let owned = module.copy_with_meter(meter)?;
            let file = crate::project::file_key_with_budget(meter, &module.path)?;
            let positions = Index::new(meter, &module.source)?;
            // Derived source has no position in the file, so nothing indexes it.
            let ast = module.ast();
            let placed = |span: Span| match &ast.derived {
                Some(derived) if span.start >= derived.text.start => Span::new(0, 0),
                _ => span,
            };
            let expressions = Ranges::new(
                meter,
                ast.exprs.iter().map(|expr| placed(expr.span)),
                u32::try_from(module.source.len()).map_err(|_| meter.overflow_error())?,
            )?;
            let patterns = Ranges::new(
                meter,
                ast.pats.iter().map(|pat| placed(pat.span)),
                u32::try_from(module.source.len()).map_err(|_| meter.overflow_error())?,
            )?;
            admit_aggregate_owner(meter)?;
            meter.admit_retirement(2)?;
            Arc::new(ModuleIndex {
                module: owned,
                file,
                positions,
                expressions,
                patterns,
            })
        };
        push_prepared(meter, &mut indices, &mut capacity, prepared)?;
    }
    meter.poll()?;
    meter.admit_retirement(2)?;
    Ok(ProgramIndices {
        values: indices,
        checked: std::sync::Arc::downgrade(checked),
    })
}
