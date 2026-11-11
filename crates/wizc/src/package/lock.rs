use std::collections::HashSet;

use crate::compiler_control::{CompilerError, CompilerRequest};

use super::digest::is_digest;
use super::fields::{Fields, LOCK_CODES};
use super::file::{Doc, Entry, Pos, Section, Value, emit};
use super::policy::Fact;
use super::schema::Version;
use super::sign;
use super::{parse_doc, refuse};

const HEADER: &str = "wizzy.lock-v1";

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum LockSource {
    Registry(String),
    Path(String),
}

impl LockSource {
    pub(super) fn text(&self) -> String {
        match self {
            Self::Registry(name) => format!("registry:{name}"),
            Self::Path(path) => format!("path:{path}"),
        }
    }

    fn parse(text: &str) -> Option<Self> {
        if let Some(name) = text.strip_prefix("registry:") {
            Some(Self::Registry(name.to_string()))
        } else {
            text.strip_prefix("path:")
                .map(|path| Self::Path(path.to_string()))
        }
    }
}

/// The keys a registry package was verified under: the registry's, the publisher's, and the publisher's signature of the release.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Provenance {
    pub registry: String,
    pub publisher: String,
    pub signature: String,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LockedPackage {
    pub name: String,
    pub version: Version,
    pub source: LockSource,
    pub tree: String,
    /// The locked packages this one imports, as `name@version`.
    pub dependencies: Vec<String>,
    pub declared: Vec<String>,
    pub inferred: Vec<String>,
    pub native: Vec<String>,
    pub plugins: Vec<String>,
    pub provenance: Option<Provenance>,
    pub yanked: bool,
}

/// A reviewed fact: `digest` binds the fact's value for that version, so a changed fact needs a new row.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Acknowledgment {
    pub package: String,
    pub version: Version,
    pub fact: Fact,
    pub digest: String,
}

