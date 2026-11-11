use std::fmt::Write as _;
use std::path::Path;

use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::sha256::sha256_hex;

use super::super::refuse;
use super::super::store::{self, Files, Project};
use super::BuildStep;

/// A `*` in a pattern's name matches any run of characters of that name.
fn matches(pattern: &str, name: &str) -> bool {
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
                if !matches(name, &file) {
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

/// The sha256 of each declared tool as the host's `PATH` resolves it now, as `name:sha256`, sorted.
pub(super) fn tools(
    request: &CompilerRequest,
    names: &[String],
) -> Result<Vec<String>, CompilerError> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut pinned = Vec::with_capacity(names.len());
    for name in names {
        request.poll()?;
        let found = std::env::split_paths(&path)
            .flat_map(|directory| [directory.join(name), directory.join(format!("{name}.exe"))])
            .find(|candidate| candidate.is_file())
            .ok_or_else(|| {
                refuse(
                    "tool-not-found",
                    name,
                    None,
                    format_args!(
                        "the plugin declares the tool `{name}` and no `PATH` directory holds it"
                    ),
                )
            })?;
        let content = std::fs::read(&found).map_err(|error| store::unreadable(&found, &error))?;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn keyed(parts: [&str; 3], lists: [&[&str]; 3], toolchain: &str) -> String {
        let own = |items: &[&str]| items.iter().map(ToString::to_string).collect::<Vec<_>>();
        let (tools, environment, outputs) = (own(lists[0]), own(lists[1]), own(lists[2]));
        key(&Key {
            plugin: parts[0],
            inputs: parts[1],
            tools: &tools,
            environment: &environment,
            outputs: &outputs,
            toolchain,
        })
    }

    #[test]
    fn the_key_moves_with_each_thing_a_run_depends_on() {
        let lists: [&[&str]; 3] = [&["protoc:aa"], &["HOME=/a"], &["records.wzi"]];
        let same = keyed(["p", "i", ""], lists, "1");
        assert_eq!(same, keyed(["p", "i", ""], lists, "1"));
        let changed = [
            keyed(["q", "i", ""], lists, "1"),
            keyed(["p", "j", ""], lists, "1"),
            keyed(["p", "i", ""], [&["protoc:bb"], lists[1], lists[2]], "1"),
            keyed(["p", "i", ""], [lists[0], &["HOME=/b"], lists[2]], "1"),
            keyed(["p", "i", ""], [lists[0], lists[1], &["other.wzi"]], "1"),
            keyed(["p", "i", ""], lists, "2"),
        ];
        for (at, key) in changed.iter().enumerate() {
            assert_ne!(*key, same, "{at}");
            assert!(changed[..at].iter().all(|earlier| earlier != key), "{at}");
        }
    }

    #[test]
    fn a_star_matches_within_one_name() {
        assert!(matches("*.json", "orders.json"));
        assert!(matches("a*c*e", "abcde"));
        assert!(matches("exact.json", "exact.json"));
        assert!(!matches("*.json", "orders.txt"));
        assert!(!matches("exact.json", "inexact.json"));
        assert!(!matches("a*b", "a"));
    }
}
