use std::collections::HashMap;
use std::ffi::OsStr;
use std::io::{self, Read as _, Write as _};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use cap_std::ambient_authority;
use cap_std::fs::{Dir, DirBuilder, OpenOptions};
use unicode_width::UnicodeWidthStr;

use crate::compiler_control::{CompilerError, CompilerRequest};
use wizexec::io::{fs_reason, io_reason};
use wizexec::sha256::sha256_hex;

use super::digest::{is_digest, portable, tree_digest};
use super::file::MAX_FILE_BYTES;
use super::{PACKAGE_FILE, refuse};

const MAX_TREE_FILES: usize = 4096;
const MAX_TREE_BYTES: usize = 64 << 20;
const SOURCE_DIR: &str = "src";
const CACHE_DIR: &str = ".wzi/cache";

static WRITERS: AtomicU64 = AtomicU64::new(0);

pub(super) type Files = Vec<(String, Vec<u8>)>;

#[derive(Debug)]
pub struct Project {
    pub(super) dir: Dir,
    pub(super) root: PathBuf,
    reach: Reach,
}

/// What a directory the package file names may be reached through: the host's file system, or the
/// workspace a confined load was granted, in which the project lies at `within`.
#[derive(Debug)]
enum Reach {
    Ambient,
    Workspace { dir: Dir, within: PathBuf },
}

impl Project {
    pub fn ambient(root: &Path) -> Result<Self, CompilerError> {
        let dir = Dir::open_ambient_dir(root, ambient_authority())
            .map_err(|error| unreadable_package(root, &error))?;
        Ok(Self {
            dir,
            root: root.to_path_buf(),
            reach: Reach::Ambient,
        })
    }

    /// The project at `root`, or `None` where no such directory exists, as for sources an editor holds.
    pub fn existing(root: &Path) -> Result<Option<Self>, CompilerError> {
        match Dir::open_ambient_dir(root, ambient_authority()) {
            Ok(dir) => Ok(Some(Self {
                dir,
                root: root.to_path_buf(),
                reach: Reach::Ambient,
            })),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(unreadable_package(root, &error)),
        }
    }

    pub fn confined(dir: Dir, root: PathBuf, workspace: Dir, within: PathBuf) -> Self {
        Self {
            dir,
            root,
            reach: Reach::Workspace {
                dir: workspace,
                within,
            },
        }
    }

    /// The directory a path dependency or a registry names, relative to the project and never
    /// absolute; a `..` leaves a real directory, never a link, and never climbs above the workspace.
    pub(super) fn open_path(&self, relative: &str) -> io::Result<Dir> {
        let denied = || io::Error::from(io::ErrorKind::PermissionDenied);
        if is_absolute(relative) {
            return Err(denied());
        }
        let separator = |c: char| c == '/' || (cfg!(windows) && c == '\\');
        if relative.contains('\\') && relative.split(separator).any(|name| name == "..") {
            return Err(denied());
        }
        let climbs = relative.split('/').any(|name| name == "..");
        match &self.reach {
            Reach::Ambient if !climbs => {
                Dir::open_ambient_dir(self.root.join(relative), ambient_authority())
            }
            Reach::Ambient => {
                let root = std::path::absolute(&self.root)?;
                let mut base = PathBuf::new();
                let mut names = Vec::new();
                for component in root.components() {
                    match component {
                        Component::Prefix(_) | Component::RootDir => base.push(component),
                        _ => names.push(component.as_os_str()),
                    }
                }
                names.extend(relative.split('/').map(OsStr::new));
                let resolved = climb(&base, names, |path| {
                    std::fs::symlink_metadata(path)
                        .map(|found| (found.is_symlink(), found.is_dir()))
                })?;
                Dir::open_ambient_dir(resolved, ambient_authority())
            }
            Reach::Workspace { dir, within } => {
                let names = within
                    .components()
                    .map(Component::as_os_str)
                    .chain(relative.split('/').map(OsStr::new));
                let resolved = climb(Path::new(""), names, |path| {
                    dir.symlink_metadata(path)
                        .map(|found| (found.is_symlink(), found.is_dir()))
                })?;
                if resolved.as_os_str().is_empty() {
                    dir.try_clone()
                } else {
                    dir.open_dir(resolved)
                }
            }
        }
    }

    pub(super) fn cache_path(tree: &str) -> String {
        format!("{CACHE_DIR}/{tree}")
    }
}

fn is_absolute(path: &str) -> bool {
    match path.as_bytes() {
        [b'/' | b'\\', ..] => true,
        [letter, b':', ..] => letter.is_ascii_alphabetic(),
        _ => false,
    }
}

