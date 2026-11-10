use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::Path;
use std::time::Duration;

use cap_std::ambient_authority;
use cap_std::fs::{Dir, OpenOptions};

use crate::compiler_control::{CompilerError, CompilerRequest};

use super::digest::is_digest;
use super::fields::{Fields, REGISTRY_CODES};
use super::file::{Doc, Entry, Pos, Section, Value, emit};
use super::schema::{PackageFile, Version, confusable_key, parse_package_file, valid_name};
use super::store::{
    Files, Project, cannot_write, digest_of, place_tree, read_manifest, read_tree, unique,
    unreadable,
};
use super::{PACKAGE_FILE, parse_doc, refuse};

const PROTOCOL: &str = "wizzy.registry-v1";
const REGISTRY_FILE: &str = "registry.toml";
const LOCK_ATTEMPTS: u32 = 100;
const LOCK_WAIT: Duration = Duration::from_millis(10);
const LOCK_NAME: &str = "registry.lock";
const DENIED_AS_PENDING: u32 = 10;

struct RegistryLock {
    dir: Dir,
    held: bool,
}

impl RegistryLock {
    fn release(&mut self) -> std::io::Result<()> {
        if !self.held {
            return Ok(());
        }
        let mut last = Ok(());
        for _ in 0..10 {
            match self.dir.remove_file(LOCK_NAME) {
                Ok(()) => last = Ok(()),
                Err(error) if error.kind() == ErrorKind::NotFound => last = Ok(()),
                Err(error) => {
                    last = Err(error);
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
            }
            break;
        }
        self.held = last.is_err();
        last
    }
}

impl Drop for RegistryLock {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

pub(super) struct Registry {
    pub(super) dir: Dir,
    pub(super) label: String,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct Row {
    pub(super) version: Version,
    pub(super) tree: String,
    pub(super) yanked: bool,
}

impl Registry {
    pub(super) fn open_ambient(
        request: &CompilerRequest,
        path: &Path,
    ) -> Result<Self, CompilerError> {
        let dir = Dir::open_ambient_dir(path, ambient_authority())
            .map_err(|error| unreadable(path, &error))?;
        Self::check(request, dir, path.display().to_string())
    }

    pub(super) fn open_named(
        request: &CompilerRequest,
        project: &Project,
        location: &str,
    ) -> Result<Self, CompilerError> {
        let dir = project
            .open_path(location)
            .map_err(|error| unreadable(Path::new(location), &error))?;
        Self::check(request, dir, location.to_string())
    }

    fn check(request: &CompilerRequest, dir: Dir, label: String) -> Result<Self, CompilerError> {
        let text = dir
            .read_to_string(REGISTRY_FILE)
            .map_err(|error| unreadable(&Path::new(&label).join(REGISTRY_FILE), &error))?;
        let path = format!("{label}/{REGISTRY_FILE}");
        let doc = parse_doc(request, &path, &text)?;
        let fields = Fields::new(
            request,
            &path,
            REGISTRY_CODES,
            "the top level",
            Pos { line: 1, col: 1 },
            &doc.root,
            &["protocol"],
        )?;
        let (protocol, at) = fields.require_string("protocol")?;
        if protocol != PROTOCOL || !doc.sections.is_empty() {
            return Err(fields.invalid(
                at,
                format_args!(
                    "`{protocol}` is not a protocol this toolchain reads: it reads `{PROTOCOL}`"
                ),
            ));
        }
        Ok(Self { dir, label })
    }

    /// The registry at `path`; a directory that is absent or empty becomes an empty registry first.
    pub(super) fn open_or_create(
        request: &CompilerRequest,
        path: &Path,
    ) -> Result<Self, CompilerError> {
        let empty = match std::fs::read_dir(path) {
            Ok(mut entries) => entries.next().is_none(),
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        };
        if empty {
            Self::create(path)?;
        }
        Self::open_ambient(request, path)
    }

    pub(super) fn has_artifact(&self, tree: &str) -> bool {
        self.dir.is_dir(format!("artifacts/{tree}"))
    }

    fn create(path: &Path) -> Result<(), CompilerError> {
        let label = path.display().to_string();
        Dir::create_ambient_dir_all(path, ambient_authority())
            .map_err(|error| cannot_write(&label, &error))?;
        let dir = Dir::open_ambient_dir(path, ambient_authority())
            .map_err(|error| unreadable(path, &error))?;
        let doc = Doc {
            root: vec![Entry::new("protocol", Value::Str(PROTOCOL.to_string()))],
            sections: Vec::new(),
        };
        dir.write(REGISTRY_FILE, emit(&doc))
            .map_err(|error| cannot_write(&label, &error))
    }

    fn index_path(package: &str) -> String {
        format!("index/{package}/versions.toml")
    }

    fn check_name(package: &str) -> Result<(), CompilerError> {
        valid_name(package).map_err(|reason| {
            refuse(
                "invalid-package-field",
                REGISTRY_FILE,
                None,
                format_args!("`{package}` is not a package name: {reason}"),
            )
        })
    }

