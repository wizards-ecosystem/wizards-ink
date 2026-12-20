use std::fmt;
use std::io;
use std::path::{Component, Path, is_separator};

#[cfg(not(target_family = "wasm"))]
mod host;
#[cfg(target_family = "wasm")]
mod unsupported;

#[cfg(not(target_family = "wasm"))]
pub use host::{HostFiles, opened_identity};
#[cfg(target_family = "wasm")]
pub use unsupported::HostFiles;

pub type Handle = u64;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub enum OpenMode {
    Read,
    /// The entry the name holds, to read: a final link is refused, and opening never waits on a pipe or device.
    Entry,
    Truncate,
    Append,
    CreateNew,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub enum Removal {
    File,
    /// An empty directory.
    Dir,
    /// A directory and everything below it.
    Tree,
}

impl Removal {
    fn name(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Dir => "dir",
            Self::Tree => "all",
        }
    }
}

impl OpenMode {
    fn name(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Entry => "entry",
            Self::Truncate => "truncate",
            Self::Append => "append",
            Self::CreateNew => "create_new",
        }
    }
}

/// A path as the host names it: octets, not text. Only UTF-8 reaches a guest, so a host entry that is not UTF-8 is `Unsupported`.
#[derive(Clone, PartialEq, Eq)]
pub struct HostPath(Vec<u8>);

impl HostPath {
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn to_string_lossy(&self) -> String {
        String::from_utf8_lossy(&self.0).into_owned()
    }

    pub fn to_str(&self) -> io::Result<&str> {
        std::str::from_utf8(&self.0).map_err(|_| not_utf8(self))
    }

    pub fn to_path(&self) -> io::Result<&Path> {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt as _;
            Ok(Path::new(std::ffi::OsStr::from_bytes(&self.0)))
        }
        #[cfg(not(unix))]
        {
            self.to_str().map(Path::new)
        }
    }
}

fn not_utf8(path: &HostPath) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!("{path:?} is not valid UTF-8 on this host"),
    )
}

impl From<&str> for HostPath {
    fn from(text: &str) -> Self {
        Self(text.as_bytes().to_vec())
    }
}

impl From<String> for HostPath {
    fn from(text: String) -> Self {
        Self(text.into_bytes())
    }
}

impl From<Vec<u8>> for HostPath {
    fn from(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }
}

impl From<&[u8]> for HostPath {
    fn from(bytes: &[u8]) -> Self {
        Self(bytes.to_vec())
    }
}

impl fmt::Display for HostPath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for chunk in self.0.utf8_chunks() {
            let quoted = format!("{:?}", chunk.valid());
            formatter.write_str(&quoted[1..quoted.len() - 1])?;
            for byte in chunk.invalid() {
                write!(formatter, "\\x{byte:02x}")?;
            }
        }
        Ok(())
    }
}

impl fmt::Debug for HostPath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "\"{self}\"")
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for HostPath {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.to_str() {
            Ok(text) => serializer.serialize_str(text),
            Err(_) => serializer.collect_str(self),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(tag = "op", rename_all = "camelCase"))]
pub enum FsRequest {
    OpenDir {
        parent: Option<Handle>,
        path: HostPath,
        bounds: Vec<String>,
    },
    ReadFile {
        dir: Handle,
        path: HostPath,
    },
    WriteFile {
        dir: Handle,
        path: HostPath,
        bytes: Vec<u8>,
    },
    ListDir {
        dir: Handle,
        path: HostPath,
    },
    Open {
        dir: Handle,
        path: HostPath,
        mode: OpenMode,
    },
    CreatePrivate {
        dir: Handle,
        path: HostPath,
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
    /// What an open file is.
    FileStat {
        file: Handle,
    },
    /// What a name leads to, or with `follow` false the entry itself.
    Stat {
        dir: Handle,
        path: HostPath,
        follow: bool,
    },
    /// The path a name resolves to, relative to `dir`, or absolute without one; with `follow` false a last name is kept as written.
    Canonical {
        dir: Option<Handle>,
        path: HostPath,
        follow: bool,
    },
    /// With `all` false, exactly one directory, refused when the name is taken.
    Mkdir {
        dir: Handle,
        path: HostPath,
        all: bool,
    },
    Remove {
        dir: Handle,
        path: HostPath,
        what: Removal,
    },
    /// A reader sees the old file or the new one, never a part of either. The name must still
    /// hold what `expected` describes, or nothing when it is `None`, just before the rename.
    Replace {
        dir: Handle,
        path: HostPath,
        bytes: Vec<u8>,
        expected: Option<Metadata>,
    },
    Rename {
        dir: Handle,
        from: HostPath,
        to: HostPath,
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
            Self::FileStat { file } => format!("fs.fstat:#{file}"),
            Self::Stat { dir, path, follow } => format!(
                "fs.{}:#{dir}:{path:?}",
                if *follow { "stat" } else { "lstat" }
            ),
            Self::Canonical { dir, path, follow } => {
                let name = if *follow {
                    "canonical"
                } else {
                    "canonical_entry"
                };
                match dir {
                    Some(dir) => format!("fs.{name}:#{dir}:{path:?}"),
                    None => format!("fs.{name}:{path:?}"),
                }
            }
            Self::Mkdir { dir, path, all } => {
                format!("fs.mkdir:#{dir}:{path:?}{}", if *all { "" } else { ":one" })
            }
            Self::Remove { dir, path, what } => {
                format!("fs.remove:#{dir}:{path:?}:{}", what.name())
            }
            Self::Replace {
                dir, path, bytes, ..
            } => {
                format!("fs.replace:#{dir}:{path:?}:{} bytes", bytes.len())
            }
            Self::Rename { dir, from, to } => format!("fs.rename:#{dir}:{from:?}:{to:?}"),
            Self::Lock { file } => format!("fs.lock:#{file}"),
            Self::Close { handle } => format!("fs.close:#{handle}"),
        }
    }
}

