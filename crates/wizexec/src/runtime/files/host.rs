use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use cap_std::ambient_authority;
use cap_std::fs::{Dir, OpenOptions};

use super::{
    ENTRY_IS_LINK, FsFailure, FsOutcome, FsReply, FsRequest, Handle, HostPath, Kind, Metadata,
    OpenMode, Removal,
};
use super::{Found, bound_remainder, split_leaf};
use crate::runtime::{READ_CHUNK, gone};

#[cfg(windows)]
mod owner_only;

#[derive(Default)]
pub struct HostFiles {
    next: Handle,
    dirs: BTreeMap<Handle, Dir>,
    files: BTreeMap<Handle, std::fs::File>,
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
                    Some(parent) => self.dir(*parent)?.open_dir(path.to_path()?)?,
                    None if bounds.is_empty() => {
                        Dir::open_ambient_dir(path.to_path()?, ambient_authority())?
                    }
                    None => self.open_bound(path.to_str()?, bounds)?,
                };
                Ok(FsReply::Handle(self.adopt_dir(dir)))
            }
            FsRequest::ReadFile { dir, path } => {
                Ok(FsReply::Bytes(self.dir(*dir)?.read(path.to_path()?)?))
            }
            FsRequest::WriteFile { dir, path, bytes } => {
                self.dir(*dir)?.write(path.to_path()?, bytes)?;
                Ok(FsReply::Done)
            }
            FsRequest::ListDir { dir, path } => {
                let mut names = Vec::new();
                for entry in self.dir(*dir)?.read_dir(path.to_path()?)? {
                    let name = entry?.file_name();
                    names.push(name.into_string().map_err(|name| {
                        io::Error::new(
                            io::ErrorKind::Unsupported,
                            format!(
                                "directory entry {} is not valid UTF-8",
                                name.to_string_lossy()
                            ),
                        )
                    })?);
                }
                names.sort();
                Ok(FsReply::Names(names))
            }
            FsRequest::Open { dir, path, mode } => {
                let dir = self.dir(*dir)?;
                let path = path.to_path()?;
                let mut options = OpenOptions::new();
                match mode {
                    OpenMode::Entry => {
                        let file = open_entry(dir, path)?;
                        return Ok(FsReply::Handle(self.adopt_file(file)));
                    }
                    OpenMode::Read => options.read(true),
                    OpenMode::Truncate => options.write(true).create(true).truncate(true),
                    OpenMode::Append => options.append(true).create(true),
                    OpenMode::CreateNew => options.write(true).create_new(true),
                };
                let file = dir.open_with(path, &options)?;
                Ok(FsReply::Handle(self.adopt_file(file.into_std())))
            }
            FsRequest::CreatePrivate { dir, path } => {
                let file = create_private(self.dir(*dir)?, path)?;
                Ok(FsReply::Handle(self.adopt_file(file)))
            }
            FsRequest::Read { file, max } => {
                let mut buffer = vec![0; (*max).min(READ_CHUNK) as usize];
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
            FsRequest::FileStat { file } => {
                let file = self.file(*file)?;
                let found = cap_std::fs::Metadata::from_file(file)?;
                let identity = file_identity(file, &found)?;
                Ok(FsReply::Metadata(measure(&found, identity)))
            }
            FsRequest::Stat { dir, path, follow } => {
                let dir = self.dir(*dir)?;
                let path = path.to_path()?;
                let found = if *follow {
                    dir.metadata(path)?
                } else {
                    dir.symlink_metadata(path)?
                };
                let identity = identity(dir, path, &found, *follow)?;
                Ok(FsReply::Metadata(measure(&found, identity)))
            }
            FsRequest::Canonical { dir, path, follow } => {
                let path = path.to_str()?;
                Ok(FsReply::Path(match dir {
                    Some(dir) => canonical_beneath(self.dir(*dir)?, path, *follow)?,
                    None => canonical_ambient(path, *follow)?,
                }))
            }
            FsRequest::Mkdir { dir, path, all } => {
                let dir = self.dir(*dir)?;
                let path = path.to_path()?;
                if *all {
                    dir.create_dir_all(path)?;
                } else {
                    dir.create_dir(path)?;
                    sync_parent(dir, path).map_err(|error| unsynced(path, &error))?;
                }
                Ok(FsReply::Done)
            }
            FsRequest::Remove { dir, path, what } => {
                let dir = self.dir(*dir)?;
                let path = path.to_path()?;
                if path.as_os_str().is_empty() {
                    return Err(
                        io::Error::new(io::ErrorKind::InvalidInput, "empty entry name").into(),
                    );
                }
                match what {
                    Removal::File => dir.remove_file(path)?,
                    Removal::Dir => dir.remove_dir(path)?,
                    Removal::Tree => dir.remove_dir_all(path)?,
                }
                Ok(FsReply::Done)
            }
            FsRequest::Replace {
                dir,
                path,
                bytes,
                expected,
            } => {
                replace(self.dir(*dir)?, path.to_path()?, bytes, expected.as_ref())?;
                Ok(FsReply::Done)
            }
            FsRequest::Rename { dir, from, to } => {
                let dir = self.dir(*dir)?;
                dir.rename(from.to_path()?, dir, to.to_path()?)?;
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
        self.next
    }

    fn adopt_file(&mut self, file: std::fs::File) -> Handle {
        self.next += 1;
        self.files.insert(self.next, file);
        self.next
    }

    fn dir(&self, handle: Handle) -> io::Result<&Dir> {
        self.dirs.get(&handle).ok_or_else(|| gone(handle))
    }

    fn file(&mut self, handle: Handle) -> io::Result<&mut std::fs::File> {
        self.files.get_mut(&handle).ok_or_else(|| gone(handle))
    }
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
        let mut first = None;
        for bound in bounds {
            let Some(rest) = bound_remainder(text, bound, path) else {
                continue;
            };
            match self.beneath_bound(&base, bound, &rest) {
                Ok(dir) => return Ok(dir),
                Err(failure) => {
                    first.get_or_insert(failure);
                }
            }
        }
        Err(first.unwrap_or_else(|| {
            FsFailure::Escape(format!("{path:?} is outside every granted directory"))
        }))
    }

    fn beneath_bound(&mut self, base: &Path, bound: &str, rest: &str) -> Result<Dir, FsFailure> {
        if !self.bound_roots.contains_key(bound) {
            let root = Dir::open_ambient_dir(base.join(bound), ambient_authority())?;
            self.bound_roots.insert(bound.to_string(), root);
        }
        let root = &self.bound_roots[bound];
        Ok(if rest.is_empty() {
            root.try_clone()?
        } else {
            root.open_dir(rest)?
        })
    }
}

