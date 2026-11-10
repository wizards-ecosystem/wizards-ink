use std::path::Path;
use std::sync::Arc;

use crate::compiler_control::{CompilerError, CompilerRequest};

use super::activation::{self, Graph};
use super::digest::{sha256_hex, tree_digest};
use super::graph::{Loaded, Member};
use super::lock::{Lock, LockSource};
use super::registry::{self, Registry};
use super::resolution::{Fetched, Provider, Resolution, resolve};
use super::resolve::Identity;
use super::schema::{
    DEFAULT_REGISTRY, PackageFile, Requirement, Target, Version, parse_package_file,
};
use super::store::{self, Files, Project};
use super::{LOCK_FILE, PACKAGE_FILE, parse_doc, refuse};

const TOOLCHAIN: &str = env!("CARGO_PKG_VERSION");

fn stale(why: std::fmt::Arguments<'_>) -> CompilerError {
    refuse(
        "lockfile-stale",
        LOCK_FILE,
        None,
        format_args!("{why}: run `wzi update` to rewrite it"),
    )
}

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

fn read_member(
    request: &CompilerRequest,
    files: &Files,
    label: &str,
    identity_name: &str,
    version: Option<Version>,
) -> Result<PackageFile, CompilerError> {
    let Some((_, content)) = files.iter().find(|(path, _)| path == PACKAGE_FILE) else {
        return Err(refuse(
            "package-identity-mismatch",
            label,
            None,
            format_args!("the artifact has no `wzi.toml`"),
        ));
    };
    let path = format!("{label}/{PACKAGE_FILE}");
    let text = String::from_utf8_lossy(content);
    let file = parse_package_file(request, &path, &text, false)?;
    if file.name != identity_name || version.is_some_and(|wanted| file.version != wanted) {
        return Err(refuse(
            "package-identity-mismatch",
            &path,
            None,
            format_args!(
                "the file says {} {}, but the dependency asked for {identity_name}{}",
                file.name,
                file.version,
                version.map_or_else(String::new, |version| format!(" {version}"))
            ),
        ));
    }
    Ok(file)
}

fn path_member(
    request: &CompilerRequest,
    project: &Project,
    root: &PackageFile,
    name: &str,
) -> Result<(Fetched, String), CompilerError> {
    let relative = root
        .dependencies
        .iter()
        .find_map(|dependency| match &dependency.requirement {
            Requirement::Path(path) if dependency.key == name => Some(path.clone()),
            _ => None,
        })
        .unwrap_or_default();
    let dir = project
        .open_path(&relative)
        .map_err(|error| store::unreadable(Path::new(&relative), &error))?;
    let files = store::read_tree(request, &dir, &relative, true)?;
    let file = read_member(request, &files, &relative, name, None)?;
    Ok((
        Fetched {
            file,
            tree: store::digest_of(&files),
        },
        relative,
    ))
}

struct Online<'run> {
    project: &'run Project,
    root: &'run PackageFile,
    previous: Option<&'run Lock>,
    registries: Vec<(String, Registry)>,
    paths: Vec<(String, String)>,
}

impl Online<'_> {
    fn registry(&mut self, request: &CompilerRequest, name: &str) -> Result<usize, CompilerError> {
        if let Some(index) = self.registries.iter().position(|(held, _)| held == name) {
            return Ok(index);
        }
        let Some(definition) = self.root.registries.iter().find(|held| held.name == name) else {
            return Err(refuse(
                "unknown-registry",
                PACKAGE_FILE,
                None,
                format_args!("no registry is named `{name}`: add it under `[registries]`"),
            ));
        };
        let opened = Registry::open_named(request, self.project, &definition.path)?;
        self.registries.push((name.to_string(), opened));
        Ok(self.registries.len() - 1)
    }
}

