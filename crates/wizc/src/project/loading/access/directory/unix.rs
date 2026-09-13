use std::path::{Path, PathBuf};

#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
use std::ffi::OsStr;
#[cfg(any(target_os = "android", target_os = "linux"))]
use std::mem::offset_of;
#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
use std::mem::size_of;
#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
use std::os::unix::ffi::{OsStrExt, OsStringExt};
#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
use std::os::unix::io::{AsRawFd, FromRawFd};

use cap_std::fs::Dir;

#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
use crate::compiler_control::CompilerUsage;
use crate::compiler_control::{CompilerError, CompilerRequest};
#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
use crate::project::{join_path_with_request, path_extension_is_with_request};

use super::super::{InvalidSource, LoadFailure};
use super::{DiscoveryEntry, EntryError, PathKind};

#[cfg(any(target_os = "android", target_os = "linux"))]
const LINUX_DIRENT_RECLEN_OFFSET: usize = offset_of!(libc::dirent64, d_reclen);
#[cfg(any(target_os = "android", target_os = "linux"))]
const LINUX_DIRENT_NAME_OFFSET: usize = offset_of!(libc::dirent64, d_name);

#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
struct Scratch {
    words: Vec<u64>,
    admitted_native_bytes: usize,
}

#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
impl Scratch {
    fn new() -> Scratch {
        Scratch {
            words: Vec::new(),
            admitted_native_bytes: 0,
        }
    }

    fn grow(&mut self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let current = self.words.len();
        let next = if current == 0 {
            1
        } else {
            current.checked_mul(2).ok_or_else(|| overflow(request))?
        };
        let additional = next
            .checked_sub(current)
            .and_then(|words| words.checked_mul(size_of::<u64>()))
            .ok_or_else(|| overflow(request))?;
        let initialized = next
            .checked_mul(size_of::<u64>())
            .ok_or_else(|| overflow(request))?;
        request.control().charge(CompilerUsage {
            work: u64::try_from(initialized)
                .map_err(|_| overflow(request))?
                .checked_add(1)
                .ok_or_else(|| overflow(request))?,
            storage: u64::try_from(additional).map_err(|_| overflow(request))?,
            ..CompilerUsage::default()
        })?;

        self.words
            .try_reserve_exact(next - current)
            .map_err(|_| request.fail(CompilerError::AllocationFailed))?;
        self.words.resize(next, 0);
        request.poll()
    }

    fn byte_len(&self) -> usize {
        self.words.len() * size_of::<u64>()
    }

    fn as_mut_ptr(&mut self) -> *mut std::ffi::c_void {
        self.words.as_mut_ptr().cast()
    }

    fn as_ptr(&self) -> *const u8 {
        self.words.as_ptr().cast()
    }

    fn admit_native_write(&mut self, request: &CompilerRequest) -> Result<(), CompilerError> {
        // Repeated batches reuse the retained high-water permit; growth consumes more.
        let byte_len = self.byte_len();
        let additional = byte_len
            .checked_sub(self.admitted_native_bytes)
            .ok_or_else(|| overflow(request))?;
        request
            .control()
            .charge_work(u64::try_from(additional).map_err(|_| overflow(request))?)?;
        self.admitted_native_bytes = byte_len;
        Ok(())
    }

    #[cfg(any(target_os = "android", target_os = "linux"))]
    fn prefix(&self, length: usize) -> Option<&[u8]> {
        if length > self.byte_len() {
            return None;
        }
        // SAFETY: every word is initialized, and `length` stays within them.
        Some(unsafe { std::slice::from_raw_parts(self.as_ptr(), length) })
    }
}

#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
fn overflow(request: &CompilerRequest) -> CompilerError {
    request.fail(request.control().budget_error())
}

#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
pub(in crate::project) fn inspect_path(
    request: &CompilerRequest,
    path: &Path,
) -> Result<PathKind, EntryError> {
    let path = nul_path(request, path)?;
    let mut metadata = uninitialized_stat();
    loop {
        request.control().charge_work(1)?;
        // SAFETY: `path` is retained and NUL terminated; `metadata` is writable.
        let result = unsafe { libc::lstat(path.as_ptr().cast(), &mut metadata) };
        let error = (result < 0).then(std::io::Error::last_os_error);
        request.poll()?;
        if result == 0 {
            return Ok(kind_from_mode(metadata.st_mode));
        }
        let error = error.expect("failed lstat has a captured OS error");
        if error.raw_os_error() == Some(libc::EINTR) {
            continue;
        }
        return Err(EntryError::Io(error));
    }
}

#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
pub(in crate::project) fn inspect_path_follow(
    request: &CompilerRequest,
    path: &Path,
) -> Result<PathKind, EntryError> {
    let path = nul_path(request, path)?;
    let mut metadata = uninitialized_stat();
    loop {
        request.control().charge_work(1)?;
        // SAFETY: `path` is retained and NUL terminated; `metadata` is writable.
        let result = unsafe { libc::stat(path.as_ptr().cast(), &mut metadata) };
        let error = (result < 0).then(std::io::Error::last_os_error);
        request.poll()?;
        if result == 0 {
            return Ok(kind_from_mode(metadata.st_mode));
        }
        let error = error.expect("failed stat has a captured OS error");
        if error.raw_os_error() == Some(libc::EINTR) {
            continue;
        }
        return Err(EntryError::Io(error));
    }
}

#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
pub(in crate::project) fn open_directory_nofollow(
    request: &CompilerRequest,
    path: &Path,
) -> Result<cap_std::fs::Dir, EntryError> {
    let file = open_path(
        request,
        path,
        libc::O_RDONLY | libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW,
    )?;
    if kind_from_mode(fstat(request, &file)?.st_mode) != PathKind::Directory {
        return Err(EntryError::Io(std::io::ErrorKind::NotADirectory.into()));
    }
    Ok(cap_std::fs::Dir::from_std_file(file))
}

