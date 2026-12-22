use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use serde::Deserialize;
use wizexec::foreign::sources::{self, LockedComponent, LockedLibrary, Sources};
use wizexec::interp::LoadedModule;
use wizhost::launch::{Launched, acknowledged};
use wizhost::testing::{ObservationArgs, TestOptions};
use wizhost::{ExecutionArgs, Failure, console, fail, portable, run};
use wizir::code::Program;
use wizir::foreign::evidence::EvidenceClass;
use wizir::image::{MAX_IMAGE_BYTES, decode};
use wizir::toml::Pos;

mod plugin;
mod repl;

#[derive(Parser)]
#[command(name = "wizhost", version = wizhost::VERSION)]
struct Host {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Repl(repl::Args),
    Plugin {
        #[arg(value_name = "IMAGE")]
        image: PathBuf,
        #[arg(long)]
        sha256: String,
    },
    Tools {
        names: Vec<String>,
    },
    Simulation {
        path: PathBuf,
    },
    Run(Run),
    Test {
        #[command(flatten)]
        image: Image,
        #[command(flatten)]
        options: TestOptions,
        #[command(flatten)]
        observation: ObservationArgs,
        #[arg(long, requires = "simulation")]
        simulation_sha256: Option<String>,
        #[command(flatten)]
        report: Report,
    },
    Build {
        #[command(flatten)]
        launch: LaunchArgs,
        #[arg(short, long)]
        output: PathBuf,
    },
    Portable {
        #[command(flatten)]
        image: Image,
        #[arg(long)]
        wasm: bool,
        #[arg(short, long)]
        output: PathBuf,
    },
}

#[derive(clap::Args)]
struct Image {
    #[arg(value_name = "IMAGE")]
    path: PathBuf,
    #[arg(long, requires = "launch_bytes")]
    project: Option<PathBuf>,
    #[arg(long, requires_all = ["project", "sha256"])]
    launch_bytes: Option<usize>,
    #[arg(long)]
    sha256: Option<String>,
}

#[derive(clap::Args)]
struct Report {
    #[arg(long, requires = "manifest_bytes")]
    audit: Option<PathBuf>,
    #[arg(long, requires_all = ["audit", "sha256"])]
    manifest_bytes: Option<usize>,
}

struct Decoded {
    program: Program,
    facts: Facts,
    manifest: Option<serde_json::Value>,
}

