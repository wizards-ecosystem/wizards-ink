use std::path::{Path, PathBuf};

use super::Failure;

#[derive(Debug)]
pub(super) struct Publication {
    warnings: Vec<String>,
}

impl Publication {
    pub(super) fn report(self) {
        for warning in self.warnings {
            eprintln!("warning: {warning}");
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Point {
    OriginalClaimed,
    Staged,
    BeforeWithdraw,
    BeforeMove,
    Withdrawn,
    Installed,
}

struct Parent {
    path: PathBuf,
    identity: same_file::Handle,
}

impl Parent {
    fn open(path: &Path) -> Result<Self, Failure> {
        if path.file_name().is_none() {
            return Err(cannot_write(path, "the output path has no filename"));
        }
        let parent = parent_directory(path);
        let identity = same_file::Handle::from_path(parent)
            .map_err(|error| io_failure(path, error, Vec::new()))?;
        if !identity
            .as_file()
            .metadata()
            .map_err(|error| io_failure(path, error, Vec::new()))?
            .is_dir()
        {
            return Err(cannot_write(path, "the output parent is not a directory"));
        }
        Ok(Self {
            path: parent.to_path_buf(),
            identity,
        })
    }

    fn verify(&self) -> std::io::Result<()> {
        let current = same_file::Handle::from_path(&self.path)?;
        if current == self.identity && current.as_file().metadata()?.is_dir() {
            Ok(())
        } else {
            Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("output parent {} changed identity", self.path.display()),
            ))
        }
    }

    fn sync(&self) -> std::io::Result<()> {
        self.verify()?;
        #[cfg(unix)]
        self.identity.as_file().sync_all()?;
        Ok(())
    }
}

struct ClaimedFile {
    path: PathBuf,
    identity: same_file::Handle,
}

impl ClaimedFile {
    fn verify(&self) -> std::io::Result<()> {
        let metadata = std::fs::symlink_metadata(&self.path)?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("{} changed kind", self.path.display()),
            ));
        }
        let current = same_file::Handle::from_path(&self.path)?;
        if current == self.identity {
            Ok(())
        } else {
            Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("{} changed identity", self.path.display()),
            ))
        }
    }
}

struct Original {
    file: ClaimedFile,
    permissions: std::fs::Permissions,
}

impl Original {
    fn open(path: &Path, expected: Option<&[u8]>) -> Result<Option<Self>, Failure> {
        let metadata = match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io_failure(path, error, Vec::new())),
        };
        if metadata.file_type().is_symlink() {
            return Err(cannot_write(path, "the output path is a symbolic link"));
        }
        if !metadata.is_file() {
            return Err(cannot_write(path, "the output path is not a regular file"));
        }
        if metadata.permissions().readonly() {
            return Err(cannot_write(path, "the output file is read-only"));
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(|error| io_failure(path, error, Vec::new()))?;
        let identity = same_file::Handle::from_file(file)
            .map_err(|error| io_failure(path, error, Vec::new()))?;
        let permissions = identity
            .as_file()
            .metadata()
            .map_err(|error| io_failure(path, error, Vec::new()))?
            .permissions();
        if permissions.readonly() {
            return Err(cannot_write(path, "the output file is read-only"));
        }
        match identity.as_file().try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(cannot_write(path, "the output file is busy"));
            }
            Err(std::fs::TryLockError::Error(error)) => {
                return Err(io_failure(path, error, Vec::new()));
            }
        }
        let file = ClaimedFile {
            path: path.to_path_buf(),
            identity,
        };
        verify_original(&file, expected)?;
        Ok(Some(Self { file, permissions }))
    }
}

pub(super) fn publish(
    path: &Path,
    contents: &[u8],
    expected: Option<&[u8]>,
) -> Result<Publication, Failure> {
    publish_with(path, contents, expected, |_| {})
}

pub(super) fn publish_new(path: &Path, contents: &[u8]) -> Result<Publication, Failure> {
    publish_new_with(path, contents, |_| {})
}

