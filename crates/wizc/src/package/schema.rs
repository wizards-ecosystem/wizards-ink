use std::collections::HashMap;
use std::fmt;

use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::level::Level;

use super::build::{BuildStep, PluginDecl, read_plugin, read_step};
use super::fields::{Fields, PACKAGE_FILE_CODES};
use super::file::Section;
use super::policy::Policy;
use super::sign;
use super::{parse_doc, refuse};
use wizir::toml::{Entry, Pos, Value};

pub const DEFAULT_REGISTRY: &str = "main";
pub(super) const TOOLCHAIN: &str = env!("CARGO_PKG_VERSION");
const MAX_NAME_BYTES: usize = 64;
const MAX_DEPENDENCIES: usize = 256;
const MIN_EDIT_NAME: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.');
        let mut next = || {
            let part = parts.next()?;
            let plain = !part.is_empty()
                && part.bytes().all(|byte| byte.is_ascii_digit())
                && (part == "0" || !part.starts_with('0'));
            if plain {
                part.parse::<u32>().ok()
            } else {
                None
            }
        };
        let version = Self {
            major: next()?,
            minor: next()?,
            patch: next()?,
        };
        parts.next().is_none().then_some(version)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Target {
    Windows,
    Linux,
    Macos,
}

impl Target {
    pub const ALL: [Self; 3] = [Self::Windows, Self::Linux, Self::Macos];

