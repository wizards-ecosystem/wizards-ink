use std::path::PathBuf;
use std::process::ExitCode;

use wizc::api::Session;
use wizhost::testing::{ObservationArgs, TestOptions};

use super::{Analyzed, Failure, Format, analyze, fail, locked_sources, report_diagnostics, units};

#[derive(clap::Args)]
pub(super) struct TestRun {
    #[command(flatten)]
    options: TestOptions,
    /// Entry file, or a whole project when omitted
    file: Option<PathBuf>,
    /// Write a run report of the authority the tests used to this new file, aggregated per test block
    #[arg(long, conflicts_with = "fault_matrix")]
    audit: Option<PathBuf>,
    #[arg(long, help = super::OFFLINE)]
    offline: bool,
    #[command(flatten)]
    observation: ObservationArgs,
}

pub(super) fn test(run: &TestRun) -> ExitCode {
    match run_selected_tests(run) {
        Ok(code) => code,
        Err(failure) => fail(Format::of(run.options.json()), failure),
    }
}

fn run_selected_tests(run: &TestRun) -> Result<ExitCode, Failure> {
    let prepared = run.options.prepare(&run.observation, None)?;
    let json = run.options.json();
    let (session, manifest) = match analyze(
        run.file.as_deref(),
        Format::of(json),
        run.offline,
        run.audit.is_some(),
    ) {
        Ok(opened) => opened,
        Err(code) => return Ok(code),
    };
    if report_refusing_diagnostics(&session, json)? {
        return Ok(ExitCode::FAILURE);
    }
    let analyzed = Analyzed::from(session);
    let units = units(&analyzed.modules);
    let program = if run.observation.observing() {
        wizc::vm::compile_every(&analyzed.checked, &units)
    } else {
        wizc::vm::compile(&analyzed.checked, &units)
    }
    .map_err(|error| Failure::Message {
        code: "execution-preparation",
        message: error.to_string(),
    })?;
    prepared.run(
        &program,
        &units,
        || Ok(locked_sources(run.file.as_deref(), &analyzed.modules)?),
        run.audit.as_deref().zip(manifest),
    )
}

// Under `--json` diagnostics print only when no results follow: one JSON document on stdout.
fn report_refusing_diagnostics(session: &Session, json: bool) -> Result<bool, Failure> {
    let found = session.diagnostics()?;
    let refusing = found
        .iter()
        .any(|entry| entry.diagnostic.severity == wizc::diagnostics::Severity::Error);
    if !json || refusing {
        report_diagnostics(session, &found, Format::of(json))?;
    }
    Ok(refusing)
}
