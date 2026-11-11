use std::fmt::Write as _;
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use wizc::package::{
    self, Acknowledgment, Description, Keys, Locks, Outcome, Project, Report, Signer, Version,
};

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
        /// Never ask: a change the policy denies exits 1 and lists the commands that accept it
        #[arg(long)]
        non_interactive: bool,
    },
    /// Resolve `wzi.toml` again and rewrite `wzi.lock`; a name raises that dependency's minimum
    Update {
        /// A dependency of the root package to raise
        name: Option<String>,
        /// The minimum to raise it to [default: the latest the registry has]
        #[arg(long, requires = "name")]
        version: Option<String>,
        /// Never ask: a change the policy denies exits 1 and lists the commands that accept it
        #[arg(long)]
        non_interactive: bool,
    },
    /// Publish this package to a directory registry
    Publish {
        /// The registry directory; an absent or empty one becomes an empty registry
        #[arg(long)]
        registry: PathBuf,
        /// A file holding `ed25519-seed:` and the base64 of the publisher's 32-byte seed; signs the release
        #[arg(long)]
        key: Option<PathBuf>,
        /// The registry's seed file, needed only to list a new owner of this package
        #[arg(long, requires = "key")]
        registry_key: Option<PathBuf>,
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
    /// Write a new Ed25519 signing key to a file that does not exist yet and print its public key
    Key {
        /// Where the seed is written; an existing file is never replaced
        file: PathBuf,
    },
    /// Show the six facts of every locked package under the project's policy
    Audit {
        #[arg(long)]
        json: bool,
        /// Record a reviewed change in `wzi.lock` instead of auditing
        #[arg(
            long,
            num_args = 3,
            value_names = ["PACKAGE@VERSION", "FACT", "DIGEST"],
            conflicts_with = "trust"
        )]
        acknowledge: Option<Vec<String>>,
        /// Run the build steps, place their outputs and record a trust row for each
        #[arg(long)]
        trust: bool,
    },
}

impl Package {
    pub(super) fn run(self) -> ExitCode {
        match self {
            Self::Add {
                name,
                version,
                registry,
                non_interactive,
            } => add(
                &name,
                version.as_deref(),
                registry.as_deref(),
                non_interactive,
            ),
            Self::Update {
                name,
                version,
                non_interactive,
            } => update(name.as_deref(), version.as_deref(), non_interactive),
            Self::Publish {
                registry,
                key,
                registry_key,
            } => publish(&registry, key.as_deref(), registry_key.as_deref()),
            Self::Yank {
                name,
                version,
                registry,
                undo,
            } => yank(&name, &version, &registry, undo),
            Self::Key { file } => key(&file),
            Self::Audit {
                json,
                acknowledge,
                trust,
            } => {
                if trust {
                    self::trust(json)
                } else {
                    audit(json, acknowledge.as_deref())
                }
            }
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
    for warning in &outcome.warnings {
        eprintln!("warning[near-name]: {warning}");
    }
    print!("{}", outcome.report.render());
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

fn refused(report: &Report) -> Failure {
    Failure::Message {
        code: "policy-denied",
        message: format!(
            "policy-denied: a `deny` policy refuses these changes until each is acknowledged; to accept one, run:\n  {}",
            report.commands().join("\n  ")
        ),
    }
}

fn confirm(
    report: &Report,
    mut input: impl BufRead,
    mut output: impl Write,
) -> Result<Vec<Acknowledgment>, Failure> {
    let mut rows = Vec::new();
    for (change, delta) in report.denied() {
        let _ = write!(
            output,
            "acknowledge {} {} {}? [y/N] ",
            change.package,
            change.version,
            delta.fact.name()
        );
        let _ = output.flush();
        let mut answer = String::new();
        if input.read_line(&mut answer).is_err() || !answer.trim().eq_ignore_ascii_case("y") {
            return Err(refused(report));
        }
        rows.push(Acknowledgment::parse(
            &format!("{}@{}", change.package, change.version),
            delta.fact.name(),
            &delta.digest,
        )?);
    }
    Ok(rows)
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

fn lock(
    non_interactive: bool,
    run: impl Fn(&CompilerRequest, &[Acknowledgment]) -> Result<Outcome, CompilerError>,
) -> ExitCode {
    with_request(
        |request| {
            let mut accepted = Vec::new();
            loop {
                match run(request, &accepted)? {
                    Outcome::Locked(outcome) => return Ok(outcome),
                    Outcome::Denied(report) => {
                        print!("{}", report.render());
                        if non_interactive
                            || !accepted.is_empty()
                            || !std::io::stdin().is_terminal()
                        {
                            return Err(refused(&report));
                        }
                        accepted = confirm(&report, std::io::stdin().lock(), std::io::stderr())?;
                    }
                }
            }
        },
        |outcome| locked(&outcome),
    )
}

fn add(
    name: &str,
    requested: Option<&str>,
    registry: Option<&str>,
    non_interactive: bool,
) -> ExitCode {
    let requested = match requested.map(version).transpose() {
        Ok(requested) => requested,
        Err(failure) => return fail(Format::Human, failure),
    };
    lock(non_interactive, |request, accepted| {
        package::add(
            request,
            Path::new("."),
            name,
            requested,
            registry,
            offline(),
            accepted,
        )
    })
}

fn update(name: Option<&str>, requested: Option<&str>, non_interactive: bool) -> ExitCode {
    let requested = match requested.map(version).transpose() {
        Ok(requested) => requested,
        Err(failure) => return fail(Format::Human, failure),
    };
    lock(non_interactive, |request, accepted| match name {
        Some(name) => package::raise(
            request,
            Path::new("."),
            name,
            requested,
            offline(),
            accepted,
        ),
        None => package::update(request, Path::new("."), offline(), accepted),
    })
}

fn audit(json: bool, acknowledge: Option<&[String]>) -> ExitCode {
    with_request(
        |request| {
            if let Some([package, fact, digest]) = acknowledge {
                let row = Acknowledgment::parse(package, fact, digest)?;
                let said = if package::acknowledge(request, Path::new("."), row)? {
                    "acknowledged"
                } else {
                    "already acknowledged:"
                };
                return Ok(format!("{said} {package} {fact}"));
            }
            prepare(request, None)?;
            let audited = package::audit(request, Path::new("."))?;
            let shown = if json {
                serde_json::to_string_pretty(&audited).expect("an audit serializes")
            } else {
                format!(
                    "{}program identity {}",
                    audited.report.render(),
                    audited.identity
                )
            };
            if audited.report.denied().is_empty() {
                Ok(shown)
            } else {
                println!("{shown}");
                Err(refused(&audited.report))
            }
        },
        |shown| println!("{shown}"),
    )
}

fn trust(json: bool) -> ExitCode {
    with_request(
        |request| {
            prepare(request, None)?;
            Ok(package::trust(request, Path::new("."))?)
        },
        |steps| {
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&steps).expect("trust rows serialize")
                );
                return;
            }
            if steps.is_empty() {
                println!("no build steps: `wzi.toml` declares no `[build.<step>]`");
            }
            for step in steps {
                for tool in &step.tools {
                    let name = tool.split(':').next().unwrap_or(tool);
                    eprintln!(
                        "warning[unconfined-tool]: step `{}` ran `{name}`, a child process with this host's authority; its trust row pins its sha256 and nothing else confines it",
                        step.step
                    );
                }
                let ran = match step.runs {
                    0 => "from the build cache".to_string(),
                    1 => "ran once".to_string(),
                    runs => format!("ran {runs} times with the same outputs"),
                };
                println!(
                    "trusted {} ({}, {ran}): {}",
                    step.step,
                    step.plugin,
                    step.outputs.join(", ")
                );
            }
        },
    )
}

fn signer(file: &Path) -> Result<Signer, Failure> {
    let invalid = |why: &str| Failure::Message {
        code: "invalid-key",
        message: format!("invalid-key: {}: {why}", file.display()),
    };
    let text = std::fs::read_to_string(file).map_err(|error| invalid(&error.to_string()))?;
    Signer::parse(&text)
        .ok_or_else(|| invalid("a key file holds `ed25519-seed:` and the base64 of a 32-byte seed"))
}

fn new_key(file: &Path) -> Result<String, Failure> {
    let failed = |why: String| Failure::Message {
        code: "cannot-write-key",
        message: format!("cannot-write-key: {}: {why}", file.display()),
    };
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|error| failed(error.to_string()))?;
    let text = package::seed_text(&seed);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(file)
        .and_then(|mut out| out.write_all(text.as_bytes()))
        .map_err(|error| failed(error.to_string()))?;
    let signer = Signer::parse(&text).expect("a generated seed parses");
    Ok(signer.public())
}