#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
pub(in crate::project) fn open_directory_follow(
    request: &CompilerRequest,
    path: &Path,
) -> Result<cap_std::fs::Dir, EntryError> {
    let file = open_path(
        request,
        path,
        libc::O_RDONLY | libc::O_CLOEXEC | libc::O_DIRECTORY,
    )?;
    if kind_from_mode(fstat(request, &file)?.st_mode) != PathKind::Directory {
        return Err(EntryError::Io(std::io::ErrorKind::NotADirectory.into()));
    }
    Ok(cap_std::fs::Dir::from_std_file(file))
}

#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
pub(in crate::project) fn open_file_follow(
    request: &CompilerRequest,
    path: &Path,
) -> Result<cap_std::fs::File, EntryError> {
    open_path(request, path, libc::O_RDONLY | libc::O_CLOEXEC).map(cap_std::fs::File::from_std)
}

#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
pub(in crate::project) fn open_file_nofollow(
    request: &CompilerRequest,
    path: &Path,
) -> Result<cap_std::fs::File, EntryError> {
    open_path(
        request,
        path,
        libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
    )
    .map(cap_std::fs::File::from_std)
}

#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
pub(in crate::project) fn file_is_regular(
    request: &CompilerRequest,
    file: &cap_std::fs::File,
) -> Result<bool, EntryError> {
    Ok(kind_from_mode(fstat(request, file)?.st_mode) == PathKind::Regular)
}

#[cfg(any(target_os = "android", target_os = "linux"))]
pub(in crate::project) fn canonical_file_path(
    request: &CompilerRequest,
    file: &cap_std::fs::File,
) -> Result<PathBuf, EntryError> {
    let link = proc_fd_path(request, file.as_raw_fd())?;
    let mut buffer = ByteBuffer::new();
    buffer.grow(request, 1)?;
    loop {
        buffer.admit_native_write(request)?;
        request.control().charge_work(1)?;
        // SAFETY: `link` is initialized and NUL terminated; `buffer` exposes
        // initialized writable storage for exactly its current length.
        let count = unsafe {
            libc::readlink(
                link.as_ptr().cast(),
                buffer.bytes.as_mut_ptr().cast(),
                buffer.bytes.len(),
            )
        };
        let error = (count < 0).then(std::io::Error::last_os_error);
        request.poll()?;
        if count < 0 {
            let error = error.expect("failed readlink has a captured OS error");
            if error.raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return Err(EntryError::Io(error));
        }
        let count = usize::try_from(count).map_err(|_| overflow(request))?;
        if count == buffer.bytes.len() {
            let required = count.checked_add(1).ok_or_else(|| overflow(request))?;
            buffer.grow(request, required)?;
            continue;
        }
        buffer.bytes.truncate(count);
        return Ok(PathBuf::from(std::ffi::OsString::from_vec(buffer.bytes)));
    }
}

#[cfg(target_os = "macos")]
pub(in crate::project) fn canonical_file_path(
    request: &CompilerRequest,
    file: &cap_std::fs::File,
) -> Result<PathBuf, EntryError> {
    let required = usize::try_from(libc::PATH_MAX).map_err(|_| overflow(request))?;
    let mut buffer = ByteBuffer::new();
    buffer.grow(request, required)?;
    buffer.admit_native_write(request)?;
    request.control().charge_work(1)?;
    // SAFETY: `buffer` has the platform-required PATH_MAX initialized bytes.
    let result =
        unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, buffer.bytes.as_mut_ptr()) };
    let error = (result < 0).then(std::io::Error::last_os_error);
    request.poll()?;
    if let Some(error) = error {
        return Err(EntryError::Io(error));
    }
    let Some(length) = buffer.bytes.iter().position(|byte| *byte == 0) else {
        return Err(invalid_directory_data());
    };
    request
        .control()
        .charge_work(u64::try_from(length + 1).map_err(|_| overflow(request))?)?;
    buffer.bytes.truncate(length);
    Ok(PathBuf::from(std::ffi::OsString::from_vec(buffer.bytes)))
}

#[cfg(not(any(target_os = "android", target_os = "linux", target_os = "macos")))]
pub(in crate::project) fn inspect_path(
    request: &CompilerRequest,
    _path: &Path,
) -> Result<PathKind, EntryError> {
    request.poll()?;
    Err(EntryError::Io(std::io::ErrorKind::Unsupported.into()))
}

#[cfg(not(any(target_os = "android", target_os = "linux", target_os = "macos")))]
pub(in crate::project) fn inspect_path_follow(
    request: &CompilerRequest,
    _path: &Path,
) -> Result<PathKind, EntryError> {
    request.poll()?;
    Err(EntryError::Io(std::io::ErrorKind::Unsupported.into()))
}

#[cfg(not(any(target_os = "android", target_os = "linux", target_os = "macos")))]
pub(in crate::project) fn open_directory_nofollow(
    request: &CompilerRequest,
    _path: &Path,
) -> Result<cap_std::fs::Dir, EntryError> {
    request.poll()?;
    Err(EntryError::Io(std::io::ErrorKind::Unsupported.into()))
}

#[cfg(not(any(target_os = "android", target_os = "linux", target_os = "macos")))]
pub(in crate::project) fn open_directory_follow(
    request: &CompilerRequest,
    _path: &Path,
) -> Result<cap_std::fs::Dir, EntryError> {
    request.poll()?;
    Err(EntryError::Io(std::io::ErrorKind::Unsupported.into()))
}

#[cfg(not(any(target_os = "android", target_os = "linux", target_os = "macos")))]
pub(in crate::project) fn open_file_follow(
    request: &CompilerRequest,
    _path: &Path,
) -> Result<cap_std::fs::File, EntryError> {
    request.poll()?;
    Err(EntryError::Io(std::io::ErrorKind::Unsupported.into()))
}

#[cfg(not(any(target_os = "android", target_os = "linux", target_os = "macos")))]
pub(in crate::project) fn open_file_nofollow(
    request: &CompilerRequest,
    _path: &Path,
) -> Result<cap_std::fs::File, EntryError> {
    request.poll()?;
    Err(EntryError::Io(std::io::ErrorKind::Unsupported.into()))
}

#[cfg(not(any(target_os = "android", target_os = "linux", target_os = "macos")))]
pub(in crate::project) fn file_is_regular(
    request: &CompilerRequest,
    _file: &cap_std::fs::File,
) -> Result<bool, EntryError> {
    request.poll()?;
    Err(EntryError::Io(std::io::ErrorKind::Unsupported.into()))
}