pub(super) fn exact_contents(file: &std::fs::File, expected: &[u8]) -> std::io::Result<bool> {
    use std::io::{Read, Seek};

    let mut file = file;
    file.seek(std::io::SeekFrom::Start(0))?;
    let mut actual = [0; 64 * 1024];
    let mut matches = true;
    for expected in expected.chunks(actual.len()) {
        match file.read_exact(&mut actual[..expected.len()]) {
            Ok(()) => matches &= actual[..expected.len()] == *expected,
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                matches = false;
                break;
            }
            Err(error) => return Err(error),
        }
    }
    let mut extra = [0];
    let trailing = if matches { file.read(&mut extra)? } else { 0 };
    file.seek(std::io::SeekFrom::Start(0))?;
    Ok(matches && trailing == 0)
}

pub(super) fn reserve_sibling(
    path: &Path,
    purpose: &str,
    exhausted: &str,
) -> std::io::Result<(PathBuf, same_file::Handle)> {
    let parent = parent_directory(path);
    for _ in 0..64 {
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|error| std::io::Error::other(error.to_string()))?;
        let candidate = parent.join(format!(
            ".wzi-{purpose}-{:032x}",
            u128::from_le_bytes(random)
        ));
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => return same_file::Handle::from_file(file).map(|file| (candidate, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        exhausted,
    ))
}

pub(super) fn parent_directory(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

pub(super) fn regular_file_identity(path: &Path) -> std::io::Result<same_file::Handle> {
    let metadata = std::fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("{} changed kind", path.display()),
        ));
    }
    same_file::Handle::from_path(path)
}

fn cannot_write(path: &Path, message: &str) -> Failure {
    Failure::Message {
        code: "cannot-write",
        message: format!("cannot write {}: {message}", path.display()),
    }
}

fn io_failure(path: &Path, error: std::io::Error, cleanup: Vec<String>) -> Failure {
    let cleanup = if cleanup.is_empty() {
        String::new()
    } else {
        format!("; cleanup retained: {}", cleanup.join("; "))
    };
    Failure::Message {
        code: "cannot-write",
        message: format!("cannot write {}: {error}{cleanup}", path.display()),
    }
}

fn verify_original(file: &ClaimedFile, expected: Option<&[u8]>) -> Result<(), Failure> {
    match verify_original_io(file, expected) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::InvalidData => Err(Failure::Message {
            code: "stale-output",
            message: format!("{} changed after it was read", file.path.display()),
        }),
        Err(error) => Err(io_failure(&file.path, error, Vec::new())),
    }
}

fn publish_with(
    path: &Path,
    contents: &[u8],
    expected: Option<&[u8]>,
    mut at: impl FnMut(Point),
) -> Result<Publication, Failure> {
    let parent = Parent::open(path)?;
    let original = Original::open(path, expected)?;
    if original.is_some() {
        at(Point::OriginalClaimed);
    }
    if let Some(original) = &original {
        match exact_contents(original.file.identity.as_file(), contents) {
            Ok(true) => {
                if let Err(error) = original.file.verify() {
                    return Err(io_failure(path, error, Vec::new()));
                }
                match exact_contents(original.file.identity.as_file(), contents) {
                    Ok(true) => {
                        return Ok(Publication {
                            warnings: Vec::new(),
                        });
                    }
                    Ok(false) => {}
                    Err(error) => return Err(io_failure(path, error, Vec::new())),
                }
            }
            Ok(false) => {}
            Err(error) => return Err(io_failure(path, error, Vec::new())),
        }
    }
    let permissions = original
        .as_ref()
        .map(|original| original.permissions.clone());
    let stage = prepare_stage(path, contents, permissions)?;
    at(Point::Staged);

    match original {
        Some(original) => replace(path, expected, &parent, original, stage, &mut at),
        None => install_new(path, &parent, stage, &mut at),
    }
}

fn publish_new_with(
    path: &Path,
    contents: &[u8],
    mut at: impl FnMut(Point),
) -> Result<Publication, Failure> {
    let parent = Parent::open(path)?;
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Ok(_) => return Err(cannot_write(path, "the output path already exists")),
        Err(error) => return Err(io_failure(path, error, Vec::new())),
    }
    let stage = prepare_stage(path, contents, None)?;
    at(Point::Staged);
    install_new(path, &parent, stage, &mut at)
}

fn verify_original_io(file: &ClaimedFile, expected: Option<&[u8]>) -> std::io::Result<()> {
    file.verify()?;
    if let Some(expected) = expected
        && !exact_contents(file.identity.as_file(), expected)?
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "output changed after it was read",
        ));
    }
    Ok(())
}

