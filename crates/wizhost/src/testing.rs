//! A test command's settings, its run and what it prints.

use std::num::NonZeroU32;
use std::path::PathBuf;
use std::process::ExitCode;

use wizexec::authority::Launch;
use wizexec::authority::audit::audited;
use wizexec::authority::{Allowance, AuditLog};
use wizexec::execution::ExecutionProfile;
use wizexec::runtime::{RuntimeDriver, ScheduleStrategy, SimulationDriver};
use wizvm::matrix::MatrixOptions;
use wizvm::testing::{TestOutcome, TestRun};

use crate::console::{WriteFailure, out, outln};
use crate::fault_matrix::{
    AggregatePhase, AggregateRefusal, CaseReport, ObservedTestOutcome, SimulationWorld, TestMatrix,
    run_tests_observed,
};
use crate::launch::Launched;
use crate::run::{allowance_error, warn_unconfined_child, warn_unconfined_native};
use crate::{ExecutionArgs, Failure, audit, exit_code, plural};

#[derive(Debug, clap::Args)]
pub struct ObservationArgs {
    /// Report VM instructions, branches and compiler-declared failure paths
    #[arg(long)]
    coverage: bool,
    /// Run fresh simulated single-fault cases and independently replay them
    #[arg(long, conflicts_with = "audit")]
    fault_matrix: bool,
    /// Initial simulation world JSON for schedule samples or the fault matrix
    #[arg(long)]
    simulation: Option<PathBuf>,
    /// Instruction quota for each ordinary and shielded-cleanup matrix phase
    #[arg(long, requires = "fault_matrix")]
    matrix_steps_per_phase: Option<u64>,
    #[arg(
        long,
        requires = "fault_matrix",
        help = "Maximum injected case/replay pairs across all selected matrices"
    )]
    matrix_max_cases: Option<u64>,
    #[arg(
        long,
        requires = "fault_matrix",
        help = "Cumulative instruction quota for each ordinary and shielded-cleanup phase"
    )]
    matrix_total_steps_per_phase: Option<u64>,
    #[arg(
        long,
        requires = "fault_matrix",
        help = "Maximum logical retained matrix payload bytes (not host memory)"
    )]
    matrix_report_bytes: Option<usize>,
}

#[derive(Debug, clap::Args)]
pub struct TestOptions {
    /// Seed `std.random` and select the first sampled schedule
    #[arg(long)]
    seed: Option<u64>,
    /// Run each test under this many simulated PCT schedules and replay each run
    #[arg(long, conflicts_with_all = ["coverage", "fault_matrix"])]
    schedules: Option<NonZeroU32>,
    #[command(flatten)]
    execution: ExecutionArgs,
    /// Shrink what the tests may do, exactly as for `run`: a test that
    /// needs more than the grant stops the run before any test starts
    #[arg(long)]
    allow: Vec<String>,
    /// Grant nothing at all
    #[arg(long)]
    deny_all: bool,
    /// Run only the tests whose name contains this
    #[arg(long)]
    filter: Option<String>,
    /// Show what tests printed even when they pass
    #[arg(long)]
    nocapture: bool,
    /// Emit the results as JSON
    #[arg(long)]
    json: bool,
}

impl ObservationArgs {
    pub fn observing(&self) -> bool {
        self.coverage || self.fault_matrix
    }
}

/// The settings of one test command, checked before its program is read.
#[derive(Debug)]
pub struct Prepared<'args> {
    options: &'args TestOptions,
    observation: &'args ObservationArgs,
    matrix: MatrixOptions,
    world: SimulationWorld,
    profile: ExecutionProfile,
    seed: u64,
}

struct ScheduledResult {
    test: TestRun,
    seed: u64,
    strategy: &'static str,
}

struct ScheduleOutput {
    json: bool,
    nocapture: bool,
    passed: usize,
    failed: usize,
}

impl ScheduleOutput {
    fn new(json: bool, nocapture: bool) -> Result<Self, WriteFailure> {
        if json {
            out!("[")?;
        }
        Ok(Self {
            json,
            nocapture,
            passed: 0,
            failed: 0,
        })
    }

