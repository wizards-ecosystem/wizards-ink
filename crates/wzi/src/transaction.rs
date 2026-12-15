// A commit never moves or removes an original before its replacement is durably in place: an edited file is replaced
// by one atomic rename of a synced staged copy, its original kept under a second hard link until every file is in,
// a name is reused only while it still names the file claimed under it, and a renamed file is never open, because
// WSL's drvfs cannot reopen an open file under its new name.
use std::path::{Path, PathBuf};

use wizexec::io::io_reason;

pub mod scaffold;

#[derive(Debug)]
pub struct Failure {
    pub code: &'static str,
    pub message: String,
}

#[derive(Debug)]
pub struct CommitChange {
    pub old_path: PathBuf,
    pub new_path: PathBuf,
    pub original: Vec<u8>,
    pub source: Vec<u8>,
}

#[derive(Debug)]
pub struct InstallChange {
    pub path: PathBuf,
    pub original: Option<Vec<u8>>,
    pub source: Vec<u8>,
}

struct StagedInstall<'change> {
    change: &'change InstallChange,
    parent: DirectoryClaim,
    original: Option<same_file::Handle>,
    staged: Option<PathBuf>,
    backup: Option<PathBuf>,
    installed: bool,
}

struct StagedChange<'change> {
    change: &'change CommitChange,
    source: same_file::Handle,
    staged: Option<PathBuf>,
    backup: Option<PathBuf>,
    installed: bool,
}

struct DirectoryClaim {
    path: PathBuf,
    identity: same_file::Handle,
}

impl DirectoryClaim {
    fn open(path: &Path) -> std::io::Result<Self> {
        if path.file_name().is_none() {
            return Err(wizexec::io::raised(
                std::io::ErrorKind::InvalidInput,
                "transaction path has no filename",
            ));
        }
        let parent = parent_directory(path);
        let identity = same_file::Handle::from_path(parent)?;
        if !identity.as_file().metadata()?.is_dir() {
            return Err(wizexec::io::raised(
                std::io::ErrorKind::NotADirectory,
                format!("{} is not a directory", parent.display()),
            ));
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
            Err(wizexec::io::raised(
                std::io::ErrorKind::AlreadyExists,
                format!("directory {} changed identity", self.path.display()),
            ))
        }
    }

    #[cfg_attr(
        not(unix),
        expect(
            clippy::unused_self,
            clippy::unnecessary_wraps,
            reason = "only Unix syncs the identity file"
        )
    )]
    fn sync_identity(&self) -> std::io::Result<()> {
        #[cfg(unix)]
        self.identity.as_file().sync_all()?;
        Ok(())
    }
}

pub fn publish(path: &Path, contents: &[u8], expected: Option<&[u8]>) -> Result<(), Failure> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && expected.is_some() => {
            return Err(Failure {
                code: "stale-source",
                message: format!("{} changed since it was read", path.display()),
            });
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return publish_new(path, contents, None);
        }
        Err(error) => return Err(write_failure(path, &error, &[])),
    };
    let current = if metadata.is_file() {
        std::fs::read(path).map_err(|error| write_failure(path, &error, &[]))?
    } else {
        Vec::new()
    };
    if metadata.is_file()
        && current == contents
        && expected.is_none_or(|expected| expected == current)
    {
        return Ok(());
    }
    commit_changes(&[CommitChange {
        old_path: path.to_path_buf(),
        new_path: path.to_path_buf(),
        original: expected.map_or(current, <[u8]>::to_vec),
        source: contents.to_vec(),
    }])
}

