use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::Path;

use cap_std::ambient_authority;
use cap_std::fs::Dir;

use crate::compiler_control::{CompilerError, CompilerRequest};

use super::fields::{Fields, REGISTRY_CODES};
use super::file::{Doc, Section, emit};
use super::lock::Provenance;
use super::schema::{
    PackageFile, Registry as Definition, Version, near_name, parse_package_file, valid_name,
};
use super::sign::{self, Owner, Signer};
use super::store::{Project, manifest_digest, meter, read_manifest, read_record, read_tree};
use super::{parse_doc, refuse};
use wizexec::package::{PACKAGE_FILE, is_digest, tree_digest};
use wizhost::registry::{OWNERS_FILE, REGISTRY_FILE, RegistryLock, VERSIONS_FILE, create_if_empty};
use wizhost::trees::{Files, unreadable};
use wizir::toml::{Entry, Pos, Value};

const PROTOCOL: &str = "wizzy.registry-v1";

pub(super) struct Registry {
    pub(super) dir: Dir,
    pub(super) label: String,
    /// The key the consumer pins: with it every release must carry a signature that verifies.
    key: Option<String>,
}

/// A publisher key and its signature of one release.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct Signed {
    publisher: String,
    signature: String,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct Row {
    pub(super) version: Version,
    pub(super) tree: String,
    /// The SHA-256 of the release's `wzi.toml`, which a read of that file alone is checked against.
    manifest: Option<String>,
    pub(super) yanked: bool,
    signed: Option<Signed>,
}

impl Row {
    /// A package file read without its tree must hash to the digest the index lists for it.
    pub(super) fn check_manifest(&self, files: &Files, label: &str) -> Result<(), CompilerError> {
        match &self.manifest {
            Some(expected) if *expected != manifest_digest(files) => Err(refuse(
                "manifest-mismatch",
                label,
                None,
                format_args!(
                    "the `wzi.toml` of {} does not hash to {expected}",
                    self.version
                ),
            )),
            _ => Ok(()),
        }
    }
}

struct OwnerRow {
    publisher: String,
    since: Version,
}

struct Owners {
    rows: Vec<OwnerRow>,
    signature: String,
}

impl Owners {
    fn message(&self, package: &str) -> Vec<u8> {
        let since: Vec<String> = self.rows.iter().map(|row| row.since.to_string()).collect();
        let rows: Vec<Owner<'_>> = self
            .rows
            .iter()
            .zip(&since)
            .map(|(row, since)| Owner {
                publisher: &row.publisher,
                since,
            })
            .collect();
        sign::owners_message(package, &rows)
    }

    /// The publisher answerable for `version`: the latest owner row that begins at or before it.
    fn owner_of(&self, version: Version) -> Option<&str> {
        self.rows
            .iter()
            .rfind(|row| row.since <= version)
            .map(|row| row.publisher.as_str())
    }
}

impl Registry {
    pub(super) fn open_ambient(
        request: &CompilerRequest,
        path: &Path,
    ) -> Result<Self, CompilerError> {
        let dir = Dir::open_ambient_dir(path, ambient_authority())
            .map_err(|error| unreadable(path, &error))?;
        Self::check(request, dir, path.display().to_string(), None)
    }

    pub(super) fn open_named(
        request: &CompilerRequest,
        project: &Project,
        definition: &Definition,
    ) -> Result<Self, CompilerError> {
        let location = &definition.path;
        let dir = project
            .open_path(location)
            .map_err(|error| unreadable(Path::new(location), &error))?;
        Self::check(request, dir, location.clone(), definition.key.clone())
    }

    fn check(
        request: &CompilerRequest,
        dir: Dir,
        label: String,
        key: Option<String>,
    ) -> Result<Self, CompilerError> {
        let text = read_record(&dir, REGISTRY_FILE)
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
        Ok(Self { dir, label, key })
    }

    /// The registry at `path`; a directory that is absent or empty becomes an empty registry first.
    pub(super) fn open_or_create(
        request: &CompilerRequest,
        path: &Path,
    ) -> Result<Self, CompilerError> {
        let doc = Doc {
            root: vec![Entry::new("protocol", Value::Str(PROTOCOL.to_string()))],
            sections: Vec::new(),
        };
        create_if_empty(path, emit(&doc).as_bytes())?;
        Self::open_ambient(request, path)
    }

    pub(super) fn has_artifact(&self, tree: &str) -> bool {
        self.dir.is_dir(format!("artifacts/{tree}"))
    }

