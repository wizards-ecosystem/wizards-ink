use std::ffi::OsStr;
use std::io::{self, Read as _};
use std::path::{Component, Path, PathBuf};

use cap_std::ambient_authority;
use cap_std::fs::Dir;

use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::project::LoadError;
use wizexec::package::{PACKAGE_FILE, tree_digest};
use wizexec::sha256::sha256_hex;
use wizhost::Refusal;
use wizhost::trees::{self, CACHE_DIR, Files, read_bounded, unreadable_package};

use super::file::MAX_FILE_BYTES;
use super::refuse;

impl From<Refusal> for CompilerError {
    fn from(refusal: Refusal) -> Self {
        Self::Load(LoadError {
            code: refusal.code,
            path: refusal.path,
            message: refusal.message,
        })
    }
}

/// What the host's tree operations charge to `request` as they go.
pub(super) fn meter(request: &CompilerRequest) -> impl Fn(u64) -> Result<(), CompilerError> {
    |work| request.work(work)
}

pub(super) fn read_tree(
    request: &CompilerRequest,
    dir: &Dir,
    label: &str,
) -> Result<Files, CompilerError> {
    let files = trees::read_tree(&meter(request), dir, label)?;
    request.nodes(files.len() as u64)?;
    Ok(files)
}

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
            Err(error) => Err(unreadable_package(root, &error).into()),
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

/// Just `wzi.toml` of the package under `dir`, for reading a version's requirements without its tree.
pub(super) fn read_manifest(dir: &Dir, label: &str) -> Result<Files, CompilerError> {
    let content = match read_bounded(dir, PACKAGE_FILE, 0, 0, label) {
        Ok(content) => content,
        Err(refusal) if refusal.code == "cannot-read" => return Ok(Vec::new()),
        Err(refusal) => return Err(refusal.into()),
    };
    Ok(vec![(PACKAGE_FILE.to_string(), content)])
}

pub(super) fn manifest_digest(files: &Files) -> String {
    let manifest = files
        .iter()
        .find(|(path, _)| path == PACKAGE_FILE)
        .map_or(&[][..], |(_, content)| content.as_slice());
    sha256_hex(manifest)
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
