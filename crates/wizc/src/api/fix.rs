use super::Session;
use crate::compiler_control::materialize::{Budget, text_eq};
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::diagnostics::{Applicability, Diagnostic, EditSelection, apply_selected_with_request};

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
        let found = module
            .visit_frontend_diagnostics_with_budget(request.control(), |diagnostic| {
                collect_machine_edits(request, &mut edits, diagnostic)
            })?;
        if found == 0 {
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
        let found = module
            .visit_frontend_diagnostics_with_budget(request.control(), |diagnostic| {
                inspect_machine_edits(request.control(), diagnostic, &mut found_fix)
            })?;
        if found == 0 {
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

fn collect_machine_edits<'a>(
    request: &CompilerRequest,
    edits: &mut EditSelection<'a>,
    diagnostic: &'a Diagnostic,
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
    meter: &dyn Budget,
    diagnostic: &Diagnostic,
    found: &mut bool,
) -> Result<(), CompilerError> {
    for fix in &diagnostic.fixits {
        meter.work(1)?;
        if fix.applicability == Applicability::MachineApplicable {
            *found = true;
        }
    }
    meter.poll()
}

fn charge_owned_text_retirement(meter: &dyn Budget, text: &str) -> Result<(), CompilerError> {
    if text.is_empty() {
        Ok(())
    } else {
        meter.work(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler_control::{CompilerLimits, CompilerProfile, CompilerUsage};

    const SOURCE: &str = include_str!(
        "../../tests/fixtures/embedded/programs/effects/a_clause_must_be_spelled_canonically-01.wzi"
    );
    const FIXED: &str = include_str!(
        "../../tests/fixtures/embedded/programs/effects/a_clause_must_be_spelled_canonically-02.wzi"
    );

    fn limits(usage: CompilerUsage) -> CompilerLimits {
        CompilerLimits {
            operation_source_bytes: usage.operation_source_bytes,
            modules: usage.modules,
            import_edges: usage.import_edges,
            program_targets: usage.program_targets,
            work: usage.work,
            storage: usage.storage,
            diagnostics: usage.diagnostics,
            answer_bytes: usage.answer_bytes,
            ..CompilerLimits::V1
        }
    }

    fn fixed_source(request: &CompilerRequest) -> Result<(Session, String), CompilerError> {
        let session = Session::from_buffer_with_request(request, "main.wzi", SOURCE)?;
        let result = session.machine_fix_source_with_request(request, 0)?;
        let MachineFixSource::Changed(source) = result else {
            panic!("fixture did not produce a machine-applicable edit")
        };
        Ok((session, source))
    }

    #[test]
    fn machine_fix_selection_has_exact_and_sticky_abnormal_boundaries() {
        let measured = CompilerRequest::new(CompilerProfile::default());
        let (session, source) = fixed_source(&measured).unwrap();
        assert_eq!(source, FIXED);
        let usage = measured.usage();
        measured.try_publish().unwrap();
        drop((session, source));

        let exact = CompilerRequest::new(limits(usage).validate().unwrap());
        let (session, source) = fixed_source(&exact).unwrap();
        assert_eq!(source, FIXED);
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();
        drop((session, source));

        let one_under = CompilerRequest::new(
            CompilerLimits {
                work: usage.work - 1,
                ..limits(usage)
            }
            .validate()
            .unwrap(),
        );
        let error = match fixed_source(&one_under) {
            Ok(_) => panic!("one-under request completed"),
            Err(error) => error,
        };
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(one_under.try_publish(), Err(error));

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            Session::from_buffer_with_request(&cancelled, "main.wzi", SOURCE).err(),
            Some(CompilerError::Cancelled)
        );
        assert_eq!(cancelled.usage(), CompilerUsage::default());
    }
}
