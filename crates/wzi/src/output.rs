use std::path::{Path, PathBuf};

use super::Failure;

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

struct Parent {
    path: PathBuf,
    identity: same_file::Handle,
}

impl Parent {
    fn open(path: &Path) -> Result<Self, Failure> {
        if path.file_name().is_none() {
            return Err(cannot_write(path, "the output path has no filename"));
        }
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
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

fn replace(
    path: &Path,
    expected: Option<&[u8]>,
    parent: &Parent,
    original: Original,
    stage: ClaimedFile,
    at: &mut impl FnMut(Point),
) -> Result<Publication, Failure> {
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

fn claim_existing(path: &Path) -> std::io::Result<ClaimedFile> {
    let metadata = std::fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("{} changed kind", path.display()),
        ));
    }
    let identity = same_file::Handle::from_path(path)?;
    Ok(ClaimedFile {
        path: path.to_path_buf(),
        identity,
    })
}

fn claim_sibling(path: &Path, purpose: &str) -> std::io::Result<ClaimedFile> {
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
            Ok(file) => {
                let identity = same_file::Handle::from_file(file)?;
                return Ok(ClaimedFile {
                    path: candidate,
                    identity,
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "cannot reserve an output transaction filename",
    ))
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

fn with_cleanup(mut detail: Vec<String>, stage: ClaimedFile) -> Vec<String> {
    detail.extend(cleanup_files([stage]));
    detail
}

fn lock_error(error: std::fs::TryLockError) -> std::io::Error {
    match error {
        std::fs::TryLockError::WouldBlock => {
            std::io::Error::new(std::io::ErrorKind::WouldBlock, "the output file is busy")
        }
        std::fs::TryLockError::Error(error) => error,
    }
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

#[cfg(test)]
mod tests {
    use super::{Point, publish, publish_new, publish_new_with, publish_with};

    struct Scratch {
        root: std::path::PathBuf,
    }

    impl Scratch {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "wizzy-output-{name}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .expect("clock")
                    .as_nanos()
            ));
            std::fs::create_dir(&root).expect("scratch");
            Self { root }
        }

        fn path(&self, name: &str) -> std::path::PathBuf {
            self.root.join(name)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.root).expect("cleanup");
        }
    }

    #[test]
    fn a_new_output_never_clobbers_a_concurrent_file() {
        let scratch = Scratch::new("newcomer");
        let path = scratch.path("page.html");
        let error = publish_with(&path, b"generated", None, |point| {
            if point == Point::Staged {
                std::fs::write(&path, "keep me").expect("newcomer");
            }
        })
        .expect_err("the newcomer wins the name");

        assert_eq!(error.code(), "cannot-write");
        assert_eq!(std::fs::read_to_string(&path).expect("newcomer"), "keep me");
        assert_eq!(
            std::fs::read_dir(&scratch.root).expect("entries").count(),
            1
        );
    }

    #[test]
    fn a_new_only_output_refuses_every_occupied_path() {
        let scratch = Scratch::new("new-only-occupied");
        let file = scratch.path("file.wzb");
        let directory = scratch.path("directory.wzb");
        std::fs::write(&file, "keep me").expect("file");
        std::fs::create_dir(&directory).expect("directory");

        for path in [&file, &directory] {
            let error = publish_new(path, b"artifact").expect_err("occupied output");
            assert!(
                error.message().contains("already exists"),
                "{}",
                error.message()
            );
        }
        assert_eq!(std::fs::read_to_string(&file).expect("file"), "keep me");
        assert!(directory.is_dir());
    }

    #[test]
    fn new_only_cleanup_never_deletes_a_replacement_stage() {
        let scratch = Scratch::new("stage-cleanup-race");
        let path = scratch.path("artifact.wzb");
        let withdrawn = scratch.path("withdrawn-stage");
        let publication = publish_new_with(&path, b"artifact", |point| {
            if point == Point::Installed {
                let stage = std::fs::read_dir(&scratch.root)
                    .expect("entries")
                    .map(|entry| entry.expect("entry").path())
                    .find(|entry| {
                        entry
                            .file_name()
                            .expect("filename")
                            .to_string_lossy()
                            .starts_with(".wzi-output-")
                    })
                    .expect("stage");
                std::fs::rename(&stage, &withdrawn).expect("withdraw stage");
                std::fs::write(&stage, "newcomer").expect("replacement stage");
            }
        })
        .unwrap_or_else(|failure| panic!("{}", failure.message()));

        assert_eq!(std::fs::read(&path).expect("artifact"), b"artifact");
        assert_eq!(
            std::fs::read_to_string(
                std::fs::read_dir(&scratch.root)
                    .expect("entries")
                    .map(|entry| entry.expect("entry").path())
                    .find(|entry| {
                        entry
                            .file_name()
                            .expect("filename")
                            .to_string_lossy()
                            .starts_with(".wzi-output-")
                    })
                    .expect("replacement stage")
            )
            .expect("newcomer"),
            "newcomer"
        );
        assert_eq!(std::fs::read(&withdrawn).expect("withdrawn"), b"artifact");
        assert!(
            publication
                .warnings
                .iter()
                .any(|warning| warning.contains("changed identity"))
        );
    }

    #[test]
    fn an_existing_output_is_replaced_as_one_complete_file() {
        let scratch = Scratch::new("replace");
        let path = scratch.path("page.html");
        std::fs::write(&path, "before").expect("original");

        match publish(&path, b"after", Some(b"before")) {
            Ok(publication) => publication.report(),
            Err(failure) => panic!("{}", failure.message()),
        }

        assert_eq!(std::fs::read_to_string(&path).expect("output"), "after");
        assert_eq!(
            std::fs::read_dir(&scratch.root).expect("entries").count(),
            1
        );
    }

    #[test]
    fn an_identical_output_keeps_its_physical_file() {
        let scratch = Scratch::new("identical");
        let path = scratch.path("page.html");
        std::fs::write(&path, "same").expect("original");
        let before = same_file::Handle::from_path(&path).expect("original identity");

        match publish(&path, b"same", Some(b"same")) {
            Ok(publication) => publication.report(),
            Err(failure) => panic!("{}", failure.message()),
        }

        let after = same_file::Handle::from_path(&path).expect("result identity");
        assert_eq!(before, after);
        assert_eq!(
            std::fs::read_dir(&scratch.root).expect("entries").count(),
            1
        );
    }

    #[test]
    fn an_identical_original_replaced_after_claim_is_not_a_false_success() {
        let scratch = Scratch::new("identical-race");
        let path = scratch.path("page.html");
        let withdrawn = scratch.path("withdrawn");
        std::fs::write(&path, "same").expect("original");

        let error = publish_with(&path, b"same", Some(b"same"), |point| {
            if point == Point::OriginalClaimed {
                std::fs::rename(&path, &withdrawn).expect("withdraw original");
                std::fs::write(&path, "newcomer").expect("newcomer");
            }
        })
        .expect_err("the claimed path changed");

        assert_eq!(
            std::fs::read_to_string(&path).expect("newcomer"),
            "newcomer"
        );
        assert_eq!(
            std::fs::read_to_string(&withdrawn).expect("original"),
            "same"
        );
        assert!(error.message().contains("changed identity"));
    }

    #[cfg(unix)]
    #[test]
    fn replacement_preserves_the_existing_mode() {
        use std::os::unix::fs::PermissionsExt;

        let scratch = Scratch::new("mode");
        let path = scratch.path("page.html");
        std::fs::write(&path, "before").expect("original");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).expect("mode");

        match publish(&path, b"after", Some(b"before")) {
            Ok(publication) => publication.report(),
            Err(failure) => panic!("{}", failure.message()),
        }

        assert_eq!(
            std::fs::metadata(&path)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777,
            0o640
        );
    }

    #[test]
    fn a_stale_output_is_refused_before_any_path_moves() {
        let scratch = Scratch::new("stale");
        let path = scratch.path("page.html");
        std::fs::write(&path, "newer").expect("newer output");

        let error = publish(&path, b"generated", Some(b"older"))
            .expect_err("stale input must not be replaced");

        assert_eq!(error.code(), "stale-output");
        assert_eq!(std::fs::read_to_string(&path).expect("output"), "newer");
        assert_eq!(
            std::fs::read_dir(&scratch.root).expect("entries").count(),
            1
        );
    }

    #[test]
    fn a_read_only_output_is_refused_without_changing_it() {
        let scratch = Scratch::new("read-only");
        let path = scratch.path("page.html");
        std::fs::write(&path, "keep me").expect("original");
        let permissions = std::fs::metadata(&path).expect("metadata").permissions();
        let mut read_only = permissions.clone();
        read_only.set_readonly(true);
        std::fs::set_permissions(&path, read_only).expect("read-only");

        let error = publish(&path, b"generated", None).expect_err("read-only output");

        assert_eq!(error.code(), "cannot-write");
        assert!(error.message().contains("read-only"), "{}", error.message());
        assert_eq!(std::fs::read_to_string(&path).expect("output"), "keep me");
        std::fs::set_permissions(&path, permissions).expect("writable cleanup");
    }

    #[test]
    fn a_locked_output_is_refused_without_changing_it() {
        let scratch = Scratch::new("locked");
        let path = scratch.path("page.html");
        std::fs::write(&path, "keep me").expect("original");
        let held = std::fs::File::open(&path).expect("output handle");
        held.try_lock().expect("output lock");

        let error = publish(&path, b"generated", None).expect_err("locked output");

        assert_eq!(error.code(), "cannot-write");
        assert!(error.message().contains("busy"), "{}", error.message());
        drop(held);
        assert_eq!(std::fs::read_to_string(&path).expect("output"), "keep me");
    }

    #[test]
    fn a_replacement_at_the_withdraw_boundary_is_preserved() {
        let scratch = Scratch::new("boundary");
        let path = scratch.path("page.html");
        let withdrawn = scratch.path("withdrawn");
        std::fs::write(&path, "before").expect("original");
        let error = publish_with(&path, b"generated", Some(b"before"), |point| {
            if point == Point::BeforeWithdraw {
                std::fs::rename(&path, &withdrawn).expect("withdraw original");
                std::fs::write(&path, "newcomer").expect("newcomer");
            }
        })
        .expect_err("the replacement invalidates the publication");

        assert_eq!(error.code(), "cannot-write");
        assert_eq!(
            std::fs::read_to_string(&path).expect("newcomer"),
            "newcomer"
        );
        assert_eq!(
            std::fs::read_to_string(&withdrawn).expect("original"),
            "before"
        );
    }

    #[test]
    fn a_replacement_in_the_unlocked_move_window_is_restored() {
        let scratch = Scratch::new("move-boundary");
        let path = scratch.path("page.html");
        let withdrawn = scratch.path("withdrawn");
        std::fs::write(&path, "before").expect("original");
        let error = publish_with(&path, b"generated", Some(b"before"), |point| {
            if point == Point::BeforeMove {
                std::fs::rename(&path, &withdrawn).expect("withdraw original");
                std::fs::write(&path, "newcomer").expect("newcomer");
            }
        })
        .expect_err("the replacement invalidates the publication");

        assert_eq!(error.code(), "cannot-write");
        assert_eq!(
            std::fs::read_to_string(&path).expect("newcomer"),
            "newcomer"
        );
        assert_eq!(
            std::fs::read_to_string(&withdrawn).expect("original"),
            "before"
        );
        assert_eq!(
            std::fs::read_dir(&scratch.root).expect("entries").count(),
            2
        );
    }

    #[test]
    fn a_newcomer_after_withdrawal_keeps_the_name_and_the_original_stays_reachable() {
        let scratch = Scratch::new("withdrawn-newcomer");
        let path = scratch.path("page.html");
        std::fs::write(&path, "before").expect("original");
        let error = publish_with(&path, b"generated", Some(b"before"), |point| {
            if point == Point::Withdrawn {
                std::fs::write(&path, "newcomer").expect("newcomer");
            }
        })
        .expect_err("the newcomer blocks installation");

        assert_eq!(
            std::fs::read_to_string(&path).expect("newcomer"),
            "newcomer"
        );
        let retained = std::fs::read_dir(&scratch.root)
            .expect("entries")
            .map(|entry| entry.expect("entry").path())
            .find(|entry| entry != &path)
            .expect("retained original");
        assert_eq!(
            std::fs::read_to_string(&retained).expect("original"),
            "before"
        );
        assert!(error.message().contains(&retained.display().to_string()));
    }

    #[test]
    fn a_replacement_after_installation_preserves_every_version() {
        let scratch = Scratch::new("installed-race");
        let path = scratch.path("page.html");
        let published = scratch.path("published");
        std::fs::write(&path, "before").expect("original");
        let error = publish_with(&path, b"generated", Some(b"before"), |point| {
            if point == Point::Installed {
                std::fs::rename(&path, &published).expect("withdraw publication");
                std::fs::write(&path, "newcomer").expect("newcomer");
            }
        })
        .expect_err("the installed identity changed");

        assert_eq!(
            std::fs::read_to_string(&path).expect("newcomer"),
            "newcomer"
        );
        assert_eq!(
            std::fs::read_to_string(&published).expect("publication"),
            "generated"
        );
        let retained = std::fs::read_dir(&scratch.root)
            .expect("entries")
            .map(|entry| entry.expect("entry").path())
            .find(|entry| entry != &path && entry != &published)
            .expect("retained original");
        assert_eq!(
            std::fs::read_to_string(&retained).expect("original"),
            "before"
        );
        assert!(error.message().contains(&retained.display().to_string()));
    }

    #[cfg(unix)]
    #[test]
    fn an_output_link_is_refused_without_touching_its_target() {
        use std::os::unix::fs::symlink;

        let scratch = Scratch::new("symlink");
        let target = scratch.path("target.html");
        let path = scratch.path("page.html");
        std::fs::write(&target, "keep me").expect("target");
        symlink(&target, &path).expect("link");

        let error = publish(&path, b"generated", None).expect_err("links are not outputs");

        assert_eq!(error.code(), "cannot-write");
        assert!(error.message().contains("symbolic link"));
        assert_eq!(std::fs::read_to_string(&target).expect("target"), "keep me");
        assert!(
            std::fs::symlink_metadata(&path)
                .expect("link")
                .file_type()
                .is_symlink()
        );
    }
}