#[cfg(not(any(target_os = "android", target_os = "linux", target_os = "macos")))]
pub(in crate::project) fn canonical_file_path(
    request: &CompilerRequest,
    _file: &cap_std::fs::File,
) -> Result<PathBuf, EntryError> {
    request.poll()?;
    Err(EntryError::Io(std::io::ErrorKind::Unsupported.into()))
}

#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
fn nul_path(request: &CompilerRequest, path: &Path) -> Result<Vec<u8>, CompilerError> {
    let bytes = path.as_os_str().as_bytes();
    let required = bytes
        .len()
        .checked_add(1)
        .ok_or_else(|| overflow(request))?;
    let capacity = required.max(4);
    let work = u64::try_from(bytes.len())
        .ok()
        .and_then(|work| work.checked_mul(2))
        .and_then(|work| work.checked_add(2))
        .ok_or_else(|| overflow(request))?;
    request.control().charge(CompilerUsage {
        work,
        storage: u64::try_from(capacity).map_err(|_| overflow(request))?,
        ..CompilerUsage::default()
    })?;
    if bytes.contains(&0) {
        return Err(request.fail(CompilerError::Invalidated));
    }
    let mut output = Vec::new();
    output
        .try_reserve_exact(capacity)
        .map_err(|_| request.fail(CompilerError::AllocationFailed))?;
    output.extend_from_slice(bytes);
    output.push(0);
    request.poll()?;
    Ok(output)
}

#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
fn open_path(
    request: &CompilerRequest,
    path: &Path,
    flags: libc::c_int,
) -> Result<std::fs::File, EntryError> {
    let path = nul_path(request, path)?;
    request.control().charge_work(1)?;
    loop {
        request.control().charge_work(1)?;
        // SAFETY: `path` is retained and NUL terminated. No creation flag is present.
        let fd = unsafe { libc::open(path.as_ptr().cast(), flags) };
        let error = (fd < 0).then(std::io::Error::last_os_error);
        request.poll()?;
        if fd >= 0 {
            // SAFETY: `open` returned a fresh valid owned descriptor.
            return Ok(unsafe { std::fs::File::from_raw_fd(fd) });
        }
        let error = error.expect("failed open has a captured OS error");
        if error.raw_os_error() == Some(libc::EINTR) {
            continue;
        }
        return Err(EntryError::Io(error));
    }
}

#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
fn fstat(
    request: &CompilerRequest,
    file: &(impl AsRawFd + ?Sized),
) -> Result<libc::stat, EntryError> {
    let mut metadata = uninitialized_stat();
    loop {
        request.control().charge_work(1)?;
        // SAFETY: the descriptor remains borrowed and `metadata` is writable.
        let result = unsafe { libc::fstat(file.as_raw_fd(), &mut metadata) };
        let error = (result < 0).then(std::io::Error::last_os_error);
        request.poll()?;
        if result == 0 {
            return Ok(metadata);
        }
        let error = error.expect("failed fstat has a captured OS error");
        if error.raw_os_error() == Some(libc::EINTR) {
            continue;
        }
        return Err(EntryError::Io(error));
    }
}

#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
fn uninitialized_stat() -> libc::stat {
    // SAFETY: all bytes are initialized before any field is read.
    unsafe { std::mem::zeroed() }
}

#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
fn kind_from_mode(mode: libc::mode_t) -> PathKind {
    match mode & libc::S_IFMT {
        libc::S_IFDIR => PathKind::Directory,
        libc::S_IFREG => PathKind::Regular,
        libc::S_IFLNK => PathKind::Symlink,
        _ => PathKind::Other,
    }
}

#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
struct ByteBuffer {
    bytes: Vec<u8>,
    admitted_native_bytes: usize,
}

#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
impl ByteBuffer {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            admitted_native_bytes: 0,
        }
    }

    fn grow(&mut self, request: &CompilerRequest, required: usize) -> Result<(), CompilerError> {
        let current = self.bytes.len();
        let next = required.max(current.checked_mul(2).ok_or_else(|| overflow(request))?);
        let additional = next.checked_sub(current).ok_or_else(|| overflow(request))?;
        let work = additional
            .checked_add(current)
            .and_then(|work| work.checked_add(usize::from(current == 0)))
            .ok_or_else(|| overflow(request))?;
        request.control().charge(CompilerUsage {
            work: u64::try_from(work).map_err(|_| overflow(request))?,
            storage: u64::try_from(additional).map_err(|_| overflow(request))?,
            ..CompilerUsage::default()
        })?;
        self.bytes
            .try_reserve_exact(additional)
            .map_err(|_| request.fail(CompilerError::AllocationFailed))?;
        self.bytes.resize(next, 0);
        request.poll()
    }

    fn admit_native_write(&mut self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let additional = self
            .bytes
            .len()
            .checked_sub(self.admitted_native_bytes)
            .ok_or_else(|| overflow(request))?;
        request.work(u64::try_from(additional).map_err(|_| overflow(request))?)?;
        self.admitted_native_bytes = self.bytes.len();
        Ok(())
    }
}

