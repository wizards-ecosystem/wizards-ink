use std::collections::HashMap;
use std::fmt;
use std::io::{self, Read as _, Write as _};
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use cap_std::fs::{Dir, DirBuilder, OpenOptions};
use unicode_width::UnicodeWidthStr;
use wizexec::io::{fs_reason, io_reason};
use wizexec::package::{PACKAGE_FILE, is_digest, portable, tree_digest};

use crate::Refusal;

const MAX_TREE_FILES: usize = 4096;
const MAX_TREE_ENTRIES: usize = 4 * MAX_TREE_FILES;
const MAX_TREE_BYTES: usize = 64 << 20;
const SOURCE_DIR: &str = "src";
pub const CACHE_DIR: &str = ".wzi/cache";

static WRITERS: AtomicU64 = AtomicU64::new(0);

pub type Files = Vec<(String, Vec<u8>)>;

/// `stem` made unique to this writer, so concurrent writers never share a partial file.
pub fn unique(stem: &str) -> String {
    format!(
        "{stem}-{}-{}",
        std::process::id(),
        WRITERS.fetch_add(1, Ordering::Relaxed)
    )
}

/// Writes `content` to `path` through a sibling, so `path` never names a partial file.
pub fn write_atomic(dir: &Dir, path: &str, content: &[u8]) -> io::Result<()> {
    let partial = unique(&format!("{path}.partial"));
    let written = dir
        .create(&partial)
        .and_then(|mut file| {
            file.write_all(content)?;
            file.sync_all()
        })
        .and_then(|()| dir.rename(&partial, dir, path));
    if written.is_err() {
        let _ = dir.remove_file(&partial);
    }
    written
}

pub fn unreadable(path: &Path, error: &io::Error) -> Refusal {
    Refusal::new(
        "cannot-read",
        &path.display().to_string(),
        format_args!("cannot read: {}", io_reason(error)),
    )
}

/// A package's own file or directory, which the Wizzy compiler's loader reads too.
pub fn unreadable_package(path: &Path, error: &io::Error) -> Refusal {
    Refusal::new(
        "cannot-read",
        &path.display().to_string(),
        format_args!("cannot read: {}", fs_reason(error)),
    )
}

pub fn cannot_write(path: &str, error: &io::Error) -> Refusal {
    Refusal::new(
        "cannot-write",
        path,
        format_args!("cannot write: {}", io_reason(error)),
    )
}

/// The package tree under `dir`: `wzi.toml` and every file of `src/`, by relative path, sorted; nothing else is read.
pub fn read_tree<E: From<Refusal>>(
    work: &impl Fn(u64) -> Result<(), E>,
    dir: &Dir,
    label: &str,
) -> Result<Files, E> {
    let files = read_files(work, dir, label, true)?;
    work(files.len() as u64)?;
    check_names(&files, label)?;
    Ok(files)
}

/// Every file under `dir` by relative path, sorted; anything that is not a file or a directory is `invalid-output`.
pub fn read_all<E: From<Refusal>>(
    work: &impl Fn(u64) -> Result<(), E>,
    dir: &Dir,
    label: &str,
) -> Result<Files, E> {
    read_files(work, dir, label, false)
}

