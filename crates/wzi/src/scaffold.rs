use std::path::{Path, PathBuf};
use std::process::ExitCode;

use super::{Failure, Format, fail, open_parent_directory};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Point {
    RootClaimed,
    DirectoriesClaimed,
    SourceWritten,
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

pub(super) fn new_project(name: &str) -> ExitCode {
    if let Err(failure) = project_name(name) {
        return fail(Format::Human, failure);
    }
    let root = PathBuf::from(name);
    match project(&root, name) {
        Ok(()) => {
            println!("created {name}/");
            ExitCode::SUCCESS
        }
        Err(failure) => fail(Format::Human, failure),
    }
}

pub(super) fn project(root: &Path, name: &str) -> Result<(), Failure> {
    project_with(root, name, |_| {})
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

// The name is both a directory and an identifier, so it is checked before anything is written.
fn project_name(name: &str) -> Result<(), Failure> {
    let refuse = |why: &str| {
        Err(Failure::Message {
            code: "bad-project-name",
            message: format!(
                "`{name}` is not a project name: {why}. A project name is a Wizzy \
                 identifier: a letter, then letters, digits or `_`."
            ),
        })
    };
    let mut chars = name.chars();
    match chars.next() {
        None => refuse("it is empty"),
        Some(first) if !first.is_ascii_alphabetic() => refuse("it must start with a letter"),
        Some(_) if !chars.all(|letter| letter.is_ascii_alphanumeric() || letter == '_') => {
            refuse("it may only contain letters, digits and `_`")
        }
        Some(_) if wizc::syntax::token::keyword(name).is_some() => refuse("it is a Wizzy keyword"),
        Some(_) => Ok(()),
    }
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

    let main = "fn main() uses io {\n    print(\"Hello, Wizzy!\")\n}\n";
    let test = "test \"it works\" {\n    assert 2 + 2 == 4\n}\n";
    let agents = "# Wizzy project\n\n\
<!-- wzi-project-instructions: 1 -->\n\n\
Run `wzi --version` before changing code and use the machine-documentation index for that\n\
toolchain at `https://wizzylang.org/versions/<toolchain-semver>/llms.txt`; use\n\
`https://wizzylang.org/llms.txt` only when no released toolchain matches. Verify the\n\
language level in the snapshot metadata.\n\n\
- Treat compiler diagnostics and queries as the authority on Wizzy.\n\
- Run `wzi fmt --check`, `wzi check --deny-warnings`, and `wzi test`.\n\
- Inspect `wzi capabilities` before execution. Never broaden authority without explicit\n\
  user approval.\n\
- Keep changes inside this project unless the user explicitly expands the scope.\n";
    let claude = "@AGENTS.md\n";
    let progress = scaffold
        .verify_root()
        .and_then(|()| scaffold.directory(root.join("src")))
        .and_then(|()| scaffold.directory(root.join("tests")));
    if progress.is_ok() {
        at(Point::DirectoriesClaimed);
    }
    let progress = progress
        .and_then(|()| scaffold.verify_all())
        .and_then(|()| scaffold.file(root.join("src/main.wzi"), main.as_bytes()));
    if progress.is_ok() {
        at(Point::SourceWritten);
    }
    let progress = progress
        .and_then(|()| scaffold.file(root.join("tests/main_test.wzi"), test.as_bytes()))
        .and_then(|()| scaffold.file(root.join("AGENTS.md"), agents.as_bytes()))
        .and_then(|()| scaffold.file(root.join("CLAUDE.md"), claude.as_bytes()))
        .and_then(|()| scaffold.sync());

    match progress {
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

#[cfg(test)]
mod tests;