    pub fn name(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Linux => "linux",
            Self::Macos => "macos",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|target| target.name() == text)
    }

    pub fn host() -> Option<Self> {
        if cfg!(target_os = "windows") {
            Some(Self::Windows)
        } else if cfg!(target_os = "linux") {
            Some(Self::Linux)
        } else if cfg!(target_os = "macos") {
            Some(Self::Macos)
        } else {
            None
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Requirement {
    Registry {
        version: Version,
        registry: String,
        targets: Vec<Target>,
    },
    Path(String),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Dependency {
    pub key: String,
    pub pos: Pos,
    pub requirement: Requirement,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Registry {
    pub name: String,
    pub path: String,
    /// The `ed25519:` key the registry signs its owner lists with, when the root pins one.
    pub key: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PackageFile {
    pub name: String,
    pub version: Version,
    pub level: Level,
    /// The oldest toolchain the package builds with.
    pub toolchain: Option<Version>,
    pub dependencies: Vec<Dependency>,
    pub registries: Vec<Registry>,
    pub policy: Policy,
    pub audit: Vec<OpaqueAcknowledgment>,
    pub build: Vec<BuildStep>,
    pub plugin: Option<PluginDecl>,
}

/// A binding named under `[audit]` `opaque-native`, with where the manifest names it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct OpaqueAcknowledgment {
    pub name: String,
    pub pos: Pos,
}

fn identifier(name: &str) -> Result<(), &'static str> {
    let mut chars = name.chars();
    match chars.next() {
        None => Err("it is empty"),
        Some(first) if !first.is_ascii_alphabetic() => Err("it must start with a letter"),
        Some(_) if !chars.all(|letter| letter.is_ascii_alphanumeric() || letter == '_') => {
            Err("it may only contain letters, digits and `_`")
        }
        Some(_) if name.len() > MAX_NAME_BYTES => Err("it is longer than 64 bytes"),
        Some(_) => Ok(()),
    }
}

/// Why `name` cannot name a package: the scaffold identifier rule, never a keyword or `std`.
pub fn valid_name(name: &str) -> Result<(), &'static str> {
    identifier(name)?;
    if crate::syntax::token::keyword(name).is_some() {
        Err("it is a Wizzy keyword")
    } else if name == "std" {
        Err("`std` is reserved for the standard library")
    } else {
        Ok(())
    }
}

/// Names that read alike share a key: case and `_` are ignored, `0` reads as `o`, and `1` and a capital `I` as `l`.
pub fn confusable_key(name: &str) -> String {
    name.chars()
        .filter(|letter| *letter != '_')
        .map(|letter| match letter {
            'I' | '1' => 'l',
            '0' => 'o',
            other => other.to_ascii_lowercase(),
        })
        .collect()
}

/// Whether `left` and `right` are different names one edit apart or reading alike: the typosquatting rule.
pub fn near_name(left: &str, right: &str) -> bool {
    left != right
        && (confusable_key(left) == confusable_key(right)
            || (left.len().min(right.len()) >= MIN_EDIT_NAME && one_edit(left, right)))
}

/// Damerau-Levenshtein distance one, for names of at least four characters: an insertion, a deletion, a substitution or a swap of neighbours.
fn one_edit(left: &str, right: &str) -> bool {
    let (left, right): (Vec<char>, Vec<char>) = (left.chars().collect(), right.chars().collect());
    let (short, long) = if left.len() <= right.len() {
        (&left, &right)
    } else {
        (&right, &left)
    };
    if long.len() - short.len() > 1 {
        return false;
    }
    let at = short.iter().zip(long).take_while(|(a, b)| a == b).count();
    if short.len() < long.len() {
        return short[at..] == long[at + 1..];
    }
    short[at + 1..] == long[at + 1..]
        || (at + 1 < short.len()
            && short[at] == long[at + 1]
            && short[at + 1] == long[at]
            && short[at + 2..] == long[at + 2..])
}

const ROOT_TABLES: [&str; 3] = ["registries", "policy", "audit"];

pub fn parse_package_file(
    request: &CompilerRequest,
    path: &str,
    text: &str,
    root: bool,
) -> Result<PackageFile, CompilerError> {
    let doc = parse_doc(request, path, text)?;
    let start = Pos { line: 1, col: 1 };
    Fields::new(
        request,
        path,
        PACKAGE_FILE_CODES,
        "the top level",
        start,
        &doc.root,
        &[],
    )?;
    let (mut package, mut dependencies, mut registries, mut policy, mut audit, mut plugin) =
        (None, None, None, None, None, None);
    let mut steps = Vec::new();
    for section in &doc.sections {
        request.work(1)?;
        let slot = match (section.name.as_str(), section.array) {
            ("package", false) => &mut package,
            ("dependencies", false) => &mut dependencies,
            ("registries", false) if root => &mut registries,
            ("policy", false) if root => &mut policy,
            ("audit", false) if root => &mut audit,
            ("plugin", false) => &mut plugin,
            (table, false) if table.starts_with("build.") && root => {
                steps.push(section);
                continue;
            }
            (table, false) if ROOT_TABLES.contains(&table) || table.starts_with("build.") => {
                return Err(refuse(
                    "root-only-table",
                    path,
                    Some(section.pos),
                    format_args!(
                        "`[{}]` belongs to the root package: a dependency's package file cannot set it",
                        section.name
                    ),
                ));
            }
            _ => {
                return Err(refuse(
                    PACKAGE_FILE_CODES.unknown,
                    path,
                    Some(section.pos),
                    format_args!(
                        "unknown table `{}`: the schema is closed and the package file holds `[package]`, `[dependencies]`, `[registries]`, `[policy]`, `[audit]`, `[plugin]` and `[build.<step>]`",
                        section.name
                    ),
                ));
            }
        };
        *slot = Some(section);
    }
    let package = package.ok_or_else(|| {
        refuse(
            PACKAGE_FILE_CODES.missing,
            path,
            Some(start),
            format_args!("the package file needs a `[package]` table"),
        )
    })?;
    let Identity {
        name,
        version,
        level,
        toolchain,
    } = read_identity(request, path, package)?;
    let dependencies = match dependencies {
        Some(section) => {
            read_dependencies(request, path, name, root, section.pos, &section.entries)?
        }
        None => Vec::new(),
    };
    let registries = registries
        .map(|section| read_registries(request, path, section.pos, &section.entries))
        .transpose()?
        .unwrap_or_default();
    let policy = policy
        .map(|section| Policy::read(request, path, section.pos, &section.entries))
        .transpose()?
        .unwrap_or_default();
    let audit = audit
        .map(|section| read_audit(request, path, section.pos, &section.entries))
        .transpose()?
        .unwrap_or_default();
    let plugin = plugin
        .map(|section| read_plugin(request, path, section))
        .transpose()?;
    let build = read_steps(request, path, &steps, &dependencies)?;
    Ok(PackageFile {
        name: name.to_string(),
        version,
        level,
        toolchain,
        dependencies,
        registries,
        policy,
        audit,
        build,
        plugin,
    })
}

fn read_steps(
    request: &CompilerRequest,
    path: &str,
    steps: &[&Section],
    dependencies: &[Dependency],
) -> Result<Vec<BuildStep>, CompilerError> {
    let mut build = Vec::with_capacity(steps.len());
    for section in steps {
        request.work(1)?;
        let step = section.name.strip_prefix("build.").unwrap_or(&section.name);
        check_identifier(path, step, section.pos, "build step name")?;
        build.push(read_step(request, path, step, section, dependencies)?);
    }
    Ok(build)
}

fn read_audit(
    request: &CompilerRequest,
    path: &str,
    at: Pos,
    entries: &[Entry],
) -> Result<Vec<OpaqueAcknowledgment>, CompilerError> {
    let fields = Fields::new(
        request,
        path,
        PACKAGE_FILE_CODES,
        "[audit]",
        at,
        entries,
        &["opaque-native"],
    )?;
    let mut acknowledged: Vec<OpaqueAcknowledgment> = Vec::new();
    for (name, pos) in fields.strings("opaque-native")?.unwrap_or_default() {
        request.work(1)?;
        if acknowledged.iter().any(|held| held.name == name) {
            return Err(fields.invalid(pos, format_args!("`{name}` is listed twice")));
        }
        acknowledged.push(OpaqueAcknowledgment {
            name: name.to_string(),
            pos,
        });
    }
    Ok(acknowledged)
}

struct Identity<'doc> {
    name: &'doc str,
    version: Version,
    level: Level,
    toolchain: Option<Version>,
}

fn read_identity<'doc>(
    request: &'doc CompilerRequest,
    path: &'doc str,
    package: &'doc Section,
) -> Result<Identity<'doc>, CompilerError> {
    let fields = Fields::new(
        request,
        path,
        PACKAGE_FILE_CODES,
        "[package]",
        package.pos,
        &package.entries,
        &["name", "version", "level", "toolchain"],
    )?;
    let (name, name_pos) = fields.require_string("name")?;
    check_name(path, name, name_pos, "package name")?;
    let (version, version_pos) = fields.require_string("version")?;
    let version = Version::parse(version).ok_or_else(|| {
        fields.invalid(
            version_pos,
            format_args!(
                "`{version}` is not a version: write `major.minor.patch`, with no prerelease"
            ),
        )
    })?;
    let level = match fields.string("level")? {
        None => Level::Foundation,
        Some((text, at)) => Level::parse(text).ok_or_else(|| {
            refuse(
                "unsupported-level",
                path,
                Some(at),
                format_args!(
                    "`{name}` is written at language level `{text}`, and toolchain {TOOLCHAIN} reads {}",
                    Level::listed()
                ),
            )
        })?,
    };
    let toolchain = match fields.string("toolchain")? {
        None => None,
        Some((text, at)) => {
            let needed = Version::parse(text).ok_or_else(|| {
                fields.invalid(
                    at,
                    format_args!(
                        "`{text}` is not a toolchain release: write `major.minor.patch`, with no prerelease"
                    ),
                )
            })?;
            if toolchain_release() < needed {
                return Err(refuse(
                    "toolchain-too-old",
                    path,
                    Some(at),
                    format_args!(
                        "`{name}` needs toolchain {needed} or newer, and this is toolchain {TOOLCHAIN}"
                    ),
                ));
            }
            Some(needed)
        }
    };
    Ok(Identity {
        name,
        version,
        level,
        toolchain,
    })
}