/// What the frontend read of the project: the artifacts its lock holds, by path under `--project`,
/// and the bindings its `[audit]` table acknowledges.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Facts {
    libraries: Vec<Library>,
    components: Vec<Component>,
    audit: Vec<Acknowledgment>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Library {
    library: String,
    triple: String,
    sha256: String,
    path: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Component {
    package: String,
    major: u32,
    artifact: String,
    sha256: String,
    path: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Acknowledgment {
    name: String,
    line: u32,
    column: u32,
}

impl Facts {
    fn launched(self, root: Option<&Path>, program: &Program) -> Result<Launched, Failure> {
        let opaque: BTreeSet<String> = program
            .bindings
            .iter()
            .filter(|site| site.binding.class == EvidenceClass::OpaqueNative)
            .map(|site| site.binding.name.clone())
            .collect();
        let acknowledged = acknowledged(
            self.audit.iter().map(|held| {
                let Acknowledgment { name, line, column } = held;
                (
                    name.as_str(),
                    Pos {
                        line: *line,
                        col: *column,
                    },
                )
            }),
            &opaque,
        )?;
        let digest = |text: &str| {
            sources::digest(text).ok_or_else(|| invalid("a locked artifact has no SHA-256 digest"))
        };
        let libraries = self
            .libraries
            .into_iter()
            .map(|held| {
                Ok(LockedLibrary {
                    sha256: digest(&held.sha256)?,
                    library: held.library,
                    triple: held.triple,
                    path: held.path,
                })
            })
            .collect::<Result<Vec<_>, Failure>>()?;
        let components = self
            .components
            .into_iter()
            .map(|held| {
                Ok(LockedComponent {
                    sha256: digest(&held.sha256)?,
                    package: held.package,
                    major: held.major,
                    artifact: held.artifact,
                    path: held.path,
                })
            })
            .collect::<Result<Vec<_>, Failure>>()?;
        let sources = root
            .filter(|_| !libraries.is_empty() || !components.is_empty())
            .map(|root| Sources {
                root: root.to_path_buf(),
                components,
                libraries,
            });
        Ok(Launched {
            sources,
            acknowledged,
        })
    }
}

fn invalid(message: &str) -> Failure {
    Failure::Message {
        code: "invalid-image",
        message: message.to_string(),
    }
}

#[derive(clap::Args)]
struct LaunchArgs {
    #[command(flatten)]
    image: Image,
    #[command(flatten)]
    execution: ExecutionArgs,
    #[arg(long)]
    allow: Vec<String>,
    #[arg(long)]
    deny_all: bool,
}

impl Image {
    fn read(&self, manifest_bytes: usize) -> Result<Decoded, Failure> {
        let launch_bytes = self.launch_bytes.unwrap_or(0);
        if manifest_bytes > MAX_IMAGE_BYTES {
            return Err(invalid("the source manifest exceeds the image limit"));
        }
        if launch_bytes > MAX_IMAGE_BYTES {
            return Err(invalid("the launch facts exceed the image limit"));
        }
        let mut bytes = Vec::new();
        let mut read = |reader: &mut dyn Read| {
            reader
                .take((MAX_IMAGE_BYTES + launch_bytes + manifest_bytes) as u64 + 1)
                .read_to_end(&mut bytes)
        };
        if self.path == Path::new("-") {
            read(&mut std::io::stdin().lock())
        } else {
            std::fs::File::open(&self.path).and_then(|mut file| read(&mut file))
        }
        .map_err(|error| Failure::Message {
            code: "image-read",
            message: format!(
                "cannot read {}: {}",
                self.path.display(),
                wizexec::io::io_reason(&error)
            ),
        })?;
        if self
            .sha256
            .as_ref()
            .is_some_and(|expected| wizexec::sha256::sha256_hex(&bytes) != *expected)
        {
            return Err(invalid("the staged program changed before launch"));
        }
        let (facts, rest) = bytes
            .split_at_checked(launch_bytes)
            .ok_or_else(|| invalid("the launch facts are incomplete"))?;
        let facts = if self.launch_bytes.is_none() {
            Facts::default()
        } else {
            serde_json::from_slice(facts)
                .map_err(|error| invalid(&format!("the launch facts are invalid: {error}")))?
        };
        let (report, image) = rest
            .split_at_checked(manifest_bytes)
            .ok_or_else(|| invalid("the source manifest is incomplete"))?;
        let program = decode(image).map_err(|error| invalid(&error.to_string()))?;
        if program.bodies.iter().any(|body| body.persistent != 0) {
            return Err(invalid("a session image requires its saved locals"));
        }
        let manifest = if report.is_empty() {
            None
        } else {
            let fields: serde_json::Map<String, serde_json::Value> = serde_json::from_slice(report)
                .map_err(|_| invalid("the source manifest must be a JSON object"))?;
            Some(serde_json::Value::Object(fields))
        };
        Ok(Decoded {
            program,
            facts,
            manifest,
        })
    }
}

impl LaunchArgs {
    fn admit<'program>(
        &self,
        program: &'program Program,
        facts: Facts,
    ) -> Result<run::Admitted<'program>, ExitCode> {
        if program.main.is_none() {
            return Err(fail(
                false,
                Failure::Message {
                    code: "missing-main",
                    message: "the image has no `fn main()`".to_string(),
                },
            ));
        }
        run::admit(program, &self.allow, self.deny_all, || {
            facts
                .launched(self.image.project.as_deref(), program)
                .map_err(|error| fail(false, error))
        })
    }
}

