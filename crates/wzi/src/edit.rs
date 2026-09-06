use std::path::{Path, PathBuf};

use super::{Failure, same_path};

pub(super) struct CommitChange {
    pub(super) old_path: PathBuf,
    pub(super) new_path: PathBuf,
    pub(super) original: String,
    pub(super) source: String,
}

struct StagedChange<'a> {
    change: &'a CommitChange,
    source: same_file::Handle,
    old_parent: DirectoryClaim,
    new_parent: DirectoryClaim,
    staged: PathBuf,
    staged_identity: same_file::Handle,
    removed: PathBuf,
    removed_identity: Option<same_file::Handle>,
    staged_exists: bool,
    installed: bool,
    removed_exists: bool,
    source_removed: bool,
}

struct DirectoryClaim {
    path: PathBuf,
    identity: same_file::Handle,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CommitPoint {
    BeforeSourceMove(usize),
    SourceWithdrawn(usize),
    DestinationInstalled(usize),
    BeforeCleanup,
}

struct VerificationFailure {
    path: PathBuf,
    error: std::io::Error,
    stale_source: bool,
}

pub(super) fn commit_changes(changes: &[CommitChange]) -> Result<(), Failure> {
    commit_changes_with(changes, |_| {})
}

fn commit_changes_with(
    changes: &[CommitChange],
    mut at: impl FnMut(CommitPoint),
) -> Result<(), Failure> {
    use std::io::Write;

    if let Err((path, error)) = validate_destinations(changes) {
        return Err(commit_failure(&path, error, Vec::new()));
    }

    let mut staged = Vec::with_capacity(changes.len());
    for change in changes {
        let old_parent = match DirectoryClaim::open(&change.old_path) {
            Ok(parent) => parent,
            Err(error) => {
                let rollback = rollback_changes(&mut staged);
                return Err(commit_failure(&change.old_path, error, rollback));
            }
        };
        let new_parent = match DirectoryClaim::open(&change.new_path) {
            Ok(parent) => parent,
            Err(error) => {
                let rollback = rollback_changes(&mut staged);
                return Err(commit_failure(&change.new_path, error, rollback));
            }
        };
        let metadata = match std::fs::symlink_metadata(&change.old_path) {
            Ok(metadata) => metadata,
            Err(error) => {
                let rollback = rollback_changes(&mut staged);
                return Err(commit_failure(&change.old_path, error, rollback));
            }
        };
        if metadata.file_type().is_symlink() {
            let rollback = rollback_changes(&mut staged);
            return Err(Failure::Message {
                code: "source-symlink",
                message: format!(
                    "{} is a symbolic link; {}; no edits were committed",
                    change.old_path.display(),
                    rollback_summary(&rollback)
                ),
            });
        }
        if !metadata.is_file() {
            let rollback = rollback_changes(&mut staged);
            return Err(Failure::Message {
                code: "source-not-regular",
                message: format!(
                    "{} is not a regular file; {}; no edits were committed",
                    change.old_path.display(),
                    rollback_summary(&rollback)
                ),
            });
        }
        let source = match same_file::Handle::from_path(&change.old_path) {
            Ok(source) => source,
            Err(error) => {
                let rollback = rollback_changes(&mut staged);
                return Err(commit_failure(&change.old_path, error, rollback));
            }
        };
        if staged
            .iter()
            .any(|item: &StagedChange<'_>| item.source == source)
        {
            let rollback = rollback_changes(&mut staged);
            return Err(Failure::Message {
                code: "duplicate-source",
                message: format!(
                    "{} is named by more than one edit; {}; no edits were committed",
                    change.old_path.display(),
                    rollback_summary(&rollback)
                ),
            });
        }
        match source.as_file().try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => {
                let rollback = rollback_changes(&mut staged);
                return Err(Failure::Message {
                    code: "source-busy",
                    message: format!(
                        "{} is locked by another edit; {}; no edits were committed",
                        change.old_path.display(),
                        rollback_summary(&rollback)
                    ),
                });
            }
            Err(std::fs::TryLockError::Error(error)) => {
                let rollback = rollback_changes(&mut staged);
                return Err(commit_failure(&change.old_path, error, rollback));
            }
        }

        let permissions = match source.as_file().metadata() {
            Ok(metadata) => metadata.permissions(),
            Err(error) => {
                let rollback = rollback_changes(&mut staged);
                return Err(commit_failure(&change.old_path, error, rollback));
            }
        };
        if permissions.readonly() {
            let rollback = rollback_changes(&mut staged);
            return Err(Failure::Message {
                code: "source-read-only",
                message: format!(
                    "{} is read-only; {}; no edits were committed",
                    change.old_path.display(),
                    rollback_summary(&rollback)
                ),
            });
        }
        match exact_contents(source.as_file(), change.original.as_bytes()) {
            Ok(true) => {}
            Ok(false) => {
                let rollback = rollback_changes(&mut staged);
                return Err(stale_source(&change.old_path, rollback));
            }
            Err(error) => {
                let rollback = rollback_changes(&mut staged);
                return Err(commit_failure(&change.old_path, error, rollback));
            }
        }
        let (staged_path, file) = match claim_sibling(&change.new_path, "stage") {
            Ok(claim) => claim,
            Err(error) => {
                let rollback = rollback_changes(&mut staged);
                return Err(commit_failure(&change.new_path, error, rollback));
            }
        };
        let prepared = file
            .as_file()
            .write_all(change.source.as_bytes())
            .and_then(|()| file.as_file().set_permissions(permissions))
            .and_then(|()| file.as_file().sync_all())
            .and_then(|()| verify_claim(&staged_path, &file))
            .and_then(|()| {
                exact_contents(file.as_file(), change.source.as_bytes()).and_then(|matches| {
                    matches.then_some(()).ok_or_else(|| {
                        std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "staged bytes changed while they were prepared",
                        )
                    })
                })
            });
        if let Err(error) = prepared {
            let mut rollback = rollback_changes(&mut staged);
            remove_claimed(&staged_path, &file, &mut rollback);
            return Err(commit_failure(&staged_path, error, rollback));
        }
        let (removed, removed_claim) = match claim_sibling(&change.old_path, "rollback") {
            Ok(claim) => claim,
            Err(error) => {
                let mut rollback = rollback_changes(&mut staged);
                remove_claimed(&staged_path, &file, &mut rollback);
                return Err(commit_failure(&change.old_path, error, rollback));
            }
        };
        staged.push(StagedChange {
            change,
            source,
            old_parent,
            new_parent,
            staged: staged_path,
            staged_identity: file,
            removed,
            removed_identity: Some(removed_claim),
            staged_exists: true,
            installed: false,
            removed_exists: true,
            source_removed: false,
        });
    }

