use super::*;
use crate::compiler_control::{CompilerLimits, CompilerProfile, CompilerUsage};

const SOURCE: &str = include_str!(
    "../../../tests/fixtures/embedded/programs/effects/a_clause_must_be_spelled_canonically-01.wzi"
);
const FIXED: &str = include_str!(
    "../../../tests/fixtures/embedded/programs/effects/a_clause_must_be_spelled_canonically-02.wzi"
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