/// The running toolchain's release; a development build's `-dev` suffix counts as that release.
pub fn toolchain_release() -> Version {
    let release = TOOLCHAIN
        .split_once('-')
        .map_or(TOOLCHAIN, |(release, _)| release);
    Version::parse(release).expect("the toolchain's version is major.minor.patch")
}

fn check_name(path: &str, name: &str, at: Pos, what: &str) -> Result<(), CompilerError> {
    match valid_name(name) {
        Ok(()) => Ok(()),
        Err(reason) => {
            let code = if name == "std" {
                "reserved-package-name"
            } else {
                PACKAGE_FILE_CODES.invalid
            };
            Err(refuse(
                code,
                path,
                Some(at),
                format_args!("`{name}` is not a {what}: {reason}"),
            ))
        }
    }
}

fn check_identifier(path: &str, name: &str, at: Pos, what: &str) -> Result<(), CompilerError> {
    identifier(name).map_err(|reason| {
        refuse(
            PACKAGE_FILE_CODES.invalid,
            path,
            Some(at),
            format_args!("`{name}` is not a {what}: {reason}"),
        )
    })
}

fn read_dependencies(
    request: &CompilerRequest,
    path: &str,
    package: &str,
    root: bool,
    at: Pos,
    entries: &[Entry],
) -> Result<Vec<Dependency>, CompilerError> {
    if entries.len() > MAX_DEPENDENCIES {
        return Err(refuse(
            "program-limit",
            path,
            Some(at),
            format_args!("a package names at most {MAX_DEPENDENCIES} dependencies"),
        ));
    }
    let mut dependencies: Vec<Dependency> = Vec::with_capacity(entries.len());
    let mut by_key: HashMap<&str, usize> = HashMap::with_capacity(entries.len());
    let mut by_reading: HashMap<String, usize> = HashMap::with_capacity(entries.len());
    for entry in entries {
        request.work(1 + entry.key.len() as u64 / 16)?;
        request.nodes(1)?;
        check_name(path, &entry.key, entry.pos, "dependency name")?;
        let Value::Inline(fields) = &entry.value else {
            return Err(refuse(
                PACKAGE_FILE_CODES.invalid,
                path,
                Some(entry.value_pos),
                format_args!(
                    "dependency `{}` is {}: write `{} = {{ version = \"1.0.0\" }}`",
                    entry.key,
                    entry.value.kind(),
                    entry.key
                ),
            ));
        };
        let requirement = read_requirement(request, path, root, entry, fields)?;
        if let Some(&earlier) = by_key.get(entry.key.as_str()) {
            let earlier = &dependencies[earlier];
            let message = match (&earlier.requirement, &requirement) {
                (
                    Requirement::Registry { version: first, .. },
                    Requirement::Registry {
                        version: second, ..
                    },
                ) if first.major != second.major => (
                    "two-majors-in-one-importer",
                    format!(
                        "`{}` is required at majors {} and {}: a package names a dependency once, and each major is a different package",
                        entry.key, first.major, second.major
                    ),
                ),
                _ => (
                    PACKAGE_FILE_CODES.duplicate,
                    format!("`{}` is set twice in [dependencies]", entry.key),
                ),
            };
            return Err(refuse(
                message.0,
                path,
                Some(entry.pos),
                format_args!("{}", message.1),
            ));
        }
        if entry.key == package {
            return Err(refuse(
                "self-dependency",
                path,
                Some(entry.pos),
                format_args!("`{package}` depends on itself"),
            ));
        }
        let reading = confusable_key(&entry.key);
        if let Some(&other) = by_reading.get(&reading) {
            return Err(refuse(
                "confusable-name",
                path,
                Some(entry.pos),
                format_args!(
                    "`{}` reads like `{}`: one of them needs another name",
                    entry.key, dependencies[other].key
                ),
            ));
        }
        by_key.insert(&entry.key, dependencies.len());
        by_reading.insert(reading, dependencies.len());
        dependencies.push(Dependency {
            key: entry.key.clone(),
            pos: entry.pos,
            requirement,
        });
    }
    Ok(dependencies)
}