    fn result(&mut self, result: ScheduledResult) -> Result<(), WriteFailure> {
        let test = result.test;
        let passed = test.failure.is_none();
        if self.json {
            let row = serde_json::json!({
                "test": test.name,
                "schedule": result.strategy,
                "seed": result.seed,
                "passed": passed,
                "output": test.output,
                "report": test.failure,
                "failure_detail": test.failure_detail.as_ref().map(wizexec::interp::Panic::to_json),
            });
            let separator = if self.passed + self.failed == 0 {
                "\n"
            } else {
                ",\n"
            };
            out!(
                "{separator}  {}",
                serde_json::to_string(&row).expect("result serializes")
            )?;
        } else {
            let name = format!("{} ({} seed {})", test.name, result.strategy, result.seed);
            outln!("test {name} ... {}", if passed { "ok" } else { "FAILED" })?;
            if let Some(failure) = &test.failure {
                outln!("\n---- {name} ----")?;
                print_indented(&test.output)?;
                print_indented(failure)?;
            } else if self.nocapture && !test.output.is_empty() {
                outln!("\n---- {name} ----")?;
                print_indented(&test.output)?;
            }
        }
        if passed {
            self.passed += 1;
        } else {
            self.failed += 1;
        }
        Ok(())
    }

    fn finish(&self, filtered_out: Option<usize>) -> Result<bool, WriteFailure> {
        if self.json {
            outln!(
                "{}]",
                if self.passed + self.failed == 0 {
                    ""
                } else {
                    "\n"
                }
            )?;
        } else {
            outln!(
                "\ntest result: {}. {} passed; {} failed{}",
                if self.failed == 0 { "ok" } else { "FAILED" },
                self.passed,
                self.failed,
                filtered_out.map_or(String::new(), |count| format!("; {count} filtered out")),
            )?;
        }
        Ok(self.failed == 0)
    }
}

impl Prepared<'_> {
    /// Admits the selected tests, runs them, and prints and records what they did.
    pub fn run<E: From<Failure>>(
        &self,
        program: &wizir::code::Program,
        units: &[impl wizexec::interp::LoadedModule],
        sources: impl FnOnce() -> Result<Launched, E>,
        report: Option<(&std::path::Path, impl serde::Serialize)>,
    ) -> Result<ExitCode, E> {
        let options = self.options;
        let tests = selected_tests(program, options.filter.as_deref())?;
        let launched = sources()?;
        let launch = options.admit(tests, launched.sources)?;
        let mut log = report.as_ref().map(|_| {
            AuditLog::new(launch.allowance().mode(), units).acknowledging(launched.acknowledged)
        });
        let passed = if let Some(schedules) = options.schedules {
            options.execute_schedules(
                &launch,
                &self.world,
                self.seed,
                schedules,
                self.profile,
                log.as_mut(),
            )
        } else if self.observation.observing() {
            let matrix = self
                .observation
                .fault_matrix
                .then_some((&self.world, self.matrix));
            run_tests_observed(self.seed, &launch, self.profile, matrix, log.as_mut())
                .map_err(execution_preparation)
                .and_then(|observed| {
                    options.observed(&launch, &observed, program, self.seed, self.profile)
                })
        } else {
            options.execute(&launch, self.seed, self.profile, log.as_mut())
        };
        let written = match (report, log) {
            (Some((path, manifest)), Some(log)) => audit::write(path, &log.report(manifest)),
            _ => Ok(()),
        };
        let passed = passed?;
        written?;
        Ok(exit_code(passed))
    }
}

impl TestOptions {
    pub fn json(&self) -> bool {
        self.json
    }

