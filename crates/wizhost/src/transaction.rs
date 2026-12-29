// A commit never moves or removes an original before its replacement is durably in place: an edited file is replaced
// by one atomic rename of a synced staged copy, its original kept under a second hard link until every file is in,
// a name is reused only while it still names the file claimed under it, and a renamed file is never open, because
// WSL's drvfs cannot reopen an open file under its new name.
use std::path::{Path, PathBuf};

use wizexec::io::io_reason;
use wizexec::runtime::files::opened_identity;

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

#[derive(Debug)]
pub struct InstallInput {
    pub path: PathBuf,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Copy)]
struct Original<'change> {
    path: &'change Path,
    bytes: &'change [u8],
}

#[derive(Clone, Copy)]
struct Edit<'change> {
    original: Option<Original<'change>>,
    new_path: &'change Path,
    source: &'change [u8],
}

struct StagedChange<'change> {
    change: Edit<'change>,
    parent: DirectoryClaim,
    source: Option<same_file::Handle>,
    staged: ClaimedFile,
    backup: Option<ClaimedFile>,
    installed: bool,
}

struct InputClaim<'input> {
    original: Original<'input>,
    parent: DirectoryClaim,
    source: same_file::Handle,
}

struct ClaimedFile {
    path: PathBuf,
    identity: String,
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
    let installed = parent.verify().and_then(|()| {
        if !staged.unchanged(contents)? {
            return Err(wizexec::io::raised(
                std::io::ErrorKind::AlreadyExists,
                "the staged file was replaced",
            ));
        }
        std::fs::hard_link(&staged.path, path)
    });
    let mut leftovers = Vec::new();
    staged.remove(&mut leftovers);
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

pub fn inspect_install(path: &Path) -> Result<(), Failure> {
    install_parent(path, false)
}

fn install_parent(path: &Path, create: bool) -> Result<(), Failure> {
    use std::path::Component;

    if path.file_name().is_none() || path.components().any(|part| part == Component::ParentDir) {
        return Err(Failure {
            code: "cannot-write",
            message: format!(
                "{} needs a filename and no parent traversal",
                path.display()
            ),
        });
    }
    let absolute = std::path::absolute(path).map_err(|error| write_failure(path, &error, &[]))?;
    let mut directory = PathBuf::new();
    for part in parent_directory(&absolute).components() {
        directory.push(part.as_os_str());
        if matches!(part, Component::Prefix(_)) {
            continue;
        }
        match std::fs::symlink_metadata(&directory) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => {
                return Err(Failure {
                    code: "cannot-write",
                    message: format!(
                        "{} is not a directory, and a link is not followed",
                        directory.display()
                    ),
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if !create {
                    return Ok(());
                }
                std::fs::create_dir(&directory)
                    .map_err(|error| write_failure(&directory, &error, &[]))?;
            }
            Err(error) => return Err(write_failure(&directory, &error, &[])),
        }
    }
    Ok(())
}

pub fn commit_installs(changes: &[InstallChange]) -> Result<(), Failure> {
    commit_installs_with_inputs(changes, &[])
}

pub fn commit_installs_with_inputs(
    changes: &[InstallChange],
    inputs: &[InstallInput],
) -> Result<(), Failure> {
    for change in changes {
        inspect_install(&change.path)?;
    }
    for input in inputs {
        inspect_install(&input.path)?;
    }
    let originals: Vec<_> = inputs
        .iter()
        .map(|input| Original {
            path: &input.path,
            bytes: &input.bytes,
        })
        .collect();
    let edits: Vec<_> = changes
        .iter()
        .map(|change| Edit {
            original: change.original.as_deref().map(|bytes| Original {
                path: &change.path,
                bytes,
            }),
            new_path: &change.path,
            source: &change.source,
        })
        .collect();
    validate_input_names(&edits, &originals)?;
    for change in changes {
        install_parent(&change.path, true)?;
    }
    commit(&edits, &originals)
}

fn validate_input_names(changes: &[Edit<'_>], inputs: &[Original<'_>]) -> Result<(), Failure> {
    for (index, input) in inputs.iter().enumerate() {
        let conflicts = inputs[..index]
            .iter()
            .any(|earlier| same_file_path(earlier.path, input.path))
            || changes
                .iter()
                .any(|change| same_file_path(change.new_path, input.path));
        if conflicts {
            return Err(Failure {
                code: "duplicate-source",
                message: format!(
                    "{} is named by more than one transaction input or edit",
                    input.path.display()
                ),
            });
        }
    }
    Ok(())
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
    let edits: Vec<_> = changes
        .iter()
        .map(|change| Edit {
            original: Some(Original {
                path: &change.old_path,
                bytes: &change.original,
            }),
            new_path: &change.new_path,
            source: &change.source,
        })
        .collect();
    commit(&edits, &[])
}

fn commit(changes: &[Edit<'_>], inputs: &[Original<'_>]) -> Result<(), Failure> {
    let Some(first) = changes
        .first()
        .map(|change| change.new_path)
        .or_else(|| inputs.first().map(|input| input.path))
    else {
        return Ok(());
    };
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
        let item = prepare(*change, &mut staged)?;
        staged.push(item);
    }
    let mut held_inputs = Vec::with_capacity(inputs.len());
    for input in inputs {
        let parent = DirectoryClaim::open(input.path)
            .map_err(|error| roll_back_commit(&mut staged, input.path, &error))?;
        let (source, _) = claim_source(*input, &mut staged, &held_inputs, false)?;
        held_inputs.push(InputClaim {
            original: *input,
            parent,
            source,
        });
    }
    for index in 0..staged.len() {
        link_backup(&mut staged, index)?;
    }
    let parents = parent_directories(changes);
    if let Err(error) = sync_all_parents(&parents) {
        return Err(roll_back_commit(&mut staged, first, &error));
    }
    verify_inputs(&held_inputs, &mut staged)?;
    for index in 0..staged.len() {
        let path = staged[index].change.new_path;
        match still_claimed(index, &staged[index]) {
            Ok(true) => {}
            Ok(false) => return Err(stale(&mut staged, path)),
            Err(error) => return Err(roll_back_commit(&mut staged, path, &error)),
        }
        if let Err(error) = install(&mut staged[index]) {
            return Err(roll_back_commit(&mut staged, path, &error));
        }
    }
    verify_inputs(&held_inputs, &mut staged)?;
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

fn validate_destinations(changes: &[Edit<'_>]) -> Result<(), (PathBuf, std::io::Error)> {
    for (index, change) in changes.iter().enumerate() {
        if changes[..index]
            .iter()
            .any(|earlier| same_file_path(earlier.new_path, change.new_path))
        {
            return Err((
                change.new_path.to_path_buf(),
                wizexec::io::raised(
                    std::io::ErrorKind::AlreadyExists,
                    "more than one edit names this destination",
                ),
            ));
        }
        match std::fs::symlink_metadata(change.new_path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Ok(_)
                if changes.iter().any(|source| {
                    source
                        .original
                        .is_some_and(|old| same_file_path(old.path, change.new_path))
                }) => {}
            Ok(_) => {
                return Err((
                    change.new_path.to_path_buf(),
                    wizexec::io::raised(
                        std::io::ErrorKind::AlreadyExists,
                        "destination already exists",
                    ),
                ));
            }
            Err(error) => return Err((change.new_path.to_path_buf(), error)),
        }
    }
    Ok(())
}

// Claims the source and writes and syncs the new bytes beside the destination; nothing the user sees has changed yet.
fn prepare<'change>(
    change: Edit<'change>,
    staged: &mut [StagedChange<'change>],
) -> Result<StagedChange<'change>, Failure> {
    let parent = DirectoryClaim::open(change.new_path)
        .map_err(|error| roll_back_commit(staged, change.new_path, &error))?;
    let (source, permissions) = match change.original {
        Some(old) => {
            let (held, mode) = claim_source(old, staged, &[], true)?;
            (Some(held), Some(mode))
        }
        None => (None, None),
    };
    let prepared = stage(change.new_path, change.source, permissions)
        .map_err(|error| roll_back_commit(staged, change.new_path, &error))?;
    Ok(StagedChange {
        change,
        source,
        parent,
        staged: prepared,
        backup: None,
        installed: false,
    })
}

fn link_backup(staged: &mut [StagedChange<'_>], index: usize) -> Result<(), Failure> {
    let path = staged[index].change.new_path;
    let Some(occupant) = staged.iter().position(|item| {
        item.change
            .original
            .is_some_and(|old| same_file_path(old.path, path))
    }) else {
        return Ok(());
    };
    let backup = match link_sibling(path, "rollback") {
        Ok(backup) => backup,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(stale(staged, path));
        }
        Err(error) => return Err(roll_back_commit(staged, path, &error)),
    };
    let claimed = staged[occupant]
        .source
        .as_ref()
        .expect("an existing source was claimed");
    let identity = match opened_identity(claimed.as_file()) {
        Ok(identity) => identity,
        Err(error) => return Err(roll_back_commit(staged, &backup, &error)),
    };
    let held = names(&backup, claimed);
    staged[index].backup = Some(ClaimedFile {
        path: backup,
        identity,
    });
    if !held.unwrap_or(false) {
        return Err(stale(staged, path));
    }
    Ok(())
}

fn still_claimed(index: usize, item: &StagedChange<'_>) -> std::io::Result<bool> {
    before_install(index, item.change.new_path)?;
    item.parent.verify()?;
    if let Some(old) = item.change.original {
        let source = item
            .source
            .as_ref()
            .expect("an existing source was claimed");
        if !exact_contents(source.as_file(), old.bytes)? {
            return Ok(false);
        }
    }
    if !item.staged.unchanged(item.change.source)? {
        return Ok(false);
    }
    match &item.backup {
        Some(backup) => Ok(backup.names(item.change.new_path)? && backup.names(&backup.path)?),
        None => Ok(true),
    }
}

impl InputClaim<'_> {
    fn unchanged(&self) -> std::io::Result<bool> {
        self.parent.verify()?;
        Ok(names(self.original.path, &self.source)?
            && exact_contents(self.source.as_file(), self.original.bytes)?)
    }
}

fn verify_inputs(
    inputs: &[InputClaim<'_>],
    staged: &mut [StagedChange<'_>],
) -> Result<(), Failure> {
    for input in inputs {
        let path = input.original.path;
        match input.unchanged() {
            Ok(true) => {}
            Ok(false) => return Err(stale(staged, path)),
            Err(error) => return Err(roll_back_commit(staged, path, &error)),
        }
    }
    Ok(())
}

fn install(item: &mut StagedChange<'_>) -> std::io::Result<()> {
    let path = item.change.new_path;
    if item.backup.is_some() {
        let incoming = link_sibling(&item.staged.path, "install")?;
        if let Err(error) = std::fs::rename(&incoming, path) {
            if same_file::is_same_file(&item.staged.path, &incoming).unwrap_or(false) {
                std::fs::remove_file(&incoming)?;
            }
            return Err(error);
        }
    } else {
        std::fs::hard_link(&item.staged.path, path)?;
    }
    item.installed = true;
    Ok(())
}

fn finish(staged: &mut [StagedChange<'_>], parents: &[PathBuf]) -> Result<(), Failure> {
    for index in 0..staged.len() {
        let Some(path) = retired_path(staged, &staged[index]) else {
            continue;
        };
        let source = staged[index]
            .source
            .as_ref()
            .expect("only existing sources retire");
        match names(path, source) {
            Ok(true) => {}
            Ok(false) => return Err(stale(staged, path)),
            Err(error) => return Err(roll_back_commit(staged, path, &error)),
        }
    }
    let mut leftovers = Vec::new();
    for item in staged.iter() {
        if let Some(path) = retired_path(staged, item)
            && let Err(error) = std::fs::remove_file(path)
        {
            leftovers.push(format!("retain {}: {}", path.display(), io_reason(&error)));
        }
    }
    for item in staged.iter_mut() {
        cleanup(item, &mut leftovers);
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
    let new_path = change.new_path;
    if std::mem::take(&mut item.installed) {
        let restored = withdraw(item);
        match (restored, item.backup.take()) {
            (Ok(()), _) => {}
            (Err(error), Some(backup)) => failures.push(format!(
                "restore {}: {}; the original is retained at {}",
                new_path.display(),
                io_reason(&error),
                backup.path.display()
            )),
            (Err(error), None) => failures.push(format!(
                "withdraw {}: {}",
                new_path.display(),
                io_reason(&error)
            )),
        }
    }
    cleanup(item, &mut failures);
    failures
}

fn cleanup(item: &mut StagedChange<'_>, failures: &mut Vec<String>) {
    if let Err(error) = item.parent.verify() {
        failures.push(format!(
            "retain {}: {}",
            item.staged.path.display(),
            io_reason(&error)
        ));
        return;
    }
    item.staged.remove(failures);
    if let Some(backup) = item.backup.take() {
        backup.remove(failures);
    }
}

fn withdraw(item: &StagedChange<'_>) -> std::io::Result<()> {
    item.parent.verify()?;
    let path = item.change.new_path;
    if !item.staged.names(path)? {
        return Err(wizexec::io::raised(
            std::io::ErrorKind::AlreadyExists,
            "the installed file was replaced",
        ));
    }
    require_file(path, item.change.source, "installed file")?;
    match &item.backup {
        Some(backup) if backup.names(&backup.path)? => std::fs::rename(&backup.path, path),
        Some(_) => Err(wizexec::io::raised(
            std::io::ErrorKind::AlreadyExists,
            "the backup was replaced",
        )),
        None => std::fs::remove_file(path),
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
    original: Original<'_>,
    staged: &mut [StagedChange<'_>],
    inputs: &[InputClaim<'_>],
    writable: bool,
) -> Result<(same_file::Handle, std::fs::Permissions), Failure> {
    let path = original.path;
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
    if staged
        .iter()
        .any(|item| item.source.as_ref() == Some(&source))
        || inputs.iter().any(|input| input.source == source)
    {
        return Err(roll_back_refused(
            staged,
            "duplicate-source",
            path,
            "shares a file with another transaction source",
        ));
    }
    let lock = if writable {
        source.as_file().try_lock()
    } else {
        source.as_file().try_lock_shared()
    };
    match lock {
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
    if writable && permissions.readonly() {
        return Err(roll_back_refused(
            staged,
            "source-read-only",
            path,
            "is read-only",
        ));
    }
    match exact_contents(source.as_file(), original.bytes) {
        Ok(true) => Ok((source, permissions)),
        Ok(false) => Err(stale(staged, path)),
        Err(error) => Err(roll_back_commit(staged, path, &error)),
    }
}

// Whether `path` names the file `held` is open on; a missing path names nothing.
fn names(path: &Path, held: &same_file::Handle) -> std::io::Result<bool> {
    if !std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file()) {
        return Ok(false);
    }
    match same_file::Handle::from_path(path) {
        Ok(current) => Ok(current == *held),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

// A moved file's old name goes at the end, unless another edit's destination took it.
fn retired_path<'change>(
    staged: &[StagedChange<'_>],
    item: &StagedChange<'change>,
) -> Option<&'change Path> {
    let path = item.change.original?.path;
    (!staged
        .iter()
        .any(|other| same_file_path(other.change.new_path, path)))
    .then_some(path)
}

impl ClaimedFile {
    fn names(&self, path: &Path) -> std::io::Result<bool> {
        if !std::fs::symlink_metadata(path)?.is_file() {
            return Ok(false);
        }
        Ok(opened_identity(&std::fs::File::open(path)?)? == self.identity)
    }

    fn unchanged(&self, bytes: &[u8]) -> std::io::Result<bool> {
        if !std::fs::symlink_metadata(&self.path)?.is_file() {
            return Ok(false);
        }
        let file = std::fs::File::open(&self.path)?;
        Ok(opened_identity(&file)? == self.identity && exact_contents(&file, bytes)?)
    }

    fn remove(&self, failures: &mut Vec<String>) {
        if self.names(&self.path).unwrap_or(false) {
            remove_transaction_file(&self.path, failures);
        } else {
            failures.push(format!("retain {}: identity changed", self.path.display()));
        }
    }
}

fn stage(
    path: &Path,
    bytes: &[u8],
    permissions: Option<std::fs::Permissions>,
) -> std::io::Result<ClaimedFile> {
    use std::io::Write;

    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    if permissions.is_some() {
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    }
    let (staged, mut file) = claim_sibling(path, &options)?;
    let written = file
        .write_all(bytes)
        .and_then(|()| match permissions {
            Some(permissions) => file.set_permissions(permissions),
            None => Ok(()),
        })
        .and_then(|()| file.sync_all());
    let claim = ClaimedFile {
        path: staged,
        identity: opened_identity(&file)?,
    };
    drop(file);
    match written.and_then(|()| claim.unchanged(bytes)) {
        Ok(true) => Ok(claim),
        outcome => {
            let error = outcome.err().unwrap_or_else(|| {
                wizexec::io::raised(std::io::ErrorKind::AlreadyExists, "the staged file changed")
            });
            let mut failures = Vec::new();
            claim.remove(&mut failures);
            if failures.is_empty() {
                Err(error)
            } else {
                Err(wizexec::io::raised(
                    error.kind(),
                    format!("{}; {}", io_reason(&error), failures.join("; ")),
                ))
            }
        }
    }
}

fn claim_sibling(
    path: &Path,
    options: &std::fs::OpenOptions,
) -> std::io::Result<(PathBuf, std::fs::File)> {
    for _ in 0..64 {
        let candidate = sibling_name(path, "stage")?;
        match options.open(&candidate) {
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

fn parent_directories(changes: &[Edit<'_>]) -> Vec<PathBuf> {
    let mut parents: Vec<PathBuf> = Vec::new();
    for change in changes {
        for path in change
            .original
            .map(|old| old.path)
            .into_iter()
            .chain([change.new_path])
        {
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

    use super::{
        CommitChange, Failure, InstallChange, InstallInput, commit_changes, commit_installs,
        commit_installs_with_inputs,
    };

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
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("wzi-commit-{}", std::process::id()));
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

        let new_file = dirs[0].join("new.wzi");
        let installs = [
            InstallChange {
                path: new_file.clone(),
                original: None,
                source: b"new".to_vec(),
            },
            InstallChange {
                path: files[1].clone(),
                original: Some(originals[1].clone()),
                source: b"changed".to_vec(),
            },
        ];
        BEFORE_INSTALL.set(Some((1, fail)));
        let result = commit_installs(&installs);
        BEFORE_INSTALL.set(None);
        assert!(result.is_err());
        assert_eq!([listing(&dirs[0]), listing(&dirs[1])], listed);
        assert_eq!(std::fs::read(&files[1]).unwrap(), originals[1]);

        let inputs = [InstallInput {
            path: files[0].clone(),
            bytes: originals[0].clone(),
        }];
        BEFORE_INSTALL.set(Some((0, |path| {
            save_by_rename(&path.with_file_name("main.wzi"))
        })));
        let stale = commit_installs_with_inputs(&installs, &inputs);
        BEFORE_INSTALL.set(None);
        assert_eq!(stale.unwrap_err().code, "stale-source");
        assert_eq!(std::fs::read(&files[0]).unwrap(), b"saved by an editor\n");
        assert_eq!(std::fs::read(&files[1]).unwrap(), originals[1]);
        assert_eq!([listing(&dirs[0]), listing(&dirs[1])], listed);
        std::fs::write(&files[0], &originals[0]).unwrap();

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