    for index in 0..staged.len() {
        if let Err(error) = staged[index].source.as_file().unlock() {
            let path = staged[index].change.old_path.clone();
            let rollback = rollback_changes(&mut staged);
            return Err(commit_failure(&path, error, rollback));
        }
        at(CommitPoint::BeforeSourceMove(index));
        let result = withdraw_source(&mut staged[index]);
        if let Err(error) = result {
            let path = staged[index].change.old_path.clone();
            let rollback = rollback_changes(&mut staged);
            return if error.kind() == std::io::ErrorKind::InvalidData {
                Err(stale_source(&path, rollback))
            } else {
                Err(commit_failure(&path, error, rollback))
            };
        }
        at(CommitPoint::SourceWithdrawn(index));
        if let Err(error) = verify_withdrawn(&staged[index]) {
            let path = staged[index].change.old_path.clone();
            let rollback = rollback_changes(&mut staged);
            return if error.kind() == std::io::ErrorKind::InvalidData {
                Err(stale_source(&path, rollback))
            } else {
                Err(commit_failure(&path, error, rollback))
            };
        }
    }
    let sync = sync_directories(&staged);
    if !sync.is_empty() {
        let rollback = rollback_changes(&mut staged);
        return Err(sync_failure("source withdrawal", sync, rollback, false));
    }

    for index in 0..staged.len() {
        if let Err(error) = install_destination(&mut staged[index]) {
            let path = staged[index].change.new_path.clone();
            let rollback = rollback_changes(&mut staged);
            return Err(commit_failure(&path, error, rollback));
        }
        at(CommitPoint::DestinationInstalled(index));
        if let Err(error) = verify_installed(&staged[index]) {
            let path = staged[index].change.new_path.clone();
            let rollback = rollback_changes(&mut staged);
            return Err(commit_failure(&path, error, rollback));
        }
    }

    for index in 0..staged.len() {
        if let Err(failure) = verify_committed(&staged[index]) {
            let rollback = rollback_changes(&mut staged);
            return if failure.stale_source {
                Err(stale_source(&failure.path, rollback))
            } else {
                Err(commit_failure(&failure.path, failure.error, rollback))
            };
        }
    }
    let sync = sync_directories(&staged);
    if !sync.is_empty() {
        let rollback = rollback_changes(&mut staged);
        return Err(sync_failure(
            "destination installation",
            sync,
            rollback,
            false,
        ));
    }

    at(CommitPoint::BeforeCleanup);
    for index in 0..staged.len() {
        if let Err(failure) = verify_committed(&staged[index]) {
            let rollback = rollback_changes(&mut staged);
            return if failure.stale_source {
                Err(stale_source(&failure.path, rollback))
            } else {
                Err(commit_failure(&failure.path, failure.error, rollback))
            };
        }
    }
    let mut cleanup = Vec::new();
    for item in &mut staged {
        remove_staged(item, &mut cleanup);
        remove_removed_copy(item, &mut cleanup);
        if !item.removed_exists {
            item.source_removed = false;
        }
    }
    let final_sync = sync_directories(&staged);
    if !cleanup.is_empty() {
        cleanup.extend(final_sync);
        return Err(Failure::Message {
            code: "cannot-clean-transaction",
            message: format!(
                "edits were committed, but transaction files remain: {}",
                cleanup.join("; ")
            ),
        });
    }
    if !final_sync.is_empty() {
        return Err(sync_failure(
            "transaction cleanup",
            final_sync,
            Vec::new(),
            true,
        ));
    }
    Ok(())
}