/// `path` resolved beneath `dir` as the names below it joined by `/`, `.` for `dir` itself. It is walked one name at
/// a time through confined, unfollowed metadata and link reads, so nothing it names is opened, and a link that
/// leaves `dir` is refused, never answered with an outside path.
fn canonical_beneath(dir: &Dir, path: &str, follow: bool) -> Result<String, FsFailure> {
    let names = super::canonical(path, std::path::is_separator, follow, true, |names| {
        look(dir, &names.join("/"))
    })?;
    Ok(if names.is_empty() {
        ".".to_string()
    } else {
        names.join("/")
    })
}

fn look(dir: &Dir, path: &str) -> Result<Found, FsFailure> {
    let found = match dir.symlink_metadata(path) {
        Ok(found) => found,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Found::Missing),
        Err(error) => return Err(error.into()),
    };
    if !found.file_type().is_symlink() {
        return Ok(if found.is_dir() {
            Found::Dir
        } else {
            Found::Other
        });
    }
    let target = dir.read_link_contents(path)?;
    let rooted =
        target.has_root() || matches!(target.components().next(), Some(Component::Prefix(_)));
    Ok(Found::Link {
        rooted,
        parts: utf8(&target)?
            .split(std::path::is_separator)
            .map(str::to_string)
            .collect(),
    })
}

