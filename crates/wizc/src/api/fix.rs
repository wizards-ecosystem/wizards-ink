use crate::admission::MeteredVec;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::diagnostics;
use crate::compiler_control::materialize::{retire_owned_text, text_eq};
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::diagnostics::{
    Applicability, Diagnostic, EditSelection, Severity, apply_selected_with_request,
};
use crate::project::ModuleData;

use super::Session;

#[derive(Debug)]
pub(super) enum MachineFixSource {
    None,
    Changed(String),
    Overlapping,
}

impl Session {
    pub(super) fn machine_fix_source_with_request(
        &self,
        request: &CompilerRequest,
        index: usize,
    ) -> Result<MachineFixSource, CompilerError> {
        request.poll()?;
        let mut edits = EditSelection::default();
        let module = self.visit_fixable_diagnostics(request, index, |diagnostic| {
            collect_machine_edits(request, &mut edits, diagnostic)
        })?;
        if edits.is_empty() {
            request.poll()?;
            return Ok(MachineFixSource::None);
        }
        let Some(source) = apply_selected_with_request(request, &module.source, edits)? else {
            return Ok(MachineFixSource::Overlapping);
        };
        if text_eq(request.control(), &source, &module.source)? {
            retire_owned_text(request.control(), source)?;
            Ok(MachineFixSource::None)
        } else {
            Ok(MachineFixSource::Changed(source))
        }
    }

    pub(super) fn has_machine_fix_with_request(
        &self,
        request: &CompilerRequest,
        index: usize,
    ) -> Result<bool, CompilerError> {
        request.poll()?;
        let mut found_fix = false;
        self.visit_fixable_diagnostics(request, index, |diagnostic| {
            inspect_machine_edits(request.control(), diagnostic, &mut found_fix)
        })?;
        request.poll()?;
        Ok(found_fix)
    }

    /// What `fix` would change in a module: its machine-applicable fixes, and the names the canonical-name pass
    /// renames.
    pub(super) fn fixable_diagnostics_with_request(
        &self,
        request: &CompilerRequest,
        index: usize,
    ) -> Result<MeteredVec<Diagnostic>, CompilerError> {
        let mut found = MeteredVec::new();
        self.visit_fixable_diagnostics(request, index, |diagnostic| {
            let mut machine = diagnostic.code == "noncanonical-name";
            inspect_machine_edits(request.control(), diagnostic, &mut machine)?;
            if machine {
                let mut copied = diagnostics::copy(request.control(), diagnostic)?;
                copied.span = self.modules[index].ast().shown_span(copied.span);
                found.push(request, copied)?;
            }
            Ok(())
        })?;
        Ok(found)
    }

    /// Each error a module shows, by its code and where its written span starts.
    pub(super) fn error_marks_with_request(
        &self,
        request: &CompilerRequest,
        index: usize,
    ) -> Result<MeteredVec<(&'static str, u32)>, CompilerError> {
        let module = self
            .modules
            .get(index)
            .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
        let table = self
            .checked
            .module_tables()
            .get(index)
            .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
        let mut found = MeteredVec::new();
        module.visit_shown_diagnostics_in(request.control(), &table.diagnostics, |diagnostic| {
            request.work(1)?;
            if diagnostic.severity == Severity::Error {
                let span = module.ast().shown_span(diagnostic.span);
                found.push(request, (diagnostic.code, span.start))?;
            }
            Ok(())
        })?;
        Ok(found)
    }

    fn visit_fixable_diagnostics<'session>(
        &'session self,
        request: &CompilerRequest,
        index: usize,
        mut visit: impl FnMut(&'session Diagnostic) -> Result<(), CompilerError>,
    ) -> Result<&'session ModuleData, CompilerError> {
        let module = self
            .modules
            .get(index)
            .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
        let frontend_count = module.visit_frontend_diagnostics_in(request.control(), &mut visit)?;
        if frontend_count == 0 {
            let table = self
                .checked
                .module_tables()
                .get(index)
                .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
            for diagnostic in &table.diagnostics {
                request.work(1)?;
                visit(diagnostic)?;
            }
        }
        Ok(module)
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
