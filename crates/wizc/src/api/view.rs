use line_index::{LineIndex, TextSize};

use super::positions::{Columns, Index, SourcePositions};
use super::{At, FileDiagnostic, at, inside};
use crate::check::Checked;
use crate::compiler_control::materialize::{Budget, copy_text, text_eq};
use crate::compiler_control::{CompilerError, CompilerRequest, diagnostics};
use crate::diagnostics::Diagnostic;
use crate::project::{self, ModuleData};

/// Borrowed sources and tables from one published or prepared program.
#[derive(Clone, Copy)]
pub struct ProgramView<'a> {
    modules: &'a [ModuleData],
    checked: &'a Checked,
}

impl<'a> ProgramView<'a> {
    pub(super) fn new(modules: &'a [ModuleData], checked: &'a Checked) -> Self {
        Self { modules, checked }
    }

    pub fn modules(self) -> impl ExactSizeIterator<Item = &'a ModuleData> {
        self.modules.iter()
    }

    pub fn checked(self) -> &'a Checked {
        self.checked
    }

    pub fn index_of(self, file: &str) -> Option<usize> {
        self.modules()
            .position(|m| !m.is_prelude() && (project::same_file(&m.path, file) || m.name == file))
    }

    pub fn source(self, file: &str) -> Option<&'a str> {
        let index = self.index_of(file)?;
        Some(self.modules[index].source.as_str())
    }

    pub fn files(self) -> Vec<String> {
        self.modules()
            .filter(|m| !m.is_prelude())
            .map(|m| m.path.clone())
            .collect()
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
            if module.is_prelude() {
                continue;
            }
            let required = files
                .len()
                .checked_add(1)
                .ok_or_else(|| meter.overflow_error())?;
            request.reserve_vec(&mut files, &mut capacity, required)?;
            let path = copy_text(meter, &module.path)?;
            meter.work(1)?;
            files.push(path);
        }
        meter.poll()?;
        Ok(files)
    }

    pub fn positions_with_request<'r>(
        self,
        request: &'r CompilerRequest,
        file: &str,
    ) -> Result<Option<SourcePositions<'r>>, CompilerError> {
        let meter = request.control();
        meter.work(1)?;
        let key = project::file_key_with_budget(meter, file)?;
        for module in self.modules() {
            meter.work(1)?;
            if module.is_prelude() {
                continue;
            }
            let candidate = project::file_key_with_budget(meter, &module.path)?;
            if text_eq(meter, &candidate, &key)? || text_eq(meter, &module.name, file)? {
                return SourcePositions::new(request, &module.source).map(Some);
            }
        }
        meter.poll()?;
        Ok(None)
    }

    pub fn at_utf16(self, file: &str, offset: u32) -> Option<At> {
        let source = self.source(file)?;
        inside(source, offset)?;
        let lines = LineIndex::new(source);
        let wide = lines.to_wide(
            line_index::WideEncoding::Utf16,
            lines.line_col(TextSize::new(offset)),
        )?;
        Some(At {
            line: wide.line,
            column: wide.col,
        })
    }

    pub fn diagnostics(self) -> Vec<FileDiagnostic> {
        let mut all = Vec::new();
        for (index, module) in self.modules().enumerate() {
            let mut found = module.syntax_diagnostics();
            found.extend(
                self.checked.module_tables[index]
                    .diagnostics
                    .iter()
                    .cloned(),
            );
            found.sort_by_key(|d| (d.span.start, d.span.end));
            let lines = LineIndex::new(&module.source);
            for diagnostic in found {
                all.push(FileDiagnostic {
                    file: module.path.clone(),
                    start: at(&lines, diagnostic.span.start),
                    end: at(&lines, diagnostic.span.end),
                    diagnostic,
                });
            }
        }
        all
    }

    pub fn diagnostics_with_request(
        self,
        request: &CompilerRequest,
    ) -> Result<Vec<FileDiagnostic>, CompilerError> {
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
            request.reserve_vec(&mut all, &mut capacity, required)?;
            let lines = Index::new(meter, &module.source)?;
            for diagnostic in found {
                meter.work(1)?;
                all.push(project_diagnostic(meter, &lines, &module.path, diagnostic)?);
            }
            for diagnostic in semantic {
                meter.work(1)?;
                let diagnostic = diagnostics::copy(meter, diagnostic)?;
                all.push(project_diagnostic(meter, &lines, &module.path, diagnostic)?);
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
    meter: &dyn Budget,
    lines: &Index,
    path: &str,
    diagnostic: Diagnostic,
) -> Result<FileDiagnostic, CompilerError> {
    meter.work(1)?;
    if diagnostic.span.start > diagnostic.span.end {
        return Err(meter.stop_error(CompilerError::Invalidated));
    }
    let start = lines
        .at(meter, diagnostic.span.start, Columns::Scalar)?
        .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
    let end = lines
        .at(meter, diagnostic.span.end, Columns::Scalar)?
        .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
    meter.nodes(1)?;
    meter.work(1)?;
    Ok(FileDiagnostic {
        file: copy_text(meter, path)?,
        start,
        end,
        diagnostic,
    })
}

#[cfg(test)]
mod tests;