/// The files under `dir`, sorted by path: all of them, or for a package `tree` only `wzi.toml` and `src/`, with symlinks refused.
fn read_files<E: From<Refusal>>(
    work: &impl Fn(u64) -> Result<(), E>,
    dir: &Dir,
    label: &str,
    tree: bool,
) -> Result<Files, E> {
    let (path_code, kind_code) = if tree {
        ("invalid-package-path", "symlink-in-package")
    } else {
        ("invalid-output", "invalid-output")
    };
    let mut files = Vec::new();
    let mut entered = 0usize;
    let mut bytes = 0usize;
    // A waiting directory is a name under its open parent: opening each one first would run out of descriptors.
    let top = Rc::new(dir.try_clone().map_err(|error| io_at(label, &error))?);
    let mut pending = vec![(String::new(), top, ".".to_string())];
    while let Some((prefix, parent, name)) = pending.pop() {
        work(0)?;
        let directory = Rc::new(
            parent
                .open_dir(&name)
                .map_err(|error| io_at(label, &error))?,
        );
        let entries = directory.entries().map_err(|error| io_at(label, &error))?;
        for entry in entries {
            work(1)?;
            let entry = entry.map_err(|error| io_at(label, &error))?;
            let name = entry.file_name().into_string().map_err(|_| {
                Refusal::new(
                    path_code,
                    label,
                    format_args!("a file name in `{prefix}` is not valid Unicode"),
                )
            })?;
            let top = tree && prefix.is_empty();
            if top && name != PACKAGE_FILE && name != SOURCE_DIR {
                continue;
            }
            entered += 1;
            if entered > MAX_TREE_ENTRIES {
                return Err(Refusal::new(
                    "program-limit",
                    label,
                    format_args!(
                        "a package holds at most {MAX_TREE_ENTRIES} files and directories"
                    ),
                )
                .into());
            }
            let path = format!("{prefix}{name}");
            let kind = entry.file_type().map_err(|error| io_at(label, &error))?;
            if tree && kind.is_symlink() {
                return Err(Refusal::new(
                    kind_code,
                    label,
                    format_args!(
                        "`{path}` is a symlink: a package holds files and directories only"
                    ),
                )
                .into());
            }
            if top && kind.is_dir() == (name == PACKAGE_FILE) {
                return Err(Refusal::new(
                    path_code,
                    label,
                    format_args!(
                        "`{path}` must be a {}",
                        if name == PACKAGE_FILE {
                            "file"
                        } else {
                            "directory"
                        }
                    ),
                )
                .into());
            }
            if kind.is_dir() {
                pending.push((format!("{path}/"), Rc::clone(&directory), name));
            } else if kind.is_file() {
                let content = read_bounded(&directory, &name, files.len(), bytes, label)?;
                bytes += content.len();
                work(content.len() as u64 / 64 + 1)?;
                files.push((path, content));
            } else {
                return Err(Refusal::new(
                    kind_code,
                    label,
                    format_args!("`{path}` is neither a file nor a directory"),
                )
                .into());
            }
        }
    }
    files.sort_by(|left, right| left.0.as_bytes().cmp(right.0.as_bytes()));
    Ok(files)
}

fn too_large(label: &str) -> Refusal {
    Refusal::new(
        "program-limit",
        label,
        format_args!("a package holds at most {MAX_TREE_FILES} files and {MAX_TREE_BYTES} bytes"),
    )
}

pub fn read_bounded(
    directory: &Dir,
    name: &str,
    held_files: usize,
    held_bytes: usize,
    label: &str,
) -> Result<Vec<u8>, Refusal> {
    let room = MAX_TREE_BYTES - held_bytes;
    let mut options = OpenOptions::new();
    options.read(true);
    // A link or a pipe swapped in after the listing is refused here instead of followed or waited on.
    #[cfg(unix)]
    cap_std::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NOFOLLOW | libc::O_NONBLOCK);
    let mut file = directory
        .open_with(name, &options)
        .map_err(|error| io_at(label, &error))?;
    let metadata = file.metadata().map_err(|error| io_at(label, &error))?;
    if !metadata.is_file() {
        return Err(io_at(label, &io::Error::from(io::ErrorKind::Other)));
    }
    let length = metadata.len();
    if held_files >= MAX_TREE_FILES || length > room as u64 {
        return Err(too_large(label));
    }
    let mut content = Vec::with_capacity(length as usize);
    (&mut file)
        .take(room as u64 + 1)
        .read_to_end(&mut content)
        .map_err(|error| io_at(label, &error))?;
    if content.len() > room {
        return Err(too_large(label));
    }
    Ok(content)
}

