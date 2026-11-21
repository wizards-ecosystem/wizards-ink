use std::path::{Path, PathBuf};

use super::Failure;

pub(super) struct CommitChange {
    pub(super) old_path: PathBuf,
    pub(super) new_path: PathBuf,
    pub(super) original: Vec<u8>,
    pub(super) source: Vec<u8>,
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

impl DirectoryClaim {
    fn open(path: &Path) -> std::io::Result<Self> {
        if path.file_name().is_none() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "transaction path has no filename",
            ));
        }
        let parent = parent_directory(path);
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
        if holds_directory_identity(&self.path, &self.identity)? {
            Ok(())
        } else {
            Err(std::io::Error::new(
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

struct VerificationFailure {
    path: PathBuf,
    error: std::io::Error,
    stale_source: bool,
}

pub(super) fn publish(
    path: &Path,
    contents: &[u8],
    expected: Option<&[u8]>,
) -> Result<(), Failure> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return publish_new(path, contents);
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

pub(super) fn publish_new(path: &Path, contents: &[u8]) -> Result<(), Failure> {
    let parent = DirectoryClaim::open(path).map_err(|error| write_failure(path, &error, &[]))?;
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Ok(_) => {
            let exists =
                std::io::Error::new(std::io::ErrorKind::AlreadyExists, "the path already exists");
            return Err(write_failure(path, &exists, &[]));
        }
        Err(error) => return Err(write_failure(path, &error, &[])),
    }
    let (staged, identity) =
        claim_sibling(path, "stage").map_err(|error| write_failure(path, &error, &[]))?;
    let installed = write_stage(&staged, &identity, contents, None)
        .and_then(|()| probe_link(&staged, &identity))
        .and_then(|()| parent.verify())
        .and_then(|()| std::fs::hard_link(&staged, path))
        .and_then(|()| verify_claim(path, &identity));
    let mut leftovers = Vec::new();
    remove_claimed(&staged, &identity, &mut leftovers);
    if let Err(error) = installed {
        return Err(write_failure(path, &error, &leftovers));
    }
    if let Err(error) = parent.sync_identity() {
        leftovers.push(format!("sync {}: {error}", parent.path.display()));
    }
    if leftovers.is_empty() {
        Ok(())
    } else {
        Err(Failure::Message {
            code: "cannot-clean-transaction",
            message: format!(
                "{} was written, but cleanup failed: {}",
                path.display(),
                leftovers.join("; ")
            ),
        })
    }
}

fn write_failure(path: &Path, error: &std::io::Error, cleanup: &[String]) -> Failure {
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

pub(super) fn commit_changes(changes: &[CommitChange]) -> Result<(), Failure> {
    if let Err((path, error)) = validate_destinations(changes) {
        return Err(Failure::Message {
            code: "cannot-commit-edits",
            message: format!(
                "cannot commit edits at {}: {error}; no files were changed",
                path.display()
            ),
        });
    }
    let mut staged = stage_changes(changes)?;
    withdraw_sources(&mut staged)?;
    sync_or_roll_back(&mut staged, "source withdrawal")?;
    install_destinations(&mut staged)?;
    verify_all_committed(&mut staged)?;
    sync_or_roll_back(&mut staged, "destination installation")?;
    verify_all_committed(&mut staged)?;
    remove_transaction_files(&mut staged)
}

fn validate_destinations(changes: &[CommitChange]) -> Result<(), (PathBuf, std::io::Error)> {
    for (index, change) in changes.iter().enumerate() {
        if changes[..index]
            .iter()
            .any(|earlier| same_file_path(&earlier.new_path, &change.new_path))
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
                    .any(|source| same_file_path(&source.old_path, &change.new_path)) => {}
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

fn stage_changes(changes: &[CommitChange]) -> Result<Vec<StagedChange<'_>>, Failure> {
    let mut staged = Vec::with_capacity(changes.len());
    for change in changes {
        let item = stage_change(change, &mut staged)?;
        staged.push(item);
    }
    Ok(staged)
}

fn withdraw_sources(staged: &mut [StagedChange<'_>]) -> Result<(), Failure> {
    for index in 0..staged.len() {
        let path = &staged[index].change.old_path;
        if let Err(error) = staged[index].source.as_file().unlock() {
            return Err(roll_back_commit(staged, path, &error));
        }
        withdraw_source(&mut staged[index])
            .map_err(|error| roll_back_source(staged, path, &error))?;
        verify_withdrawn(&staged[index]).map_err(|error| roll_back_source(staged, path, &error))?;
    }
    Ok(())
}

fn sync_or_roll_back(staged: &mut [StagedChange<'_>], phase: &str) -> Result<(), Failure> {
    let sync = sync_directories(staged);
    if sync.is_empty() {
        return Ok(());
    }
    let rollback = rollback_changes(staged);
    Err(sync_failure(phase, &sync, &rollback, false))
}

fn install_destinations(staged: &mut [StagedChange<'_>]) -> Result<(), Failure> {
    for index in 0..staged.len() {
        let path = &staged[index].change.new_path;
        #[cfg(test)]
        if tests::FAIL_INSTALL.get() == Some(index) {
            let error = std::io::Error::other("a fault injected before this file was installed");
            return Err(roll_back_commit(staged, path, &error));
        }
        install_destination(&mut staged[index])
            .map_err(|error| roll_back_commit(staged, path, &error))?;
        verify_installed(&staged[index]).map_err(|error| roll_back_commit(staged, path, &error))?;
    }
    Ok(())
}

fn verify_all_committed(staged: &mut [StagedChange<'_>]) -> Result<(), Failure> {
    for index in 0..staged.len() {
        if let Err(failure) = verify_committed(&staged[index]) {
            return Err(if failure.stale_source {
                roll_back_stale(staged, &failure.path)
            } else {
                roll_back_commit(staged, &failure.path, &failure.error)
            });
        }
    }
    Ok(())
}

fn remove_transaction_files(staged: &mut [StagedChange<'_>]) -> Result<(), Failure> {
    let mut cleanup = Vec::new();
    for item in &mut *staged {
        remove_staged(item, &mut cleanup);
        remove_removed_copy(item, &mut cleanup);
    }
    let final_sync = sync_directories(staged);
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
        return Err(sync_failure("transaction cleanup", &final_sync, &[], true));
    }
    Ok(())
}

fn stage_change<'change>(
    change: &'change CommitChange,
    staged: &mut [StagedChange<'change>],
) -> Result<StagedChange<'change>, Failure> {
    let old_parent = DirectoryClaim::open(&change.old_path)
        .map_err(|error| roll_back_commit(staged, &change.old_path, &error))?;
    let new_parent = DirectoryClaim::open(&change.new_path)
        .map_err(|error| roll_back_commit(staged, &change.new_path, &error))?;
    let (source, permissions) = claim_source(change, staged)?;
    let (staged_path, file) = claim_sibling(&change.new_path, "stage")
        .map_err(|error| roll_back_commit(staged, &change.new_path, &error))?;
    if let Err(error) = write_stage(&staged_path, &file, &change.source, Some(permissions)) {
        return Err(roll_back_claimed(
            staged,
            &staged_path,
            &file,
            &staged_path,
            &error,
        ));
    }
    if let Err(error) = probe_link(&staged_path, &file) {
        return Err(roll_back_claimed(
            staged,
            &staged_path,
            &file,
            &change.new_path,
            &error,
        ));
    }
    let (removed, removed_claim) =
        claim_sibling(&change.old_path, "rollback").map_err(|error| {
            roll_back_claimed(staged, &staged_path, &file, &change.old_path, &error)
        })?;
    Ok(StagedChange {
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
    })
}

fn roll_back_commit(
    staged: &mut [StagedChange<'_>],
    path: &Path,
    error: &std::io::Error,
) -> Failure {
    let rollback = rollback_changes(staged);
    commit_failure(path, error, &rollback)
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

fn roll_back_source(
    staged: &mut [StagedChange<'_>],
    path: &Path,
    error: &std::io::Error,
) -> Failure {
    if error.kind() == std::io::ErrorKind::InvalidData {
        roll_back_stale(staged, path)
    } else {
        roll_back_commit(staged, path, error)
    }
}

fn verify_withdrawn(item: &StagedChange<'_>) -> std::io::Result<()> {
    let removed = item.removed_identity.as_ref().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "withdrawn identity is unavailable",
        )
    })?;
    verify_source_claim(&item.removed, removed)?;
    if *removed != item.source {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "source changed identity at the commit boundary",
        ));
    }
    require_contents(
        item.source.as_file(),
        &item.change.original,
        "source",
        std::io::ErrorKind::InvalidData,
    )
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

fn sync_failure(phase: &str, failures: &[String], rollback: &[String], committed: bool) -> Failure {
    let state = if committed {
        "edits were committed"
    } else {
        "no edits were committed"
    };
    let recovery = if committed {
        String::new()
    } else {
        format!("; {}", rollback_summary(rollback))
    };
    Failure::Message {
        code: "cannot-sync-transaction",
        message: format!(
            "cannot synchronize {phase}: {}; {state}{recovery}",
            failures.join("; "),
        ),
    }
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

fn verify_installed(item: &StagedChange<'_>) -> std::io::Result<()> {
    item.new_parent.verify()?;
    verify_claim(&item.change.new_path, &item.staged_identity)?;
    require_contents(
        item.staged_identity.as_file(),
        &item.change.source,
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

fn roll_back_stale(staged: &mut [StagedChange<'_>], path: &Path) -> Failure {
    roll_back_refused(
        staged,
        "stale-source",
        path,
        "changed while edits were being prepared",
    )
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
        Ok(false) => Err(roll_back_stale(staged, path)),
        Err(error) => Err(roll_back_commit(staged, path, &error)),
    }
}

fn claim_sibling(path: &Path, purpose: &str) -> std::io::Result<(PathBuf, same_file::Handle)> {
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
        "cannot reserve a transaction filename",
    ))
}

pub(super) fn parent_directory(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn same_file_path(left: &Path, right: &Path) -> bool {
    wizc::project::same_file(&left.to_string_lossy(), &right.to_string_lossy())
}

fn regular_file_identity(path: &Path) -> std::io::Result<same_file::Handle> {
    let metadata = std::fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("{} changed kind", path.display()),
        ));
    }
    same_file::Handle::from_path(path)
}

fn holds_directory_identity(path: &Path, identity: &same_file::Handle) -> std::io::Result<bool> {
    let current = same_file::Handle::from_path(path)?;
    Ok(current == *identity && current.as_file().metadata()?.is_dir())
}

pub(super) fn exact_contents(file: &std::fs::File, expected: &[u8]) -> std::io::Result<bool> {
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

fn write_stage(
    path: &Path,
    file: &same_file::Handle,
    bytes: &[u8],
    permissions: Option<std::fs::Permissions>,
) -> std::io::Result<()> {
    use std::io::Write;

    file.as_file().write_all(bytes)?;
    if let Some(permissions) = permissions {
        file.as_file().set_permissions(permissions)?;
    }
    file.as_file().sync_all()?;
    verify_claim(path, file)?;
    exact_contents(file.as_file(), bytes)?
        .then_some(())
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "staged bytes changed while they were prepared",
            )
        })
}

// Installation is a hard link, so a filesystem without them is refused before any source moves.
fn probe_link(staged: &Path, identity: &same_file::Handle) -> std::io::Result<()> {
    let (probe, claim) = claim_sibling(staged, "probe")?;
    drop(claim);
    std::fs::remove_file(&probe)?;
    std::fs::hard_link(staged, &probe).map_err(|error| {
        std::io::Error::new(
            error.kind(),
            format!("this filesystem cannot hard-link, which a safe replacement needs: {error}"),
        )
    })?;
    remove_verified(&probe, identity)
}

fn roll_back_claimed(
    staged: &mut [StagedChange<'_>],
    claim: &Path,
    identity: &same_file::Handle,
    path: &Path,
    error: &std::io::Error,
) -> Failure {
    let mut rollback = rollback_changes(staged);
    remove_claimed(claim, identity, &mut rollback);
    commit_failure(path, error, &rollback)
}

fn commit_failure(path: &Path, error: &std::io::Error, rollback: &[String]) -> Failure {
    let rollback = rollback_summary(rollback);
    Failure::Message {
        code: "cannot-commit-edits",
        message: format!(
            "cannot commit edits at {}: {error}; {rollback}",
            path.display()
        ),
    }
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

fn verify_source_claim(path: &Path, identity: &same_file::Handle) -> std::io::Result<()> {
    verify_claim(path, identity).map_err(|error| {
        if matches!(
            error.kind(),
            std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::NotFound
        ) {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("source changed identity at the commit boundary: {error}"),
            )
        } else {
            error
        }
    })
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
    let displaced_identity = same_file::Handle::from_path(&displaced)
        .and_then(|identity| verify_claim(&displaced, &identity).map(|()| identity));
    let displaced_identity = match displaced_identity {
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
    if let Err(error) = restored
        && verify_claim(&item.change.old_path, identity).is_err()
    {
        // Where the filesystem cannot link, an absent source is moved back.
        let absent = std::fs::symlink_metadata(&item.change.old_path)
            .is_err_and(|missing| missing.kind() == std::io::ErrorKind::NotFound);
        if absent && std::fs::rename(&item.removed, &item.change.old_path).is_ok() {
            item.source_removed = false;
            item.removed_exists = false;
            item.removed_identity = None;
            return;
        }
        failures.push(format!(
            "restore {}: {error}; withdrawn file retained at {}",
            item.change.old_path.display(),
            item.removed.display()
        ));
        return;
    }
    item.source_removed = false;
    remove_removed_copy(item, failures);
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

fn rollback_summary(failures: &[String]) -> String {
    if failures.is_empty() {
        "original files were restored".to_string()
    } else {
        format!("rollback also failed: {}", failures.join("; "))
    }
}

fn verify_stage(item: &StagedChange<'_>) -> std::io::Result<()> {
    verify_claim(&item.staged, &item.staged_identity)?;
    require_contents(
        item.staged_identity.as_file(),
        &item.change.source,
        "staged file",
        std::io::ErrorKind::Other,
    )
}

fn verify_claim(path: &Path, identity: &same_file::Handle) -> std::io::Result<()> {
    if regular_file_identity(path)? == *identity {
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("{} changed identity", path.display()),
        ))
    }
}

fn roll_back_refused(
    staged: &mut [StagedChange<'_>],
    code: &'static str,
    path: &Path,
    reason: &str,
) -> Failure {
    let rollback = rollback_changes(staged);
    Failure::Message {
        code,
        message: format!(
            "{} {reason}; {}; no edits were committed",
            path.display(),
            rollback_summary(&rollback)
        ),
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

fn verify_source(path: &Path, source: &same_file::Handle, expected: &[u8]) -> std::io::Result<()> {
    verify_source_claim(path, source)?;
    require_contents(
        source.as_file(),
        expected,
        "source",
        std::io::ErrorKind::InvalidData,
    )
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::path::Path;

    use super::{CommitChange, Failure, commit_changes};

    thread_local! {
        pub(super) static FAIL_INSTALL: Cell<Option<usize>> = const { Cell::new(None) };
    }

    fn listing(dir: &Path) -> Vec<std::ffi::OsString> {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        names
    }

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

        FAIL_INSTALL.set(Some(1));
        let failed = commit_changes(&changes);
        FAIL_INSTALL.set(None);
        let Err(Failure::Message { code, message }) = failed else {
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
        let _ = std::fs::remove_dir_all(&root);
    }
}