fn read_requirement(
    request: &CompilerRequest,
    path: &str,
    root: bool,
    entry: &Entry,
    fields: &[Entry],
) -> Result<Requirement, CompilerError> {
    let table = format!("the `{}` dependency", entry.key);
    let reader = Fields::new(
        request,
        path,
        PACKAGE_FILE_CODES,
        &table,
        entry.value_pos,
        fields,
        &["version", "registry", "path", "targets"],
    )?;
    if let Some((relative, at)) = reader.string("path")? {
        if !root {
            return Err(refuse(
                "path-dependency-not-root",
                path,
                Some(entry.pos),
                format_args!(
                    "`{}` is a path dependency: only the root package may name one, so publish it to a registry",
                    entry.key
                ),
            ));
        }
        if relative.is_empty() {
            return Err(reader.invalid(at, format_args!("`path` is empty")));
        }
        if fields.len() != 1 {
            return Err(reader.invalid(
                entry.value_pos,
                format_args!("a path dependency holds `path` and nothing else"),
            ));
        }
        return Ok(Requirement::Path(relative.to_string()));
    }
    let (version, at) = reader.require_string("version")?;
    let version = Version::parse(version).ok_or_else(|| {
        reader.invalid(
            at,
            format_args!("`{version}` is not a version: write `major.minor.patch`"),
        )
    })?;
    let registry = match reader.string("registry")? {
        Some((name, at)) => {
            check_identifier(path, name, at, "registry name")?;
            name.to_string()
        }
        None => DEFAULT_REGISTRY.to_string(),
    };
    let mut targets = Vec::new();
    for (text, at) in reader.strings("targets")?.unwrap_or_default() {
        let target = Target::parse(text).ok_or_else(|| {
            reader.invalid(
                at,
                format_args!(
                    "`{text}` is not a target: the vocabulary is `windows`, `linux` and `macos`"
                ),
            )
        })?;
        if targets.contains(&target) {
            return Err(reader.invalid(at, format_args!("`{text}` is listed twice")));
        }
        targets.push(target);
    }
    targets.sort_unstable();
    Ok(Requirement::Registry {
        version,
        registry,
        targets,
    })
}

