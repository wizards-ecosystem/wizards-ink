use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::sync::Arc;

use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::level::Level;
use wizexec::foreign::sources::{LockedComponent, LockedLibrary, Sources};

use super::activation::{self, Graph, Reach};
use super::assess::assess;
use super::build::{self, Trusted, check_plugins};
use super::compare::judge;
use super::diff::{Report, fact_digest, package_diff, standing};
use super::digest::{is_digest, tree_digest};
use super::fields::PACKAGE_FILE_CODES;
use super::graph::{Loaded, Member};
use super::lock::{Acknowledgment, Lock, LockSource, Trust};
use super::policy::Fact;
use super::registry::{self, Judged, Keys, Registry};
use super::resolution::{Online, Resolution, enforce_evidence, from_lock, resolve, stale};
use super::schema::{
    DEFAULT_REGISTRY, PackageFile, Requirement, Target, Version, parse_package_file,
};
use super::store::{self, Files, Project};
use super::{LOCK_FILE, PACKAGE_FILE, parse_doc, refuse};
use wizexec::sha256::sha256_hex;

pub(super) use super::schema::TOOLCHAIN;

fn read_text(project: &Project, name: &str) -> Result<Option<String>, CompilerError> {
    match project.dir.read(name).and_then(wizexec::io::utf8) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(store::unreadable_package(&project.root.join(name), &error)),
    }
}

fn read_root(
    request: &CompilerRequest,
    project: &Project,
) -> Result<Option<PackageFile>, CompilerError> {
    let Some(text) = read_text(project, PACKAGE_FILE)? else {
        return Ok(None);
    };
    parse_package_file(request, PACKAGE_FILE, &text, true).map(Some)
}

fn read_lock(
    request: &CompilerRequest,
    project: &Project,
) -> Result<Option<(Lock, String)>, CompilerError> {
    let Some(text) = read_text(project, LOCK_FILE)? else {
        return Ok(None);
    };
    Lock::parse(request, LOCK_FILE, &text).map(|lock| Some((lock, text)))
}

/// The `.wzi` files directly under a package's `src/`, by file name.
fn source_files(files: &Files) -> impl Iterator<Item = (&str, &[u8])> {
    files.iter().filter_map(|(path, content)| {
        let name = path.strip_prefix("src/")?;
        (name.strip_suffix(".wzi").is_some() && !name.contains('/'))
            .then_some((name, content.as_slice()))
    })
}

fn check_shadows(
    request: &CompilerRequest,
    package: &str,
    file: &PackageFile,
    stems: &HashSet<String>,
) -> Result<(), CompilerError> {
    for dependency in &file.dependencies {
        request.work(1)?;
        if stems.contains(&dependency.key) {
            return Err(refuse(
                "dependency-shadows-module",
                PACKAGE_FILE,
                Some(dependency.pos),
                format_args!(
                    "`{package}` has a module named `{key}`, so `import {key}` could mean either it or the dependency: rename one",
                    key = dependency.key
                ),
            ));
        }
    }
    Ok(())
}

fn root_stems(
    request: &CompilerRequest,
    project: &Project,
) -> Result<HashSet<String>, CompilerError> {
    let mut stems = HashSet::new();
    for directory in ["src", "tests"] {
        let Ok(entries) = project.dir.read_dir(directory) else {
            continue;
        };
        for entry in entries {
            request.work(1)?;
            let entry = entry.map_err(|error| store::unreadable(&project.root, &error))?;
            if let Ok(name) = entry.file_name().into_string()
                && let Some(stem) = name.strip_suffix(".wzi")
            {
                stems.insert(stem.to_string());
            }
        }
    }
    Ok(stems)
}

fn check_graph_shadows(
    request: &CompilerRequest,
    project: &Project,
    resolution: &Resolution,
) -> Result<(), CompilerError> {
    check_shadows(
        request,
        &resolution.root.name,
        &resolution.root,
        &root_stems(request, project)?,
    )?;
    for member in &resolution.members {
        let stems = source_files(&member.files)
            .filter_map(|(name, _)| name.strip_suffix(".wzi"))
            .map(str::to_string)
            .collect();
        check_shadows(request, &member.identity.name, &member.file, &stems)?;
    }
    Ok(())
}

/// The build list a project's lock pins, re-resolved offline; the lock itself is `None` for a project with no dependencies and no lock.
fn locked_resolution(
    request: &CompilerRequest,
    project: &Project,
    root: &PackageFile,
) -> Result<(Resolution, Option<(Lock, String)>), CompilerError> {
    let held = read_lock(request, project)?;
    let resolution = match &held {
        None if root.dependencies.is_empty() => Resolution {
            root: root.clone(),
            members: Vec::new(),
        },
        None => {
            return Err(stale(format_args!(
                "the package has dependencies and no `{LOCK_FILE}`"
            )));
        }
        Some((lock, _)) => from_lock(request, project, root, lock)?,
    };
    check_graph_shadows(request, project, &resolution)?;
    check_plugins(request, &resolution)?;
    Ok((resolution, held))
}

