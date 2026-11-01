use crate::compiler_control::materialize::{Budget, text_eq};
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::diagnostics::{Applicability, Diagnostic, EditSelection, apply_selected_with_request};

use super::Session;

#[derive(Debug)]
pub enum MachineFixSource {
    None,
    Changed(String),
    Overlapping,
}

impl Session {
    pub fn machine_fix_source_with_request(
        &self,
        request: &CompilerRequest,
        index: usize,
    ) -> Result<MachineFixSource, CompilerError> {
        request.poll()?;
        let module = self
            .modules
            .get(index)
            .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
        let mut edits = EditSelection::default();
        let frontend_count = module
            .visit_frontend_diagnostics_with_budget(request.control(), |diagnostic| {
                collect_machine_edits(request, &mut edits, diagnostic)
            })?;
        if frontend_count == 0 {
            let table = self
                .checked
                .module_tables()
                .get(index)
                .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
            for diagnostic in &table.diagnostics {
                request.work(1)?;
                collect_machine_edits(request, &mut edits, diagnostic)?;
            }
        }
        if edits.is_empty() {
            request.poll()?;
            return Ok(MachineFixSource::None);
        }
        let Some(source) = apply_selected_with_request(request, &module.source, edits)? else {
            return Ok(MachineFixSource::Overlapping);
        };
        if text_eq(request.control(), &source, &module.source)? {
            charge_owned_text_retirement(request.control(), &source)?;
            drop(source);
            Ok(MachineFixSource::None)
        } else {
            Ok(MachineFixSource::Changed(source))
        }
    }

    pub fn has_machine_fix_with_request(
        &self,
        request: &CompilerRequest,
        index: usize,
    ) -> Result<bool, CompilerError> {
        request.poll()?;
        let module = self
            .modules
            .get(index)
            .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
        let mut found_fix = false;
        let frontend_count = module
            .visit_frontend_diagnostics_with_budget(request.control(), |diagnostic| {
                inspect_machine_edits(request.control(), diagnostic, &mut found_fix)
            })?;
        if frontend_count == 0 {
            let table = self
                .checked
                .module_tables()
                .get(index)
                .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
            for diagnostic in &table.diagnostics {
                request.work(1)?;
                inspect_machine_edits(request.control(), diagnostic, &mut found_fix)?;
            }
        }
        request.poll()?;
        Ok(found_fix)
    }
}

fn collect_machine_edits<'edits>(
    request: &CompilerRequest,
    edits: &mut EditSelection<'edits>,
    diagnostic: &'edits Diagnostic,
) -> Result<(), CompilerError> {
    for fix in &diagnostic.fixits {
        request.work(1)?;
        if fix.applicability != Applicability::MachineApplicable {
            continue;
        }
        for edit in &fix.edits {
            request.work(1)?;
            edits.push(request, edit)?;
        }
    }
    request.poll()
}

fn charge_owned_text_retirement(budget: &dyn Budget, text: &str) -> Result<(), CompilerError> {
    if text.is_empty() {
        Ok(())
    } else {
        budget.work(1)
    }
}

fn inspect_machine_edits(
    budget: &dyn Budget,
    diagnostic: &Diagnostic,
    found: &mut bool,
) -> Result<(), CompilerError> {
    for fix in &diagnostic.fixits {
        budget.work(1)?;
        if fix.applicability == Applicability::MachineApplicable {
            *found = true;
        }
    }
    budget.poll()
}

#[cfg(test)]
mod tests;
