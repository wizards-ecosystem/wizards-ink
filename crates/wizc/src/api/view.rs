use crate::check::Checked;
use crate::compiler_control::materialize::{
    Budget, RetirementPermit, admit_aggregate_owner, admit_collection_growth, copy_owned_text,
    retire_collection, retire_owned_text, text_eq,
};
use crate::compiler_control::{CompilerError, CompilerRequest, diagnostics};
use crate::diagnostics::Diagnostic;
use crate::project::{self, ModuleData};

use super::positions::{Columns, Index, SourcePositions};
use super::{At, FileDiagnostic};

/// Borrowed sources and tables from one published or prepared program.
#[derive(Clone, Copy, Debug)]
pub struct ProgramView<'modules> {
    pub(super) modules: &'modules [ModuleData],
    pub(super) checked: &'modules Checked,
    pub(super) indices: Option<&'modules super::positions::ProgramIndices>,
}

impl<'modules> ProgramView<'modules> {
    pub(super) fn new(modules: &'modules [ModuleData], checked: &'modules Checked) -> Self {
        Self {
            modules,
            checked,
            indices: None,
        }
    }

    pub(super) fn indexed(
        modules: &'modules [ModuleData],
        checked: &'modules Checked,
        indices: &'modules super::positions::ProgramIndices,
    ) -> Self {
        Self {
            modules,
            checked,
            indices: Some(indices),
        }
    }

    pub(super) fn module_index(&self, id: crate::check::types::ModuleId) -> Option<usize> {
        let index = id.0 as usize;
        index
            .checked_sub(crate::check::world::STD_MODULES)
            .filter(|index| *index < self.modules.len())
    }

