use std::path::{Path, PathBuf};

use super::{Failure, same_path};

pub(super) struct CommitChange {
    pub(super) old_path: PathBuf,
    pub(super) new_path: PathBuf,
    pub(super) original: String,
    pub(super) source: String,
}

struct StagedChange<'change> {
    change: &'change CommitChange,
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
mod tests;
