// A commit never moves or removes an original before its replacement is durably in place: an edited file is replaced
// by one atomic rename of a synced staged copy, its original kept under a second hard link until every file is in,
// and a renamed file is never open, because WSL's drvfs cannot reopen an open file under its new name.
use std::path::{Path, PathBuf};

use wizc::diagnostics::io_reason;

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
            return Err(wizc::diagnostics::raised(
                std::io::ErrorKind::InvalidInput,
                "transaction path has no filename",
            ));
        }
        let parent = parent_directory(path);
        let identity = same_file::Handle::from_path(parent)?;
        if !identity.as_file().metadata()?.is_dir() {
            return Err(wizc::diagnostics::raised(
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
            Err(wizc::diagnostics::raised(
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
            let exists = wizc::diagnostics::raised(
                std::io::ErrorKind::AlreadyExists,
                "the path already exists",
            );
            return Err(write_failure(path, &exists, &[]));
        }
        Err(error) => return Err(write_failure(path, &error, &[])),
    }
    let staged = stage(path, contents, None).map_err(|error| write_failure(path, &error, &[]))?;
    let installed = parent
        .verify()
        .and_then(|()| std::fs::hard_link(&staged, path))
        .and_then(|()| require_file(path, contents, "published file"));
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
        message: format!(
            "cannot write {}: {}{cleanup}",
            path.display(),
            io_reason(error)
        ),
    }
}

pub(super) fn commit_changes(changes: &[CommitChange]) -> Result<(), Failure> {
    if let Err((path, error)) = validate_destinations(changes) {
        return Err(Failure::Message {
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
    let parents = parent_directories(changes);
    if let Err(error) = sync_all_parents(&parents) {
        let path = &changes[0].new_path;
        return Err(roll_back_commit(&mut staged, path, &error));
    }
    for index in 0..staged.len() {
        let path = &staged[index].change.new_path;
        if let Err(error) = fault(index).and_then(|()| install(&mut staged[index])) {
            return Err(roll_back_commit(&mut staged, path, &error));
        }
    }
    if let Err(error) = sync_all_parents(&parents) {
        let rollback = rollback_changes(&mut staged);
        return Err(Failure::Message {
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
                wizc::diagnostics::raised(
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
                    wizc::diagnostics::raised(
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

// Claims the source, writes and syncs the new bytes beside the destination, and links a second name to whatever the
// destination holds now; nothing the user sees has changed yet.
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
    let prepared = stage(&change.new_path, &change.source, Some(permissions))
        .and_then(|staged_path| {
            item.staged = Some(staged_path);
            match std::fs::symlink_metadata(&change.new_path) {
                Ok(_) => link_sibling(&change.new_path, "rollback").map(Some),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(error),
            }
        })
        .map(|backup| item.backup = backup);
    match prepared {
        Ok(()) => Ok(item),
        Err(error) => {
            let mut rollback = rollback_changes(staged);
            rollback.extend(discard(&mut item));
            Err(commit_failure(&change.new_path, &error, &rollback))
        }
    }
}

// The destination becomes the staged file in one step: a rename over an existing file, a link to a new one.
fn install(item: &mut StagedChange<'_>) -> std::io::Result<()> {
    if !exact_contents(item.source.as_file(), &item.change.original)? {
        return Err(wizc::diagnostics::raised(
            std::io::ErrorKind::InvalidData,
            "the source changed while edits were being prepared",
        ));
    }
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
    require_file(new_path, &item.change.source, "installed file")
}

// Every file is in and synced: a moved file's old name goes, then the transaction's second names.
fn finish(staged: &mut [StagedChange<'_>], parents: &[PathBuf]) -> Result<(), Failure> {
    let mut leftovers = Vec::new();
    for change in staged.iter().map(|item| item.change) {
        let replaced = staged
            .iter()
            .any(|other| same_file_path(&other.change.new_path, &change.old_path));
        if !replaced && let Err(error) = std::fs::remove_file(&change.old_path) {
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
        Err(Failure::Message {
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
    let new_path = &item.change.new_path;
    if item.installed {
        match &item.backup {
            Some(backup) => match std::fs::rename(backup, new_path) {
                Ok(()) => item.backup = None,
                Err(error) => failures.push(format!(
                    "restore {}: {}; the original is retained at {}",
                    new_path.display(),
                    io_reason(&error),
                    backup.display()
                )),
            },
            None => match std::fs::remove_file(new_path) {
                Ok(()) => {}
                Err(error) => failures.push(format!(
                    "withdraw {}: {}",
                    new_path.display(),
                    io_reason(&error)
                )),
            },
        }
        item.installed = false;
    }
    if let Some(staged) = item.staged.take() {
        remove_transaction_file(&staged, &mut failures);
    }
    if let Some(backup) = item.backup.take() {
        remove_transaction_file(&backup, &mut failures);
    }
    failures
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
    Failure::Message {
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
    Failure::Message {
        code,
        message: format!(
            "{} {reason}; {}; no edits were committed",
            path.display(),
            rollback_summary(&rollback)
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
        Ok(false) => Err(roll_back_refused(
            staged,
            "stale-source",
            path,
            "changed while edits were being prepared",
        )),
        Err(error) => Err(roll_back_commit(staged, path, &error)),
    }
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
        Err(error) => {
            let _ = std::fs::remove_file(&staged);
            Err(error)
        }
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
    Err(wizc::diagnostics::raised(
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
                return Err(wizc::diagnostics::raised(
                    error.kind(),
                    format!(
                        "this filesystem cannot hard-link, which a safe replacement needs: {}",
                        io_reason(&error)
                    ),
                ));
            }
        }
    }
    Err(wizc::diagnostics::raised(
        std::io::ErrorKind::AlreadyExists,
        "cannot reserve a transaction filename",
    ))
}

fn sibling_name(path: &Path, purpose: &str) -> std::io::Result<PathBuf> {
    let mut random = [0; 16];
    getrandom::fill(&mut random).map_err(|_| {
        wizc::diagnostics::raised(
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
        Err(wizc::diagnostics::raised(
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

pub(super) fn parent_directory(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn same_file_path(left: &Path, right: &Path) -> bool {
    wizc::project::same_file(&left.to_string_lossy(), &right.to_string_lossy())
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

#[cfg(not(test))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the test build injects a fault here"
)]
fn fault(_index: usize) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
fn fault(index: usize) -> std::io::Result<()> {
    if tests::FAIL_INSTALL.get() == Some(index) {
        return Err(wizc::diagnostics::raised(
            std::io::ErrorKind::Other,
            "a fault injected before this file was installed",
        ));
    }
    Ok(())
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
            FAIL_INSTALL.set(Some(failing));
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
        }
        assert!(commit_changes(&changes).is_ok());
        for (file, change) in files.iter().zip(&changes) {
            assert_eq!(std::fs::read(file).unwrap(), change.source);
        }
        assert_eq!([listing(&dirs[0]), listing(&dirs[1])], listed);
        let _ = std::fs::remove_dir_all(&root);
    }
}
