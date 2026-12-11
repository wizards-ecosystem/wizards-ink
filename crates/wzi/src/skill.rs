use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use wizexec::io::io_reason;

use super::console::{self, out, outln};
use super::{Failure, Format, edit, fail};

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/skill.rs"));
}

const NAME: &str = "wizzy-language";
pub(super) const ENTRY: &str = "SKILL.md";

#[derive(clap::Subcommand)]
pub(super) enum Command {
    /// Install the embedded skill; infer the agent from `.claude`, `.agents` or `.codex`
    Install(Install),
    /// Print an embedded skill file, such as `references/language.md`
    Show {
        /// Path in the skill
        #[arg(default_value = ENTRY, value_name = "FILE")]
        file: String,
    },
}

#[derive(clap::Args)]
pub(super) struct Install {
    /// Claude Code: `.claude/skills/wizzy-language/`
    #[arg(long)]
    claude: bool,
    /// Codex: `.agents/skills/wizzy-language/`
    #[arg(long)]
    codex: bool,
    /// Write the skill's files into this directory instead, such as
    /// `~/.claude/skills/wizzy-language` for every project
    #[arg(long, value_name = "DIR", conflicts_with_all = ["claude", "codex"])]
    to: Option<PathBuf>,
    /// Replace files that differ from this toolchain's skill
    #[arg(long)]
    force: bool,
}

impl Command {
    pub(super) fn run(self) -> ExitCode {
        match self {
            Self::Show { file } => match read(&file) {
                Some(text) => console::exit(out!("{text}"), ExitCode::SUCCESS),
                None => fail(
                    Format::Human,
                    Failure::Message {
                        code: "unknown-skill-file",
                        message: format!(
                            "no skill file `{file}`; choose {}",
                            names().collect::<Vec<_>>().join(", ")
                        ),
                    },
                ),
            },
            Self::Install(install) => match install.run() {
                Ok(()) => ExitCode::SUCCESS,
                Err(failure) => fail(Format::Human, failure),
            },
        }
    }
}

pub(super) fn names() -> impl Iterator<Item = &'static str> {
    embedded::FILES.iter().map(|&(name, _)| name)
}

pub(super) fn read(name: &str) -> Option<Cow<'static, str>> {
    embedded::FILES
        .iter()
        .find(|&&(path, _)| path == name)
        .map(|&(path, text)| contents(path, text))
}

fn files() -> impl Iterator<Item = (&'static str, Cow<'static, str>)> {
    embedded::FILES
        .iter()
        .map(|&(name, text)| (name, contents(name, text)))
}

// The reference names the toolchain that carries it, as a release archive's copy does.
fn contents(name: &str, text: &'static str) -> Cow<'static, str> {
    if name == "references/language.md" {
        Cow::Owned(text.replacen(
            embedded::SCOPE,
            &format!(
                "This copy tracks Wizzy toolchain {}, language level {}.",
                env!("CARGO_PKG_VERSION"),
                wizc::level::Level::CURRENT
            ),
            1,
        ))
    } else {
        Cow::Borrowed(text)
    }
}

struct Target {
    base: PathBuf,
    directory: PathBuf,
}

enum Planned {
    Same,
    Missing,
    Differs(Vec<u8>),
}

impl Install {
    fn run(self) -> Result<(), Failure> {
        let force = self.force;
        let targets = self.targets()?;
        let mut writes = Vec::new();
        let mut differing = Vec::new();
        for target in &targets {
            let mut current = true;
            for (name, text) in files() {
                let path = name
                    .split('/')
                    .fold(target.directory.clone(), |path, part| path.join(part));
                match plan(&path, text.as_bytes())? {
                    Planned::Same => {}
                    Planned::Missing => {
                        current = false;
                        writes.push((target, path, text, None));
                    }
                    Planned::Differs(found) => {
                        current = false;
                        differing.push(path.display().to_string());
                        writes.push((target, path, text, Some(found)));
                    }
                }
            }
            if current {
                outln!("{} is up to date", target.directory.display())?;
            }
        }
        if !differing.is_empty() && !force {
            return Err(Failure::Message {
                code: "skill-differs",
                message: format!(
                    "nothing was written: {} differ from this toolchain's skill; \
                     rerun with `--force` to replace them",
                    differing.join(", ")
                ),
            });
        }
        for (target, path, text, found) in writes {
            target.prepare(&path)?;
            edit::publish(&path, text.as_bytes(), found.as_deref())?;
            outln!("wrote {}", path.display())?;
        }
        Ok(())
    }

    fn targets(self) -> Result<Vec<Target>, Failure> {
        if let Some(to) = self.to {
            return Ok(vec![Target {
                base: to.clone(),
                directory: to,
            }]);
        }
        let (claude, codex) = if self.claude || self.codex {
            (self.claude, self.codex)
        } else {
            (
                is_directory(".claude"),
                is_directory(".agents") || is_directory(".codex"),
            )
        };
        let targets: Vec<Target> = [
            claude.then(|| Target::project(".claude")),
            codex.then(|| Target::project(".agents")),
        ]
        .into_iter()
        .flatten()
        .collect();
        if targets.is_empty() {
            return Err(Failure::Message {
                code: "no-agent-directory",
                message: "this directory has no `.claude`, `.agents` or `.codex`; name the agent \
                          with `--claude` or `--codex`, or a directory with `--to DIR`"
                    .to_string(),
            });
        }
        Ok(targets)
    }
}

impl Target {
    fn project(agent: &str) -> Self {
        Self {
            base: PathBuf::new(),
            directory: [agent, "skills", NAME].iter().collect(),
        }
    }

    // Every directory between the chosen base and a file is created here or is already a real one, so no write leaves the target.
    fn prepare(&self, file: &Path) -> Result<(), Failure> {
        std::fs::create_dir_all(&self.base).map_err(|error| cannot_write(&self.base, &error))?;
        let below = file
            .parent()
            .and_then(|parent| parent.strip_prefix(&self.base).ok())
            .unwrap_or(Path::new(""));
        let mut path = self.base.clone();
        for part in below {
            path.push(part);
            match std::fs::symlink_metadata(&path) {
                Ok(metadata) if metadata.is_dir() => {}
                Ok(_) => {
                    return Err(Failure::Message {
                        code: "cannot-write",
                        message: format!(
                            "{} is not a directory, and a link is not followed",
                            path.display()
                        ),
                    });
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    std::fs::create_dir(&path).map_err(|error| cannot_write(&path, &error))?;
                }
                Err(error) => return Err(cannot_write(&path, &error)),
            }
        }
        Ok(())
    }
}

fn plan(path: &Path, text: &[u8]) -> Result<Planned, Failure> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Planned::Missing),
        Err(error) => Err(cannot_write(path, &error)),
        Ok(metadata) if !metadata.is_file() => Err(Failure::Message {
            code: "cannot-write",
            message: format!(
                "{} is not a regular file (a link is not followed); nothing was written",
                path.display()
            ),
        }),
        Ok(_) => {
            let current = std::fs::read(path).map_err(|error| cannot_write(path, &error))?;
            Ok(if current == text {
                Planned::Same
            } else {
                Planned::Differs(current)
            })
        }
    }
}

fn is_directory(path: &str) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

fn cannot_write(path: &Path, error: &std::io::Error) -> Failure {
    Failure::Message {
        code: "cannot-write",
        message: format!("cannot write {}: {}", path.display(), io_reason(error)),
    }
}
