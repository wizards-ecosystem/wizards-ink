pub(super) use crate::diagnostics::PositionColumns as Columns;

use std::sync::Arc;

use crate::check::Checked;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    admit_aggregate_owner, admit_collection_growth, push_after_shell_admitted, reserve_vec,
    retire_aggregate_owner, retire_collection, retire_text, text_eq, u64_len,
};
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::diagnostics::{SourceIndex, SourcePosition};
use crate::project::{self, ModuleData};
use crate::span::Span;

use super::At;

/// Source coordinates prepared and projected under one compiler request.
#[must_use = "retire source positions with retire_with_request before publishing the request"]
#[derive(Debug)]
pub struct SourcePositions<'request> {
    request: &'request CompilerRequest,
    index: Index,
}

impl<'request> SourcePositions<'request> {
    pub(super) fn new(
        request: &'request CompilerRequest,
        source: &str,
    ) -> Result<Self, CompilerError> {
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
    pub(super) fn new(budget: &dyn Budget, source: &str) -> Result<Self, CompilerError> {
        SourceIndex::new(budget, source).map(Self)
    }

    pub(super) fn at(
        &self,
        budget: &dyn Budget,
        offset: u32,
        columns: Columns,
    ) -> Result<Option<At>, CompilerError> {
        self.0
            .at(budget, offset, columns)
            .map(|position| position.map(at))
    }

    pub(super) fn retire(self, budget: &dyn Budget) -> Result<(), CompilerError> {
        self.0.charge_retirement_walk(budget)?;
        drop(self);
        Ok(())
    }

    fn offset(
        &self,
        budget: &dyn Budget,
        line: u32,
        column: u32,
        columns: Columns,
    ) -> Result<Option<u32>, CompilerError> {
        self.0.offset(budget, line, column, columns)
    }
}

#[derive(Clone, Copy, Debug)]
struct RangeNode {
    span: Span,
    item: u32,
    end: u32,
}

#[derive(Debug)]
pub(super) struct Ranges(Vec<RangeNode>);

impl Ranges {
    pub(super) fn at(
        &self,
        budget: &dyn Budget,
        offset: u32,
    ) -> Result<Option<u32>, CompilerError> {
        fn search(
            budget: &dyn Budget,
            values: &[RangeNode],
            offset: u32,
            best: &mut Option<(u32, u32)>,
        ) -> Result<(), CompilerError> {
            if values.is_empty() {
                return Ok(());
            }
            budget.work(1)?;
            let middle = values.len() / 2;
            let node = values[middle];
            if node.end < offset {
                return Ok(());
            }
            search(budget, &values[..middle], offset, best)?;
            if node.span.start <= offset {
                if offset <= node.span.end {
                    let width = node.span.end - node.span.start;
                    if best.is_none_or(|(item, previous)| {
                        width < previous || (width == previous && node.item > item)
                    }) {
                        *best = Some((node.item, width));
                    }
                }
                search(budget, &values[middle + 1..], offset, best)?;
            }
            Ok(())
        }
        let mut best = None;
        search(budget, &self.0, offset, &mut best)?;
        budget.poll()?;
        Ok(best.map(|(item, _)| item))
    }

    fn new(
        budget: &dyn Budget,
        spans: impl ExactSizeIterator<Item = Span>,
        length: u32,
    ) -> Result<Self, CompilerError> {
        admit_aggregate_owner(budget)?;
        let mut values = Vec::new();
        let mut capacity = 0;
        admit_collection_growth(budget, 0, spans.len())?;
        reserve_vec(budget, &mut values, &mut capacity, spans.len())?;
        for (item, span) in spans.enumerate() {
            budget.work(1)?;
            if span.start > span.end || span.end > length {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
            if span.start == span.end {
                continue;
            }
            budget.admit_retirement(5)?;
            budget.nodes(1)?;
            values.push(RangeNode {
                span,
                item: u32::try_from(item).map_err(|_| budget.overflow_error())?,
                end: span.end,
            });
        }
        budget.sort(u64_len(budget, values.len())?, 8)?;
        values.sort_by_key(|node| (node.span.start, node.item));
        fill_interval_ends(budget, &mut values)?;
        budget.poll()?;
        Ok(Self(values))
    }

    fn retire(&self, budget: &dyn Budget) -> Result<(), CompilerError> {
        retire_aggregate_owner(budget)?;
        retire_collection(
            budget,
            self.0.iter(),
            self.0.capacity() != 0,
            |budget, _| budget.work(4),
        )
    }
}

#[derive(Debug)]
pub(super) struct ModuleIndex {
    pub(super) module: ModuleData,
    pub(super) file: String,
    pub(super) positions: Index,
    pub(super) expressions: Ranges,
    pub(super) patterns: Ranges,
}

impl ModuleIndex {
    fn new(budget: &dyn Budget, module: &ModuleData) -> Result<Self, CompilerError> {
        budget.admit_retirement(9)?;
        let owned = module.copy_in(budget)?;
        let file = project::file_key_in(budget, &module.path)?;
        let positions = Index::new(budget, &module.source)?;
        // Derived source has no position in the file, so nothing indexes it.
        let ast = module.ast();
        let placed = |span: Span| match &ast.derived {
            Some(derived) if span.start >= derived.text.start => Span::new(0, 0),
            _ => span,
        };
        let expressions = Ranges::new(
            budget,
            ast.exprs.iter().map(|expr| placed(expr.span)),
            u32::try_from(module.source.len()).map_err(|_| budget.overflow_error())?,
        )?;
        let patterns = Ranges::new(
            budget,
            ast.pats.iter().map(|pat| placed(pat.span)),
            u32::try_from(module.source.len()).map_err(|_| budget.overflow_error())?,
        )?;
        admit_aggregate_owner(budget)?;
        budget.admit_retirement(2)?;
        Ok(Self {
            module: owned,
            file,
            positions,
            expressions,
            patterns,
        })
    }

