use crate::authority::audit::audited;
use crate::authority::{Allowance, AuditLog, Launch};
use crate::check::Checked;
use crate::interp::{ModuleUnit, TestOutcome, TestRun, render_panic};

use super::fault_matrix::{self, MatrixOptions, MatrixProgram, SimulationWorld, bounds};
use super::{Vm, compile};

#[derive(Debug)]
pub struct ObservedTestOutcome {
    pub outcome: TestOutcome,
    pub coverage: super::coverage::Report,
    pub matrices: Vec<TestMatrix>,
    pub matrix_refusal: Option<fault_matrix::AggregateRefusal>,
    pub matrix_interrupted: Option<fault_matrix::CaseFacts>,
    pub matrix_usage: Option<fault_matrix::AggregateUsage>,
}

#[derive(Default)]
struct MatrixRuns {
    matrices: Vec<TestMatrix>,
    refusal: Option<fault_matrix::AggregateRefusal>,
    interrupted: Option<fault_matrix::CaseFacts>,
    usage: Option<fault_matrix::AggregateUsage>,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TestMatrix {
    pub test: String,
    pub matrix: fault_matrix::MatrixReport,
}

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
    run_tests_launched(
        checked,
        units,
        seed,
        filter,
        profile,
        &Allowance::default(),
        None,
    )
}

fn begin_block(audit: Option<&mut AuditLog>, checked: &Checked, index: usize, launch: &Launch) {
    if let Some(log) = audit {
        let test = &checked.world.tests[index];
        log.block(&test.name);
        log.minted(launch, test.module);
    }
}

pub fn run_tests_launched(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    seed: u64,
    filter: Option<&str>,
    profile: crate::execution::ExecutionProfile,
    allowance: &Allowance,
    mut audit: Option<&mut AuditLog>,
) -> Result<TestOutcome, crate::interp::ExecutionError> {
    let program = compile(checked, units)?;
    let mut tests = Vec::new();
    for index in crate::interp::selected(checked, filter) {
        let name = checked.world.tests[index].name.clone();
        let mut captured = Vec::new();
        let mut stderr = Vec::new();
        let mut driver =
            crate::runtime::ProductionDriver::new(Vec::new(), seed, &mut captured, &mut stderr);
        let launch = Launch::for_test(checked, index, allowance);
        begin_block(audit.as_deref_mut(), checked, index, &launch);
        let prepared = audited(&mut driver, audit.as_deref_mut(), |driver| {
            Vm::new_with_profile(&program, checked, driver, profile).map(|mut vm| {
                vm.call_test_launched(index, &launch)
                    .err()
                    .map(|failure| *failure)
            })
        });
        crate::runtime::RuntimeDriver::finish(&mut driver);
        drop(driver);
        let failure_detail = prepared?;
        tests.push(test_run(name, &captured, failure_detail, units));
    }
    Ok(TestOutcome { tests })
}

pub fn run_tests_observed(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    seed: u64,
    filter: Option<&str>,
    profile: crate::execution::ExecutionProfile,
    matrix: Option<(&SimulationWorld, MatrixOptions)>,
) -> Result<ObservedTestOutcome, String> {
    run_tests_observed_launched(
        checked,
        units,
        seed,
        filter,
        profile,
        matrix,
        &Allowance::default(),
        None,
    )
}

#[expect(clippy::too_many_arguments, reason = "one launch's inputs")]
pub fn run_tests_observed_launched(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    seed: u64,
    filter: Option<&str>,
    profile: crate::execution::ExecutionProfile,
    matrix: Option<(&SimulationWorld, MatrixOptions)>,
    allowance: &Allowance,
    mut audit: Option<&mut AuditLog>,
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
        let launch = Launch::for_test(checked, index, allowance);
        begin_block(audit.as_deref_mut(), checked, index, &launch);
        let (failure_detail, report) = audited(&mut driver, audit.as_deref_mut(), |driver| {
            let mut vm = Vm::new_with_profile(&program, checked, driver, profile)
                .map_err(|error| error.to_string())?;
            vm.enable_coverage()?;
            let failure = vm
                .call_test_launched(index, &launch)
                .err()
                .map(|failure| *failure);
            Ok::<_, String>((
                failure,
                vm.take_coverage(units)
                    .map_err(|error| error.to_string())?
                    .expect("enabled coverage"),
            ))
        })?;
        crate::runtime::RuntimeDriver::finish(&mut driver);
        drop(driver);
        coverage.merge(report);
        tests.push(test_run(name, &captured, failure_detail, units));
    }
    let subject = MatrixProgram {
        program: &program,
        checked,
        units,
    };
    let matrix_runs = matrix
        .map(|scenario| run_matrices(subject, &selected, (seed, profile, allowance), scenario))
        .transpose()?
        .unwrap_or_default();
    Ok(ObservedTestOutcome {
        outcome: TestOutcome { tests },
        coverage,
        matrices: matrix_runs.matrices,
        matrix_refusal: matrix_runs.refusal,
        matrix_interrupted: matrix_runs.interrupted,
        matrix_usage: matrix_runs.usage,
    })
}

fn test_run(
    name: String,
    captured: &[u8],
    failure_detail: Option<crate::interp::Panic>,
    units: &[ModuleUnit<'_>],
) -> TestRun {
    let failure = failure_detail
        .as_ref()
        .map(|failure| render_panic(failure, units));
    TestRun {
        name,
        output: String::from_utf8_lossy(captured).into_owned(),
        failure,
        failure_detail,
    }
}

fn run_matrices(
    subject: MatrixProgram<'_>,
    selected: &[usize],
    (seed, profile, allowance): (u64, crate::execution::ExecutionProfile, &Allowance),
    (world, options): (&SimulationWorld, MatrixOptions),
) -> Result<MatrixRuns, String> {
    let mut runs = MatrixRuns::default();
    let mut ledger = bounds::Ledger::new(options)?;
    for (position, &index) in selected.iter().enumerate() {
        let name = &subject.checked.world.tests[index].name;
        let start = ledger.usage.report_bytes;
        let mut outcome = fault_matrix::run_with_ledger(
            subject,
            fault_matrix::MatrixRequest {
                test: index,
                seed,
                profile,
                world,
                options,
                allowance,
                assess_publication: None,
            },
            &mut ledger,
            Some(name),
        )?;
        if let Some(report) = outcome.report.take() {
            let prepared = bounds::reserve(&mut runs.matrices, 1).and_then(|()| bounds::text(name));
            match prepared {
                Ok(test) => runs.matrices.push(TestMatrix {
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
                    outcome.refusal = Some(fault_matrix::AggregateRefusal {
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
        if let Some(mut refusal) = outcome.refusal {
            refusal.pending_tests = selected.len() - position - 1;
            refusal.usage = ledger.usage;
            runs.refusal = Some(refusal);
            runs.interrupted = outcome.interrupted;
            break;
        }
    }
    runs.usage = Some(ledger.usage);
    Ok(runs)
}
