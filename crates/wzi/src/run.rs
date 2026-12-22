use std::path::Path;
use std::process::ExitCode;

use wizexec::authority::audit::{Mode, audited};
use wizexec::authority::record::LaunchRecord;
use wizexec::authority::{Allowance, AuditLog, Launch, LaunchRefusal};
use wizexec::execution::ExecutionOptions;
use wizexec::interp::RunOutcome;
use wizgen::{Target, Toolchain};
use wizir::code::Program;

use super::console::{self, WriteFailure, eout, eoutln, outln};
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
        locked_sources(file, &analyzed.modules)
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

pub(super) struct Admitted<'program> {
    program: &'program Program,
    launch: Launch,
    mode: Mode,
    acknowledged: Vec<String>,
}

pub(super) fn admit<'program>(
    program: &'program Program,
    allow: &[String],
    deny_all: bool,
    sources: impl FnOnce() -> Result<wizc::package::Launched, wizc::compiler_control::CompilerError>,
) -> Result<Admitted<'program>, ExitCode> {
    let (launch, mode) = match permitted(program, allow, deny_all) {
        Ok(Ok(permitted)) => permitted,
        Ok(Err(message)) => return Err(console::exit(eoutln!("{message}"), ExitCode::FAILURE)),
        Err(failure) => return Err(failure.exit_code()),
    };
    let launched = match sources() {
        Ok(launched) => launched,
        Err(error) => return Err(fail(Format::Human, error)),
    };
    let launch = match launched.sources {
        Some(sources) => launch.with_components(sources),
        None => launch,
    };
    Ok(Admitted {
        program,
        launch,
        mode,
        acknowledged: launched.acknowledged,
    })
}

pub(super) struct SourceAudit<'run, M> {
    pub(super) path: &'run Path,
    pub(super) manifest: M,
    pub(super) entry: wizir::ids::ModuleId,
}

impl Admitted<'_> {
    pub(super) fn execute(
        self,
        units: &[impl wizexec::interp::LoadedModule],
        program_args: Vec<String>,
        seed: u64,
        profile: wizexec::execution::ExecutionProfile,
        observation_directory: Option<&Path>,
        audit: Option<SourceAudit<'_, impl serde::Serialize>>,
    ) -> ExitCode {
        let Self {
            program,
            launch,
            mode,
            acknowledged,
        } = self;
        let destination = match observation_directory
            .map(observations::Destination::prepare)
            .transpose()
        {
            Ok(destination) => destination,
            Err(error) => {
                return console::exit(
                    eoutln!("error: observation destination: {error}"),
                    ExitCode::FAILURE,
                );
            }
        };
        if let Err(error) = wizexec::runtime::host::signals::install() {
            return console::exit(
                eoutln!("error: signal handlers: {}", wizexec::io::io_reason(&error)),
                ExitCode::FAILURE,
            );
        }
        let mut log = audit.as_ref().map(|request| {
            let mut log = AuditLog::new(mode, units).acknowledging(acknowledged);
            log.minted(&launch, request.entry);
            log
        });
        let mut observation_error = None;
        let mut stdout = console::Guest::new(std::io::stdout());
        let mut stderr = console::Guest::new(std::io::stderr());
        let outcome = {
            let mut driver = wizexec::runtime::ProductionDriver::on(
                program_args,
                seed,
                wizexec::runtime::Sink::attached(&mut stdout, &std::io::stdout()),
                wizexec::runtime::Sink::attached(&mut stderr, &std::io::stderr()),
            );
            if let Some(destination) = &destination {
                use wizexec::runtime::observations::{
                    Backend, Collector, Limits, ObservedDriver, Timing,
                };
                let collector = Collector::new(
                    units,
                    Backend::Vm,
                    seed,
                    profile,
                    Timing::Monotonic,
                    Limits::default(),
                );
                let mut observed = ObservedDriver::new(&mut driver, collector);
                let outcome = audited(&mut observed, log.as_mut(), |driver| {
                    wizvm::run_compiled_main(program, &launch, driver, profile)
                });
                observed.collector.finish(&outcome);
                observation_error = destination.publish(&observed.collector).err();
                outcome
            } else {
                audited(&mut driver, log.as_mut(), |driver| {
                    wizvm::run_compiled_main(program, &launch, driver, profile)
                })
            }
        };
        let (audit_path, manifest) = audit
            .map(|request| (request.path, request.manifest))
            .unzip();
        let audit_failed = match audit::publish(audit_path, log, manifest) {
            Ok(failed) => failed,
            Err(failure) => return failure.exit_code(),
        };
        if let Some(closed) = stdout.closed().or(stderr.closed()) {
            return ExitCode::from(closed);
        }
        let code = match report_outcome(&launch, &outcome, seed, observation_error.as_ref()) {
            Ok(code) => code,
            Err(failure) => return failure.exit_code(),
        };
        if audit_failed && outcome.code == 0 && observation_error.is_none() {
            return ExitCode::FAILURE;
        }
        code
    }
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
            Ok(bytes) => publish(output, &bytes, emit),
            Err(code) => code,
        },
    }
}