    pub fn modules(self) -> impl ExactSizeIterator<Item = &'modules ModuleData> {
        self.modules.iter()
    }

    pub fn checked(self) -> &'modules Checked {
        self.checked
    }

    pub fn index_of(self, file: &str) -> Result<Option<usize>, CompilerError> {
        super::publish_unbounded(|request| self.index_of_with_request(request, file))
    }

    pub fn index_of_with_request(
        self,
        request: &CompilerRequest,
        file: &str,
    ) -> Result<Option<usize>, CompilerError> {
        let meter = request.control();
        if let Some(indices) = self.indices {
            indices.validate(meter, self.checked)?;
        }
        let key = project::file_key_with_request(request, file)?;
        for (index, module) in self.modules().enumerate() {
            meter.work(1)?;
            if module.is_standard() {
                continue;
            }
            let matches = if let Some(indices) = self.indices {
                let admitted = indices
                    .get(index)
                    .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
                admitted.validate_file(meter, module)?;
                text_eq(meter, &admitted.file, &key)? || text_eq(meter, &module.name, file)?
            } else {
                let candidate = project::file_key_with_request(request, &module.path)?;
                let matches =
                    text_eq(meter, &candidate, &key)? || text_eq(meter, &module.name, file)?;
                retire_owned_text(meter, candidate)?;
                matches
            };
            if matches {
                retire_owned_text(meter, key)?;
                return Ok(Some(index));
            }
        }
        retire_owned_text(meter, key)?;
        meter.poll()?;
        Ok(None)
    }

    pub fn source(self, file: &str) -> Result<Option<&'modules str>, CompilerError> {
        super::publish_unbounded(|request| self.source_with_request(request, file))
    }

    pub fn source_with_request(
        self,
        request: &CompilerRequest,
        file: &str,
    ) -> Result<Option<&'modules str>, CompilerError> {
        let Some(index) = self.index_of_with_request(request, file)? else {
            return Ok(None);
        };
        request.work(1)?;
        Ok(Some(self.modules[index].source.as_str()))
    }

    pub fn files(self) -> Result<Vec<String>, CompilerError> {
        super::publish_unbounded(|request| self.files_with_request(request))
    }

    pub fn files_with_request(
        self,
        request: &CompilerRequest,
    ) -> Result<Vec<String>, CompilerError> {
        let meter = request.control();
        meter.work(1)?;
        let mut files = Vec::new();
        let mut capacity = 0;
        for module in self.modules() {
            meter.work(1)?;
            if module.is_standard() {
                continue;
            }
            let required = files
                .len()
                .checked_add(1)
                .ok_or_else(|| meter.overflow_error())?;
            admit_collection_growth(meter, capacity, required)?;
            request.reserve_vec(&mut files, &mut capacity, required)?;
            let slot = RetirementPermit::new(meter, 1)?;
            let path = copy_owned_text(meter, &module.path)?;
            files.push(slot.create(|| path).into_inner());
        }
        meter.poll()?;
        Ok(files)
    }

    pub fn positions_with_request<'request>(
        self,
        request: &'request CompilerRequest,
        file: &str,
    ) -> Result<Option<SourcePositions<'request>>, CompilerError> {
        let meter = request.control();
        meter.work(1)?;
        let key = project::file_key_with_budget(meter, file)?;
        for module in self.modules() {
            meter.work(1)?;
            if module.is_standard() {
                continue;
            }
            let candidate = project::file_key_with_budget(meter, &module.path)?;
            let matches = text_eq(meter, &candidate, &key)? || text_eq(meter, &module.name, file)?;
            retire_owned_text(meter, candidate)?;
            if matches {
                retire_owned_text(meter, key)?;
                return SourcePositions::new(request, &module.source).map(Some);
            }
        }
        retire_owned_text(meter, key)?;
        meter.poll()?;
        Ok(None)
    }

    pub fn at_utf16(self, file: &str, offset: u32) -> Result<Option<At>, CompilerError> {
        self.with_positions(file, |positions| positions.utf16_at(offset))
    }

    pub(super) fn with_positions<T>(
        self,
        file: &str,
        ask: impl FnOnce(&SourcePositions<'_>) -> Result<Option<T>, CompilerError>,
    ) -> Result<Option<T>, CompilerError> {
        super::publish_unbounded(|request| {
            let Some(positions) = self.positions_with_request(request, file)? else {
                return Ok(None);
            };
            let result = ask(&positions);
            positions.retire_with_request(request)?;
            result
        })
    }

    pub(super) fn validate_snapshot(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        if let Some(indices) = self.indices {
            indices.validate_snapshot(request.control(), self.modules, self.checked)?;
        }
        Ok(())
    }

    pub fn diagnostics(self) -> Result<Vec<FileDiagnostic>, CompilerError> {
        super::publish_unbounded(|request| self.diagnostics_with_request(request))
    }

    pub fn diagnostics_with_request(
        self,
        request: &CompilerRequest,
    ) -> Result<Vec<FileDiagnostic>, CompilerError> {
        self.validate_snapshot(request)?;
        let meter = request.control();
        meter.work(1)?;
        if self.modules.len() > self.checked.module_tables.len() {
            return Err(meter.stop_error(CompilerError::Invalidated));
        }
        let mut all = Vec::new();
        let mut capacity = 0;
        for (index, module) in self.modules().enumerate() {
            meter.work(1)?;
            let found = module.syntax_diagnostics_with_budget(meter)?;
            let semantic = &self.checked.module_tables[index].diagnostics;
            let from = all.len();
            let required = from
                .checked_add(found.len())
                .and_then(|length| length.checked_add(semantic.len()))
                .ok_or_else(|| meter.overflow_error())?;
            admit_collection_growth(meter, capacity, required)?;
            request.reserve_vec(&mut all, &mut capacity, required)?;
            let owned_lines = match self.indices {
                Some(_) => None,
                None => Some(Index::new(meter, &module.source)?),
            };
            meter.work(1)?;
            let lines = match self.indices {
                Some(indices) => {
                    &indices
                        .get(index)
                        .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?
                        .positions
                }
                None => owned_lines
                    .as_ref()
                    .expect("a standalone projection owns its index"),
            };
            let found_has_shell = !found.is_empty();
            retire_collection(
                meter,
                found.into_iter(),
                found_has_shell,
                |meter, diagnostic| {
                    let slot = RetirementPermit::new(meter, 1)?;
                    let diagnostic = project_diagnostic(meter, lines, &module.path, diagnostic)?;
                    all.push(slot.create(|| diagnostic).into_inner());
                    meter.poll()
                },
            )?;
            for diagnostic in semantic {
                let slot = RetirementPermit::new(meter, 1)?;
                let diagnostic = diagnostics::copy(meter, diagnostic)?;
                let diagnostic = project_diagnostic(meter, lines, &module.path, diagnostic)?;
                all.push(slot.create(|| diagnostic).into_inner());
                meter.poll()?;
            }
            if let Some(lines) = owned_lines {
                lines.retire(meter)?;
            }
            let count = u64::try_from(all.len() - from).map_err(|_| meter.overflow_error())?;
            meter.work(count.checked_mul(2).ok_or_else(|| meter.overflow_error())?)?;
            meter.sort(
                count,
                count.checked_mul(8).ok_or_else(|| meter.overflow_error())?,
            )?;
            all[from..]
                .sort_by_key(|found| (found.diagnostic.span.start, found.diagnostic.span.end));
        }
        meter.poll()?;
        Ok(all)
    }
}

fn project_diagnostic(
    budget: &dyn Budget,
    lines: &Index,
    path: &str,
    diagnostic: Diagnostic,
) -> Result<FileDiagnostic, CompilerError> {
    budget.work(1)?;
    if diagnostic.span.start > diagnostic.span.end {
        return Err(budget.stop_error(CompilerError::Invalidated));
    }
    let start = lines
        .at(budget, diagnostic.span.start, Columns::Scalar)?
        .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
    let end = lines
        .at(budget, diagnostic.span.end, Columns::Scalar)?
        .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
    admit_aggregate_owner(budget)?;
    Ok(FileDiagnostic {
        file: copy_owned_text(budget, path)?,
        start,
        end,
        diagnostic,
    })
}

#[cfg(test)]
mod tests;