/// The language level of the sources a project loads from `root`: its package file's, or the current level where it has none.
pub fn level_at(request: &CompilerRequest, root: &Path) -> Result<Level, CompilerError> {
    let Some(project) = Project::existing(root)? else {
        return Ok(Level::CURRENT);
    };
    Ok(read_root(request, &project)?.map_or(Level::CURRENT, |file| file.level))
}

/// The package project at `project`, re-resolved offline from its lock; `None` when it has no package file.
pub fn load_graph(
    request: &CompilerRequest,
    project: &Project,
) -> Result<Option<Loaded>, CompilerError> {
    let Some(root) = read_root(request, project)? else {
        return Ok(None);
    };
    let (resolution, held) = locked_resolution(request, project, &root)?;
    build::verify_trust(
        request,
        project,
        &resolution,
        held.as_ref().map(|(lock, _)| lock),
    )?;
    let graph = activation::build(&resolution, Reach::Host(Target::host()));
    finish(
        &resolution,
        &graph,
        held.map(|(_, text)| sha256_hex(text.as_bytes())),
    )
    .map(Some)
}

/// The `.wzi` files of a tree's `src/` as its digest covered them: file name and text.
pub(super) fn sources_of(
    files: &Files,
    directory: &str,
) -> Result<Vec<(String, String)>, CompilerError> {
    let mut sources = Vec::new();
    for (name, content) in source_files(files) {
        let text = std::str::from_utf8(content).map_err(|error| {
            refuse(
                "cannot-read",
                &format!("{directory}/src/{name}"),
                None,
                format_args!(
                    "the file is not UTF-8 (invalid byte {})",
                    error.valid_up_to()
                ),
            )
        })?;
        sources.push((name.to_string(), text.to_string()));
    }
    Ok(sources)
}

pub(super) fn finish(
    resolution: &Resolution,
    graph: &Graph,
    lock_digest: Option<String>,
) -> Result<Loaded, CompilerError> {
    let mut members = Vec::with_capacity(graph.active.len());
    for active in &graph.active {
        let member = &resolution.members[active.member];
        let directory = member
            .path
            .clone()
            .unwrap_or_else(|| Project::cache_path(&member.tree));
        let sources = sources_of(&member.files, &directory)?;
        members.push(Member {
            name: member.identity.name.clone(),
            version: member.version,
            tree: member.tree.clone(),
            source: member.source().text(),
            scope: Arc::clone(&active.scope),
            level: member.file.level,
            directory,
            sources,
        });
    }
    Ok(Loaded {
        root: Arc::clone(&graph.root),
        root_file: resolution.root.clone(),
        members,
        lock_digest,
    })
}

/// `sha256` over the toolchain, the root's tree, the lock, and the active members' trees.
pub fn program_identity(
    request: &CompilerRequest,
    project: &Project,
    loaded: &Loaded,
) -> Result<String, CompilerError> {
    let root = store::read_tree(request, &project.dir, &project.root.display().to_string())?;
    let mut text = format!(
        "wizzy.identity-v1\ntoolchain {TOOLCHAIN}\nroot {}\nlock {}\n",
        tree_digest(&root),
        loaded.lock_digest.as_deref().unwrap_or("none")
    );
    let mut active: Vec<String> = loaded
        .members
        .iter()
        .map(|member| {
            format!(
                "active {} {} {}\n",
                member.name, member.version, member.tree
            )
        })
        .collect();
    active.sort();
    text.extend(active);
    Ok(sha256_hex(text.as_bytes()))
}

#[derive(Debug, serde::Serialize)]
pub struct DescribedPackage {
    pub name: String,
    pub version: String,
    pub level: Level,
    pub source: String,
    pub tree: String,
}

/// The program identity and the packages it holds, as `wzi capabilities --json` reports them.
#[derive(Debug, serde::Serialize)]
pub struct Description {
    pub identity: String,
    pub toolchain: &'static str,
    pub root: String,
    pub level: Level,
    /// The oldest toolchain the root names, when it names one.
    pub pinned: Option<String>,
    pub packages: Vec<DescribedPackage>,
}

pub fn describe(
    request: &CompilerRequest,
    project: &Project,
) -> Result<Option<Description>, CompilerError> {
    let Some(loaded) = load_graph(request, project)? else {
        return Ok(None);
    };
    Ok(Some(Description {
        identity: program_identity(request, project, &loaded)?,
        toolchain: TOOLCHAIN,
        root: loaded.root_file.name.clone(),
        level: loaded.root_file.level,
        pinned: loaded
            .root_file
            .toolchain
            .map(|version| version.to_string()),
        packages: loaded
            .members
            .iter()
            .map(|member| DescribedPackage {
                name: member.name.clone(),
                version: member.version.to_string(),
                level: member.level,
                source: member.source.clone(),
                tree: member.tree.clone(),
            })
            .collect(),
    }))
}