    pub fn prepare<'args>(
        &'args self,
        observation: &'args ObservationArgs,
        simulation_sha256: Option<&str>,
    ) -> Result<Prepared<'args>, Failure> {
        if observation.simulation.is_some() && !observation.fault_matrix && self.schedules.is_none()
        {
            return Err(Failure::Message {
                code: "simulation-configuration",
                message: "--simulation requires --fault-matrix or --schedules".to_string(),
            });
        }
        let seed = self.seed.unwrap_or_else(wizexec::runtime::fresh_seed);
        if self
            .schedules
            .is_some_and(|count| seed.checked_add(u64::from(count.get() - 1)).is_none())
        {
            return Err(Failure::Message {
                code: "schedule-configuration",
                message: "schedule seeds exceed the 64-bit range".to_string(),
            });
        }
        Ok(Prepared {
            options: self,
            observation,
            matrix: matrix_options(observation)?,
            world: simulation_world(observation, simulation_sha256)?,
            profile: self.execution.profile()?,
            seed,
        })
    }

    fn observed(
        &self,
        launch: &wizvm::testing::AdmittedTests<'_>,
        observed: &ObservedTestOutcome,
        program: &wizir::code::Program,
        seed: u64,
        profile: ExecutionProfile,
    ) -> Result<bool, Failure> {
        let passed = self.report(launch, &observed.outcome, Some(observed), seed, profile)?;
        if !self.json {
            print_observations(observed, program, seed)?;
        }
        Ok(passed)
    }

    fn admit<'program>(
        &self,
        tests: wizvm::testing::Tests<'program>,
        sources: Option<wizexec::foreign::sources::Sources>,
    ) -> Result<wizvm::testing::AdmittedTests<'program>, Failure> {
        let allowance = Allowance::parse(&self.allow, self.deny_all)
            .map_err(|error| Failure::Message {
                code: "bad-allowance",
                message: allowance_error(&error),
            })?
            .with_locked(sources);
        let running = tests.indices().len();
        let launch = tests_permitted(tests, allowance)?;
        if !self.json {
            outln!("running {running} test{}", plural(running))?;
        }
        Ok(launch)
    }

    fn report(
        &self,
        launch: &wizvm::testing::AdmittedTests<'_>,
        outcome: &TestOutcome,
        observations: Option<&ObservedTestOutcome>,
        seed: u64,
        profile: ExecutionProfile,
    ) -> Result<bool, Failure> {
        let tests = launch.selection();
        if self.json {
            print_results_json(outcome, observations, seed, profile)?;
        } else {
            print_results(
                outcome,
                self.nocapture,
                self.filter
                    .as_ref()
                    .map(|_| tests.total() - tests.indices().len()),
                observations.is_none().then_some(seed),
            )?;
        }
        Ok(outcome.failed() == 0 && observations.is_none_or(observations_complete))
    }

    fn execute(
        &self,
        launch: &wizvm::testing::AdmittedTests<'_>,
        seed: u64,
        profile: ExecutionProfile,
        log: Option<&mut AuditLog>,
    ) -> Result<bool, Failure> {
        let outcome = launch
            .run(seed, profile, log)
            .map_err(|error| execution_preparation(error.to_string()))?;
        self.report(launch, &outcome, None, seed, profile)
    }

    fn execute_schedules(
        &self,
        launch: &wizvm::testing::AdmittedTests<'_>,
        world: &SimulationWorld,
        seed: u64,
        count: NonZeroU32,
        profile: ExecutionProfile,
        mut audit: Option<&mut AuditLog>,
    ) -> Result<bool, Failure> {
        let program = launch.selection().program();
        let mut output = ScheduleOutput::new(self.json, self.nocapture)?;
        for &index in launch.selection().indices() {
            let name = &program.body(program.tests[index]).name;
            let test_launch = Launch::derive_test(program, index, launch.allowance());
            if let Some(log) = audit.as_deref_mut() {
                log.block(name);
                log.minted(&test_launch, program.body(program.tests[index]).module);
            }
            for offset in 0..count.get() {
                let schedule_seed = seed + u64::from(offset);
                let mut fifo = world.driver(schedule_seed, profile);
                fifo.strategy = ScheduleStrategy::Fifo;
                let baseline = simulated_test(
                    program,
                    index,
                    &test_launch,
                    &mut fifo,
                    profile,
                    audit.as_deref_mut(),
                )?;
                let steps = fifo.decisions().len().saturating_sub(1) as u64;
                output.result(ScheduledResult {
                    test: baseline,
                    seed: schedule_seed,
                    strategy: "FIFO",
                })?;
                let mut driver = world.driver(schedule_seed, profile);
                driver.strategy = ScheduleStrategy::Pct {
                    seed: schedule_seed,
                    depth: 3,
                    steps,
                };
                let mut run = simulated_test(
                    program,
                    index,
                    &test_launch,
                    &mut driver,
                    profile,
                    audit.as_deref_mut(),
                )?;
                let mut replay = world.replay(driver.recording());
                let repeated = simulated_test(
                    program,
                    index,
                    &test_launch,
                    &mut replay,
                    profile,
                    audit.as_deref_mut(),
                )?;
                if replay.divergence().is_some()
                    || repeated != run
                    || replay.stderr != driver.stderr
                {
                    run.failure = Some(format!(
                        "schedule replay diverged: {}",
                        replay
                            .divergence()
                            .unwrap_or("observed test result changed")
                    ));
                    run.failure_detail = None;
                }
                output.result(ScheduledResult {
                    test: run,
                    seed: schedule_seed,
                    strategy: "PCT",
                })?;
            }
        }
        let filtered_out = self
            .filter
            .as_ref()
            .map(|_| launch.selection().total() - launch.selection().indices().len());
        Ok(output.finish(filtered_out)?)
    }
}

