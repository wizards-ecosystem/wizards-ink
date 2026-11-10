use std::io;
use std::path::{Path, PathBuf};

use cap_std::ambient_authority;
use cap_std::fs::Dir;

use crate::compiler_control::{CompilerError, CompilerRequest};

use super::digest::tree_digest;
use super::refuse;

const MAX_TREE_FILES: usize = 4096;
const MAX_TREE_BYTES: usize = 64 << 20;
pub(super) const LOCAL_DIR: &str = ".wzi";
const CACHE_DIR: &str = ".wzi/cache";

pub(super) type Files = Vec<(String, Vec<u8>)>;

#[derive(Debug)]
pub struct Project {
    pub(super) dir: Dir,
    pub(super) root: PathBuf,
    ambient: bool,
}

impl Project {
    pub fn ambient(root: &Path) -> Result<Self, CompilerError> {
        let dir = Dir::open_ambient_dir(root, ambient_authority())
            .map_err(|error| unreadable(root, &error))?;
        Ok(Self {
            dir,
            root: root.to_path_buf(),
            ambient: true,
        })
    }

    /// The project at `root`, or `None` where no such directory exists, as for sources an editor holds.
    pub fn existing(root: &Path) -> Result<Option<Self>, CompilerError> {
        match Dir::open_ambient_dir(root, ambient_authority()) {
            Ok(dir) => Ok(Some(Self {
                dir,
                root: root.to_path_buf(),
                ambient: true,
            })),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(unreadable(root, &error)),
        }
    }

    pub fn confined(dir: Dir, root: PathBuf) -> Self {
        Self {
            dir,
            root,
            ambient: false,
        }
    }

    /// A directory the project names, which only an ambient project may place outside itself.
    pub(super) fn open_path(&self, relative: &str) -> io::Result<Dir> {
        if self.ambient {
            Dir::open_ambient_dir(self.root.join(relative), ambient_authority())
        } else {
            self.dir.open_dir(relative)
        }
    }

    pub(super) fn cache_path(tree: &str) -> String {
        format!("{CACHE_DIR}/{tree}")
    }
}

pub(super) fn unreadable(path: &Path, error: &io::Error) -> CompilerError {
    refuse(
        "cannot-read",
        &path.display().to_string(),
        None,
        format_args!("cannot read: {error}"),
    )
}

pub(super) fn cannot_write(path: &str, error: &io::Error) -> CompilerError {
    refuse(
        "cannot-write",
        path,
        None,
        format_args!("cannot write: {error}"),
    )
}

/// Every file under `dir` by relative path, sorted; the project's own `.wzi/` and `wzi.lock` are not part of a package.
pub(super) fn read_tree(
    request: &CompilerRequest,
    dir: &Dir,
    label: &str,
    project_level: bool,
) -> Result<Files, CompilerError> {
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
                    "invalid-package-path",
                    label,
                    None,
                    format_args!("a file name in `{prefix}` is not valid Unicode"),
                )
            })?;
            let path = format!("{prefix}{name}");
            if project_level && prefix.is_empty() && (name == LOCAL_DIR || name == super::LOCK_FILE)
            {
                continue;
            }
            if name.chars().any(char::is_control) {
                return Err(refuse(
                    "invalid-package-path",
                    label,
                    None,
                    format_args!(
                        "`{}` has a control character in its name",
                        path.escape_debug()
                    ),
                ));
            }
            let kind = entry.file_type().map_err(|error| io_at(label, &error))?;
            if kind.is_symlink() {
                return Err(refuse(
                    "symlink-in-package",
                    label,
                    None,
                    format_args!(
                        "`{path}` is a symlink: a package holds files and directories only"
                    ),
                ));
            }
            if kind.is_dir() {
                let child = entry.open_dir().map_err(|error| io_at(label, &error))?;
                pending.push((format!("{path}/"), child));
            } else if kind.is_file() {
                let content = directory
                    .read(&name)
                    .map_err(|error| io_at(label, &error))?;
                bytes = bytes.saturating_add(content.len());
                request.work(content.len() as u64 / 64 + 1)?;
                if files.len() >= MAX_TREE_FILES || bytes > MAX_TREE_BYTES {
                    return Err(refuse(
                        "program-limit",
                        label,
                        None,
                        format_args!(
                            "a package holds at most {MAX_TREE_FILES} files and {MAX_TREE_BYTES} bytes"
                        ),
                    ));
                }
                request.nodes(1)?;
                files.push((path, content));
            } else {
                return Err(refuse(
                    "symlink-in-package",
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

fn io_at(label: &str, error: &io::Error) -> CompilerError {
    unreadable(Path::new(label), error)
}

pub(super) fn digest_of(files: &Files) -> String {
    tree_digest(files)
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
    let partial = format!(".partial-{name}");
    let _ = parent.remove_dir_all(&partial);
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
    let files = read_tree(request, &dir, &path, false)?;
    if digest_of(&files) != tree {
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