/// Puts every locked artifact in the cache from the registries the package file names; nothing is fetched that the lock does not pin.
pub fn prepare(request: &CompilerRequest, project: &Project) -> Result<(), CompilerError> {
    let Some(root) = read_root(request, project)? else {
        return Ok(());
    };
    let Some((lock, _)) = read_lock(request, project)? else {
        return Ok(());
    };
    let mut opened: Vec<(String, Result<Registry, String>)> = Vec::new();
    for package in &lock.packages {
        request.poll()?;
        let LockSource::Registry(name) = &package.source else {
            continue;
        };
        let Some(definition) = root.registries.iter().find(|held| held.name == *name) else {
            return Err(refuse(
                "unknown-registry",
                PACKAGE_FILE,
                None,
                format_args!("no registry is named `{name}`: add it under `[registries]`"),
            ));
        };
        let at = if let Some(at) = opened.iter().position(|(held, _)| held == name) {
            at
        } else {
            let registry = match Registry::open_named(request, project, definition) {
                Ok(registry) => Ok(registry),
                Err(CompilerError::Load(load)) if load.code == "cannot-read" => Err(load.message),
                Err(error) => return Err(error),
            };
            opened.push((name.clone(), registry));
            opened.len() - 1
        };
        let registry = &opened[at].1;
        if let Ok(registry) = registry
            && let Some(row) = registry
                .rows(request, &package.name)?
                .iter()
                .find(|row| row.version == package.version)
            && row.tree != package.tree
        {
            return Err(refuse(
                "artifact-mismatch",
                LOCK_FILE,
                None,
                format_args!(
                    "{} {} is pinned to {} but registry `{name}` indexes it as {}: run `wzi update` after checking the registry",
                    package.name, package.version, package.tree, row.tree
                ),
            ));
        }
        if store::is_cached(project, &package.tree) {
            continue;
        }
        let not_cached = |why: &str| {
            refuse(
                "not-cached",
                &Project::cache_path(&package.tree),
                None,
                format_args!(
                    "{} {} is not cached and registry `{name}` cannot supply it ({why})",
                    package.name, package.version
                ),
            )
        };
        let registry = match registry {
            Ok(registry) => registry,
            Err(why) => return Err(not_cached(why)),
        };
        if !registry.has_artifact(&package.tree) {
            return Err(not_cached("the registry does not hold it"));
        }
        let files = registry.artifact(request, &package.tree)?;
        let cache = store::cache_dir(project)?;
        store::place_tree(request, &cache, &package.tree, ".wzi/cache", &files)?;
    }
    Ok(())
}

fn requirement_text(version: Version, registry: &str, targets: &[Target]) -> String {
    let mut parts = vec![format!("version = \"{version}\"")];
    if registry != DEFAULT_REGISTRY {
        parts.push(format!("registry = \"{registry}\""));
    }
    if !targets.is_empty() {
        let names: Vec<String> = targets
            .iter()
            .map(|target| format!("\"{}\"", target.name()))
            .collect();
        parts.push(format!("targets = [{}]", names.join(", ")));
    }
    format!("{{ {} }}", parts.join(", "))
}

/// `text` with `[dependencies]` naming `key` at `version` from `registry`, every other line as it was.
fn with_dependency(
    request: &CompilerRequest,
    text: &str,
    file: &PackageFile,
    key: &str,
    version: Version,
    registry: &str,
) -> Result<String, CompilerError> {
    let doc = parse_doc(request, PACKAGE_FILE, text)?;
    let existing = file
        .dependencies
        .iter()
        .find(|dependency| dependency.key == key);
    let targets: &[Target] = match existing.map(|dependency| &dependency.requirement) {
        Some(Requirement::Registry { targets, .. }) => targets,
        _ => &[],
    };
    let line = format!("{key} = {}", requirement_text(version, registry, targets));
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    let carriage = |line: String| {
        if newline == "\r\n" {
            format!("{line}\r")
        } else {
            line
        }
    };
    let section = doc
        .sections
        .iter()
        .find(|section| section.name == "dependencies");
    match (section, existing) {
        (Some(section), Some(_)) => {
            let entry = section.entries.iter().find(|entry| entry.key == key);
            if let Some(entry) = entry {
                lines[entry.pos.line as usize - 1] = carriage(line);
            }
        }
        (Some(section), None) => {
            let after = section
                .entries
                .last()
                .map_or(section.pos.line, |entry| entry.pos.line);
            lines.insert(after as usize, carriage(line));
        }
        (None, _) => {
            while lines.last().is_some_and(|last| last.trim().is_empty()) {
                lines.pop();
            }
            lines.push(carriage(String::new()));
            lines.push(carriage("[dependencies]".to_string()));
            lines.push(carriage(line));
            lines.push(String::new());
        }
    }
    Ok(lines.join("\n"))
}

