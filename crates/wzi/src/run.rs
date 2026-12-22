use std::path::Path;
use std::process::ExitCode;

use wizexec::execution::ExecutionOptions;
use wizhost::console::{self, eoutln};
use wizhost::launch::Launched;
use wizhost::run::{SourceAudit, admit, portable, publish};
use wizhost::{ExecutionArgs, toolchain_root};

use super::{Analyzed, Format, fail, open_clean_session, units};

pub(super) struct RunSettings<'directory> {
    pub(super) seed: Option<u64>,
    pub(super) execution: ExecutionArgs,
    pub(super) observation_directory: Option<&'directory Path>,
    pub(super) audit: Option<&'directory Path>,
    pub(super) offline: bool,
}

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
    let seed = seed.unwrap_or_else(wizexec::runtime::fresh_seed);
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
    let analyzed = Analyzed::from(session);
    let units = units(&analyzed.modules);
    let program = match wizc::vm::compile(&analyzed.checked, &units) {
        Ok(program) => program,
        Err(error) => return console::exit(eoutln!("error: {error}"), ExitCode::FAILURE),
    };
    let admitted = match admit(&program, allow, deny_all, || {
        locked_sources(file, &analyzed.modules).map_err(|error| fail(Format::Human, error))
    }) {
        Ok(admitted) => admitted,
        Err(code) => return code,
    };
    let what = match file {
        Some(file) => file.display().to_string(),
        None => ".".to_string(),
    };
    if program.main.is_none() {
        return console::exit(
            eoutln!("error: `{what}` has no `fn main()`: `wzi test` runs a file's test blocks"),
            ExitCode::FAILURE,
        );
    }
    let mut program_args = vec![what];
    program_args.extend(args);
    let audit = audit_path
        .zip(manifest)
        .map(|(path, manifest)| SourceAudit {
            path,
            manifest,
            entry: analyzed.checked.entry(),
        });
    admitted.execute(
        &units,
        program_args,
        seed,
        profile,
        observation_directory,
        audit,
    )
}

/// The native libraries and component artifacts the project's lock holds, which a launch loads bindings and components from, and the bindings its `[audit]` table acknowledges.
pub(super) fn locked_sources(
    file: Option<&Path>,
    modules: &[wizc::project::ModuleData],
) -> Result<Launched, wizc::compiler_control::CompilerError> {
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

#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(super) enum Emit {
    /// A standalone native executable
    Exe,
    /// The portable bytecode image that `wizrun` runs
    Image,
    /// A core WebAssembly module for the scalar target
    Wasm,
}

pub(super) fn build(
    file: Option<&Path>,
    output: &Path,
    emit: Emit,
    allow: &[String],
    deny_all: bool,
    max_call_depth: Option<u32>,
    offline: bool,
) -> ExitCode {
    if emit != Emit::Exe && (!allow.is_empty() || deny_all || max_call_depth.is_some()) {
        let artifact = if emit == Emit::Image {
            "portable image"
        } else {
            "WebAssembly module"
        };
        return console::exit(
            eoutln!(
                "error: `--allow`, `--deny-all` and `--max-call-depth` set an executable's launch, and the {artifact} has none"
            ),
            ExitCode::FAILURE,
        );
    }
    let session = match open_clean_session(file, Format::Human, offline) {
        Ok((session, _)) => session,
        Err(code) => return code,
    };
    match emit {
        Emit::Image | Emit::Wasm => portable(
            output,
            wizc::artifact::lower(&session.checked, &units(&session.modules)),
            emit == Emit::Wasm,
        ),
        Emit::Exe => match executable(file, session, allow, deny_all, max_call_depth) {
            Ok(bytes) => publish(output, &bytes, true),
            Err(code) => code,
        },
    }
}

/// The executable of a clean program: its mono image compiled whole into an object with the launch
/// computed here, linked against the runtime archive of the toolchain this `wzi` belongs to.
fn executable(
    file: Option<&Path>,
    session: wizc::api::Session,
    allow: &[String],
    deny_all: bool,
    max_call_depth: Option<u32>,
) -> Result<Vec<u8>, ExitCode> {
    let refuse = |message: String| console::exit(eoutln!("error: {message}"), ExitCode::FAILURE);
    let profile = ExecutionOptions {
        max_call_depth: max_call_depth.unwrap_or(ExecutionOptions::DEFAULT_MAX_CALL_DEPTH),
        ..ExecutionOptions::default()
    }
    .validate()
    .map_err(|error| fail(Format::Human, wizhost::Failure::from(error)))?;
    let analyzed = Analyzed::from(session);
    if analyzed.checked.main_fn().is_none() {
        let what = file.map_or_else(|| ".".to_string(), |file| file.display().to_string());
        return Err(refuse(format!(
            "`{what}` has no `fn main()`: an executable starts at `main`"
        )));
    }
    let mono = wizc::vm::compile_mono(&analyzed.checked, &units(&analyzed.modules))
        .map_err(|error| refuse(error.to_string()))?;
    let admitted = admit(&mono, allow, deny_all, || {
        locked_sources(file, &analyzed.modules).map_err(|error| fail(Format::Human, error))
    })?;
    let root = toolchain_root().map_err(refuse)?;
    admitted.link(profile, &root).map_err(refuse)
}
