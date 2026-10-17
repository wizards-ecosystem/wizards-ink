use std::borrow::Borrow;

use crate::compiler_control::materialize::{
    Budget, RetirementPermit, admit_collection_growth, copy_text, reserve_vec,
};
use crate::compiler_control::{
    CompilerError, CompilerRequest, CompilerUsage, LOGICAL_NODE_BYTES, LOGICAL_SLOT_BYTES,
    diagnostics,
};
use crate::diagnostics::Diagnostic;

use super::ModuleData;

pub(crate) fn copy_modules<T: Borrow<ModuleData>>(
    request: &CompilerRequest,
    modules: &[T],
) -> Result<Vec<ModuleData>, CompilerError> {
    super::admit_module_data_collection_owner(request)?;
    let meter = request.control();
    let mut copied = Vec::new();
    let mut capacity = 0;
    reserve_vec(meter, &mut copied, &mut capacity, modules.len())?;
    for module in modules {
        let module = module.borrow();
        super::admit_module_data_owner(request)?;
        meter.charge(CompilerUsage {
            work: 1,
            ..CompilerUsage::default()
        })?;
        copied.push(module.copy_with_meter(meter)?);
    }
    meter.poll()?;
    Ok(copied)
}

impl ModuleData {
    pub(crate) fn visit_frontend_diagnostics_with_budget<'a>(
        &'a self,
        meter: &dyn Budget,
        mut visit: impl FnMut(&'a Diagnostic) -> Result<(), CompilerError>,
    ) -> Result<usize, CompilerError> {
        let mut count =
            crate::syntax::visit_with_budget(meter, &self.lexed, &self.parsed, &mut visit)?;
        meter.work(1)?;
        if count == 0 {
            for diagnostic in &self.lowered.diagnostics {
                meter.work(1)?;
                visit(diagnostic)?;
                count = count.checked_add(1).ok_or_else(|| meter.overflow_error())?;
            }
        }
        meter.poll()?;
        Ok(count)
    }

    pub(crate) fn syntax_diagnostics_with_budget(
        &self,
        meter: &dyn Budget,
    ) -> Result<Vec<Diagnostic>, CompilerError> {
        let mut found = crate::syntax::diagnostics_with_budget(meter, &self.lexed, &self.parsed)?;
        meter.work(1)?;
        if found.is_empty() {
            let mut capacity = 0;
            admit_collection_growth(meter, capacity, self.lowered.diagnostics.len())?;
            reserve_vec(
                meter,
                &mut found,
                &mut capacity,
                self.lowered.diagnostics.len(),
            )?;
            for diagnostic in &self.lowered.diagnostics {
                meter.work(1)?;
                let slot = RetirementPermit::new(meter, 1)?;
                let diagnostic = diagnostics::copy(meter, diagnostic)?;
                found.push(slot.create(|| diagnostic).into_inner());
            }
            let count = u64::try_from(found.len()).map_err(|_| meter.overflow_error())?;
            meter.work(count.checked_mul(2).ok_or_else(|| meter.overflow_error())?)?;
            meter.sort(
                count,
                count.checked_mul(8).ok_or_else(|| meter.overflow_error())?,
            )?;
            found.sort_by_key(|diagnostic| (diagnostic.span.start, diagnostic.span.end));
        }
        meter.poll()?;
        Ok(found)
    }

