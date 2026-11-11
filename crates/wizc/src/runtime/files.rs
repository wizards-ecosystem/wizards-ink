use std::io;
use std::path::{Component, Path};

#[cfg(not(target_family = "wasm"))]
mod host;
#[cfg(target_family = "wasm")]
mod unsupported;

#[cfg(not(target_family = "wasm"))]
pub use host::HostFiles;
#[cfg(target_family = "wasm")]
pub use unsupported::HostFiles;

pub type Handle = u64;

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum OpenMode {
    Read,
    Truncate,
    Append,
    CreateNew,
}

impl OpenMode {
    fn name(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Truncate => "truncate",
            Self::Append => "append",
            Self::CreateNew => "create_new",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum FsRequest {
    OpenDir {
        parent: Option<Handle>,
        path: String,
        bounds: Vec<String>,
    },
    ReadFile {
        dir: Handle,
        path: String,
    },
    WriteFile {
        dir: Handle,
        path: String,
        bytes: Vec<u8>,
    },
    ListDir {
        dir: Handle,
        path: String,
    },
    Open {
        dir: Handle,
        path: String,
        mode: OpenMode,
    },
    CreatePrivate {
        dir: Handle,
        path: String,
    },
    Read {
        file: Handle,
        max: u64,
    },
    Write {
        file: Handle,
        bytes: Vec<u8>,
    },
    Sync {
        file: Handle,
    },
    Stat {
        dir: Handle,
        path: String,
    },
    Mkdir {
        dir: Handle,
        path: String,
    },
    Remove {
        dir: Handle,
        path: String,
        all: bool,
    },
    Rename {
        dir: Handle,
        from: String,
        to: String,
    },
    Lock {
        file: Handle,
    },
    Close {
        handle: Handle,
    },
}

impl FsRequest {
    pub fn operation(&self) -> String {
        match self {
            Self::OpenDir {
                parent,
                path,
                bounds,
            } => match parent {
                Some(parent) => format!("fs.open_dir:#{parent}:{path:?}"),
                None if bounds.is_empty() => format!("fs.open_dir:{path:?}"),
                None => format!("fs.open_dir:{path:?}:within:{bounds:?}"),
            },
            Self::ReadFile { dir, path } => format!("fs.read_file:#{dir}:{path:?}"),
            Self::WriteFile { dir, path, bytes } => {
                format!("fs.write_file:#{dir}:{path:?}:{} bytes", bytes.len())
            }
            Self::ListDir { dir, path } => format!("fs.list_dir:#{dir}:{path:?}"),
            Self::Open { dir, path, mode } => {
                format!("fs.open:#{dir}:{path:?}:{}", mode.name())
            }
            Self::CreatePrivate { dir, path } => format!("fs.create_private:#{dir}:{path:?}"),
            Self::Read { file, max } => format!("fs.read:#{file}:{max}"),
            Self::Write { file, bytes } => format!("fs.write:#{file}:{} bytes", bytes.len()),
            Self::Sync { file } => format!("fs.sync:#{file}"),
            Self::Stat { dir, path } => format!("fs.stat:#{dir}:{path:?}"),
            Self::Mkdir { dir, path } => format!("fs.mkdir:#{dir}:{path:?}"),
            Self::Remove { dir, path, all } => {
                format!(
                    "fs.remove:#{dir}:{path:?}:{}",
                    if *all { "all" } else { "file" }
                )
            }
            Self::Rename { dir, from, to } => format!("fs.rename:#{dir}:{from:?}:{to:?}"),
            Self::Lock { file } => format!("fs.lock:#{file}"),
            Self::Close { handle } => format!("fs.close:#{handle}"),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Metadata {
    pub is_dir: bool,
    pub size: u64,
    pub modified_ms: i64,
    pub identity: String,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum FsReply {
    Handle(Handle),
    Bytes(Vec<u8>),
    Names(Vec<String>),
    Count(u64),
    Flag(bool),
    Metadata(Metadata),
    Done,
}

#[derive(Debug)]
pub enum FsFailure {
    Io(io::Error),
    Escape(String),
    Unsupported(&'static str),
}

impl From<io::Error> for FsFailure {
    fn from(error: io::Error) -> Self {
        if is_escape(&error) {
            Self::Escape("the path led outside of the directory".to_string())
        } else {
            Self::Io(error)
        }
    }
}

pub type FsOutcome = Result<FsReply, FsFailure>;

pub fn render(outcome: &FsOutcome) -> String {
    match outcome {
        Ok(FsReply::Handle(handle)) => format!("Ok(#{handle})"),
        Ok(FsReply::Bytes(bytes)) => format!("Ok({} bytes)", bytes.len()),
        Ok(FsReply::Names(names)) => format!("Ok({names:?})"),
        Ok(FsReply::Count(count)) => format!("Ok({count})"),
        Ok(FsReply::Flag(flag)) => format!("Ok({flag})"),
        Ok(FsReply::Metadata(found)) => format!(
            "Ok({}:{}:{}:{})",
            if found.is_dir { "dir" } else { "file" },
            found.size,
            found.modified_ms,
            found.identity
        ),
        Ok(FsReply::Done) => "Ok".to_string(),
        Err(FsFailure::Io(error)) => format!("Err({:?})", error.kind()),
        Err(FsFailure::Escape(message)) => format!("Err(Escape: {message})"),
        Err(FsFailure::Unsupported(what)) => format!("Err(Unsupported: {what})"),
    }
}

fn is_escape(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied && error.raw_os_error().is_none()
}

/// Writes `contents` to a new file only its owner can open, through the `fs.create_private` request a program makes, so owner-only has one implementation and one `Unsupported` outcome ([ADR-0139]).
pub fn publish_private(path: &Path, contents: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let (Some(parent), Some(leaf)) = (
        parent.to_str(),
        path.file_name().and_then(|name| name.to_str()),
    ) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a private file needs a UTF-8 path",
        ));
    };
    let mut files = HostFiles::default();
    let published = write_private(&mut files, parent, leaf, contents);
    files.release_directories();
    published
}

fn write_private(
    files: &mut HostFiles,
    parent: &str,
    leaf: &str,
    contents: &[u8],
) -> io::Result<()> {
    let handle = |outcome: FsOutcome| match outcome {
        Ok(FsReply::Handle(handle)) => Ok(handle),
        Ok(_) => unreachable!("opening answers a handle"),
        Err(failure) => Err(failure_error(failure)),
    };
    let dir = handle(files.handle(&FsRequest::OpenDir {
        parent: None,
        path: parent.to_string(),
        bounds: Vec::new(),
    }))?;
    let file = handle(files.handle(&FsRequest::CreatePrivate {
        dir,
        path: leaf.to_string(),
    }))?;
    let mut written = 0;
    let result = loop {
        if written == contents.len() {
            break files.handle(&FsRequest::Sync { file }).map(|_| ());
        }
        match files.handle(&FsRequest::Write {
            file,
            bytes: contents[written..].to_vec(),
        }) {
            Ok(FsReply::Count(count)) => written += count as usize,
            Ok(_) => unreachable!("writing answers a count"),
            Err(failure) => break Err(failure),
        }
    };
    let _ = files.handle(&FsRequest::Close { handle: file });
    if result.is_err() {
        let _ = files.handle(&FsRequest::Remove {
            dir,
            path: leaf.to_string(),
            all: false,
        });
    }
    result.map_err(failure_error)
}

fn failure_error(failure: FsFailure) -> io::Error {
    match failure {
        FsFailure::Io(error) => error,
        FsFailure::Escape(message) => io::Error::new(io::ErrorKind::PermissionDenied, message),
        FsFailure::Unsupported(what) => io::Error::new(io::ErrorKind::Unsupported, what),
    }
}

/// A path text a directory capability may name: relative, with no `..`.
pub fn lexically_beneath(path: &str) -> bool {
    let path = Path::new(path);
    !path.has_root()
        && path.components().all(|part| match part {
            Component::Normal(name) => !cfg!(windows) || !is_device_name(&name.to_string_lossy()),
            Component::CurDir => true,
            _ => false,
        })
}

/// Windows resolves `CON`, `nul.txt` and the like to a device whatever directory names them.
fn is_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || upper
        .strip_prefix("COM")
        .or_else(|| upper.strip_prefix("LPT"))
        .is_some_and(|digit| {
            let mut digit = digit.chars();
            matches!(
                digit.next(),
                Some('1'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}')
            ) && digit.next().is_none()
        })
}

/// The part of `path` below `bound`, both read from `base`, or `None` when `path` leaves it.
pub fn bound_remainder(base: &str, bound: &str, path: &str) -> Option<String> {
    let bound = parts(base, bound)?;
    let path = parts(base, path)?;
    let inside = path.len() >= bound.len()
        && bound
            .iter()
            .zip(&path)
            .all(|(left, right)| same_part(left, right));
    inside.then(|| path[bound.len()..].join("/"))
}

fn same_part(left: &str, right: &str) -> bool {
    if cfg!(windows) {
        left.eq_ignore_ascii_case(right)
    } else {
        left == right
    }
}

fn absolute(text: &str) -> bool {
    text.starts_with(['/', '\\']) || (cfg!(windows) && text.as_bytes().get(1) == Some(&b':'))
}

pub(super) fn parts(base: &str, text: &str) -> Option<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    let from = if absolute(text) { "" } else { base };
    for piece in from.split(['/', '\\']).chain(text.split(['/', '\\'])) {
        match piece {
            "" | "." => {}
            ".." => {
                out.pop()?;
            }
            piece => out.push(piece.to_string()),
        }
    }
    Some(out)
}