/// The package file `text` with its `[package]` naming `level`, every other line as it was.
pub fn with_level(
    request: &CompilerRequest,
    text: &str,
    level: Level,
) -> Result<String, CompilerError> {
    let doc = parse_doc(request, PACKAGE_FILE, text)?;
    let line = format!("level = \"{level}\"");
    let carriage = if text.contains("\r\n") { "\r" } else { "" };
    let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    let Some(package) = doc
        .sections
        .iter()
        .find(|section| section.name == "package")
    else {
        return Err(refuse(
            PACKAGE_FILE_CODES.missing,
            PACKAGE_FILE,
            None,
            format_args!("the package file needs a `[package]` table"),
        ));
    };
    if let Some(entry) = package.entries.iter().find(|entry| entry.key == "level") {
        lines[entry.pos.line as usize - 1] = format!("{line}{carriage}");
    } else {
        let after = package
            .entries
            .last()
            .map_or(package.pos.line, |entry| entry.pos.line);
        lines.insert(after as usize, format!("{line}{carriage}"));
    }
    let edited = lines.join("\n");
    parse_package_file(request, PACKAGE_FILE, &edited, true)?;
    Ok(edited)
}

#[derive(Debug)]
pub struct Locks {
    pub members: Vec<(String, Version)>,
    pub changed: bool,
    pub report: Report,
    /// Names the registry holds that read like a dependency `wzi add` was asked for.
    pub warnings: Vec<String>,
}

/// What an install did: it locked, or a `deny` policy stopped it before anything was written.
#[derive(Debug)]
pub enum Outcome {
    Locked(Locks),
    Denied(Report),
}

fn write_atomic(project: &Project, path: &str, content: &[u8]) -> Result<(), CompilerError> {
    if let Some((parent, _)) = path.rsplit_once('/') {
        project
            .dir
            .create_dir_all(parent)
            .map_err(|error| store::cannot_write(path, &error))?;
    }
    store::write_atomic(&project.dir, path, content)
        .map_err(|error| store::cannot_write(path, &error))
}

/// The `[[trust]]` rows of `lock` for steps `root` declares: a writer drops the rest, as a load refuses them.
fn declared_trust(root: &PackageFile, lock: &Lock) -> Vec<Trust> {
    lock.trust
        .iter()
        .filter(|row| root.build.iter().any(|step| step.name == row.step))
        .cloned()
        .collect()
}

/// Resolves and locks `root`; `manifest` is the edited package file to write with the lock and the text it replaces.
fn lock_project(
    request: &CompilerRequest,
    project: &Project,
    root: &PackageFile,
    manifest: Option<(&str, &str)>,
    offline: bool,
    acknowledged: &[Acknowledgment],
) -> Result<Outcome, CompilerError> {
    let previous = read_lock(request, project)?;
    let mut online = Online::new(
        project,
        root,
        previous.as_ref().map(|(lock, _)| lock),
        offline,
    );
    let resolution = resolve(request, &mut online)?;
    check_graph_shadows(request, project, &resolution)?;
    check_plugins(request, &resolution)?;
    let facts = assess(request, project, &resolution)?;
    let mut held = previous
        .as_ref()
        .map(|(lock, _)| lock.acknowledgments.clone())
        .unwrap_or_default();
    held.extend_from_slice(acknowledged);
    let mut lock = resolution.lock(TOOLCHAIN, &facts, held);
    if let Some((previous, _)) = &previous {
        lock.trust = declared_trust(root, previous);
    }
    enforce_evidence(
        root.policy,
        resolution
            .members
            .iter()
            .zip(&facts)
            .map(|(member, facts)| {
                (
                    member.identity.name.as_str(),
                    member.version,
                    facts.native.as_slice(),
                )
            }),
    )?;
    let before = previous.as_ref().map_or_else(
        || Lock::new(TOOLCHAIN, &root.name, Vec::new(), Vec::new()),
        |(lock, _)| lock.clone(),
    );
    let report = package_diff(&before, &lock, &resolution.direct(), &root.policy);
    if !report.denied().is_empty() {
        return Ok(Outcome::Denied(report));
    }
    lock.acknowledgments = standing(&lock);
    request.poll()?;
    let emitted = lock.emit();
    let relock = previous.as_ref().map(|(_, held)| held.as_str()) != Some(emitted.as_str());
    if let Some((edited, _)) = manifest {
        write_atomic(project, PACKAGE_FILE, edited.as_bytes())?;
    }
    if relock && let Err(error) = write_atomic(project, LOCK_FILE, emitted.as_bytes()) {
        if let Some((_, original)) = manifest {
            let _ = write_atomic(project, PACKAGE_FILE, original.as_bytes());
        }
        return Err(error);
    }
    Ok(Outcome::Locked(Locks {
        members: resolution
            .members
            .iter()
            .map(|member| (member.identity.name.clone(), member.version))
            .collect(),
        changed: relock || manifest.is_some(),
        report,
        warnings: Vec::new(),
    }))
}