fn rollback_changes(staged: &mut [StagedChange<'_>]) -> Vec<String> {
    let mut failures = Vec::new();
    for (index, item) in staged.iter_mut().enumerate().rev() {
        if item.installed {
            withdraw_install(item, index, &mut failures);
        }
    }
    for item in staged.iter_mut().rev() {
        if item.removed_exists && item.source_removed {
            restore_source(item, &mut failures);
        }
    }
    failures.extend(cleanup_staged(staged));
    failures.extend(sync_directories(staged));
    failures
}

fn cleanup_staged(staged: &mut [StagedChange<'_>]) -> Vec<String> {
    let mut failures = Vec::new();
    for item in staged {
        if item.staged_exists {
            remove_staged(item, &mut failures);
        }
        if item.removed_exists && !item.source_removed {
            remove_removed_copy(item, &mut failures);
        }
    }
    failures
}

fn withdraw_install(item: &mut StagedChange<'_>, index: usize, failures: &mut Vec<String>) {
    if let Err(error) = item.new_parent.verify() {
        failures.push(format!(
            "withdraw {} at edit {index}: {error}",
            item.change.new_path.display()
        ));
        return;
    }
    let (displaced, claim) = match claim_sibling(&item.change.new_path, "withdraw") {
        Ok(claim) => claim,
        Err(error) => {
            failures.push(format!(
                "withdraw {}: {error}",
                item.change.new_path.display()
            ));
            return;
        }
    };
    let moved = std::fs::rename(&item.change.new_path, &displaced);
    if let Err(error) = moved {
        remove_claimed(&displaced, &claim, failures);
        if error.kind() == std::io::ErrorKind::NotFound {
            item.installed = false;
        }
        failures.push(format!(
            "withdraw {} at edit {index}: {error}",
            item.change.new_path.display()
        ));
        return;
    }
    drop(claim);
    item.installed = false;
    let displaced_identity = match same_file::Handle::from_path(&displaced) {
        Ok(identity) => identity,
        Err(error) => {
            failures.push(format!(
                "verify withdrawn {}: {error}; file retained at {}",
                item.change.new_path.display(),
                displaced.display()
            ));
            return;
        }
    };
    if let Err(error) = verify_claim(&displaced, &displaced_identity) {
        failures.push(format!(
            "verify withdrawn {}: {error}; file retained at {}",
            item.change.new_path.display(),
            displaced.display()
        ));
        return;
    }
    if displaced_identity == item.staged_identity {
        remove_claimed(&displaced, &displaced_identity, failures);
        return;
    }

    let detail = "destination changed after installation";
    let restored = item
        .new_parent
        .verify()
        .and_then(|()| std::fs::hard_link(&displaced, &item.change.new_path))
        .and_then(|()| verify_claim(&item.change.new_path, &displaced_identity));
    match restored {
        Ok(()) => {
            remove_claimed(&displaced, &displaced_identity, failures);
            failures.push(format!(
                "preserve {}: {detail}",
                item.change.new_path.display()
            ));
        }
        Err(error) => failures.push(format!(
            "preserve {}: {detail}; concurrent file retained at {} after restore failed: {error}",
            item.change.new_path.display(),
            displaced.display()
        )),
    }
}

fn remove_staged(item: &mut StagedChange<'_>, failures: &mut Vec<String>) {
    match remove_verified(&item.staged, &item.staged_identity) {
        Ok(()) => item.staged_exists = false,
        Err(error) => failures.push(format!("retain {}: {error}", item.staged.display())),
    }
}

fn remove_removed_copy(item: &mut StagedChange<'_>, failures: &mut Vec<String>) {
    let Some(identity) = item.removed_identity.as_ref() else {
        failures.push(format!(
            "retain {}: transaction identity is unavailable",
            item.removed.display()
        ));
        return;
    };
    match remove_verified(&item.removed, identity) {
        Ok(()) => {
            item.removed_exists = false;
            item.removed_identity = None;
        }
        Err(error) => failures.push(format!("retain {}: {error}", item.removed.display())),
    }
}

impl DirectoryClaim {
    fn open(path: &Path) -> std::io::Result<Self> {
        if path.file_name().is_none() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "transaction path has no filename",
            ));
        }
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let identity = same_file::Handle::from_path(parent)?;
        if !identity.as_file().metadata()?.is_dir() {
            return Err(std::io::Error::new(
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
            Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("directory {} changed identity", self.path.display()),
            ))
        }
    }

    fn sync_identity(&self) -> std::io::Result<()> {
        #[cfg(unix)]
        self.identity.as_file().sync_all()?;
        Ok(())
    }
}

