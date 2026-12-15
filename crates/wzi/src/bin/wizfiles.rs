use std::process::ExitCode;

#[cfg(target_family = "wasm")]
fn main() -> ExitCode {
    eprintln!("file transactions require a native host");
    ExitCode::FAILURE
}

#[cfg(not(target_family = "wasm"))]
fn run() -> Result<(), String> {
    use std::path::PathBuf;

    use serde::Deserialize;
    use wzi::transaction::{CommitChange, commit_changes};

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request {
        version: u32,
        changes: Option<Vec<Replacement>>,
        scaffold: Option<Scaffold>,
        publish: Option<Publication>,
        copy: Option<TreeCopy>,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct TreeCopy {
        from: PathBuf,
        root: PathBuf,
        changes: std::collections::BTreeMap<String, Option<String>>,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Publication {
        path: PathBuf,
        source: String,
        expected: Option<String>,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Replacement {
        path: PathBuf,
        destination: Option<PathBuf>,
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
        (Some(name), Some(directory)) if name == "canonical" && args.next().is_none() => {
            let path = std::path::Path::new(&directory);
            let reply = match wzi::transaction::scaffold::canonical_directory(path) {
                Ok(resolved) => match resolved.to_str() {
                    Some(path) => serde_json::json!({ "path": path }),
                    None => serde_json::json!({ "error": "the directory name is not UTF-8" }),
                },
                Err(error) => {
                    serde_json::json!({ "error": wizexec::io::io_reason(&error).to_string() })
                }
            };
            return serde_json::to_writer(std::io::stdout().lock(), &reply)
                .map_err(|error| error.to_string());
        }
        (Some(name), None) if name == "input" => {
            return input().map_err(|error| format!("cannot forward standard input: {error}"));
        }
        (Some(name), None) if name == "terminal" => {
            use std::io::{IsTerminal, Write};

            let terminal = std::io::stdin().is_terminal();
            return std::io::stdout()
                .write_all(&[u8::from(terminal)])
                .map_err(|error| format!("cannot report the input mode: {error}"));
        }
        (Some(name), None) if name == "cache" => return cache(),
        (Some(name), None) if name == "resolve" => return resolve(),
        (Some(name), None) if name == "install" => return install(),
        (Some(name), None) if name == "registry" => {
            return wzi::transaction::registry::transact(
                std::io::stdin().lock(),
                std::io::stdout().lock(),
            );
        }
        _ => return Err("expected one file transaction on stdin".to_string()),
    }
    let request: Request = serde_json::from_reader(std::io::stdin().lock())
        .map_err(|error| format!("invalid file transaction: {error}"))?;
    let version = request.version;
    if version != 1 {
        return Err(format!("unknown file transaction version {version}"));
    }
    let result = match (
        request.changes,
        request.scaffold,
        request.publish,
        request.copy,
    ) {
        (None, None, None, Some(tree)) => {
            wzi::transaction::scaffold::copy(&tree.from, &tree.root, &tree.changes)
        }
        (None, Some(project), None, None) => {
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
        (Some(replacements), None, None, None) => {
            let changes: Vec<_> = replacements
                .into_iter()
                .map(|change| CommitChange {
                    old_path: change.path.clone(),
                    new_path: change.destination.unwrap_or(change.path),
                    original: change.original.into_bytes(),
                    source: change.source.into_bytes(),
                })
                .collect();
            commit_changes(&changes)
        }
        (None, None, Some(file), None) => wzi::transaction::publish(
            &file.path,
            file.source.as_bytes(),
            file.expected.as_deref().map(str::as_bytes),
        ),
        _ => return Err("expected exactly one transaction operation".to_string()),
    };
    report(result)
}

#[cfg(not(target_family = "wasm"))]
fn resolve() -> Result<(), String> {
    use std::path::Path;
    use wizexec::io::{fs_reason, identity::file_key};

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Name {
        path: String,
        follow: bool,
    }

    fn target(name: &Name) -> std::io::Result<String> {
        let path = Path::new(&name.path);
        let resolved = if name.follow {
            std::fs::canonicalize(path)?
        } else {
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            let leaf = path.file_name().ok_or(std::io::ErrorKind::InvalidInput)?;
            let resolved = std::fs::canonicalize(parent)?.join(leaf);
            if !std::fs::symlink_metadata(&resolved)?.is_file() {
                return Err(std::io::ErrorKind::InvalidInput.into());
            }
            resolved
        };
        resolved
            .into_os_string()
            .into_string()
            .map_err(|_| std::io::ErrorKind::InvalidData.into())
    }

    let names: Vec<Name> = serde_json::from_reader(std::io::stdin().lock())
        .map_err(|error| format!("invalid file names: {error}"))?;
    let results: Vec<_> = names
        .into_iter()
        .map(|name| {
            let key = file_key(&name.path);
            match target(&name) {
                Ok(path) => {
                    serde_json::json!({"key": key, "file": {"key": file_key(&path), "path": path}})
                }
                Err(error) => {
                    serde_json::json!({"key": key, "error": fs_reason(&error).to_string()})
                }
            }
        })
        .collect();
    serde_json::to_writer(std::io::stdout().lock(), &results).map_err(|error| error.to_string())
}

#[cfg(not(target_family = "wasm"))]
fn report(result: Result<(), wzi::transaction::Failure>) -> Result<(), String> {
    if let Err(failure) = result {
        let reply = serde_json::json!({ "code": failure.code, "message": failure.message });
        serde_json::to_writer(std::io::stdout().lock(), &reply)
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[cfg(not(target_family = "wasm"))]
fn input() -> std::io::Result<()> {
    use std::io::Write;

    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let mut size = 0;
        let end = loop {
            match read_input(&mut input, &mut buffer[size..], size == 0) {
                Ok(Some(0)) => break Some(Ok(())),
                Ok(Some(read)) => size += read,
                Ok(None) => break None,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => break Some(Err(error)),
            }
            if size == buffer.len() {
                break None;
            }
        };
        if size > 0 {
            output.write_all(&(size as u32).to_le_bytes())?;
            output.write_all(&buffer[..size])?;
            output.flush()?;
        }
        if let Some(result) = end {
            result?;
            output.write_all(&0u32.to_le_bytes())?;
            return output.flush();
        }
    }
}

#[cfg(unix)]
fn read_input(
    input: &mut std::io::StdinLock<'_>,
    buffer: &mut [u8],
    wait: bool,
) -> std::io::Result<Option<usize>> {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};

    if !wait {
        let mut watched = [PollFd::new(input, PollFlags::IN)];
        if poll(&mut watched, Some(&Timespec::default()))? == 0 {
            return Ok(None);
        }
    }
    Ok(Some(rustix::io::read(input, buffer)?))
}

#[cfg(not(any(unix, target_family = "wasm")))]
fn read_input(
    input: &mut std::io::StdinLock<'_>,
    buffer: &mut [u8],
    wait: bool,
) -> std::io::Result<Option<usize>> {
    use std::io::Read;

    wait.then(|| input.read(buffer)).transpose()
}

#[cfg(not(target_family = "wasm"))]
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Payload {
    path: String,
    length: u64,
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
        files: Vec<Payload>,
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
        let bytes = read_payload(&mut input, entry.length)?;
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
fn install() -> Result<(), String> {
    use std::io::{BufRead, Read};
    use wzi::transaction::{InstallChange, InstallInput, commit_installs_with_inputs};

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Header {
        files: Vec<Entry>,
        #[serde(default)]
        inputs: Vec<Payload>,
    }

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Entry {
        path: std::path::PathBuf,
        source_length: u64,
        original_length: Option<u64>,
    }

    let profile = wizc::compiler_control::CompilerProfile::default();
    let mut input = std::io::stdin().lock();
    let mut header = Vec::new();
    (&mut input)
        .take(profile.limits().answer_bytes)
        .read_until(b'\n', &mut header)
        .map_err(|error| error.to_string())?;
    if header.last() != Some(&b'\n') {
        return Err("missing or oversized file transaction header".to_string());
    }
    let request: Header = serde_json::from_slice(&header)
        .map_err(|error| format!("invalid file transaction header: {error}"))?;
    if request.files.len() + request.inputs.len() > 4096 {
        return Err("file transaction exceeds the file count limit".to_string());
    }
    let mut remaining = profile.limits().operation_source_bytes;
    let mut changes = Vec::with_capacity(request.files.len());
    for entry in request.files {
        let combined = entry
            .source_length
            .checked_add(entry.original_length.unwrap_or(0))
            .ok_or("file transaction exceeds the byte limit")?;
        remaining = remaining
            .checked_sub(combined)
            .ok_or("file transaction exceeds the byte limit")?;
        let original = entry
            .original_length
            .map(|length| read_payload(&mut input, length))
            .transpose()?;
        let source = read_payload(&mut input, entry.source_length)?;
        changes.push(InstallChange {
            path: entry.path,
            original,
            source,
        });
    }
    let mut inputs = Vec::with_capacity(request.inputs.len());
    for entry in request.inputs {
        remaining = remaining
            .checked_sub(entry.length)
            .ok_or("file transaction exceeds the byte limit")?;
        inputs.push(InstallInput {
            path: entry.path.into(),
            bytes: read_payload(&mut input, entry.length)?,
        });
    }
    if !input
        .fill_buf()
        .map_err(|error| error.to_string())?
        .is_empty()
    {
        return Err("extra bytes after the file transaction".to_string());
    }
    report(commit_installs_with_inputs(&changes, &inputs))
}

#[cfg(not(target_family = "wasm"))]
fn read_payload(input: &mut impl std::io::Read, length: u64) -> Result<Vec<u8>, String> {
    use std::io::Read;

    let mut bytes = Vec::new();
    input
        .take(length)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 != length {
        return Err("incomplete file payload".to_string());
    }
    Ok(bytes)
}

#[cfg(not(target_family = "wasm"))]
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}
