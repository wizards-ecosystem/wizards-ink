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

pub struct ObservedTestOutcome {
    pub outcome: TestOutcome,
    pub coverage: super::coverage::Report,
    pub matrices: Vec<TestMatrix>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TestMatrix {
    pub test: String,
    pub matrix: super::fault_matrix::MatrixReport,
}

pub fn run_tests_observed(
    checked: &Checked,
    units: &[ModuleUnit],
    seed: u64,
    filter: Option<&str>,
    profile: crate::execution::ExecutionProfile,
    matrix: Option<(
        &super::fault_matrix::SimulationWorld,
        super::fault_matrix::MatrixOptions,
    )>,
) -> Result<ObservedTestOutcome, String> {
    if let Some((world, options)) = matrix {
        options.validate()?;
        world.clone().validate()?;
    }
    let program = compile(checked, units).map_err(|error| error.to_string())?;
    let selected = crate::interp::selected(checked, filter);
    let mut coverage = super::coverage::Collector::new(&program).report(&program, units);
    let mut tests = Vec::new();
    for &index in &selected {
        let name = checked.world.tests[index].name.clone();
        let mut captured = Vec::new();
        let mut stderr = Vec::new();
        let mut driver =
            crate::runtime::ProductionDriver::new(Vec::new(), seed, &mut captured, &mut stderr);
        let (failure_detail, report) = {
            let mut vm = Vm::new_with_profile(&program, checked, &mut driver, profile)
                .map_err(|error| error.to_string())?;
            vm.enable_coverage()?;
            let failure = vm.call_test(index).err().map(|failure| *failure);
            (
                failure,
                vm.take_coverage(units)
                    .map_err(|error| error.to_string())?
                    .expect("enabled coverage"),
            )
        };
        crate::runtime::RuntimeDriver::finish(&mut driver);
        drop(driver);
        coverage.merge(report);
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
    let mut matrices = Vec::new();
    if let Some((world, options)) = matrix {
        for index in selected {
            matrices.push(TestMatrix {
                test: checked.world.tests[index].name.clone(),
                matrix: super::fault_matrix::run(
                    &program,
                    checked,
                    units,
                    super::fault_matrix::MatrixRequest {
                        test: index,
                        seed,
                        profile,
                        world,
                        options,
                        assess_publication: None,
                    },
                )?,
            });
        }
    }
    Ok(ObservedTestOutcome {
        outcome: TestOutcome { tests },
        coverage,
        matrices,
    })
}
