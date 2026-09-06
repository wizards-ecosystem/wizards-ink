use std::path::{Path, PathBuf};

use super::{Failure, open_parent_directory};

pub(super) fn project(root: &Path, name: &str) -> Result<(), Failure> {
    project_with(root, name, |_| {})
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Point {
    RootClaimed,
    DirectoriesClaimed,
    ManifestWritten,
}

fn project_with(root: &Path, name: &str, mut at: impl FnMut(Point)) -> Result<(), Failure> {
    let mut scaffold = match Scaffold::claim(root) {
        Ok(scaffold) => scaffold,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(Failure::Message {
                code: "already-exists",
                message: format!("`{name}` already exists"),
            });
        }
        Err(error) => return Err(failure(name, error, Vec::new())),
    };
    at(Point::RootClaimed);

    let manifest = format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n");
    let main = "fn main() uses io {\n    print(\"Hello, Wizzy!\")\n}\n";
    let test = "test \"it works\" {\n    assert 2 + 2 == 4\n}\n";
    let agents = "# Wizzy project\n\n\
<!-- wzi-project-instructions: 1 -->\n\n\
Read `wzi.toml` and run `wzi --version` before changing code. When the manifest pins a\n\
toolchain, use its matching machine-documentation index at\n\
`https://wizzylang.org/versions/<toolchain-semver>/llms.txt`; otherwise use\n\
`https://wizzylang.org/llms.txt`. Verify the language level in the snapshot metadata.\n\n\
- Treat compiler diagnostics and queries as the authority on Wizzy.\n\
- Run `wzi fmt --check`, `wzi check --deny-warnings`, and `wzi test`.\n\
- Inspect `wzi capabilities` before execution. Never broaden authority without explicit\n\
  user approval.\n\
- Keep changes inside this project unless the user explicitly expands the scope.\n";
    let claude = "@AGENTS.md\n";
    let result = scaffold
        .verify_root()
        .and_then(|()| scaffold.directory(root.join("src")))
        .and_then(|()| scaffold.directory(root.join("tests")));
    if result.is_ok() {
        at(Point::DirectoriesClaimed);
    }
    let result = result
        .and_then(|()| scaffold.verify_all())
        .and_then(|()| scaffold.file(root.join("wzi.toml"), manifest.as_bytes()));
    if result.is_ok() {
        at(Point::ManifestWritten);
    }
    let result = result
        .and_then(|()| scaffold.file(root.join("src/main.wzi"), main.as_bytes()))
        .and_then(|()| scaffold.file(root.join("tests/main_test.wzi"), test.as_bytes()))
        .and_then(|()| scaffold.file(root.join("AGENTS.md"), agents.as_bytes()))
        .and_then(|()| scaffold.file(root.join("CLAUDE.md"), claude.as_bytes()))
        .and_then(|()| scaffold.sync());

    match result {
        Ok(()) => {
            scaffold.commit();
            Ok(())
        }
        Err(error) => {
            let cleanup = scaffold.abandon();
            Err(failure(name, error, cleanup))
        }
    }
}

fn failure(name: &str, error: std::io::Error, cleanup: Vec<String>) -> Failure {
    let cleanup = if cleanup.is_empty() {
        "the incomplete scaffold was removed".to_string()
    } else {
        format!(
            "cleanup retained unverified or nonempty paths: {}",
            cleanup.join("; ")
        )
    };
    Failure::Message {
        code: "cannot-write",
        message: format!("could not scaffold {name}: {error}; {cleanup}"),
    }
}

struct ClaimedPath {
    path: PathBuf,
    identity: same_file::Handle,
}

struct ClaimedFile {
    claimed: ClaimedPath,
    contents: Vec<u8>,
}

struct Scaffold {
    root: Option<ClaimedPath>,
    directories: Vec<ClaimedPath>,
    files: Vec<ClaimedFile>,
    committed: bool,
}

impl Scaffold {
    fn claim(root: &Path) -> std::io::Result<Self> {
        std::fs::create_dir(root)?;
        let identity = match same_file::Handle::from_path(root) {
            Ok(identity) => identity,
            Err(error) => {
                let _ = std::fs::remove_dir(root);
                return Err(error);
            }
        };
        Ok(Self {
            root: Some(ClaimedPath {
                path: root.to_path_buf(),
                identity,
            }),
            directories: Vec::new(),
            files: Vec::new(),
            committed: false,
        })
    }

