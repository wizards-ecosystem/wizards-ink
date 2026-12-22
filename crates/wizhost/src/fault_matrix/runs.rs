use wizexec::authority::{Allowance, AuditLog};
use wizvm::matrix::MatrixOptions;
use wizvm::testing::{AdmittedTests, TestOutcome};

use super::{
    AggregatePhase, AggregateRefusal, AggregateUsage, CaseFacts, MatrixReport, MatrixRequest,
    SimulationWorld, bounds, run_with_ledger,
};

#[derive(Debug)]
pub struct ObservedTestOutcome {
    pub outcome: TestOutcome,
    pub coverage: wizvm::coverage::Report,
    pub matrices: Vec<TestMatrix>,
    pub matrix_refusal: Option<AggregateRefusal>,
    pub matrix_interrupted: Option<CaseFacts>,
    pub matrix_usage: Option<AggregateUsage>,
}

#[derive(Default)]
struct MatrixRuns {
    matrices: Vec<TestMatrix>,
    refusal: Option<AggregateRefusal>,
    interrupted: Option<CaseFacts>,
    usage: Option<AggregateUsage>,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TestMatrix {
    pub test: String,
    pub matrix: MatrixReport,
}

pub fn run_tests_observed(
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
        let mut outcome = run_with_ledger(
            program,
            MatrixRequest {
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
                    outcome.refusal = Some(AggregateRefusal {
                        reason,
                        phase: AggregatePhase::ReportAdmission,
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
