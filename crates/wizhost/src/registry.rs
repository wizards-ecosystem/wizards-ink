//! A directory registry's writer: its lock, its artifacts and the index files a frontend emits.

use std::io::{ErrorKind, Write as _};
use std::path::Path;
use std::time::Duration;

use cap_std::ambient_authority;
use cap_std::fs::{Dir, OpenOptions};

use crate::Refusal;
use crate::trees::{cannot_write, place_tree, unreadable, write_atomic};

pub const REGISTRY_FILE: &str = "registry.toml";
pub const VERSIONS_FILE: &str = "versions.toml";
pub const OWNERS_FILE: &str = "owners.toml";
const LOCK_ATTEMPTS: u32 = 100;
const LOCK_WAIT: Duration = Duration::from_millis(10);
const LOCK_NAME: &str = "registry.lock";
const DENIED_AS_PENDING: u32 = 10;

/// Exclusive right to change the registry until it is released or dropped.
#[derive(Debug)]
pub struct RegistryLock<'registry> {
    dir: &'registry Dir,
    label: &'registry str,
    held: bool,
}

impl<'registry> RegistryLock<'registry> {
    pub fn take<E: From<Refusal>>(
        work: &impl Fn(u64) -> Result<(), E>,
        dir: &'registry Dir,
        label: &'registry str,
    ) -> Result<Self, E> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        let mut denied = 0;
        for _ in 0..LOCK_ATTEMPTS {
            work(0)?;
            match dir.open_with(LOCK_NAME, &options) {
                Ok(mut file) => {
                    let started = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |elapsed| elapsed.as_secs());
                    let held = Self {
                        dir,
                        label,
                        held: true,
                    };
                    let written = file.write_all(
                        format!("pid {} started {started}\n", std::process::id()).as_bytes(),
                    );
                    drop(file);
                    written.map_err(|error| cannot_write(label, &error))?;
                    return Ok(held);
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                    denied = 0;
                    std::thread::sleep(LOCK_WAIT);
                }
                // Windows reports a lock being removed as access denied; a denial that outlasts the
                // removal while no lock is listed is the directory's own.
                Err(error) if cfg!(windows) && error.kind() == ErrorKind::PermissionDenied => {
                    denied += 1;
                    if denied >= DENIED_AS_PENDING && !dir.exists(LOCK_NAME) {
                        return Err(cannot_write(label, &error).into());
                    }
                    std::thread::sleep(LOCK_WAIT);
                }
                Err(error) => return Err(cannot_write(label, &error).into()),
            }
        }
        let holder = dir.read_to_string(LOCK_NAME).map_or_else(
            |_| "an unknown writer".to_string(),
            |text| text.trim().to_string(),
        );
        Err(Refusal::new(
            "registry-busy",
            label,
            format_args!(
                "`{LOCK_NAME}` is held by another publish or yank ({holder}): remove it if none is running"
            ),
        )
        .into())
    }

    pub fn place<E: From<Refusal>>(
        &self,
        work: &impl Fn(u64) -> Result<(), E>,
        tree: &str,
        files: &[(String, Vec<u8>)],
    ) -> Result<(), E> {
        let artifacts = self
            .dir
            .create_dir_all("artifacts")
            .and_then(|()| self.dir.open_dir("artifacts"))
            .map_err(|error| cannot_write(self.label, &error))?;
        place_tree(work, &artifacts, tree, self.label, files)
    }

    pub fn write_index(&self, package: &str, file: &str, content: &[u8]) -> Result<(), Refusal> {
        let directory = format!("index/{package}");
        let created = !self.dir.is_dir(&directory);
        let written = self
            .dir
            .create_dir_all(&directory)
            .and_then(|()| write_atomic(self.dir, &format!("{directory}/{file}"), content));
        if written.is_err() && created {
            let _ = self.dir.remove_dir(&directory);
        }
        written.map_err(|error| cannot_write(self.label, &error))
    }

    pub fn release(mut self) -> Result<(), Refusal> {
        self.unlock()
            .map_err(|error| cannot_write(self.label, &error))
    }

    fn unlock(&mut self) -> std::io::Result<()> {
        if !self.held {
            return Ok(());
        }
        let mut last = Ok(());
        for _ in 0..10 {
            match self.dir.remove_file(LOCK_NAME) {
                Ok(()) => last = Ok(()),
                Err(error) if error.kind() == ErrorKind::NotFound => last = Ok(()),
                Err(error) => {
                    last = Err(error);
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
            }
            break;
        }
        self.held = last.is_err();
        last
    }
}

impl Drop for RegistryLock<'_> {
    fn drop(&mut self) {
        let _ = self.unlock();
    }
}

/// Writes `definition` as the registry's own file where `path` is absent or empty.
pub fn create_if_empty(path: &Path, definition: &[u8]) -> Result<(), Refusal> {
    let empty = match std::fs::read_dir(path) {
        Ok(mut entries) => entries.all(|entry| {
            entry.is_ok_and(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(&format!("{REGISTRY_FILE}.partial"))
            })
        }),
        Err(error) => error.kind() == ErrorKind::NotFound,
    };
    if !empty {
        return Ok(());
    }
    let label = path.display().to_string();
    Dir::create_ambient_dir_all(path, ambient_authority())
        .map_err(|error| cannot_write(&label, &error))?;
    let dir = Dir::open_ambient_dir(path, ambient_authority())
        .map_err(|error| unreadable(path, &error))?;
    write_atomic(&dir, REGISTRY_FILE, definition).map_err(|error| cannot_write(&label, &error))
}