    pub(crate) fn copy_with_meter(
        &self,
        meter: &(impl Budget + ?Sized),
    ) -> Result<Self, CompilerError> {
        meter.charge(CompilerUsage {
            work: 1,
            storage: LOGICAL_NODE_BYTES + 4 * LOGICAL_SLOT_BYTES,
            ..CompilerUsage::default()
        })?;
        Ok(Self {
            name: copy_text(meter, &self.name)?,
            path: copy_text(meter, &self.path)?,
            source: copy_text(meter, &self.source)?,
            lexed: self.lexed.clone(),
            parsed: self.parsed.clone(),
            lowered: self.lowered.clone(),
            execution_identity: self.execution_identity.clone(),
            standard: self.standard,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler_control::{
        CompilerControl, CompilerLimits, CompilerProfile, CompilerRequest,
    };
    use std::sync::Arc;

    #[test]
    fn owned_module_copies_bill_text_and_references_and_preserve_the_assembly() {
        let original = crate::project::analyze_source("a", "a.wzi", String::new()).unwrap();
        for (work, storage, succeeds) in [(7, 105, true), (6, 105, false), (7, 104, false)] {
            let control = CompilerControl::new(
                CompilerLimits {
                    work,
                    storage,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            let copied = original.copy_with_meter(&control);
            if succeeds {
                let copied = copied.unwrap();
                assert_eq!(copied.name, "a");
                assert_eq!(copied.path, "a.wzi");
                assert!(copied.source.is_empty());
                assert!(Arc::ptr_eq(
                    &copied.execution_identity,
                    &original.execution_identity
                ));
                assert!(Arc::ptr_eq(&copied.lowered, &original.lowered));
                assert_eq!(control.usage().work, 7);
                assert_eq!(control.usage().storage, 105);
            } else {
                assert!(matches!(copied, Err(CompilerError::BudgetExceeded { .. })));
            }
        }
    }

    #[test]
    fn module_collection_copy_has_exact_owner_boundaries() {
        let modules = [
            crate::project::analyze_source("a", "a.wzi", String::new()).unwrap(),
            crate::project::analyze_source("b", "b.wzi", String::new()).unwrap(),
        ];
        let measured = CompilerRequest::new(CompilerProfile::default());
        let expected = copy_modules(&measured, &modules).unwrap();
        let usage = measured.usage();
        measured.try_publish().unwrap();

        let exact = CompilerRequest::new(
            CompilerLimits {
                work: usage.work,
                storage: usage.storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let copied = copy_modules(&exact, &modules).unwrap();
        assert_eq!(
            copied
                .iter()
                .map(|module| (&module.name, &module.path, &module.source))
                .collect::<Vec<_>>(),
            expected
                .iter()
                .map(|module| (&module.name, &module.path, &module.source))
                .collect::<Vec<_>>()
        );
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();

        for limits in [
            CompilerLimits {
                work: usage.work - 1,
                storage: usage.storage,
                ..CompilerLimits::V1
            },
            CompilerLimits {
                work: usage.work,
                storage: usage.storage - 1,
                ..CompilerLimits::V1
            },
        ] {
            let request = CompilerRequest::new(limits.validate().unwrap());
            let error = copy_modules(&request, &modules).err().unwrap();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(request.poll(), Err(error));
        }

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            copy_modules(&cancelled, &modules).err().unwrap(),
            CompilerError::Cancelled
        );
    }

    #[test]
    fn controlled_syntax_projection_preserves_lower_suppression_and_retracted_holes() {
        use crate::diagnostics::Severity;
        use crate::span::Span;

        let mut module =
            crate::project::analyze_source("a", "a.wzi", "fn main() {}\n".to_string()).unwrap();
        let early = Diagnostic::error("lower-early", Span::new(0, 1), "early");
        let late = Diagnostic::error("lower-late", Span::new(8, 9), "late");
        module.lowered = Arc::new(crate::lower::Lowered {
            module: module.ast().clone(),
            diagnostics: vec![late.clone(), early.clone()],
        });
        Arc::make_mut(&mut module.lexed).diagnostics =
            vec![Diagnostic::error("retracted", Span::new(4, 5), "hidden")];
        Arc::make_mut(&mut module.parsed).unparsed_holes = vec![Span::new(3, 6)];
        let warning = Diagnostic {
            severity: Severity::Warning,
            ..Diagnostic::error("visible-warning", Span::new(6, 7), "visible")
        };
        for (visible, expected) in [
            (vec![warning.clone()], vec![warning]),
            (Vec::new(), vec![early, late]),
        ] {
            Arc::make_mut(&mut module.parsed).diagnostics = visible;
            let meter = CompilerControl::new(
                CompilerLimits {
                    diagnostics: 0,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            assert_eq!(module.syntax_diagnostics(), expected);
            assert_eq!(
                module.syntax_diagnostics_with_budget(&meter).unwrap(),
                expected
            );
            assert_eq!(meter.usage().diagnostics, 0);
        }
    }

    #[test]
    fn lower_diagnostic_projection_has_exact_copy_limits_and_sticky_refusal() {
        let mut module = crate::project::analyze_source("a", "a.wzi", String::new()).unwrap();
        let diagnostic = Diagnostic::error("lower", crate::span::Span::new(0, 0), "");
        module.lowered = Arc::new(crate::lower::Lowered {
            module: module.ast().clone(),
            diagnostics: vec![diagnostic.clone()],
        });
        for (work, storage, succeeds) in [(11, 96, true), (10, 96, false), (11, 95, false)] {
            let meter = CompilerControl::new(
                CompilerLimits {
                    work,
                    storage,
                    diagnostics: 0,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            let result = module.syntax_diagnostics_with_budget(&meter);
            if succeeds {
                assert_eq!(result.unwrap(), std::slice::from_ref(&diagnostic));
                assert_eq!(
                    meter.usage(),
                    CompilerUsage {
                        work: 11,
                        storage: 96,
                        ..CompilerUsage::default()
                    }
                );
            } else {
                let error = result.expect_err("complete diagnostic required");
                assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
                assert_eq!(meter.try_publish(), Err(error.clone()));
                assert_eq!(module.syntax_diagnostics_with_budget(&meter), Err(error));
            }
            assert_eq!(meter.usage().diagnostics, 0);
        }
    }
}