    fn index_path(package: &str) -> String {
        format!("index/{package}/{VERSIONS_FILE}")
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

    fn lock(&self, request: &CompilerRequest) -> Result<RegistryLock<'_>, CompilerError> {
        RegistryLock::take(&meter(request), &self.dir, &self.label)
    }

    pub(super) fn rows(
        &self,
        request: &CompilerRequest,
        package: &str,
    ) -> Result<Vec<Row>, CompilerError> {
        Self::check_name(package)?;
        let relative = Self::index_path(package);
        let path = format!("{}/{relative}", self.label);
        let text = match read_record(&self.dir, &relative) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(unreadable(Path::new(&path), &error).into()),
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
        if doc.sections.is_empty() {
            return Err(refuse(
                REGISTRY_CODES.invalid,
                &path,
                None,
                format_args!("the index is damaged: it lists no `[[version]]`"),
            ));
        }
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
                &[
                    "version",
                    "tree",
                    "manifest",
                    "yanked",
                    "publisher",
                    "signature",
                ],
            )?;
            let row = read_row(&row, section.pos)?;
            if !listed.insert(row.version) {
                return Err(refuse(
                    REGISTRY_CODES.invalid,
                    &path,
                    Some(section.pos),
                    format_args!("version {} is listed twice", row.version),
                ));
            }
            rows.push(row);
        }
        rows.sort_by_key(|row| row.version);
        if let Some(key) = &self.key {
            self.verify(request, package, key, &rows)?;
        }
        Ok(rows)
    }

    /// The keys `row` was verified under, when the consumer pins a registry key; `rows` has refused any row that does not verify.
    pub(super) fn provenance(&self, row: &Row) -> Option<Provenance> {
        let (registry, signed) = self.key.as_ref().zip(row.signed.as_ref())?;
        Some(Provenance {
            registry: registry.clone(),
            publisher: signed.publisher.clone(),
            signature: signed.signature.clone(),
        })
    }

    fn verify(
        &self,
        request: &CompilerRequest,
        package: &str,
        key: &str,
        rows: &[Row],
    ) -> Result<(), CompilerError> {
        let path = format!("{}/index/{package}", self.label);
        let Some(owners) = self.owners(request, package)? else {
            return Err(refuse(
                "owners-missing",
                &path,
                None,
                format_args!(
                    "the registry pins a key and `{package}` has no signed `{OWNERS_FILE}`"
                ),
            ));
        };
        if !sign::verify(key, &owners.message(package), &owners.signature) {
            return Err(refuse(
                "owners-signature-invalid",
                &path,
                None,
                format_args!(
                    "`{OWNERS_FILE}` is not signed by the registry key `[registries]` pins"
                ),
            ));
        }
        for row in rows {
            request.work(1)?;
            let release = format!("{package} {}", row.version);
            let Some(signed) = &row.signed else {
                return Err(refuse(
                    "unsigned-release",
                    &path,
                    None,
                    format_args!("{release} carries no signature and the registry pins a key"),
                ));
            };
            if owners.owner_of(row.version) != Some(signed.publisher.as_str()) {
                return Err(refuse(
                    "publisher-not-owner",
                    &path,
                    None,
                    format_args!(
                        "{release} is signed by a key `{OWNERS_FILE}` does not list for it"
                    ),
                ));
            }
            let Some(manifest) = &row.manifest else {
                return Err(refuse(
                    "manifest-digest-missing",
                    &path,
                    None,
                    format_args!(
                        "{release} lists no digest of its `wzi.toml` and the registry pins a key"
                    ),
                ));
            };
            let message =
                sign::release_message(package, &row.version.to_string(), &row.tree, manifest);
            if !sign::verify(&signed.publisher, &message, &signed.signature) {
                return Err(refuse(
                    "signature-invalid",
                    &path,
                    None,
                    format_args!(
                        "the signature of {release} does not verify for its tree and `wzi.toml`"
                    ),
                ));
            }
        }
        Ok(())
    }

    fn owners(
        &self,
        request: &CompilerRequest,
        package: &str,
    ) -> Result<Option<Owners>, CompilerError> {
        let relative = format!("index/{package}/{OWNERS_FILE}");
        let path = format!("{}/{relative}", self.label);
        let text = match read_record(&self.dir, &relative) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(unreadable(Path::new(&path), &error).into()),
        };
        let doc = parse_doc(request, &path, &text)?;
        let top = Fields::new(
            request,
            &path,
            REGISTRY_CODES,
            "the top level",
            Pos { line: 1, col: 1 },
            &doc.root,
            &["signature"],
        )?;
        let (signature, at) = top.require_string("signature")?;
        if !sign::is_signature(signature) {
            return Err(top.invalid(at, format_args!("`signature` is not a signature")));
        }
        let mut rows: Vec<OwnerRow> = Vec::with_capacity(doc.sections.len());
        for section in &doc.sections {
            request.work(1)?;
            request.nodes(1)?;
            if section.name != "owner" || !section.array {
                return Err(refuse(
                    REGISTRY_CODES.unknown,
                    &path,
                    Some(section.pos),
                    format_args!(
                        "unknown table `{}`: an owner list holds `[[owner]]` rows",
                        section.name
                    ),
                ));
            }
            let row = Fields::new(
                request,
                &path,
                REGISTRY_CODES,
                "[[owner]]",
                section.pos,
                &section.entries,
                &["publisher", "since"],
            )?;
            let (publisher, at) = row.require_string("publisher")?;
            if !sign::is_key(publisher) {
                return Err(row.invalid(at, format_args!("`{publisher}` is not a key")));
            }
            let (since, at) = row.require_string("since")?;
            let since = Version::parse(since)
                .ok_or_else(|| row.invalid(at, format_args!("`{since}` is not a version")))?;
            if rows.last().is_some_and(|last| last.since >= since) {
                return Err(row.invalid(
                    section.pos,
                    format_args!("owner rows are listed in order of `since`, each once"),
                ));
            }
            rows.push(OwnerRow {
                publisher: publisher.to_string(),
                since,
            });
        }
        Ok(Some(Owners {
            rows,
            signature: signature.to_string(),
        }))
    }

    fn write_rows(
        held: &RegistryLock<'_>,
        package: &str,
        rows: &[Row],
    ) -> Result<(), CompilerError> {
        let doc = Doc {
            root: Vec::new(),
            sections: rows
                .iter()
                .map(|row| {
                    let mut entries = vec![
                        Entry::new("version", Value::Str(row.version.to_string())),
                        Entry::new("tree", Value::Str(row.tree.clone())),
                    ];
                    if let Some(manifest) = &row.manifest {
                        entries.push(Entry::new("manifest", Value::Str(manifest.clone())));
                    }
                    entries.push(Entry::new("yanked", Value::Bool(row.yanked)));
                    if let Some(signed) = &row.signed {
                        entries.push(Entry::new(
                            "publisher",
                            Value::Str(signed.publisher.clone()),
                        ));
                        entries.push(Entry::new(
                            "signature",
                            Value::Str(signed.signature.clone()),
                        ));
                    }
                    Section {
                        name: "version".to_string(),
                        array: true,
                        pos: Pos::default(),
                        entries,
                    }
                })
                .collect(),
        };
        held.write_index(package, VERSIONS_FILE, emit(&doc).as_bytes())?;
        Ok(())
    }

    fn write_owners(
        held: &RegistryLock<'_>,
        package: &str,
        owners: &Owners,
    ) -> Result<(), CompilerError> {
        let doc = Doc {
            root: vec![Entry::new(
                "signature",
                Value::Str(owners.signature.clone()),
            )],
            sections: owners
                .rows
                .iter()
                .map(|row| Section {
                    name: "owner".to_string(),
                    array: true,
                    pos: Pos::default(),
                    entries: vec![
                        Entry::new("publisher", Value::Str(row.publisher.clone())),
                        Entry::new("since", Value::Str(row.since.to_string())),
                    ],
                })
                .collect(),
        };
        held.write_index(package, OWNERS_FILE, emit(&doc).as_bytes())?;
        Ok(())
    }

    /// Only the package file of artifact `tree`, for the caller to check against its row: enough to read the requirements of a version the build will not hold.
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
        if tree_digest(&files) != tree {
            return Err(refuse(
                "artifact-mismatch",
                &path,
                None,
                format_args!("the artifact does not hash to {tree}"),
            ));
        }
        Ok(files)
    }

    /// The names the registry holds that read like `name` or sit one edit from it.
    pub(super) fn near(
        &self,
        request: &CompilerRequest,
        name: &str,
    ) -> Result<Vec<String>, CompilerError> {
        let mut near: Vec<String> = self
            .names(request)?
            .into_iter()
            .filter(|other| near_name(name, other))
            .collect();
        near.sort();
        Ok(near)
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
    pub(super) publisher: Option<String>,
}