#[cfg(any(target_os = "android", target_os = "linux"))]
fn proc_fd_path(
    request: &CompilerRequest,
    fd: std::os::fd::RawFd,
) -> Result<[u8; 64], CompilerError> {
    let mut output = [0; 64];
    let prefix = b"/proc/self/fd/";
    output[..prefix.len()].copy_from_slice(prefix);
    let mut value = u32::try_from(fd).map_err(|_| request.fail(CompilerError::Invalidated))?;
    let mut digits = [0; 10];
    let mut count = 0usize;
    loop {
        digits[count] = b'0' + (value % 10) as u8;
        count += 1;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    let length = prefix
        .len()
        .checked_add(count)
        .ok_or_else(|| overflow(request))?;
    for index in 0..count {
        output[prefix.len() + index] = digits[count - index - 1];
    }
    request.work(u64::try_from(length).map_err(|_| overflow(request))?)?;
    Ok(output)
}

#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
fn readable_directory(
    request: &CompilerRequest,
    directory: &Dir,
) -> Result<std::os::fd::OwnedFd, EntryError> {
    use rustix::fs::{Mode, OFlags, openat};
    use rustix::io::Errno;

    request
        .control()
        .charge_work(1)
        .map_err(EntryError::Compiler)?;
    loop {
        request.poll().map_err(EntryError::Compiler)?;
        request
            .control()
            .charge_work(1)
            .map_err(EntryError::Compiler)?;
        match openat(
            directory,
            c".",
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(readable) => {
                request.poll().map_err(EntryError::Compiler)?;
                return Ok(readable);
            }
            Err(Errno::INTR) => continue,
            Err(error) => return Err(EntryError::Io(std::io::Error::from(error))),
        }
    }
}

#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
fn selected_path(
    request: &CompilerRequest,
    base: &Path,
    name: &[u8],
) -> Result<Option<PathBuf>, EntryError> {
    let name = OsStr::from_bytes(name);
    if !path_extension_is_with_request(request, Path::new(name), "wzi")
        .map_err(EntryError::Compiler)?
    {
        return Ok(None);
    }
    join_path_with_request(request, base, Path::new(name))
        .map(Some)
        .map_err(EntryError::Compiler)
}

#[cfg(not(any(target_os = "android", target_os = "linux", target_os = "macos")))]
pub(in crate::project::loading::access) fn for_each_path(
    request: &CompilerRequest,
    _directory: &Dir,
    _base: &Path,
    _failure: LoadFailure,
    _invalid_source: InvalidSource,
    _visit: &mut dyn FnMut(PathBuf) -> Result<(), CompilerError>,
) -> Result<(), EntryError> {
    request.poll().map_err(EntryError::Compiler)?;
    Err(EntryError::Io(std::io::ErrorKind::Unsupported.into()))
}

#[cfg(any(target_os = "android", target_os = "linux"))]
pub(in crate::project::loading::access) fn for_each_path(
    request: &CompilerRequest,
    directory: &Dir,
    base: &Path,
    _failure: LoadFailure,
    _invalid_source: InvalidSource,
    visit: &mut dyn FnMut(PathBuf) -> Result<(), CompilerError>,
) -> Result<(), EntryError> {
    use std::os::fd::AsRawFd;

    let readable = readable_directory(request, directory)?;
    let mut scratch = Scratch::new();
    scratch.grow(request).map_err(EntryError::Compiler)?;

    loop {
        request.poll().map_err(EntryError::Compiler)?;
        scratch
            .admit_native_write(request)
            .map_err(EntryError::Compiler)?;
        // SAFETY: the directory fd stays borrowed and `scratch` exposes its
        // initialized allocation and byte length for the kernel to overwrite.
        let count = unsafe {
            libc::syscall(
                libc::SYS_getdents64,
                readable.as_raw_fd(),
                scratch.as_mut_ptr(),
                scratch.byte_len(),
            )
        };
        let error = (count < 0).then(std::io::Error::last_os_error);
        request.poll().map_err(EntryError::Compiler)?;

        if count == 0 {
            return Ok(());
        }
        if count < 0 {
            let error = error.expect("failed directory query has a captured OS error");
            match error.raw_os_error() {
                Some(libc::EINVAL) => {
                    scratch.grow(request).map_err(EntryError::Compiler)?;
                    continue;
                }
                Some(libc::EINTR) => {
                    request
                        .control()
                        .charge_work(1)
                        .map_err(EntryError::Compiler)?;
                    continue;
                }
                _ => return Err(EntryError::Io(error)),
            }
        }

        let initialized = usize::try_from(count).map_err(|_| invalid_directory_data())?;
        parse_linux_batch(request, &scratch, initialized, base, visit)?;
    }
}

#[cfg(any(target_os = "android", target_os = "linux"))]
pub(in crate::project) fn for_each_discovery_entry(
    request: &CompilerRequest,
    directory: &Dir,
    base: &Path,
    _failure: LoadFailure,
    visit: &mut dyn FnMut(DiscoveryEntry) -> Result<(), CompilerError>,
) -> Result<(), EntryError> {
    let readable = readable_directory(request, directory)?;
    let mut scratch = Scratch::new();
    scratch.grow(request).map_err(EntryError::Compiler)?;

    loop {
        request.poll().map_err(EntryError::Compiler)?;
        scratch
            .admit_native_write(request)
            .map_err(EntryError::Compiler)?;
        // SAFETY: the directory fd stays borrowed and `scratch` exposes its
        // initialized allocation and byte length for the kernel to overwrite.
        let count = unsafe {
            libc::syscall(
                libc::SYS_getdents64,
                readable.as_raw_fd(),
                scratch.as_mut_ptr(),
                scratch.byte_len(),
            )
        };
        let error = (count < 0).then(std::io::Error::last_os_error);
        request.poll().map_err(EntryError::Compiler)?;

        if count == 0 {
            return Ok(());
        }
        if count < 0 {
            let error = error.expect("failed directory query has a captured OS error");
            match error.raw_os_error() {
                Some(libc::EINVAL) => {
                    scratch.grow(request).map_err(EntryError::Compiler)?;
                    continue;
                }
                Some(libc::EINTR) => {
                    request.control().charge_work(1)?;
                    continue;
                }
                _ => return Err(EntryError::Io(error)),
            }
        }

        let initialized = usize::try_from(count).map_err(|_| invalid_directory_data())?;
        parse_linux_discovery_batch(
            request,
            &scratch,
            initialized,
            readable.as_raw_fd(),
            base,
            visit,
        )?;
    }
}

#[cfg(any(target_os = "android", target_os = "linux"))]
fn parse_linux_discovery_batch(
    request: &CompilerRequest,
    scratch: &Scratch,
    initialized: usize,
    directory_fd: std::os::fd::RawFd,
    base: &Path,
    visit: &mut dyn FnMut(DiscoveryEntry) -> Result<(), CompilerError>,
) -> Result<(), EntryError> {
    let bytes = scratch
        .prefix(initialized)
        .ok_or_else(invalid_directory_data)?;
    let header_work = u64::try_from(LINUX_DIRENT_NAME_OFFSET).map_err(|_| overflow(request))?;
    let mut offset = 0usize;

    while offset < bytes.len() {
        request.control().charge_work(header_work)?;
        let header_end = offset
            .checked_add(LINUX_DIRENT_NAME_OFFSET)
            .filter(|end| *end <= bytes.len())
            .ok_or_else(invalid_directory_data)?;
        let record_length_offset = offset
            .checked_add(LINUX_DIRENT_RECLEN_OFFSET)
            .ok_or_else(invalid_directory_data)?;
        let record_length_end = record_length_offset
            .checked_add(size_of::<u16>())
            .filter(|end| *end <= header_end)
            .ok_or_else(invalid_directory_data)?;
        let record_length = usize::from(u16::from_ne_bytes(
            bytes[record_length_offset..record_length_end]
                .try_into()
                .map_err(|_| invalid_directory_data())?,
        ));
        let name_bytes = record_length
            .checked_sub(LINUX_DIRENT_NAME_OFFSET)
            .filter(|bytes| *bytes > 0)
            .ok_or_else(invalid_directory_data)?;
        let record_end = offset
            .checked_add(record_length)
            .filter(|end| *end <= bytes.len())
            .ok_or_else(invalid_directory_data)?;
        request
            .control()
            .charge_work(u64::try_from(name_bytes).map_err(|_| overflow(request))?)?;
        let record_name = &bytes[header_end..record_end];
        let name_end = record_name
            .iter()
            .position(|byte| *byte == 0)
            .ok_or_else(invalid_directory_data)?;
        let name = &record_name[..name_end];

        if name != b"." && name != b".." {
            match entry_kind_at(request, directory_fd, name)? {
                PathKind::Directory => {
                    let path =
                        join_path_with_request(request, base, Path::new(OsStr::from_bytes(name)))?;
                    visit(DiscoveryEntry::Directory(path))?;
                }
                PathKind::Regular => {
                    if let Some(path) = selected_path(request, base, name)? {
                        visit(DiscoveryEntry::Source(path))?;
                    }
                }
                PathKind::Symlink | PathKind::Other => {}
            }
        }
        offset = record_end;
    }
    Ok(())
}

#[cfg(any(target_os = "android", target_os = "linux"))]
fn parse_linux_batch(
    request: &CompilerRequest,
    scratch: &Scratch,
    initialized: usize,
    base: &Path,
    visit: &mut dyn FnMut(PathBuf) -> Result<(), CompilerError>,
) -> Result<(), EntryError> {
    let bytes = scratch
        .prefix(initialized)
        .ok_or_else(invalid_directory_data)?;
    let header_work = u64::try_from(LINUX_DIRENT_NAME_OFFSET).map_err(|_| overflow(request))?;
    let mut offset = 0usize;

    while offset < bytes.len() {
        request
            .control()
            .charge_work(header_work)
            .map_err(EntryError::Compiler)?;
        let header_end = offset
            .checked_add(LINUX_DIRENT_NAME_OFFSET)
            .filter(|end| *end <= bytes.len())
            .ok_or_else(invalid_directory_data)?;
        let record_length_offset = offset
            .checked_add(LINUX_DIRENT_RECLEN_OFFSET)
            .ok_or_else(invalid_directory_data)?;
        let record_length_end = record_length_offset
            .checked_add(size_of::<u16>())
            .filter(|end| *end <= header_end)
            .ok_or_else(invalid_directory_data)?;
        let record_length = usize::from(u16::from_ne_bytes(
            bytes[record_length_offset..record_length_end]
                .try_into()
                .map_err(|_| invalid_directory_data())?,
        ));
        let name_bytes = record_length
            .checked_sub(LINUX_DIRENT_NAME_OFFSET)
            .filter(|bytes| *bytes > 0)
            .ok_or_else(invalid_directory_data)?;
        let record_end = offset
            .checked_add(record_length)
            .filter(|end| *end <= bytes.len())
            .ok_or_else(invalid_directory_data)?;
        request
            .control()
            .charge_work(u64::try_from(name_bytes).map_err(|_| overflow(request))?)
            .map_err(EntryError::Compiler)?;

        let record_name = &bytes[header_end..record_end];
        let name_end = record_name
            .iter()
            .position(|byte| *byte == 0)
            .ok_or_else(invalid_directory_data)?;
        let name = &record_name[..name_end];
        if name != b"."
            && name != b".."
            && let Some(path) = selected_path(request, base, name)?
        {
            visit(path).map_err(EntryError::Compiler)?;
        }
        offset = record_end;
    }

    Ok(())
}

#[cfg(target_os = "macos")]
pub(in crate::project::loading::access) fn for_each_path(
    request: &CompilerRequest,
    directory: &Dir,
    base: &Path,
    _failure: LoadFailure,
    _invalid_source: InvalidSource,
    visit: &mut dyn FnMut(PathBuf) -> Result<(), CompilerError>,
) -> Result<(), EntryError> {
    use std::os::fd::AsRawFd;

    let readable = readable_directory(request, directory)?;
    let mut attributes = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: libc::ATTR_CMN_RETURNED_ATTRS | libc::ATTR_CMN_NAME,
        volattr: 0,
        dirattr: 0,
        fileattr: 0,
        forkattr: 0,
    };
    let mut scratch = Scratch::new();
    scratch.grow(request).map_err(EntryError::Compiler)?;

    loop {
        request.poll().map_err(EntryError::Compiler)?;
        scratch
            .admit_native_write(request)
            .map_err(EntryError::Compiler)?;
        // SAFETY: the directory fd remains borrowed for the call, `attributes`
        // is initialized, and `scratch` exposes its live allocation and size.
        let count = unsafe {
            libc::getattrlistbulk(
                readable.as_raw_fd(),
                (&mut attributes as *mut libc::attrlist).cast(),
                scratch.as_mut_ptr(),
                scratch.byte_len(),
                0,
            )
        };
        let error = (count < 0).then(std::io::Error::last_os_error);
        request.poll().map_err(EntryError::Compiler)?;
        if count == 0 {
            return Ok(());
        }
        if count < 0 {
            let error = error.expect("failed directory query has a captured OS error");
            match error.raw_os_error() {
                Some(libc::ERANGE) => {
                    scratch.grow(request).map_err(EntryError::Compiler)?;
                    continue;
                }
                Some(libc::EINTR) => {
                    request
                        .control()
                        .charge_work(1)
                        .map_err(EntryError::Compiler)?;
                    continue;
                }
                _ => return Err(EntryError::Io(error)),
            }
        }

        let count = usize::try_from(count).map_err(|_| invalid_directory_data())?;
        let mut records = AppleRecords::new(request, &scratch, count);
        while let Some(name) = records.next()? {
            request
                .control()
                .charge_work(1)
                .map_err(EntryError::Compiler)?;
            let Some(path) = selected_path(request, base, name)? else {
                continue;
            };
            visit(path).map_err(EntryError::Compiler)?;
        }
    }
}

