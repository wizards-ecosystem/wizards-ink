use std::process::ExitCode;

#[cfg(not(target_family = "wasm"))]
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct InstallFile {
    path: std::path::PathBuf,
    source: String,
    original: Option<Vec<u8>>,
}

#[cfg(target_family = "wasm")]
fn main() -> ExitCode {
    eprintln!("file transactions require a native host");
    ExitCode::FAILURE
}

#[cfg(not(target_family = "wasm"))]
fn commit() -> Result<(), String> {
    use std::path::PathBuf;

    use serde::Deserialize;
    use wzi::transaction::{CommitChange, commit_changes};

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request {
        version: u32,
        changes: Option<Vec<Replacement>>,
        scaffold: Option<Scaffold>,
        installs: Option<Vec<InstallFile>>,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Replacement {
        path: PathBuf,
        original: String,
        source: String,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Scaffold {
        root: PathBuf,
        files: Vec<ScaffoldFile>,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct ScaffoldFile {
        path: PathBuf,
        source: String,
    }

    let mut args = std::env::args_os().skip(1);
    match (args.next(), args.next()) {
        (None, None) => {}
        (Some(name), None) if name == "cache" => return cache(),
        _ => return Err("expected one file transaction on stdin".to_string()),
    }
    let request: Request = serde_json::from_reader(std::io::stdin().lock())
        .map_err(|error| format!("invalid file transaction: {error}"))?;
    let version = request.version;
    if version != 1 {
        return Err(format!("unknown file transaction version {version}"));
    }
    let result = match (request.changes, request.scaffold, request.installs) {
        (None, Some(project), None) => {
            use wzi::transaction::scaffold::{self, File};
            let files: Vec<_> = project
                .files
                .into_iter()
                .map(|file| File {
                    path: file.path,
                    contents: file.source.into_bytes(),
                })
                .collect();
            scaffold::project(&project.root, &files)
        }
        (Some(replacements), None, None) => {
            let changes: Vec<_> = replacements
                .into_iter()
                .map(|change| CommitChange {
                    old_path: change.path.clone(),
                    new_path: change.path,
                    original: change.original.into_bytes(),
                    source: change.source.into_bytes(),
                })
                .collect();
            commit_changes(&changes)
        }
        (None, None, Some(files)) => return install_files(files),
        _ => return Err("expected exactly one transaction operation".to_string()),
    };
    result.map_err(|failure| format!("{}: {}", failure.code, failure.message))
}

#[cfg(not(target_family = "wasm"))]
fn cache() -> Result<(), String> {
    use std::io::{BufRead, Read};
    use wizc::compiler_control::{CompilerProfile, CompilerRequest};

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Header {
        root: std::path::PathBuf,
        tree: String,
        files: Vec<Entry>,
    }

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Entry {
        path: String,
        length: u64,
    }

    let profile = CompilerProfile::default();
    let mut input = std::io::stdin().lock();
    let mut header = Vec::new();
    (&mut input)
        .take(profile.limits().answer_bytes)
        .read_until(b'\n', &mut header)
        .map_err(|error| error.to_string())?;
    if header.last() != Some(&b'\n') {
        return Err("missing or oversized package header".to_string());
    }
    let request: Header = serde_json::from_slice(&header)
        .map_err(|error| format!("invalid package header: {error}"))?;
    let mut remaining = profile.limits().source_bytes;
    let mut files = Vec::with_capacity(request.files.len());
    for entry in request.files {
        remaining = remaining
            .checked_sub(entry.length)
            .ok_or("package exceeds the source byte limit")?;
        let mut bytes = Vec::new();
        (&mut input)
            .take(entry.length)
            .read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        if bytes.len() as u64 != entry.length {
            return Err(format!("incomplete package file: {}", entry.path));
        }
        files.push((entry.path, bytes));
    }
    if !input
        .fill_buf()
        .map_err(|error| error.to_string())?
        .is_empty()
    {
        return Err("extra bytes after the package".to_string());
    }
    wizc::package::cache_artifact(
        &CompilerRequest::new(profile),
        &request.root,
        &request.tree,
        &files,
    )
    .map_err(|error| error.to_string())
}

#[cfg(not(target_family = "wasm"))]
fn install_files(mut files: Vec<InstallFile>) -> Result<(), String> {
    use std::collections::HashSet;
    use wzi::transaction::{InstallChange, commit_installs};

    let mut destinations = HashSet::new();
    for file in &mut files {
        file.path = absolute_path(&file.path)?;
        if !destinations.insert(file.path.clone()) {
            return Err(format!(
                "cannot-write: {} is named twice",
                file.path.display()
            ));
        }
    }
    for file in &files {
        ensure_parent(&file.path, false)?;
    }
    for file in &files {
        match (
            std::fs::symlink_metadata(&file.path),
            file.original.as_deref(),
        ) {
            (Ok(metadata), Some(expected))
                if metadata.is_file() && !metadata.file_type().is_symlink() =>
            {
                let current = std::fs::read(&file.path)
                    .map_err(|error| format!("cannot-write: {}: {error}", file.path.display()))?;
                if current != expected {
                    return Err(format!(
                        "cannot-write: {} changed since it was read",
                        file.path.display()
                    ));
                }
            }
            (Err(error), None) if error.kind() == std::io::ErrorKind::NotFound => {}
            (Ok(_), None) => {
                return Err(format!(
                    "cannot-write: {} changed since it was read",
                    file.path.display()
                ));
            }
            (Ok(_), Some(_)) => {
                return Err(format!(
                    "cannot-write: {} is not a regular file (a link is not followed)",
                    file.path.display()
                ));
            }
            (Err(error), Some(_)) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(format!(
                    "cannot-write: {} changed since it was read",
                    file.path.display()
                ));
            }
            (Err(error), _) => {
                return Err(format!("cannot-write: {}: {error}", file.path.display()));
            }
        }
    }
    for file in &files {
        ensure_parent(&file.path, true)?;
    }
    let changes: Vec<_> = files
        .into_iter()
        .map(|file| InstallChange {
            path: file.path,
            original: file.original,
            source: file.source.into_bytes(),
        })
        .collect();
    commit_installs(&changes).map_err(|failure| format!("{}: {}", failure.code, failure.message))
}

#[cfg(not(target_family = "wasm"))]
fn absolute_path(path: &std::path::Path) -> Result<std::path::PathBuf, String> {
    use std::path::Component;

    let source = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|error| format!("cannot-write: current directory: {error}"))?
            .join(path)
    };
    let mut absolute = std::path::PathBuf::new();
    for part in source.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(format!(
                    "cannot-write: {} contains parent traversal",
                    path.display()
                ));
            }
            _ => absolute.push(part.as_os_str()),
        }
    }
    if !absolute.is_absolute() {
        return Err(format!(
            "cannot-write: {} is not an absolute path",
            path.display()
        ));
    }
    Ok(absolute)
}

#[cfg(not(target_family = "wasm"))]
fn ensure_parent(path: &std::path::Path, create: bool) -> Result<(), String> {
    use std::path::Component;

    let parent = absolute_path(path.parent().unwrap_or(std::path::Path::new(".")))?;
    let mut part_path = std::path::PathBuf::new();
    for part in parent.components() {
        part_path.push(part.as_os_str());
        if matches!(part, Component::Prefix(_)) {
            continue;
        }
        match std::fs::symlink_metadata(&part_path) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            Ok(_) => {
                return Err(format!(
                    "cannot-write: {} is not a directory, and a link is not followed",
                    part_path.display()
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && create => {
                std::fs::create_dir(&part_path)
                    .map_err(|error| format!("cannot-write: {}: {error}", part_path.display()))?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!("cannot-write: {}: {error}", part_path.display()));
            }
        }
    }
    Ok(())
}

#[cfg(not(target_family = "wasm"))]
fn main() -> ExitCode {
    match commit() {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}
