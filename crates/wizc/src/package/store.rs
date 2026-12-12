use std::collections::HashMap;
use std::ffi::OsStr;
use std::io::{self, Read as _};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use cap_std::ambient_authority;
use cap_std::fs::Dir;
use unicode_width::UnicodeWidthStr;

use crate::compiler_control::{CompilerError, CompilerRequest};
use wizexec::io::{fs_reason, io_reason};
use wizexec::sha256::sha256_hex;

use super::digest::{portable, tree_digest};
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
    check_names(&files).map_err(|(path, why)| {
        refuse(
            "invalid-package-path",
            label,
            None,
            format_args!("`{}` is not a portable file name: {why}", shown(&path)),
        )
    })?;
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
    let mut options = cap_std::fs::OpenOptions::new();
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
fn check_names(files: &Files) -> Result<(), (String, String)> {
    let mut seen: HashMap<String, &str> = HashMap::new();
    for (path, _) in files {
        let mut end = 0;
        for component in path.split('/') {
            end += component.len();
            let prefix = &path[..end];
            end += 1;
            match seen.insert(prefix.to_lowercase(), prefix) {
                Some(earlier) if earlier == prefix => continue,
                Some(earlier) => {
                    return Err((
                        path.clone(),
                        format!("it differs from `{earlier}` only in case"),
                    ));
                }
                None => {}
            }
            if let Err(why) = portable(component) {
                return Err((path.clone(), why));
            }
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
    files: &Files,
) -> Result<(), CompilerError> {
    for (path, content) in files {
        request.poll()?;
        request.work(content.len() as u64 / 64 + 1)?;
        if let Some((parent, _)) = path.rsplit_once('/') {
            dir.create_dir_all(parent)
                .map_err(|error| cannot_write(label, &error))?;
        }
        dir.write(path, content)
            .map_err(|error| cannot_write(label, &error))?;
    }
    Ok(())
}

/// Writes `files` to `<parent>/<name>` through a sibling that never carries the final name until it is whole.
pub(super) fn place_tree(
    request: &CompilerRequest,
    parent: &Dir,
    name: &str,
    label: &str,
    files: &Files,
) -> Result<(), CompilerError> {
    let partial = unique(&format!(".partial-{name}"));
    let placed = (|| {
        parent
            .create_dir(&partial)
            .map_err(|error| cannot_write(label, &error))?;
        {
            let staged = parent
                .open_dir(&partial)
                .map_err(|error| cannot_write(label, &error))?;
            write_files(request, &staged, label, files)?;
        }
        request.poll()?;
        match parent.rename(&partial, parent, name) {
            Ok(()) => Ok(()),
            Err(_) if parent.is_dir(name) => Ok(()),
            Err(error) => Err(cannot_write(label, &error)),
        }
    })();
    if placed.is_err() || parent.is_dir(&partial) {
        let _ = parent.remove_dir_all(&partial);
    }
    placed
}

pub(super) fn cache_dir(project: &Project) -> Result<Dir, CompilerError> {
    project
        .dir
        .create_dir_all(CACHE_DIR)
        .and_then(|()| project.dir.open_dir(CACHE_DIR))
        .map_err(|error| cannot_write(CACHE_DIR, &error))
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