impl Provider for Online<'_> {
    fn fetch(
        &mut self,
        request: &CompilerRequest,
        identity: &Identity,
        version: Version,
    ) -> Result<Fetched, CompilerError> {
        if identity.is_path() {
            let (fetched, relative) =
                path_member(request, self.project, self.root, &identity.name)?;
            if !self.paths.iter().any(|(name, _)| *name == identity.name) {
                self.paths.push((identity.name.clone(), relative));
            }
            return Ok(fetched);
        }
        let index = self.registry(request, &identity.registry)?;
        let registry = &self.registries[index].1;
        let rows = registry.rows(request, &identity.name)?;
        let Some(row) = rows.iter().find(|row| row.version == version) else {
            let available: Vec<String> = rows.iter().map(|row| row.version.to_string()).collect();
            return Err(refuse(
                "unknown-version",
                PACKAGE_FILE,
                None,
                format_args!(
                    "registry `{}` has no {} {version}{}",
                    identity.registry,
                    identity.name,
                    if available.is_empty() {
                        " (it has no versions)".to_string()
                    } else {
                        format!(" (it has {})", available.join(", "))
                    }
                ),
            ));
        };
        let locked = self.previous.is_some_and(|lock| {
            lock.packages.iter().any(|package| {
                package.name == identity.name
                    && package.version == version
                    && package.source == LockSource::Registry(identity.registry.clone())
            })
        });
        if row.yanked && !locked {
            return Err(refuse(
                "yanked-version",
                PACKAGE_FILE,
                None,
                format_args!(
                    "{} {version} was yanked from `{}`: require a later version, or keep the one already locked",
                    identity.name, identity.registry
                ),
            ));
        }
        let files = if store::is_cached(self.project, &row.tree) {
            store::cached(request, self.project, &row.tree)?.1
        } else {
            let files = registry.artifact(request, &row.tree)?;
            let cache = store::cache_dir(self.project)?;
            store::place_tree(request, &cache, &row.tree, ".wzi/cache", &files)?;
            files
        };
        let label = Project::cache_path(&row.tree);
        let file = read_member(request, &files, &label, &identity.name, Some(version))?;
        Ok(Fetched {
            file,
            tree: row.tree.clone(),
        })
    }

    fn path_source(&self, name: &str) -> Option<String> {
        self.paths
            .iter()
            .find(|(held, _)| held == name)
            .map(|(_, path)| path.clone())
    }
}

struct Locked<'run> {
    project: &'run Project,
    root: &'run PackageFile,
    lock: &'run Lock,
    paths: Vec<(String, String)>,
}

impl Provider for Locked<'_> {
    fn fetch(
        &mut self,
        request: &CompilerRequest,
        identity: &Identity,
        version: Version,
    ) -> Result<Fetched, CompilerError> {
        let row = self.lock.packages.iter().find(|package| {
            package.name == identity.name
                && package.version.major == identity.major
                && match &package.source {
                    LockSource::Registry(registry) => *registry == identity.registry,
                    LockSource::Path(_) => identity.is_path(),
                }
        });
        if identity.is_path() {
            let (fetched, relative) =
                path_member(request, self.project, self.root, &identity.name)?;
            let unchanged = row.is_some_and(|row| {
                row.tree == fetched.tree && row.source == LockSource::Path(relative.clone())
            });
            if !unchanged {
                return Err(stale(format_args!(
                    "the path dependency `{}` changed since it was locked",
                    identity.name
                )));
            }
            if !self.paths.iter().any(|(name, _)| *name == identity.name) {
                self.paths.push((identity.name.clone(), relative));
            }
            return Ok(fetched);
        }
        let Some(row) = row else {
            return Err(stale(format_args!(
                "{} {version} is required but not locked",
                identity.name
            )));
        };
        if row.version != version {
            return Err(stale(format_args!(
                "{} {version} is required but {} is locked",
                identity.name, row.version
            )));
        }
        let (_, files) = store::cached(request, self.project, &row.tree)?;
        let label = Project::cache_path(&row.tree);
        let file = read_member(request, &files, &label, &identity.name, Some(version))?;
        Ok(Fetched {
            file,
            tree: row.tree.clone(),
        })
    }

    fn path_source(&self, name: &str) -> Option<String> {
        self.paths
            .iter()
            .find(|(held, _)| held == name)
            .map(|(_, path)| path.clone())
    }
}

fn module_stems(files: &Files, directory: &str) -> Vec<String> {
    files
        .iter()
        .filter_map(|(path, _)| {
            let rest = path.strip_prefix(directory)?.strip_prefix('/')?;
            rest.strip_suffix(".wzi").filter(|stem| !stem.contains('/'))
        })
        .map(str::to_string)
        .collect()
}

