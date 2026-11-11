#[path = "../src/interp/eval/tests/driver.rs"]
mod driver;

use wizc::authority::{self, Launch};
use wizc::{execution, interp, project, runtime};

const FAILURE: &str = include_str!(
    "fixtures/embedded/programs/guest_depth_calls/a_failed_later_default_cleans_completed_defaults_and_caller_owners-01.wzi"
);
const SUCCESS: &str = include_str!(
    "fixtures/embedded/programs/guest_depth_calls/an_explicit_argument_skips_its_default_and_preserves_successful_writeback-01.wzi"
);
const PARTIAL: &str = include_str!(
    "fixtures/embedded/programs/guest_depth_calls/a_partial_default_constructor_cleans_its_completed_field_before_caller_owners-01.wzi"
);

fn profile() -> execution::ExecutionProfile {
    execution::ExecutionOptions { max_call_depth: 2 }
        .validate()
        .expect("a supported ordinary fixture profile")
}

fn assert_failure(failure: Option<&interp::Panic>, source: &str, expected: bool) {
    assert_eq!(failure.is_some(), expected);
    if let Some(failure) = failure {
        assert_eq!(failure.cause, execution::FailureCause::Panic);
        assert!(failure.suppressed.is_empty(), "{failure:?}");
        assert_eq!(failure.span.text(source), "1 / 0");
    }
}

fn run_fixture(source: &str, output: &str, failed: bool) {
    use runtime::RuntimeDriver;

    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    assert!(
        modules
            .iter()
            .all(|module| module.syntax_diagnostics().is_empty())
    );
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let launch = Launch::unflagged(&checked);
    for tree in [false, true] {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let inner = runtime::ProductionDriver::new(Vec::new(), 41, &mut stdout, &mut stderr);
        let mut driver = driver::FinishSpy::new(inner, profile());
        let outcome = if tree {
            interp::run_main_with_profile(&checked, &units, &launch, &mut driver, profile())
        } else {
            wizc::vm::run_main_with_profile(&checked, &units, &launch, &mut driver, profile())
        };
        assert_eq!((driver.begins, driver.finishes), (1, 1));
        assert!(driver.requested_exits().is_empty());
        drop(driver);
        assert_eq!(outcome.code, u8::from(failed));
        assert!(outcome.configuration_error.is_none() && outcome.entry_error.is_none());
        assert_eq!(outcome.failure.is_some(), failed);
        assert_failure(outcome.failure_detail.as_ref(), source, failed);
        assert_eq!(stdout, output.as_bytes());
        assert!(stderr.is_empty());
    }
    #[cfg(not(target_family = "wasm"))]
    {
        let program = wizc::vm::compile(&checked, &units).expect("checked default fixture");
        let native = wizc::native::NativeProgram::compile(&program).expect("native regions");
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let inner = runtime::ProductionDriver::new(Vec::new(), 41, &mut stdout, &mut stderr);
        let mut driver = driver::FinishSpy::new(inner, profile());
        let result = {
            let mut machine = wizc::vm::Vm::new_native_with_profile(
                &program,
                &checked,
                &mut driver,
                &native,
                profile(),
            )
            .expect("matching profile");
            machine.call_named_fn(checked.main_entry().expect("main entry").function)
        };
        driver.finish();
        assert_eq!((driver.begins, driver.finishes), (1, 1));
        assert!(driver.requested_exits().is_empty());
        drop(driver);
        assert_failure(result.as_ref().err().map(Box::as_ref), source, failed);
        if let Ok(value) = result {
            assert!(matches!(value, interp::value::Value::Unit));
        }
        assert_eq!(stdout, output.as_bytes());
        assert!(stderr.is_empty());
    }
}

#[test]
fn a_failed_later_default_cleans_completed_defaults_and_caller_owners() {
    run_fixture(
        FAILURE,
        "closed default\nclosed supplied\nclosed borrowed\nclosed outer\n",
        true,
    );
}

#[test]
fn an_explicit_argument_skips_its_default_and_preserves_successful_writeback() {
    run_fixture(
        SUCCESS,
        "entered\nvalue 7\nclosed default\nclosed supplied\nafter\nclosed changed\nclosed outer\n",
        false,
    );
}

#[test]
fn a_partial_default_constructor_cleans_its_completed_field_before_caller_owners() {
    run_fixture(
        PARTIAL,
        "closed partial\nclosed supplied\nclosed borrowed\nclosed outer\n",
        true,
    );
}