pub fn publish_new(
    path: &Path,
    contents: &[u8],
    permissions: Option<std::fs::Permissions>,
) -> Result<(), Failure> {
    let parent = DirectoryClaim::open(path).map_err(|error| write_failure(path, &error, &[]))?;
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Ok(_) => {
            let exists =
                wizexec::io::raised(std::io::ErrorKind::AlreadyExists, "the path already exists");
            return Err(write_failure(path, &exists, &[]));
        }
        Err(error) => return Err(write_failure(path, &error, &[])),
    }
    let staged =
        stage(path, contents, permissions).map_err(|error| write_failure(path, &error, &[]))?;
    let installed = parent
        .verify()
        .and_then(|()| std::fs::hard_link(&staged, path));
    let mut leftovers = Vec::new();
    remove_transaction_file(&staged, &mut leftovers);
    if let Err(error) = installed {
        return Err(write_failure(path, &error, &leftovers));
    }
    if let Err(error) = parent.sync_identity() {
        leftovers.push(format!(
            "sync {}: {}",
            parent.path.display(),
            io_reason(&error)
        ));
    }
    if leftovers.is_empty() {
        Ok(())
    } else {
        Err(Failure {
            code: "cannot-clean-transaction",
            message: format!(
                "{} was written, but cleanup failed: {}",
                path.display(),
                leftovers.join("; ")
            ),
        })
    }
}

pub fn commit_installs(changes: &[InstallChange]) -> Result<(), Failure> {
    if changes.is_empty() {
        return Ok(());
    }
    let mut staged = Vec::with_capacity(changes.len());
    for (index, change) in changes.iter().enumerate() {
        if changes[..index]
            .iter()
            .any(|earlier| same_file_path(&earlier.path, &change.path))
        {
            return Err(install_failure(
                &mut staged,
                &change.path,
                "more than one install names this destination",
            ));
        }
        let item = prepare_install(change, &mut staged)?;
        staged.push(item);
    }
    for index in 0..staged.len() {
        if staged[index].original.is_some() {
            let path = &changes[index].path;
            match link_sibling(path, "rollback") {
                Ok(backup) => staged[index].backup = Some(backup),
                Err(error) => {
                    return Err(install_failure(&mut staged, path, &io_reason(&error)));
                }
            }
        }
    }
    let parents: Vec<_> = staged.iter().map(|item| item.parent.path.clone()).collect();
    if let Err(error) = sync_all_parents(&parents) {
        return Err(install_failure(
            &mut staged,
            &changes[0].path,
            &io_reason(&error),
        ));
    }
    for index in 0..staged.len() {
        let path = &changes[index].path;
        let claimed = before_install(index, path).and_then(|()| install_claimed(&staged[index]));
        match claimed {
            Ok(true) => {}
            Ok(false) => {
                return Err(install_failure(
                    &mut staged,
                    path,
                    "the destination changed since it was read",
                ));
            }
            Err(error) => {
                return Err(install_failure(&mut staged, path, &io_reason(&error)));
            }
        }
        let installed = {
            let item = &staged[index];
            let source = item
                .staged
                .as_ref()
                .expect("every install has a staged file");
            if item.original.is_some() {
                std::fs::rename(source, path)
            } else {
                std::fs::hard_link(source, path)
            }
        };
        if let Err(error) = installed {
            return Err(install_failure(&mut staged, path, &io_reason(&error)));
        }
        staged[index].installed = true;
        if staged[index].original.is_some() {
            staged[index].staged = None;
        }
    }
    if let Err(error) = sync_all_parents(&parents) {
        return Err(install_failure(
            &mut staged,
            &changes[0].path,
            &io_reason(&error),
        ));
    }
    let mut leftovers = Vec::new();
    for item in &mut staged {
        if let Some(path) = item.staged.take() {
            remove_transaction_file(&path, &mut leftovers);
        }
        if let Some(path) = item.backup.take() {
            remove_transaction_file(&path, &mut leftovers);
        }
    }
    if let Err(error) = sync_all_parents(&parents) {
        leftovers.push(format!("sync: {}", io_reason(&error)));
    }
    if leftovers.is_empty() {
        Ok(())
    } else {
        Err(Failure {
            code: "cannot-clean-transaction",
            message: format!(
                "skill files were committed, but transaction files remain: {}",
                leftovers.join("; ")
            ),
        })
    }
}

