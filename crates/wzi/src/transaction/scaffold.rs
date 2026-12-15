use std::collections::BTreeMap;
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

use wizexec::io::{io_reason, raised};

use super::{ClaimedFile, Failure, exact_contents, opened_identity, parent_directory};

#[derive(Debug)]
pub struct File {
    pub path: PathBuf,
    pub contents: Vec<u8>,
}

pub(crate) struct ClaimedPath {
    path: PathBuf,
    identity: same_file::Handle,
}

struct PendingFile {
    claimed: ClaimedPath,
    contents: Vec<u8>,
}

struct Scaffold {
    root: Option<ClaimedPath>,
    directories: Vec<ClaimedPath>,
    files: Vec<PendingFile>,
    copies: Vec<ClaimedFile>,
}

impl ClaimedPath {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn directory(root: &Path) -> std::io::Result<Self> {
        std::fs::create_dir(root)?;
        let identity = match same_file::Handle::from_path(root) {
            Ok(identity) => identity,
            Err(error) => {
                let _ = std::fs::remove_dir(root);
                return Err(error);
            }
        };
        Ok(Self {
            path: root.to_path_buf(),
            identity,
        })
    }

    pub(crate) fn verify_directory(&self, kind: &str) -> std::io::Result<()> {
        verify_claimed(self, kind, true)
    }
}

impl Scaffold {
    fn claim(root: &Path) -> std::io::Result<Self> {
        Ok(Self {
            root: Some(ClaimedPath::directory(root)?),
            directories: Vec::new(),
            files: Vec::new(),
            copies: Vec::new(),
        })
    }

    fn directory(&mut self, path: &Path) -> std::io::Result<()> {
        self.verify_all()?;
        self.directories.push(ClaimedPath::directory(path)?);
        Ok(())
    }

    fn file(&mut self, path: PathBuf, bytes: &[u8]) -> std::io::Result<()> {
        self.verify_all()?;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)?;
        let identity = same_file::Handle::from_file(file)?;
        self.files.push(PendingFile {
            claimed: ClaimedPath { path, identity },
            contents: bytes.to_vec(),
        });
        let file = self
            .files
            .last()
            .expect("the created file was recorded")
            .claimed
            .identity
            .as_file();
        file.try_lock()?;
        let mut file = file;
        file.write_all(bytes)?;
        file.sync_all()
    }

    fn sync(&self) -> std::io::Result<()> {
        self.verify_all()?;
        for directory in &self.directories {
            sync_directory(&directory.path)?;
        }
        let root = self
            .root
            .as_ref()
            .expect("a live scaffold has a root")
            .path();
        sync_directory(root)?;
        sync_directory(parent_directory(root))
    }

    fn commit(mut self) -> ClaimedPath {
        self.root.take().expect("a live scaffold has a root")
    }

    fn verify_root(&self) -> std::io::Result<()> {
        let root = self.root.as_ref().expect("a live scaffold has a root");
        root.verify_directory("project root")
    }

    fn verify_all(&self) -> std::io::Result<()> {
        self.verify_root()?;
        for directory in &self.directories {
            directory.verify_directory("project directory")?;
        }
        for file in &self.files {
            verify_claimed(&file.claimed, "project file", false)?;
            verify_contents(file)?;
        }
        for file in &self.copies {
            if !file.names(&file.path)? {
                return Err(raised(
                    ErrorKind::AlreadyExists,
                    format!("{} changed identity", file.path.display()),
                ));
            }
        }
        Ok(())
    }

    fn abandon(&mut self) -> Vec<String> {
        let mut failures = Vec::new();
        while let Some(file) = self.copies.pop() {
            file.remove(&mut failures);
        }
        while let Some(file) = self.files.pop() {
            remove_claimed(&file.claimed, false, &mut failures);
        }
        while let Some(directory) = self.directories.pop() {
            remove_claimed(&directory, true, &mut failures);
        }
        if let Some(root) = self.root.take() {
            remove_claimed(&root, true, &mut failures);
        }
        failures
    }
}

impl Drop for Scaffold {
    fn drop(&mut self) {
        if self.root.is_some() {
            let _ = self.abandon();
        }
    }
}

fn sync_directory(path: &Path) -> std::io::Result<()> {
    if let Some(directory) = open_directory_for_sync(path)? {
        directory.sync_all()?;
    }
    Ok(())
}

fn verify_claimed(claimed: &ClaimedPath, kind: &str, directory: bool) -> std::io::Result<()> {
    let metadata = std::fs::symlink_metadata(&claimed.path)?;
    if is_link(&metadata) || metadata.is_dir() != directory {
        return Err(raised(
            std::io::ErrorKind::AlreadyExists,
            format!("{kind} {} changed kind", claimed.path.display()),
        ));
    }
    let current = same_file::Handle::from_path(&claimed.path)?;
    if current == claimed.identity {
        Ok(())
    } else {
        Err(raised(
            std::io::ErrorKind::AlreadyExists,
            format!("{kind} {} changed identity", claimed.path.display()),
        ))
    }
}