fn simulated_test(
    program: &wizir::code::Program,
    index: usize,
    launch: &Launch,
    driver: &mut SimulationDriver,
    profile: ExecutionProfile,
    audit: Option<&mut AuditLog>,
) -> Result<TestRun, Failure> {
    let failure = audited(driver, audit, |driver| {
        let mut vm = wizvm::Vm::start(program, driver, profile)?;
        Ok::<_, wizexec::interp::ExecutionError>(
            vm.call_test_launched(index, launch)
                .err()
                .map(|failure| *failure),
        )
    })
    .map_err(|error| execution_preparation(error.to_string()))?;
    driver
        .finish()
        .map_err(|error| execution_preparation(error.to_string()))?;
    let name = program.body(program.tests[index]).name.clone();
    let rendered = failure
        .as_ref()
        .map(|failure| wizexec::interp::report::render_with(failure, &program.locations));
    Ok(TestRun {
        name,
        output: driver.stdout_text(),
        failure: rendered,
        failure_detail: failure,
    })
}

fn matrix_options(observation: &ObservationArgs) -> Result<MatrixOptions, Failure> {
    let options = MatrixOptions {
        steps_per_phase: observation
            .matrix_steps_per_phase
            .unwrap_or(MatrixOptions::DEFAULT_STEPS_PER_PHASE),
        max_fault_cases: observation
            .matrix_max_cases
            .unwrap_or(MatrixOptions::DEFAULT_MAX_FAULT_CASES),
        aggregate_steps_per_phase: observation
            .matrix_total_steps_per_phase
            .unwrap_or(MatrixOptions::DEFAULT_AGGREGATE_STEPS),
        max_report_bytes: observation
            .matrix_report_bytes
            .unwrap_or(MatrixOptions::DEFAULT_REPORT_BYTES),
    };
    if observation.fault_matrix
        && let Err(message) = options.validate()
    {
        return Err(Failure::Message {
            code: "matrix-configuration",
            message,
        });
    }
    Ok(options)
}

pub fn read_simulation(
    path: &std::path::Path,
    digest: Option<&str>,
) -> Result<(String, SimulationWorld), String> {
    let text = std::fs::read(path)
        .and_then(wizexec::io::utf8)
        .map_err(|error| format!("{}: {}", path.display(), wizexec::io::io_reason(&error)))?;
    if digest.is_some_and(|expected| wizexec::sha256::sha256_hex(text.as_bytes()) != expected) {
        return Err("the staged simulation changed before launch".to_string());
    }
    let world = SimulationWorld::from_json(&text)?;
    Ok((text, world))
}

fn simulation_world(
    observation: &ObservationArgs,
    digest: Option<&str>,
) -> Result<SimulationWorld, Failure> {
    let Some(path) = observation.simulation.as_ref() else {
        return Ok(SimulationWorld::default());
    };
    read_simulation(path, digest)
        .map(|(_, world)| world)
        .map_err(|message| Failure::Message {
            code: "simulation-configuration",
            message,
        })
}

