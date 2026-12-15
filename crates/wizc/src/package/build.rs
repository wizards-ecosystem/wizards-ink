use std::collections::HashSet;

use crate::compiler_control::{CompilerError, CompilerRequest};

use super::PACKAGE_FILE;
use super::fields::{Fields, PACKAGE_FILE_CODES};
use super::file::Section;
use super::schema::Dependency;
use wizir::toml::{Pos, Value};

#[cfg(not(target_family = "wasm"))]
mod inputs;
#[cfg(not(target_family = "wasm"))]
mod step;
#[cfg(not(target_family = "wasm"))]
mod trust;
#[cfg(not(target_family = "wasm"))]
pub(super) use trust::{Trusted, check_plugins, trust, undeclared_trust, verify_trust};

#[cfg(not(target_family = "wasm"))]
pub fn run_image_plugin(
    request: &CompilerRequest,
    program: &wizir::code::Program,
    step: &BuildStep,
    declaration: &PluginDecl,
    inputs: Vec<(String, Vec<u8>)>,
) -> Result<Vec<(String, Vec<u8>)>, CompilerError> {
    if declaration.tools.len() > MAX_LIST
        || declaration.environment.len() > MAX_LIST
        || !declaration.tools.iter().all(|name| is_tool(name))
        || !declaration.environment.iter().all(|name| is_variable(name))
        || step.outputs.is_empty()
        || step.outputs.len() > MAX_LIST
    {
        return Err(super::refuse(
            "invalid-plugin-request",
            &step.name,
            None,
            format_args!("invalid output list, tool or environment declaration"),
        ));
    }
    if inputs.len() > 4096 {
        return Err(super::refuse(
            "invalid-input",
            &step.name,
            None,
            format_args!("a build stage holds at most 4096 input files"),
        ));
    }
    let mut bytes = 0usize;
    let mut seen = HashSet::new();
    for (path, content) in &inputs {
        if let Some(why) = path_problem(path, false) {
            return Err(super::refuse(
                "invalid-input",
                path,
                None,
                format_args!("{why}"),
            ));
        }
        if !seen.insert(path) {
            return Err(super::refuse(
                "invalid-input",
                path,
                None,
                format_args!("the input appears twice"),
            ));
        }
        bytes = bytes.checked_add(content.len()).ok_or_else(|| {
            super::refuse(
                "invalid-input",
                path,
                None,
                format_args!("the input set exceeds the build stage limit"),
            )
        })?;
    }
    if bytes > 64 << 20 {
        return Err(super::refuse(
            "invalid-input",
            &step.name,
            None,
            format_args!("the input set exceeds the build stage limit"),
        ));
    }
    let mut outputs = HashSet::new();
    for output in &step.outputs {
        if let Some(why) = path_problem(output, false) {
            return Err(super::refuse(
                "invalid-output",
                output,
                None,
                format_args!("{why}"),
            ));
        }
        if !outputs.insert(output) {
            return Err(super::refuse(
                "duplicate-output",
                output,
                None,
                format_args!("the output appears twice"),
            ));
        }
    }
    let project = super::store::Project::ambient(std::path::Path::new("."))?;
    step::run_image(request, &project, step, declaration, program, &inputs)
}

#[cfg(not(target_family = "wasm"))]
pub fn executable_digests(
    request: &CompilerRequest,
    names: &[String],
) -> Result<Vec<String>, CompilerError> {
    if names.len() > MAX_LIST * MAX_LIST {
        return Err(super::refuse(
            "invalid-tool",
            "tools",
            None,
            format_args!("the build names too many tools"),
        ));
    }
    for name in names {
        if !is_tool(name) {
            return Err(super::refuse(
                "invalid-tool",
                name,
                None,
                format_args!("write a bare executable name"),
            ));
        }
    }
    inputs::tools(request, names)
}

