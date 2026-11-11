use std::collections::BTreeMap;
use std::io::{self, Read, Write};

use std::path::{Component, Path, PathBuf};

use cap_std::ambient_authority;
use cap_std::fs::{Dir, OpenOptions};

#[cfg(windows)]
mod owner_only;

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

#[derive(Default)]
pub struct HostFiles {
    next: Handle,
    dirs: BTreeMap<Handle, Dir>,
    files: BTreeMap<Handle, std::fs::File>,
    peak_dirs: usize,
    base: Option<PathBuf>,
    bound_roots: BTreeMap<String, Dir>,
}

impl std::fmt::Debug for HostFiles {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HostFiles")
            .field("dirs", &self.dirs.len())
            .field("files", &self.files.len())
            .finish_non_exhaustive()
    }
}

impl HostFiles {
    /// Bounds name directories below `base`; unset, the working directory when a bound is first opened.
    pub fn below(base: PathBuf) -> Self {
        Self {
            base: Some(base),
            ..Self::default()
        }
    }

    pub fn open_files(&self) -> usize {
        self.files.len()
    }

    pub fn open_directories(&self) -> usize {
        self.dirs.len()
    }

    pub fn peak_directories(&self) -> usize {
        self.peak_dirs
    }

    pub fn release_directory(&mut self, handle: Handle) {
        self.dirs.remove(&handle);
    }

    pub fn release_directories(&mut self) {
        self.dirs.clear();
        self.bound_roots.clear();
    }

    #[expect(clippy::too_many_lines, reason = "one arm per driver request")]
    pub fn handle(&mut self, request: &FsRequest) -> FsOutcome {
        match request {
            FsRequest::OpenDir {
                parent,
                path,
                bounds,
            } => {
                let dir = match parent {
                    Some(parent) => self.dir(*parent)?.open_dir(path)?,
                    None if bounds.is_empty() => Dir::open_ambient_dir(path, ambient_authority())?,
                    None => self.open_bound(path, bounds)?,
                };
                Ok(FsReply::Handle(self.adopt_dir(dir)))
            }
            FsRequest::ReadFile { dir, path } => Ok(FsReply::Bytes(self.dir(*dir)?.read(path)?)),
            FsRequest::WriteFile { dir, path, bytes } => {
                self.dir(*dir)?.write(path, bytes)?;
                Ok(FsReply::Done)
            }
            FsRequest::ListDir { dir, path } => {
                let mut names = Vec::new();
                for entry in self.dir(*dir)?.read_dir(path)? {
                    let name = entry?.file_name();
                    names.push(name.into_string().map_err(|name| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("directory entry {} is not UTF-8", name.to_string_lossy()),
                        )
                    })?);
                }
                names.sort();
                Ok(FsReply::Names(names))
            }
            FsRequest::Open { dir, path, mode } => {
                let mut options = OpenOptions::new();
                match mode {
                    OpenMode::Read => options.read(true),
                    OpenMode::Truncate => options.write(true).create(true).truncate(true),
                    OpenMode::Append => options.append(true).create(true),
                    OpenMode::CreateNew => options.write(true).create_new(true),
                };
                let file = self.dir(*dir)?.open_with(path, &options)?;
                Ok(FsReply::Handle(self.adopt_file(file.into_std())))
            }
            FsRequest::CreatePrivate { dir, path } => {
                let file = create_private(self.dir(*dir)?, path)?;
                Ok(FsReply::Handle(self.adopt_file(file)))
            }
            FsRequest::Read { file, max } => {
                let mut buffer =
                    vec![0; usize::try_from(*max).unwrap_or(usize::MAX).min(READ_CHUNK)];
                let count = self.file(*file)?.read(&mut buffer)?;
                buffer.truncate(count);
                Ok(FsReply::Bytes(buffer))
            }
            FsRequest::Write { file, bytes } => {
                Ok(FsReply::Count(self.file(*file)?.write(bytes)? as u64))
            }
            FsRequest::Sync { file } => {
                self.file(*file)?.sync_all()?;
                Ok(FsReply::Done)
            }
            FsRequest::Stat { dir, path } => {
                let dir = self.dir(*dir)?;
                match dir.open_dir(path) {
                    Ok(inner) => {
                        let found = inner.dir_metadata()?;
                        Ok(FsReply::Metadata(measure(
                            &found,
                            identity(&inner, &found)?,
                        )))
                    }
                    Err(error) if is_escape(&error) => Err(error.into()),
                    Err(_) => {
                        let file = dir.open(path)?;
                        let found = file.metadata()?;
                        Ok(FsReply::Metadata(measure(&found, identity(&file, &found)?)))
                    }
                }
            }
            FsRequest::Mkdir { dir, path } => {
                self.dir(*dir)?.create_dir_all(path)?;
                Ok(FsReply::Done)
            }
            FsRequest::Remove { dir, path, all } => {
                let dir = self.dir(*dir)?;
                if *all {
                    dir.remove_dir_all(path)?;
                } else {
                    dir.remove_file(path)?;
                }
                Ok(FsReply::Done)
            }
            FsRequest::Rename { dir, from, to } => {
                let dir = self.dir(*dir)?;
                dir.rename(from, dir, to)?;
                Ok(FsReply::Done)
            }
            FsRequest::Lock { file } => match self.file(*file)?.try_lock() {
                Ok(()) => Ok(FsReply::Flag(true)),
                Err(std::fs::TryLockError::WouldBlock) => Ok(FsReply::Flag(false)),
                Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
            },
            FsRequest::Close { handle } => {
                self.dirs.remove(handle);
                self.files.remove(handle);
                Ok(FsReply::Done)
            }
        }
    }

    fn adopt_dir(&mut self, dir: Dir) -> Handle {
        self.next += 1;
        self.dirs.insert(self.next, dir);
        self.peak_dirs = self.peak_dirs.max(self.dirs.len());
        self.next
    }

    fn adopt_file(&mut self, file: std::fs::File) -> Handle {
        self.next += 1;
        self.files.insert(self.next, file);
        self.next
    }

    fn dir(&self, handle: Handle) -> io::Result<&Dir> {
        self.dirs.get(&handle).ok_or_else(|| unknown(handle))
    }

    fn file(&mut self, handle: Handle) -> io::Result<&mut std::fs::File> {
        self.files.get_mut(&handle).ok_or_else(|| unknown(handle))
    }
}