/// What an entry is in itself, its last name never followed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub enum Kind {
    File,
    Dir,
    Link,
    Other,
}

impl Kind {
    /// Its variant's place in `fs.Kind`.
    pub fn variant(self) -> u32 {
        self as u32
    }

    /// The kind whose place in `fs.Kind` is `variant`.
    pub fn of_variant(variant: u32) -> Self {
        match variant {
            0 => Self::File,
            1 => Self::Dir,
            2 => Self::Link,
            3 => Self::Other,
            _ => unreachable!("fs.Kind has four variants"),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Dir => "dir",
            Self::Link => "link",
            Self::Other => "other",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct Metadata {
    pub kind: Kind,
    pub size: u64,
    pub modified_ms: i64,
    pub identity: String,
    pub read_only: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum FsReply {
    Handle(Handle),
    Bytes(Vec<u8>),
    Names(Vec<String>),
    Count(u64),
    Flag(bool),
    Metadata(Metadata),
    Path(String),
    Done,
}

/// What every host answers when the entry `open_entry` names is a link.
pub(super) const ENTRY_IS_LINK: &str = "the entry is a link";

#[derive(Debug)]
pub enum FsFailure {
    Io(io::Error),
    Escape(String),
    Unsupported(&'static str),
    /// A precondition the caller stated no longer held; nothing was changed.
    Changed(String),
    /// The change is made, but the host did not confirm it durable.
    Unsynced(String),
}

pub(super) fn check_replacement(
    path: impl fmt::Display,
    found: Option<&Metadata>,
    expected: Option<&Metadata>,
) -> Result<(), FsFailure> {
    if found.is_some_and(|entry| entry.kind != Kind::File)
        && expected.is_none_or(|entry| entry.kind != Kind::File)
    {
        return Err(FsFailure::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{path} is not a regular file"),
        )));
    }
    if found != expected {
        return Err(FsFailure::Changed(format!(
            "{path} changed since it was observed"
        )));
    }
    if found.is_some_and(|entry| entry.read_only) {
        return Err(FsFailure::Io(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{path} is read-only"),
        )));
    }
    Ok(())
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
            "Ok({}:{}:{}:{}{})",
            found.kind.name(),
            found.size,
            found.modified_ms,
            found.identity,
            if found.read_only { ":read-only" } else { "" }
        ),
        Ok(FsReply::Path(path)) => format!("Ok({path:?})"),
        Ok(FsReply::Done) => "Ok".to_string(),
        Err(FsFailure::Io(error)) => format!("Err({:?})", error.kind()),
        Err(FsFailure::Escape(message)) => format!("Err(Escape: {message})"),
        Err(FsFailure::Unsupported(what)) => format!("Err(Unsupported: {what})"),
        Err(FsFailure::Changed(message)) => format!("Err(Changed: {message})"),
        Err(FsFailure::Unsynced(message)) => format!("Err(Unsynced: {message})"),
    }
}

/// cap-std reports a path that left its directory as a `PermissionDenied` it made itself, with no OS code.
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
        path: parent.into(),
        bounds: Vec::new(),
    }))?;
    let file = handle(files.handle(&FsRequest::CreatePrivate {
        dir,
        path: leaf.into(),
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
            path: leaf.into(),
            what: Removal::File,
        });
    }
    result.map_err(failure_error)
}

