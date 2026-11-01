use std::path::{Path, PathBuf};

use cap_std::fs::Dir;

use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::project::loading::LoadFailureMode;
use crate::project::loading::access::InvalidSource;

use super::{DiscoveryEntry, EntryError, PathKind};

pub(in crate::project) fn inspect_path(
    request: &CompilerRequest,
    _path: &Path,
) -> Result<PathKind, EntryError> {
    request.poll()?;
    Err(EntryError::Io(std::io::ErrorKind::Unsupported.into()))
}

pub(in crate::project) fn inspect_path_follow(
    request: &CompilerRequest,
    _path: &Path,
) -> Result<PathKind, EntryError> {
    request.poll()?;
    Err(EntryError::Io(std::io::ErrorKind::Unsupported.into()))
}

pub(in crate::project) fn open_directory_nofollow(
    request: &CompilerRequest,
    _path: &Path,
) -> Result<cap_std::fs::Dir, EntryError> {
    request.poll()?;
    Err(EntryError::Io(std::io::ErrorKind::Unsupported.into()))
}

pub(in crate::project) fn open_directory_follow(
    request: &CompilerRequest,
    _path: &Path,
) -> Result<cap_std::fs::Dir, EntryError> {
    request.poll()?;
    Err(EntryError::Io(std::io::ErrorKind::Unsupported.into()))
}

pub(in crate::project) fn open_file_follow(
    request: &CompilerRequest,
    _path: &Path,
) -> Result<cap_std::fs::File, EntryError> {
    request.poll()?;
    Err(EntryError::Io(std::io::ErrorKind::Unsupported.into()))
}

pub(in crate::project) fn open_file_nofollow(
    request: &CompilerRequest,
    _path: &Path,
) -> Result<cap_std::fs::File, EntryError> {
    request.poll()?;
    Err(EntryError::Io(std::io::ErrorKind::Unsupported.into()))
}

pub(in crate::project) fn file_is_regular(
    request: &CompilerRequest,
    _file: &cap_std::fs::File,
) -> Result<bool, EntryError> {
    request.poll()?;
    Err(EntryError::Io(std::io::ErrorKind::Unsupported.into()))
}

pub(in crate::project) fn canonical_file_path(
    request: &CompilerRequest,
    _file: &cap_std::fs::File,
) -> Result<PathBuf, EntryError> {
    request.poll()?;
    Err(EntryError::Io(std::io::ErrorKind::Unsupported.into()))
}

pub(in crate::project::loading::access) fn for_each_path(
    request: &CompilerRequest,
    _directory: &Dir,
    _base: &Path,
    _failure: LoadFailureMode,
    _invalid_source: InvalidSource,
    _visit: &mut dyn FnMut(PathBuf) -> Result<(), CompilerError>,
) -> Result<(), EntryError> {
    request.poll().map_err(EntryError::Compiler)?;
    Err(EntryError::Io(std::io::ErrorKind::Unsupported.into()))
}

pub(in crate::project) fn for_each_discovery_entry(
    request: &CompilerRequest,
    _directory: &Dir,
    _base: &Path,
    _failure: LoadFailureMode,
    _visit: &mut dyn FnMut(DiscoveryEntry) -> Result<(), CompilerError>,
) -> Result<(), EntryError> {
    request.poll()?;
    Err(EntryError::Io(std::io::ErrorKind::Unsupported.into()))
}