fn prepare_install<'change>(
    change: &'change InstallChange,
    staged: &mut Vec<StagedInstall<'change>>,
) -> Result<StagedInstall<'change>, Failure> {
    let path = &change.path;
    let parent = DirectoryClaim::open(path)
        .map_err(|error| install_failure(staged, path, &io_reason(&error)))?;
    let (original, permissions) = match (std::fs::symlink_metadata(path), &change.original) {
        (Err(error), None) if error.kind() == std::io::ErrorKind::NotFound => (None, None),
        (Ok(metadata), Some(expected))
            if metadata.is_file() && !metadata.file_type().is_symlink() =>
        {
            let file = same_file::Handle::from_path(path)
                .map_err(|error| install_failure(staged, path, &io_reason(&error)))?;
            match file.as_file().try_lock() {
                Ok(()) => {}
                Err(std::fs::TryLockError::WouldBlock) => {
                    return Err(install_failure(staged, path, "the file is busy"));
                }
                Err(std::fs::TryLockError::Error(error)) => {
                    return Err(install_failure(staged, path, &io_reason(&error)));
                }
            }
            match exact_contents(file.as_file(), expected) {
                Ok(true) => {}
                Ok(false) => {
                    return Err(install_failure(
                        staged,
                        path,
                        "the file changed since it was read",
                    ));
                }
                Err(error) => return Err(install_failure(staged, path, &io_reason(&error))),
            }
            let permissions = file
                .as_file()
                .metadata()
                .map_err(|error| install_failure(staged, path, &io_reason(&error)))?
                .permissions();
            if permissions.readonly() {
                return Err(install_failure(staged, path, "the file is read-only"));
            }
            (Some(file), Some(permissions))
        }
        (Ok(metadata), _) if !metadata.is_file() || metadata.file_type().is_symlink() => {
            return Err(install_failure(
                staged,
                path,
                "the destination is not a regular file (a link is not followed)",
            ));
        }
        (Ok(_), None) | (Err(_), Some(_)) => {
            return Err(install_failure(
                staged,
                path,
                "the destination changed since it was read",
            ));
        }
        (Err(error), _) => return Err(install_failure(staged, path, &io_reason(&error))),
    };
    let staged_path = stage(path, &change.source, permissions)
        .map_err(|error| install_failure(staged, path, &io_reason(&error)))?;
    Ok(StagedInstall {
        change,
        parent,
        original,
        staged: Some(staged_path),
        backup: None,
        installed: false,
    })
}

fn install_claimed(item: &StagedInstall<'_>) -> std::io::Result<bool> {
    item.parent.verify()?;
    match (&item.original, &item.change.original) {
        (Some(original), Some(expected)) => {
            if !exact_contents(original.as_file(), expected)?
                || !names(&item.change.path, original)?
            {
                return Ok(false);
            }
            match &item.backup {
                Some(backup) => names(backup, original),
                None => Ok(false),
            }
        }
        (None, None) => match std::fs::symlink_metadata(&item.change.path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
            Ok(_) => Ok(false),
            Err(error) => Err(error),
        },
        _ => Ok(false),
    }
}