fn root_text(
    request: &CompilerRequest,
    project: &Project,
) -> Result<(String, PackageFile), CompilerError> {
    let Some(text) = read_text(project, PACKAGE_FILE)? else {
        return Err(refuse(
            "no-package-file",
            PACKAGE_FILE,
            None,
            format_args!("there is no `{PACKAGE_FILE}` here: `wzi new` writes one"),
        ));
    };
    let file = parse_package_file(request, PACKAGE_FILE, &text, true)?;
    Ok((text, file))
}

/// Resolve the package's requirements against its registries and pin them in `wzi.lock`.
pub fn update(
    request: &CompilerRequest,
    root: &Path,
    offline: bool,
    acknowledged: &[Acknowledgment],
) -> Result<Outcome, CompilerError> {
    let project = Project::ambient(root)?;
    let (_, file) = root_text(request, &project)?;
    lock_project(request, &project, &file, None, offline, acknowledged)
}

/// Require `key` at `version` (or the latest the registry has), then lock.
pub fn add(
    request: &CompilerRequest,
    root: &Path,
    key: &str,
    version: Option<Version>,
    registry: Option<&str>,
    offline: bool,
    acknowledged: &[Acknowledgment],
) -> Result<Outcome, CompilerError> {
    change_dependency(
        request,
        root,
        key,
        version,
        Change::Add(registry),
        offline,
        acknowledged,
    )
}

/// Raise the root's minimum for `key` to `version`, or to the latest the registry has, then lock.
pub fn raise(
    request: &CompilerRequest,
    root: &Path,
    key: &str,
    version: Option<Version>,
    offline: bool,
    acknowledged: &[Acknowledgment],
) -> Result<Outcome, CompilerError> {
    change_dependency(
        request,
        root,
        key,
        version,
        Change::Raise,
        offline,
        acknowledged,
    )
}

#[derive(Clone, Copy)]
enum Change<'registry> {
    Add(Option<&'registry str>),
    Raise,
}

fn registry_for<'registry>(
    key: &str,
    existing: Option<&'registry super::schema::Dependency>,
    change: Change<'registry>,
) -> Result<(&'registry str, Option<u32>), CompilerError> {
    let requested = match change {
        Change::Add(registry) => {
            if let Err(reason) = super::schema::valid_name(key) {
                return Err(refuse(
                    "invalid-package-field",
                    PACKAGE_FILE,
                    None,
                    format_args!("`{key}` is not a package name: {reason}"),
                ));
            }
            registry
        }
        Change::Raise if existing.is_none() => {
            return Err(refuse(
                "unknown-dependency",
                PACKAGE_FILE,
                None,
                format_args!("`{key}` is not in `[dependencies]`: `wzi add {key}` requires it"),
            ));
        }
        Change::Raise => None,
    };
    let (held, major) = match existing {
        Some(dependency) => match &dependency.requirement {
            Requirement::Registry {
                registry, version, ..
            } => (Some(registry.as_str()), Some(version.major)),
            Requirement::Path(path) => {
                if matches!(change, Change::Raise) {
                    return Err(refuse(
                        "unknown-dependency",
                        PACKAGE_FILE,
                        Some(dependency.pos),
                        format_args!("`{key}` is a path dependency: it has no version to raise"),
                    ));
                }
                return Err(refuse(
                    "dependency-form-conflict",
                    PACKAGE_FILE,
                    Some(dependency.pos),
                    format_args!(
                        "`{key}` is already a path dependency (`{{ path = \"{path}\" }}`): adding it as a registry dependency (`{{ version = ... }}`) would replace it, so remove the path form first"
                    ),
                ));
            }
        },
        None => (None, None),
    };
    Ok((requested.or(held).unwrap_or(DEFAULT_REGISTRY), major))
}