pub(super) fn portable(
    output: &Path,
    image: Result<wizrt::Image, wizc::artifact::BuildError>,
    wasm: bool,
) -> ExitCode {
    let image = match image {
        Ok(image) => image,
        Err(error) => return console::exit(eoutln!("error: {error}"), ExitCode::FAILURE),
    };
    if wasm {
        match wizwasm::emit(&image, wizwasm::WIZZY) {
            Ok(bytes) => publish(output, &bytes, Emit::Wasm),
            Err(error) => console::exit(eoutln!("error: {error}"), ExitCode::FAILURE),
        }
    } else {
        match wizrt::encode(&image) {
            Ok(bytes) => publish(output, &bytes, Emit::Image),
            Err(error) => console::exit(
                eoutln!("error: cannot encode portable bytecode: {error}"),
                ExitCode::FAILURE,
            ),
        }
    }
}

pub(super) fn publish(output: &Path, bytes: &[u8], emit: Emit) -> ExitCode {
    #[cfg(unix)]
    let permissions = (emit == Emit::Exe)
        .then(|| <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o755));
    #[cfg(not(unix))]
    let permissions = {
        let _ = emit;
        None
    };
    if let Err(failure) = edit::publish_new(output, bytes, permissions) {
        return fail(Format::Human, failure);
    }
    console::exit(
        outln!("wrote {} bytes to {}", bytes.len(), output.display()),
        ExitCode::SUCCESS,
    )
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
    .map_err(|error| fail(Format::Human, error))?;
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
        locked_sources(file, &analyzed.modules)
    })?;
    let root = super::toolchain_root().map_err(refuse)?;
    admitted.link(profile, &root).map_err(refuse)
}

impl Admitted<'_> {
    pub(super) fn link(
        self,
        profile: wizexec::execution::ExecutionProfile,
        root: &Path,
    ) -> Result<Vec<u8>, String> {
        let record = LaunchRecord {
            launch: self.launch,
            profile,
        };
        let target = Target::host()?;
        let object = wizgen::object(self.program, &record, target)?;
        let toolchain = toolchain(root, target)?;
        wizgen::link(&toolchain, &object)
    }
}

/// The toolchain this `wzi` was installed with: the directory above the one holding it, which is
/// how rustc finds its sysroot.
fn toolchain(root: &Path, target: Target) -> Result<Toolchain, String> {
    Toolchain::at(root, target).map_err(|error| {
        format!(
            "{error}: an executable is linked with the rust-lld and runtime archive installed beside `wzi`, which a checkout stages with `python3 scripts/toolchain.py`"
        )
    })
}

/// Why a `--allow` flag could not be read, in the words every frontend uses.
pub(super) fn allowance_error(error: &wizexec::authority::AllowanceError) -> String {
    use wizexec::authority::AllowanceError;
    match error {
        AllowanceError::Unknown(grant) => {
            format!("no effect named `{grant}`: `wzi effects` lists what this program declares")
        }
        AllowanceError::NoTarget(_) | AllowanceError::Target { .. } => error.to_string(),
    }
}

/// The root capability `main` receives after `--allow` narrowing at launch ([docs/design/authority.md]), or why it receives none.
fn permitted(
    program: &Program,
    allow: &[String],
    deny_all: bool,
) -> Result<Result<(Launch, Mode), String>, WriteFailure> {
    let allowance = match Allowance::parse(allow, deny_all) {
        Ok(allowance) => allowance,
        Err(error) => return Ok(Err(format!("error: {}", allowance_error(&error)))),
    };
    match Launch::derive(program, &allowance) {
        Ok(launch) => {
            warn_unconfined_child(allowance.mode(), allowance.permits("process"))?;
            warn_unconfined_native(launch.natives())?;
            Ok(Ok((launch, allowance.mode())))
        }
        Err(LaunchRefusal { withheld }) => Ok(Err(withheld.explain("this program", "uses"))),
    }
}

/// A restricted launch that grants `process` says so before anything runs ([ADR-0186]).
pub(super) fn warn_unconfined_child(mode: Mode, grants_process: bool) -> Result<(), WriteFailure> {
    if mode == Mode::Restricted && grants_process {
        eoutln!(
            "warning[unconfined-child]: this launch grants `process`, and a child process runs with this host's authority; none of the other grants confine it"
        )?;
    }
    Ok(())
}

/// A launch that grants a native binding it reaches says so before anything runs ([ADR-0208], [ADR-0212]).
pub(super) fn warn_unconfined_native(
    natives: &[wizexec::authority::NativeReach],
) -> Result<(), WriteFailure> {
    for reach in natives {
        eoutln!(
            "warning[unconfined-native]: this launch grants the {} binding `{}`, which runs with this host's authority; none of the other grants confine it",
            reach.class.name(),
            reach.binding
        )?;
    }
    Ok(())
}

fn report_outcome(
    launch: &Launch,
    outcome: &RunOutcome,
    seed: u64,
    observation_error: Option<&observations::Error>,
) -> Result<ExitCode, WriteFailure> {
    if let Some(error) = &outcome.entry_error {
        eoutln!("{error}")?;
    }
    if let Some(failure) = &outcome.failure {
        eout!("{failure}")?;
        if launch.grants("random") {
            eoutln!("  reproduce with --seed {seed}")?;
        }
    }
    if let Some(error) = observation_error {
        eoutln!(
            "error: observation publication (guest exit {}): {error}",
            outcome.code
        )?;
    }
    Ok(ExitCode::from(
        if outcome.code == 0 && observation_error.is_some() {
            1
        } else {
            outcome.code
        },
    ))
}