pub(super) const PLUGIN_ENTRY: &str = "main";
const MAX_LIST: usize = 64;
const MAX_NAME_BYTES: usize = 64;

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct BuildStep {
    pub name: String,
    pub plugin: String,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    /// Native libraries the outputs hold, as `(name, output path)`, sorted by name.
    pub libraries: Vec<(String, String)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Determinism {
    Reproducible,
    ToolDependent,
}

impl Determinism {
    fn name(self) -> &'static str {
        match self {
            Self::Reproducible => "reproducible",
            Self::ToolDependent => "tool_dependent",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PluginDecl {
    pub environment: Vec<String>,
    pub tools: Vec<String>,
    pub network: bool,
    pub native_compiler: bool,
    pub determinism: Determinism,
}

impl PluginDecl {
    /// The `--allow` grants the declaration implies; every file grant is bound to the staging directory.
    pub fn grants(&self) -> Vec<String> {
        let mut grants = vec!["fs.read:.".to_string(), "fs.write:.".to_string()];
        if !self.environment.is_empty() {
            grants.push(format!("env:{}", self.environment.join(",")));
        }
        grants.extend(self.tools.iter().map(|tool| format!("process:{tool}")));
        if self.network {
            grants.push("net".to_string());
        }
        grants
    }

    /// The plugin's row in the lock's build-step fact, one item per thing it declares.
    pub fn facts(&self) -> Vec<String> {
        let mut facts = vec![
            format!("entry:{PLUGIN_ENTRY}"),
            format!("determinism:{}", self.determinism.name()),
        ];
        facts.extend(self.environment.iter().map(|name| format!("env:{name}")));
        facts.extend(self.tools.iter().map(|name| format!("tool:{name}")));
        if self.network {
            facts.push("network".to_string());
        }
        if self.native_compiler {
            facts.push("native_compiler".to_string());
        }
        facts.sort();
        facts
    }
}

pub(super) fn path_problem(path: &str, glob: bool) -> Option<String> {
    if path.is_empty() || path.len() > 512 {
        return Some("it is empty or longer than 512 bytes".to_string());
    }
    let parts: Vec<&str> = path.split('/').collect();
    for (at, part) in parts.iter().enumerate() {
        if matches!(*part, "" | "." | "..") {
            return Some(format!(
                "`{part}` is not a name; write a relative path of names"
            ));
        }
        if part.contains('*') && !(glob && at + 1 == parts.len()) {
            return Some("`*` is allowed only in the last name of an input pattern".to_string());
        }
        if let Err(why) = super::digest::portable(&part.replace('*', "x")) {
            return Some(format!("`{part}`: {why}"));
        }
    }
    if parts[0].eq_ignore_ascii_case(".wzi") {
        return Some("`.wzi` belongs to the toolchain".to_string());
    }
    None
}

/// A `*` in a pattern's name matches any run of characters of that name.
fn name_matches(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*');
    let Some(first) = parts.next() else {
        return false;
    };
    let Some(mut rest) = name.strip_prefix(first) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else {
        return rest.is_empty();
    };
    for part in parts {
        let Some(at) = rest.find(part) else {
            return false;
        };
        rest = &rest[at + part.len()..];
    }
    rest.ends_with(last)
}

/// Whether the input pattern `pattern` names the project-relative `path`.
fn names(pattern: &str, path: &str) -> bool {
    let (directory, name) = pattern.rsplit_once('/').unwrap_or(("", pattern));
    let (held, file) = path.rsplit_once('/').unwrap_or(("", path));
    directory == held && name_matches(name, file)
}

fn list<'doc>(
    fields: &Fields<'doc>,
    key: &str,
    required: bool,
) -> Result<Vec<(&'doc str, Pos)>, CompilerError> {
    match fields.strings(key)? {
        Some(items) if items.len() <= MAX_LIST => Ok(items),
        Some(_) => Err(fields.limit(
            None,
            format_args!("`{key}` names at most {MAX_LIST} entries"),
        )),
        None if required => Err(fields.missing(key)),
        None => Ok(Vec::new()),
    }
}

pub(super) fn read_step(
    request: &CompilerRequest,
    path: &str,
    name: &str,
    section: &Section,
    dependencies: &[Dependency],
) -> Result<BuildStep, CompilerError> {
    let table = format!("[build.{name}]");
    let fields = Fields::new(
        request,
        path,
        PACKAGE_FILE_CODES,
        &table,
        section.pos,
        &section.entries,
        &["plugin", "inputs", "outputs", "libraries"],
    )?;
    let (plugin, at) = fields.require_string("plugin")?;
    if !dependencies.iter().any(|held| held.key == plugin) {
        return Err(fields.invalid(
            at,
            format_args!(
                "`{plugin}` is not in `[dependencies]`: a step names a dependency that is a plugin"
            ),
        ));
    }
    let paths = |key: &str, glob: bool| -> Result<Vec<String>, CompilerError> {
        let items = list(&fields, key, true)?;
        if items.is_empty() {
            return Err(fields.invalid(section.pos, format_args!("`{key}` names no path")));
        }
        let mut seen = HashSet::new();
        let mut out = Vec::with_capacity(items.len());
        for (path, at) in items {
            request.work(1 + path.len() as u64 / 16)?;
            if let Some(why) = path_problem(path, glob) {
                return Err(fields.invalid(at, format_args!("`{path}` is not a {key} path: {why}")));
            }
            if !seen.insert(path) {
                return Err(fields.invalid(at, format_args!("`{path}` is listed twice")));
            }
            out.push(path.to_string());
        }
        out.sort();
        Ok(out)
    };
    let inputs = paths("inputs", true)?;
    let outputs = paths("outputs", false)?;
    if let Some(shared) = outputs
        .iter()
        .find(|output| inputs.iter().any(|input| names(input, output)))
    {
        return Err(fields.invalid(
            section.pos,
            format_args!("`{shared}` is both an input and an output"),
        ));
    }
    if let Some(guarded) = outputs.iter().find(|output| {
        output.eq_ignore_ascii_case(PACKAGE_FILE) || output.eq_ignore_ascii_case(super::LOCK_FILE)
    }) {
        return Err(fields.invalid(
            section.pos,
            format_args!("`{guarded}` is written by the toolchain, not by a plugin"),
        ));
    }
    let libraries = libraries(request, &fields, &outputs)?;
    Ok(BuildStep {
        name: name.to_string(),
        plugin: plugin.to_string(),
        inputs,
        outputs,
        libraries,
    })
}

/// `libraries = { libzstd = "native/libzstd.so" }`: each name is a library a binding loads, and each path one of the step's outputs.
fn libraries(
    request: &CompilerRequest,
    fields: &Fields<'_>,
    outputs: &[String],
) -> Result<Vec<(String, String)>, CompilerError> {
    let Some((entries, at)) = fields.inline("libraries")? else {
        return Ok(Vec::new());
    };
    if entries.len() > MAX_LIST {
        return Err(fields.limit(
            Some(at),
            format_args!("`libraries` names at most {MAX_LIST} libraries"),
        ));
    }
    let mut out: Vec<(String, String)> = Vec::with_capacity(entries.len());
    for entry in entries {
        request.work(1)?;
        let Value::Str(path) = &entry.value else {
            return Err(fields.invalid(
                entry.value_pos,
                format_args!("`{}` in `libraries` is a path string", entry.key),
            ));
        };
        if !is_library(&entry.key) {
            return Err(fields.invalid(
                entry.pos,
                format_args!(
                    "`{}` is not a library name: write letters, digits, `_`, `-` or `.`",
                    entry.key
                ),
            ));
        }
        if !outputs.contains(path) {
            return Err(fields.invalid(
                entry.value_pos,
                format_args!("`{path}` is not one of the step's `outputs`"),
            ));
        }
        if out
            .iter()
            .any(|(name, held)| *name == entry.key || held == path)
        {
            return Err(fields.invalid(
                entry.value_pos,
                format_args!("`{}` or `{path}` is named twice in `libraries`", entry.key),
            ));
        }
        out.push((entry.key.clone(), path.clone()));
    }
    out.sort();
    Ok(out)
}

fn is_library(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && name
            .chars()
            .all(|c| c == '_' || c == '-' || c == '.' || c.is_ascii_alphanumeric())
}

pub(super) fn read_plugin(
    request: &CompilerRequest,
    path: &str,
    section: &Section,
) -> Result<PluginDecl, CompilerError> {
    let fields = Fields::new(
        request,
        path,
        PACKAGE_FILE_CODES,
        "[plugin]",
        section.pos,
        &section.entries,
        &[
            "entry",
            "reads",
            "writes",
            "environment",
            "tools",
            "network",
            "native_compiler",
            "determinism",
        ],
    )?;
    let fixed = |key: &str, wanted: &str| -> Result<(), CompilerError> {
        let (value, at) = fields.require_string(key)?;
        if value == wanted {
            Ok(())
        } else {
            Err(fields.invalid(
                at,
                format_args!(
                    "`{key}` is `\"{wanted}\"`: a plugin {}",
                    match key {
                        "entry" => "runs the `main` module of its `src/`",
                        "reads" => "reads only the inputs its step declares",
                        _ => "writes only the outputs its step declares",
                    }
                ),
            ))
        }
    };
    fixed("entry", PLUGIN_ENTRY)?;
    fixed("reads", "inputs")?;
    fixed("writes", "outputs")?;
    let (determinism, at) = fields.require_string("determinism")?;
    let determinism = match determinism {
        "reproducible" => Determinism::Reproducible,
        "tool_dependent" => Determinism::ToolDependent,
        other => {
            return Err(fields.invalid(
                at,
                format_args!(
                    "`{other}` is not a determinism class: write `reproducible` or `tool_dependent`"
                ),
            ));
        }
    };
    let names =
        |key: &str, valid: fn(&str) -> bool, what: &str| -> Result<Vec<String>, CompilerError> {
            let mut out: Vec<String> = Vec::new();
            for (name, at) in list(&fields, key, false)? {
                request.work(1)?;
                if !valid(name) {
                    return Err(fields.invalid(at, format_args!("`{name}` is not {what}")));
                }
                if out.iter().any(|held| held == name) {
                    return Err(fields.invalid(at, format_args!("`{name}` is listed twice")));
                }
                out.push(name.to_string());
            }
            out.sort();
            Ok(out)
        };
    let environment = names("environment", is_variable, "an environment variable name")?;
    let tools = names("tools", is_tool, "a bare executable name")?;
    Ok(PluginDecl {
        environment,
        tools,
        network: fields.bool("network")?.unwrap_or(false),
        native_compiler: fields.bool("native_compiler")?.unwrap_or(false),
        determinism,
    })
}

fn is_variable(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first == '_' || first.is_ascii_alphabetic())
        && chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
        && name.len() <= MAX_NAME_BYTES
}

fn is_tool(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c == '_' || c == '-' || c == '.' || c.is_ascii_alphanumeric())
}