/// A path as a refusal shows it (spec 14): a control character, quote or backslash as `char::escape_debug` writes it, and U+00AD or any character `unicode-width`, the table `std.unicode` is generated from, gives no column as `\u{hex}`.
fn shown(path: &str) -> String {
    path.chars()
        .map(|c| {
            let mut one = [0; 4];
            let hidden = c == '\u{ad}' || UnicodeWidthStr::width(&*c.encode_utf8(&mut one)) == 0;
            if c.is_control() || matches!(c, '"' | '\'' | '\\') {
                c.escape_debug().to_string()
            } else if hidden {
                format!("\\u{{{:x}}}", u32::from(c))
            } else {
                c.to_string()
            }
        })
        .collect()
}

/// The first path of `files` with a component some supported host cannot hold, or that another path only differs from in case.
fn check_names(files: &[(String, Vec<u8>)], label: &str) -> Result<(), Refusal> {
    let mut seen = HashMap::new();
    for (path, _) in files {
        let invalid = |why: &str| {
            Refusal::new(
                "invalid-package-path",
                label,
                format_args!("`{}` is not a portable file name: {why}", shown(path)),
            )
        };
        let mut parent = 0;
        let mut end = 0;
        for component in path.split('/') {
            if component.is_empty() {
                return Err(invalid("a path component is empty"));
            }
            end += component.len();
            let prefix = &path[..end];
            let leaf = end == path.len();
            end += 1;
            let next = seen.len() + 1;
            let (index, earlier, file) = *seen
                .entry((parent, component.to_lowercase()))
                .or_insert((next, prefix, leaf));
            if earlier != prefix {
                return Err(invalid(&format!(
                    "it differs from `{earlier}` only in case"
                )));
            }
            if index != next && (file || leaf) {
                return Err(invalid("a file cannot appear twice or also be a directory"));
            }
            portable(component).map_err(|why| invalid(&why))?;
            parent = index;
        }
    }
    Ok(())
}

fn io_at(label: &str, error: &io::Error) -> Refusal {
    unreadable_package(Path::new(label), error)
}

pub fn write_files<E: From<Refusal>>(
    work: &impl Fn(u64) -> Result<(), E>,
    dir: &Dir,
    label: &str,
    files: &[(String, Vec<u8>)],
) -> Result<(), E> {
    Created::default().write(work, dir, label, files)
}

#[derive(Default)]
struct Created<'tree> {
    directories: Vec<&'tree str>,
    files: Vec<&'tree str>,
}

impl<'tree> Created<'tree> {
    fn write<E: From<Refusal>>(
        &mut self,
        work: &impl Fn(u64) -> Result<(), E>,
        dir: &Dir,
        label: &str,
        files: &'tree [(String, Vec<u8>)],
    ) -> Result<(), E> {
        let fail = |error: io::Error| cannot_write(label, &error);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        for (path, content) in files {
            work(0)?;
            work(content.len() as u64 / 64 + 1)?;
            for (end, _) in path.match_indices('/') {
                let parent = &path[..end];
                work(end as u64 / 64 + 1)?;
                match dir.create_dir(parent) {
                    Ok(()) => self.directories.push(parent),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(fail(error).into()),
                }
            }
            let mut file = dir.open_with(path, &options).map_err(fail)?;
            self.files.push(path);
            file.write_all(content).map_err(fail)?;
        }
        Ok(())
    }

    fn discard(&self, dir: &Dir) -> io::Result<()> {
        for path in &self.files {
            dir.remove_file(path)?;
        }
        for path in self.directories.iter().rev() {
            dir.remove_dir(path)?;
        }
        Ok(())
    }
}

/// Only an exact copy, including the files of a writer that won the rename, is a cache hit.
fn existing<E: From<Refusal>>(
    work: &impl Fn(u64) -> Result<(), E>,
    parent: &Dir,
    name: &str,
    label: &str,
    files: &[(String, Vec<u8>)],
) -> Result<bool, E> {
    let entry = match parent.symlink_metadata(name) {
        Ok(entry) => entry,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(io_at(label, &error).into()),
    };
    if entry.is_dir() {
        let dir = directory(parent, name).map_err(|error| io_at(label, &error))?;
        if read_all(work, &dir, label)? == files {
            return Ok(true);
        }
    }
    Err(Refusal::new(
        "artifact-mismatch",
        label,
        format_args!("the existing tree at `{name}` differs from the verified files"),
    )
    .into())
}

