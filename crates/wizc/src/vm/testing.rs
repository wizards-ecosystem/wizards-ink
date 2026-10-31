use crate::check::Checked;
use crate::interp::{ModuleUnit, TestOutcome, render_panic};

use super::{Vm, compile};

#[derive(Debug)]
pub struct ObservedTestOutcome {
    pub outcome: TestOutcome,
    pub coverage: super::coverage::Report,
    pub matrices: Vec<TestMatrix>,
    pub matrix_refusal: Option<super::fault_matrix::AggregateRefusal>,
    pub matrix_interrupted: Option<super::fault_matrix::CaseFacts>,
    pub matrix_usage: Option<super::fault_matrix::AggregateUsage>,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TestMatrix {
    pub test: String,
    pub matrix: super::fault_matrix::MatrixReport,
}

/// Runs the selected `test` blocks on the VM.
pub fn run_tests(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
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
    units: &[ModuleUnit<'_>],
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

pub fn run_tests_observed(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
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
        world.validate_borrowed()?;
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
    let mut matrix_refusal = None;
    let mut matrix_interrupted = None;
    let mut matrix_usage = None;
    if let Some((world, options)) = matrix {
        use super::fault_matrix::{self, bounds};
        let mut ledger = bounds::Ledger::new(options)?;
        for (position, &index) in selected.iter().enumerate() {
            let start = ledger.usage.report_bytes;
            let mut result = fault_matrix::run_with_ledger(
                &program,
                checked,
                units,
                fault_matrix::MatrixRequest {
                    test: index,
                    seed,
                    profile,
                    world,
                    options,
                    assess_publication: None,
                },
                &mut ledger,
                Some(&checked.world.tests[index].name),
            )?;
            if let Some(report) = result.report.take() {
                let prepared = bounds::reserve(&mut matrices, 1)
                    .and_then(|_| bounds::text(&checked.world.tests[index].name));
                match prepared {
                    Ok(test) => matrices.push(TestMatrix {
                        test,
                        matrix: report,
                    }),
                    Err(reason) => {
                        drop(report);
                        let retained_interrupted = ledger.interrupted_bytes;
                        ledger.truncate(start);
                        ledger
                            .admit(retained_interrupted)
                            .expect("already admitted interrupted owner");
                        result.refusal = Some(fault_matrix::AggregateRefusal {
                            reason,
                            phase: fault_matrix::AggregatePhase::ReportAdmission,
                            test: index,
                            seed,
                            target_index: None,
                            occurrence: None,
                            options,
                            usage: ledger.usage,
                            known_targets: None,
                            completed_pairs: 0,
                            pending_tests: 0,
                            cleanup_incomplete: ledger.cleanup_incomplete,
                        });
                    }
                }
            }
            if let Some(mut refusal) = result.refusal {
                refusal.pending_tests = selected.len() - position - 1;
                refusal.usage = ledger.usage;
                matrix_refusal = Some(refusal);
                matrix_interrupted = result.interrupted;
                break;
            }
        }
        matrix_usage = Some(ledger.usage);
    }
    Ok(ObservedTestOutcome {
        outcome: TestOutcome { tests },
        coverage,
        matrices,
        matrix_refusal,
        matrix_interrupted,
        matrix_usage,
    })
}