/// The release a package was compared with before its publish: the greatest version below its own that the registry
/// listed, yanked or not, since a yank keeps its artifact and can be undone.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Predecessor {
    pub version: Version,
    pub tree: String,
}

/// What a publish holds the package and the registry to under its lock.
#[derive(Debug)]
pub struct Judged {
    pub tree: String,
    pub after: Option<Predecessor>,
}

pub(super) fn before(rows: &[Row], version: Version) -> Option<&Row> {
    rows.iter().rfind(|row| row.version < version)
}

/// The keys a publish signs with: the publisher's for the release, the registry's only to list a new owner.
#[derive(Debug)]
pub struct Keys<'key> {
    pub publisher: &'key Signer,
    pub registry: Option<&'key Signer>,
}

struct Signing {
    signed: Signed,
    owners: Option<Owners>,
}

/// The signature of a release, and the signed owner list when the publisher is not yet listed for it.
fn sign_release(
    request: &CompilerRequest,
    registry: &Registry,
    keys: &Keys<'_>,
    package: &str,
    version: Version,
    tree: &str,
    manifest: &str,
) -> Result<Signing, CompilerError> {
    let path = format!("{}/index/{package}", registry.label);
    let publisher = keys.publisher.public();
    let listed = registry.owners(request, package)?;
    let covered = listed
        .as_ref()
        .is_some_and(|owners| owners.owner_of(version) == Some(publisher.as_str()));
    let owners = if covered {
        None
    } else {
        let Some(operator) = keys.registry else {
            return Err(refuse(
                "owner-not-listed",
                &path,
                None,
                format_args!(
                    "this key is not listed as the owner of {package} {version}: the registry key lists a new owner (`--registry-key`)"
                ),
            ));
        };
        let mut owners = listed.unwrap_or(Owners {
            rows: Vec::new(),
            signature: String::new(),
        });
        if !owners.rows.is_empty()
            && !sign::verify(
                &operator.public(),
                &owners.message(package),
                &owners.signature,
            )
        {
            return Err(refuse(
                "registry-key-mismatch",
                &path,
                None,
                format_args!("`{OWNERS_FILE}` was not signed by this registry key"),
            ));
        }
        if owners.rows.last().is_some_and(|last| last.since >= version) {
            return Err(refuse(
                "owner-order",
                &path,
                None,
                format_args!(
                    "a new owner begins after the last one listed, and {version} does not"
                ),
            ));
        }
        owners.rows.push(OwnerRow {
            publisher: publisher.clone(),
            since: version,
        });
        owners.signature = operator.sign(&owners.message(package));
        Some(owners)
    };
    let message = sign::release_message(package, &version.to_string(), tree, manifest);
    Ok(Signing {
        signed: Signed {
            publisher,
            signature: keys.publisher.sign(&message),
        },
        owners,
    })
}

