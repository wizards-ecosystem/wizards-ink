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
        installs: Option<Vec<InstallFile>>,
        publish: Option<Publication>,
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
        (Some(name), None) if name == "input" => {
            return input().map_err(|error| format!("cannot forward standard input: {error}"));
        }
        (Some(name), None) if name == "cache" => return cache(),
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
        request.installs,
        request.publish,
    ) {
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
        (None, None, Some(files), None) => return install_files(files),
        (None, None, None, Some(file)) => wzi::transaction::publish(
            &file.path,
            file.source.as_bytes(),
            file.expected.as_deref().map(str::as_bytes),
        ),
        _ => return Err("expected exactly one transaction operation".to_string()),
    };
    result.map_err(|failure| format!("{}: {}", failure.code, failure.message))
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
fn install_files(files: Vec<InstallFile>) -> Result<(), String> {
    use wzi::transaction::{InstallChange, commit_installs};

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
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}
