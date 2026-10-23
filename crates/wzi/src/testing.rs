use std::path::PathBuf;
use std::process::ExitCode;

use wizc::interp;

use super::{
    Analyzed, ExecutionArgs, Failure, Format, allowance_error, analyze_at, fail,
    rendered_diagnostics, units,
};

/// The attenuation `run` applies to `main`, applied to the union of the
/// selected test blocks' ground effects.
fn tests_permitted(
    analyzed: &Analyzed,
    selected: &[usize],
    allow: &[String],
    deny_all: bool,
) -> Result<(), Failure> {
    use wizc::authority::Allowance;
    let world = analyzed.checked.world();
    let allowance = Allowance::parse(world, allow, deny_all).map_err(|error| Failure::Message {
        code: "bad-allowance",
        message: allowance_error(&error)
            .trim_start_matches("error: ")
            .to_string(),
    })?;
    let mut needed = wizc::check::effects::EffectSet::new();
    for index in selected {
        needed.extend(&analyzed.checked.effects().tests[*index].ground);
    }
    let missing = allowance.missing(world, &needed);
    if missing.is_empty() {
        return Ok(());
    }
    Err(Failure::Message {
        code: "authority-withheld",
        message: format!(
            "these tests use {}, which you did not allow\n  = help: add {}, or drop the flags to grant everything the program declares",
            missing.join(", "),
            missing
                .iter()
                .map(|effect| format!("--allow {effect}"))
                .collect::<Vec<_>>()
                .join(" ")
        ),
    })
}

#[derive(clap::Args)]
pub(super) struct TestRun {
    /// Seed every `std.random` draw
    #[arg(long)]
    pub(super) seed: Option<u64>,
    #[command(flatten)]
    pub(super) execution: ExecutionArgs,
    pub(super) file: Option<PathBuf>,
    /// Shrink what the tests may do, exactly as for `run`: a test that
    /// needs more than the grant stops the run before any test starts
    #[arg(long)]
    pub(super) allow: Vec<String>,
    /// Grant nothing at all
    #[arg(long)]
    pub(super) deny_all: bool,
    #[arg(long)]
    pub(super) tree_walk: bool,
    /// Run only the tests whose name contains this
    #[arg(long)]
    pub(super) filter: Option<String>,
    /// Show what tests printed even when they pass
    #[arg(long)]
    pub(super) nocapture: bool,
    #[arg(long)]
    pub(super) json: bool,
    /// Report VM instructions, branches and compiler-declared failure paths
    #[arg(long, conflicts_with = "tree_walk")]
    pub(super) coverage: bool,
    /// Run fresh simulated single-fault cases and independently replay them
    #[arg(long, conflicts_with = "tree_walk")]
    pub(super) fault_matrix: bool,
    /// Initial simulation world JSON for the fault matrix
    #[arg(long, requires = "fault_matrix")]
    pub(super) simulation: Option<PathBuf>,
    /// Instruction quota for each ordinary and shielded-cleanup matrix phase
    #[arg(long, requires = "fault_matrix")]
    pub(super) matrix_steps_per_phase: Option<u64>,
    #[arg(
        long,
        requires = "fault_matrix",
        help = "Maximum injected case/replay pairs across all selected matrices"
    )]
    pub(super) matrix_max_cases: Option<u64>,
    #[arg(
        long,
        requires = "fault_matrix",
        help = "Cumulative instruction quota for each ordinary and shielded-cleanup phase"
    )]
    pub(super) matrix_total_steps_per_phase: Option<u64>,
    #[arg(
        long,
        requires = "fault_matrix",
        help = "Maximum logical retained matrix payload bytes (not host memory)"
    )]
    pub(super) matrix_report_bytes: Option<usize>,
}

