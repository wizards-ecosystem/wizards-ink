use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use wizc::package::{self, Description, Locks, Project, Version};

use super::{Failure, Format, fail, fail_request};

#[derive(clap::Subcommand)]
pub(super) enum Package {
    /// Require a dependency in `wzi.toml` and pin the resolved build in `wzi.lock`
    Add {
        /// The package, which is also the name its modules are imported under
        name: String,
        /// The minimum version [default: the latest the registry has]
        #[arg(long)]
        version: Option<String>,
        /// The registry in `[registries]` that publishes it [default: main]
        #[arg(long)]
        registry: Option<String>,
    },
    /// Resolve `wzi.toml` again and rewrite `wzi.lock`; a name raises that dependency's minimum
    Update {
        /// A dependency of the root package to raise
        name: Option<String>,
        /// The minimum to raise it to [default: the latest the registry has]
        #[arg(long, requires = "name")]
        version: Option<String>,
    },
    /// Publish this package to a directory registry
    Publish {
        /// The registry directory; an absent or empty one becomes an empty registry
        #[arg(long)]
        registry: PathBuf,
    },
    /// Stop new resolutions from choosing a published version; a locked one still builds
    Yank {
        name: String,
        version: String,
        #[arg(long)]
        registry: PathBuf,
        /// Allow the version again
        #[arg(long)]
        undo: bool,
    },
}

impl Package {
    pub(super) fn run(self) -> ExitCode {
        match self {
            Self::Add {
                name,
                version,
                registry,
            } => add(&name, version.as_deref(), registry.as_deref()),
            Self::Update { name, version } => update(name.as_deref(), version.as_deref()),
            Self::Publish { registry } => publish(&registry),
            Self::Yank {
                name,
                version,
                registry,
                undo,
            } => yank(&name, &version, &registry, undo),
        }
    }
}

static OFFLINE: AtomicBool = AtomicBool::new(false);

fn offline() -> bool {
    OFFLINE.load(Ordering::Relaxed)
}

pub(super) fn set_offline(offline: bool) {
    OFFLINE.store(offline, Ordering::Relaxed);
}

/// The directory whose `wzi.toml` governs `file`: a project directory itself, or the one above a file's `src/` or `tests/`.
fn package_root(file: Option<&Path>) -> PathBuf {
    let Some(file) = file else {
        return PathBuf::from(".");
    };
    if file.is_dir() {
        return file.to_path_buf();
    }
    let directory = file
        .parent()
        .filter(|directory| !directory.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let in_package_directory = directory
        .file_name()
        .is_some_and(|name| name == "src" || name == "tests");
    match directory.parent() {
        Some(root) if in_package_directory && !root.as_os_str().is_empty() => root.to_path_buf(),
        Some(_) if in_package_directory => PathBuf::from("."),
        _ => directory.to_path_buf(),
    }
}

/// Puts the locked artifacts in the cache before a command loads the program, unless `--offline`.
pub(super) fn prepare(request: &CompilerRequest, file: Option<&Path>) -> Result<(), CompilerError> {
    if offline() {
        return Ok(());
    }
    let Ok(project) = Project::ambient(&package_root(file)) else {
        return Ok(());
    };
    package::prepare(request, &project)
}

pub(super) fn description(
    request: &CompilerRequest,
    file: Option<&Path>,
) -> Result<Option<Description>, CompilerError> {
    let project = Project::ambient(&package_root(file))?;
    package::describe(request, &project)
}

fn version(text: &str) -> Result<Version, Failure> {
    Version::parse(text).ok_or_else(|| Failure::Message {
        code: "invalid-version",
        message: format!("`{text}` is not a version: write `major.minor.patch`"),
    })
}

fn locked(outcome: &Locks) {
    let noun = if outcome.members.len() == 1 {
        "package"
    } else {
        "packages"
    };
    println!(
        "{} {} {noun}",
        if outcome.changed {
            "locked"
        } else {
            "already locked:"
        },
        outcome.members.len()
    );
    for (name, version) in &outcome.members {
        println!("  {name} {version}");
    }
}

fn with_request<T>(
    run: impl FnOnce(&CompilerRequest) -> Result<T, Failure>,
    report: impl FnOnce(T),
) -> ExitCode {
    let request = CompilerRequest::new(CompilerProfile::default());
    match run(&request) {
        Ok(value) => match request.try_publish() {
            Ok(()) => {
                report(value);
                ExitCode::SUCCESS
            }
            Err(error) => fail(Format::Human, error),
        },
        Err(Failure::Compiler(error)) => fail_request(Format::Human, &request, error),
        Err(failure) => fail(Format::Human, failure),
    }
}

fn add(name: &str, requested: Option<&str>, registry: Option<&str>) -> ExitCode {
    with_request(
        |request| {
            let requested = requested.map(version).transpose()?;
            Ok(package::add(
                request,
                Path::new("."),
                name,
                requested,
                registry,
                offline(),
            )?)
        },
        |outcome| locked(&outcome),
    )
}

fn update(name: Option<&str>, requested: Option<&str>) -> ExitCode {
    with_request(
        |request| {
            let requested = requested.map(version).transpose()?;
            Ok(match name {
                Some(name) => package::raise(request, Path::new("."), name, requested, offline())?,
                None => package::update(request, Path::new("."), offline())?,
            })
        },
        |outcome| locked(&outcome),
    )
}

fn publish(registry: &Path) -> ExitCode {
    with_request(
        |request| Ok(package::publish(request, Path::new("."), registry)?),
        |published| {
            println!(
                "{} {} {} ({})",
                if published.already {
                    "already published"
                } else {
                    "published"
                },
                published.name,
                published.version,
                published.tree
            );
        },
    )
}

fn yank(name: &str, requested: &str, registry: &Path, undo: bool) -> ExitCode {
    with_request(
        |request| {
            let requested = version(requested)?;
            Ok(package::yank(request, registry, name, requested, undo)?)
        },
        |changed| {
            let verb = if undo { "unyanked" } else { "yanked" };
            if changed {
                println!("{verb} {name} {requested}");
            } else {
                println!("{name} {requested} was already {verb}");
            }
        },
    )
}