/// One `[[version]]` row of an index.
fn read_row(row: &Fields<'_>, pos: Pos) -> Result<Row, CompilerError> {
    let (version, at) = row.require_string("version")?;
    let version = Version::parse(version)
        .ok_or_else(|| row.invalid(at, format_args!("`{version}` is not a version")))?;
    let (tree, at) = row.require_string("tree")?;
    if !is_digest(tree) {
        return Err(row.invalid(at, format_args!("`{tree}` is not a tree digest")));
    }
    let manifest = match row.string("manifest")? {
        Some((manifest, at)) if !is_digest(manifest) => {
            return Err(row.invalid(at, format_args!("`{manifest}` is not a manifest digest")));
        }
        found => found.map(|(manifest, _)| manifest.to_string()),
    };
    let yanked = row.bool("yanked")?.unwrap_or(false);
    let signed = match (row.string("publisher")?, row.string("signature")?) {
        (Some((publisher, at)), Some((signature, _))) => {
            if !sign::is_key(publisher) {
                return Err(row.invalid(at, format_args!("`{publisher}` is not a key")));
            }
            if !sign::is_signature(signature) {
                return Err(row.invalid(at, format_args!("`signature` is not a signature")));
            }
            Some(Signed {
                publisher: publisher.to_string(),
                signature: signature.to_string(),
            })
        }
        (None, None) => None,
        _ => {
            return Err(row.invalid(
                pos,
                format_args!("`publisher` and `signature` are set together"),
            ));
        }
    };
    Ok(Row {
        version,
        tree: tree.to_string(),
        manifest,
        yanked,
        signed,
    })
}

/// Refuses a name that reads like, or is one edit from, one the registry already holds.
fn refuse_confusable(
    request: &CompilerRequest,
    registry: &Registry,
    name: &str,
    label: &str,
) -> Result<(), CompilerError> {
    for other in registry.names(request)? {
        if near_name(name, &other) {
            return Err(refuse(
                "confusable-name",
                label,
                None,
                format_args!(
                    "`{name}` reads like or is one edit from `{other}`, which this registry already holds"
                ),
            ));
        }
    }
    Ok(())
}