impl LockedPackage {
    fn order(&self) -> (&str, u32, &LockSource) {
        (&self.name, self.version.major, &self.source)
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Lock {
    pub toolchain: String,
    pub root: String,
    pub packages: Vec<LockedPackage>,
    pub acknowledgments: Vec<Acknowledgment>,
}

fn text(key: &str, value: &str) -> Entry {
    Entry::new(key, Value::Str(value.to_string()))
}

fn list(items: &[String]) -> Value {
    Value::Array(
        items
            .iter()
            .map(|item| (Pos::default(), Value::Str(item.clone())))
            .collect(),
    )
}

impl Lock {
    pub fn new(
        toolchain: &str,
        root: &str,
        mut packages: Vec<LockedPackage>,
        mut acknowledgments: Vec<Acknowledgment>,
    ) -> Self {
        packages.sort_by(|left, right| left.order().cmp(&right.order()));
        acknowledgments.sort();
        acknowledgments.dedup();
        Self {
            toolchain: toolchain.to_string(),
            root: root.to_string(),
            packages,
            acknowledgments,
        }
    }

    pub fn emit(&self) -> String {
        let mut doc = Doc {
            root: vec![
                text("lock", HEADER),
                Entry::new(
                    "toolchain",
                    Value::Inline(vec![text("version", &self.toolchain)]),
                ),
                Entry::new("root", Value::Inline(vec![text("name", &self.root)])),
            ],
            sections: Vec::new(),
        };
        for package in &self.packages {
            let mut entries = vec![
                text("name", &package.name),
                text("version", &package.version.to_string()),
                text("source", &package.source.text()),
                text("tree", &package.tree),
                Entry::new("dependencies", list(&package.dependencies)),
                Entry::new(
                    "authority",
                    Value::Inline(vec![
                        Entry::new("declared", list(&package.declared)),
                        Entry::new("inferred", list(&package.inferred)),
                    ]),
                ),
                Entry::new("native", list(&package.native)),
                Entry::new("plugins", list(&package.plugins)),
            ];
            if let Some(provenance) = &package.provenance {
                entries.push(Entry::new(
                    "provenance",
                    Value::Inline(vec![
                        text("registry", &provenance.registry),
                        text("publisher", &provenance.publisher),
                        text("signature", &provenance.signature),
                    ]),
                ));
            }
            if package.yanked {
                entries.push(Entry::new("yanked", Value::Bool(true)));
            }
            doc.sections.push(Section {
                name: "package".to_string(),
                array: true,
                pos: Pos::default(),
                entries,
            });
        }
        for held in &self.acknowledgments {
            doc.sections.push(Section {
                name: "acknowledgment".to_string(),
                array: true,
                pos: Pos::default(),
                entries: vec![
                    text("package", &held.package),
                    text("version", &held.version.to_string()),
                    text("fact", held.fact.name()),
                    text("digest", &held.digest),
                ],
            });
        }
        emit(&doc)
    }

    pub fn parse(
        request: &CompilerRequest,
        path: &str,
        source: &str,
    ) -> Result<Self, CompilerError> {
        let doc = parse_doc(request, path, source)?;
        let start = Pos { line: 1, col: 1 };
        let top = Fields::new(
            request,
            path,
            LOCK_CODES,
            "the top level",
            start,
            &doc.root,
            &["lock", "toolchain", "root"],
        )?;
        let (header, header_pos) = top.require_string("lock")?;
        if header != HEADER {
            return Err(top.invalid(
                header_pos,
                format_args!("`{header}` is not a lock this toolchain reads: it reads `{HEADER}`"),
            ));
        }
        let toolchain = inline_string(request, path, &top, "toolchain", "version", start)?;
        let root = inline_string(request, path, &top, "root", "name", start)?;
        let mut packages: Vec<LockedPackage> = Vec::with_capacity(doc.sections.len());
        let mut acknowledgments: Vec<Acknowledgment> = Vec::new();
        for section in &doc.sections {
            request.work(1)?;
            request.nodes(1)?;
            if !section.array || !matches!(section.name.as_str(), "package" | "acknowledgment") {
                return Err(refuse(
                    LOCK_CODES.unknown,
                    path,
                    Some(section.pos),
                    format_args!(
                        "unknown table `{}`: a lock holds `[[package]]` and `[[acknowledgment]]` rows",
                        section.name
                    ),
                ));
            }
            let out_of_order = |section: &Section| {
                refuse(
                    LOCK_CODES.invalid,
                    path,
                    Some(section.pos),
                    format_args!(
                        "rows are out of order or repeated: run `wzi update` to rewrite the lock"
                    ),
                )
            };
            if section.name == "acknowledgment" {
                let held = read_acknowledgment(request, path, section)?;
                if acknowledgments.last().is_some_and(|last| *last >= held) {
                    return Err(out_of_order(section));
                }
                acknowledgments.push(held);
                continue;
            }
            let package = read_package(request, path, section)?;
            if packages
                .last()
                .is_some_and(|last| last.order() >= package.order())
            {
                return Err(out_of_order(section));
            }
            packages.push(package);
        }
        let held: HashSet<String> = packages
            .iter()
            .map(|package| format!("{}@{}", package.name, package.version))
            .collect();
        for package in &packages {
            for dependency in &package.dependencies {
                request.work(1)?;
                if !held.contains(dependency) {
                    return Err(refuse(
                        LOCK_CODES.invalid,
                        path,
                        None,
                        format_args!(
                            "{} {} depends on `{dependency}`, which the lock does not hold",
                            package.name, package.version
                        ),
                    ));
                }
            }
        }
        Ok(Self {
            toolchain,
            root,
            packages,
            acknowledgments,
        })
    }
}

fn read_package(
    request: &CompilerRequest,
    path: &str,
    section: &Section,
) -> Result<LockedPackage, CompilerError> {
    let row = Fields::new(
        request,
        path,
        LOCK_CODES,
        "[[package]]",
        section.pos,
        &section.entries,
        &[
            "name",
            "version",
            "source",
            "tree",
            "dependencies",
            "authority",
            "native",
            "plugins",
            "provenance",
            "yanked",
        ],
    )?;
    let (name, _) = row.require_string("name")?;
    let (version, at) = row.require_string("version")?;
    let version = Version::parse(version)
        .ok_or_else(|| row.invalid(at, format_args!("`{version}` is not a version")))?;
    let (source, at) = row.require_string("source")?;
    let source = LockSource::parse(source)
        .ok_or_else(|| row.invalid(at, format_args!("`{source}` is not a source")))?;
    let (tree, at) = row.require_string("tree")?;
    if !is_digest(tree) {
        return Err(row.invalid(at, format_args!("`{tree}` is not a tree digest")));
    }
    let strings = |fields: &Fields<'_>, key: &str| -> Result<Vec<String>, CompilerError> {
        let items = fields.strings(key)?.ok_or_else(|| fields.missing(key))?;
        Ok(items
            .into_iter()
            .map(|(item, _)| item.to_string())
            .collect())
    };
    let (authority, at) = row
        .inline("authority")?
        .ok_or_else(|| row.missing("authority"))?;
    let authority = Fields::new(
        request,
        path,
        LOCK_CODES,
        "`authority`",
        at,
        authority,
        &["declared", "inferred"],
    )?;
    let provenance = row
        .inline("provenance")?
        .map(|(entries, at)| read_provenance(request, path, entries, at))
        .transpose()?;
    Ok(LockedPackage {
        name: name.to_string(),
        version,
        source,
        tree: tree.to_string(),
        dependencies: strings(&row, "dependencies")?,
        declared: strings(&authority, "declared")?,
        inferred: strings(&authority, "inferred")?,
        native: strings(&row, "native")?,
        plugins: strings(&row, "plugins")?,
        provenance,
        yanked: row.bool("yanked")?.unwrap_or(false),
    })
}

fn read_provenance(
    request: &CompilerRequest,
    path: &str,
    entries: &[Entry],
    at: Pos,
) -> Result<Provenance, CompilerError> {
    let fields = Fields::new(
        request,
        path,
        LOCK_CODES,
        "`provenance`",
        at,
        entries,
        &["registry", "publisher", "signature"],
    )?;
    let keyed = |key: &str, valid: fn(&str) -> bool| -> Result<String, CompilerError> {
        let (text, at) = fields.require_string(key)?;
        if !valid(text) {
            return Err(fields.invalid(at, format_args!("`{text}` is not a valid {key}")));
        }
        Ok(text.to_string())
    };
    Ok(Provenance {
        registry: keyed("registry", sign::is_key)?,
        publisher: keyed("publisher", sign::is_key)?,
        signature: keyed("signature", sign::is_signature)?,
    })
}

fn read_acknowledgment(
    request: &CompilerRequest,
    path: &str,
    section: &Section,
) -> Result<Acknowledgment, CompilerError> {
    let row = Fields::new(
        request,
        path,
        LOCK_CODES,
        "[[acknowledgment]]",
        section.pos,
        &section.entries,
        &["package", "version", "fact", "digest"],
    )?;
    let (package, _) = row.require_string("package")?;
    let (version, at) = row.require_string("version")?;
    let version = Version::parse(version)
        .ok_or_else(|| row.invalid(at, format_args!("`{version}` is not a version")))?;
    let (fact, at) = row.require_string("fact")?;
    let fact = Fact::parse(fact).ok_or_else(|| {
        row.invalid(
            at,
            format_args!("`{fact}` is not a fact an acknowledgment covers"),
        )
    })?;
    let (digest, at) = row.require_string("digest")?;
    if !is_digest(digest) {
        return Err(row.invalid(at, format_args!("`{digest}` is not a fact digest")));
    }
    Ok(Acknowledgment {
        package: package.to_string(),
        version,
        fact,
        digest: digest.to_string(),
    })
}

fn inline_string(
    request: &CompilerRequest,
    path: &str,
    top: &Fields<'_>,
    key: &str,
    inner: &str,
    at: Pos,
) -> Result<String, CompilerError> {
    let Some((entries, _)) = top.inline(key)? else {
        return Err(top.missing(key));
    };
    let table = format!("`{key}`");
    let fields = Fields::new(request, path, LOCK_CODES, &table, at, entries, &[inner])?;
    Ok(fields.require_string(inner)?.0.to_string())
}