    fn directory(&mut self, path: PathBuf) -> std::io::Result<()> {
        self.verify_all()?;
        std::fs::create_dir(&path)?;
        let identity = same_file::Handle::from_path(&path)?;
        self.directories.push(ClaimedPath { path, identity });
        Ok(())
    }

    fn file(&mut self, path: PathBuf, bytes: &[u8]) -> std::io::Result<()> {
        use std::io::Write;

        self.verify_all()?;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)?;
        let identity = same_file::Handle::from_file(file)?;
        self.files.push(ClaimedFile {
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
        let root = &self.root.as_ref().expect("a live scaffold has a root").path;
        sync_directory(root)?;
        sync_directory(containing_directory(root))
    }

    fn commit(&mut self) {
        self.committed = true;
    }

    fn verify_root(&self) -> std::io::Result<()> {
        let root = self.root.as_ref().expect("a live scaffold has a root");
        verify_claimed(root, "project root", true)
    }

    fn verify_all(&self) -> std::io::Result<()> {
        self.verify_root()?;
        for directory in &self.directories {
            verify_claimed(directory, "project directory", true)?;
        }
        for file in &self.files {
            verify_claimed(&file.claimed, "project file", false)?;
            verify_contents(file)?;
        }
        Ok(())
    }

    fn abandon(&mut self) -> Vec<String> {
        let mut failures = Vec::new();
        while let Some(file) = self.files.pop() {
            remove_claimed(file.claimed, false, &mut failures);
        }
        while let Some(directory) = self.directories.pop() {
            remove_claimed(directory, true, &mut failures);
        }
        if let Some(root) = self.root.take() {
            remove_claimed(root, true, &mut failures);
        }
        self.committed = true;
        failures
    }
}

impl Drop for Scaffold {
    fn drop(&mut self) {
        if !self.committed {
            let _ = self.abandon();
        }
    }
}

fn remove_claimed(claimed: ClaimedPath, directory: bool, failures: &mut Vec<String>) {
    let metadata = match std::fs::symlink_metadata(&claimed.path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            failures.push(format!("{}: {error}", claimed.path.display()));
            return;
        }
    };
    if metadata.file_type().is_symlink() || metadata.is_dir() != directory {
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
                failures.push(format!("{}: {error}", claimed.path.display()));
            }
        }
        Ok(_) => failures.push(format!("{} changed identity", claimed.path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => failures.push(format!("{}: {error}", claimed.path.display())),
    }
}

fn verify_claimed(claimed: &ClaimedPath, kind: &str, directory: bool) -> std::io::Result<()> {
    let metadata = std::fs::symlink_metadata(&claimed.path)?;
    if metadata.file_type().is_symlink() || metadata.is_dir() != directory {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!(
                "{kind} {} changed kind while it was being scaffolded",
                claimed.path.display()
            ),
        ));
    }
    let current = same_file::Handle::from_path(&claimed.path)?;
    if current == claimed.identity {
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!(
                "{kind} {} changed identity while it was being scaffolded",
                claimed.path.display()
            ),
        ))
    }
}

fn verify_contents(file: &ClaimedFile) -> std::io::Result<()> {
    use std::io::{Read, Seek};

    let mut current = file.claimed.identity.as_file();
    current.seek(std::io::SeekFrom::Start(0))?;
    let mut contents = vec![0; file.contents.len()];
    let matches = current.read_exact(&mut contents).is_ok()
        && contents == file.contents
        && current.read(&mut [0]).is_ok_and(|read| read == 0);
    current.seek(std::io::SeekFrom::Start(0))?;
    if matches {
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "project file {} changed contents while it was being scaffolded",
                file.claimed.path.display()
            ),
        ))
    }
}

fn sync_directory(path: &Path) -> std::io::Result<()> {
    if let Some(directory) = open_parent_directory(path)? {
        directory.sync_all()?;
    }
    Ok(())
}