fn verify_contents(file: &PendingFile) -> std::io::Result<()> {
    if exact_contents(file.claimed.identity.as_file(), &file.contents)? {
        Ok(())
    } else {
        Err(raised(
            std::io::ErrorKind::InvalidData,
            format!(
                "project file {} changed contents while it was being scaffolded",
                file.claimed.path.display()
            ),
        ))
    }
}

fn remove_claimed(claimed: &ClaimedPath, directory: bool, failures: &mut Vec<String>) {
    let metadata = match std::fs::symlink_metadata(&claimed.path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            failures.push(format!("{}: {}", claimed.path.display(), io_reason(&error)));
            return;
        }
    };
    if is_link(&metadata) || metadata.is_dir() != directory {
        failures.push(format!("{} changed kind", claimed.path.display()));
        return;
    }
    match same_file::Handle::from_path(&claimed.path) {
        Ok(current) if current == claimed.identity => {
            let removed = if directory {
                std::fs::remove_dir(&claimed.path)
            } else {
                std::fs::remove_file(&claimed.path)
            };
            if let Err(error) = removed {
                failures.push(format!("{}: {}", claimed.path.display(), io_reason(&error)));
            }
        }
        Ok(_) => failures.push(format!("{} changed identity", claimed.path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            failures.push(format!("{}: {}", claimed.path.display(), io_reason(&error)));
        }
    }
}

fn failure(
    root: &Path,
    source: Option<&Path>,
    error: &io::Error,
    cleanup: Option<&[String]>,
) -> Failure {
    let cleanup = match cleanup {
        None => String::new(),
        Some([]) if source.is_some() => "; the incomplete copy was removed".to_string(),
        Some([]) => "; the incomplete scaffold was removed".to_string(),
        Some(paths) => format!(
            "; cleanup retained unverified or nonempty paths: {}",
            paths.join("; ")
        ),
    };
    match source {
        Some(path) => Failure {
            code: "cannot-copy",
            message: format!(
                "could not copy {}: {}{cleanup}",
                path.display(),
                io_reason(error)
            ),
        },
        None => Failure {
            code: "cannot-write",
            message: format!(
                "could not scaffold {}: {}{cleanup}",
                root.display(),
                io_reason(error)
            ),
        },
    }
}

#[cfg(unix)]
fn open_directory_for_sync(directory: &Path) -> std::io::Result<Option<std::fs::File>> {
    std::fs::File::open(directory).map(Some)
}

#[cfg(not(unix))]
#[expect(clippy::unnecessary_wraps, reason = "the signature Unix needs")]
fn open_directory_for_sync(_directory: &Path) -> std::io::Result<Option<std::fs::File>> {
    Ok(None)
}

pub fn project(root: &Path, files: &[File]) -> Result<(), Failure> {
    create(root, None, |scaffold| populate(scaffold, root, files)).map(drop)
}

fn is_link(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;

        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    metadata.is_symlink()
}

pub fn canonical_directory(path: &Path) -> io::Result<PathBuf> {
    let path = path.components().as_path();
    let metadata = std::fs::symlink_metadata(path)?;
    if is_link(&metadata) || !metadata.is_dir() {
        return Err(raised(
            ErrorKind::InvalidInput,
            format!("`{}` must be an ordinary directory", path.display()),
        ));
    }
    std::fs::canonicalize(path)
}

pub fn copy(
    from: &Path,
    root: &Path,
    changes: &BTreeMap<String, Option<String>>,
) -> Result<(), Failure> {
    copy_claimed(from, root, changes).map(drop)
}

pub(crate) fn copy_claimed(
    from: &Path,
    root: &Path,
    changes: &BTreeMap<String, Option<String>>,
) -> Result<ClaimedPath, Failure> {
    let invalid = |error: io::Error| failure(root, Some(from), &error, None);
    let source = canonical_directory(from).map_err(invalid)?;
    let parent = std::fs::canonicalize(parent_directory(root)).map_err(invalid)?;
    if parent.starts_with(&source) {
        return Err(invalid(raised(
            ErrorKind::InvalidInput,
            "the destination must be outside the source directory",
        )));
    }
    create(root, Some(from), |scaffold| {
        copy_entries(scaffold, &source, root, changes)
    })
}