pub(super) fn snapshot(
    request: &CompilerRequest,
    package_dir: &Path,
    label: &str,
    expected_tree: Option<&str>,
) -> Result<(PackageFile, Files, String), CompilerError> {
    let project = Project::ambient(package_dir)?;
    let files = read_tree(request, &project.dir, &package_dir.display().to_string())?;
    let tree = tree_digest(&files);
    if expected_tree.is_some_and(|expected| tree != expected) {
        return Err(refuse(
            "artifact-mismatch",
            label,
            None,
            format_args!("the package changed after it was read"),
        ));
    }
    let (_, bytes) = files
        .iter()
        .find(|(path, _)| path == PACKAGE_FILE)
        .ok_or_else(|| unreadable(Path::new(label), &std::io::Error::from(ErrorKind::NotFound)))?;
    let text = std::str::from_utf8(bytes).map_err(|_| {
        unreadable(
            Path::new(label),
            &wizexec::io::raised(ErrorKind::InvalidData, "not UTF-8"),
        )
    })?;
    let file = parse_package_file(request, label, text, false)?;
    Ok((file, files, tree))
}

/// Every refusal comes before the first write; the artifact is placed, then any owner list, and the index names the version last.
pub(super) fn publish(
    request: &CompilerRequest,
    package_dir: &Path,
    destination: &Path,
    keys: Option<&Keys<'_>>,
    judged: &Judged,
) -> Result<Published, CompilerError> {
    let label = package_dir.join(PACKAGE_FILE).display().to_string();
    let (file, files, tree) = snapshot(request, package_dir, &label, Some(&judged.tree))?;
    let registry = &Registry::open_or_create(request, destination)?;
    let manifest = manifest_digest(&files);
    let name = &file.name;
    let held = registry.lock(request)?;
    refuse_confusable(request, registry, name, &label)?;
    let mut rows = registry.rows(request, name)?;
    if let Some(row) = rows.iter().find(|row| row.version == file.version) {
        if row.tree == tree {
            return Ok(Published {
                file,
                tree,
                already: true,
                publisher: row.signed.as_ref().map(|signed| signed.publisher.clone()),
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
    still_judged(&rows, &file, judged, &label)?;
    if keys.is_none() && registry.owners(request, name)?.is_some() {
        return Err(refuse(
            "unsigned-release",
            &label,
            None,
            format_args!(
                "`{name}` has a signed `{OWNERS_FILE}` in this registry, so each release is signed: publish with `--key`"
            ),
        ));
    }
    let signing = keys
        .map(|keys| {
            sign_release(
                request,
                registry,
                keys,
                name,
                file.version,
                &tree,
                &manifest,
            )
        })
        .transpose()?;
    held.place(&meter(request), &tree, &files)?;
    request.poll()?;
    let publisher = signing
        .as_ref()
        .map(|signing| signing.signed.publisher.clone());
    let signed = match signing {
        Some(Signing { signed, owners }) => {
            if let Some(owners) = owners {
                Registry::write_owners(&held, name, &owners)?;
                request.poll()?;
            }
            Some(signed)
        }
        None => None,
    };
    rows.push(Row {
        version: file.version,
        tree: tree.clone(),
        manifest: Some(manifest),
        yanked: false,
        signed,
    });
    rows.sort_by_key(|row| row.version);
    Registry::write_rows(&held, name, &rows)?;
    held.release()?;
    Ok(Published {
        file,
        tree,
        already: false,
        publisher,
    })
}

/// Another release may land between the comparison and the lock; the version it was judged against must still precede it.
fn still_judged(
    rows: &[Row],
    file: &PackageFile,
    judged: &Judged,
    label: &str,
) -> Result<(), CompilerError> {
    let after = before(rows, file.version).map(|row| (row.version, row.tree.as_str()));
    if after
        != judged
            .after
            .as_ref()
            .map(|held| (held.version, held.tree.as_str()))
    {
        return Err(refuse(
            "registry-changed",
            label,
            None,
            format_args!(
                "another release of `{}` was published while {} was compared: publish it again",
                file.name, file.version
            ),
        ));
    }
    Ok(())
}

pub(super) fn yank(
    request: &CompilerRequest,
    registry: &Registry,
    name: &str,
    version: Version,
    yanked: bool,
) -> Result<bool, CompilerError> {
    Registry::check_name(name)?;
    let held = registry.lock(request)?;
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
        Registry::write_rows(&held, name, &rows)?;
    }
    held.release()?;
    Ok(changed)
}