#[cfg(target_os = "macos")]
pub(in crate::project) fn for_each_discovery_entry(
    request: &CompilerRequest,
    directory: &Dir,
    base: &Path,
    _failure: LoadFailure,
    visit: &mut dyn FnMut(DiscoveryEntry) -> Result<(), CompilerError>,
) -> Result<(), EntryError> {
    let readable = readable_directory(request, directory)?;
    let mut attributes = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: libc::ATTR_CMN_RETURNED_ATTRS | libc::ATTR_CMN_NAME,
        volattr: 0,
        dirattr: 0,
        fileattr: 0,
        forkattr: 0,
    };
    let mut scratch = Scratch::new();
    scratch.grow(request)?;

    loop {
        request.poll()?;
        scratch.admit_native_write(request)?;
        // SAFETY: the directory fd remains borrowed for the call, `attributes`
        // is initialized, and `scratch` exposes its live allocation and size.
        let count = unsafe {
            libc::getattrlistbulk(
                readable.as_raw_fd(),
                (&mut attributes as *mut libc::attrlist).cast(),
                scratch.as_mut_ptr(),
                scratch.byte_len(),
                0,
            )
        };
        let error = (count < 0).then(std::io::Error::last_os_error);
        request.poll()?;
        if count == 0 {
            return Ok(());
        }
        if count < 0 {
            let error = error.expect("failed directory query has a captured OS error");
            match error.raw_os_error() {
                Some(libc::ERANGE) => {
                    scratch.grow(request)?;
                    continue;
                }
                Some(libc::EINTR) => {
                    request.control().charge_work(1)?;
                    continue;
                }
                _ => return Err(EntryError::Io(error)),
            }
        }

        let count = usize::try_from(count).map_err(|_| invalid_directory_data())?;
        let mut records = AppleRecords::new(request, &scratch, count);
        while let Some(name) = records.next()? {
            request.control().charge_work(1)?;
            match entry_kind_at(request, readable.as_raw_fd(), name)? {
                PathKind::Directory => {
                    let path =
                        join_path_with_request(request, base, Path::new(OsStr::from_bytes(name)))?;
                    visit(DiscoveryEntry::Directory(path))?;
                }
                PathKind::Regular => {
                    if let Some(path) = selected_path(request, base, name)? {
                        visit(DiscoveryEntry::Source(path))?;
                    }
                }
                PathKind::Symlink | PathKind::Other => {}
            }
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "linux", target_os = "macos")))]
pub(in crate::project) fn for_each_discovery_entry(
    request: &CompilerRequest,
    _directory: &Dir,
    _base: &Path,
    _failure: LoadFailure,
    _visit: &mut dyn FnMut(DiscoveryEntry) -> Result<(), CompilerError>,
) -> Result<(), EntryError> {
    request.poll()?;
    Err(EntryError::Io(std::io::ErrorKind::Unsupported.into()))
}