fn canonical_ambient(path: &str, follow: bool) -> io::Result<String> {
    let resolved = match split_leaf(path, std::path::is_separator).filter(|_| !follow) {
        Some((parent, name)) => {
            if !taken_as_written(name) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("{name:?} is not a name this host takes as written"),
                ));
            }
            let parent = if parent.is_empty() { "." } else { parent };
            if !std::fs::metadata(parent)?.is_dir() {
                return Err(io::ErrorKind::NotADirectory.into());
            }
            std::fs::canonicalize(parent)?.join(name)
        }
        None => std::fs::canonicalize(path)?,
    };
    utf8(&ordinary(resolved)).map(str::to_string)
}

/// Windows rewrites a name that ends in a dot or space, reads a device name as the device and a `:` as a drive or
/// stream, so such a last name cannot be kept as written.
fn taken_as_written(name: &str) -> bool {
    !cfg!(windows)
        || !(name.ends_with(['.', ' ']) || name.contains(':') || super::is_device_name(name))
}

fn utf8(path: &Path) -> io::Result<&str> {
    path.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            format!("{} is not valid UTF-8 on this host", path.display()),
        )
    })
}

#[cfg(not(windows))]
fn ordinary(path: PathBuf) -> PathBuf {
    path
}

/// Windows canonicalizes to a verbatim `\\?\` path. A drive path drops that prefix when its ordinary form names
/// the same file, as the `dunce` crate decides: under 260 characters, with no reserved device name and no name
/// that ordinary parsing would change. A share or any other verbatim path keeps it.
#[cfg(windows)]
fn ordinary(path: PathBuf) -> PathBuf {
    use std::path::Prefix;
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return path;
    };
    let Prefix::VerbatimDisk(drive) = prefix.kind() else {
        return path;
    };
    let rest = parts.as_path();
    let plain_name = |part: Component<'_>| match part {
        Component::RootDir => true,
        Component::Normal(name) => name.to_str().is_some_and(|name| {
            !name.is_empty()
                && name.len() <= 255
                && !name.ends_with(['.', ' '])
                && !name.contains(|c: char| c < ' ' || "<>:\"/\\|?*".contains(c))
                && !super::is_device_name(name)
        }),
        _ => false,
    };
    if path.as_os_str().len() >= 260 || !rest.components().all(plain_name) {
        return path;
    }
    PathBuf::from(format!("{}:", char::from(drive))).join(rest)
}