fn main() -> ExitCode {
    let command = Host::parse().command;
    let (input, json, report) = match &command {
        Command::Repl(args) => return repl::run(args),
        Command::Plugin { image, sha256 } => return plugin::run(image, sha256),
        Command::Tools { names } => return plugin::tools(names),
        Command::Simulation { path } => {
            let reply = match wizhost::testing::read_simulation(path, None) {
                Ok((text, _)) => console::out!("ok\n{text}"),
                Err(why) => console::out!("error\n{why}"),
            };
            return console::exit(reply, ExitCode::SUCCESS);
        }
        Command::Run(run) => (&run.launch.image, false, Some(&run.report)),
        Command::Test {
            image,
            options,
            report,
            ..
        } => (image, options.json(), Some(report)),
        Command::Build { launch, .. } => (&launch.image, false, None),
        Command::Portable { image, .. } => (image, false, None),
    };
    let length = report.and_then(|report| report.manifest_bytes);
    if length == Some(0) {
        return fail(
            json,
            Failure::Message {
                code: "invalid-image",
                message: "the source manifest cannot be empty".to_string(),
            },
        );
    }
    let Decoded {
        program,
        facts,
        manifest,
    } = match input.read(length.unwrap_or(0)) {
        Ok(decoded) => decoded,
        Err(error) => return fail(json, error),
    };
    let sources = program
        .world
        .modules
        .iter()
        .skip(wizir::language::std_modules())
        .zip(program.locations.parts())
        .map(|(name, (path, source))| Module { name, path, source })
        .collect::<Vec<_>>();
    match command {
        Command::Repl(_)
        | Command::Plugin { .. }
        | Command::Simulation { .. }
        | Command::Tools { .. } => unreachable!(),
        Command::Test {
            image,
            options,
            observation,
            simulation_sha256,
            report,
        } => options
            .prepare(&observation, simulation_sha256.as_deref())
            .and_then(|prepared| {
                prepared.run(
                    &program,
                    &sources,
                    || facts.launched(image.project.as_deref(), &program),
                    report.audit.as_deref().zip(manifest),
                )
            })
            .unwrap_or_else(|error| fail(json, error)),
        Command::Run(run) => run.execute(&program, facts, &sources, manifest),
        Command::Build { launch, output } => match executable(&program, facts, &launch) {
            Ok(bytes) => run::publish(&output, &bytes, true),
            Err(code) => code,
        },
        Command::Portable { output, wasm, .. } => {
            run::portable(&output, portable::lower(&program), wasm)
        }
    }
}

#[derive(clap::Args)]
struct Run {
    #[command(flatten)]
    launch: LaunchArgs,
    #[cfg(unix)]
    #[arg(long)]
    foreground: bool,
    #[arg(long)]
    seed: Option<u64>,
    #[command(flatten)]
    report: Report,
    #[arg(long)]
    observations: Option<PathBuf>,
    #[arg(long)]
    entry: Option<String>,
    #[arg(last = true)]
    args: Vec<String>,
}

impl Run {
    fn execute(
        self,
        program: &Program,
        facts: Facts,
        sources: &[Module<'_>],
        manifest: Option<serde_json::Value>,
    ) -> ExitCode {
        let Self {
            launch,
            #[cfg(unix)]
            foreground,
            report,
            seed,
            observations,
            entry,
            args,
        } = self;
        let profile = match launch.execution.profile() {
            Ok(profile) => profile,
            Err(error) => return fail(false, error),
        };
        let admitted = match launch.admit(program, facts) {
            Ok(admitted) => admitted,
            Err(code) => return code,
        };
        let name = entry.unwrap_or_else(|| launch.image.path.display().to_string());
        let args = std::iter::once(name).chain(args).collect();
        let audit = report
            .audit
            .as_deref()
            .zip(manifest)
            .map(|(path, manifest)| {
                let main = program.main_fn().expect("an admitted program has an entry");
                run::SourceAudit {
                    path,
                    manifest,
                    entry: program.world.fns[main.0 as usize].module,
                }
            });
        #[cfg(unix)]
        let _terminal = match foreground
            .then(wizexec::runtime::host::signals::foreground)
            .transpose()
        {
            Ok(guard) => guard,
            Err(error) => {
                return fail(
                    false,
                    Failure::Message {
                        code: "terminal",
                        message: format!(
                            "cannot take the terminal: {}",
                            wizexec::io::io_reason(&error)
                        ),
                    },
                );
            }
        };
        admitted.execute(
            sources,
            args,
            seed.unwrap_or_else(wizexec::runtime::fresh_seed),
            profile,
            observations.as_deref(),
            audit,
        )
    }
}

fn executable(program: &Program, facts: Facts, launch: &LaunchArgs) -> Result<Vec<u8>, ExitCode> {
    let refuse = |message| {
        fail(
            false,
            Failure::Message {
                code: "build-image",
                message,
            },
        )
    };
    let profile = launch
        .execution
        .profile()
        .map_err(|error| fail(false, error))?;
    let admitted = launch.admit(program, facts)?;
    let library = wizhost::toolchain_root().map_err(refuse)?;
    let root = library
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| refuse("wizhost must be installed inside lib/wizzy/bin".to_string()))?;
    admitted.link(profile, root).map_err(refuse)
}

struct Module<'image> {
    name: &'image str,
    path: &'image str,
    source: &'image str,
}

impl LoadedModule for Module<'_> {
    fn name(&self) -> &str {
        self.name
    }
    fn path(&self) -> &str {
        self.path
    }
    fn source(&self) -> &str {
        self.source
    }
}