/// The private parent stays open across publication. Even a writer that loses the race
/// can remove its own files without enumerating or recursively deleting a shared path.
pub fn place_tree<E: From<Refusal>>(
    work: &impl Fn(u64) -> Result<(), E>,
    parent: &Dir,
    name: &str,
    label: &str,
    files: &[(String, Vec<u8>)],
) -> Result<(), E> {
    work(0)?;
    if existing(work, parent, name, label, files)? {
        return Ok(());
    }
    let fail = |error: io::Error| cannot_write(label, &error);
    let partial = unique(".partial");
    let mut builder = DirBuilder::new();
    builder.recursive(false);
    #[cfg(unix)]
    cap_std::fs::DirBuilderExt::mode(&mut builder, 0o700);
    parent.create_dir_with(&partial, &builder).map_err(fail)?;
    let stage = directory(parent, &partial).map_err(fail)?;
    let result = (|| {
        stage.create_dir("tree").map_err(fail)?;
        let mut created = Created::default();
        let dir = directory(&stage, "tree").map_err(fail)?;
        let ready = created
            .write(work, &dir, label, files)
            .and_then(|()| work(0));
        drop(dir);
        let discard = || {
            let dir = directory(&stage, "tree")?;
            created.discard(&dir)?;
            drop(dir);
            stage.remove_dir("tree")
        };
        if let Err(error) = ready {
            discard().map_err(fail)?;
            return Err(error);
        }
        if let Err(error) = publish(&stage, parent, name) {
            discard().map_err(fail)?;
            work(0)?;
            if !existing(work, parent, name, label, files)? {
                return Err(fail(error).into());
            }
        }
        Ok(())
    })();
    #[cfg(unix)]
    let removed = remove_stage(parent, &partial, &stage).map_err(fail);
    #[cfg(not(unix))]
    let removed = stage.remove_open_dir().map_err(fail);
    result?;
    Ok(removed?)
}

#[cfg(unix)]
fn remove_stage(parent: &Dir, name: &str, stage: &Dir) -> io::Result<()> {
    use cap_std::fs::MetadataExt as _;

    let created = stage.dir_metadata()?;
    let found = parent.symlink_metadata(name)?;
    if (found.dev(), found.ino()) != (created.dev(), created.ino()) {
        return Err(io::Error::other("the staging directory changed"));
    }
    parent.remove_dir(name)
}

