use std::path::Path;
use std::process::ExitCode;

use wizc::authority::Launch;
use wizc::interp;

use super::{
    Analyzed, ExecutionArgs, Format, analyze_at, fail, observations, output, report, units,
};

/// Launch-time attenuation: `--allow` shrinks what the program may do before it
/// starts, and what it permits becomes the root capability `main` receives
/// ([docs/design/authority.md]).
fn permitted(analyzed: &Analyzed, allow: &[String], deny_all: bool) -> Result<Launch, String> {
    use wizc::authority::{Allowance, LaunchRefusal};
    let allowance = Allowance::parse(analyzed.checked.world(), allow, deny_all)
        .map_err(|error| allowance_error(&error))?;
    match Launch::authorize(&analyzed.checked, &allowance) {
        Ok(launch) => Ok(launch),
        Err(LaunchRefusal::Withheld(missing)) => Err(format!(
            "error: this program uses {}, which you did not allow\n  = help: add {}, or drop the flags to grant everything it declares",
            missing.join(", "),
            missing
                .iter()
                .map(|effect| format!("--allow {effect}"))
                .collect::<Vec<_>>()
                .join(" ")
        )),
    }
}

pub(super) struct RunSettings<'observation_directory> {
    pub(super) tree_walk: bool,
    pub(super) seed: Option<u64>,
    pub(super) execution: ExecutionArgs,
    pub(super) observation_directory: Option<&'observation_directory Path>,
}

pub(super) fn run(
    file: Option<&Path>,
    args: Vec<String>,
    allow: &[String],
    deny_all: bool,
    settings: RunSettings<'_>,
) -> ExitCode {
    let RunSettings {
        tree_walk,
        seed,
        execution,
        observation_directory,
    } = settings;
    let profile = match execution.profile() {
        Ok(profile) => profile,
        Err(error) => return fail(Format::Human, error),
    };
    // Every run has a seed. Picking one is how a failure is reproduced; not
    // picking one is how a fleet of runs explores
    // ([ADR-0030](../../../docs/decisions/0030-deterministic-simulation.md)).
    let seed = seed.unwrap_or_else(wizc::interp::eval::fresh_seed);
    let analyzed = match analyze_at(file, Format::Human) {
        Ok(a) => a,
        Err(code) => return code,
    };
    match report(&analyzed) {
        Ok(true) => {}
        Ok(false) => return ExitCode::FAILURE,
        Err(error) => return fail(Format::Human, error),
    }
    let launch = match permitted(&analyzed, allow, deny_all) {
        Ok(launch) => launch,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::FAILURE;
        }
    };
    // Nothing to run is a usage error, not a program that failed.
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
                if tree_walk {
                    Backend::TreeWalk
                } else {
                    Backend::Vm
                },
                seed,
                profile,
                Timing::Monotonic,
                Limits::default(),
            );
            let mut observed = ObservedDriver::new(&mut driver, collector);
            let outcome = if tree_walk {
                interp::run_main_with_profile(
                    &analyzed.checked,
                    &units,
                    &launch,
                    &mut observed,
                    profile,
                )
            } else {
                wizc::vm::run_main_with_profile(
                    &analyzed.checked,
                    &units,
                    &launch,
                    &mut observed,
                    profile,
                )
            };
            observed.collector.finish(&outcome);
            observation_error = destination.publish(&observed.collector).err();
            outcome
        } else if tree_walk {
            interp::run_main_with_profile(&analyzed.checked, &units, &launch, &mut driver, profile)
        } else {
            wizc::vm::run_main_with_profile(
                &analyzed.checked,
                &units,
                &launch,
                &mut driver,
                profile,
            )
        }
    };
    if let Some(error) = &outcome.entry_error {
        eprint!("{error}");
    }
    if let Some(failure) = &outcome.failure {
        eprint!("{failure}");
        // A failure you cannot reproduce is a failure you cannot fix.
        if uses_random(&analyzed) {
            eprintln!("  reproduce with --seed {seed}");
        }
    }
    if let Some(error) = &observation_error {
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

pub(super) fn build(file: Option<&Path>, output: &Path) -> ExitCode {
    let analyzed = match analyze_at(file, Format::Human) {
        Ok(analyzed) => analyzed,
        Err(code) => return code,
    };
    match report(&analyzed) {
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

#[cfg(unix)]
pub(super) fn open_parent_directory(parent: &Path) -> std::io::Result<Option<std::fs::File>> {
    std::fs::File::open(parent).map(Some)
}

#[cfg(not(unix))]
pub(super) fn open_parent_directory(_parent: &Path) -> std::io::Result<Option<std::fs::File>> {
    Ok(None)
}

/// Whether anything this program can reach draws from `std.random`.
///
/// The seed only matters to a program that uses it, and a line about seeds on
/// a program that does not is noise.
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

/// Why a `--allow` flag could not be read, in the words every frontend uses.
pub(super) fn allowance_error(error: &wizc::authority::AllowanceError) -> String {
    use wizc::authority::AllowanceError;
    match error {
        AllowanceError::Scoped(grant) => {
            // `effect:target`: splitting on `.` would offer `net:api` for `net:api.example.com`.
            let whole = grant.split(':').next().unwrap_or(grant.as_str());
            format!(
                "error: `--allow {grant}` narrows an effect to one target, and narrowing is an \
                 attenuation of the root capability rather than a flag: the root exists, but \
                 nothing narrows it yet. Grant the whole effect: `--allow {whole}`"
            )
        }
        AllowanceError::Unknown(grant) => format!(
            "error: no effect named `{grant}`: `wzi effects` lists what this program declares"
        ),
    }
}
