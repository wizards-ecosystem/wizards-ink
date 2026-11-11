use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::path::PathBuf;

use cap_std::ambient_authority;
use cap_std::fs::{Dir, OpenOptions};

use super::{FsFailure, FsOutcome, FsReply, FsRequest, Handle, HostPath, Metadata, OpenMode};
use super::{bound_remainder, is_escape};

#[cfg(windows)]
mod owner_only;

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
                let mut options = OpenOptions::new();
                match mode {
                    OpenMode::Read => options.read(true),
                    OpenMode::Truncate => options.write(true).create(true).truncate(true),
                    OpenMode::Append => options.append(true).create(true),
                    OpenMode::CreateNew => options.write(true).create_new(true),
                };
                let file = self.dir(*dir)?.open_with(path.to_path()?, &options)?;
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
                let path = path.to_path()?;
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
                self.dir(*dir)?.create_dir_all(path.to_path()?)?;
                Ok(FsReply::Done)
            }
            FsRequest::Remove { dir, path, all } => {
                let dir = self.dir(*dir)?;
                let path = path.to_path()?;
                if *all {
                    dir.remove_dir_all(path)?;
                } else {
                    dir.remove_file(path)?;
                }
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
    opened: &impl std::os::fd::AsFd,
    _found: &cap_std::fs::Metadata,
) -> Result<String, FsFailure> {
    let stat = rustix::fs::fstat(opened).map_err(io::Error::from)?;
    Ok(format!("{}:{}", stat.st_dev, stat.st_ino))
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