fn install_failure(staged: &mut [StagedInstall<'_>], path: &Path, reason: &str) -> Failure {
    let rollback = rollback_installs(staged);
    Failure {
        code: "cannot-commit-installs",
        message: format!(
            "cannot install {}: {reason}; {}",
            path.display(),
            rollback_summary(&rollback)
        ),
    }
}

fn rollback_installs(staged: &mut [StagedInstall<'_>]) -> Vec<String> {
    let mut failures = Vec::new();
    for item in staged.iter_mut().rev() {
        if item.installed {
            let path = &item.change.path;
            let restored = require_file(path, &item.change.source, "installed file").and_then(
                |()| match &item.backup {
                    Some(backup) => std::fs::rename(backup, path),
                    None => std::fs::remove_file(path),
                },
            );
            if let Err(error) = restored {
                failures.push(format!("restore {}: {}", path.display(), io_reason(&error)));
                if let Some(backup) = item.backup.take() {
                    failures.push(format!("original retained at {}", backup.display()));
                }
            } else {
                item.backup = None;
            }
        }
        if let Some(path) = item.staged.take() {
            remove_transaction_file(&path, &mut failures);
        }
        if let Some(path) = item.backup.take() {
            remove_transaction_file(&path, &mut failures);
        }
    }
    failures
}

fn write_failure(path: &Path, error: &std::io::Error, cleanup: &[String]) -> Failure {
    let cleanup = if cleanup.is_empty() {
        String::new()
    } else {
        format!("; cleanup retained: {}", cleanup.join("; "))
    };
    Failure {
        code: "cannot-write",
        message: format!(
            "cannot write {}: {}{cleanup}",
            path.display(),
            io_reason(error)
        ),
    }
}

pub fn commit_changes(changes: &[CommitChange]) -> Result<(), Failure> {
    if changes.is_empty() {
        return Ok(());
    }
    if let Err((path, error)) = validate_destinations(changes) {
        return Err(Failure {
            code: "cannot-commit-edits",
            message: format!(
                "cannot commit edits at {}: {}; no files were changed",
                path.display(),
                io_reason(&error)
            ),
        });
    }
    let mut staged = Vec::with_capacity(changes.len());
    for change in changes {
        let item = prepare(change, &mut staged)?;
        staged.push(item);
    }
    for index in 0..staged.len() {
        link_backup(&mut staged, index)?;
    }
    let parents = parent_directories(changes);
    if let Err(error) = sync_all_parents(&parents) {
        let path = &changes[0].new_path;
        return Err(roll_back_commit(&mut staged, path, &error));
    }
    for index in 0..staged.len() {
        let path = &staged[index].change.new_path;
        match still_claimed(index, &staged[index]) {
            Ok(true) => {}
            Ok(false) => return Err(stale(&mut staged, path)),
            Err(error) => return Err(roll_back_commit(&mut staged, path, &error)),
        }
        if let Err(error) = install(&mut staged[index]) {
            return Err(roll_back_commit(&mut staged, path, &error));
        }
    }
    if let Err(error) = sync_all_parents(&parents) {
        let rollback = rollback_changes(&mut staged);
        return Err(Failure {
            code: "cannot-sync-transaction",
            message: format!(
                "cannot synchronize the installed edits: {}; no edits were committed; {}",
                io_reason(&error),
                rollback_summary(&rollback)
            ),
        });
    }
    finish(&mut staged, &parents)
}

fn validate_destinations(changes: &[CommitChange]) -> Result<(), (PathBuf, std::io::Error)> {
    for (index, change) in changes.iter().enumerate() {
        if changes[..index]
            .iter()
            .any(|earlier| same_file_path(&earlier.new_path, &change.new_path))
        {
            return Err((
                change.new_path.clone(),
                wizexec::io::raised(
                    std::io::ErrorKind::AlreadyExists,
                    "more than one edit names this destination",
                ),
            ));
        }
        match std::fs::symlink_metadata(&change.new_path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Ok(_)
                if changes
                    .iter()
                    .any(|source| same_file_path(&source.old_path, &change.new_path)) => {}
            Ok(_) => {
                return Err((
                    change.new_path.clone(),
                    wizexec::io::raised(
                        std::io::ErrorKind::AlreadyExists,
                        "destination already exists",
                    ),
                ));
            }
            Err(error) => return Err((change.new_path.clone(), error)),
        }
    }
    Ok(())
}

// Claims the source and writes and syncs the new bytes beside the destination; nothing the user sees has changed yet.
fn prepare<'change>(
    change: &'change CommitChange,
    staged: &mut [StagedChange<'change>],
) -> Result<StagedChange<'change>, Failure> {
    let (source, permissions) = claim_source(change, staged)?;
    let mut item = StagedChange {
        change,
        source,
        staged: None,
        backup: None,
        installed: false,
    };
    match stage(&change.new_path, &change.source, Some(permissions)) {
        Ok(staged_path) => {
            item.staged = Some(staged_path);
            Ok(item)
        }
        Err(error) => {
            let mut rollback = rollback_changes(staged);
            rollback.extend(discard(&mut item));
            Err(commit_failure(&change.new_path, &error, &rollback))
        }
    }
}

// A destination that an edit's source occupies gets a second name, which must hold the file claimed there.
fn link_backup(staged: &mut [StagedChange<'_>], index: usize) -> Result<(), Failure> {
    let change = staged[index].change;
    let path = &change.new_path;
    let Some(occupant) = staged
        .iter()
        .position(|item| same_file_path(&item.change.old_path, path))
    else {
        return Ok(());
    };
    let backup = match link_sibling(path, "rollback") {
        Ok(backup) => backup,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(stale(staged, path));
        }
        Err(error) => return Err(roll_back_commit(staged, path, &error)),
    };
    let held = names(&backup, &staged[occupant].source);
    staged[index].backup = Some(backup);
    match held {
        Ok(true) => Ok(()),
        Ok(false) => Err(stale(staged, path)),
        Err(error) => Err(roll_back_commit(staged, path, &error)),
    }
}

// The source still holds the planned bytes, and the destination still names the file its backup holds.
fn still_claimed(index: usize, item: &StagedChange<'_>) -> std::io::Result<bool> {
    before_install(index, &item.change.new_path)?;
    if !exact_contents(item.source.as_file(), &item.change.original)? {
        return Ok(false);
    }
    match &item.backup {
        Some(backup) => names(
            &item.change.new_path,
            &same_file::Handle::from_path(backup)?,
        ),
        None => Ok(true),
    }
}

// The destination becomes the staged file in one step: a rename over an existing file, a link to a new one.
fn install(item: &mut StagedChange<'_>) -> std::io::Result<()> {
    let staged = item
        .staged
        .clone()
        .expect("an edit not yet installed has its staged file");
    let new_path = &item.change.new_path;
    if item.backup.is_some() {
        std::fs::rename(&staged, new_path)?;
    } else {
        std::fs::hard_link(&staged, new_path)?;
        item.installed = true;
        std::fs::remove_file(&staged)?;
    }
    item.staged = None;
    item.installed = true;
    Ok(())
}

// Every file is in and synced: a moved file's old name goes once each still names its claimed file, then the
// transaction's second names.
fn finish(staged: &mut [StagedChange<'_>], parents: &[PathBuf]) -> Result<(), Failure> {
    for index in 0..staged.len() {
        let change = staged[index].change;
        if !retires(staged, change) {
            continue;
        }
        match names(&change.old_path, &staged[index].source) {
            Ok(true) => {}
            Ok(false) => return Err(stale(staged, &change.old_path)),
            Err(error) => return Err(roll_back_commit(staged, &change.old_path, &error)),
        }
    }
    let mut leftovers = Vec::new();
    let retired = staged
        .iter()
        .map(|item| item.change)
        .filter(|change| retires(staged, change));
    for change in retired {
        if let Err(error) = std::fs::remove_file(&change.old_path) {
            leftovers.push(format!(
                "retain {}: {}",
                change.old_path.display(),
                io_reason(&error)
            ));
        }
    }
    for item in staged.iter_mut() {
        if let Some(backup) = item.backup.take() {
            remove_transaction_file(&backup, &mut leftovers);
        }
    }
    if let Err(error) = sync_all_parents(parents) {
        leftovers.push(format!("sync: {}", io_reason(&error)));
    }
    if leftovers.is_empty() {
        Ok(())
    } else {
        Err(Failure {
            code: "cannot-clean-transaction",
            message: format!(
                "edits were committed, but transaction files remain: {}",
                leftovers.join("; ")
            ),
        })
    }
}

// Puts every original back under its own name, newest edit first, and removes the transaction's files.
fn rollback_changes(staged: &mut [StagedChange<'_>]) -> Vec<String> {
    let mut failures = Vec::new();
    for item in staged.iter_mut().rev() {
        failures.extend(discard(item));
    }
    failures
}

fn discard(item: &mut StagedChange<'_>) -> Vec<String> {
    let mut failures = Vec::new();
    let change = item.change;
    let new_path = &change.new_path;
    if std::mem::take(&mut item.installed) {
        let restored = withdraw(change, item.backup.as_deref());
        match (restored, item.backup.take()) {
            (Ok(()), _) => {}
            (Err(error), Some(backup)) => failures.push(format!(
                "restore {}: {}; the original is retained at {}",
                new_path.display(),
                io_reason(&error),
                backup.display()
            )),
            (Err(error), None) => failures.push(format!(
                "withdraw {}: {}",
                new_path.display(),
                io_reason(&error)
            )),
        }
    }
    if let Some(staged) = item.staged.take() {
        remove_transaction_file(&staged, &mut failures);
    }
    if let Some(backup) = item.backup.take() {
        remove_transaction_file(&backup, &mut failures);
    }
    failures
}

// Only what this commit installed is put back: a destination someone has since replaced is left as it is.
fn withdraw(change: &CommitChange, backup: Option<&Path>) -> std::io::Result<()> {
    require_file(&change.new_path, &change.source, "installed file")?;
    match backup {
        Some(backup) => std::fs::rename(backup, &change.new_path),
        None => std::fs::remove_file(&change.new_path),
    }
}

fn roll_back_commit(
    staged: &mut [StagedChange<'_>],
    path: &Path,
    error: &std::io::Error,
) -> Failure {
    let rollback = rollback_changes(staged);
    commit_failure(path, error, &rollback)
}

fn commit_failure(path: &Path, error: &std::io::Error, rollback: &[String]) -> Failure {
    Failure {
        code: "cannot-commit-edits",
        message: format!(
            "cannot commit edits at {}: {}; {}",
            path.display(),
            io_reason(error),
            rollback_summary(rollback)
        ),
    }
}

fn roll_back_refused(
    staged: &mut [StagedChange<'_>],
    code: &'static str,
    path: &Path,
    reason: &str,
) -> Failure {
    let rollback = rollback_changes(staged);
    Failure {
        code,
        message: format!(
            "{} {reason}; {}; no edits were committed",
            path.display(),
            rollback_summary(&rollback)
        ),
    }
}

fn stale(staged: &mut [StagedChange<'_>], path: &Path) -> Failure {
    roll_back_refused(
        staged,
        "stale-source",
        path,
        "changed while edits were being prepared",
    )
}

fn rollback_summary(failures: &[String]) -> String {
    if failures.is_empty() {
        "original files were restored".to_string()
    } else {
        format!("rollback also failed: {}", failures.join("; "))
    }
}

fn claim_source(
    change: &CommitChange,
    staged: &mut [StagedChange<'_>],
) -> Result<(same_file::Handle, std::fs::Permissions), Failure> {
    let path = &change.old_path;
    let metadata =
        std::fs::symlink_metadata(path).map_err(|error| roll_back_commit(staged, path, &error))?;
    if metadata.file_type().is_symlink() {
        return Err(roll_back_refused(
            staged,
            "source-symlink",
            path,
            "is a symbolic link",
        ));
    }
    if !metadata.is_file() {
        return Err(roll_back_refused(
            staged,
            "source-not-regular",
            path,
            "is not a regular file",
        ));
    }
    let source = same_file::Handle::from_path(path)
        .map_err(|error| roll_back_commit(staged, path, &error))?;
    if staged.iter().any(|item| item.source == source) {
        return Err(roll_back_refused(
            staged,
            "duplicate-source",
            path,
            "is named by more than one edit",
        ));
    }
    match source.as_file().try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            return Err(roll_back_refused(
                staged,
                "source-busy",
                path,
                "is locked by another edit",
            ));
        }
        Err(std::fs::TryLockError::Error(error)) => {
            return Err(roll_back_commit(staged, path, &error));
        }
    }
    let permissions = source
        .as_file()
        .metadata()
        .map_err(|error| roll_back_commit(staged, path, &error))?
        .permissions();
    if permissions.readonly() {
        return Err(roll_back_refused(
            staged,
            "source-read-only",
            path,
            "is read-only",
        ));
    }
    match exact_contents(source.as_file(), &change.original) {
        Ok(true) => Ok((source, permissions)),
        Ok(false) => Err(stale(staged, path)),
        Err(error) => Err(roll_back_commit(staged, path, &error)),
    }
}

// Whether `path` names the file `held` is open on; a missing path names nothing.
fn names(path: &Path, held: &same_file::Handle) -> std::io::Result<bool> {
    match same_file::Handle::from_path(path) {
        Ok(current) => Ok(current == *held),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

// A moved file's old name goes at the end, unless another edit's destination took it.
fn retires(staged: &[StagedChange<'_>], change: &CommitChange) -> bool {
    !staged
        .iter()
        .any(|other| same_file_path(&other.change.new_path, &change.old_path))
}

// The staged file is written, synced and closed before anything renames or links it.
fn stage(
    path: &Path,
    bytes: &[u8],
    permissions: Option<std::fs::Permissions>,
) -> std::io::Result<PathBuf> {
    use std::io::Write;

    let (staged, mut file) = claim_sibling(path, "stage")?;
    let written = file
        .write_all(bytes)
        .and_then(|()| match permissions {
            Some(permissions) => file.set_permissions(permissions),
            None => Ok(()),
        })
        .and_then(|()| file.sync_all());
    drop(file);
    match written.and_then(|()| require_file(&staged, bytes, "staged file")) {
        Ok(()) => Ok(staged),
        Err(error) => match std::fs::remove_file(&staged) {
            Ok(()) => Err(error),
            Err(cleanup) => Err(wizexec::io::raised(
                error.kind(),
                format!(
                    "{}; cleanup retained {}: {}",
                    io_reason(&error),
                    staged.display(),
                    io_reason(&cleanup)
                ),
            )),
        },
    }
}

fn claim_sibling(path: &Path, purpose: &str) -> std::io::Result<(PathBuf, std::fs::File)> {
    for _ in 0..64 {
        let candidate = sibling_name(path, purpose)?;
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => return Ok((candidate, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(wizexec::io::raised(
        std::io::ErrorKind::AlreadyExists,
        "cannot reserve a transaction filename",
    ))
}

// A second name for the file at `path`, so that replacing `path` cannot lose it.
fn link_sibling(path: &Path, purpose: &str) -> std::io::Result<PathBuf> {
    for _ in 0..64 {
        let candidate = sibling_name(path, purpose)?;
        match std::fs::hard_link(path, &candidate) {
            Ok(()) => return Ok(candidate),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(wizexec::io::raised(
                    error.kind(),
                    format!(
                        "this filesystem cannot hard-link, which a safe replacement needs: {}",
                        io_reason(&error)
                    ),
                ));
            }
        }
    }
    Err(wizexec::io::raised(
        std::io::ErrorKind::AlreadyExists,
        "cannot reserve a transaction filename",
    ))
}

fn sibling_name(path: &Path, purpose: &str) -> std::io::Result<PathBuf> {
    let mut random = [0; 16];
    getrandom::fill(&mut random).map_err(|_| {
        wizexec::io::raised(
            std::io::ErrorKind::Other,
            "the system's random source failed",
        )
    })?;
    Ok(parent_directory(path).join(format!(
        ".wzi-{purpose}-{:032x}",
        u128::from_le_bytes(random)
    )))
}

fn remove_transaction_file(path: &Path, failures: &mut Vec<String>) {
    if let Err(error) = std::fs::remove_file(path) {
        failures.push(format!("retain {}: {}", path.display(), io_reason(&error)));
    }
}

fn require_file(path: &Path, expected: &[u8], name: &str) -> std::io::Result<()> {
    let file = std::fs::File::open(path)?;
    if exact_contents(&file, expected)? {
        Ok(())
    } else {
        Err(wizexec::io::raised(
            std::io::ErrorKind::Other,
            format!("{name} {} does not hold the bytes written", path.display()),
        ))
    }
}

fn parent_directories(changes: &[CommitChange]) -> Vec<PathBuf> {
    let mut parents: Vec<PathBuf> = Vec::new();
    for change in changes {
        for path in [&change.old_path, &change.new_path] {
            let parent = parent_directory(path).to_path_buf();
            if !parents.contains(&parent) {
                parents.push(parent);
            }
        }
    }
    parents
}

#[cfg_attr(
    not(unix),
    expect(clippy::unnecessary_wraps, reason = "only Unix syncs a directory")
)]
fn sync_all_parents(parents: &[PathBuf]) -> std::io::Result<()> {
    #[cfg(unix)]
    for parent in parents {
        std::fs::File::open(parent)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = parents;
    Ok(())
}

fn parent_directory(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn same_file_path(left: &Path, right: &Path) -> bool {
    wizexec::io::identity::same_file(&left.to_string_lossy(), &right.to_string_lossy())
}

fn exact_contents(file: &std::fs::File, expected: &[u8]) -> std::io::Result<bool> {
    use std::io::{Read, Seek};

    let mut file = file;
    file.seek(std::io::SeekFrom::Start(0))?;
    let mut actual = vec![0; 64 * 1024];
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

#[cfg(not(test))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the test build acts on the destination here"
)]
fn before_install(_index: usize, _path: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
fn before_install(index: usize, path: &Path) -> std::io::Result<()> {
    match tests::BEFORE_INSTALL.get() {
        Some((at, act)) if at == index => act(path),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::path::Path;

    use super::{CommitChange, Failure, commit_changes};

    type Act = fn(&Path) -> std::io::Result<()>;

    thread_local! {
        pub(super) static BEFORE_INSTALL: Cell<Option<(usize, Act)>> = const { Cell::new(None) };
    }

    fn fail(_: &Path) -> std::io::Result<()> {
        Err(wizexec::io::raised(
            std::io::ErrorKind::Other,
            "a fault injected before this file was installed",
        ))
    }

    // An editor's save: a new file renamed over the old one.
    fn save_by_rename(path: &Path) -> std::io::Result<()> {
        let saved = path.with_extension("saved");
        std::fs::write(&saved, b"saved by an editor\n")?;
        std::fs::rename(&saved, path)
    }

    fn listing(dir: &Path) -> Vec<std::ffi::OsString> {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        names
    }

    // Every point a commit can fail at leaves each original's bytes under its own name and nothing else behind.
    #[test]
    fn a_commit_that_fails_after_a_file_is_installed_restores_every_file() {
        let root = std::env::temp_dir().join(format!("wzi-commit-{}", std::process::id()));
        let dirs = [root.join("src"), root.join("tests")];
        for dir in &dirs {
            std::fs::create_dir_all(dir).unwrap();
        }
        let files = [dirs[0].join("main.wzi"), dirs[1].join("main_test.wzi")];
        let originals = [
            b"print(\"hi\");\n".to_vec(),
            b"assert 1 + 1 == 2;\n".to_vec(),
        ];
        for (file, original) in files.iter().zip(&originals) {
            std::fs::write(file, original).unwrap();
        }
        let listed = [listing(&dirs[0]), listing(&dirs[1])];
        let changes: Vec<CommitChange> = files
            .iter()
            .zip(&originals)
            .map(|(file, original)| CommitChange {
                old_path: file.clone(),
                new_path: file.clone(),
                original: original.clone(),
                source: [&original[..original.len() - 2], b"\n"].concat(),
            })
            .collect();

        for failing in 0..changes.len() {
            BEFORE_INSTALL.set(Some((failing, fail)));
            let failed = commit_changes(&changes);
            BEFORE_INSTALL.set(None);
            let Err(Failure { code, message }) = failed else {
                panic!("the injected fault did not fail the commit");
            };
            assert_eq!(code, "cannot-commit-edits");
            assert!(
                message.contains("original files were restored"),
                "{message}"
            );
            for (file, original) in files.iter().zip(&originals) {
                assert_eq!(&std::fs::read(file).unwrap(), original);
            }
            assert_eq!([listing(&dirs[0]), listing(&dirs[1])], listed);
        }

        BEFORE_INSTALL.set(Some((1, save_by_rename)));
        let refused = commit_changes(&changes);
        BEFORE_INSTALL.set(None);
        let Err(Failure { code, message }) = refused else {
            panic!("the commit overwrote a save renamed over its source");
        };
        assert_eq!(code, "stale-source");
        assert!(
            message.contains("original files were restored"),
            "{message}"
        );
        assert_eq!(std::fs::read(&files[0]).unwrap(), originals[0]);
        assert_eq!(std::fs::read(&files[1]).unwrap(), b"saved by an editor\n");
        assert_eq!([listing(&dirs[0]), listing(&dirs[1])], listed);
        std::fs::write(&files[1], &originals[1]).unwrap();

        assert!(commit_changes(&changes).is_ok());
        for (file, change) in files.iter().zip(&changes) {
            assert_eq!(std::fs::read(file).unwrap(), change.source);
        }
        assert_eq!([listing(&dirs[0]), listing(&dirs[1])], listed);
        let _ = std::fs::remove_dir_all(&root);
    }
}