pub(crate) fn failure_error(failure: FsFailure) -> io::Error {
    match failure {
        FsFailure::Io(error) => error,
        FsFailure::Escape(message) => io::Error::new(io::ErrorKind::PermissionDenied, message),
        FsFailure::Unsupported(what) => io::Error::new(io::ErrorKind::Unsupported, what),
        FsFailure::Changed(message) | FsFailure::Unsynced(message) => io::Error::other(message),
    }
}

/// The parent, through its last separator, and the last name of a path that ends in a name; `None` when it ends
/// in a separator, `.` or `..`, which resolve whole.
pub(super) fn split_leaf(text: &str, separator: fn(char) -> bool) -> Option<(&str, &str)> {
    let (parent, name) = match text.rfind(separator) {
        Some(at) => text.split_at(at + 1),
        None => ("", text),
    };
    (!matches!(name, "" | "." | "..")).then_some((parent, name))
}

/// What a name holds, as far as resolving a path through it goes.
pub(super) enum Found {
    Missing,
    Dir,
    Other,
    /// A link: its target's parts, and whether the target starts at a root.
    Link {
        rooted: bool,
        parts: Vec<String>,
    },
}

const MAX_LINKS: usize = 40;

/// The names below the start that `parts` lead to, as a host resolves them: every link followed, a name that is
/// not a directory may end the path but not lead on, and a `..` may not follow a missing name. `confined`, a `..`
/// above the start or a rooted link escapes; otherwise the start is a host's root and its own parent. Whether
/// the last name exists is the second answer, for the caller to require or not.
pub(super) fn walk(
    parts: Vec<String>,
    confined: bool,
    mut look: impl FnMut(&[String]) -> Result<Found, FsFailure>,
) -> Result<(Vec<String>, bool), FsFailure> {
    let mut pending = parts;
    pending.reverse();
    let mut names: Vec<String> = Vec::new();
    let mut missing = false;
    let mut hops = 0;
    while let Some(part) = pending.pop() {
        match part.as_str() {
            "" | "." => continue,
            ".." if missing => return Err(io::Error::from(io::ErrorKind::NotFound).into()),
            ".." => {
                if names.pop().is_none() && confined {
                    return Err(left());
                }
                continue;
            }
            _ if part.contains('\0') => return Err(nul().into()),
            _ => {}
        }
        names.push(part);
        if missing {
            continue;
        }
        match look(&names)? {
            Found::Missing => missing = true,
            Found::Dir => {}
            Found::Other if pending.is_empty() => {}
            Found::Other => return Err(io::Error::from(io::ErrorKind::NotADirectory).into()),
            Found::Link { rooted, parts } => {
                hops += 1;
                if hops > MAX_LINKS {
                    return Err(io::Error::other("too many levels of symbolic links").into());
                }
                names.pop();
                if rooted {
                    if confined {
                        return Err(left());
                    }
                    names.clear();
                }
                pending.extend(parts.into_iter().rev());
            }
        }
    }
    Ok((names, !missing))
}

/// The names a canonical path request answers below its start: the whole path resolved, or with `follow` false
/// a path that ends in a name resolved up to it and that name kept as written.
pub(super) fn canonical(
    text: &str,
    separator: fn(char) -> bool,
    follow: bool,
    confined: bool,
    look: impl FnMut(&[String]) -> Result<Found, FsFailure>,
) -> Result<Vec<String>, FsFailure> {
    let split = |text: &str| text.split(separator).map(str::to_string).collect();
    let (walked, kept) = match split_leaf(text, separator).filter(|_| !follow) {
        Some((above, name)) => (split(above), Some(name)),
        None => (split(text), None),
    };
    let (mut names, found) = walk(walked, confined, look)?;
    if !found {
        return Err(io::Error::from(io::ErrorKind::NotFound).into());
    }
    if let Some(name) = kept {
        if name.contains('\0') {
            return Err(nul().into());
        }
        names.push(name.to_string());
    }
    Ok(names)
}

fn left() -> FsFailure {
    FsFailure::Escape("the path led outside of the directory".to_string())
}

fn nul() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "file name contained an unexpected NUL byte",
    )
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

/// Windows resolves `CON`, `nul.txt`, `NUL:` and the like to a device whatever directory names them.
pub(crate) fn is_device_name(name: &str) -> bool {
    let stem = name
        .split(['.', ':'])
        .next()
        .unwrap_or("")
        .trim_end_matches(' ');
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
                Some('0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}')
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
    text.starts_with(is_separator) || (cfg!(windows) && text.as_bytes().get(1) == Some(&b':'))
}

pub(super) fn parts(base: &str, text: &str) -> Option<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    let from = if absolute(text) { "" } else { base };
    for piece in from.split(is_separator).chain(text.split(is_separator)) {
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