#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
fn entry_kind_at(
    request: &CompilerRequest,
    directory_fd: std::os::fd::RawFd,
    name: &[u8],
) -> Result<PathKind, EntryError> {
    let capacity = name
        .len()
        .checked_add(1)
        .ok_or_else(|| overflow(request))?
        .max(4);
    let work = u64::try_from(name.len())
        .ok()
        .and_then(|work| work.checked_add(2))
        .ok_or_else(|| overflow(request))?;
    request.control().charge(CompilerUsage {
        work,
        storage: u64::try_from(capacity).map_err(|_| overflow(request))?,
        ..CompilerUsage::default()
    })?;
    let mut terminated = Vec::new();
    terminated
        .try_reserve_exact(capacity)
        .map_err(|_| request.fail(CompilerError::AllocationFailed))?;
    terminated.extend_from_slice(name);
    terminated.push(0);
    request.poll()?;

    let mut metadata = uninitialized_stat();
    loop {
        request.control().charge_work(1)?;
        // SAFETY: the directory fd stays borrowed, `terminated` is retained and
        // NUL terminated, and `metadata` is writable.
        let result = unsafe {
            libc::fstatat(
                directory_fd,
                terminated.as_ptr().cast(),
                &mut metadata,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        let error = (result < 0).then(std::io::Error::last_os_error);
        request.poll()?;
        if result == 0 {
            return Ok(kind_from_mode(metadata.st_mode));
        }
        let error = error.expect("failed fstatat has a captured OS error");
        if error.raw_os_error() == Some(libc::EINTR) {
            continue;
        }
        return Err(EntryError::Io(error));
    }
}

#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
fn invalid_directory_data() -> EntryError {
    EntryError::Io(std::io::ErrorKind::InvalidData.into())
}

#[cfg(target_os = "macos")]
struct AppleRecords<'a> {
    request: &'a CompilerRequest,
    scratch: &'a Scratch,
    remaining: usize,
    offset: usize,
}

#[cfg(target_os = "macos")]
impl<'a> AppleRecords<'a> {
    fn new(request: &'a CompilerRequest, scratch: &'a Scratch, count: usize) -> AppleRecords<'a> {
        AppleRecords {
            request,
            scratch,
            remaining: count,
            offset: 0,
        }
    }

    fn next(&mut self) -> Result<Option<&'a [u8]>, EntryError> {
        if self.remaining == 0 {
            return Ok(None);
        }

        const RETURNED_ATTRIBUTES_BYTES: usize = 5 * size_of::<u32>();
        const REFERENCE_BYTES: usize = size_of::<i32>() + size_of::<u32>();

        let record_start = self.offset;
        let record_length =
            usize::try_from(self.read_u32(record_start)?).map_err(|_| invalid_directory_data())?;
        let record_end = record_start
            .checked_add(record_length)
            .filter(|end| *end <= self.scratch.byte_len())
            .ok_or_else(invalid_directory_data)?;
        let reference = record_start
            .checked_add(size_of::<u32>() + RETURNED_ATTRIBUTES_BYTES)
            .filter(|start| {
                start
                    .checked_add(REFERENCE_BYTES)
                    .is_some_and(|end| end <= record_end)
            })
            .ok_or_else(invalid_directory_data)?;
        let returned_common = self.read_u32(record_start + size_of::<u32>())?;
        if returned_common & libc::ATTR_CMN_NAME == 0 {
            return Err(invalid_directory_data());
        }

        let data_offset = self.read_i32(reference)?;
        let data_offset = usize::try_from(data_offset).map_err(|_| invalid_directory_data())?;
        let name_length = usize::try_from(self.read_u32(reference + size_of::<i32>())?)
            .map_err(|_| invalid_directory_data())?;
        let name_start = reference
            .checked_add(data_offset)
            .filter(|start| *start >= reference + REFERENCE_BYTES)
            .ok_or_else(invalid_directory_data)?;
        let name_end = name_start
            .checked_add(name_length)
            .filter(|end| *end <= record_end)
            .ok_or_else(invalid_directory_data)?;
        if name_length == 0 || self.read_u8(name_end - 1)? != 0 {
            return Err(invalid_directory_data());
        }

        self.offset = record_end;
        self.remaining -= 1;
        // SAFETY: `getattrlistbulk` initialized the validated name range in
        // `scratch`; it remains borrowed and unchanged for this iterator.
        let name = unsafe {
            std::slice::from_raw_parts(self.scratch.as_ptr().add(name_start), name_length - 1)
        };
        Ok(Some(name))
    }

    fn read_u32(&self, offset: usize) -> Result<u32, EntryError> {
        self.read(offset)
    }

    fn read_i32(&self, offset: usize) -> Result<i32, EntryError> {
        self.read(offset)
    }

    fn read<T: Copy>(&self, offset: usize) -> Result<T, EntryError> {
        let _end = offset
            .checked_add(size_of::<T>())
            .filter(|end| *end <= self.scratch.byte_len())
            .ok_or_else(invalid_directory_data)?;
        self.request
            .control()
            .charge_work(u64::try_from(size_of::<T>()).map_err(|_| overflow(self.request))?)
            .map_err(EntryError::Compiler)?;
        // SAFETY: `getattrlistbulk` initialized each field in every returned
        // record; the bounds check keeps this unaligned read in the allocation.
        Ok(unsafe {
            self.scratch
                .as_ptr()
                .add(offset)
                .cast::<T>()
                .read_unaligned()
        })
    }

    fn read_u8(&self, offset: usize) -> Result<u8, EntryError> {
        if offset >= self.scratch.byte_len() {
            return Err(invalid_directory_data());
        }
        self.request
            .control()
            .charge_work(1)
            .map_err(EntryError::Compiler)?;
        // SAFETY: the offset lies in the initialized returned record.
        Ok(unsafe { self.scratch.as_ptr().add(offset).read() })
    }
}