fn selected_tests<'program>(
    program: &'program wizir::code::Program,
    filter: Option<&str>,
) -> Result<wizvm::testing::Tests<'program>, Failure> {
    let tests = wizvm::testing::Tests::select(program, filter);
    if let Some(text) = filter
        && tests.indices().is_empty()
    {
        let total = tests.total();
        return Err(Failure::Message {
            code: "no-test-matches",
            message: format!(
                "no test matches `{text}`: there {} {total} here",
                if total == 1 { "is" } else { "are" }
            ),
        });
    }
    Ok(tests)
}

fn tests_permitted(
    tests: wizvm::testing::Tests<'_>,
    allowance: Allowance,
) -> Result<wizvm::testing::AdmittedTests<'_>, Failure> {
    match tests.admit(allowance) {
        Ok((launch, natives)) => {
            let allowance = launch.allowance();
            warn_unconfined_child(allowance.mode(), allowance.permits("process"))?;
            warn_unconfined_native(&natives)?;
            Ok(launch)
        }
        Err(refusal) => Err(Failure::Message {
            code: "authority-withheld",
            message: refusal
                .withheld
                .explain("these tests", "use")
                .trim_start_matches("error: ")
                .to_string(),
        }),
    }
}

fn execution_preparation(message: String) -> Failure {
    Failure::Message {
        code: "execution-preparation",
        message,
    }
}

fn observations_complete(observed: &ObservedTestOutcome) -> bool {
    observed.matrix_refusal.is_none()
        && observed.matrices.iter().all(|entry| entry.matrix.complete)
        && observed.coverage.cleanup_complete
        && observed.coverage.origin_errors.is_empty()
}

fn print_results_json(
    outcome: &TestOutcome,
    observations: Option<&ObservedTestOutcome>,
    seed: u64,
    profile: ExecutionProfile,
) -> Result<(), WriteFailure> {
    let results: Vec<serde_json::Value> = outcome
        .tests
        .iter()
        .map(|test| {
            serde_json::json!({
                "test": test.name,
                "passed": test.failure.is_none(),
                "output": test.output,
                "report": test.failure,
                "failure_detail": test.failure_detail.as_ref().map(wizexec::interp::Panic::to_json),
                "seed": seed,
            })
        })
        .collect();
    let payload = if let Some(observed) = observations {
        serde_json::json!({
            "schemaVersion": 2,
            "backend": "vm",
            "seed": seed,
            "executionProfile": {
                "maxCallDepth": profile.max_call_depth(),
                "maxMemory": profile.max_memory(),
            },
            "results": results,
            "coverage": observed.coverage,
            "matrices": observed.matrices,
            "matrixRefusal": observed.matrix_refusal,
            "matrixInterrupted": observed.matrix_interrupted,
            "matrixUsage": observed.matrix_usage,
        })
    } else {
        serde_json::Value::Array(results)
    };
    outln!(
        "{}",
        serde_json::to_string_pretty(&payload).expect("results serialize")
    )?;
    Ok(())
}

fn print_results(
    outcome: &TestOutcome,
    nocapture: bool,
    filtered_out: Option<usize>,
    seed: Option<u64>,
) -> Result<(), WriteFailure> {
    for test in &outcome.tests {
        let verdict = if test.failure.is_none() {
            "ok"
        } else {
            "FAILED"
        };
        outln!("test {} ... {verdict}", test.name)?;
    }
    for test in &outcome.tests {
        let Some(failure) = &test.failure else {
            continue;
        };
        outln!("\n---- {} ----", test.name)?;
        print_indented(&test.output)?;
        print_indented(failure)?;
    }
    if nocapture {
        for test in &outcome.tests {
            if test.failure.is_some() || test.output.is_empty() {
                continue;
            }
            outln!("\n---- {} ----", test.name)?;
            print_indented(&test.output)?;
        }
    }
    let failed = outcome.failed();
    outln!(
        "\ntest result: {}. {} passed; {failed} failed{}",
        if failed == 0 { "ok" } else { "FAILED" },
        outcome.passed(),
        match filtered_out {
            Some(count) => format!("; {count} filtered out"),
            None => String::new(),
        },
    )?;
    if failed > 0
        && let Some(seed) = seed
    {
        outln!("seed: {seed}")?;
    }
    Ok(())
}

