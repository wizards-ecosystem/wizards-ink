#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
mod directory;

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
pub(in crate::project) use directory::{
    DiscoveryEntry, EntryError, PathKind, canonical_file_path, file_is_regular,
    for_each_discovery_entry, inspect_path, inspect_path_follow, open_directory_follow,
    open_directory_nofollow, open_file_follow, open_file_nofollow,
};

use std::path::{Path, PathBuf};

use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::project::read;

use super::{LoadError, LoadFailureMode, load_error};

#[derive(Clone, Copy)]
pub(super) enum InvalidSource {
    Skip,
    Reject,
}

pub(super) trait SourceAccess {
    fn visit_source_paths(
        &self,
        request: &CompilerRequest,
        directory: &Path,
        failure: LoadFailureMode,
        invalid: InvalidSource,
        visit: &mut dyn FnMut(PathBuf) -> Result<(), CompilerError>,
    ) -> Result<bool, CompilerError>;
    fn read_source(
        &self,
        request: &CompilerRequest,
        path: &Path,
        failure: LoadFailureMode,
    ) -> Result<String, CompilerError>;
}

#[cfg(not(target_family = "wasm"))]
impl SourceAccess for crate::project::ConfinedSourceRoot {
    fn visit_source_paths(
        &self,
        request: &CompilerRequest,
        directory: &Path,
        failure: LoadFailureMode,
        invalid: InvalidSource,
        visit: &mut dyn FnMut(PathBuf) -> Result<(), CompilerError>,
    ) -> Result<bool, CompilerError> {
        request.control().poll()?;
        let relative = self.relative_with_request(request, directory)?;

        #[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
        {
            request.control().charge_work(2)?;
            let opened = self.directory.open_dir(relative);
            request.control().poll()?;
            let opened = match opened {
                Ok(opened) => opened,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
                Err(error) => return Err(entry_error(request, failure, directory, error)),
            };
            visit_opened(request, &opened, directory, failure, invalid, visit)?;
            Ok(true)
        }

        #[cfg(not(all(not(target_family = "wasm"), any(unix, windows))))]
        {
            let _ = (relative, invalid, visit);
            Err(entry_error(
                request,
                failure,
                directory,
                std::io::ErrorKind::Unsupported.into(),
            ))
        }
    }

    fn read_source(
        &self,
        request: &CompilerRequest,
        path: &Path,
        failure: LoadFailureMode,
    ) -> Result<String, CompilerError> {
        request.control().poll()?;
        let relative = self.relative_with_request(request, path)?;
        read::precharge_file_open_and_retirement(request)?;
        let file = self.directory.open(relative).map_err(|error| {
            load_error(
                request,
                failure,
                LoadError::unreadable_with_control(request.control(), path, &error),
            )
        })?;
        request.control().poll()?;
        match failure {
            LoadFailureMode::Stop => read::source(request.control(), file, path),
            LoadFailureMode::Recover => read::source_in_batch(request.control(), file, path),
        }
    }
}

pub(super) struct AmbientSourceAccess;

impl SourceAccess for AmbientSourceAccess {
    fn visit_source_paths(
        &self,
        request: &CompilerRequest,
        directory: &Path,
        failure: LoadFailureMode,
        invalid: InvalidSource,
        visit: &mut dyn FnMut(PathBuf) -> Result<(), CompilerError>,
    ) -> Result<bool, CompilerError> {
        request.control().poll()?;

        #[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
        {
            request.control().charge_work(2)?;
            let opened =
                cap_std::fs::Dir::open_ambient_dir(directory, cap_std::ambient_authority());
            request.control().poll()?;
            let opened = match opened {
                Ok(opened) => opened,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
                Err(error) => return Err(entry_error(request, failure, directory, error)),
            };
            visit_opened(request, &opened, directory, failure, invalid, visit)?;
            Ok(true)
        }

        #[cfg(not(all(not(target_family = "wasm"), any(unix, windows))))]
        {
            let _ = (invalid, visit);
            Err(entry_error(
                request,
                failure,
                directory,
                std::io::ErrorKind::Unsupported.into(),
            ))
        }
    }

    fn read_source(
        &self,
        request: &CompilerRequest,
        path: &Path,
        failure: LoadFailureMode,
    ) -> Result<String, CompilerError> {
        match failure {
            LoadFailureMode::Stop => read::read_source_with_request(request, path),
            LoadFailureMode::Recover => read::read_source_in_batch_with_request(request, path),
        }
    }
}

fn entry_error(
    request: &CompilerRequest,
    failure: LoadFailureMode,
    directory: &Path,
    error: std::io::Error,
) -> CompilerError {
    load_error(
        request,
        failure,
        LoadError::unreadable_with_control(request.control(), directory, &error),
    )
}

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
fn visit_opened(
    request: &CompilerRequest,
    opened: &cap_std::fs::Dir,
    directory: &Path,
    failure: LoadFailureMode,
    invalid: InvalidSource,
    visit: &mut dyn FnMut(PathBuf) -> Result<(), CompilerError>,
) -> Result<(), CompilerError> {
    match directory::for_each_path(request, opened, directory, failure, invalid, visit) {
        Ok(()) => Ok(()),
        Err(directory::EntryError::Compiler(error)) => Err(error),
        Err(directory::EntryError::Io(error)) => {
            Err(entry_error(request, failure, directory, error))
        }
    }
}

#[cfg(test)]
#[cfg(not(target_family = "wasm"))]
mod tests;