/// `base` and then `names`, each `..` taking back the name before it once `inspect` (an lstat) finds
/// a directory there: `(is_link, is_dir)`; a link or the bottom of the stack is refused.
fn climb<'name>(
    base: &Path,
    names: impl IntoIterator<Item = &'name OsStr>,
    inspect: impl Fn(&Path) -> io::Result<(bool, bool)>,
) -> io::Result<PathBuf> {
    let mut held: Vec<&OsStr> = Vec::new();
    let joined = |held: &[&OsStr]| {
        let mut path = base.to_path_buf();
        path.extend(held);
        path
    };
    for name in names {
        if name.is_empty() || name == "." {
            continue;
        }
        if name != ".." {
            held.push(name);
            continue;
        }
        if held.is_empty() {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        match inspect(&joined(&held))? {
            (true, _) => return Err(io::Error::from(io::ErrorKind::PermissionDenied)),
            (false, true) => {
                held.pop();
            }
            (false, false) => return Err(io::Error::from(io::ErrorKind::Other)),
        }
    }
    Ok(joined(&held))
}

/// `stem` made unique to this writer, so concurrent writers never share a partial file.
pub(super) fn unique(stem: &str) -> String {
    format!(
        "{stem}-{}-{}",
        std::process::id(),
        WRITERS.fetch_add(1, Ordering::Relaxed)
    )
}

/// Writes `content` to `path` through a sibling, so `path` never names a partial file.
pub(super) fn write_atomic(dir: &Dir, path: &str, content: &[u8]) -> io::Result<()> {
    let partial = unique(&format!("{path}.partial"));
    let written = dir
        .write(&partial, content)
        .and_then(|()| dir.rename(&partial, dir, path));
    if written.is_err() {
        let _ = dir.remove_file(&partial);
    }
    written
}

/// A registry's file, read no further than the size a package-format file may have.
pub(super) fn read_record(dir: &Dir, path: &str) -> io::Result<String> {
    let mut content = Vec::new();
    dir.open(path)?
        .take(MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut content)?;
    if content.len() > MAX_FILE_BYTES {
        return Err(wizexec::io::raised(
            io::ErrorKind::InvalidData,
            format!("a package file is at most {MAX_FILE_BYTES} bytes"),
        ));
    }
    wizexec::io::utf8(content)
}

pub(super) fn unreadable(path: &Path, error: &io::Error) -> CompilerError {
    refuse(
        "cannot-read",
        &path.display().to_string(),
        None,
        format_args!("cannot read: {}", io_reason(error)),
    )
}

/// A package's own file or directory, which the Wizzy compiler's loader reads too.
pub(super) fn unreadable_package(path: &Path, error: &io::Error) -> CompilerError {
    refuse(
        "cannot-read",
        &path.display().to_string(),
        None,
        format_args!("cannot read: {}", fs_reason(error)),
    )
}

pub(super) fn cannot_write(path: &str, error: &io::Error) -> CompilerError {
    refuse(
        "cannot-write",
        path,
        None,
        format_args!("cannot write: {}", io_reason(error)),
    )
}

/// The package tree under `dir`: `wzi.toml` and every file of `src/`, by relative path, sorted; nothing else is read.
pub(super) fn read_tree(
    request: &CompilerRequest,
    dir: &Dir,
    label: &str,
) -> Result<Files, CompilerError> {
    let files = read_files(request, dir, label, true)?;
    request.work(files.len() as u64)?;
    check_names(&files, label)?;
    Ok(files)
}

/// Every file under `dir` by relative path, sorted; anything that is not a file or a directory is `invalid-output`.
pub(super) fn read_all(
    request: &CompilerRequest,
    dir: &Dir,
    label: &str,
) -> Result<Files, CompilerError> {
    read_files(request, dir, label, false)
}

/// The files under `dir`, sorted by path: all of them, or for a package `tree` only `wzi.toml` and `src/`, with symlinks refused.
fn read_files(
    request: &CompilerRequest,
    dir: &Dir,
    label: &str,
    tree: bool,
) -> Result<Files, CompilerError> {
    let (path_code, kind_code) = if tree {
        ("invalid-package-path", "symlink-in-package")
    } else {
        ("invalid-output", "invalid-output")
    };
    let mut files = Vec::new();
    let mut bytes = 0usize;
    let mut pending = vec![(
        String::new(),
        dir.try_clone().map_err(|error| io_at(label, &error))?,
    )];
    while let Some((prefix, directory)) = pending.pop() {
        request.poll()?;
        let entries = directory.entries().map_err(|error| io_at(label, &error))?;
        for entry in entries {
            request.work(1)?;
            let entry = entry.map_err(|error| io_at(label, &error))?;
            let name = entry.file_name().into_string().map_err(|_| {
                refuse(
                    path_code,
                    label,
                    None,
                    format_args!("a file name in `{prefix}` is not valid Unicode"),
                )
            })?;
            let top = tree && prefix.is_empty();
            if top && name != PACKAGE_FILE && name != SOURCE_DIR {
                continue;
            }
            let path = format!("{prefix}{name}");
            let kind = entry.file_type().map_err(|error| io_at(label, &error))?;
            if tree && kind.is_symlink() {
                return Err(refuse(
                    kind_code,
                    label,
                    None,
                    format_args!(
                        "`{path}` is a symlink: a package holds files and directories only"
                    ),
                ));
            }
            if top && kind.is_dir() == (name == PACKAGE_FILE) {
                return Err(refuse(
                    path_code,
                    label,
                    None,
                    format_args!(
                        "`{path}` must be a {}",
                        if name == PACKAGE_FILE {
                            "file"
                        } else {
                            "directory"
                        }
                    ),
                ));
            }
            if kind.is_dir() {
                let child = entry.open_dir().map_err(|error| io_at(label, &error))?;
                pending.push((format!("{path}/"), child));
            } else if kind.is_file() {
                let content = read_bounded(&directory, &name, files.len(), bytes, label)?;
                bytes += content.len();
                request.work(content.len() as u64 / 64 + 1)?;
                if tree {
                    request.nodes(1)?;
                }
                files.push((path, content));
            } else {
                return Err(refuse(
                    kind_code,
                    label,
                    None,
                    format_args!("`{path}` is neither a file nor a directory"),
                ));
            }
        }
    }
    files.sort_by(|left, right| left.0.as_bytes().cmp(right.0.as_bytes()));
    Ok(files)
}

/// Just `wzi.toml` of the package under `dir`, for reading a version's requirements without its tree.
pub(super) fn read_manifest(dir: &Dir, label: &str) -> Result<Files, CompilerError> {
    let content = match read_bounded(dir, PACKAGE_FILE, 0, 0, label) {
        Ok(content) => content,
        Err(error) if matches!(&error, CompilerError::Load(load) if load.code == "cannot-read") => {
            return Ok(Vec::new());
        }
        Err(error) => return Err(error),
    };
    Ok(vec![(PACKAGE_FILE.to_string(), content)])
}

fn too_large(label: &str) -> CompilerError {
    refuse(
        "program-limit",
        label,
        None,
        format_args!("a package holds at most {MAX_TREE_FILES} files and {MAX_TREE_BYTES} bytes"),
    )
}

pub(super) fn read_bounded(
    directory: &Dir,
    name: &str,
    held_files: usize,
    held_bytes: usize,
    label: &str,
) -> Result<Vec<u8>, CompilerError> {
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
fn check_names(files: &[(String, Vec<u8>)], label: &str) -> Result<(), CompilerError> {
    let mut seen = HashMap::new();
    for (path, _) in files {
        let invalid = |why: &str| {
            refuse(
                "invalid-package-path",
                label,
                None,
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

fn io_at(label: &str, error: &io::Error) -> CompilerError {
    unreadable_package(Path::new(label), error)
}

pub(super) fn manifest_digest(files: &Files) -> String {
    let manifest = files
        .iter()
        .find(|(path, _)| path == PACKAGE_FILE)
        .map_or(&[][..], |(_, content)| content.as_slice());
    sha256_hex(manifest)
}

pub(super) fn write_files(
    request: &CompilerRequest,
    dir: &Dir,
    label: &str,
    files: &[(String, Vec<u8>)],
) -> Result<(), CompilerError> {
    Created::default().write(request, dir, label, files)
}

#[derive(Default)]
struct Created<'tree> {
    directories: Vec<&'tree str>,
    files: Vec<&'tree str>,
}

impl<'tree> Created<'tree> {
    fn write(
        &mut self,
        request: &CompilerRequest,
        dir: &Dir,
        label: &str,
        files: &'tree [(String, Vec<u8>)],
    ) -> Result<(), CompilerError> {
        let fail = |error: io::Error| cannot_write(label, &error);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        for (path, content) in files {
            request.poll()?;
            request.work(content.len() as u64 / 64 + 1)?;
            for (end, _) in path.match_indices('/') {
                let parent = &path[..end];
                request.work(end as u64 / 64 + 1)?;
                match dir.create_dir(parent) {
                    Ok(()) => self.directories.push(parent),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(fail(error)),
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
fn existing(
    request: &CompilerRequest,
    parent: &Dir,
    name: &str,
    label: &str,
    files: &[(String, Vec<u8>)],
) -> Result<bool, CompilerError> {
    let entry = match parent.symlink_metadata(name) {
        Ok(entry) => entry,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(io_at(label, &error)),
    };
    if entry.is_dir() {
        let dir = directory(parent, name).map_err(|error| io_at(label, &error))?;
        if read_all(request, &dir, label)? == files {
            return Ok(true);
        }
    }
    Err(refuse(
        "artifact-mismatch",
        label,
        None,
        format_args!("the existing tree at `{name}` differs from the verified files"),
    ))
}

/// The private parent stays open across publication. Even a writer that loses the race
/// can remove its own files without enumerating or recursively deleting a shared path.
pub(super) fn place_tree(
    request: &CompilerRequest,
    parent: &Dir,
    name: &str,
    label: &str,
    files: &[(String, Vec<u8>)],
) -> Result<(), CompilerError> {
    request.poll()?;
    if existing(request, parent, name, label, files)? {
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
            .write(request, &dir, label, files)
            .and_then(|()| request.poll());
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
            request.poll()?;
            if !existing(request, parent, name, label, files)? {
                return Err(fail(error));
            }
        }
        Ok(())
    })();
    #[cfg(unix)]
    let removed = remove_stage(parent, &partial, &stage).map_err(fail);
    #[cfg(not(unix))]
    let removed = stage.remove_open_dir().map_err(fail);
    result.and(removed)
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

pub(super) fn cache_dir(project: &Project) -> Result<Dir, CompilerError> {
    fn child(parent: &Dir, name: &str) -> io::Result<Dir> {
        match parent.create_dir(name) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        directory(parent, name)
    }
    child(&project.dir, ".wzi")
        .and_then(|dir| child(&dir, "cache"))
        .map_err(|error| cannot_write(CACHE_DIR, &error))
}

/// Places the package files supplied by the frontend, in digest order, beneath the project.
pub fn cache_artifact(
    request: &CompilerRequest,
    root: &Path,
    tree: &str,
    files: &[(String, Vec<u8>)],
) -> Result<(), CompilerError> {
    request.poll()?;
    if !is_digest(tree) {
        return Err(refuse(
            "artifact-mismatch",
            CACHE_DIR,
            None,
            format_args!("expected a SHA-256 tree digest"),
        ));
    }
    let label = Project::cache_path(tree);
    if files.len() > MAX_TREE_FILES {
        return Err(too_large(&label));
    }
    let mut remaining = MAX_TREE_BYTES;
    for (path, content) in files {
        remaining = remaining
            .checked_sub(content.len())
            .ok_or_else(|| too_large(&label))?;
        request.work(path.len() as u64 + content.len() as u64 / 64 + 1)?;
        request.nodes(1)?;
        for (end, _) in path.match_indices('/') {
            request.work(end as u64)?;
            request.nodes(1)?;
        }
    }
    if !files.is_sorted_by(|left, right| left.0 < right.0)
        || !files.iter().any(|(path, _)| path == PACKAGE_FILE)
        || files
            .iter()
            .any(|(path, _)| path != PACKAGE_FILE && !path.starts_with("src/"))
    {
        return Err(refuse(
            "invalid-package-path",
            &label,
            None,
            format_args!("an artifact contains `wzi.toml` and files under `src/` in path order"),
        ));
    }
    check_names(files, &label)?;
    if tree_digest(files) != tree {
        return Err(refuse(
            "artifact-mismatch",
            &label,
            None,
            format_args!("the supplied files do not hash to {tree}"),
        ));
    }
    request.poll()?;
    let project = Project::ambient(root)?;
    let parent = cache_dir(&project)?;
    place_tree(request, &parent, tree, &label, files)
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn publish(stage: &Dir, parent: &Dir, name: &str) -> io::Result<()> {
    use rustix::fs::{RenameFlags, renameat_with};

    renameat_with(stage, "tree", parent, name, RenameFlags::NOREPLACE)?;
    Ok(())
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

/// The cached tree `tree`, re-hashed now: absent is `not-cached`, a different digest is `artifact-mismatch`.
pub(super) fn cached(
    request: &CompilerRequest,
    project: &Project,
    tree: &str,
) -> Result<(Dir, Files), CompilerError> {
    let path = Project::cache_path(tree);
    let Ok(dir) = project.dir.open_dir(&path) else {
        return Err(refuse(
            "not-cached",
            &path,
            None,
            format_args!(
                "the artifact is not cached: run without `--offline` once, with its registry reachable"
            ),
        ));
    };
    let files = read_tree(request, &dir, &path)?;
    if tree_digest(&files) != tree {
        return Err(refuse(
            "artifact-mismatch",
            &path,
            None,
            format_args!(
                "the cached files do not hash to {tree}: delete `.wzi/cache` and fetch again"
            ),
        ));
    }
    Ok((dir, files))
}

pub(super) fn is_cached(project: &Project, tree: &str) -> bool {
    project.dir.is_dir(Project::cache_path(tree))
}