fn prepare_stage(
    path: &Path,
    contents: &[u8],
    permissions: Option<std::fs::Permissions>,
) -> Result<ClaimedFile, Failure> {
    use std::io::Write;

    let stage =
        claim_sibling(path, "output").map_err(|error| io_failure(path, error, Vec::new()))?;
    let prepared = (|| {
        stage.identity.as_file().try_lock().map_err(lock_error)?;
        if let Some(permissions) = permissions {
            stage.identity.as_file().set_permissions(permissions)?;
        }
        let mut file = stage.identity.as_file();
        file.write_all(contents)?;
        file.sync_all()?;
        if exact_contents(stage.identity.as_file(), contents)? {
            Ok(())
        } else {
            Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "the staged output changed contents",
            ))
        }
    })();
    if let Err(error) = prepared {
        return Err(io_failure(path, error, cleanup_files([stage])));
    }
    Ok(stage)
}

fn replace(
    path: &Path,
    expected: Option<&[u8]>,
    parent: &Parent,
    original: Original,
    stage: ClaimedFile,
    at: &mut impl FnMut(Point),
) -> Result<Publication, Failure> {
    let (rollback, stage) = withdraw_original(path, expected, parent, original, stage, at)?;

    if let Err(error) = parent
        .verify()
        .and_then(|()| stage.verify())
        .and_then(|()| std::fs::hard_link(&stage.path, path))
    {
        let detail = restore(path, parent, rollback);
        return Err(io_failure(path, error, with_cleanup(detail, stage)));
    }
    at(Point::Installed);
    if let Err(error) = verify_installed(path, &stage) {
        let mut cleanup = vec![format!(
            "original output retained at {}",
            rollback.path.display()
        )];
        cleanup.extend(cleanup_files([stage]));
        return Err(io_failure(path, error, cleanup));
    }

    let mut warnings = Vec::new();
    if let Err(error) = parent.sync() {
        warnings.push(format!(
            "{} was replaced, but its directory metadata could not be synchronized: {error}",
            path.display()
        ));
    }
    warnings.extend(cleanup_files([rollback, stage]));
    if let Err(error) = parent.sync() {
        warnings.push(format!(
            "{} was replaced, but cleanup metadata could not be synchronized: {error}",
            path.display()
        ));
    }
    Ok(Publication { warnings })
}

fn install_new(
    path: &Path,
    parent: &Parent,
    stage: ClaimedFile,
    at: &mut impl FnMut(Point),
) -> Result<Publication, Failure> {
    if let Err(error) = parent.verify().and_then(|()| stage.verify()) {
        return Err(io_failure(path, error, cleanup_files([stage])));
    }
    if let Err(error) = std::fs::hard_link(&stage.path, path) {
        return Err(io_failure(path, error, cleanup_files([stage])));
    }
    at(Point::Installed);
    if let Err(error) = verify_installed(path, &stage) {
        return Err(io_failure(path, error, cleanup_files([stage])));
    }

    let mut warnings = Vec::new();
    if let Err(error) = parent.sync() {
        warnings.push(format!(
            "{} was installed, but its directory metadata could not be synchronized: {error}",
            path.display()
        ));
    }
    warnings.extend(cleanup_files([stage]));
    if let Err(error) = parent.sync() {
        warnings.push(format!(
            "{} was installed, but cleanup metadata could not be synchronized: {error}",
            path.display()
        ));
    }
    Ok(Publication { warnings })
}

fn claim_sibling(path: &Path, purpose: &str) -> std::io::Result<ClaimedFile> {
    let (path, identity) = reserve_sibling(
        path,
        purpose,
        "cannot reserve an output transaction filename",
    )?;
    Ok(ClaimedFile { path, identity })
}

fn lock_error(error: std::fs::TryLockError) -> std::io::Error {
    match error {
        std::fs::TryLockError::WouldBlock => {
            std::io::Error::new(std::io::ErrorKind::WouldBlock, "the output file is busy")
        }
        std::fs::TryLockError::Error(error) => error,
    }
}