fn read_registries(
    request: &CompilerRequest,
    path: &str,
    at: Pos,
    entries: &[Entry],
) -> Result<Vec<Registry>, CompilerError> {
    let table = Fields::new(
        request,
        path,
        PACKAGE_FILE_CODES,
        "[registries]",
        at,
        entries,
        &entries
            .iter()
            .map(|entry| entry.key.as_str())
            .collect::<Vec<_>>(),
    )?;
    let mut registries = Vec::with_capacity(entries.len());
    for entry in entries {
        request.work(1)?;
        check_identifier(path, &entry.key, entry.pos, "registry name")?;
        let Some((fields, pos)) = table.inline(&entry.key)? else {
            continue;
        };
        let label = format!("the `{}` registry", entry.key);
        let reader = Fields::new(
            request,
            path,
            PACKAGE_FILE_CODES,
            &label,
            pos,
            fields,
            &["path", "key"],
        )?;
        let (location, at) = reader.require_string("path")?;
        if location.is_empty() {
            return Err(reader.invalid(at, format_args!("`path` is empty")));
        }
        let key = match reader.string("key")? {
            Some((key, at)) if !sign::is_key(key) => {
                return Err(reader.invalid(
                    at,
                    format_args!(
                        "`{key}` is not a key: write `ed25519:` and the base64 of 32 bytes"
                    ),
                ));
            }
            key => key.map(|(key, _)| key.to_string()),
        };
        registries.push(Registry {
            name: entry.key.clone(),
            path: location.to_string(),
            key,
        });
    }
    Ok(registries)
}
