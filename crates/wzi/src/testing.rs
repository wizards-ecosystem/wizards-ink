use std::path::PathBuf;
use std::process::ExitCode;

use wizc::authority::AuditLog;
use wizc::check::Checked;
use wizc::execution::ExecutionProfile;
use wizc::interp;
use wizc::interp::{ModuleUnit, TestOutcome};
use wizc::vm::fault_matrix::{
    AggregatePhase, AggregateRefusal, CaseReport, MatrixOptions, SimulationWorld,
};
use wizc::vm::{ObservedTestOutcome, TestMatrix};

use super::{
    Analyzed, ExecutionArgs, Failure, Format, allowance_error, analyze, analyze_with_manifest,
    audit, exit_code, fail, locked_sources, plural, rendered_diagnostics, units,
};

#[derive(clap::Args)]
pub(super) struct TestRun {
    /// Seed every `std.random` draw
    #[arg(long)]
    seed: Option<u64>,
    #[command(flatten)]
    execution: ExecutionArgs,
    /// Entry file, or a whole project when omitted
    file: Option<PathBuf>,
    /// Shrink what the tests may do, exactly as for `run`: a test that
    /// needs more than the grant stops the run before any test starts
    #[arg(long)]
    allow: Vec<String>,
    /// Grant nothing at all
    #[arg(long)]
    deny_all: bool,
    /// Write a run report of the authority the tests used to this new file, aggregated per test block
    #[arg(long, conflicts_with = "fault_matrix")]
    audit: Option<PathBuf>,
    /// Run only the tests whose name contains this
    #[arg(long)]
    filter: Option<String>,
    /// Show what tests printed even when they pass
    #[arg(long)]
    nocapture: bool,
    #[arg(long)]
    json: bool,
    /// Report VM instructions, branches and compiler-declared failure paths
    #[arg(long)]
    coverage: bool,
    /// Run fresh simulated single-fault cases and independently replay them
    #[arg(long)]
    fault_matrix: bool,
    /// Initial simulation world JSON for the fault matrix
    #[arg(long, requires = "fault_matrix")]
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

pub(super) fn test(run: &TestRun, offline: bool) -> ExitCode {
    match run_selected_tests(run, offline) {
        Ok(code) => code,
        Err(failure) => fail(Format::of(run.json), failure),
    }
}

fn run_selected_tests(run: &TestRun, offline: bool) -> Result<ExitCode, Failure> {
    let matrix_options = matrix_options(run)?;
    let world = simulation_world(run)?;
    let profile = run.execution.profile()?;
    let filter = run.filter.as_deref();
    let seed = run.seed.unwrap_or_else(wizc::interp::eval::fresh_seed);
    let format = Format::of(run.json);
    let (analyzed, manifest) = if run.audit.is_some() {
        match analyze_with_manifest(run.file.as_deref(), format, offline) {
            Ok((analyzed, manifest)) => (analyzed, Some(manifest)),
            Err(code) => return Ok(code),
        }
    } else {
        match analyze(run.file.as_deref(), format, offline) {
            Ok(analyzed) => (analyzed, None),
            Err(code) => return Ok(code),
        }
    };
    if report_refusing_diagnostics(&analyzed, run.json)? {
        return Ok(ExitCode::FAILURE);
    }

    let units = units(&analyzed.modules);
    let total = analyzed.checked.world().tests.len();
    let selected = interp::selected(&analyzed.checked, filter);
    let running = selected.len();
    // A filter nothing matches must not report a clean run of no tests.
    if let Some(text) = filter
        && running == 0
    {
        return Err(Failure::Message {
            code: "no-test-matches",
            message: format!(
                "no test matches `{text}`: there {} {total} here",
                if total == 1 { "is" } else { "are" }
            ),
        });
    }
    let launched = locked_sources(run.file.as_deref(), &analyzed.modules)?;
    let allowance = tests_permitted(&analyzed, &selected, &run.allow, run.deny_all)?
        .with_locked(launched.sources);
    if !run.json {
        println!("running {running} test{}", plural(running));
    }
    let mut log = run
        .audit
        .as_ref()
        .map(|_| AuditLog::new(allowance.mode(), &units).acknowledging(launched.acknowledged));
    let passed = (|| -> Result<bool, Failure> {
        let observations = if run.coverage || run.fault_matrix {
            let matrix = run.fault_matrix.then_some((&world, matrix_options));
            let observed = wizc::vm::run_tests_observed_launched(
                &analyzed.checked,
                &units,
                seed,
                filter,
                profile,
                matrix,
                &allowance,
                log.as_mut(),
            )
            .map_err(execution_preparation)?;
            Some(observed)
        } else {
            None
        };
        let outcome = match &observations {
            Some(observed) => &observed.outcome,
            None => &wizc::vm::run_tests_launched(
                &analyzed.checked,
                &units,
                seed,
                filter,
                profile,
                &allowance,
                log.as_mut(),
            )
            .map_err(|error| execution_preparation(error.to_string()))?,
        };
        let complete = observations.as_ref().is_none_or(observations_complete);
        if run.json {
            print_results_json(outcome, observations.as_ref(), seed, profile);
        } else {
            let printed_later = observations.is_some();
            print_results(
                outcome,
                run.nocapture,
                filter.map(|_| total - running),
                (!printed_later).then_some(seed),
            );
            if let Some(observed) = &observations {
                print_observations(observed, &analyzed.checked, &units, seed);
            }
        }
        Ok(outcome.failed() == 0 && complete)
    })();
    let written = match (&run.audit, log, manifest) {
        (Some(path), Some(log), Some(manifest)) => audit::write(path, &log.report(manifest)),
        _ => Ok(()),
    };
    let passed = passed?;
    written?;
    Ok(exit_code(passed))
}

fn matrix_options(run: &TestRun) -> Result<MatrixOptions, Failure> {
    let options = MatrixOptions {
        steps_per_phase: run
            .matrix_steps_per_phase
            .unwrap_or(MatrixOptions::DEFAULT_STEPS_PER_PHASE),
        max_fault_cases: run
            .matrix_max_cases
            .unwrap_or(MatrixOptions::DEFAULT_MAX_FAULT_CASES),
        aggregate_steps_per_phase: run
            .matrix_total_steps_per_phase
            .unwrap_or(MatrixOptions::DEFAULT_AGGREGATE_STEPS),
        max_report_bytes: run
            .matrix_report_bytes
            .unwrap_or(MatrixOptions::DEFAULT_REPORT_BYTES),
    };
    if run.fault_matrix
        && let Err(message) = options.validate()
    {
        return Err(Failure::Message {
            code: "matrix-configuration",
            message,
        });
    }
    Ok(options)
}

fn simulation_world(run: &TestRun) -> Result<SimulationWorld, Failure> {
    let Some(path) = run.simulation.as_ref() else {
        return Ok(SimulationWorld::default());
    };
    std::fs::read_to_string(path)
        .map_err(|error| format!("{}: {error}", path.display()))
        .and_then(|text| SimulationWorld::from_json(&text))
        .map_err(|message| Failure::Message {
            code: "simulation-configuration",
            message,
        })
}

// Under `--json` diagnostics print only when no results follow: one JSON document on stdout.
fn report_refusing_diagnostics(analyzed: &Analyzed, json: bool) -> Result<bool, Failure> {
    let found = analyzed.session_diagnostics()?;
    let refusing = found
        .iter()
        .any(|entry| entry.diagnostic.severity == wizc::diagnostics::Severity::Error);
    if !json {
        eprint!("{}", rendered_diagnostics(&analyzed.modules, &found)?);
    } else if refusing {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({ "diagnostics": found }))
                .expect("diagnostics serialize")
        );
    }
    Ok(refusing)
}

