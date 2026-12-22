//! Admitting a program under its grants, then running it, linking it or writing it out.

use std::path::Path;
use std::process::ExitCode;

use wizexec::authority::audit::{Mode, audited};
use wizexec::authority::record::LaunchRecord;
use wizexec::authority::{Allowance, AuditLog, Launch, LaunchRefusal};
use wizexec::interp::RunOutcome;
use wizgen::{Target, Toolchain};
use wizir::code::Program;

use crate::console::{self, WriteFailure, eout, eoutln, outln};
use crate::launch::Launched;
use crate::portable::BuildError;
use crate::{audit, fail, observations, transaction};

/// A program and the launch its grants admit.
#[derive(Debug)]
pub struct Admitted<'program> {
    program: &'program Program,
    launch: Launch,
    mode: Mode,
    acknowledged: Vec<String>,
}

pub fn admit<'program>(
    program: &'program Program,
    allow: &[String],
    deny_all: bool,
    sources: impl FnOnce() -> Result<Launched, ExitCode>,
) -> Result<Admitted<'program>, ExitCode> {
    let (launch, mode) = match permitted(program, allow, deny_all) {
        Ok(Ok(permitted)) => permitted,
        Ok(Err(message)) => return Err(console::exit(eoutln!("{message}"), ExitCode::FAILURE)),
        Err(failure) => return Err(failure.exit_code()),
    };
    let launched = sources()?;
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

/// Where a run writes its report, what the frontend states about the program, and the module it enters.
#[derive(Debug)]
pub struct SourceAudit<'run, M> {
    pub path: &'run Path,
    pub manifest: M,
    pub entry: wizir::ids::ModuleId,
}

impl Admitted<'_> {
    pub fn execute(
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
            return closed;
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

pub fn portable(output: &Path, image: Result<wizrt::Image, BuildError>, wasm: bool) -> ExitCode {
    let image = match image {
        Ok(image) => image,
        Err(error) => return console::exit(eoutln!("error: {error}"), ExitCode::FAILURE),
    };
    if wasm {
        match wizwasm::emit(&image, wizwasm::WIZZY) {
            Ok(bytes) => publish(output, &bytes, false),
            Err(error) => console::exit(eoutln!("error: {error}"), ExitCode::FAILURE),
        }
    } else {
        match wizrt::encode(&image) {
            Ok(bytes) => publish(output, &bytes, false),
            Err(error) => console::exit(
                eoutln!("error: cannot encode portable bytecode: {error}"),
                ExitCode::FAILURE,
            ),
        }
    }
}

pub fn publish(output: &Path, bytes: &[u8], executable: bool) -> ExitCode {
    #[cfg(unix)]
    let permissions = executable
        .then(|| <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o755));
    #[cfg(not(unix))]
    let permissions = {
        let _ = executable;
        None
    };
    if let Err(failure) = transaction::publish_new(output, bytes, permissions) {
        return fail(false, failure);
    }
    console::exit(
        outln!("wrote {} bytes to {}", bytes.len(), output.display()),
        ExitCode::SUCCESS,
    )
}

impl Admitted<'_> {
    pub fn link(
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
pub fn allowance_error(error: &wizexec::authority::AllowanceError) -> String {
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
pub fn warn_unconfined_child(mode: Mode, grants_process: bool) -> Result<(), WriteFailure> {
    if mode == Mode::Restricted && grants_process {
        eoutln!(
            "warning[unconfined-child]: this launch grants `process`, and a child process runs with this host's authority; none of the other grants confine it"
        )?;
    }
    Ok(())
}

/// A launch that grants a native binding it reaches says so before anything runs ([ADR-0208], [ADR-0212]).
pub fn warn_unconfined_native(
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