fn replace(
    dir: &Dir,
    path: &Path,
    bytes: &[u8],
    expected: Option<&Metadata>,
) -> Result<(), FsFailure> {
    let leaf = path.file_name().map(Path::new).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} names no file", path.display()),
        )
    })?;
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => dir.open_dir(parent)?,
        _ => dir.try_clone()?,
    };
    let found = match parent.symlink_metadata(leaf) {
        Ok(found) => {
            let id = identity(&parent, leaf, &found, false)?;
            Some((measure(&found, id), found.permissions()))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    super::check_replacement(
        path.display(),
        found.as_ref().map(|(metadata, _)| metadata),
        expected,
    )?;
    let mut nonce = [0; 16];
    crate::runtime::fill_secret(&mut nonce)?;
    let stage = format!(".wzi-{:032x}", u128::from_le_bytes(nonce));
    let staged = Path::new(&stage);
    let file = create_private(&parent, &HostPath::from(stage.as_str()))?;
    let id = file_identity(&file, &cap_std::fs::Metadata::from_file(&file)?)?;
    let mut file = cap_std::fs::File::from_std(file);
    let owned = || -> Result<bool, FsFailure> {
        Ok(observe(&parent, staged)?
            .is_some_and(|entry| entry.kind == Kind::File && entry.identity == id))
    };
    let install = || -> Result<(), FsFailure> {
        file.write_all(bytes)?;
        if let Some((_, permissions)) = found {
            file.set_permissions(permissions)?;
        }
        file.sync_all()?;
        if !owned()? || observe(&parent, leaf)?.as_ref() != expected {
            return Err(changed(path));
        }
        if expected.is_some() {
            parent.rename(staged, &parent, leaf)?;
        } else if let Err(error) = parent.hard_link(staged, &parent, leaf) {
            if error.kind() == io::ErrorKind::AlreadyExists {
                return Err(changed(path));
            }
            return Err(error.into());
        }
        Ok(())
    };
    let installed = install();
    if installed.is_err() || expected.is_none() {
        let cleanup = owned().and_then(|ours| {
            if ours {
                parent.remove_file(staged)?;
            }
            Ok(())
        });
        if let Err(error) = cleanup {
            let note = format!("could not clean up {stage}: {error:?}");
            return Err(match installed {
                Ok(()) => {
                    FsFailure::Unsynced(format!("{} was written, but {note}", path.display()))
                }
                Err(failure) => noted(failure, &note),
            });
        }
    }
    installed?;
    sync_parent(&parent, leaf).map_err(|error| unsynced(path, &error))
}

/// What the name holds now, its last component never followed; `None` when it holds nothing.
fn observe(dir: &Dir, path: &Path) -> Result<Option<Metadata>, FsFailure> {
    match dir.symlink_metadata(path) {
        Ok(found) => {
            let identity = identity(dir, path, &found, false)?;
            Ok(Some(measure(&found, identity)))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn changed(path: &Path) -> FsFailure {
    FsFailure::Changed(format!("{} changed since it was observed", path.display()))
}

fn unsynced(path: &Path, error: &io::Error) -> FsFailure {
    FsFailure::Unsynced(format!(
        "{} was written, but its directory was not synced: {error}",
        path.display()
    ))
}

fn noted(failure: FsFailure, note: &str) -> FsFailure {
    match failure {
        FsFailure::Io(error) => {
            FsFailure::Io(io::Error::new(error.kind(), format!("{error}; {note}")))
        }
        FsFailure::Escape(message) => FsFailure::Escape(format!("{message}; {note}")),
        FsFailure::Changed(message) => FsFailure::Changed(format!("{message}; {note}")),
        FsFailure::Unsynced(message) => FsFailure::Unsynced(format!("{message}; {note}")),
        FsFailure::Unsupported(what) => FsFailure::Unsupported(what),
    }
}

/// Makes a new or renamed entry survive a crash; only Unix can sync a directory. A `Dir` may hold
/// a path-only descriptor, which cannot be synced, so the directory is reopened to read.
#[cfg(unix)]
fn sync_parent(dir: &Dir, path: &Path) -> io::Result<()> {
    use rustix::fs::{Mode, OFlags, fsync, openat};
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let opened = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => {
            openat(&dir.open_dir(parent)?, ".", flags, Mode::empty())
        }
        _ => openat(dir, ".", flags, Mode::empty()),
    };
    Ok(fsync(opened?)?)
}

#[cfg(not(unix))]
fn sync_parent(_dir: &Dir, _path: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "directory sync unavailable",
    ))
}

#[cfg(unix)]
fn create_private(dir: &Dir, path: &HostPath) -> Result<std::fs::File, FsFailure> {
    use cap_std::fs::OpenOptionsExt as _;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true).mode(0o600);
    Ok(dir.open_with(path.to_path()?, &options)?.into_std())
}

#[cfg(windows)]
fn create_private(dir: &Dir, path: &HostPath) -> Result<std::fs::File, FsFailure> {
    Ok(owner_only::create(dir, path.to_str()?)?)
}

#[cfg(not(any(unix, windows)))]
fn create_private(_dir: &Dir, _path: &HostPath) -> Result<std::fs::File, FsFailure> {
    Err(FsFailure::Unsupported(
        "owner-only creation is not available on this host",
    ))
}

/// The last name is opened by this call, not by cap-std, whose resolution follows a final link it meets.
#[cfg(unix)]
fn open_entry(dir: &Dir, path: &Path) -> Result<std::fs::File, FsFailure> {
    use rustix::fs::{Mode, OFlags, openat};
    let (parent, leaf) = match (path.parent(), path.file_name()) {
        (Some(parent), Some(leaf)) => (parent, leaf),
        _ => (Path::new(""), path.as_os_str()),
    };
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let opened = if parent.as_os_str().is_empty() {
        openat(dir, leaf, flags, Mode::empty())
    } else {
        openat(&dir.open_dir(parent)?, leaf, flags, Mode::empty())
    };
    Ok(std::fs::File::from(opened.map_err(|refused| {
        if refused == rustix::io::Errno::LOOP {
            io::Error::other(ENTRY_IS_LINK)
        } else {
            io::Error::from(refused)
        }
    })?))
}

