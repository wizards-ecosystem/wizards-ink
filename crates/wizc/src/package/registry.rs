use std::path::Path;

use cap_std::ambient_authority;
use cap_std::fs::Dir;

use crate::compiler_control::{CompilerError, CompilerRequest};

use super::digest::is_digest;
use super::fields::{Fields, REGISTRY_CODES};
use super::file::{Doc, Entry, Pos, Section, Value, emit};
use super::schema::{PackageFile, Version, confusable_key, parse_package_file};
use super::store::{Files, Project, cannot_write, digest_of, place_tree, read_tree, unreadable};
use super::{PACKAGE_FILE, parse_doc, refuse};

const PROTOCOL: &str = "wizzy.registry-v1";
const REGISTRY_FILE: &str = "registry.toml";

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

    pub(super) fn rows(
        &self,
        request: &CompilerRequest,
        package: &str,
    ) -> Result<Vec<Row>, CompilerError> {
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
            if rows.iter().any(|known| known.version == version) {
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

    fn write_rows(&self, package: &str, rows: &[Row]) -> Result<(), CompilerError> {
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
        let partial = format!("{relative}.partial");
        self.dir
            .create_dir_all(format!("index/{package}"))
            .and_then(|()| self.dir.write(&partial, emit(&doc)))
            .and_then(|()| self.dir.rename(&partial, &self.dir, &relative))
            .map_err(|error| cannot_write(&self.label, &error))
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
        let files = read_tree(request, &dir, &path, false)?;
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

/// Artifacts first, index last: a publish that stops before the index leaves nothing a resolver reads.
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
    let files = read_tree(
        request,
        &project.dir,
        &package_dir.display().to_string(),
        true,
    )?;
    let tree = digest_of(&files);
    let name = &file.name;
    for other in registry.names(request)? {
        if other != *name && confusable_key(&other) == confusable_key(name) {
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
    registry.write_rows(name, &rows)?;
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
        registry.write_rows(name, &rows)?;
    }
    Ok(changed)
}