fn copy_entries(
    scaffold: &mut Scaffold,
    from: &Path,
    root: &Path,
    changes: &BTreeMap<String, Option<String>>,
) -> io::Result<()> {
    let mut pending: BTreeMap<_, _> = changes
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_deref()))
        .collect();
    let mut stack = vec![(PathBuf::new(), None::<usize>)];
    while let Some((directory, index)) = stack.pop() {
        let source = from.join(&directory);
        let metadata = std::fs::symlink_metadata(&source)?;
        if is_link(&metadata) || !metadata.is_dir() {
            return Err(raised(
                ErrorKind::InvalidInput,
                format!("{} changed kind", source.display()),
            ));
        }
        let mut entries = std::fs::read_dir(&source)?.collect::<io::Result<Vec<_>>>()?;
        entries.sort_unstable_by_key(std::fs::DirEntry::file_name);
        for entry in entries {
            let name = entry.file_name();
            if name == ".git" {
                continue;
            }
            let relative = directory.join(name);
            let metadata = std::fs::symlink_metadata(entry.path())?;
            if is_link(&metadata) || !(metadata.is_file() || metadata.is_dir()) {
                return Err(raised(
                    ErrorKind::InvalidInput,
                    format!("`{}` is a link or special file", relative.display()),
                ));
            }
            match index {
                Some(i) => scaffold.directories[i].verify_directory("project directory")?,
                None => scaffold.verify_root()?,
            }
            let destination = root.join(&relative);
            if metadata.is_dir() {
                let claim = ClaimedPath::directory(&destination)?;
                stack.push((relative, Some(scaffold.directories.len())));
                scaffold.directories.push(claim);
                continue;
            }
            let change = relative.to_str().and_then(|key| {
                #[cfg(windows)]
                {
                    pending.remove(key.replace('\\', "/").as_str())
                }
                #[cfg(not(windows))]
                if key.contains('\\') {
                    None
                } else {
                    pending.remove(key)
                }
            });
            if let Some(None) = change {
                continue;
            }
            copy_file(
                scaffold,
                &entry.path(),
                destination,
                &metadata,
                change.flatten(),
            )?;
        }
    }
    if let Some((path, _)) = pending.first_key_value() {
        return Err(raised(
            ErrorKind::InvalidInput,
            format!("`{path}` does not name an existing project file"),
        ));
    }
    Ok(())
}

fn copy_file(
    scaffold: &mut Scaffold,
    source: &Path,
    destination: PathBuf,
    metadata: &std::fs::Metadata,
    text: Option<&str>,
) -> io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut target = options.open(&destination)?;
    scaffold.copies.push(ClaimedFile {
        path: destination,
        identity: opened_identity(&target)?,
    });
    if let Some(text) = text {
        target.write_all(text.as_bytes())?;
    } else {
        let mut input = open_source(source)?;
        let opened = input.metadata()?;
        if !opened.is_file()
            || is_link(&opened)
            || io::copy(&mut input, &mut target)? != metadata.len()
        {
            return Err(raised(
                ErrorKind::InvalidData,
                format!("{} changed while being copied", source.display()),
            ));
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        target.set_permissions(std::fs::Permissions::from_mode(
            metadata.permissions().mode() & 0o777,
        ))?;
    }
    target.sync_all()
}

#[cfg(unix)]
fn open_source(path: &Path) -> io::Result<std::fs::File> {
    use rustix::fs::{Mode, OFlags, open};
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    Ok(std::fs::File::from(open(path, flags, Mode::empty())?))
}

#[cfg(not(unix))]
fn open_source(path: &Path) -> io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    options.read(true).open(path)
}

fn create(
    root: &Path,
    source: Option<&Path>,
    populate: impl FnOnce(&mut Scaffold) -> io::Result<()>,
) -> Result<ClaimedPath, Failure> {
    let name = root.display().to_string();
    let mut scaffold = match Scaffold::claim(root) {
        Ok(scaffold) => scaffold,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(Failure {
                code: "already-exists",
                message: format!("`{name}` already exists"),
            });
        }
        Err(error) => return Err(failure(root, source, &error, None)),
    };
    match populate(&mut scaffold).and_then(|()| scaffold.sync()) {
        Ok(()) => Ok(scaffold.commit()),
        Err(error) => {
            let cleanup = scaffold.abandon();
            Err(failure(root, source, &error, Some(&cleanup)))
        }
    }
}

fn populate(scaffold: &mut Scaffold, root: &Path, files: &[File]) -> std::io::Result<()> {
    use std::path::Component;

    for file in files {
        let mut parts = file.path.components().peekable();
        let mut path = root.to_path_buf();
        while let Some(part) = parts.next() {
            let Component::Normal(part) = part else {
                return Err(raised(
                    std::io::ErrorKind::InvalidInput,
                    "invalid scaffold path",
                ));
            };
            path.push(part);
            let claimed = scaffold.directories.iter().any(|claim| claim.path == path);
            if parts.peek().is_some() && !claimed {
                scaffold.directory(&path)?;
            }
        }
        scaffold.file(path, &file.contents)?;
    }
    Ok(())
}