/// Windows opens a link's own reparse point under `FILE_FLAG_OPEN_REPARSE_POINT`, so a link is refused after
/// opening, and opening a pipe or device there never waits on a peer.
#[cfg(windows)]
fn open_entry(dir: &Dir, path: &Path) -> Result<std::fs::File, FsFailure> {
    use cap_std::fs::OpenOptionsExt as _;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    };
    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    let opened = dir.open_with(path, &options)?.into_std();
    if opened.metadata()?.file_type().is_symlink() {
        return Err(io::Error::other(ENTRY_IS_LINK).into());
    }
    Ok(opened)
}

#[cfg(not(any(unix, windows)))]
fn open_entry(_dir: &Dir, _path: &Path) -> Result<std::fs::File, FsFailure> {
    Err(FsFailure::Unsupported(
        "opening an entry without following it is not available on this host",
    ))
}

fn kind(found: &cap_std::fs::Metadata) -> Kind {
    let found = found.file_type();
    if found.is_symlink() {
        Kind::Link
    } else if found.is_dir() {
        Kind::Dir
    } else if found.is_file() {
        Kind::File
    } else {
        Kind::Other
    }
}

fn measure(found: &cap_std::fs::Metadata, identity: String) -> Metadata {
    Metadata {
        kind: kind(found),
        size: if found.is_dir() { 0 } else { found.len() },
        modified_ms: found
            .modified()
            .ok()
            .and_then(|time| time.into_std().duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_millis() as i64),
        identity,
        read_only: found.permissions().readonly(),
    }
}

#[cfg(unix)]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the signature the Windows half shares"
)]
fn identity(
    _dir: &Dir,
    _path: &std::path::Path,
    found: &cap_std::fs::Metadata,
    _follow: bool,
) -> io::Result<String> {
    Ok(inode(found))
}

#[cfg(unix)]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the signature the Windows half shares"
)]
fn file_identity(_file: &std::fs::File, found: &cap_std::fs::Metadata) -> io::Result<String> {
    Ok(inode(found))
}

pub fn opened_identity(file: &std::fs::File) -> io::Result<String> {
    file_identity(file, &cap_std::fs::Metadata::from_file(file)?)
}

#[cfg(unix)]
fn inode(found: &cap_std::fs::Metadata) -> String {
    use cap_std::fs::MetadataExt as _;
    format!("{}:{}", found.dev(), found.ino())
}

#[cfg(windows)]
fn file_identity(file: &std::fs::File, _found: &cap_std::fs::Metadata) -> io::Result<String> {
    handle_identity(file)
}

/// Windows names a file only through an open handle, and opening one there never waits on a peer;
/// without `follow` the handle is the entry's own, a reparse point included, opened for no access.
#[cfg(windows)]
fn identity(
    dir: &Dir,
    path: &std::path::Path,
    found: &cap_std::fs::Metadata,
    follow: bool,
) -> io::Result<String> {
    use cap_std::fs::OpenOptionsExt as _;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    };
    if follow {
        return if found.is_dir() {
            handle_identity(&dir.open_dir(path)?)
        } else {
            handle_identity(&dir.open(path)?)
        };
    }
    let mut options = OpenOptions::new();
    options
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    handle_identity(&dir.open_with(path, &options)?)
}

#[cfg(windows)]
fn handle_identity(opened: &impl std::os::windows::io::AsHandle) -> io::Result<String> {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is open for the borrow and `info` is a valid out-pointer.
    let read =
        unsafe { GetFileInformationByHandle(opened.as_handle().as_raw_handle(), &raw mut info) };
    if read == 0 {
        return Err(io::Error::last_os_error());
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Ok(format!("{}:{index}", info.dwVolumeSerialNumber))
}