    pub(super) fn validate_file(
        &self,
        budget: &dyn Budget,
        module: &ModuleData,
    ) -> Result<(), CompilerError> {
        if text_eq(budget, &self.module.path, &module.path)?
            && text_eq(budget, &self.module.name, &module.name)?
            && self.module.is_standard() == module.is_standard()
        {
            Ok(())
        } else {
            Err(budget.stop_error(CompilerError::Invalidated))
        }
    }

    pub(super) fn validate(
        &self,
        budget: &dyn Budget,
        module: &ModuleData,
    ) -> Result<(), CompilerError> {
        if self.matches(budget, module)? {
            Ok(())
        } else {
            Err(budget.stop_error(CompilerError::Invalidated))
        }
    }

    pub(super) fn retire(&self, budget: &dyn Budget) -> Result<(), CompilerError> {
        budget.work(9)?;
        retire_aggregate_owner(budget)?;
        retire_text(budget, &self.file)?;
        self.positions.0.charge_retirement_walk(budget)?;
        self.expressions.retire(budget)?;
        self.patterns.retire(budget)
    }

    fn matches(&self, budget: &dyn Budget, module: &ModuleData) -> Result<bool, CompilerError> {
        budget.work(4)?;
        Ok(Arc::ptr_eq(&self.module.lowered, &module.lowered)
            && Arc::ptr_eq(&self.module.lexed, &module.lexed)
            && Arc::ptr_eq(&self.module.parsed, &module.parsed)
            && snapshot_text_eq(budget, &self.module.source, &module.source)?
            && text_eq(budget, &self.module.name, &module.name)?
            && text_eq(budget, &self.module.path, &module.path)?
            && self.module.is_standard() == module.is_standard())
    }
}

#[derive(Debug)]
pub(super) struct ProgramIndices {
    pub(super) values: Vec<Arc<ModuleIndex>>,
    checked: std::sync::Weak<Checked>,
}

impl ProgramIndices {
    pub(super) fn new(
        budget: &dyn Budget,
        modules: &[ModuleData],
        previous: &[Arc<ModuleIndex>],
        checked: &Arc<Checked>,
    ) -> Result<Self, CompilerError> {
        admit_aggregate_owner(budget)?;
        if !modules.is_empty() {
            budget.admit_retirement(1)?;
        }
        let mut indices = Vec::new();
        let mut capacity = 0;
        reserve_vec(budget, &mut indices, &mut capacity, modules.len())?;
        for (index, module) in modules.iter().enumerate() {
            let reused = match previous.get(index) {
                Some(old) => old.matches(budget, module)?,
                None => false,
            };
            let prepared = if reused {
                budget.admit_retirement(2)?;
                Arc::clone(&previous[index])
            } else {
                Arc::new(ModuleIndex::new(budget, module)?)
            };
            push_after_shell_admitted(budget, &mut indices, &mut capacity, prepared)?;
        }
        budget.poll()?;
        budget.admit_retirement(2)?;
        Ok(Self {
            values: indices,
            checked: Arc::downgrade(checked),
        })
    }

    pub(super) fn validate_snapshot(
        &self,
        budget: &dyn Budget,
        modules: &[ModuleData],
        checked: &Checked,
    ) -> Result<(), CompilerError> {
        self.validate(budget, checked)?;
        budget.work(1)?;
        if self.values.len() != modules.len() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        for (index, module) in self.values.iter().zip(modules) {
            budget.work(1)?;
            index.validate(budget, module)?;
        }
        Ok(())
    }

    pub(super) fn validate(
        &self,
        budget: &dyn Budget,
        checked: &Checked,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        if std::ptr::eq(self.checked.as_ptr(), checked) {
            Ok(())
        } else {
            Err(budget.stop_error(CompilerError::Invalidated))
        }
    }
    pub(super) fn prepare_retirement(&self, budget: &dyn Budget) -> Result<(), CompilerError> {
        budget.work(3)?;
        retire_collection(
            budget,
            self.values.iter(),
            self.values.capacity() != 0,
            |budget, index| {
                budget.work(1)?;
                index.retire(budget)
            },
        )
    }

    pub(super) fn get(&self, index: usize) -> Option<&Arc<ModuleIndex>> {
        self.values.get(index)
    }
}

pub(super) fn snapshot_text_eq(
    budget: &dyn Budget,
    left: &str,
    right: &str,
) -> Result<bool, CompilerError> {
    budget.work(1)?;
    if left.len() != right.len() {
        return Ok(false);
    }
    for (left, right) in left.as_bytes().chunks(64).zip(right.as_bytes().chunks(64)) {
        budget.work((left.len() as u64) * 2)?;
        budget.poll()?;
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

fn at(position: SourcePosition) -> At {
    At {
        line: position.line,
        column: position.column,
    }
}

fn fill_interval_ends(budget: &dyn Budget, values: &mut [RangeNode]) -> Result<u32, CompilerError> {
    if values.is_empty() {
        return Ok(0);
    }
    budget.work(1)?;
    let middle = values.len() / 2;
    let (left, rest) = values.split_at_mut(middle);
    let (node, right) = rest.split_first_mut().expect("nonempty interval tree");
    node.end = node
        .span
        .end
        .max(fill_interval_ends(budget, left)?)
        .max(fill_interval_ends(budget, right)?);
    Ok(node.end)
}

#[cfg(test)]
mod tests;