fn print_observations(
    observed: &ObservedTestOutcome,
    program: &wizir::code::Program,
    seed: u64,
) -> Result<(), WriteFailure> {
    print_coverage(&observed.coverage, seed)?;
    if let Some(refusal) = &observed.matrix_refusal {
        print_matrix_refusal(refusal, program)?;
    }
    if let Some(facts) = &observed.matrix_interrupted {
        if let Some(failure) = &facts.failure {
            outln!("  interrupted guest failure:")?;
            print_indented(&wizexec::interp::report::render_with(
                failure,
                &program.locations,
            ))?;
        }
        outln!(
            "  interrupted cleanup complete {}; unfinished bodies {:?}; publication: unassessed (incomplete facts)",
            facts.coverage.cleanup_complete,
            facts.coverage.unfinished_bodies
        )?;
    }
    for entry in &observed.matrices {
        print_matrix(entry, &program.locations)?;
    }
    Ok(())
}

fn print_indented(text: &str) -> Result<(), WriteFailure> {
    for line in text.lines() {
        outln!("    {line}")?;
    }
    Ok(())
}

fn print_coverage(report: &wizvm::coverage::Report, seed: u64) -> Result<(), WriteFailure> {
    outln!(
        "coverage: {}/{} instructions; {}/{} branch outcomes",
        report.executed_instructions,
        report.total_instructions,
        report.exercised_branch_outcomes,
        report.total_branch_outcomes
    )?;
    outln!("seed: {seed}")?;
    for summary in &report.failure_kinds {
        outln!(
            "failure {}: {} declared; {} consulted; {} failed",
            summary.kind,
            summary.declared,
            summary.consulted,
            summary.failed
        )?;
    }
    for summary in &report.failure_kinds {
        unexercised_sites(report, &summary.kind)?;
    }
    if !report.cleanup_complete {
        outln!(
            "coverage incomplete: cleanup did not complete; unfinished bodies {:?}",
            report.unfinished_bodies
        )?;
    }
    for error in &report.origin_errors {
        outln!("coverage incomplete: {error}")?;
    }
    Ok(())
}

fn print_matrix_refusal(
    refusal: &AggregateRefusal,
    program: &wizir::code::Program,
) -> Result<(), WriteFailure> {
    let phase = match refusal.phase {
        AggregatePhase::Baseline => "baseline",
        AggregatePhase::Case => "injected case",
        AggregatePhase::Replay => "replay",
        AggregatePhase::ReportAdmission => "report admission",
    };
    let test = program.body(program.tests[refusal.test]);
    let source = program
        .locations
        .module(test.module)
        .map(|(path, _)| path)
        .expect("a verified test has a source location");
    out!(
        "fault matrix refused: {} at test {} ({} in {source}); phase {phase}",
        refusal.reason.code(),
        refusal.test + 1,
        test.name,
    )?;
    match refusal.target_index {
        Some(target) => out!("; target {}", target + 1)?,
        None => out!("; no target selected")?,
    }
    outln!("; pending tests {}", refusal.pending_tests)?;
    match refusal.known_targets {
        Some(targets) => outln!(
            "  reachable targets: {targets}; completed pairs: {}; remaining: {}",
            refusal.completed_pairs,
            targets - refusal.completed_pairs
        )?,
        None => outln!("  remaining target coverage: unknown")?,
    }
    outln!(
        "  aggregate ordinary {}; cleanup {}; admitted cases {}; completed cases {}; retained logical bytes {}; cleanup incomplete {}",
        refusal.usage.ordinary_steps,
        refusal.usage.cleanup_steps,
        refusal.usage.admitted_cases,
        refusal.usage.completed_cases,
        refusal.usage.report_bytes,
        refusal.cleanup_incomplete
    )?;
    Ok(())
}