const READ_CHUNK: usize = 1 << 20;

fn unknown(handle: Handle) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, format!("no open handle #{handle}"))
}

impl HostFiles {
    fn open_bound(&mut self, path: &str, bounds: &[String]) -> Result<Dir, FsFailure> {
        let base = match &self.base {
            Some(base) => base.clone(),
            None => self.base.insert(std::env::current_dir()?).clone(),
        };
        let text = base.to_str().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "the working directory is not UTF-8",
            )
        })?;
        for bound in bounds {
            let Some(rest) = bound_remainder(text, bound, path) else {
                continue;
            };
            if !self.bound_roots.contains_key(bound) {
                let root = Dir::open_ambient_dir(base.join(bound), ambient_authority())?;
                self.bound_roots.insert(bound.clone(), root);
            }
            let root = &self.bound_roots[bound];
            return Ok(if rest.is_empty() {
                root.try_clone()?
            } else {
                root.open_dir(rest)?
            });
        }
        Err(FsFailure::Escape(format!(
            "{path:?} is outside every granted directory"
        )))
    }
}

#[cfg(unix)]
fn create_private(dir: &Dir, path: &str) -> Result<std::fs::File, FsFailure> {
    use cap_std::fs::OpenOptionsExt as _;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true).mode(0o600);
    Ok(dir.open_with(path, &options)?.into_std())
}

#[cfg(windows)]
fn create_private(dir: &Dir, path: &str) -> Result<std::fs::File, FsFailure> {
    Ok(owner_only::create(dir, path)?)
}

#[cfg(not(any(unix, windows)))]
fn create_private(_dir: &Dir, _path: &str) -> Result<std::fs::File, FsFailure> {
    Err(FsFailure::Unsupported(
        "owner-only creation is not available on this host",
    ))
}

fn measure(found: &cap_std::fs::Metadata, identity: String) -> Metadata {
    Metadata {
        is_dir: found.is_dir(),
        size: found.len(),
        modified_ms: found
            .modified()
            .ok()
            .and_then(|time| time.into_std().duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_millis() as i64),
        identity,
    }
}

#[cfg(unix)]
fn identity(
    _opened: &impl std::os::fd::AsFd,
    found: &cap_std::fs::Metadata,
) -> Result<String, FsFailure> {
    use cap_std::fs::MetadataExt as _;
    Ok(format!("{}:{}", found.dev(), found.ino()))
}

#[cfg(windows)]
fn identity(
    opened: &impl std::os::windows::io::AsHandle,
    _found: &cap_std::fs::Metadata,
) -> Result<String, FsFailure> {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is open for the borrow and `info` is a valid out-pointer.
    let read =
        unsafe { GetFileInformationByHandle(opened.as_handle().as_raw_handle(), &raw mut info) };
    if read == 0 {
        return Err(io::Error::last_os_error().into());
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Ok(format!("{}:{index}", info.dwVolumeSerialNumber))
}
