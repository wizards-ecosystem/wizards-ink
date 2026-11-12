use std::path::Path;
use std::process::ExitCode;

use wizc::authority::audit::{Mode, audited};
use wizc::authority::{AuditLog, Launch};
use wizc::interp::RunOutcome;

use super::{
    Analyzed, ExecutionArgs, Format, analyze, analyze_with_manifest, audit, fail, observations,
    output, report_clean, units,
};

pub(super) struct RunSettings<'directory> {
    pub(super) seed: Option<u64>,
    pub(super) execution: ExecutionArgs,
    pub(super) observation_directory: Option<&'directory Path>,
    pub(super) audit: Option<&'directory Path>,
}

#[expect(clippy::too_many_lines, reason = "one launch sequence")]
pub(super) fn run(
    file: Option<&Path>,
    args: Vec<String>,
    allow: &[String],
    deny_all: bool,
    settings: RunSettings<'_>,
) -> ExitCode {
    let RunSettings {
        seed,
        execution,
        observation_directory,
        audit: audit_path,
    } = settings;
    let profile = match execution.profile() {
        Ok(profile) => profile,
        Err(error) => return fail(Format::Human, error),
    };
    // Every run has a seed ([ADR-0030]).
    let seed = seed.unwrap_or_else(wizc::interp::eval::fresh_seed);
    let (analyzed, manifest) = if audit_path.is_some() {
        match analyze_with_manifest(file, Format::Human) {
            Ok((analyzed, manifest)) => (analyzed, Some(manifest)),
            Err(code) => return code,
        }
    } else {
        match analyze(file, Format::Human) {
            Ok(analyzed) => (analyzed, None),
            Err(code) => return code,
        }
    };
    match report_clean(&analyzed) {
        Ok(true) => {}
        Ok(false) => return ExitCode::FAILURE,
        Err(error) => return fail(Format::Human, error),
    }
    let (launch, mode) = match permitted(&analyzed, allow, deny_all) {
        Ok((launch, mode)) => {
            if mode == Mode::Restricted && launch.grants("process") {
                eprintln!("{UNCONFINED_CHILD}");
            }
            (launch, mode)
        }
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::FAILURE;
        }
    };
    let launch = match locked_sources(file) {
        Ok(Some(sources)) => launch.with_components(sources),
        Ok(None) => launch,
        Err(error) => return fail(Format::Human, error),
    };
    let what = match file {
        Some(file) => file.display().to_string(),
        None => ".".to_string(),
    };
    if analyzed.checked.main_fn().is_none() {
        eprintln!("error: `{what}` has no `fn main()`: `wzi test` runs a file's test blocks");
        return ExitCode::FAILURE;
    }
    let mut program_args = vec![what];
    program_args.extend(args);
    let units = units(&analyzed.modules);
    let destination = match observation_directory
        .map(observations::Destination::prepare)
        .transpose()
    {
        Ok(destination) => destination,
        Err(error) => {
            eprintln!("error: observation destination: {error}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(error) = wizc::runtime::host::signals::install() {
        eprintln!("error: signal handlers: {error}");
        return ExitCode::FAILURE;
    }
    let mut log = audit_path.map(|_| {
        let mut log = AuditLog::new(mode, &units);
        log.minted(&launch, analyzed.checked.entry());
        log
    });
    let mut observation_error = None;
    let outcome = {
        let mut stdout = std::io::stdout();
        let mut stderr = std::io::stderr();
        let mut driver =
            wizc::runtime::ProductionDriver::new(program_args, seed, &mut stdout, &mut stderr);
        if let Some(destination) = &destination {
            use wizc::runtime::observations::{Backend, Collector, Limits, ObservedDriver, Timing};
            let collector = Collector::new(
                &units,
                Backend::Vm,
                seed,
                profile,
                Timing::Monotonic,
                Limits::default(),
            );
            let mut observed = ObservedDriver::new(&mut driver, collector);
            let outcome = audited(&mut observed, log.as_mut(), |driver| {
                wizc::vm::run_main_with_profile(&analyzed.checked, &units, &launch, driver, profile)
            });
            observed.collector.finish(&outcome);
            observation_error = destination.publish(&observed.collector).err();
            outcome
        } else {
            audited(&mut driver, log.as_mut(), |driver| {
                wizc::vm::run_main_with_profile(&analyzed.checked, &units, &launch, driver, profile)
            })
        }
    };
    let audit_failed = audit::publish(audit_path, log, manifest);
    let code = report_outcome(&analyzed, &outcome, seed, observation_error.as_ref());
    if audit_failed && outcome.code == 0 && observation_error.is_none() {
        return ExitCode::FAILURE;
    }
    code
}

/// The native libraries and component artifacts the project's lock holds, which a launch loads bindings and components from.
pub(super) fn locked_sources(
    file: Option<&Path>,
) -> Result<Option<wizc::foreign::component::Sources>, wizc::compiler_control::CompilerError> {
    let root = match file {
        None => Path::new("."),
        Some(path) if path.is_dir() => path,
        Some(_) => return Ok(None),
    };
    let request = wizc::compiler_control::CompilerRequest::new(
        wizc::compiler_control::CompilerProfile::default(),
    );
    wizc::package::launch_sources(&request, root)
}

pub(super) fn build(file: Option<&Path>, output: &Path) -> ExitCode {
    let analyzed = match analyze(file, Format::Human) {
        Ok(analyzed) => analyzed,
        Err(code) => return code,
    };
    match report_clean(&analyzed) {
        Ok(true) => {}
        Ok(false) => return ExitCode::FAILURE,
        Err(error) => return fail(Format::Human, error),
    }
    let units = units(&analyzed.modules);
    let bytes = match wizc::artifact::build(&analyzed.checked, &units) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::FAILURE;
        }
    };
    let publication = match output::publish_new(output, &bytes) {
        Ok(publication) => publication,
        Err(failure) => {
            eprintln!("error: {}", failure.message());
            return ExitCode::FAILURE;
        }
    };
    publication.report();
    println!("wrote {} bytes to {}", bytes.len(), output.display());
    ExitCode::SUCCESS
}