    /// Exclusive right to change the registry until the guard is released or dropped.
    fn lock(&self, request: &CompilerRequest) -> Result<RegistryLock, CompilerError> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        let mut denied = 0;
        for _ in 0..LOCK_ATTEMPTS {
            request.poll()?;
            match self.dir.open_with(LOCK_NAME, &options) {
                Ok(mut file) => {
                    let started = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |elapsed| elapsed.as_secs());
                    let dir = self
                        .dir
                        .try_clone()
                        .map_err(|error| cannot_write(&self.label, &error))?;
                    let mut held = RegistryLock { dir, held: true };
                    let written = std::io::Write::write_all(
                        &mut file,
                        format!(
                            "pid {} started {started}
",
                            std::process::id()
                        )
                        .as_bytes(),
                    );
                    drop(file);
                    written.map_err(|error| cannot_write(&self.label, &error))?;
                    held.held = true;
                    return Ok(held);
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                    denied = 0;
                    std::thread::sleep(LOCK_WAIT);
                }
                // Windows reports a lock being removed as access denied; a denial that outlasts the
                // removal while no lock is listed is the directory's own.
                Err(error) if cfg!(windows) && error.kind() == ErrorKind::PermissionDenied => {
                    denied += 1;
                    if denied >= DENIED_AS_PENDING && !self.dir.exists(LOCK_NAME) {
                        return Err(cannot_write(&self.label, &error));
                    }
                    std::thread::sleep(LOCK_WAIT);
                }
                Err(error) => return Err(cannot_write(&self.label, &error)),
            }
        }
        let holder = self.dir.read_to_string(LOCK_NAME).map_or_else(
            |_| "an unknown writer".to_string(),
            |text| text.trim().to_string(),
        );
        Err(refuse(
            "registry-busy",
            &self.label,
            None,
            format_args!(
                "`{LOCK_NAME}` is held by another publish or yank ({holder}): remove it if none is running"
            ),
        ))
    }

    pub(super) fn rows(
        &self,
        request: &CompilerRequest,
        package: &str,
    ) -> Result<Vec<Row>, CompilerError> {
        Self::check_name(package)?;
        let relative = Self::index_path(package);
        let path = format!("{}/{relative}", self.label);
        let text = match self.dir.read_to_string(&relative) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(unreadable(Path::new(&path), &error)),
        };
        let doc = parse_doc(request, &path, &text)?;
        Fields::new(
            request,
            &path,
            REGISTRY_CODES,
            "the top level",
            Pos { line: 1, col: 1 },
            &doc.root,
            &[],
        )?;
        let mut rows: Vec<Row> = Vec::with_capacity(doc.sections.len());
        let mut listed = HashSet::new();
        for section in &doc.sections {
            request.work(1)?;
            request.nodes(1)?;
            if section.name != "version" || !section.array {
                return Err(refuse(
                    REGISTRY_CODES.unknown,
                    &path,
                    Some(section.pos),
                    format_args!(
                        "unknown table `{}`: an index holds `[[version]]` rows",
                        section.name
                    ),
                ));
            }
            let row = Fields::new(
                request,
                &path,
                REGISTRY_CODES,
                "[[version]]",
                section.pos,
                &section.entries,
                &["version", "tree", "yanked"],
            )?;
            let (version, at) = row.require_string("version")?;
            let version = Version::parse(version)
                .ok_or_else(|| row.invalid(at, format_args!("`{version}` is not a version")))?;
            let (tree, at) = row.require_string("tree")?;
            if !is_digest(tree) {
                return Err(row.invalid(at, format_args!("`{tree}` is not a tree digest")));
            }
            let yanked = row.bool("yanked")?.unwrap_or(false);
            if !listed.insert(version) {
                return Err(row.invalid(
                    section.pos,
                    format_args!("version {version} is listed twice"),
                ));
            }
            rows.push(Row {
                version,
                tree: tree.to_string(),
                yanked,
            });
        }
        rows.sort_by_key(|row| row.version);
        Ok(rows)
    }

    fn write_rows(
        &self,
        _held: &RegistryLock,
        package: &str,
        rows: &[Row],
    ) -> Result<(), CompilerError> {
        let doc = Doc {
            root: Vec::new(),
            sections: rows
                .iter()
                .map(|row| Section {
                    name: "version".to_string(),
                    array: true,
                    pos: Pos::default(),
                    entries: vec![
                        Entry::new("version", Value::Str(row.version.to_string())),
                        Entry::new("tree", Value::Str(row.tree.clone())),
                        Entry::new("yanked", Value::Bool(row.yanked)),
                    ],
                })
                .collect(),
        };
        let relative = Self::index_path(package);
        let directory = format!("index/{package}");
        let created = !self.dir.is_dir(&directory);
        let partial = unique(&format!("{relative}.partial"));
        let written = self
            .dir
            .create_dir_all(&directory)
            .and_then(|()| self.dir.write(&partial, emit(&doc)))
            .and_then(|()| self.dir.rename(&partial, &self.dir, &relative));
        if written.is_err() {
            let _ = self.dir.remove_file(&partial);
            if created {
                let _ = self.dir.remove_dir(&directory);
            }
        }
        written.map_err(|error| cannot_write(&self.label, &error))
    }

