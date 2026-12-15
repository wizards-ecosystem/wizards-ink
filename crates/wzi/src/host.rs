use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use wizc::package::Launched;
use wizexec::interp::LoadedModule;
use wizir::code::Program;
use wizir::foreign::evidence::EvidenceClass;
use wizir::image::{MAX_IMAGE_BYTES, decode};

use crate::{Emit, ExecutionArgs, Failure, Format, fail, run, testing::TestOptions};

#[derive(Parser)]
#[command(name = "wizhost")]
struct Host {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Run {
        #[command(flatten)]
        launch: LaunchArgs,
        #[arg(long)]
        seed: Option<u64>,
        #[arg(long)]
        observations: Option<PathBuf>,
        #[arg(long)]
        entry: Option<String>,
        #[arg(last = true)]
        args: Vec<String>,
    },
    Test {
        #[command(flatten)]
        image: Image,
        #[command(flatten)]
        options: TestOptions,
    },
    Build {
        #[command(flatten)]
        launch: LaunchArgs,
        #[arg(short, long)]
        output: PathBuf,
    },
}

#[derive(clap::Args)]
struct Image {
    #[arg(value_name = "IMAGE")]
    path: PathBuf,
    #[arg(long)]
    project: Option<PathBuf>,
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
    fn read(&self) -> Result<Program, Failure> {
        let mut bytes = Vec::new();
        let mut read = |reader: &mut dyn Read| {
            reader
                .take(MAX_IMAGE_BYTES as u64 + 1)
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
        let program = decode(&bytes).map_err(|error| Failure::Message {
            code: "invalid-image",
            message: error.to_string(),
        })?;
        if program.bodies.iter().any(|body| body.persistent != 0) {
            return Err(Failure::Message {
                code: "invalid-image",
                message: "a session image requires its saved locals".to_string(),
            });
        }
        Ok(program)
    }

    fn sources(&self, program: &Program) -> Result<Launched, CompilerError> {
        let Some(root) = &self.project else {
            return Ok(Launched {
                sources: None,
                acknowledged: Vec::new(),
            });
        };
        let opaque = program
            .bindings
            .iter()
            .filter(|site| site.binding.class == EvidenceClass::OpaqueNative)
            .map(|site| site.binding.name.clone())
            .collect();
        let request = CompilerRequest::new(CompilerProfile::default());
        wizc::package::launch_sources(&request, root, &opaque)
    }
}

impl LaunchArgs {
    fn admit<'program>(
        &self,
        program: &'program Program,
    ) -> Result<run::Admitted<'program>, ExitCode> {
        if program.main.is_none() {
            return Err(fail(
                Format::Human,
                Failure::Message {
                    code: "missing-main",
                    message: "the image has no `fn main()`".to_string(),
                },
            ));
        }
        run::admit(program, &self.allow, self.deny_all, || {
            self.image.sources(program)
        })
    }
}

pub fn host() -> ExitCode {
    let command = Host::parse().command;
    let (input, format) = match &command {
        Command::Run { launch, .. } | Command::Build { launch, .. } => {
            (&launch.image, Format::Human)
        }
        Command::Test { image, options } => (image, options.format()),
    };
    let program = match input.read() {
        Ok(program) => program,
        Err(error) => return fail(format, error),
    };
    match command {
        Command::Test { image, options } => options
            .image(&program, || image.sources(&program))
            .unwrap_or_else(|error| fail(format, error)),
        Command::Run {
            launch,
            seed,
            observations,
            entry,
            args,
        } => {
            let profile = match launch.execution.profile() {
                Ok(profile) => profile,
                Err(error) => return fail(format, error),
            };
            let admitted = match launch.admit(&program) {
                Ok(admitted) => admitted,
                Err(code) => return code,
            };
            let name = entry.unwrap_or_else(|| launch.image.path.display().to_string());
            let args = std::iter::once(name).chain(args).collect();
            let sources = program
                .world
                .modules
                .iter()
                .skip(wizir::language::std_modules())
                .zip(program.locations.parts())
                .map(|(name, (path, source))| Module { name, path, source })
                .collect::<Vec<_>>();
            admitted.execute(
                &sources,
                args,
                seed.unwrap_or_else(wizexec::runtime::fresh_seed),
                profile,
                observations.as_deref(),
                None,
            )
        }
        Command::Build { launch, output } => match executable(&program, &launch) {
            Ok(bytes) => run::publish(&output, &bytes, Emit::Exe),
            Err(code) => code,
        },
    }
}

fn executable(program: &Program, launch: &LaunchArgs) -> Result<Vec<u8>, ExitCode> {
    let refuse = |message| {
        fail(
            Format::Human,
            Failure::Message {
                code: "build-image",
                message,
            },
        )
    };
    let profile = launch
        .execution
        .profile()
        .map_err(|error| fail(Format::Human, error))?;
    let admitted = launch.admit(program)?;
    let library = crate::toolchain_root().map_err(refuse)?;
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