fn validate_destinations(changes: &[CommitChange]) -> Result<(), (PathBuf, std::io::Error)> {
    for (index, change) in changes.iter().enumerate() {
        if changes[..index]
            .iter()
            .any(|earlier| same_path(&earlier.new_path, &change.new_path))
        {
            return Err((
                change.new_path.clone(),
                std::io::Error::new(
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
                    .any(|source| same_path(&source.old_path, &change.new_path)) => {}
            Ok(_) => {
                return Err((
                    change.new_path.clone(),
                    std::io::Error::new(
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

fn withdraw_source(item: &mut StagedChange<'_>) -> std::io::Result<()> {
    verify_prepared(item)?;
    let claim = item
        .removed_identity
        .take()
        .expect("a source not yet moved has its rollback identity");
    if let Err(error) = std::fs::rename(&item.change.old_path, &item.removed) {
        item.removed_identity = Some(claim);
        return Err(error);
    }
    drop(claim);
    item.source_removed = true;
    item.removed_identity = Some(same_file::Handle::from_path(&item.removed)?);
    item.source
        .as_file()
        .try_lock()
        .map_err(|error| match error {
            std::fs::TryLockError::WouldBlock => std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "source changed lock ownership at the commit boundary",
            ),
            std::fs::TryLockError::Error(error) => error,
        })?;
    verify_withdrawn(item)
}

fn install_destination(item: &mut StagedChange<'_>) -> std::io::Result<()> {
    item.old_parent.verify()?;
    item.new_parent.verify()?;
    verify_withdrawn(item)?;
    verify_stage(item)?;
    std::fs::hard_link(&item.staged, &item.change.new_path)?;
    item.installed = true;
    verify_installed(item)
}

fn verify_prepared(item: &StagedChange<'_>) -> std::io::Result<()> {
    item.old_parent.verify()?;
    item.new_parent.verify()?;
    verify_source(&item.change.old_path, &item.source, &item.change.original)?;
    verify_stage(item)?;
    let removed = item.removed_identity.as_ref().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "rollback identity is unavailable",
        )
    })?;
    verify_claim(&item.removed, removed)
}

fn verify_stage(item: &StagedChange<'_>) -> std::io::Result<()> {
    verify_claim(&item.staged, &item.staged_identity)?;
    require_contents(
        item.staged_identity.as_file(),
        item.change.source.as_bytes(),
        "staged file",
        std::io::ErrorKind::Other,
    )
}

fn verify_withdrawn(item: &StagedChange<'_>) -> std::io::Result<()> {
    let removed = item.removed_identity.as_ref().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "withdrawn identity is unavailable",
        )
    })?;
    if let Err(error) = verify_claim(&item.removed, removed) {
        return if matches!(
            error.kind(),
            std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::NotFound
        ) {
            Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("source changed identity at the commit boundary: {error}"),
            ))
        } else {
            Err(error)
        };
    }
    if *removed != item.source {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "source changed identity at the commit boundary",
        ));
    }
    require_contents(
        item.source.as_file(),
        item.change.original.as_bytes(),
        "source",
        std::io::ErrorKind::InvalidData,
    )
}

fn verify_source(path: &Path, source: &same_file::Handle, expected: &str) -> std::io::Result<()> {
    if let Err(error) = verify_claim(path, source) {
        return if matches!(
            error.kind(),
            std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::NotFound
        ) {
            Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("source changed identity at the commit boundary: {error}"),
            ))
        } else {
            Err(error)
        };
    }
    require_contents(
        source.as_file(),
        expected.as_bytes(),
        "source",
        std::io::ErrorKind::InvalidData,
    )
}

fn verify_installed(item: &StagedChange<'_>) -> std::io::Result<()> {
    item.new_parent.verify()?;
    verify_claim(&item.change.new_path, &item.staged_identity)?;
    require_contents(
        item.staged_identity.as_file(),
        item.change.source.as_bytes(),
        "installed file",
        std::io::ErrorKind::Other,
    )
}

fn verify_committed(item: &StagedChange<'_>) -> Result<(), VerificationFailure> {
    if let Err(error) = verify_withdrawn(item) {
        return Err(VerificationFailure {
            path: item.change.old_path.clone(),
            stale_source: error.kind() == std::io::ErrorKind::InvalidData,
            error,
        });
    }
    verify_stage(item)
        .and_then(|()| verify_installed(item))
        .map_err(|error| VerificationFailure {
            path: item.change.new_path.clone(),
            error,
            stale_source: false,
        })
}

fn restore_source(item: &mut StagedChange<'_>, failures: &mut Vec<String>) {
    let Some(identity) = item.removed_identity.as_ref() else {
        failures.push(format!(
            "restore {}: withdrawn identity is unavailable; file may remain at {}",
            item.change.old_path.display(),
            item.removed.display()
        ));
        return;
    };
    if let Err(error) = verify_claim(&item.removed, identity) {
        failures.push(format!(
            "restore {}: cannot verify withdrawn identity at {}: {error}; current entry was retained",
            item.change.old_path.display(),
            item.removed.display()
        ));
        return;
    }
    let restored = item
        .old_parent
        .verify()
        .and_then(|()| std::fs::hard_link(&item.removed, &item.change.old_path))
        .and_then(|()| verify_claim(&item.change.old_path, identity));
    match restored {
        Ok(()) => {
            item.source_removed = false;
            remove_removed_copy(item, failures);
        }
        Err(error) => match verify_claim(&item.change.old_path, identity) {
            Ok(()) => {
                item.source_removed = false;
                remove_removed_copy(item, failures);
            }
            Err(_) => failures.push(format!(
                "restore {}: {error}; withdrawn file retained at {}",
                item.change.old_path.display(),
                item.removed.display()
            )),
        },
    }
}