pub(super) fn test(run: &TestRun) -> ExitCode {
    let observed = run.coverage || run.fault_matrix;
    let matrix_options = wizc::vm::fault_matrix::MatrixOptions {
        steps_per_phase: run
            .matrix_steps_per_phase
            .unwrap_or(wizc::vm::fault_matrix::MatrixOptions::default().steps_per_phase),
        max_fault_cases: run
            .matrix_max_cases
            .unwrap_or(wizc::vm::fault_matrix::MatrixOptions::DEFAULT_MAX_FAULT_CASES),
        aggregate_steps_per_phase: run
            .matrix_total_steps_per_phase
            .unwrap_or(wizc::vm::fault_matrix::MatrixOptions::DEFAULT_AGGREGATE_STEPS),
        max_report_bytes: run
            .matrix_report_bytes
            .unwrap_or(wizc::vm::fault_matrix::MatrixOptions::DEFAULT_REPORT_BYTES),
    };
    if run.fault_matrix
        && let Err(message) = matrix_options.validate()
    {
        return fail(
            Format::of(run.json),
            Failure::Message {
                code: "matrix-configuration",
                message,
            },
        );
    }
    let world = match run.simulation.as_ref() {
        Some(path) => match std::fs::read_to_string(path)
            .map_err(|error| format!("{}: {error}", path.display()))
            .and_then(|text| wizc::vm::fault_matrix::SimulationWorld::from_json(&text))
        {
            Ok(world) => world,
            Err(message) => {
                return fail(
                    Format::of(run.json),
                    Failure::Message {
                        code: "simulation-configuration",
                        message,
                    },
                );
            }
        },
        None => wizc::vm::fault_matrix::SimulationWorld::default(),
    };
    let file = run.file.as_deref();
    let profile = match run.execution.profile() {
        Ok(profile) => profile,
        Err(error) => return fail(Format::of(run.json), error),
    };
    let TestRun {
        tree_walk,
        nocapture,
        json,
        deny_all,
        ..
    } = *run;
    let filter = run.filter.as_deref();
    let allow = run.allow.as_slice();
    let seed = run.seed.unwrap_or_else(wizc::interp::eval::fresh_seed);
    let analyzed = match analyze_at(file, Format::of(json)) {
        Ok(analyzed) => analyzed,
        Err(code) => return code,
    };
    // Under `--json` the answer is the results array, so the diagnostics are a
    // document of their own only when there will be no results: one JSON
    // document on stdout either way, never two.
    let found = match analyzed.session_diagnostics() {
        Ok(found) => found,
        Err(error) => return fail(Format::of(json), error),
    };
    let refusing = found
        .iter()
        .any(|entry| entry.diagnostic.severity == wizc::diagnostics::Severity::Error);
    if refusing || !json {
        if json {
            println!(
                "{}",
                serde_json::to_string_pretty(&found).expect("diagnostics serialize")
            );
        } else {
            let rendered = match rendered_diagnostics(&analyzed.modules, &found) {
                Ok(rendered) => rendered,
                Err(error) => return fail(Format::of(json), error),
            };
            eprint!("{rendered}");
        }
    }
    if refusing {
        return ExitCode::FAILURE;
    }

    let units = units(&analyzed.modules);
    let total = analyzed.checked.world().tests.len();
    let selected = wizc::interp::selected(&analyzed.checked, filter);
    let running = selected.len();
    // A filter nothing matches would otherwise report a clean run of no tests,
    // a green result that proved nothing, which is the one answer a test
    // command must never give.
    if let Some(text) = filter
        && running == 0
    {
        return fail(
            Format::of(json),
            Failure::Message {
                code: "no-test-matches",
                message: format!(
                    "no test matches `{text}`: there {} {total} here",
                    if total == 1 { "is" } else { "are" }
                ),
            },
        );
    }
    if let Err(failure) = tests_permitted(&analyzed, &selected, allow, deny_all) {
        return fail(Format::of(json), failure);
    }
    if !json {
        println!(
            "running {running} test{}",
            if running == 1 { "" } else { "s" }
        );
    }
    let observed_outcome = if observed {
        match wizc::vm::run_tests_observed(
            &analyzed.checked,
            &units,
            seed,
            filter,
            profile,
            run.fault_matrix.then_some((&world, matrix_options)),
        ) {
            Ok(outcome) => Some(outcome),
            Err(message) => {
                return fail(
                    Format::of(json),
                    Failure::Message {
                        code: "execution-preparation",
                        message,
                    },
                );
            }
        }
    } else {
        None
    };
    let (coverage, matrices, matrix_refusal, matrix_interrupted, matrix_usage, outcome) =
        if let Some(observed) = observed_outcome {
            (
                Some(observed.coverage),
                observed.matrices,
                observed.matrix_refusal,
                observed.matrix_interrupted,
                observed.matrix_usage,
                Ok(observed.outcome),
            )
        } else {
            (
                None,
                Vec::new(),
                None,
                None,
                None,
                if tree_walk {
                    interp::run_tests_with_profile(&analyzed.checked, &units, seed, filter, profile)
                } else {
                    wizc::vm::run_tests_with_profile(
                        &analyzed.checked,
                        &units,
                        seed,
                        filter,
                        profile,
                    )
                },
            )
        };
    let matrix_incomplete =
        matrix_refusal.is_some() || matrices.iter().any(|entry| !entry.matrix.complete);
    let coverage_incomplete = coverage
        .as_ref()
        .is_some_and(|report| !report.cleanup_complete || !report.origin_errors.is_empty());
    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(error) => {
            return fail(
                Format::of(json),
                Failure::Message {
                    code: "execution-preparation",
                    message: error.to_string(),
                },
            );
        }
    };
    let failed = outcome.failed();
    if json {
        let payload: Vec<serde_json::Value> = outcome
            .tests
            .iter()
            .map(|test| {
                serde_json::json!({
                    "test": test.name,
                    "passed": test.failure.is_none(),
                    "output": test.output,
                    "report": test.failure,
                    "failure_detail": test.failure_detail.as_ref().map(interp::Panic::to_json),
                })
            })
            .collect();
        let payload = if let Some(coverage) = &coverage {
            serde_json::json!({ "schemaVersion": 2, "backend": "vm", "seed": seed, "executionProfile": { "maxCallDepth": profile.max_call_depth() }, "results": payload, "coverage": coverage, "matrices": matrices, "matrixRefusal": matrix_refusal, "matrixInterrupted": matrix_interrupted, "matrixUsage": matrix_usage })
        } else {
            serde_json::Value::Array(payload)
        };
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).expect("results serialize")
        );
        return if failed == 0 && !matrix_incomplete && !coverage_incomplete {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    // In the order they were written, not grouped by outcome: the results used
    // to be sorted passes-first while everything the tests printed arrived in
    // one earlier block, so the two orders disagreed and neither said which
    // test wrote which line.
    for test in &outcome.tests {
        let verdict = if test.failure.is_none() {
            "ok"
        } else {
            "FAILED"
        };
        println!("test {} ... {verdict}", test.name);
    }
    // What a failing test printed belongs with its failure, and a passing
    // test's output is noise between them. `--nocapture` is for wanting it
    // anyway.
    for test in outcome.tests.iter().filter(|t| t.failure.is_some()) {
        println!("\n---- {} ----", test.name);
        for line in test.output.lines() {
            println!("    {line}");
        }
        for line in test.failure.iter().flat_map(|f| f.lines()) {
            println!("    {line}");
        }
    }
    if nocapture {
        for test in outcome.tests.iter().filter(|t| t.failure.is_none()) {
            if test.output.is_empty() {
                continue;
            }
            println!("\n---- {} ----", test.name);
            for line in test.output.lines() {
                println!("    {line}");
            }
        }
    }
    println!(
        "\ntest result: {}. {} passed; {failed} failed{}",
        if failed == 0 { "ok" } else { "FAILED" },
        outcome.passed(),
        match filter {
            Some(_) => format!("; {} filtered out", total - running),
            None => String::new(),
        },
    );
    if let Some(report) = &coverage {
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
    if let Some(refusal) = matrix_refusal {
        use wizc::vm::fault_matrix::AggregatePhase;
        let phase = match refusal.phase {
            AggregatePhase::Baseline => "baseline",
            AggregatePhase::Case => "injected case",
            AggregatePhase::Replay => "replay",
            AggregatePhase::ReportAdmission => "report admission",
        };
        let test = &analyzed.checked.world().tests[refusal.test];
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
    if let Some(facts) = &matrix_interrupted {
        if let Some(failure) = &facts.failure {
            println!("  interrupted guest failure:");
            for line in interp::render_panic(failure, &units).lines() {
                println!("    {line}");
            }
        }
        println!(
            "  interrupted cleanup complete {}; unfinished bodies {:?}; publication: unassessed (incomplete facts)",
            facts.coverage.cleanup_complete, facts.coverage.unfinished_bodies
        );
    }
    for entry in &matrices {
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
                for line in interp::render_panic(failure, &units).lines() {
                    println!("    {line}");
                }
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
            match &case.publication_assessment {
                assessment if !assessment.assessed => {
                    println!("  publication: unassessed (no program contract supplied)");
                }
                assessment if assessment.violations.is_empty() => {
                    println!("  publication: assessed; no contract violation");
                }
                assessment => {
                    println!("  publication: assessed; contract violated");
                    for violation in &assessment.violations {
                        println!("    {violation}");
                    }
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
                    case.facts.fault_stdin,
                    case.facts.stdin,
                    case.facts.fault_now_ms,
                    case.facts.now_ms
                );
            }
        }
    }
    if failed == 0 && !matrix_incomplete && !coverage_incomplete {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Names the source lines of one kind's declared failure sites whose failure path never ran.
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
            Some((index, head.matches('\n').count() + 1))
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
