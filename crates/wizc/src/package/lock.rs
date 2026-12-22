use std::collections::HashSet;

use crate::compiler_control::{CompilerError, CompilerRequest};

use super::fields::{Fields, LOCK_CODES};
use super::file::{Doc, Section, emit};
use super::policy::Fact;
use super::schema::Version;
use super::sign;
use super::{parse_doc, refuse};
use wizexec::package::is_digest;
use wizir::toml::{Entry, Pos, Value};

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
    /// The component artifacts the package ships, as `artifact:sha256`, sorted.
    pub components: Vec<String>,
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

/// The reviewed build of one step: the plugin artifact, the inputs, the tools and the outputs it was trusted with, each by digest.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Trust {
    pub step: String,
    pub plugin: String,
    pub artifact: String,
    pub inputs: String,
    /// `name:sha256` of every declared tool, sorted.
    pub tools: Vec<String>,
    pub outputs: String,
    pub libraries: Vec<TrustedLibrary>,
}

/// A native library a step built, as `wzi run` hands it to the launch: the name a binding loads, the target it was built for, its sha256 and its project-relative path.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct TrustedLibrary {
    pub library: String,
    pub triple: String,
    pub sha256: String,
    pub path: String,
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
    pub trust: Vec<Trust>,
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
            trust: Vec::new(),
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
            if !package.components.is_empty() {
                entries.push(Entry::new("components", list(&package.components)));
            }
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
        doc.sections.extend(trust_sections(&self.trust));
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
        let mut trust: Vec<Trust> = Vec::new();
        let mut libraries: Vec<(String, TrustedLibrary)> = Vec::new();
        for section in &doc.sections {
            request.work(1)?;
            request.nodes(1)?;
            if !section.array
                || !matches!(
                    section.name.as_str(),
                    "package" | "acknowledgment" | "trust" | "library"
                )
            {
                return Err(refuse(
                    LOCK_CODES.unknown,
                    path,
                    Some(section.pos),
                    format_args!(
                        "unknown table `{}`: a lock holds `[[package]]`, `[[acknowledgment]]`, `[[trust]]` and `[[library]]` rows",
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
            if section.name == "library" {
                libraries.push(read_library(request, path, section)?);
                continue;
            }
            if section.name == "trust" {
                let row = read_trust(request, path, section)?;
                if trust.last().is_some_and(|last| last.step >= row.step) {
                    return Err(out_of_order(section));
                }
                trust.push(row);
                continue;
            }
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
        attach_libraries(path, &mut trust, libraries)?;
        check_held(request, path, &packages)?;
        Ok(Self {
            toolchain,
            root,
            packages,
            acknowledgments,
            trust,
        })
    }
}

fn check_held(
    request: &CompilerRequest,
    path: &str,
    packages: &[LockedPackage],
) -> Result<(), CompilerError> {
    let held: HashSet<String> = packages
        .iter()
        .map(|package| format!("{}@{}", package.name, package.version))
        .collect();
    for package in packages {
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
    Ok(())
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
            "components",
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
        components: components(&row)?,
        provenance,
        yanked: row.bool("yanked")?.unwrap_or(false),
    })
}

fn components(row: &Fields<'_>) -> Result<Vec<String>, CompilerError> {
    let mut held: Vec<String> = Vec::new();
    for (item, at) in row.strings("components")?.unwrap_or_default() {
        let pinned = item.split_once(':').is_some_and(|(artifact, pin)| {
            is_digest(pin) && wizexec::package::path_problem(artifact, false).is_none()
        });
        if !pinned || held.last().is_some_and(|last| last.as_str() >= item) {
            return Err(row.invalid(
                at,
                format_args!("`{item}` is not a distinct `artifact:sha256`, in order"),
            ));
        }
        held.push(item.to_string());
    }
    Ok(held)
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

fn trust_sections(trust: &[Trust]) -> Vec<Section> {
    let section = |name: &str, entries| Section {
        name: name.to_string(),
        array: true,
        pos: Pos::default(),
        entries,
    };
    let rows = trust.iter().map(|row| {
        let entries = vec![
            text("step", &row.step),
            text("plugin", &row.plugin),
            text("artifact", &row.artifact),
            text("inputs", &row.inputs),
            Entry::new("tools", list(&row.tools)),
            text("outputs", &row.outputs),
        ];
        section("trust", entries)
    });
    let libraries = trust.iter().flat_map(|row| {
        row.libraries.iter().map(|library| {
            let entries = vec![
                text("step", &row.step),
                text("library", &library.library),
                text("triple", &library.triple),
                text("sha256", &library.sha256),
                text("path", &library.path),
            ];
            section("library", entries)
        })
    });
    rows.chain(libraries).collect()
}

fn read_trust(
    request: &CompilerRequest,
    path: &str,
    section: &Section,
) -> Result<Trust, CompilerError> {
    let row = Fields::new(
        request,
        path,
        LOCK_CODES,
        "[[trust]]",
        section.pos,
        &section.entries,
        &["step", "plugin", "artifact", "inputs", "tools", "outputs"],
    )?;
    let digest = |key: &str| -> Result<String, CompilerError> {
        let (value, at) = row.require_string(key)?;
        if is_digest(value) {
            Ok(value.to_string())
        } else {
            Err(row.invalid(at, format_args!("`{value}` is not a digest")))
        }
    };
    let tools = row.strings("tools")?.ok_or_else(|| row.missing("tools"))?;
    let mut held = Vec::with_capacity(tools.len());
    for (tool, at) in tools {
        let pinned = tool.split_once(':').is_some_and(|(_, pin)| is_digest(pin));
        if !pinned
            || held
                .last()
                .is_some_and(|last: &String| last.as_str() >= tool)
        {
            return Err(row.invalid(
                at,
                format_args!("`{tool}` is not a distinct `name:sha256`, in order"),
            ));
        }
        held.push(tool.to_string());
    }
    Ok(Trust {
        step: row.require_string("step")?.0.to_string(),
        plugin: row.require_string("plugin")?.0.to_string(),
        artifact: digest("artifact")?,
        inputs: digest("inputs")?,
        tools: held,
        outputs: digest("outputs")?,
        libraries: Vec::new(),
    })
}

fn attach_libraries(
    path: &str,
    trust: &mut [Trust],
    libraries: Vec<(String, TrustedLibrary)>,
) -> Result<(), CompilerError> {
    let keys: Vec<_> = libraries
        .iter()
        .map(|(step, held)| (step, &held.library, &held.triple))
        .collect();
    if keys.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(refuse(
            LOCK_CODES.invalid,
            path,
            None,
            format_args!(
                "libraries are out of order or repeated: run `wzi audit --trust` to rewrite the lock"
            ),
        ));
    }
    for (step, library) in libraries {
        let Some(row) = trust.iter_mut().find(|row| row.step == step) else {
            return Err(refuse(
                LOCK_CODES.invalid,
                path,
                None,
                format_args!("`[[library]]` names the step `{step}`, which has no `[[trust]]` row"),
            ));
        };
        row.libraries.push(library);
    }
    Ok(())
}

fn read_library(
    request: &CompilerRequest,
    path: &str,
    section: &Section,
) -> Result<(String, TrustedLibrary), CompilerError> {
    let row = Fields::new(
        request,
        path,
        LOCK_CODES,
        "[[library]]",
        section.pos,
        &section.entries,
        &["step", "library", "triple", "sha256", "path"],
    )?;
    let (sha256, sha_at) = row.require_string("sha256")?;
    let (library_path, path_at) = row.require_string("path")?;
    if !is_digest(sha256) {
        return Err(row.invalid(sha_at, format_args!("`{sha256}` is not a digest")));
    }
    if let Some(why) = wizexec::package::path_problem(library_path, false) {
        return Err(row.invalid(path_at, format_args!("`{library_path}`: {why}")));
    }
    let library = TrustedLibrary {
        library: row.require_string("library")?.0.to_string(),
        triple: row.require_string("triple")?.0.to_string(),
        sha256: sha256.to_string(),
        path: library_path.to_string(),
    };
    Ok((row.require_string("step")?.0.to_string(), library))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler_control::CompilerProfile;

    fn text(libraries: &[String]) -> String {
        let digest = "ab".repeat(32);
        format!(
            "lock = \"{HEADER}\"
toolchain = {{ version = \"1\" }}
root = {{ name = \"app\" }}

[[trust]]
step = \"zstd\"
plugin = \"p@0.1.0\"
artifact = \"{digest}\"
inputs = \"{digest}\"
tools = []
outputs = \"{digest}\"
{}",
            libraries.join("")
        )
    }

    fn library(path: &str) -> String {
        let digest = "cd".repeat(32);
        format!(
            "
[[library]]
step = \"zstd\"
library = \"libzstd\"
triple = \"x86_64-linux\"
sha256 = \"{digest}\"
path = \"{path}\"
"
        )
    }

    #[test]
    fn a_library_row_round_trips_and_one_that_leaves_the_project_is_refused() {
        let request = CompilerRequest::new(CompilerProfile::default());
        let parse = |source: &str| Lock::parse(&request, "wzi.lock", source);
        let lock = parse(&text(&[library("native/libzstd.so")])).expect("a library row");
        assert_eq!(lock.trust[0].libraries[0].path, "native/libzstd.so");
        assert_eq!(parse(&lock.emit()).expect("emitted rows read back"), lock);

        let escaping = parse(&text(&[library("../libzstd.so")])).expect_err("outside the project");
        assert_eq!(escaping.code(), "invalid-lockfile");
        let repeated = parse(&text(&[library("native/a.so"), library("native/b.so")]))
            .expect_err("the same library and target twice");
        assert_eq!(repeated.code(), "invalid-lockfile");
    }
}