fn sync_directories(staged: &[StagedChange<'_>]) -> Vec<String> {
    let parents: Vec<&DirectoryClaim> = staged
        .iter()
        .flat_map(|item| [&item.old_parent, &item.new_parent])
        .collect();
    let mut failures = Vec::new();
    for parent in &parents {
        if let Err(error) = parent.verify() {
            failures.push(format!("verify {}: {error}", parent.path.display()));
        }
    }
    if !failures.is_empty() {
        return failures;
    }
    for (index, parent) in parents.iter().enumerate() {
        if parents[..index]
            .iter()
            .any(|earlier| earlier.identity == parent.identity)
        {
            continue;
        }
        if let Err(error) = parent.sync_identity() {
            failures.push(format!("sync {}: {error}", parent.path.display()));
        }
    }
    failures
}

fn sync_failure(
    phase: &str,
    failures: Vec<String>,
    rollback: Vec<String>,
    committed: bool,
) -> Failure {
    let state = if committed {
        "edits were committed"
    } else {
        "no edits were committed"
    };
    let recovery = if committed {
        String::new()
    } else {
        format!("; {}", rollback_summary(&rollback))
    };
    Failure::Message {
        code: "cannot-sync-transaction",
        message: format!(
            "cannot synchronize {phase}: {}; {state}{recovery}",
            failures.join("; "),
        ),
    }
}

fn require_contents(
    file: &std::fs::File,
    expected: &[u8],
    name: &str,
    kind: std::io::ErrorKind,
) -> std::io::Result<()> {
    exact_contents(file, expected)?
        .then_some(())
        .ok_or_else(|| {
            std::io::Error::new(
                kind,
                format!("{name} changed contents at the commit boundary"),
            )
        })
}

fn exact_contents(file: &std::fs::File, expected: &[u8]) -> std::io::Result<bool> {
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

fn verify_claim(path: &Path, identity: &same_file::Handle) -> std::io::Result<()> {
    let metadata = std::fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("{} changed kind", path.display()),
        ));
    }
    let current = same_file::Handle::from_path(path)?;
    if current == *identity {
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("{} changed identity", path.display()),
        ))
    }
}

fn remove_verified(path: &Path, identity: &same_file::Handle) -> std::io::Result<()> {
    verify_claim(path, identity)?;
    std::fs::remove_file(path)
}

fn remove_claimed(path: &Path, identity: &same_file::Handle, failures: &mut Vec<String>) {
    if let Err(error) = remove_verified(path, identity) {
        failures.push(format!("retain {}: {error}", path.display()));
    }
}

fn stale_source(path: &Path, rollback: Vec<String>) -> Failure {
    Failure::Message {
        code: "stale-source",
        message: format!(
            "{} changed while edits were being prepared; {}; no edits were committed",
            path.display(),
            rollback_summary(&rollback)
        ),
    }
}

fn commit_failure(path: &Path, error: std::io::Error, rollback: Vec<String>) -> Failure {
    let rollback = rollback_summary(&rollback);
    Failure::Message {
        code: "cannot-commit-edits",
        message: format!(
            "cannot commit edits at {}: {error}; {rollback}",
            path.display()
        ),
    }
}

fn rollback_summary(failures: &[String]) -> String {
    if failures.is_empty() {
        "original files were restored".to_string()
    } else {
        format!("rollback also failed: {}", failures.join("; "))
    }
}

fn claim_sibling(path: &Path, purpose: &str) -> std::io::Result<(PathBuf, same_file::Handle)> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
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
        "cannot reserve a transaction filename",
    ))
}

#[cfg(test)]
mod tests {
    use super::{CommitChange, CommitPoint, commit_changes, commit_changes_with};

