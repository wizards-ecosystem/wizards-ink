use super::*;

use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};

struct CancelAtWork {
    control: CompilerControl,
    work: u64,
}

impl Budget for CancelAtWork {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)?;
        if self.control.usage().work == self.work {
            self.control.cancel_handle().cancel();
        }
        Ok(())
    }

    fn poll(&self) -> Result<(), CompilerError> {
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }
}

fn control(work: u64) -> CompilerControl {
    CompilerControl::new(
        CompilerLimits {
            work,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

#[test]
fn pass_gating_visits_warning_prefixes_and_stops_at_the_first_error() {
    let mut tables = vec![ModuleTables::default(), ModuleTables::default()];
    tables[0].diagnostics.push(Diagnostic {
        code: "test",
        severity: Severity::Warning,
        message: String::new(),
        span: crate::span::Span::new(0, 0),
        labels: Vec::new(),
        fixits: Vec::new(),
    });
    tables[0]
        .diagnostics
        .push(Diagnostic::error("test", crate::span::Span::new(0, 0), ""));
    let exact = control(4);
    assert!(!sound(&exact, &tables).unwrap());
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 4,
            ..CompilerUsage::default()
        }
    );
    let stopped = control(3);
    let error = sound(&stopped, &tables).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(stopped.try_publish(), Err(error));
    tables[0].diagnostics.pop();
    let exact = control(4);
    assert!(sound(&exact, &tables).unwrap());
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 4,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn even_an_empty_pass_gate_preserves_cancellation() {
    let exact = control(1);
    assert!(sound(&exact, &[]).unwrap());
    let stopped = control(1);
    assert!(stopped.cancel_handle().cancel());
    assert_eq!(sound(&stopped, &[]), Err(CompilerError::Cancelled));
    assert_eq!(stopped.usage(), CompilerUsage::default());
}

#[test]
fn owned_index_projection_prepays_its_type_before_materialization() {
    let element = Ty::List(Box::new(Ty::Tuple(vec![Ty::Int, Ty::Bool])));
    let base = Ty::List(Box::new(element.clone()));
    let measured = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    assert_eq!(
        index_projection_in(&measured, &base, Some(IndexKind::ListIndex)),
        Ok(Some((element.clone(), false)))
    );
    let usage = measured.usage();

    let exact = CompilerControl::new(
        CompilerLimits {
            work: usage.work,
            storage: usage.storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    assert_eq!(
        index_projection_in(&exact, &base, Some(IndexKind::ListIndex)),
        Ok(Some((element.clone(), false)))
    );
    assert_eq!(exact.usage(), usage);

    let retirement_probe = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    let retirement = element.retirement_work_in(&retirement_probe).unwrap();
    retirement_probe.work(retirement).unwrap();
    let retirement_usage = retirement_probe.usage();
    let prepayment = 1 + retirement_usage.work;
    let one_under = control(prepayment - 1);
    let error = index_projection_in(&one_under, &base, Some(IndexKind::ListIndex)).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.usage().storage, retirement_usage.storage);
    assert_eq!(one_under.try_publish(), Err(error));

    let cancelled = CancelAtWork {
        control: CompilerControl::new(CompilerLimits::V1.validate().unwrap()),
        work: prepayment,
    };
    assert_eq!(
        index_projection_in(&cancelled, &base, Some(IndexKind::ListIndex)),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.control.usage().work, prepayment);
    assert_eq!(cancelled.control.usage().storage, retirement_usage.storage);
    assert_eq!(
        cancelled.control.try_publish(),
        Err(CompilerError::Cancelled)
    );
}

#[test]
fn checked_publication_binds_the_complete_execution_assembly() {
    let module = crate::project::analyze_source("main", "main.wzi", "fn main() {}".into()).unwrap();
    let modules = crate::project::with_prelude(vec![module]).unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();

    assert_eq!(
        checked.execution_modules.as_ref().map(Vec::len),
        Some(modules.len())
    );
    assert!(crate::interp::validate_execution(&checked, &units).is_ok());
}