fn change_dependency(
    request: &CompilerRequest,
    root: &Path,
    key: &str,
    version: Option<Version>,
    change: Change<'_>,
    offline: bool,
    acknowledged: &[Acknowledgment],
) -> Result<Outcome, CompilerError> {
    let project = Project::ambient(root)?;
    let (text, file) = root_text(request, &project)?;
    let existing = file
        .dependencies
        .iter()
        .find(|dependency| dependency.key == key);
    let (registry_name, major) = registry_for(key, existing, change)?;
    let definition = file
        .registries
        .iter()
        .find(|held| held.name == registry_name);
    let opened = match definition {
        Some(definition) if !offline && (version.is_none() || existing.is_none()) => {
            Some(Registry::open_named(request, &project, definition)?)
        }
        _ => None,
    };
    let version = match (version, &opened) {
        (Some(version), _) => version,
        (None, Some(opened)) => latest(request, opened, registry_name, key, major)?,
        (None, None) => return Err(unread_registry(registry_name, definition.is_some())),
    };
    let edited = with_dependency(request, &text, &file, key, version, registry_name)?;
    if crate::compiler_control::materialize::text_eq(request.control(), &text, &edited)? {
        return lock_project(request, &project, &file, None, offline, acknowledged);
    }
    let edited_file = parse_package_file(request, PACKAGE_FILE, &edited, true)?;
    let warnings = match &opened {
        Some(opened) if existing.is_none() => near_names(request, opened, registry_name, key)?,
        _ => Vec::new(),
    };
    let outcome = lock_project(
        request,
        &project,
        &edited_file,
        Some((edited.as_str(), text.as_str())),
        offline,
        acknowledged,
    )?;
    Ok(match outcome {
        Outcome::Locked(locks) => Outcome::Locked(Locks { warnings, ..locks }),
        Outcome::Denied(report) => Outcome::Denied(Report { warnings, ..report }),
    })
}

fn near_names(
    request: &CompilerRequest,
    opened: &Registry,
    registry: &str,
    key: &str,
) -> Result<Vec<String>, CompilerError> {
    Ok(opened
        .near(request, key)?
        .into_iter()
        .map(|other| format!("`{key}` reads like or is one edit from `{other}`, which registry `{registry}` also holds"))
        .collect())
}

/// Why `wzi add` has no open registry to ask for a version: the root names none, or `--offline` forbids reading it.
fn unread_registry(registry: &str, defined: bool) -> CompilerError {
    if defined {
        refuse(
            "not-cached",
            PACKAGE_FILE,
            None,
            format_args!("registry `{registry}` is not read under `--offline`"),
        )
    } else {
        refuse(
            "unknown-registry",
            PACKAGE_FILE,
            None,
            format_args!("no registry is named `{registry}`: add it under `[registries]`"),
        )
    }
}

fn latest(
    request: &CompilerRequest,
    opened: &Registry,
    registry: &str,
    key: &str,
    major: Option<u32>,
) -> Result<Version, CompilerError> {
    opened
        .rows(request, key)?
        .iter()
        .rfind(|row| !row.yanked && major.is_none_or(|major| row.version.major == major))
        .map(|row| row.version)
        .ok_or_else(|| {
            refuse(
                "unknown-version",
                PACKAGE_FILE,
                None,
                format_args!("registry `{registry}` has no unyanked version of `{key}`"),
            )
        })
}

#[derive(Debug)]
pub struct Published {
    pub name: String,
    pub version: Version,
    pub tree: String,
    pub already: bool,
    pub publisher: Option<String>,
}

/// Publishes the package at `package` to the registry directory, signed when `keys` are given.
pub fn publish(
    request: &CompilerRequest,
    package: &Path,
    registry: &Path,
    keys: Option<&Keys<'_>>,
) -> Result<Published, CompilerError> {
    let judged = judge(request, package, registry)?;
    publish_judged(request, package, registry, keys, &judged)
}

/// Publishes the tree `judged` compared, unless the registry has gained a release between it and the one it was
/// compared with.
pub fn publish_judged(
    request: &CompilerRequest,
    package: &Path,
    registry: &Path,
    keys: Option<&Keys<'_>>,
    judged: &Judged,
) -> Result<Published, CompilerError> {
    let published = registry::publish(request, package, registry, keys, judged)?;
    Ok(Published {
        name: published.file.name,
        version: published.file.version,
        tree: published.tree,
        already: published.already,
        publisher: published.publisher,
    })
}

pub fn yank(
    request: &CompilerRequest,
    registry: &Path,
    name: &str,
    version: Version,
    undo: bool,
) -> Result<bool, CompilerError> {
    let opened = Registry::open_ambient(request, registry)?;
    registry::yank(request, &opened, name, version, !undo)
}

/// The six facts of every locked package under the root's policy, as a first install would show them.
#[derive(Debug, serde::Serialize)]
pub struct Audited {
    pub identity: String,
    pub report: Report,
}