    fn transaction_path(root: &std::path::Path, prefix: &str) -> std::path::PathBuf {
        std::fs::read_dir(root)
            .expect("transaction directory")
            .map(|entry| entry.expect("transaction entry").path())
            .find(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with(prefix))
            })
            .unwrap_or_else(|| panic!("missing transaction path with prefix {prefix}"))
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "wizzy-fix-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir(&root).expect("scratch");
        root
    }

    #[test]
    fn a_failed_staged_fix_restores_every_original() {
        let unique = format!(
            "wizzy-fix-rollback-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        std::fs::create_dir(&root).expect("scratch");
        let first = root.join("first.wzi");
        let second = root.join("second.wzi");
        let occupied = root.join("occupied.wzi");
        std::fs::write(&first, "first before").expect("first");
        std::fs::write(&second, "second before").expect("second");
        std::fs::write(&occupied, "occupied").expect("occupied");

        let changes = [
            CommitChange {
                old_path: first.clone(),
                new_path: first.clone(),
                original: "first before".to_string(),
                source: "first after".to_string(),
            },
            CommitChange {
                old_path: second.clone(),
                new_path: occupied.clone(),
                original: "second before".to_string(),
                source: "second after".to_string(),
            },
        ];
        assert!(commit_changes(&changes).is_err());
        assert_eq!(
            std::fs::read_to_string(&first).expect("first"),
            "first before"
        );
        assert_eq!(
            std::fs::read_to_string(&second).expect("second"),
            "second before"
        );
        assert_eq!(
            std::fs::read_to_string(&occupied).expect("occupied"),
            "occupied"
        );
        let mut names: Vec<_> = std::fs::read_dir(&root)
            .expect("directory")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        names.sort();
        assert_eq!(names, ["first.wzi", "occupied.wzi", "second.wzi"]);
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn a_rename_cycle_installs_every_file_and_cleans_every_private_name() {
        let root = scratch("rename-cycle");
        let first = root.join("first.wzi");
        let second = root.join("second.wzi");
        std::fs::write(&first, "first before").expect("first");
        std::fs::write(&second, "second before").expect("second");

        commit_changes(&[
            CommitChange {
                old_path: first.clone(),
                new_path: second.clone(),
                original: "first before".to_string(),
                source: "first after".to_string(),
            },
            CommitChange {
                old_path: second.clone(),
                new_path: first.clone(),
                original: "second before".to_string(),
                source: "second after".to_string(),
            },
        ])
        .unwrap_or_else(|failure| panic!("{}", failure.message()));

        assert_eq!(
            std::fs::read_to_string(&first).expect("first"),
            "second after"
        );
        assert_eq!(
            std::fs::read_to_string(&second).expect("second"),
            "first after"
        );
        assert_eq!(std::fs::read_dir(&root).expect("entries").count(), 2);
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn an_occupied_destination_is_rejected_before_the_first_source_moves() {
        let root = scratch("destination-preflight");
        let source = root.join("source.wzi");
        let occupied = root.join("occupied.wzi");
        std::fs::write(&source, "source").expect("source");
        std::fs::write(&occupied, "occupied").expect("occupied");
        let mut reached_commit = false;

        commit_changes_with(
            &[CommitChange {
                old_path: source.clone(),
                new_path: occupied.clone(),
                original: "source".to_string(),
                source: "fixed".to_string(),
            }],
            |_| reached_commit = true,
        )
        .expect_err("occupied destination");

        assert!(!reached_commit);
        assert_eq!(std::fs::read_to_string(&source).expect("source"), "source");
        assert_eq!(
            std::fs::read_to_string(&occupied).expect("occupied"),
            "occupied"
        );
        assert_eq!(std::fs::read_dir(&root).expect("entries").count(), 2);
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn a_stale_source_is_restored_and_never_overwritten() {
        let unique = format!(
            "wizzy-fix-stale-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        std::fs::create_dir(&root).expect("scratch");
        let path = root.join("main.wzi");
        std::fs::write(&path, "edited after analysis").expect("source");
        let error = commit_changes(&[CommitChange {
            old_path: path.clone(),
            new_path: path.clone(),
            original: "analyzed source".to_string(),
            source: "fixed source".to_string(),
        }])
        .expect_err("stale source must fail");
        assert_eq!(error.code(), "stale-source");
        assert_eq!(
            std::fs::read_to_string(&path).expect("source"),
            "edited after analysis"
        );
        let names: Vec<_> = std::fs::read_dir(&root)
            .expect("directory")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        assert_eq!(names, ["main.wzi"]);
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn a_locked_source_refuses_a_competing_transaction() {
        let unique = format!(
            "wizzy-fix-source-lock-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        std::fs::create_dir(&root).expect("scratch");
        let path = root.join("main.wzi");
        std::fs::write(&path, "original").expect("original");
        let held = std::fs::File::open(&path).expect("held source");
        held.try_lock().expect("source lock");

        let error = commit_changes(&[CommitChange {
            old_path: path.clone(),
            new_path: path.clone(),
            original: "original".to_string(),
            source: "fixed".to_string(),
        }])
        .expect_err("a competing edit must fail");
        assert_eq!(error.code(), "source-busy");
        drop(held);
        assert_eq!(std::fs::read_to_string(&path).expect("source"), "original");
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn a_read_only_source_is_never_moved() {
        let unique = format!(
            "wizzy-fix-read-only-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        std::fs::create_dir(&root).expect("scratch");
        let path = root.join("main.wzi");
        std::fs::write(&path, "original").expect("original");
        let original_permissions = std::fs::metadata(&path).expect("metadata").permissions();
        let mut read_only = original_permissions.clone();
        read_only.set_readonly(true);
        std::fs::set_permissions(&path, read_only).expect("read-only source");

        let error = commit_changes(&[CommitChange {
            old_path: path.clone(),
            new_path: path.clone(),
            original: "original".to_string(),
            source: "fixed".to_string(),
        }])
        .expect_err("a read-only source must fail");
        assert_eq!(error.code(), "source-read-only");
        assert_eq!(std::fs::read_to_string(&path).expect("source"), "original");
        std::fs::set_permissions(&path, original_permissions).expect("restore permissions");
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[cfg(unix)]
    #[test]
    fn an_unresolved_source_symlink_is_never_replaced() {
        use std::os::unix::fs::symlink;

        let unique = format!(
            "wizzy-fix-source-symlink-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        std::fs::create_dir(&root).expect("scratch");
        let target = root.join("target.wzi");
        let link = root.join("main.wzi");
        std::fs::write(&target, "original").expect("target");
        symlink(&target, &link).expect("source link");

        let error = commit_changes(&[CommitChange {
            old_path: link.clone(),
            new_path: link.clone(),
            original: "original".to_string(),
            source: "fixed".to_string(),
        }])
        .expect_err("an unresolved source link must fail");
        assert_eq!(error.code(), "source-symlink");
        assert!(
            std::fs::symlink_metadata(&link)
                .expect("link metadata")
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::read_to_string(&target).expect("target"),
            "original"
        );
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_introduced_at_the_commit_boundary_is_restored() {
        use std::os::unix::fs::symlink;

        let unique = format!(
            "wizzy-fix-source-symlink-race-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        std::fs::create_dir(&root).expect("scratch");
        let path = root.join("main.wzi");
        let alias = root.join("original.wzi");
        std::fs::write(&path, "original").expect("source");
        std::fs::hard_link(&path, &alias).expect("source alias");

        let error = commit_changes_with(
            &[CommitChange {
                old_path: path.clone(),
                new_path: path.clone(),
                original: "original".to_string(),
                source: "fixed".to_string(),
            }],
            |point| {
                if point == CommitPoint::BeforeSourceMove(0) {
                    std::fs::remove_file(&path).expect("withdraw source name");
                    symlink(&alias, &path).expect("racing source link");
                }
            },
        )
        .expect_err("a racing source link must fail");
        assert_eq!(error.code(), "stale-source");
        assert!(
            std::fs::symlink_metadata(&path)
                .expect("link metadata")
                .file_type()
                .is_symlink(),
            "{}",
            error.message()
        );
        assert_eq!(std::fs::read_to_string(&path).expect("source"), "original");
        assert_eq!(std::fs::read_to_string(&alias).expect("alias"), "original");
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn a_source_replaced_at_the_commit_boundary_is_never_overwritten() {
        let unique = format!(
            "wizzy-fix-source-race-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        std::fs::create_dir(&root).expect("scratch");
        let path = root.join("main.wzi");
        let replacement = root.join("replacement");
        std::fs::write(&path, "original").expect("original");
        let error = commit_changes_with(
            &[CommitChange {
                old_path: path.clone(),
                new_path: path.clone(),
                original: "original".to_string(),
                source: "fixed".to_string(),
            }],
            |point| {
                if point == CommitPoint::BeforeSourceMove(0) {
                    std::fs::write(&replacement, "newcomer").expect("replacement");
                    std::fs::rename(&replacement, &path).expect("race source");
                }
            },
        )
        .expect_err("a stale source must fail");
        assert_eq!(error.code(), "stale-source");
        assert_eq!(std::fs::read_to_string(&path).expect("source"), "newcomer");
        let names: Vec<_> = std::fs::read_dir(&root)
            .expect("directory")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        assert_eq!(names, ["main.wzi"]);
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn rollback_preserves_a_destination_replaced_after_installation() {
        let unique = format!(
            "wizzy-fix-destination-race-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        std::fs::create_dir(&root).expect("scratch");
        let first = root.join("first.wzi");
        let replacement = root.join("replacement");
        std::fs::write(&first, "first before").expect("first");
        let changes = [CommitChange {
            old_path: first.clone(),
            new_path: first.clone(),
            original: "first before".to_string(),
            source: "first after".to_string(),
        }];

        let error = commit_changes_with(&changes, |point| {
            if point == CommitPoint::DestinationInstalled(0) {
                std::fs::write(&replacement, "newcomer").expect("replacement");
                std::fs::rename(&replacement, &first).expect("race destination");
            }
        })
        .expect_err("the replaced destination must fail");
        assert_eq!(error.code(), "cannot-commit-edits");
        assert_eq!(
            std::fs::read_to_string(&first).expect("newcomer"),
            "newcomer",
            "{}",
            error.message()
        );
        let retained: Vec<_> = std::fs::read_dir(&root)
            .expect("directory")
            .map(|entry| entry.expect("entry").path())
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with(".wzi-rollback-"))
            })
            .collect();
        assert_eq!(retained.len(), 1, "{retained:?}");
        assert_eq!(
            std::fs::read_to_string(&retained[0]).expect("retained original"),
            "first before"
        );
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn a_replaced_stage_is_never_installed_or_deleted() {
        let root = scratch("replaced-stage");
        let path = root.join("main.wzi");
        let retained = root.join("retained-stage");
        std::fs::write(&path, "original").expect("source");

        let error = commit_changes_with(
            &[CommitChange {
                old_path: path.clone(),
                new_path: path.clone(),
                original: "original".to_string(),
                source: "fixed".to_string(),
            }],
            |point| {
                if point == CommitPoint::BeforeSourceMove(0) {
                    let stage = transaction_path(&root, ".wzi-stage-");
                    std::fs::rename(&stage, &retained).expect("retain original stage");
                    std::fs::write(&stage, "newcomer").expect("replacement stage");
                }
            },
        )
        .expect_err("a replaced stage must fail");

        assert_eq!(std::fs::read_to_string(&path).expect("source"), "original");
        assert_eq!(
            std::fs::read_to_string(transaction_path(&root, ".wzi-stage-")).expect("newcomer"),
            "newcomer"
        );
        assert_eq!(
            std::fs::read_to_string(&retained).expect("retained stage"),
            "fixed"
        );
        assert!(
            error.message().contains("changed identity"),
            "{}",
            error.message()
        );
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn a_stage_modified_in_place_is_never_installed() {
        let root = scratch("modified-stage");
        let path = root.join("main.wzi");
        std::fs::write(&path, "original").expect("source");

        commit_changes_with(
            &[CommitChange {
                old_path: path.clone(),
                new_path: path.clone(),
                original: "original".to_string(),
                source: "fixed".to_string(),
            }],
            |point| {
                if point == CommitPoint::BeforeSourceMove(0) {
                    std::fs::write(transaction_path(&root, ".wzi-stage-"), "substituted")
                        .expect("modify stage");
                }
            },
        )
        .expect_err("modified staged bytes must fail");

        assert_eq!(std::fs::read_to_string(&path).expect("source"), "original");
        assert_eq!(std::fs::read_dir(&root).expect("entries").count(), 1);
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn a_destination_replaced_at_the_cleanup_boundary_is_not_a_false_success() {
        let root = scratch("cleanup-destination");
        let path = root.join("main.wzi");
        let replacement = root.join("replacement");
        std::fs::write(&path, "original").expect("source");

        let error = commit_changes_with(
            &[CommitChange {
                old_path: path.clone(),
                new_path: path.clone(),
                original: "original".to_string(),
                source: "fixed".to_string(),
            }],
            |point| {
                if point == CommitPoint::BeforeCleanup {
                    std::fs::write(&replacement, "newcomer").expect("replacement");
                    std::fs::rename(&replacement, &path).expect("replace destination");
                }
            },
        )
        .expect_err("a last-boundary replacement must fail");

        assert_eq!(error.code(), "cannot-commit-edits", "{}", error.message());
        assert_eq!(
            std::fs::read_to_string(&path).expect("newcomer"),
            "newcomer"
        );
        let rollback = transaction_path(&root, ".wzi-rollback-");
        assert_eq!(
            std::fs::read_to_string(rollback).expect("original"),
            "original"
        );
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn cleanup_never_deletes_a_replacement_stage() {
        let root = scratch("cleanup-stage");
        let path = root.join("main.wzi");
        let retained = root.join("retained-stage");
        std::fs::write(&path, "original").expect("source");

        let error = commit_changes_with(
            &[CommitChange {
                old_path: path.clone(),
                new_path: path.clone(),
                original: "original".to_string(),
                source: "fixed".to_string(),
            }],
            |point| {
                if point == CommitPoint::BeforeCleanup {
                    let stage = transaction_path(&root, ".wzi-stage-");
                    std::fs::rename(&stage, &retained).expect("retain stage");
                    std::fs::write(&stage, "newcomer").expect("replacement stage");
                }
            },
        )
        .expect_err("replaced stage must abort the commit");

        assert_eq!(error.code(), "cannot-commit-edits", "{}", error.message());
        assert_eq!(std::fs::read_to_string(&path).expect("source"), "original");
        assert_eq!(
            std::fs::read_to_string(transaction_path(&root, ".wzi-stage-")).expect("newcomer"),
            "newcomer"
        );
        assert_eq!(
            std::fs::read_to_string(&retained).expect("retained stage"),
            "fixed"
        );
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn cleanup_never_deletes_a_replacement_rollback() {
        let root = scratch("cleanup-rollback");
        let path = root.join("main.wzi");
        let retained = root.join("retained-original");
        std::fs::write(&path, "original").expect("source");

        let error = commit_changes_with(
            &[CommitChange {
                old_path: path.clone(),
                new_path: path.clone(),
                original: "original".to_string(),
                source: "fixed".to_string(),
            }],
            |point| {
                if point == CommitPoint::BeforeCleanup {
                    let rollback = transaction_path(&root, ".wzi-rollback-");
                    std::fs::rename(&rollback, &retained).expect("retain original");
                    std::fs::write(&rollback, "newcomer").expect("replacement rollback");
                }
            },
        )
        .expect_err("replaced rollback must abort the commit");

        assert_eq!(error.code(), "stale-source", "{}", error.message());
        assert!(!path.exists(), "{}", error.message());
        assert_eq!(
            std::fs::read_to_string(transaction_path(&root, ".wzi-rollback-")).expect("newcomer"),
            "newcomer"
        );
        assert_eq!(
            std::fs::read_to_string(&retained).expect("retained original"),
            "original"
        );
        assert!(error.message().contains("current entry was retained"));
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[cfg(unix)]
    #[test]
    fn a_withdrawn_source_modified_in_place_is_restored_as_the_newest_source() {
        let root = scratch("modified-withdrawn");
        let path = root.join("main.wzi");
        std::fs::write(&path, "original").expect("source");

        let error = commit_changes_with(
            &[CommitChange {
                old_path: path.clone(),
                new_path: path.clone(),
                original: "original".to_string(),
                source: "fixed".to_string(),
            }],
            |point| {
                if point == CommitPoint::SourceWithdrawn(0) {
                    std::fs::write(transaction_path(&root, ".wzi-rollback-"), "concurrent")
                        .expect("modify withdrawn source");
                }
            },
        )
        .expect_err("a changed source must fail");

        assert_eq!(error.code(), "stale-source", "{}", error.message());
        assert_eq!(
            std::fs::read_to_string(&path).expect("source"),
            "concurrent"
        );
        assert_eq!(std::fs::read_dir(&root).expect("entries").count(), 1);
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn duplicate_source_aliases_are_rejected_before_any_move() {
        let unique = format!(
            "wizzy-fix-duplicate-source-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        std::fs::create_dir(&root).expect("scratch");
        let old = root.join("main.wzi");
        let alias = root.join("alias.wzi");
        std::fs::write(&old, "original").expect("original");
        std::fs::hard_link(&old, &alias).expect("source alias");
        let changes = [
            CommitChange {
                old_path: old.clone(),
                new_path: old.clone(),
                original: "original".to_string(),
                source: "first".to_string(),
            },
            CommitChange {
                old_path: alias.clone(),
                new_path: alias.clone(),
                original: "original".to_string(),
                source: "second".to_string(),
            },
        ];

        let error = commit_changes(&changes).expect_err("aliases must be rejected");
        assert_eq!(error.code(), "duplicate-source");
        assert_eq!(std::fs::read_to_string(&old).expect("source"), "original");
        assert_eq!(std::fs::read_to_string(&alias).expect("alias"), "original");
        std::fs::remove_dir_all(&root).expect("cleanup");
    }
}
