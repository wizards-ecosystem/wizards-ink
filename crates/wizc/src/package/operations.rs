use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::foreign::component::{LockedLibrary, Sources};

use super::activation::{self, Graph, Reach};
use super::assess::assess;
use super::build::{self, Trusted, check_plugins};
use super::diff::{Report, fact_digest, package_diff, standing};
use super::digest::{is_digest, tree_digest};
use super::graph::{Loaded, Member};
use super::lock::{Acknowledgment, Lock, LockSource};
use super::policy::Fact;
use super::registry::{self, Keys, Registry};
use super::resolution::{Online, Resolution, enforce_evidence, from_lock, resolve, stale};
use super::schema::{
    DEFAULT_REGISTRY, PackageFile, Requirement, Target, Version, parse_package_file,
};
use super::store::{self, Files, Project};
use super::{LOCK_FILE, PACKAGE_FILE, parse_doc, refuse};
use crate::sha256::sha256_hex;

pub(super) const TOOLCHAIN: &str = env!("CARGO_PKG_VERSION");

fn read_text(project: &Project, name: &str) -> Result<Option<String>, CompilerError> {
    match project.dir.read_to_string(name) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(store::unreadable(&project.root.join(name), &error)),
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
        let mut sources = Vec::new();
        for (name, content) in source_files(&member.files) {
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
        members.push(Member {
            name: member.identity.name.clone(),
            version: member.version,
            tree: member.tree.clone(),
            source: member.source().text(),
            scope: Arc::clone(&active.scope),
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
    pub source: String,
    pub tree: String,
}

/// The program identity and the packages it holds, as `wzi capabilities --json` reports them.
#[derive(Debug, serde::Serialize)]
pub struct Description {
    pub identity: String,
    pub toolchain: &'static str,
    pub root: String,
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
        packages: loaded
            .members
            .iter()
            .map(|member| DescribedPackage {
                name: member.name.clone(),
                version: member.version.to_string(),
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
    let mut opened: Vec<(String, Option<Registry>)> = Vec::new();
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
        if !opened.iter().any(|(held, _)| held == name) {
            let registry = match Registry::open_named(request, project, definition) {
                Ok(registry) => Some(registry),
                Err(CompilerError::Load(load)) if load.code == "cannot-read" => None,
                Err(error) => return Err(error),
            };
            opened.push((name.clone(), registry));
        }
        if let Some((_, Some(registry))) = opened.iter().find(|(held, _)| held == name)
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
        let registry =
            Registry::open_named(request, project, definition).map_err(|error| match error {
                CompilerError::Load(load) => not_cached(&load.message),
                other => other,
            })?;
        if !registry.has_artifact(&package.tree) {
            return Err(not_cached("the registry does not hold it"));
        }
        let files = registry.artifact(request, &package.tree)?;
        let cache = store::cache_dir(project)?;
        store::place_tree(request, &cache, &package.tree, ".wzi/cache", &files)?;
    }
    Ok(())
}

fn requirement_text(requirement: &Requirement, version: Version) -> String {
    let mut parts = vec![format!("version = \"{version}\"")];
    if let Requirement::Registry {
        registry, targets, ..
    } = requirement
    {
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
    }
    format!("{{ {} }}", parts.join(", "))
}

/// `text` with `[dependencies]` naming `key` at `version`, every other line as it was.
fn with_dependency(
    request: &CompilerRequest,
    text: &str,
    file: &PackageFile,
    key: &str,
    version: Version,
    registry: Option<&str>,
) -> Result<String, CompilerError> {
    let doc = parse_doc(request, PACKAGE_FILE, text)?;
    let existing = file
        .dependencies
        .iter()
        .find(|dependency| dependency.key == key);
    let requirement = match existing.map(|dependency| &dependency.requirement) {
        Some(Requirement::Registry {
            registry: held,
            targets,
            ..
        }) => Requirement::Registry {
            version,
            registry: registry.unwrap_or(held).to_string(),
            targets: targets.clone(),
        },
        _ => Requirement::Registry {
            version,
            registry: registry.unwrap_or(DEFAULT_REGISTRY).to_string(),
            targets: Vec::new(),
        },
    };
    let line = format!("{key} = {}", requirement_text(&requirement, version));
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

fn write_atomic(project: &Project, name: &str, text: &str) -> Result<(), CompilerError> {
    let partial = store::unique(&format!("{name}.partial"));
    let written = project
        .dir
        .write(&partial, text)
        .and_then(|()| project.dir.rename(&partial, &project.dir, name));
    if written.is_err() {
        let _ = project.dir.remove_file(&partial);
    }
    written.map_err(|error| store::cannot_write(name, &error))
}

fn lock_project(
    request: &CompilerRequest,
    project: &Project,
    text: &str,
    root: &PackageFile,
    rewrite: bool,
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
        lock.trust = previous
            .trust
            .iter()
            .filter(|row| root.build.iter().any(|step| step.name == row.step))
            .cloned()
            .collect();
    }
    enforce_evidence(root.policy, &lock)?;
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
    let mut changed = rewrite;
    if rewrite {
        write_atomic(project, PACKAGE_FILE, text)?;
    }
    let emitted = lock.emit();
    if previous.as_ref().map(|(_, held)| held.as_str()) != Some(emitted.as_str()) {
        write_atomic(project, LOCK_FILE, &emitted)?;
        changed = true;
    }
    Ok(Outcome::Locked(Locks {
        members: resolution
            .members
            .iter()
            .map(|member| (member.identity.name.clone(), member.version))
            .collect(),
        changed,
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
    let (text, file) = root_text(request, &project)?;
    lock_project(
        request,
        &project,
        &text,
        &file,
        false,
        offline,
        acknowledged,
    )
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
    let project = Project::ambient(root)?;
    let (text, file) = root_text(request, &project)?;
    if let Err(reason) = super::schema::valid_name(key) {
        return Err(refuse(
            "invalid-package-field",
            PACKAGE_FILE,
            None,
            format_args!("`{key}` is not a package name: {reason}"),
        ));
    }
    let existing = file
        .dependencies
        .iter()
        .find(|dependency| dependency.key == key);
    if let Some(dependency) = existing
        && let Requirement::Path(path) = &dependency.requirement
    {
        return Err(refuse(
            "dependency-form-conflict",
            PACKAGE_FILE,
            Some(dependency.pos),
            format_args!(
                "`{key}` is already a path dependency (`{{ path = \"{path}\" }}`): adding it as a registry dependency (`{{ version = ... }}`) would replace it, so remove the path form first"
            ),
        ));
    }
    let registry_name = registry
        .map(str::to_string)
        .or_else(
            || match existing.map(|dependency| &dependency.requirement) {
                Some(Requirement::Registry { registry, .. }) => Some(registry.clone()),
                _ => None,
            },
        )
        .unwrap_or_else(|| DEFAULT_REGISTRY.to_string());
    let major = match existing.map(|dependency| &dependency.requirement) {
        Some(Requirement::Registry { version, .. }) => Some(version.major),
        _ => None,
    };
    let version = match version {
        Some(version) => version,
        None => latest(
            request,
            &project,
            &file,
            &registry_name,
            key,
            major,
            offline,
        )?,
    };
    let edited = with_dependency(request, &text, &file, key, version, Some(&registry_name))?;
    let edited_file = parse_package_file(request, PACKAGE_FILE, &edited, true)?;
    let warnings = if existing.is_none() && !offline {
        near_names(request, &project, &file, &registry_name, key)?
    } else {
        Vec::new()
    };
    let outcome = lock_project(
        request,
        &project,
        &edited,
        &edited_file,
        true,
        offline,
        acknowledged,
    )?;
    Ok(match outcome {
        Outcome::Locked(locks) => Outcome::Locked(Locks { warnings, ..locks }),
        denied @ Outcome::Denied(_) => denied,
    })
}

fn near_names(
    request: &CompilerRequest,
    project: &Project,
    file: &PackageFile,
    registry: &str,
    key: &str,
) -> Result<Vec<String>, CompilerError> {
    let Some(definition) = file.registries.iter().find(|held| held.name == registry) else {
        return Ok(Vec::new());
    };
    let opened = Registry::open_named(request, project, definition)?;
    Ok(opened
        .near(request, key)?
        .into_iter()
        .map(|other| format!("`{key}` reads like or is one edit from `{other}`, which registry `{registry}` also holds"))
        .collect())
}

fn latest(
    request: &CompilerRequest,
    project: &Project,
    file: &PackageFile,
    registry: &str,
    key: &str,
    major: Option<u32>,
    offline: bool,
) -> Result<Version, CompilerError> {
    let Some(definition) = file.registries.iter().find(|held| held.name == registry) else {
        return Err(refuse(
            "unknown-registry",
            PACKAGE_FILE,
            None,
            format_args!("no registry is named `{registry}`: add it under `[registries]`"),
        ));
    };
    if offline {
        return Err(refuse(
            "not-cached",
            PACKAGE_FILE,
            None,
            format_args!("registry `{registry}` is not read under `--offline`"),
        ));
    }
    let opened = Registry::open_named(request, project, definition)?;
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

/// Raise the root's minimum for `key` to `version`, or to the latest the registry has, then lock.
pub fn raise(
    request: &CompilerRequest,
    root: &Path,
    key: &str,
    version: Option<Version>,
    offline: bool,
    acknowledged: &[Acknowledgment],
) -> Result<Outcome, CompilerError> {
    let project = Project::ambient(root)?;
    let (_, file) = root_text(request, &project)?;
    let Some(dependency) = file
        .dependencies
        .iter()
        .find(|dependency| dependency.key == key)
    else {
        return Err(refuse(
            "unknown-dependency",
            PACKAGE_FILE,
            None,
            format_args!("`{key}` is not in `[dependencies]`: `wzi add {key}` requires it"),
        ));
    };
    let Requirement::Registry { registry, .. } = &dependency.requirement else {
        return Err(refuse(
            "unknown-dependency",
            PACKAGE_FILE,
            Some(dependency.pos),
            format_args!("`{key}` is a path dependency: it has no version to raise"),
        ));
    };
    let registry = registry.clone();
    add(
        request,
        root,
        key,
        version,
        Some(&registry),
        offline,
        acknowledged,
    )
}

#[derive(Debug)]
pub struct Published {
    pub name: String,
    pub version: Version,
    pub tree: String,
    pub already: bool,
    pub publisher: Option<String>,
}

pub fn publish(
    request: &CompilerRequest,
    package: &Path,
    registry: &Path,
) -> Result<Published, CompilerError> {
    publish_with(request, package, registry, None)
}

pub fn publish_signed(
    request: &CompilerRequest,
    package: &Path,
    registry: &Path,
    keys: &Keys<'_>,
) -> Result<Published, CompilerError> {
    publish_with(request, package, registry, Some(keys))
}

fn publish_with(
    request: &CompilerRequest,
    package: &Path,
    registry: &Path,
    keys: Option<&Keys<'_>>,
) -> Result<Published, CompilerError> {
    let opened = Registry::open_or_create(request, registry)?;
    let published = registry::publish(request, package, &opened, keys)?;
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
    let facts = assess(request, &project, &resolution)?;
    for (member, found) in resolution.members.iter().zip(&facts) {
        let row = lock
            .packages
            .iter()
            .find(|row| row.name == member.identity.name && row.version == member.version);
        let agrees = row.is_some_and(|row| {
            row.declared == found.declared
                && row.inferred == found.inferred
                && row.native == found.native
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
    let trust = lock.trust.clone();
    let mut updated = Lock::new(&lock.toolchain, &lock.root, lock.packages, acknowledgments);
    updated.trust = trust;
    let emitted = updated.emit();
    if held.as_ref().map(|(_, text)| text.as_str()) == Some(emitted.as_str()) {
        return Ok(false);
    }
    request.poll()?;
    write_atomic(&project, LOCK_FILE, &emitted)?;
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
    let steps = build::trust(request, &project, &resolution)?;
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
            place_output(&project, path, content)?;
        }
    }
    let emitted = updated.emit();
    if held.as_ref().map(|(_, text)| text.as_str()) != Some(emitted.as_str()) {
        write_atomic(&project, LOCK_FILE, &emitted)?;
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

/// The libraries and component artifacts `wzi.lock` holds, with the project as the place their paths are read from; `None` when it holds neither.
pub fn launch_sources(
    request: &CompilerRequest,
    root: &Path,
) -> Result<Option<Sources>, CompilerError> {
    let project = Project::ambient(root)?;
    let Some((lock, _)) = read_lock(request, &project)? else {
        return Ok(None);
    };
    let libraries: Vec<LockedLibrary> = lock
        .trust
        .iter()
        .flat_map(|row| &row.libraries)
        .filter_map(|held| {
            Some(LockedLibrary {
                library: held.library.clone(),
                triple: held.triple.clone(),
                sha256: digest_bytes(&held.sha256)?,
                path: held.path.clone().into(),
            })
        })
        .collect();
    let mut digests = BTreeMap::new();
    let mut locations = BTreeMap::new();
    for package in &lock.packages {
        for held in &package.components {
            let Some((artifact, pin)) = held.split_once(':') else {
                continue;
            };
            let Some(digest) = digest_bytes(pin) else {
                continue;
            };
            digests.insert(artifact.to_string(), digest);
            locations.insert(
                artifact.to_string(),
                format!("{}/src/{artifact}", Project::cache_path(&package.tree)),
            );
        }
    }
    Ok(
        (!libraries.is_empty() || !digests.is_empty()).then(|| Sources {
            root: project.root.clone(),
            digests,
            locations,
            libraries,
        }),
    )
}

fn digest_bytes(hex: &str) -> Option<[u8; 32]> {
    let mut bytes = [0u8; 32];
    for (at, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(hex.get(2 * at..2 * at + 2)?, 16).ok()?;
    }
    Some(bytes)
}

fn place_output(project: &Project, path: &str, content: &[u8]) -> Result<(), CompilerError> {
    if let Some((parent, _)) = path.rsplit_once('/') {
        project
            .dir
            .create_dir_all(parent)
            .map_err(|error| store::cannot_write(path, &error))?;
    }
    let partial = store::unique(&format!("{path}.partial"));
    let written = project
        .dir
        .write(&partial, content)
        .and_then(|()| project.dir.rename(&partial, &project.dir, path));
    if written.is_err() {
        let _ = project.dir.remove_file(&partial);
    }
    written.map_err(|error| store::cannot_write(path, &error))
}
