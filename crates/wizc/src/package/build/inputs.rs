use std::fmt::Write as _;
use std::path::Path;

use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::sha256::sha256_hex;

use super::super::refuse;
use super::super::store::{self, Files, Project};
use super::BuildStep;

/// The files the step's input patterns name, by project-relative path, sorted; a pattern that names none is `missing-input`.
pub(super) fn gather(
    request: &CompilerRequest,
    project: &Project,
    step: &BuildStep,
) -> Result<Files, CompilerError> {
    let mut files: Files = Vec::new();
    let mut bytes = 0usize;
    for pattern in &step.inputs {
        request.poll()?;
        let (directory, name) = pattern.rsplit_once('/').unwrap_or(("", pattern));
        let opened = if directory.is_empty() {
            project.dir.try_clone()
        } else {
            project.dir.open_dir(directory)
        };
        let mut found = 0;
        if let Ok(dir) = opened {
            let entries = dir
                .entries()
                .map_err(|error| store::unreadable(Path::new(directory), &error))?;
            for entry in entries {
                request.work(1)?;
                let entry =
                    entry.map_err(|error| store::unreadable(Path::new(directory), &error))?;
                let Ok(file) = entry.file_name().into_string() else {
                    continue;
                };
                if !super::name_matches(name, &file) {
                    continue;
                }
                let path = if directory.is_empty() {
                    file.clone()
                } else {
                    format!("{directory}/{file}")
                };
                let kind = entry
                    .file_type()
                    .map_err(|error| store::unreadable(Path::new(&path), &error))?;
                if !kind.is_file() {
                    return Err(refuse(
                        "invalid-input",
                        &path,
                        None,
                        format_args!(
                            "step `{}` names `{path}` as an input, which is not a regular file",
                            step.name
                        ),
                    ));
                }
                found += 1;
                if files.iter().any(|(held, _)| *held == path) {
                    continue;
                }
                let content = store::read_bounded(&dir, &file, files.len(), bytes, &path)?;
                bytes += content.len();
                request.work(content.len() as u64 / 64 + 1)?;
                files.push((path, content));
            }
        }
        if found == 0 {
            return Err(refuse(
                "missing-input",
                &step.name,
                None,
                format_args!(
                    "step `{}` names `{pattern}` as an input and no file matches it",
                    step.name
                ),
            ));
        }
    }
    files.sort_by(|left, right| left.0.as_bytes().cmp(right.0.as_bytes()));
    Ok(files)
}

/// The sha256 of each declared tool as `process.spawn` resolves it now, as `name:sha256`, sorted.
pub(super) fn tools(
    request: &CompilerRequest,
    names: &[String],
) -> Result<Vec<String>, CompilerError> {
    use std::io::Read as _;
    const MAX_TOOL_BYTES: u64 = 256 << 20;
    let mut pinned = Vec::with_capacity(names.len());
    for name in names {
        request.poll()?;
        let found = crate::runtime::host::resolve_executable(name, None).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                refuse(
                    "tool-not-found",
                    name,
                    None,
                    format_args!(
                        "the plugin declares the tool `{name}` and no `PATH` directory holds it"
                    ),
                )
            } else {
                refuse(
                    "tool-not-found",
                    name,
                    None,
                    format_args!(
                        "the plugin declares the tool `{name}`, which cannot run: {}",
                        crate::diagnostics::io_reason(&error)
                    ),
                )
            }
        })?;
        let mut content = Vec::new();
        std::fs::File::open(&found)
            .and_then(|file| file.take(MAX_TOOL_BYTES + 1).read_to_end(&mut content))
            .map_err(|error| store::unreadable(&found, &error))?;
        if content.len() as u64 > MAX_TOOL_BYTES {
            return Err(refuse(
                "tool-too-large",
                name,
                None,
                format_args!(
                    "the tool `{name}` is larger than the {MAX_TOOL_BYTES} bytes a build pins"
                ),
            ));
        }
        request.work(content.len() as u64 / 64 + 1)?;
        pinned.push(format!("{name}:{}", sha256_hex(&content)));
    }
    pinned.sort();
    Ok(pinned)
}

/// The values of the declared environment variables now, `name=value` or `name` when unset.
pub(super) fn environment(names: &[String]) -> Vec<String> {
    names
        .iter()
        .map(|name| match std::env::var(name) {
            Ok(value) => format!("{name}={value}"),
            Err(_) => name.clone(),
        })
        .collect()
}

pub(super) struct Key<'parts> {
    pub plugin: &'parts str,
    pub inputs: &'parts str,
    pub tools: &'parts [String],
    pub environment: &'parts [String],
    pub outputs: &'parts [String],
    pub toolchain: &'parts str,
}

/// The cache key of a verified output set: everything the plugin's run can depend on.
pub(super) fn key(parts: &Key<'_>) -> String {
    let mut text = format!(
        "wizzy.build-v1\nplugin {}\ninputs {}\ntoolchain {}\n",
        parts.plugin, parts.inputs, parts.toolchain
    );
    for (label, items) in [
        ("tool", parts.tools),
        ("env", parts.environment),
        ("output", parts.outputs),
    ] {
        for item in items {
            let _ = writeln!(text, "{label} {}", sha256_hex(item.as_bytes()));
        }
    }
    sha256_hex(text.as_bytes())
}