fn check_shadows(
    request: &CompilerRequest,
    package: &str,
    file: &PackageFile,
    stems: &[String],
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

fn root_stems(request: &CompilerRequest, project: &Project) -> Result<Vec<String>, CompilerError> {
    let mut stems = Vec::new();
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
                stems.push(stem.to_string());
            }
        }
    }
    Ok(stems)
}

fn check_graph_shadows(
    request: &CompilerRequest,
    project: &Project,
    resolution: &Resolution,
    trees: &[Files],
) -> Result<(), CompilerError> {
    check_shadows(
        request,
        &resolution.root.name,
        &resolution.root,
        &root_stems(request, project)?,
    )?;
    for (member, files) in resolution.members.iter().zip(trees) {
        check_shadows(
            request,
            &member.identity.name,
            &member.file,
            &module_stems(files, "src"),
        )?;
    }
    Ok(())
}

fn member_trees(
    request: &CompilerRequest,
    project: &Project,
    resolution: &Resolution,
) -> Result<Vec<Files>, CompilerError> {
    resolution
        .members
        .iter()
        .map(|member| match &member.path {
            Some(path) => {
                let dir = project
                    .open_path(path)
                    .map_err(|error| store::unreadable(Path::new(path), &error))?;
                store::read_tree(request, &dir, path, true)
            }
            None => store::cached(request, project, &member.tree).map(|(_, files)| files),
        })
        .collect()
}

fn describe_difference(derived: &Lock, held: &Lock) -> String {
    if derived.toolchain != held.toolchain {
        return format!(
            "it was written by toolchain {} and this is {}",
            held.toolchain, derived.toolchain
        );
    }
    if derived.root != held.root {
        return format!(
            "it locks `{}` and the package is `{}`",
            held.root, derived.root
        );
    }
    for package in &held.packages {
        if !derived.packages.contains(package) {
            return format!(
                "it pins {} {} which nothing requires",
                package.name, package.version
            );
        }
    }
    for package in &derived.packages {
        if !held.packages.contains(package) {
            return format!(
                "{} {} is required but not locked",
                package.name, package.version
            );
        }
    }
    "its rows disagree with the requirements".to_string()
}

/// The package project at `project`, re-resolved offline from its lock; `None` when it has no package file.
pub fn load_graph(
    request: &CompilerRequest,
    project: &Project,
) -> Result<Option<Loaded>, CompilerError> {
    let Some(root) = read_root(request, project)? else {
        return Ok(None);
    };
    let held = read_lock(request, project)?;
    let derived_toolchain = TOOLCHAIN;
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
        Some((lock, _)) => {
            let mut provider = Locked {
                project,
                root: &root,
                lock,
                paths: Vec::new(),
            };
            let resolution = resolve(request, &root, &mut provider)?;
            let derived = resolution.lock(derived_toolchain);
            if derived != *lock {
                return Err(stale(format_args!(
                    "{}",
                    describe_difference(&derived, lock)
                )));
            }
            resolution
        }
    };
    let trees = member_trees(request, project, &resolution)?;
    check_graph_shadows(request, project, &resolution, &trees)?;
    let graph = activation::build(&resolution, Target::host());
    Ok(Some(finish(
        project,
        &resolution,
        &graph,
        held.map(|(_, text)| sha256_hex(text.as_bytes())),
    )))
}

fn finish(
    _project: &Project,
    resolution: &Resolution,
    graph: &Graph,
    lock_digest: Option<String>,
) -> Loaded {
    let members = graph
        .active
        .iter()
        .map(|active| {
            let member = &resolution.members[active.member];
            let directory = member
                .path
                .clone()
                .unwrap_or_else(|| Project::cache_path(&member.tree));
            Member {
                name: member.identity.name.clone(),
                version: member.version,
                tree: member.tree.clone(),
                source: member.source().text(),
                scope: Arc::clone(&active.scope),
                directory,
            }
        })
        .collect();
    Loaded {
        root: Arc::clone(&graph.root),
        root_file: resolution.root.clone(),
        members,
        lock_digest,
    }
}