#[cfg(all(
    test,
    any(target_os = "android", target_os = "linux", target_os = "macos")
))]
mod scratch_tests {
    use crate::compiler_control::{CompilerLimits, CompilerProfile};

    use super::*;

    fn request(work: u64, storage: u64) -> CompilerRequest {
        CompilerRequest::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        )
    }

    fn grow_and_admit_twice(
        request: &CompilerRequest,
        scratch: &mut Scratch,
    ) -> Result<(), CompilerError> {
        scratch.grow(request)?;
        scratch.admit_native_write(request)?;
        scratch.grow(request)?;
        scratch.admit_native_write(request)
    }

    #[test]
    fn native_retry_admits_the_evolving_scratch_capacity() {
        let measured = CompilerRequest::new(CompilerProfile::default());
        let mut scratch = Scratch::new();
        grow_and_admit_twice(&measured, &mut scratch).unwrap();
        let usage = measured.usage();
        assert_eq!(scratch.byte_len(), 16);
        assert_eq!(usage.work, 42);
        assert_eq!(usage.storage, 16);
        scratch.admit_native_write(&measured).unwrap();
        assert_eq!(measured.usage(), usage);
        measured.try_publish().unwrap();

        let exact = request(usage.work, usage.storage);
        grow_and_admit_twice(&exact, &mut Scratch::new()).unwrap();
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();

        let limited = request(usage.work - 1, usage.storage);
        let error = grow_and_admit_twice(&limited, &mut Scratch::new()).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(limited.poll(), Err(error));
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::os::unix::ffi::OsStringExt;

    use cap_std::ambient_authority;

    use crate::compiler_control::{CompilerLimits, CompilerProfile};

    use super::*;

    fn request(work: u64, storage: u64) -> CompilerRequest {
        CompilerRequest::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        )
    }

    fn fixture(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "wizzy-native-directory-{name}-{}",
            std::process::id()
        ))
    }

    fn open(path: &Path) -> Dir {
        Dir::open_ambient_dir(path, ambient_authority()).unwrap()
    }

    fn enumerate(
        request: &CompilerRequest,
        directory: &Path,
        visit: &mut dyn FnMut(PathBuf) -> Result<(), CompilerError>,
    ) -> Result<(), EntryError> {
        let opened = open(directory);
        for_each_path(
            request,
            &opened,
            directory,
            LoadFailure::Stop,
            InvalidSource::Reject,
            visit,
        )
    }

    #[test]
    fn raw_names_are_preserved() {
        let directory = fixture("raw-name");
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let raw = std::ffi::OsString::from_vec(b"bad\xff.wzi".to_vec());
        std::fs::write(directory.join(&raw), "let x = 1\n").unwrap();
        std::fs::write(directory.join("later.wzi"), "let x = 2\n").unwrap();
        std::fs::write(directory.join(".wzi"), "let x = 3\n").unwrap();
        std::fs::write(directory.join("upper.WZI"), "let x = 4\n").unwrap();
        std::fs::write(directory.join("trailing.wzi."), "let x = 5\n").unwrap();

        let request = CompilerRequest::new(CompilerProfile::default());
        let mut visited = Vec::new();
        enumerate(&request, &directory, &mut |path| {
            visited.push(path);
            Ok(())
        })
        .unwrap();
        assert_eq!(visited.len(), 2);
        assert!(
            visited
                .iter()
                .any(|path| path.file_name() == Some(raw.as_os_str()))
        );
        request.try_publish().unwrap();

        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn entry_creation_order_does_not_change_the_directory_bill() {
        let forward = fixture("order-forward");
        let reverse = fixture("order-reverse");
        let _ = std::fs::remove_dir_all(&forward);
        let _ = std::fs::remove_dir_all(&reverse);
        std::fs::create_dir_all(&forward).unwrap();
        std::fs::create_dir_all(&reverse).unwrap();

        let short = "short";
        let long = "l".repeat(240);
        std::fs::write(forward.join(short), "short\n").unwrap();
        std::fs::write(forward.join(&long), "long\n").unwrap();
        std::fs::write(reverse.join(&long), "long\n").unwrap();
        std::fs::write(reverse.join(short), "short\n").unwrap();

        let forward_request = CompilerRequest::new(CompilerProfile::default());
        enumerate(&forward_request, &forward, &mut |_| {
            panic!("a non-source entry reached the visitor")
        })
        .unwrap();
        let forward_usage = forward_request.usage();
        forward_request.try_publish().unwrap();

        let reverse_request = CompilerRequest::new(CompilerProfile::default());
        enumerate(&reverse_request, &reverse, &mut |_| {
            panic!("a non-source entry reached the visitor")
        })
        .unwrap();
        assert_eq!(reverse_request.usage(), forward_usage);
        reverse_request.try_publish().unwrap();

        std::fs::remove_dir_all(forward).unwrap();
        std::fs::remove_dir_all(reverse).unwrap();
    }

    #[test]
    fn truncated_native_record_is_precharged_and_rejected() {
        let scratch = Scratch {
            words: vec![0],
            admitted_native_bytes: 0,
        };
        let measured = CompilerRequest::new(CompilerProfile::default());
        let mut visited = false;
        let error = parse_linux_batch(&measured, &scratch, 1, Path::new("."), &mut |_| {
            visited = true;
            Ok(())
        })
        .unwrap_err();
        let EntryError::Io(error) = error else {
            panic!("malformed native data became a compiler error")
        };
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert!(!visited);
        assert_eq!(
            measured.usage().work,
            u64::try_from(LINUX_DIRENT_NAME_OFFSET).unwrap()
        );
        measured.try_publish().unwrap();

        let limited = request(measured.usage().work - 1, CompilerLimits::V1.storage);
        let error =
            parse_linux_batch(&limited, &scratch, 1, Path::new("."), &mut |_| Ok(())).unwrap_err();
        let EntryError::Compiler(error) = error else {
            panic!("record precharge refusal became an I/O error")
        };
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(limited.poll(), Err(error));
    }

    #[test]
    fn scratch_and_selected_paths_have_exact_storage_refusal() {
        let directory = fixture("limits");
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("main.wzi"), "let x = 1\n").unwrap();

        let measured = CompilerRequest::new(CompilerProfile::default());
        let mut measured_paths = Vec::new();
        enumerate(&measured, &directory, &mut |path| {
            measured_paths.push(path);
            Ok(())
        })
        .unwrap();
        assert_eq!(measured_paths.len(), 1);
        let usage = measured.usage();
        measured.try_publish().unwrap();

        let exact = request(usage.work, usage.storage);
        let mut exact_paths = Vec::new();
        enumerate(&exact, &directory, &mut |path| {
            exact_paths.push(path);
            Ok(())
        })
        .unwrap();
        assert_eq!(exact_paths, measured_paths);
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();

        let work_limited = request(usage.work - 1, usage.storage);
        let error = enumerate(&work_limited, &directory, &mut |_| Ok(())).unwrap_err();
        let EntryError::Compiler(error) = error else {
            panic!("work refusal became an I/O error")
        };
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(work_limited.poll(), Err(error));

        let storage_limited = request(usage.work, usage.storage - 1);
        let mut limited_paths = Vec::new();
        let error = enumerate(&storage_limited, &directory, &mut |path| {
            limited_paths.push(path);
            Ok(())
        })
        .unwrap_err();
        let EntryError::Compiler(error) = error else {
            panic!("storage refusal became an I/O error")
        };
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert!(limited_paths.is_empty());
        assert_eq!(storage_limited.poll(), Err(error));

        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn callback_cancellation_after_materialization_is_sticky() {
        let directory = fixture("callback-cancel");
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("main.wzi"), "let x = 1\n").unwrap();

        let request = CompilerRequest::new(CompilerProfile::default());
        let cancellation = request.cancel_handle();
        let mut visited = false;
        let error = enumerate(&request, &directory, &mut |_| {
            visited = true;
            assert!(cancellation.cancel());
            request.poll()
        })
        .unwrap_err();
        assert!(visited);
        assert!(matches!(
            error,
            EntryError::Compiler(CompilerError::Cancelled)
        ));
        assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));

        let failed = CompilerRequest::new(CompilerProfile::default());
        let mut failed_visit = false;
        let error = enumerate(&failed, &directory, &mut |_| {
            failed_visit = true;
            Err(failed.fail(CompilerError::AllocationFailed))
        })
        .unwrap_err();
        assert!(failed_visit);
        assert!(matches!(
            error,
            EntryError::Compiler(CompilerError::AllocationFailed)
        ));
        assert_eq!(failed.try_publish(), Err(CompilerError::AllocationFailed));

        std::fs::remove_dir_all(directory).unwrap();
    }
}
