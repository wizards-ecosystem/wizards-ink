use std::collections::HashMap;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use cap_std::ambient_authority;
use cap_std::fs::Dir;

use crate::compiler_control::{CompilerError, CompilerRequest};

use super::digest::tree_digest;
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

/// `stem` made unique to this writer, so concurrent writers never share a partial file.
pub(super) fn unique(stem: &str) -> String {
    format!(
        "{stem}-{}-{}",
        std::process::id(),
        WRITERS.fetch_add(1, Ordering::Relaxed)
    )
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

/// The package tree under `dir`: `wzi.toml` and every file of `src/`, by relative path, sorted; nothing else is read.
pub(super) fn read_tree(
    request: &CompilerRequest,
    dir: &Dir,
    label: &str,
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
            if prefix.is_empty() && name != PACKAGE_FILE && name != SOURCE_DIR {
                continue;
            }
            let path = format!("{prefix}{name}");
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
            if prefix.is_empty() && kind.is_dir() == (name == PACKAGE_FILE) {
                return Err(refuse(
                    "invalid-package-path",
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
    request.work(files.len() as u64)?;
    check_names(&files).map_err(|(path, why)| {
        refuse(
            "invalid-package-path",
            label,
            None,
            format_args!(
                "`{}` is not a portable file name: {why}",
                path.escape_debug()
            ),
        )
    })?;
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
    let mut file = directory.open(name).map_err(|error| io_at(label, &error))?;
    let length = file.metadata().map_err(|error| io_at(label, &error))?.len();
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

const DEVICE_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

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

/// Why `name` is not a file name every supported host accepts.
pub(super) fn portable(name: &str) -> Result<(), String> {
    if let Some(bad) = name
        .chars()
        .find(|c| c.is_control() || r#"\:<>"|?*"#.contains(*c))
    {
        return Err(format!("it contains {}", bad.escape_debug()));
    }
    if name.ends_with(['.', ' ']) {
        return Err("it ends in a dot or a space".to_string());
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    if DEVICE_NAMES
        .iter()
        .any(|device| stem.eq_ignore_ascii_case(device))
    {
        return Err(format!("`{stem}` is a reserved device name on Windows"));
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::{check_names, portable};

    fn files(paths: &[&str]) -> super::Files {
        paths
            .iter()
            .map(|path| ((*path).to_string(), Vec::new()))
            .collect()
    }

    #[test]
    fn a_portable_name_is_closed_over_what_windows_and_unix_both_hold() {
        for name in [
            "wzi.toml",
            "arith.wzi",
            "a b",
            "COM10",
            "console",
            ".hidden",
            "é",
        ] {
            assert!(portable(name).is_ok(), "{name}");
        }
        for name in [
            r"a\b", "a:b", "a<b", "a>b", "a\"b", "a|b", "a?b", "a*b", "a\tb", "a\u{7f}b", "a.",
            "a ", "con", "PRN.txt", "Aux.wzi", "nul", "com1", "LPT9.x", "com9 .y",
        ] {
            assert!(portable(name).is_err(), "{name:?}");
        }
    }

    #[test]
    fn two_paths_that_differ_only_in_case_are_one_name_on_some_hosts() {
        assert!(check_names(&files(&["src/a.wzi", "src/b.wzi", "wzi.toml"])).is_ok());
        let (path, why) =
            check_names(&files(&["src/Util.wzi", "src/util.wzi"])).expect_err("clash");
        assert_eq!(path, "src/util.wzi");
        assert!(why.contains("only in case"), "{why}");
        let (_, why) =
            check_names(&files(&["Src/a.wzi", "src/b.wzi"])).expect_err("directory clash");
        assert!(why.contains("only in case"), "{why}");
        let (path, _) = check_names(&files(&["src/ok.wzi", "src/aux/x.wzi"])).expect_err("device");
        assert_eq!(path, "src/aux/x.wzi");
    }
}