pub fn audit(request: &CompilerRequest, root: &Path) -> Result<Audited, CompilerError> {
    let project = Project::ambient(root)?;
    let (_, file) = root_text(request, &project)?;
    let (resolution, held) = locked_resolution(request, &project, &file)?;
    let lock = held.as_ref().map_or_else(
        || Lock::new(TOOLCHAIN, &file.name, Vec::new(), Vec::new()),
        |(lock, _)| lock.clone(),
    );
    build::undeclared_trust(&file.build, &lock)?;
    let facts = assess(request, &project, &resolution)?;
    for (member, found) in resolution.members.iter().zip(&facts) {
        let row = lock
            .packages
            .iter()
            .find(|row| row.name == member.identity.name && row.version == member.version);
        let plugins = member
            .file
            .plugin
            .as_ref()
            .map_or_else(Vec::new, build::PluginDecl::facts);
        let agrees = row.is_some_and(|row| {
            row.declared == found.declared
                && row.inferred == found.inferred
                && row.native == found.native
                && row.plugins == plugins
                && row.components == member.components(&found.components)
        });
        if !agrees {
            return Err(stale(format_args!(
                "the facts it records for {} {} are not what its source declares and exercises",
                member.identity.name, member.version
            )));
        }
    }
    let graph = activation::build(&resolution, Reach::Host(Target::host()));
    let loaded = finish(
        &resolution,
        &graph,
        held.map(|(_, text)| sha256_hex(text.as_bytes())),
    )?;
    let empty = Lock::new(TOOLCHAIN, &file.name, Vec::new(), Vec::new());
    Ok(Audited {
        identity: program_identity(request, &project, &loaded)?,
        report: package_diff(&empty, &lock, &resolution.direct(), &file.policy),
    })
}

impl Acknowledgment {
    /// The row `wzi audit --acknowledge package@version fact digest` names.
    pub fn parse(package: &str, fact: &str, digest: &str) -> Result<Self, CompilerError> {
        let invalid = |why: String| {
            refuse(
                "invalid-acknowledgment",
                LOCK_FILE,
                None,
                format_args!("{why}"),
            )
        };
        let (name, version) = package
            .split_once('@')
            .and_then(|(name, version)| Some((name, Version::parse(version)?)))
            .ok_or_else(|| invalid(format!("`{package}` is not `package@major.minor.patch`")))?;
        super::schema::valid_name(name)
            .map_err(|reason| invalid(format!("`{name}` is not a package name: {reason}")))?;
        let fact = Fact::parse(fact).ok_or_else(|| {
            invalid(format!(
                "`{fact}` is not a fact an acknowledgment covers: write `declared`, `inferred`, `native`, `provenance` or `artifacts`"
            ))
        })?;
        if !is_digest(digest) {
            return Err(invalid(format!("`{digest}` is not a fact digest")));
        }
        Ok(Self {
            package: name.to_string(),
            version,
            fact,
            digest: digest.to_string(),
        })
    }
}

/// Records `row` in the lock, replacing the file whole; a stopped call leaves the old lock.
pub fn acknowledge(
    request: &CompilerRequest,
    root: &Path,
    row: Acknowledgment,
) -> Result<bool, CompilerError> {
    let project = Project::ambient(root)?;
    let (_, file) = root_text(request, &project)?;
    let held = read_lock(request, &project)?;
    let lock = held.as_ref().map_or_else(
        || Lock::new(TOOLCHAIN, &file.name, Vec::new(), Vec::new()),
        |(lock, _)| lock.clone(),
    );
    if let Some(package) = lock
        .packages
        .iter()
        .find(|package| package.name == row.package && package.version == row.version)
        && fact_digest(package, row.fact) != row.digest
    {
        return Err(refuse(
            "acknowledgment-mismatch",
            LOCK_FILE,
            None,
            format_args!(
                "{} {} holds {} as {}, not {}",
                row.package,
                row.version,
                row.fact.name(),
                fact_digest(package, row.fact),
                row.digest
            ),
        ));
    }
    let mut acknowledgments = lock.acknowledgments.clone();
    acknowledgments.push(row);
    let trust = declared_trust(&file, &lock);
    let mut updated = Lock::new(&lock.toolchain, &lock.root, lock.packages, acknowledgments);
    updated.trust = trust;
    let emitted = updated.emit();
    if held.as_ref().map(|(_, text)| text.as_str()) == Some(emitted.as_str()) {
        return Ok(false);
    }
    request.poll()?;
    write_atomic(&project, LOCK_FILE, emitted.as_bytes())?;
    Ok(true)
}

/// What `wzi audit --trust` did for one step.
#[derive(Debug, serde::Serialize)]
pub struct TrustedStep {
    pub step: String,
    pub plugin: String,
    pub key: String,
    pub outputs: Vec<String>,
    /// The declared tools the step ran, as `name:sha256`.
    pub tools: Vec<String>,
    /// How many times the plugin ran: none when a verified cache entry answered.
    pub runs: u32,
}

