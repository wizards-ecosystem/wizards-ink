mod manifest;

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use wizc::diagnostics::Severity;
use wizc::level::Level;
use wizc::project::{ModuleData, imports_resolve, load_project};
use wizexec::io::io_reason;
use wizexec::package::PACKAGE_FILE;

use self::manifest::Manifest;
use super::{Input, Reduction, Stop, Test, ddmin, minimize, refuse, report};
use wizhost::console::eoutln;
use wizhost::transaction::scaffold::{self, ClaimedPath};

type Changes = BTreeMap<String, Option<String>>;

struct Source {
    path: String,
    text: String,
    level: Level,
    entry: bool,
}

struct Project {
    test: Test,
    original: ClaimedPath,
    changes: Changes,
}

pub(super) fn reduce(args: &Reduction) -> ExitCode {
    run(args).unwrap_or_else(|message| refuse(&message))
}

fn run(args: &Reduction) -> Result<ExitCode, String> {
    if args.in_place {
        return Err("--in-place requires a single source file".to_owned());
    }
    let path = args.file.display();
    let root =
        scaffold::canonical_directory(&args.file).map_err(|error| io_reason(&error).to_string())?;
    let target = destination(&root)?;
    if !root.join(PACKAGE_FILE).is_file() {
        return Err(format!(
            "{path} needs a wzi.toml file for project reduction"
        ));
    }
    let mut project = Project::snapshot(args, &root)?;
    let invalid =
        || format!("cannot reduce {path}: the project must load, parse and resolve its imports");
    let sources = sources(project.original.path()).ok_or_else(invalid)?;
    let manifest = Manifest::read(project.original.path()).ok_or_else(invalid)?;
    let initial = project.trial(&Changes::new());
    project.test.require_interesting(&args.file, initial)?;
    let count = sources.len();
    let stopped = project.minimize(sources, &manifest);
    project.verify().map_err(|error| error.to_string())?;
    scaffold::copy(project.original.path(), &target, &project.changes)
        .map_err(|failure| failure.message)?;
    let removed = project
        .changes
        .values()
        .filter(|change| change.is_none())
        .count();
    let change = format!("{count} to {} source files", count - removed);
    Ok(report(args, &project.test, &change, &target, stopped))
}

fn destination(root: &Path) -> Result<PathBuf, String> {
    let mut name = root
        .file_name()
        .ok_or("project reduction needs a directory with a parent")?
        .to_os_string();
    name.push(".reduced");
    let target = root.with_file_name(name);
    match fs::symlink_metadata(&target) {
        Ok(_) => Err(format!("`{}` already exists", target.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(target),
        Err(error) => Err(format!("{}: {}", target.display(), io_reason(&error))),
    }
}

fn load(root: &Path) -> Option<(Vec<ModuleData>, usize)> {
    let (modules, entry) = load_project(root).ok()?;
    if modules
        .iter()
        .filter(|module| module.in_root_package())
        .any(|module| {
            module
                .syntax_diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.severity == Severity::Error)
        })
        || !imports_resolve(&modules).ok()?
    {
        return None;
    }
    Some((modules, entry))
}

fn sources(root: &Path) -> Option<Vec<Source>> {
    let (modules, entry) = load(root)?;
    modules
        .into_iter()
        .enumerate()
        .filter(|(_, module)| module.in_root_package())
        .map(|(index, module)| {
            let path = Path::new(&module.path).strip_prefix(root).ok()?.to_str()?;
            Some(Source {
                path: path.replace('\\', "/"),
                level: module.level(),
                text: module.source,
                entry: index == entry,
            })
        })
        .collect()
}

impl Project {
    fn snapshot(args: &Reduction, root: &Path) -> Result<Self, String> {
        let test = Test::new(args, Input::Project)?;
        let changes = Changes::new();
        let original =
            scaffold::copy_claimed(root, &test.directory.path().join("original"), &changes)
                .map_err(|failure| failure.message)?;
        Ok(Self {
            test,
            original,
            changes,
        })
    }

    fn verify(&self) -> std::io::Result<()> {
        self.test.directory.verify_directory("reducer directory")?;
        self.original.verify_directory("original project")
    }

    fn trial(&mut self, changes: &Changes) -> Result<bool, Stop> {
        self.test.ready()?;
        self.original
            .verify_directory("original project")
            .map_err(|error| Stop::Failed(error.to_string()))?;
        let copy = scaffold::copy_claimed(self.original.path(), &self.test.candidate, changes)
            .map_err(|failure| Stop::Failed(failure.message))?;
        let result = if changes.is_empty() || load(copy.path()).is_some() {
            self.test.execute()
        } else {
            Ok(false)
        };
        self.verify()
            .and_then(|()| copy.verify_directory("candidate project"))
            .and_then(|()| fs::remove_dir_all(copy.path()))
            .map_err(|error| Stop::Failed(error.to_string()))?;
        result
    }

    fn adopt(&mut self, changes: Changes) -> Result<bool, Stop> {
        if !self.trial(&changes)? {
            return Ok(false);
        }
        self.changes = changes;
        Ok(true)
    }

    fn remove(&mut self, count: usize, edit: impl Fn(&[bool], &mut Changes)) -> Result<(), Stop> {
        let base = self.changes.clone();
        let mut seen = HashSet::new();
        ddmin(count, |removed| {
            if !seen.insert(removed.to_vec()) {
                return Ok(false);
            }
            let mut changes = base.clone();
            edit(removed, &mut changes);
            self.adopt(changes)
        })
    }

    fn minimize(&mut self, sources: Vec<Source>, manifest: &Manifest) -> Result<(), Stop> {
        let optional: Vec<_> = sources.iter().filter(|source| !source.entry).collect();
        self.remove(optional.len(), |removed, changes| {
            for (source, &remove) in optional.iter().zip(removed) {
                if remove {
                    changes.insert(source.path.clone(), None);
                }
            }
        })?;
        for source in sources {
            if self.changes.contains_key(&source.path) {
                continue;
            }
            let (_, stopped) = minimize(source.text, source.level, |text| {
                let mut changes = self.changes.clone();
                changes.insert(source.path.clone(), Some(text.to_owned()));
                self.adopt(changes)
            });
            stopped?;
        }
        self.remove(manifest.len(), |removed, changes| {
            manifest.prune(removed, changes);
        })
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        if let Err(error) = self
            .verify()
            .and_then(|()| fs::remove_dir_all(self.original.path()))
        {
            let _ = eoutln!(
                "warning: {} is left behind: {}",
                self.original.path().display(),
                io_reason(&error)
            );
        }
    }
}