fn key(file: &Path) -> ExitCode {
    with_request(
        |_| new_key(file),
        |public| println!("wrote {} (public key {public})", file.display()),
    )
}

fn publish(registry: &Path, key: Option<&Path>, registry_key: Option<&Path>) -> ExitCode {
    with_request(
        |request| {
            let publisher = key.map(signer).transpose()?;
            let operator = registry_key.map(signer).transpose()?;
            let Some(publisher) = &publisher else {
                return Ok((package::publish(request, Path::new("."), registry)?, None));
            };
            let keys = Keys {
                publisher,
                registry: operator.as_ref(),
            };
            let published = package::publish_signed(request, Path::new("."), registry, &keys)?;
            Ok((published, operator.map(|operator| operator.public())))
        },
        |(published, registry_key)| {
            let mut signed = published
                .publisher
                .map_or_else(String::new, |key| format!(" signed by {key}"));
            if let Some(key) = registry_key {
                let _ = write!(signed, " (registry key {key})");
            }
            println!(
                "{} {} {} ({}){signed}",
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

#[cfg(test)]
mod tests {
    use wizc::package::{Change, Delta, Disposition, Fact};

    use super::*;

    fn denied() -> Report {
        Report {
            root: "app".to_string(),
            changes: vec![Change {
                package: "kit".to_string(),
                version: "1.0.0".to_string(),
                previous: None,
                via: vec!["kit".to_string()],
                deltas: vec![Delta {
                    fact: Fact::Inferred,
                    added: vec!["io".to_string()],
                    removed: Vec::new(),
                    digest: "ab".repeat(32),
                    disposition: Disposition::Deny,
                    acknowledged: false,
                }],
            }],
            yanked: Vec::new(),
        }
    }

    #[test]
    fn an_answer_of_y_records_the_row_and_anything_else_refuses() {
        let mut asked = Vec::new();
        let rows = confirm(
            &denied(),
            "y
"
            .as_bytes(),
            &mut asked,
        )
        .unwrap_or_else(|_| panic!("a yes accepts"));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].digest, "ab".repeat(32));
        assert!(
            String::from_utf8(asked)
                .unwrap()
                .contains("kit 1.0.0 inferred? [y/N]")
        );
        for answer in [
            "n
", "
", "",
        ] {
            let refusal = confirm(&denied(), answer.as_bytes(), Vec::new())
                .expect_err("anything but y refuses");
            assert_eq!(refusal.code(), "policy-denied");
        }
    }
}