/// Why a `--allow` flag could not be read, in the words every frontend uses.
pub(super) fn allowance_error(error: &wizc::authority::AllowanceError) -> String {
    use wizc::authority::AllowanceError;
    match error {
        AllowanceError::Unknown(grant) => format!(
            "error: no effect named `{grant}`: `wzi effects` lists what this program declares"
        ),
        AllowanceError::NoTarget(_) | AllowanceError::Target { .. } => format!("error: {error}"),
    }
}

/// The root capability `main` receives after `--allow` narrowing at launch ([docs/design/authority.md]).
fn permitted(
    analyzed: &Analyzed,
    allow: &[String],
    deny_all: bool,
) -> Result<(Launch, Mode), String> {
    use wizc::authority::{Allowance, LaunchRefusal};
    let allowance = Allowance::parse(analyzed.checked.world(), allow, deny_all)
        .map_err(|error| allowance_error(&error))?;
    match Launch::authorize(&analyzed.checked, &allowance) {
        Ok(launch) => Ok((launch, allowance.mode())),
        Err(LaunchRefusal { withheld }) => Err(withheld.explain("this program", "uses")),
    }
}

const UNCONFINED_CHILD: &str = "warning[unconfined-child]: this launch grants `process`, and a child process runs with this host's authority; none of the other grants confine it";

fn report_outcome(
    analyzed: &Analyzed,
    outcome: &RunOutcome,
    seed: u64,
    observation_error: Option<&observations::Error>,
) -> ExitCode {
    if let Some(error) = &outcome.entry_error {
        eprint!("{error}");
    }
    if let Some(failure) = &outcome.failure {
        eprint!("{failure}");
        if uses_random(analyzed) {
            eprintln!("  reproduce with --seed {seed}");
        }
    }
    if let Some(error) = observation_error {
        eprintln!(
            "error: observation publication (guest exit {}): {error}",
            outcome.code
        );
    }
    ExitCode::from(if outcome.code == 0 && observation_error.is_some() {
        1
    } else {
        outcome.code
    })
}

/// Whether anything this program can reach draws from `std.random`.
fn uses_random(analyzed: &Analyzed) -> bool {
    let world = analyzed.checked.world();
    let Some(random) = world.effects.lookup("random") else {
        return false;
    };
    analyzed.checked.main_fn().is_some_and(|id| {
        analyzed.checked.effects().fns[id.0 as usize]
            .ground
            .contains(random)
    })
}