/// `sha256` over the toolchain, the root's tree, the lock, and the active members' trees.
pub fn program_identity(
    request: &CompilerRequest,
    project: &Project,
    loaded: &Loaded,
) -> Result<String, CompilerError> {
    let root = store::read_tree(
        request,
        &project.dir,
        &project.root.display().to_string(),
        true,
    )?;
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
    for package in &lock.packages {
        request.poll()?;
        let LockSource::Registry(name) = &package.source else {
            continue;
        };
        if store::is_cached(project, &package.tree) {
            continue;
        }
        let Some(definition) = root.registries.iter().find(|held| held.name == *name) else {
            return Err(refuse(
                "unknown-registry",
                PACKAGE_FILE,
                None,
                format_args!("no registry is named `{name}`: add it under `[registries]`"),
            ));
        };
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
        let registry = Registry::open_named(request, project, &definition.path).map_err(
            |error| match error {
                CompilerError::Load(load) => not_cached(&load.message),
                other => other,
            },
        )?;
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
}

fn write_atomic(project: &Project, name: &str, text: &str) -> Result<(), CompilerError> {
    let partial = format!("{name}.partial");
    project
        .dir
        .write(&partial, text)
        .and_then(|()| project.dir.rename(&partial, &project.dir, name))
        .map_err(|error| store::cannot_write(name, &error))
}

fn lock_project(
    request: &CompilerRequest,
    project: &Project,
    text: &str,
    root: &PackageFile,
    rewrite: bool,
) -> Result<Locks, CompilerError> {
    let previous = read_lock(request, project)?;
    let mut provider = Online {
        project,
        root,
        previous: previous.as_ref().map(|(lock, _)| lock),
        registries: Vec::new(),
        paths: Vec::new(),
    };
    let resolution = resolve(request, root, &mut provider)?;
    let trees = member_trees(request, project, &resolution)?;
    check_graph_shadows(request, project, &resolution, &trees)?;
    let lock = resolution.lock(TOOLCHAIN);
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
    Ok(Locks {
        members: resolution
            .members
            .iter()
            .map(|member| (member.identity.name.clone(), member.version))
            .collect(),
        changed,
    })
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
pub fn update(request: &CompilerRequest, root: &Path) -> Result<Locks, CompilerError> {
    let project = Project::ambient(root)?;
    let (text, file) = root_text(request, &project)?;
    lock_project(request, &project, &text, &file, false)
}

/// Require `key` at `version` (or the latest the registry has), then lock.
pub fn add(
    request: &CompilerRequest,
    root: &Path,
    key: &str,
    version: Option<Version>,
    registry: Option<&str>,
) -> Result<Locks, CompilerError> {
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
        None => latest(request, &project, &file, &registry_name, key, major)?,
    };
    let edited = with_dependency(request, &text, &file, key, version, Some(&registry_name))?;
    let edited_file = parse_package_file(request, PACKAGE_FILE, &edited, true)?;
    lock_project(request, &project, &edited, &edited_file, true)
}

fn latest(
    request: &CompilerRequest,
    project: &Project,
    file: &PackageFile,
    registry: &str,
    key: &str,
    major: Option<u32>,
) -> Result<Version, CompilerError> {
    let Some(definition) = file.registries.iter().find(|held| held.name == registry) else {
        return Err(refuse(
            "unknown-registry",
            PACKAGE_FILE,
            None,
            format_args!("no registry is named `{registry}`: add it under `[registries]`"),
        ));
    };
    let opened = Registry::open_named(request, project, &definition.path)?;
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
) -> Result<Locks, CompilerError> {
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
    add(request, root, key, version, Some(&registry))
}

#[derive(Debug)]
pub struct Published {
    pub name: String,
    pub version: Version,
    pub tree: String,
    pub already: bool,
}

pub fn publish(
    request: &CompilerRequest,
    package: &Path,
    registry: &Path,
) -> Result<Published, CompilerError> {
    let opened = Registry::open_or_create(request, registry)?;
    let published = registry::publish(request, package, &opened)?;
    Ok(Published {
        name: published.file.name,
        version: published.file.version,
        tree: published.tree,
        already: published.already,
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