/// Runs the root's build steps, places their outputs and records a `[[trust]]` row for each; a failed or stopped step leaves the tree and the old lock as they were.
pub fn trust(request: &CompilerRequest, root: &Path) -> Result<Vec<TrustedStep>, CompilerError> {
    let project = Project::ambient(root)?;
    let (_, file) = root_text(request, &project)?;
    let (resolution, held) = locked_resolution(request, &project, &file)?;
    let steps = build::trust(
        request,
        &project,
        &resolution,
        held.as_ref().map(|(lock, _)| lock),
    )?;
    let lock = held.as_ref().map_or_else(
        || Lock::new(TOOLCHAIN, &file.name, Vec::new(), Vec::new()),
        |(lock, _)| lock.clone(),
    );
    let trust = steps.iter().map(|step| step.row.clone()).collect();
    let mut updated = Lock::new(
        &lock.toolchain,
        &lock.root,
        lock.packages,
        lock.acknowledgments,
    );
    updated.trust = trust;
    request.poll()?;
    for Trusted { outputs, .. } in &steps {
        for (path, content) in outputs {
            write_atomic(&project, path, content)?;
        }
    }
    let emitted = updated.emit();
    if held.as_ref().map(|(_, text)| text.as_str()) != Some(emitted.as_str()) {
        write_atomic(&project, LOCK_FILE, emitted.as_bytes())?;
    }
    Ok(steps
        .into_iter()
        .map(|step| TrustedStep {
            step: step.row.step,
            plugin: step.row.plugin,
            tools: step.row.tools,
            key: step.key,
            outputs: step.outputs.into_iter().map(|(path, _)| path).collect(),
            runs: step.runs,
        })
        .collect())
}

/// What a launch reads from the project: the lock's sources and the bindings the root's `[audit]` table acknowledges.
#[derive(Debug)]
pub struct Launched {
    pub sources: Option<Sources>,
    pub acknowledged: Vec<String>,
}

/// `wzi.lock`'s sources and the root's `[audit]` acknowledgments, each refused unless it names one of the `opaque` bindings the program declares.
pub fn launch_sources(
    request: &CompilerRequest,
    root: &Path,
    opaque: &BTreeSet<String>,
) -> Result<Launched, CompilerError> {
    let project = Project::ambient(root)?;
    let file = read_root(request, &project)?;
    let acknowledged = match &file {
        Some(file) => file
            .audit
            .iter()
            .map(|held| {
                if opaque.contains(&held.name) {
                    Ok(held.name.clone())
                } else {
                    Err(refuse(
                        "unknown-opaque-binding",
                        PACKAGE_FILE,
                        Some(held.pos),
                        format_args!(
                            "no binding `{}` in this program is opaque-native: an acknowledgment for nothing is refused",
                            held.name
                        ),
                    ))
                }
            })
            .collect::<Result<Vec<_>, _>>()?,
        None => Vec::new(),
    };
    let sources = match &file {
        Some(file) => locked_sources(request, &project, file)?,
        None => None,
    };
    Ok(Launched {
        sources,
        acknowledged,
    })
}

/// The libraries and component artifacts `wzi.lock` holds, with the project as the place their paths are read from; `None` when it holds neither.
/// A lock is read only beside the package file that accounts for its rows.
fn locked_sources(
    request: &CompilerRequest,
    project: &Project,
    file: &PackageFile,
) -> Result<Option<Sources>, CompilerError> {
    let Some((lock, _)) = read_lock(request, project)? else {
        return Ok(None);
    };
    build::undeclared_trust(&file.build, &lock)?;
    let libraries: Vec<LockedLibrary> = lock
        .trust
        .iter()
        .flat_map(|row| &row.libraries)
        .map(|held| LockedLibrary {
            library: held.library.clone(),
            triple: held.triple.clone(),
            sha256: digest_bytes(&held.sha256),
            path: held.path.clone().into(),
        })
        .collect();
    let mut components = Vec::new();
    for package in &lock.packages {
        // A path dependency is read where it lies; only a registry package is placed in the cache.
        let directory = match &package.source {
            LockSource::Path(relative) => relative.clone(),
            LockSource::Registry(_) => Project::cache_path(&package.tree),
        };
        for held in &package.components {
            let (artifact, pin) = held
                .split_once(':')
                .expect("the lock reader admits a component only as `artifact:sha256`");
            components.push(LockedComponent {
                package: package.name.clone(),
                major: package.version.major,
                artifact: artifact.to_string(),
                sha256: digest_bytes(pin),
                path: format!("{directory}/src/{artifact}").into(),
            });
        }
    }
    Ok(
        (!libraries.is_empty() || !components.is_empty()).then(|| Sources {
            root: project.root.clone(),
            components,
            libraries,
        }),
    )
}

/// The bytes of a digest the lock reader admitted, which is 64 lowercase hex digits.
fn digest_bytes(hex: &str) -> [u8; 32] {
    assert!(is_digest(hex), "the lock reader admits only a sha256");
    let mut bytes = [0u8; 32];
    for (at, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * at..2 * at + 2], 16).expect("two hex digits");
    }
    bytes
}