fn print_matrix(
    entry: &TestMatrix,
    locations: &wizir::run_world::Locations,
) -> Result<(), WriteFailure> {
    outln!(
        "fault matrix {}: {} cases; {} uncovered; {}",
        entry.test,
        entry.matrix.cases.len(),
        entry
            .matrix
            .cases
            .iter()
            .filter(|case| case.uncovered)
            .count(),
        if entry.matrix.execution_replay_complete {
            "execution and replay complete"
        } else {
            "incomplete"
        }
    )?;
    for case in std::iter::once(&entry.matrix.baseline).chain(&entry.matrix.cases) {
        print_matrix_case(case, locations)?;
    }
    Ok(())
}

fn unexercised_sites(report: &wizvm::coverage::Report, kind: &str) -> Result<(), WriteFailure> {
    let wizvm::coverage::UnexercisedSites { lines, elsewhere } = report.unexercised_sites(kind);
    if lines.is_empty() && elsewhere == 0 {
        return Ok(());
    }
    let mut ranges: Vec<(usize, Vec<(usize, usize)>)> = Vec::new();
    for (source, line) in lines {
        match ranges.last_mut() {
            Some((last, spans)) if *last == source => match spans.last_mut() {
                Some(span) if span.1 + 1 == line => span.1 = line,
                _ => spans.push((line, line)),
            },
            _ => ranges.push((source, vec![(line, line)])),
        }
    }
    let mut parts: Vec<String> = ranges
        .iter()
        .map(|(source, spans)| {
            let single = spans.len() == 1 && spans[0].0 == spans[0].1;
            let listed: Vec<String> = spans
                .iter()
                .map(|&(start, end)| {
                    if start == end {
                        start.to_string()
                    } else {
                        format!("{start}-{end}")
                    }
                })
                .collect();
            format!(
                "{} line{} {}",
                report.sources[*source].path,
                if single { "" } else { "s" },
                listed.join(", ")
            )
        })
        .collect();
    if elsewhere > 0 {
        parts.push(format!(
            "{elsewhere} in the prelude or without a source span"
        ));
    }
    outln!("unexercised {kind}: {}", parts.join("; "))?;
    Ok(())
}

fn print_matrix_case(
    case: &CaseReport,
    locations: &wizir::run_world::Locations,
) -> Result<(), WriteFailure> {
    if let Some(target) = &case.target {
        outln!(
            "  injected occurrence {}: {:?}",
            target.index + 1,
            target.request
        )?;
    } else {
        outln!("  simulated baseline")?;
    }
    if let Some(failure) = &case.facts.failure {
        outln!("  guest failure:")?;
        print_indented(&wizexec::interp::report::render_with(failure, locations))?;
    }
    if case.uncovered {
        outln!("  uncovered: the test passed with the baseline output and exits")?;
    }
    if let Some(divergence) = &case.replay_divergence {
        outln!("  replay divergence: {divergence}")?;
    }
    if !case.complete {
        outln!("  incomplete: {}", case.incomplete_reasons.join(", "))?;
    }
    let assessment = &case.publication_assessment;
    if !assessment.assessed {
        outln!("  publication: unassessed (no program contract supplied)")?;
    } else if assessment.violations.is_empty() {
        outln!("  publication: assessed; no contract violation")?;
    } else {
        outln!("  publication: assessed; contract violated")?;
        for violation in &assessment.violations {
            outln!("    {violation}")?;
        }
    }
    if let Some(refusal) = &case.facts.refusal {
        outln!(
            "  {}: ordinary {}; cleanup {}; cleanup incomplete {}; unfinished bodies {:?}",
            refusal.code,
            case.facts.quota.ordinary_steps,
            case.facts.quota.cleanup_steps,
            refusal.cleanup_incomplete,
            refusal.unfinished_bodies
        )?;
    }
    for outcome in &case.facts.coverage.host_outcomes {
        outln!("  host {:?}: {:?}", outcome.request, outcome.result)?;
    }
    for change in &case.facts.post_fault_file_changes {
        outln!(
            "  post-fault file {}: {:?} -> {:?}",
            change.path,
            change.before,
            change.after
        )?;
    }
    if case.target.is_some() {
        outln!(
            "  post-fault stdin: {:?} -> {:?}; nowMs: {:?} -> {}",
            case.facts.fault_stdin,
            case.facts.stdin,
            case.facts.fault_now_ms,
            case.facts.now_ms
        )?;
    }
    Ok(())
}
