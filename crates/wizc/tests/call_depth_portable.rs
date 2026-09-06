use wizc::execution::{ExecutionOptions, ExecutionProfile};
use wizc::interp::{self, ModuleUnit, RunOutcome};
use wizc::project;
use wizc::runtime::{ProductionDriver, RuntimeDriver};
use wizc::vm;

const PORTABLE_DEPTH: u32 = 65_536;
const SOURCE: &str =
    include_str!("fixtures/embedded/programs/guest_depth_portable/positive-01.wzi");

fn success(outcome: RunOutcome) {
    assert_eq!(outcome.code, 0);
    assert!(outcome.entry_error.is_none());
    assert!(outcome.failure.is_none());
    assert!(outcome.failure_detail.is_none());
    assert!(outcome.configuration_error.is_none());
}

fn tree(
    checked: &wizc::check::Checked,
    units: &[ModuleUnit<'_>],
    explicit: Option<ExecutionProfile>,
) {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let launch = wizc::authority::Launch::unflagged(checked);
    let mut driver = ProductionDriver::new(
        Vec::new(),
        interp::eval::TEST_SEED,
        &mut stdout,
        &mut stderr,
    );
    let outcome = match explicit {
        Some(profile) => {
            interp::run_main_with_profile(checked, units, &launch, &mut driver, profile)
        }
        None => interp::run_main_with_driver(checked, units, &launch, &mut driver),
    };
    success(outcome);
    drop(driver);
    assert_eq!(stdout, b"7\n");
    assert!(stderr.is_empty());
}

fn bytecode(
    checked: &wizc::check::Checked,
    program: &vm::Program,
    explicit: Option<ExecutionProfile>,
) {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = ProductionDriver::new(
        Vec::new(),
        interp::eval::TEST_SEED,
        &mut stdout,
        &mut stderr,
    );
    {
        let mut machine = match explicit {
            Some(profile) => vm::Vm::new_with_profile(program, checked, &mut driver, profile),
            None => vm::Vm::new(program, checked, &mut driver),
        }
        .expect("validated portable VM profile");
        let result = machine.call_named_fn(checked.main_entry().expect("main entry").function);
        assert!(matches!(result, Ok(interp::value::Value::Unit)));
    }
    driver.finish();
    drop(driver);
    assert_eq!(stdout, b"7\n");
    assert!(stderr.is_empty());
}

#[cfg(not(target_family = "wasm"))]
fn compiled(
    checked: &wizc::check::Checked,
    program: &vm::Program,
    native: &wizc::native::NativeProgram,
    explicit: Option<ExecutionProfile>,
) {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = ProductionDriver::new(
        Vec::new(),
        interp::eval::TEST_SEED,
        &mut stdout,
        &mut stderr,
    );
    {
        let mut machine = match explicit {
            Some(profile) => {
                vm::Vm::new_native_with_profile(program, checked, &mut driver, native, profile)
            }
            None => vm::Vm::new_native(program, checked, &mut driver, native),
        }
        .expect("validated portable native profile");
        let result = machine.call_named_fn(checked.main_entry().expect("main entry").function);
        assert!(matches!(result, Ok(interp::value::Value::Unit)));
    }
    driver.finish();
    drop(driver);
    assert_eq!(stdout, b"7\n");
    assert!(stderr.is_empty());
}

#[test]
fn portable_guest_depth_executes_the_lawful_countdown() {
    let explicit = ExecutionOptions {
        max_call_depth: PORTABLE_DEPTH,
    }
    .validate()
    .expect("portable depth profile");
    assert_eq!(ExecutionProfile::default(), explicit);
    assert_eq!(ExecutionOptions::default().max_call_depth, PORTABLE_DEPTH);
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", SOURCE.to_owned()).unwrap(),
    ])
    .unwrap();
    assert!(
        modules
            .iter()
            .all(|module| module.syntax_diagnostics().is_empty())
    );
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        checked
            .module_tables()
            .iter()
            .all(|tables| tables.diagnostics.is_empty())
    );
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).expect("checked portable countdown");
    for profile in [None, Some(explicit)] {
        tree(&checked, &units, profile);
        bytecode(&checked, &program, profile);
    }
    #[cfg(not(target_family = "wasm"))]
    {
        use wizc::native::{NativeOutcome, NativeProgram, NativeValue};
        let native = NativeProgram::compile(&program).expect("native countdown compilation");
        let bodies: Vec<_> = program
            .bodies()
            .iter()
            .enumerate()
            .filter(|(_, body)| body.name == "countdown")
            .map(|(index, _)| vm::code::BodyId(index as u32))
            .collect();
        assert_eq!(bodies.len(), 1);
        let countdown = bodies[0];
        assert!(native.supports(countdown));
        native
            .require_native_hot_paths(&program, countdown)
            .expect("complete native recursive path");
        let arguments = [NativeValue::Int(i64::from(PORTABLE_DEPTH - 1))];
        for profile in [None, Some(explicit)] {
            compiled(&checked, &program, &native, profile);
            let result = match profile {
                Some(profile) => native.run_scalar_with_profile(countdown, &arguments, profile),
                None => native.run_scalar(countdown, &arguments),
            };
            assert!(matches!(
                result,
                Ok(NativeOutcome::Returned(NativeValue::Int(7)))
            ));
        }
    }
}