    /// Only the package file of artifact `tree`, unverified: enough to read the requirements of a version the build will not hold.
    pub(super) fn manifest(&self, tree: &str) -> Result<Files, CompilerError> {
        let path = format!("{}/artifacts/{tree}", self.label);
        let dir = self
            .dir
            .open_dir(format!("artifacts/{tree}"))
            .map_err(|error| unreadable(Path::new(&path), &error))?;
        read_manifest(&dir, &path)
    }

    /// The files of artifact `tree`, re-hashed: a registry that serves other bytes is `artifact-mismatch`.
    pub(super) fn artifact(
        &self,
        request: &CompilerRequest,
        tree: &str,
    ) -> Result<Files, CompilerError> {
        let relative = format!("artifacts/{tree}");
        let path = format!("{}/{relative}", self.label);
        let dir = self
            .dir
            .open_dir(&relative)
            .map_err(|error| unreadable(Path::new(&path), &error))?;
        let files = read_tree(request, &dir, &path)?;
        if digest_of(&files) != tree {
            return Err(refuse(
                "artifact-mismatch",
                &path,
                None,
                format_args!("the artifact does not hash to {tree}"),
            ));
        }
        Ok(files)
    }

    fn names(&self, request: &CompilerRequest) -> Result<Vec<String>, CompilerError> {
        let Ok(entries) = self.dir.read_dir("index") else {
            return Ok(Vec::new());
        };
        let mut names = Vec::new();
        for entry in entries {
            request.work(1)?;
            let entry = entry.map_err(|error| unreadable(Path::new(&self.label), &error))?;
            if let Ok(name) = entry.file_name().into_string() {
                names.push(name);
            }
        }
        Ok(names)
    }
}

pub(super) struct Published {
    pub(super) file: PackageFile,
    pub(super) tree: String,
    pub(super) already: bool,
}

/// Every refusal comes before the first write; the artifact is placed before the index names it.
pub(super) fn publish(
    request: &CompilerRequest,
    package_dir: &Path,
    registry: &Registry,
) -> Result<Published, CompilerError> {
    let project = Project::ambient(package_dir)?;
    let label = package_dir.join(PACKAGE_FILE).display().to_string();
    let text = project
        .dir
        .read_to_string(PACKAGE_FILE)
        .map_err(|error| unreadable(Path::new(&label), &error))?;
    let file = parse_package_file(request, &label, &text, false)?;
    let files = read_tree(request, &project.dir, &package_dir.display().to_string())?;
    let tree = digest_of(&files);
    let name = &file.name;
    let key = confusable_key(name);
    let mut held = registry.lock(request)?;
    for other in registry.names(request)? {
        if other != *name && confusable_key(&other) == key {
            return Err(refuse(
                "confusable-name",
                &label,
                None,
                format_args!("`{name}` reads like `{other}`, which this registry already holds"),
            ));
        }
    }
    let mut rows = registry.rows(request, name)?;
    if let Some(row) = rows.iter().find(|row| row.version == file.version) {
        if row.tree == tree {
            return Ok(Published {
                file,
                tree,
                already: true,
            });
        }
        return Err(refuse(
            "version-exists",
            &label,
            None,
            format_args!(
                "{name} {} is already published with other contents: raise the version",
                file.version
            ),
        ));
    }
    registry
        .dir
        .create_dir_all("artifacts")
        .map_err(|error| cannot_write(&registry.label, &error))?;
    let artifacts = registry
        .dir
        .open_dir("artifacts")
        .map_err(|error| cannot_write(&registry.label, &error))?;
    place_tree(request, &artifacts, &tree, &registry.label, &files)?;
    request.poll()?;
    rows.push(Row {
        version: file.version,
        tree: tree.clone(),
        yanked: false,
    });
    rows.sort_by_key(|row| row.version);
    registry.write_rows(&held, name, &rows)?;
    held.release()
        .map_err(|error| cannot_write(&registry.label, &error))?;
    Ok(Published {
        file,
        tree,
        already: false,
    })
}

pub(super) fn yank(
    request: &CompilerRequest,
    registry: &Registry,
    name: &str,
    version: Version,
    yanked: bool,
) -> Result<bool, CompilerError> {
    Registry::check_name(name)?;
    let mut held = registry.lock(request)?;
    let mut rows = registry.rows(request, name)?;
    let Some(row) = rows.iter_mut().find(|row| row.version == version) else {
        return Err(refuse(
            "unknown-version",
            &registry.label,
            None,
            format_args!("the registry has no {name} {version}"),
        ));
    };
    let changed = row.yanked != yanked;
    row.yanked = yanked;
    if changed {
        registry.write_rows(&held, name, &rows)?;
    }
    held.release()
        .map_err(|error| cannot_write(&registry.label, &error))?;
    Ok(changed)
}