fn cleanup_files(files: impl IntoIterator<Item = ClaimedFile>) -> Vec<String> {
    let mut failures = Vec::new();
    for file in files {
        match file
            .verify()
            .and_then(|()| std::fs::remove_file(&file.path))
        {
            Ok(()) => {}
            Err(error) => failures.push(format!("retain {}: {error}", file.path.display())),
        }
    }
    failures
}

fn withdraw_original(
    path: &Path,
    expected: Option<&[u8]>,
    parent: &Parent,
    original: Original,
    stage: ClaimedFile,
    at: &mut impl FnMut(Point),
) -> Result<(ClaimedFile, ClaimedFile), Failure> {
    at(Point::BeforeWithdraw);
    if let Err(error) = parent
        .verify()
        .and_then(|()| stage.verify())
        .and_then(|()| verify_original_io(&original.file, expected))
    {
        return Err(io_failure(path, error, cleanup_files([stage])));
    }

    let rollback_claim = match claim_sibling(path, "output-rollback") {
        Ok(claim) => claim,
        Err(error) => return Err(io_failure(path, error, cleanup_files([stage]))),
    };
    if let Err(error) = original.file.identity.as_file().unlock() {
        return Err(io_failure(
            path,
            error,
            cleanup_files([rollback_claim, stage]),
        ));
    }
    at(Point::BeforeMove);
    let rollback_path = rollback_claim.path.clone();
    let moved = std::fs::rename(path, &rollback_path);
    if let Err(error) = moved {
        return Err(io_failure(
            path,
            error,
            cleanup_files([rollback_claim, stage]),
        ));
    }
    drop(rollback_claim);
    let moved = match claim_existing(&rollback_path) {
        Ok(moved) => moved,
        Err(error) => {
            let mut cleanup = vec![format!(
                "concurrent output retained at {}",
                rollback_path.display()
            )];
            cleanup.extend(cleanup_files([stage]));
            return Err(io_failure(path, error, cleanup));
        }
    };
    if moved.identity != original.file.identity {
        let detail = restore(path, parent, moved);
        return Err(io_failure(
            path,
            std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "the output changed identity at the commit boundary",
            ),
            with_cleanup(detail, stage),
        ));
    }
    let rollback = ClaimedFile {
        path: rollback_path,
        identity: original.file.identity,
    };
    match rollback.identity.as_file().try_lock() {
        Ok(()) => {}
        Err(error) => {
            let detail = restore(path, parent, rollback);
            return Err(io_failure(
                path,
                lock_error(error),
                with_cleanup(detail, stage),
            ));
        }
    }
    if let Err(error) = verify_original_io(&rollback, expected) {
        let detail = restore(path, parent, rollback);
        return Err(io_failure(path, error, with_cleanup(detail, stage)));
    }
    at(Point::Withdrawn);
    Ok((rollback, stage))
}

fn restore(path: &Path, parent: &Parent, rollback: ClaimedFile) -> Vec<String> {
    let mut detail = Vec::new();
    let restored = rollback
        .verify()
        .and_then(|()| std::fs::hard_link(&rollback.path, path));
    match restored {
        Ok(()) => {
            if let Err(error) = verify_installed(path, &rollback) {
                detail.push(format!(
                    "original output retained at {} after restoration could not be verified: {error}",
                    rollback.path.display()
                ));
                return detail;
            }
            detail.extend(cleanup_files([rollback]));
            if let Err(error) = parent.sync() {
                detail.push(format!(
                    "restoration metadata was not synchronized: {error}"
                ));
            }
        }
        Err(error) => detail.push(format!(
            "original output retained at {} after restoration failed: {error}",
            rollback.path.display()
        )),
    }
    detail
}

fn with_cleanup(mut detail: Vec<String>, stage: ClaimedFile) -> Vec<String> {
    detail.extend(cleanup_files([stage]));
    detail
}

fn verify_installed(path: &Path, installed: &ClaimedFile) -> std::io::Result<()> {
    let metadata = std::fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "installed output changed kind",
        ));
    }
    let current = same_file::Handle::from_path(path)?;
    if current == installed.identity {
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "installed output changed identity",
        ))
    }
}

fn claim_existing(path: &Path) -> std::io::Result<ClaimedFile> {
    Ok(ClaimedFile {
        path: path.to_path_buf(),
        identity: regular_file_identity(path)?,
    })
}

#[cfg(test)]
mod tests;