#[cfg(unix)]
fn directory(parent: &Dir, name: &str) -> io::Result<Dir> {
    use rustix::fs::{Mode, OFlags, openat};

    if name.contains('/') || matches!(name, "." | "..") {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    Ok(Dir::from_std_file(
        openat(parent, name, flags, Mode::empty())?.into(),
    ))
}

#[cfg(not(unix))]
fn directory(parent: &Dir, name: &str) -> io::Result<Dir> {
    let found = parent.symlink_metadata(name)?;
    #[cfg(windows)]
    {
        use cap_std::fs::MetadataExt as _;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if found.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
    }
    if !found.is_dir() {
        return Err(io::Error::from(io::ErrorKind::NotADirectory));
    }
    parent.open_dir(name)
}

pub fn cache_dir(dir: &Dir) -> Result<Dir, Refusal> {
    fn child(parent: &Dir, name: &str) -> io::Result<Dir> {
        match parent.create_dir(name) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        directory(parent, name)
    }
    child(dir, ".wzi")
        .and_then(|dir| child(&dir, "cache"))
        .map_err(|error| cannot_write(CACHE_DIR, &error))
}

/// Refuses files a frontend sent as artifact `tree` unless they are a package tree that hashes to it.
pub fn verify_artifact(
    tree: &str,
    label: &str,
    files: &[(String, Vec<u8>)],
) -> Result<(), Refusal> {
    let mismatch = |why: fmt::Arguments<'_>| Refusal::new("artifact-mismatch", label, why);
    if !is_digest(tree) {
        return Err(mismatch(format_args!("expected a SHA-256 tree digest")));
    }
    let bytes = files.iter().try_fold(0usize, |held, (_, content)| {
        held.checked_add(content.len())
            .filter(|bytes| *bytes <= MAX_TREE_BYTES)
    });
    if files.len() > MAX_TREE_FILES || bytes.is_none() {
        return Err(too_large(label));
    }
    if !files.is_sorted_by(|left, right| left.0 < right.0)
        || !files.iter().any(|(path, _)| path == PACKAGE_FILE)
        || files
            .iter()
            .any(|(path, _)| path != PACKAGE_FILE && !path.starts_with("src/"))
    {
        return Err(Refusal::new(
            "invalid-package-path",
            label,
            format_args!("an artifact contains `wzi.toml` and files under `src/` in path order"),
        ));
    }
    check_names(files, label)?;
    if tree_digest(files) != tree {
        return Err(mismatch(format_args!(
            "the supplied files do not hash to {tree}"
        )));
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn publish(stage: &Dir, parent: &Dir, name: &str) -> io::Result<()> {
    use rustix::fs::{RenameFlags, renameat_with};
    use rustix::io::Errno;

    match renameat_with(stage, "tree", parent, name, RenameFlags::NOREPLACE) {
        Err(error)
            if is_digest(name)
                && matches!(error, Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) =>
        {
            Err(wizexec::io::raised(
                io::ErrorKind::Unsupported,
                "this filesystem cannot install a package directory without replacing an existing entry. Use a filesystem with exclusive directory rename support",
            ))
        }
        result => result.map_err(Into::into),
    }
}

#[cfg(target_vendor = "apple")]
fn publish(stage: &Dir, parent: &Dir, name: &str) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::fd::AsRawFd as _;

    let name = CString::new(name)?;
    // SAFETY: both directory descriptors and the two terminated names live through the call.
    let result = unsafe {
        libc::renameatx_np(
            stage.as_raw_fd(),
            c"tree".as_ptr(),
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::RENAME_EXCL,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(windows)]
fn publish(stage: &Dir, parent: &Dir, name: &str) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle as _;

    use cap_std::fs::OpenOptionsExt as _;
    use windows_sys::Wdk::Storage::FileSystem::{FileRenameInformation, NtSetInformationFile};
    use windows_sys::Win32::Foundation::{HANDLE, RtlNtStatusToDosError};
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    };
    use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

    #[repr(C)]
    struct Rename {
        replace: u32,
        root: HANDLE,
        length: u32,
        digest: [u16; 64],
    }

    let digest: &[u8; 64] = name
        .as_bytes()
        .try_into()
        .map_err(|_| io::ErrorKind::InvalidInput)?;
    let info = Rename {
        replace: 0,
        root: parent.as_raw_handle(),
        length: 128,
        digest: digest.map(u16::from),
    };
    let mut options = OpenOptions::new();
    options
        .access_mode(DELETE | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    let source = stage.open_with("tree", &options)?;
    let mut status = IO_STATUS_BLOCK::default();
    // SAFETY: the open directory handles outlive the call and Rename is FILE_RENAME_INFORMATION
    // with the complete, unterminated UTF-16 digest in its trailing array.
    let result = unsafe {
        NtSetInformationFile(
            source.as_raw_handle(),
            &raw mut status,
            (&raw const info).cast(),
            size_of::<Rename>() as u32,
            FileRenameInformation,
        )
    };
    if result < 0 {
        // SAFETY: result is the NTSTATUS returned by NtSetInformationFile.
        let code = unsafe { RtlNtStatusToDosError(result) };
        return Err(io::Error::from_raw_os_error(code as i32));
    }
    Ok(())
}

#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple",
    windows
)))]
fn publish(_stage: &Dir, _parent: &Dir, _name: &str) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
