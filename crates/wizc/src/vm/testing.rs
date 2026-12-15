use crate::check::Checked;
use crate::interp::{ModuleUnit, TestOutcome};
use wizexec::authority::{Allowance, AuditLog};
use wizvm::testing::{AdmittedTests, Tests};

use super::compile;
use super::fault_matrix::{self, SimulationWorld, bounds};
use wizvm::matrix::MatrixOptions;

#[derive(Debug)]
pub struct ObservedTestOutcome {
    pub outcome: TestOutcome,
    pub coverage: wizvm::coverage::Report,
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
) -> Result<TestOutcome, wizexec::interp::ExecutionError> {
    run_tests_launched(
        checked,
        units,
        seed,
        filter,
        wizexec::execution::ExecutionProfile::default(),
        &Allowance::default(),
        None,
    )
}

pub fn run_tests_launched(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    seed: u64,
    filter: Option<&str>,
    profile: wizexec::execution::ExecutionProfile,
    allowance: &Allowance,
    audit: Option<&mut AuditLog>,
) -> Result<TestOutcome, wizexec::interp::ExecutionError> {
    let program = compile(checked, units)?;
    Tests::select(&program, filter).run_bounded(seed, profile, allowance, audit)
}

pub fn run_tests_observed_launched(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    seed: u64,
    launch: &AdmittedTests<'_>,
    profile: wizexec::execution::ExecutionProfile,
    matrix: Option<(&SimulationWorld, MatrixOptions)>,
    audit: Option<&mut AuditLog>,
) -> Result<ObservedTestOutcome, String> {
    let tests = launch.selection();
    let program = tests.program();
    if !super::belongs_to(program, checked) {
        return Err(wizexec::interp::ExecutionError::ProgramMismatch.to_string());
    }
    crate::interp::validate_execution(checked, units).map_err(|error| error.to_string())?;
    if !checked.world.fns.iter().all(|function| {
        program
            .world
            .fn_sites
            .contains_key(&(function.module, function.site, 0))
    }) {
        return Err(
            "coverage requires every function, including those no test reaches".to_string(),
        );
    }
    run_tests_observed_image(seed, launch, profile, matrix, audit)
}

pub fn run_tests_observed_image(
    seed: u64,
    launch: &AdmittedTests<'_>,
    profile: wizexec::execution::ExecutionProfile,
    matrix: Option<(&SimulationWorld, MatrixOptions)>,
    audit: Option<&mut AuditLog>,
) -> Result<ObservedTestOutcome, String> {
    if let Some((world, options)) = matrix {
        options.validate()?;
        world.validate_borrowed()?;
    }
    let tests = launch.selection();
    let program = tests.program();
    let (outcome, coverage) = launch.run_with_coverage(seed, profile, audit)?;
    let matrix_runs = matrix
        .map(|scenario| {
            run_matrices(
                program,
                tests.indices(),
                (seed, profile, launch.allowance()),
                scenario,
            )
        })
        .transpose()?
        .unwrap_or_default();
    Ok(ObservedTestOutcome {
        outcome,
        coverage,
        matrices: matrix_runs.matrices,
        matrix_refusal: matrix_runs.refusal,
        matrix_interrupted: matrix_runs.interrupted,
        matrix_usage: matrix_runs.usage,
    })
}

fn run_matrices(
    program: &wizir::code::Program,
    selected: &[usize],
    (seed, profile, allowance): (u64, wizexec::execution::ExecutionProfile, &Allowance),
    (world, options): (&SimulationWorld, MatrixOptions),
) -> Result<MatrixRuns, String> {
    let mut runs = MatrixRuns::default();
    let mut ledger = bounds::Ledger::new(options)?;
    for (position, &index) in selected.iter().enumerate() {
        let name = &program.body(program.tests[index]).name;
        let start = ledger.usage.report_bytes;
        let mut outcome = fault_matrix::run_with_ledger(
            program,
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