fn tests_permitted(
    analyzed: &Analyzed,
    selected: &[usize],
    allow: &[String],
    deny_all: bool,
) -> Result<wizc::authority::Allowance, Failure> {
    use wizc::authority::Allowance;
    let world = analyzed.checked.world();
    let allowance = Allowance::parse(world, allow, deny_all).map_err(|error| Failure::Message {
        code: "bad-allowance",
        message: allowance_error(&error),
    })?;
    let mut withheld = wizc::authority::Withheld::default();
    for index in selected {
        withheld.absorb(allowance.missing(world, &analyzed.checked.effects().tests[*index]));
    }
    if withheld.is_empty() {
        super::run::warn_unconfined_child(allowance.mode(), allowance.permits(world, "process"));
        return Ok(allowance);
    }
    Err(Failure::Message {
        code: "authority-withheld",
        message: withheld
            .explain("these tests", "use")
            .trim_start_matches("error: ")
            .to_string(),
    })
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
) {
    let results: Vec<serde_json::Value> = outcome
        .tests
        .iter()
        .map(|test| {
            serde_json::json!({
                "test": test.name,
                "passed": test.failure.is_none(),
                "output": test.output,
                "report": test.failure,
                "failure_detail": test.failure_detail.as_ref().map(interp::Panic::to_json),
                "seed": seed,
            })
        })
        .collect();
    let payload = if let Some(observed) = observations {
        serde_json::json!({
            "schemaVersion": 2,
            "backend": "vm",
            "seed": seed,
            "executionProfile": { "maxCallDepth": profile.max_call_depth() },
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
    println!(
        "{}",
        serde_json::to_string_pretty(&payload).expect("results serialize")
    );
}

fn print_results(
    outcome: &TestOutcome,
    nocapture: bool,
    filtered_out: Option<usize>,
    seed: Option<u64>,
) {
    for test in &outcome.tests {
        let verdict = if test.failure.is_none() {
            "ok"
        } else {
            "FAILED"
        };
        println!("test {} ... {verdict}", test.name);
    }
    for test in &outcome.tests {
        let Some(failure) = &test.failure else {
            continue;
        };
        println!("\n---- {} ----", test.name);
        print_indented(&test.output);
        print_indented(failure);
    }
    if nocapture {
        for test in &outcome.tests {
            if test.failure.is_some() || test.output.is_empty() {
                continue;
            }
            println!("\n---- {} ----", test.name);
            print_indented(&test.output);
        }
    }
    let failed = outcome.failed();
    println!(
        "\ntest result: {}. {} passed; {failed} failed{}",
        if failed == 0 { "ok" } else { "FAILED" },
        outcome.passed(),
        match filtered_out {
            Some(count) => format!("; {count} filtered out"),
            None => String::new(),
        },
    );
    if failed > 0
        && let Some(seed) = seed
    {
        println!("seed: {seed}");
    }
}

fn print_observations(
    observed: &ObservedTestOutcome,
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    seed: u64,
) {
    print_coverage(&observed.coverage, seed);
    if let Some(refusal) = &observed.matrix_refusal {
        print_matrix_refusal(refusal, checked, units);
    }
    if let Some(facts) = &observed.matrix_interrupted {
        if let Some(failure) = &facts.failure {
            println!("  interrupted guest failure:");
            print_indented(&interp::render_panic(failure, units));
        }
        println!(
            "  interrupted cleanup complete {}; unfinished bodies {:?}; publication: unassessed (incomplete facts)",
            facts.coverage.cleanup_complete, facts.coverage.unfinished_bodies
        );
    }
    for entry in &observed.matrices {
        print_matrix(entry, units);
    }
}

fn print_indented(text: &str) {
    for line in text.lines() {
        println!("    {line}");
    }
}

fn print_coverage(report: &wizc::vm::coverage::Report, seed: u64) {
    println!(
        "coverage: {}/{} instructions; {}/{} branch outcomes",
        report.executed_instructions,
        report.total_instructions,
        report.exercised_branch_outcomes,
        report.total_branch_outcomes
    );
    println!("seed: {seed}");
    for summary in &report.failure_kinds {
        println!(
            "failure {}: {} declared; {} consulted; {} failed",
            summary.kind, summary.declared, summary.consulted, summary.failed
        );
    }
    for summary in &report.failure_kinds {
        unexercised_sites(report, &summary.kind);
    }
    if !report.cleanup_complete {
        println!(
            "coverage incomplete: cleanup did not complete; unfinished bodies {:?}",
            report.unfinished_bodies
        );
    }
    for error in &report.origin_errors {
        println!("coverage incomplete: {error}");
    }
}

fn print_matrix_refusal(refusal: &AggregateRefusal, checked: &Checked, units: &[ModuleUnit<'_>]) {
    let phase = match refusal.phase {
        AggregatePhase::Baseline => "baseline",
        AggregatePhase::Case => "injected case",
        AggregatePhase::Replay => "replay",
        AggregatePhase::ReportAdmission => "report admission",
    };
    let test = &checked.world().tests[refusal.test];
    let module = test.module.0 as usize - wizc::check::world::STD_MODULES;
    let source = &units[module].path;
    print!(
        "fault matrix refused: {} at test {} ({} in {source}); phase {phase}",
        refusal.reason.code(),
        refusal.test + 1,
        test.name,
    );
    match refusal.target_index {
        Some(target) => print!("; target {}", target + 1),
        None => print!("; no target selected"),
    }
    println!("; pending tests {}", refusal.pending_tests);
    match refusal.known_targets {
        Some(targets) => println!(
            "  reachable targets: {targets}; completed pairs: {}; remaining: {}",
            refusal.completed_pairs,
            targets - refusal.completed_pairs
        ),
        None => println!("  remaining target coverage: unknown"),
    }
    println!(
        "  aggregate ordinary {}; cleanup {}; admitted cases {}; completed cases {}; retained logical bytes {}; cleanup incomplete {}",
        refusal.usage.ordinary_steps,
        refusal.usage.cleanup_steps,
        refusal.usage.admitted_cases,
        refusal.usage.completed_cases,
        refusal.usage.report_bytes,
        refusal.cleanup_incomplete
    );
}

fn print_matrix(entry: &TestMatrix, units: &[ModuleUnit<'_>]) {
    println!(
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
    );
    for case in std::iter::once(&entry.matrix.baseline).chain(&entry.matrix.cases) {
        print_matrix_case(case, units);
    }
}

fn unexercised_sites(report: &wizc::vm::coverage::Report, kind: &str) {
    let mut lines = std::collections::BTreeSet::new();
    let mut elsewhere = 0usize;
    for site in report
        .failures
        .iter()
        .filter(|site| site.kind == kind && !site.counts.failed())
    {
        let located = site.module.zip(site.span).and_then(|(module, span)| {
            let index = report
                .sources
                .iter()
                .position(|source| source.module == module && source.name != "<prelude>")?;
            let text = &report.sources[index].source;
            let head = text.get(..span.start as usize).unwrap_or(text);
            let line_ends = head.matches('\n').count() + head.matches('\r').count()
                - head.matches("\r\n").count();
            Some((index, line_ends + 1))
        });
        match located {
            Some(line) => {
                lines.insert(line);
            }
            None => elsewhere += 1,
        }
    }
    if lines.is_empty() && elsewhere == 0 {
        return;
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
    println!("unexercised {kind}: {}", parts.join("; "));
}

fn print_matrix_case(case: &CaseReport, units: &[ModuleUnit<'_>]) {
    if let Some(target) = &case.target {
        println!(
            "  injected occurrence {}: {:?}",
            target.index + 1,
            target.request
        );
    } else {
        println!("  simulated baseline");
    }
    if let Some(failure) = &case.facts.failure {
        println!("  guest failure:");
        print_indented(&interp::render_panic(failure, units));
    }
    if case.uncovered {
        println!("  uncovered: the test passed with the baseline output and exits");
    }
    if let Some(divergence) = &case.replay_divergence {
        println!("  replay divergence: {divergence}");
    }
    if !case.complete {
        println!("  incomplete: {}", case.incomplete_reasons.join(", "));
    }
    let assessment = &case.publication_assessment;
    if !assessment.assessed {
        println!("  publication: unassessed (no program contract supplied)");
    } else if assessment.violations.is_empty() {
        println!("  publication: assessed; no contract violation");
    } else {
        println!("  publication: assessed; contract violated");
        for violation in &assessment.violations {
            println!("    {violation}");
        }
    }
    if let Some(refusal) = &case.facts.refusal {
        println!(
            "  {}: ordinary {}; cleanup {}; cleanup incomplete {}; unfinished bodies {:?}",
            refusal.code,
            case.facts.quota.ordinary_steps,
            case.facts.quota.cleanup_steps,
            refusal.cleanup_incomplete,
            refusal.unfinished_bodies
        );
    }
    for outcome in &case.facts.coverage.host_outcomes {
        println!("  host {:?}: {:?}", outcome.request, outcome.result);
    }
    for change in &case.facts.post_fault_file_changes {
        println!(
            "  post-fault file {}: {:?} -> {:?}",
            change.path, change.before, change.after
        );
    }
    if case.target.is_some() {
        println!(
            "  post-fault stdin: {:?} -> {:?}; nowMs: {:?} -> {}",
            case.facts.fault_stdin, case.facts.stdin, case.facts.fault_now_ms, case.facts.now_ms
        );
    }
}
