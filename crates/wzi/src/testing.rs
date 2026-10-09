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
}

pub(super) fn test(run: &TestRun) -> ExitCode {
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
            print!("{rendered}");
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
    let outcome = if tree_walk {
        interp::run_tests_with_profile(&analyzed.checked, &units, seed, filter, profile)
    } else {
        wizc::vm::run_tests_with_profile(&analyzed.checked, &units, seed, filter, profile)
    };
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
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).expect("results serialize")
        );
        return if failed == 0 {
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
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
