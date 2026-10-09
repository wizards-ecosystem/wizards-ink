use super::{Vm, compile};
use crate::check::Checked;
use crate::interp::{ModuleUnit, TestOutcome, render_panic};

/// Runs the selected `test` blocks on the VM.
pub fn run_tests(
    checked: &Checked,
    units: &[ModuleUnit],
    seed: u64,
    filter: Option<&str>,
) -> Result<TestOutcome, crate::interp::ExecutionError> {
    run_tests_with_profile(
        checked,
        units,
        seed,
        filter,
        crate::execution::ExecutionProfile::default(),
    )
}

pub fn run_tests_with_profile(
    checked: &Checked,
    units: &[ModuleUnit],
    seed: u64,
    filter: Option<&str>,
    profile: crate::execution::ExecutionProfile,
) -> Result<TestOutcome, crate::interp::ExecutionError> {
    let program = compile(checked, units)?;
    let mut tests = Vec::new();
    for index in crate::interp::selected(checked, filter) {
        let name = checked.world.tests[index].name.clone();
        let mut captured = Vec::new();
        let mut stderr = Vec::new();
        let mut driver =
            crate::runtime::ProductionDriver::new(Vec::new(), seed, &mut captured, &mut stderr);
        let prepared = {
            Vm::new_with_profile(&program, checked, &mut driver, profile)
                .map(|mut vm| vm.call_test(index).err().map(|failure| *failure))
        };
        crate::runtime::RuntimeDriver::finish(&mut driver);
        drop(driver);
        let failure_detail = prepared?;
        let failure = failure_detail
            .as_ref()
            .map(|failure| render_panic(failure, units));
        tests.push(crate::interp::TestRun {
            name,
            output: String::from_utf8_lossy(&captured).into_owned(),
            failure,
            failure_detail,
        });
    }
    Ok(TestOutcome { tests })
}
