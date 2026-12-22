//! What a launch may load: the native libraries and component artifacts the lock holds ([ADR-0195], [ADR-0196]).

use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};

pub type Digest32 = [u8; 32];

/// Where libraries and artifacts are read from and the digest each must have, which a launcher takes from the lock.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Sources {
    pub root: PathBuf,
    pub components: Vec<LockedComponent>,
    pub libraries: Vec<LockedLibrary>,
}

/// A component artifact as the lock holds it: the package that declares it (empty for the root project) and its major version, the file to read and the digest it must have.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LockedComponent {
    pub package: String,
    pub major: u32,
    pub artifact: String,
    pub sha256: Digest32,
    pub path: PathBuf,
}

/// A native library as the lock holds it for one target: the file to open and the digest it must have.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LockedLibrary {
    pub library: String,
    pub triple: String,
    pub sha256: Digest32,
    pub path: PathBuf,
}

impl Sources {
    /// The artifact of the package a module label names: `name`, or `name@major` when two majors are reached.
    pub fn component(&self, label: &str, artifact: &str) -> Option<&LockedComponent> {
        let (name, major) = match label.split_once('@') {
            Some((name, major)) => (name, major.parse::<u32>().ok()),
            None => (label, None),
        };
        self.components.iter().find(|held| {
            held.package == name
                && held.artifact == artifact
                && major.is_none_or(|major| held.major == major)
        })
    }

    /// Open a lock entry through the granted directory. A path containing a
    /// symlink must remain beneath that directory at the time of the read.
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn open_artifact(&self, relative: &Path) -> std::io::Result<std::fs::File> {
        if self.confined(relative).is_none() {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        cap_std::fs::Dir::open_ambient_dir(&self.root, cap_std::ambient_authority())?
            .open(relative)
            .map(cap_std::fs::File::into_std)
    }

    #[cfg(not(target_family = "wasm"))]
    pub fn read_component(&self, relative: &Path) -> std::io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut self.open_artifact(relative)?, &mut bytes)?;
        Ok(bytes)
    }

    /// `relative` under the root, or `None` when it would leave it.
    pub fn confined(&self, relative: &Path) -> Option<PathBuf> {
        relative
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
            .then(|| self.root.join(relative))
    }
}

/// The digest `text` writes as 64 lowercase hex digits.
pub fn digest(text: &str) -> Option<Digest32> {
    if !crate::package::is_digest(text) {
        return None;
    }
    let mut bytes = [0; 32];
    for (at, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * at..2 * at + 2], 16).ok()?;
    }
    Some(bytes)
}

pub fn hex(digest: &Digest32) -> String {
    digest
        .iter()
        .fold(String::with_capacity(64), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        })
}
