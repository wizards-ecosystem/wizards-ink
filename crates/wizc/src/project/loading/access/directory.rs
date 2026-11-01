#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
mod unix;
#[cfg(all(
    unix,
    not(any(target_os = "android", target_os = "linux", target_os = "macos"))
))]
mod unsupported;
#[cfg(windows)]
mod windows;

pub(super) use platform::for_each_path;
pub(in crate::project) use platform::{
    canonical_file_path, file_is_regular, for_each_discovery_entry, inspect_path,
    inspect_path_follow, open_directory_follow, open_directory_nofollow, open_file_follow,
    open_file_nofollow,
};

use std::path::PathBuf;

use crate::compiler_control::CompilerError;

#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
use unix as platform;
#[cfg(all(
    unix,
    not(any(target_os = "android", target_os = "linux", target_os = "macos"))
))]
use unsupported as platform;
#[cfg(windows)]
use windows as platform;

#[derive(Debug)]
pub(in crate::project) enum DiscoveryEntry {
    Directory(PathBuf),
    Source(PathBuf),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::project) enum PathKind {
    Directory,
    Regular,
    Symlink,
    Other,
}

#[derive(Debug)]
pub(in crate::project) enum EntryError {
    Compiler(CompilerError),
    Io(std::io::Error),
}

impl From<CompilerError> for EntryError {
    fn from(error: CompilerError) -> Self {
        Self::Compiler(error)
    }
}

impl From<std::io::Error> for EntryError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

#[cfg(not(any(unix, windows)))]
compile_error!("source directory access requires a Unix or Windows target");
