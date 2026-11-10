use crate::compiler_control::{CompilerError, CompilerRequest};

use super::digest::is_digest;
use super::fields::{Fields, LOCK_CODES};
use super::file::{Doc, Entry, Pos, Section, Value, emit};
use super::schema::Version;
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

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LockedPackage {
    pub name: String,
    pub version: Version,
    pub source: LockSource,
    pub tree: String,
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
}

fn text(key: &str, value: &str) -> Entry {
    Entry::new(key, Value::Str(value.to_string()))
}

impl Lock {
    pub fn new(toolchain: &str, root: &str, mut packages: Vec<LockedPackage>) -> Self {
        packages.sort_by(|left, right| left.order().cmp(&right.order()));
        Self {
            toolchain: toolchain.to_string(),
            root: root.to_string(),
            packages,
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
            doc.sections.push(Section {
                name: "package".to_string(),
                array: true,
                pos: Pos::default(),
                entries: vec![
                    text("name", &package.name),
                    text("version", &package.version.to_string()),
                    text("source", &package.source.text()),
                    text("tree", &package.tree),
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
        for section in &doc.sections {
            request.work(1)?;
            request.nodes(1)?;
            if section.name != "package" || !section.array {
                return Err(refuse(
                    LOCK_CODES.unknown,
                    path,
                    Some(section.pos),
                    format_args!(
                        "unknown table `{}`: a lock holds `[[package]]` rows",
                        section.name
                    ),
                ));
            }
            let row = Fields::new(
                request,
                path,
                LOCK_CODES,
                "[[package]]",
                section.pos,
                &section.entries,
                &["name", "version", "source", "tree"],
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
            let package = LockedPackage {
                name: name.to_string(),
                version,
                source,
                tree: tree.to_string(),
            };
            if packages
                .last()
                .is_some_and(|last| last.order() >= package.order())
            {
                return Err(refuse(
                    LOCK_CODES.invalid,
                    path,
                    Some(section.pos),
                    format_args!(
                        "rows are out of order or repeated: run `wzi update` to rewrite the lock"
                    ),
                ));
            }
            packages.push(package);
        }
        Ok(Self {
            toolchain,
            root,
            packages,
        })
    }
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