fn containing_directory(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

#[cfg(test)]
mod tests {
    use super::{Point, containing_directory, project, project_with};

    #[test]
    fn a_relative_project_is_synchronized_through_the_working_directory() {
        assert_eq!(
            containing_directory(std::path::Path::new("relative_project")),
            std::path::Path::new(".")
        );
    }

    #[test]
    fn racing_scaffolds_publish_one_complete_project() {
        let unique = format!(
            "wizzy-new-race-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let parent = std::env::temp_dir().join(unique);
        std::fs::create_dir(&parent).expect("scratch");
        let root = parent.join("race_project");
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
        let run = |root: std::path::PathBuf, barrier: std::sync::Arc<std::sync::Barrier>| {
            std::thread::spawn(move || {
                barrier.wait();
                project(&root, "race_project")
            })
        };
        let first = run(root.clone(), barrier.clone());
        let second = run(root.clone(), barrier.clone());
        barrier.wait();
        let outcomes = [
            first.join().expect("first creator"),
            second.join().expect("second creator"),
        ];

        assert_eq!(outcomes.iter().filter(|result| result.is_ok()).count(), 1);
        let failure = outcomes
            .iter()
            .find_map(|result| result.as_ref().err())
            .expect("one creator loses the exclusive claim");
        assert_eq!(failure.code(), "already-exists");
        assert_eq!(
            std::fs::read_to_string(root.join("wzi.toml")).expect("manifest"),
            "[package]\nname = \"race_project\"\nversion = \"0.1.0\"\n"
        );
        assert!(root.join("src/main.wzi").is_file());
        assert!(root.join("tests/main_test.wzi").is_file());
        assert!(root.join("AGENTS.md").is_file());
        assert_eq!(
            std::fs::read_to_string(root.join("CLAUDE.md")).expect("Claude import"),
            "@AGENTS.md\n"
        );
        std::fs::remove_dir_all(&parent).expect("cleanup");
    }

    #[test]
    fn failed_cleanup_preserves_a_concurrent_newcomer() {
        let unique = format!(
            "wizzy-new-cleanup-race-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let parent = std::env::temp_dir().join(unique);
        std::fs::create_dir(&parent).expect("scratch");
        let root = parent.join("kept_project");
        let newcomer = root.join("tests/sentinel");
        let error = project_with(&root, "kept_project", |point| {
            if point == Point::RootClaimed {
                std::fs::create_dir(root.join("tests")).expect("racing directory");
                std::fs::write(&newcomer, "keep me").expect("racing file");
            }
        })
        .expect_err("the occupied project member must fail");

        assert_eq!(error.code(), "cannot-write");
        assert!(
            error.message().contains("cleanup retained"),
            "{}",
            error.message()
        );
        assert_eq!(
            std::fs::read_to_string(&newcomer).expect("newcomer"),
            "keep me"
        );
        assert!(!root.join("src").exists());
        assert!(!root.join("wzi.toml").exists());
        std::fs::remove_dir_all(&parent).expect("cleanup");
    }

    #[test]
    fn a_replaced_project_root_is_never_populated_or_removed() {
        let unique = format!(
            "wizzy-new-root-race-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let parent = std::env::temp_dir().join(unique);
        std::fs::create_dir(&parent).expect("scratch");
        let root = parent.join("raced_project");
        let withdrawn = parent.join("withdrawn");
        let newcomer = root.join("sentinel");
        let error = project_with(&root, "raced_project", |point| {
            if point == Point::RootClaimed {
                std::fs::rename(&root, &withdrawn).expect("withdraw claimed root");
                std::fs::create_dir(&root).expect("replacement root");
                std::fs::write(&newcomer, "keep me").expect("replacement contents");
            }
        })
        .expect_err("a replaced root must fail");

        assert_eq!(error.code(), "cannot-write");
        assert!(
            error.message().contains("changed identity"),
            "{}",
            error.message()
        );
        assert_eq!(
            std::fs::read_to_string(&newcomer).expect("newcomer"),
            "keep me"
        );
        assert!(withdrawn.is_dir());
        assert!(!root.join("src").exists());
        assert!(!root.join("wzi.toml").exists());
        std::fs::remove_dir_all(&parent).expect("cleanup");
    }

    #[test]
    fn a_replaced_source_directory_is_never_populated_or_removed() {
        let unique = format!(
            "wizzy-new-directory-race-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let parent = std::env::temp_dir().join(unique);
        std::fs::create_dir(&parent).expect("scratch");
        let root = parent.join("raced_project");
        let source = root.join("src");
        let withdrawn = root.join("withdrawn-src");
        let newcomer = source.join("sentinel");
        let error = project_with(&root, "raced_project", |point| {
            if point == Point::DirectoriesClaimed {
                std::fs::rename(&source, &withdrawn).expect("withdraw source directory");
                std::fs::create_dir(&source).expect("replacement source directory");
                std::fs::write(&newcomer, "keep me").expect("replacement contents");
            }
        })
        .expect_err("a replaced source directory must fail");

        assert_eq!(error.code(), "cannot-write");
        assert!(
            error.message().contains("changed identity"),
            "{}",
            error.message()
        );
        assert_eq!(
            std::fs::read_to_string(&newcomer).expect("newcomer"),
            "keep me"
        );
        assert!(withdrawn.is_dir());
        assert!(!root.join("wzi.toml").exists());
        assert!(!source.join("main.wzi").exists());
        std::fs::remove_dir_all(&parent).expect("cleanup");
    }

    #[test]
    fn a_replaced_project_file_is_never_accepted_or_removed() {
        let unique = format!(
            "wizzy-new-file-race-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let parent = std::env::temp_dir().join(unique);
        std::fs::create_dir(&parent).expect("scratch");
        let root = parent.join("raced_project");
        let manifest = root.join("wzi.toml");
        let withdrawn = root.join("withdrawn-manifest");
        let error = project_with(&root, "raced_project", |point| {
            if point == Point::ManifestWritten {
                std::fs::rename(&manifest, &withdrawn).expect("withdraw manifest");
                std::fs::write(&manifest, "keep me").expect("replacement manifest");
            }
        })
        .expect_err("a replaced project file must fail");

        assert_eq!(error.code(), "cannot-write");
        assert!(
            error.message().contains("changed identity"),
            "{}",
            error.message()
        );
        assert_eq!(
            std::fs::read_to_string(&manifest).expect("newcomer"),
            "keep me"
        );
        assert_eq!(
            std::fs::read_to_string(&withdrawn).expect("original manifest"),
            "[package]\nname = \"raced_project\"\nversion = \"0.1.0\"\n"
        );
        assert!(!root.join("src/main.wzi").exists());
        std::fs::remove_dir_all(&parent).expect("cleanup");
    }

    #[cfg(unix)]
    #[test]
    fn an_existing_dangling_root_link_is_never_followed_or_removed() {
        use std::os::unix::fs::symlink;

        let unique = format!(
            "wizzy-new-root-link-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let parent = std::env::temp_dir().join(unique);
        std::fs::create_dir(&parent).expect("scratch");
        let root = parent.join("linked_project");
        symlink(parent.join("missing-target"), &root).expect("dangling root link");

        let error = project(&root, "linked_project").expect_err("the root name is occupied");
        assert_eq!(error.code(), "already-exists");
        assert!(
            std::fs::symlink_metadata(&root)
                .expect("root link")
                .file_type()
                .is_symlink()
        );
        assert!(!parent.join("missing-target").exists());
        std::fs::remove_dir_all(&parent).expect("cleanup");
    }

    #[cfg(unix)]
    #[test]
    fn a_directory_replaced_by_a_link_to_itself_is_refused_and_retained() {
        use std::os::unix::fs::symlink;

        let unique = format!(
            "wizzy-new-directory-link-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let parent = std::env::temp_dir().join(unique);
        std::fs::create_dir(&parent).expect("scratch");
        let root = parent.join("linked_project");
        let source = root.join("src");
        let withdrawn = root.join("withdrawn-src");
        let error = project_with(&root, "linked_project", |point| {
            if point == Point::DirectoriesClaimed {
                std::fs::rename(&source, &withdrawn).expect("withdraw source directory");
                symlink(&withdrawn, &source).expect("replacement directory link");
            }
        })
        .expect_err("a linked source directory must fail");

        assert_eq!(error.code(), "cannot-write");
        assert!(
            error.message().contains("changed kind"),
            "{}",
            error.message()
        );
        assert!(
            std::fs::symlink_metadata(&source)
                .expect("source link")
                .file_type()
                .is_symlink()
        );
        assert!(withdrawn.is_dir());
        assert!(!withdrawn.join("main.wzi").exists());
        std::fs::remove_dir_all(&parent).expect("cleanup");
    }
}
