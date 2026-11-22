use std::path::Path;
use std::process::ExitCode;

use wizc::authority::audit::{Mode, audited};
use wizc::authority::{AuditLog, Launch};
use wizc::interp::RunOutcome;

use super::{
    Analyzed, ExecutionArgs, Format, audit, edit, fail, observations, open_clean_session, units,
};

pub(super) struct RunSettings<'directory> {
    pub(super) seed: Option<u64>,
    pub(super) execution: ExecutionArgs,
    pub(super) observation_directory: Option<&'directory Path>,
    pub(super) audit: Option<&'directory Path>,
    pub(super) offline: bool,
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
        offline,
    } = settings;
    let profile = match execution.profile() {
        Ok(profile) => profile,
        Err(error) => return fail(Format::Human, error),
    };
    // Every run has a seed ([ADR-0030]).
    let seed = seed.unwrap_or_else(wizc::interp::eval::fresh_seed);
    let session = match open_clean_session(file, Format::Human, offline) {
        Ok((session, _)) => session,
        Err(code) => return code,
    };
    let manifest = match audit_path
        .map(|_| wizc::authority::manifest(&session))
        .transpose()
    {
        Ok(manifest) => manifest,
        Err(error) => return fail(Format::Human, error),
    };
    let analyzed = Analyzed {
        modules: session.modules,
        checked: session.checked,
    };
    let (launch, mode) = match permitted(&analyzed, allow, deny_all) {
        Ok(permitted) => permitted,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::FAILURE;
        }
    };
    let launched = match locked_sources(file, &analyzed.modules) {
        Ok(launched) => launched,
        Err(error) => return fail(Format::Human, error),
    };
    let launch = match launched.sources {
        Some(sources) => launch.with_components(sources),
        None => launch,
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
        let mut log = AuditLog::new(mode, &units).acknowledging(launched.acknowledged);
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

/// The native libraries and component artifacts the project's lock holds, which a launch loads bindings and components from, and the bindings its `[audit]` table acknowledges.
pub(super) fn locked_sources(
    file: Option<&Path>,
    modules: &[wizc::project::ModuleData],
) -> Result<wizc::package::Launched, wizc::compiler_control::CompilerError> {
    let request = wizc::compiler_control::CompilerRequest::new(
        wizc::compiler_control::CompilerProfile::default(),
    );
    let root = super::package::project_directory(&request, file)?;
    wizc::package::launch_sources(
        &request,
        &root,
        &wizc::foreign::evidence::opaque_bindings(modules),
    )
}

pub(super) fn build(file: Option<&Path>, output: &Path, offline: bool) -> ExitCode {
    let session = match open_clean_session(file, Format::Human, offline) {
        Ok((session, _)) => session,
        Err(code) => return code,
    };
    let units = units(&session.modules);
    let bytes = match wizc::artifact::build(&session.checked, &units) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(failure) = edit::publish_new(output, &bytes) {
        eprintln!("error: {}", failure.message());
        return ExitCode::FAILURE;
    }
    println!("wrote {} bytes to {}", bytes.len(), output.display());
    ExitCode::SUCCESS
}

/// Why a `--allow` flag could not be read, in the words every frontend uses.
pub(super) fn allowance_error(error: &wizc::authority::AllowanceError) -> String {
    use wizc::authority::AllowanceError;
    match error {
        AllowanceError::Unknown(grant) => {
            format!("no effect named `{grant}`: `wzi effects` lists what this program declares")
        }
        AllowanceError::NoTarget(_) | AllowanceError::Target { .. } => error.to_string(),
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
        .map_err(|error| format!("error: {}", allowance_error(&error)))?;
    match Launch::authorize(&analyzed.checked, &analyzed.modules, &allowance) {
        Ok(launch) => {
            warn_unconfined_child(
                allowance.mode(),
                allowance.permits(analyzed.checked.world(), "process"),
            );
            warn_unconfined_native(launch.natives());
            Ok((launch, allowance.mode()))
        }
        Err(LaunchRefusal { withheld }) => Err(withheld.explain("this program", "uses")),
    }
}

/// A restricted launch that grants `process` says so before anything runs ([ADR-0186]).
pub(super) fn warn_unconfined_child(mode: Mode, grants_process: bool) {
    if mode == Mode::Restricted && grants_process {
        eprintln!(
            "warning[unconfined-child]: this launch grants `process`, and a child process runs with this host's authority; none of the other grants confine it"
        );
    }
}

/// A launch that grants a native binding it reaches says so before anything runs ([ADR-0208], [ADR-0212]).
pub(super) fn warn_unconfined_native(natives: &[wizc::authority::NativeReach]) {
    for reach in natives {
        eprintln!(
            "warning[unconfined-native]: this launch grants the {} binding `{}`, which runs with this host's authority; none of the other grants confine it",
            reach.class.name(),
            reach.binding
        );
    }
}

fn report_outcome(
    analyzed: &Analyzed,
    outcome: &RunOutcome,
    seed: u64,
    observation_error: Option<&observations::Error>,
) -> ExitCode {
    if let Some(error) = &outcome.entry_error {
        eprintln!("{error}");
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
