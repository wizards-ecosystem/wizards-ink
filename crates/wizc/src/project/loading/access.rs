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

use super::{LoadError, LoadFailureMode};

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
    fn read_entry(
        &self,
        request: &CompilerRequest,
        path: &Path,
        failure: LoadFailureMode,
    ) -> Result<String, CompilerError> {
        self.read_source(request, path, failure)
    }
    /// The package project rooted at `root`, for a source that reads from a directory.
    #[cfg(not(target_family = "wasm"))]
    fn package_project(
        &self,
        _request: &CompilerRequest,
        _root: &Path,
    ) -> Result<Option<crate::package::Project>, CompilerError> {
        Ok(None)
    }
    /// A package graph already resolved in memory, used in place of the project's lock.
    #[cfg(not(target_family = "wasm"))]
    fn staged_graph(&self) -> Option<&crate::package::Loaded> {
        None
    }
}

#[cfg(not(target_family = "wasm"))]
impl SourceAccess for crate::project::ConfinedSourceRoot {
    fn package_project(
        &self,
        request: &CompilerRequest,
        root: &Path,
    ) -> Result<Option<crate::package::Project>, CompilerError> {
        let relative = self.relative_with_request(request, root)?;
        let directory = if relative.as_os_str().is_empty() {
            self.directory.try_clone()
        } else {
            self.directory.open_dir(&relative)
        }
        .map_err(|error| {
            match LoadError::unreadable_in(request.control(), root, &error) {
                Ok(load) => CompilerError::Load(load),
                Err(other) => other,
            }
        })?;
        Ok(Some(crate::package::Project::confined(
            directory,
            root.to_path_buf(),
        )))
    }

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
            open_and_visit(
                request,
                || self.directory.open_dir(relative),
                directory,
                failure,
                invalid,
                visit,
            )
        }

        #[cfg(not(all(not(target_family = "wasm"), any(unix, windows))))]
        {
            let _ = (relative, invalid, visit);
            Err(entry_error(
                request,
                failure,
                directory,
                &std::io::ErrorKind::Unsupported.into(),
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
        let unreadable = |error: std::io::Error| {
            failure.resolve(
                request.control(),
                LoadError::unreadable_in(request.control(), path, &error),
            )
        };
        let mut options = cap_std::fs::OpenOptions::new();
        options.read(true);
        // A FIFO in the root would otherwise block the open where no poll can reach it.
        #[cfg(unix)]
        cap_std::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NONBLOCK);
        let file = self
            .directory
            .open_with(relative, &options)
            .map_err(unreadable)?;
        let metadata = file.metadata().map_err(unreadable)?;
        if !metadata.is_file() && !metadata.is_dir() {
            return Err(failure.resolve(request.control(), LoadError::not_regular(request, path)));
        }
        request.control().poll()?;
        read::read_stream(request.control(), file, path, failure)
    }
}

/// A package's sources held in memory: nothing is listed or read from the disk.
pub(super) struct HashedSources;

impl SourceAccess for HashedSources {
    fn visit_source_paths(
        &self,
        request: &CompilerRequest,
        _directory: &Path,
        _failure: LoadFailureMode,
        _invalid: InvalidSource,
        _visit: &mut dyn FnMut(PathBuf) -> Result<(), CompilerError>,
    ) -> Result<bool, CompilerError> {
        request.control().poll()?;
        Ok(false)
    }

    fn read_source(
        &self,
        request: &CompilerRequest,
        path: &Path,
        failure: LoadFailureMode,
    ) -> Result<String, CompilerError> {
        Err(entry_error(
            request,
            failure,
            path,
            &std::io::ErrorKind::NotFound.into(),
        ))
    }
}

pub(super) struct AmbientSourceAccess;

/// The project on the disk, loading the dependencies of a graph resolved but not yet locked.
#[cfg(not(target_family = "wasm"))]
pub(super) struct StagedGraphAccess<'graph>(pub(super) &'graph crate::package::Loaded);

#[cfg(not(target_family = "wasm"))]
impl SourceAccess for StagedGraphAccess<'_> {
    fn staged_graph(&self) -> Option<&crate::package::Loaded> {
        Some(self.0)
    }

    fn visit_source_paths(
        &self,
        request: &CompilerRequest,
        directory: &Path,
        failure: LoadFailureMode,
        invalid: InvalidSource,
        visit: &mut dyn FnMut(PathBuf) -> Result<(), CompilerError>,
    ) -> Result<bool, CompilerError> {
        AmbientSourceAccess.visit_source_paths(request, directory, failure, invalid, visit)
    }

    fn read_source(
        &self,
        request: &CompilerRequest,
        path: &Path,
        failure: LoadFailureMode,
    ) -> Result<String, CompilerError> {
        AmbientSourceAccess.read_source(request, path, failure)
    }
}

impl SourceAccess for AmbientSourceAccess {
    #[cfg(not(target_family = "wasm"))]
    fn package_project(
        &self,
        _request: &CompilerRequest,
        root: &Path,
    ) -> Result<Option<crate::package::Project>, CompilerError> {
        crate::package::Project::existing(root)
    }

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
            open_and_visit(
                request,
                || cap_std::fs::Dir::open_ambient_dir(directory, cap_std::ambient_authority()),
                directory,
                failure,
                invalid,
                visit,
            )
        }

        #[cfg(not(all(not(target_family = "wasm"), any(unix, windows))))]
        {
            let _ = (invalid, visit);
            Err(entry_error(
                request,
                failure,
                directory,
                &std::io::ErrorKind::Unsupported.into(),
            ))
        }
    }

    fn read_source(
        &self,
        request: &CompilerRequest,
        path: &Path,
        failure: LoadFailureMode,
    ) -> Result<String, CompilerError> {
        read::read_named_source(request, path, failure)
    }

    // The entry a command line names may be `/dev/stdin` or a process substitution.
    fn read_entry(
        &self,
        request: &CompilerRequest,
        path: &Path,
        failure: LoadFailureMode,
    ) -> Result<String, CompilerError> {
        read::read_source(request, path, failure)
    }
}

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
fn open_and_visit(
    request: &CompilerRequest,
    open: impl FnOnce() -> std::io::Result<cap_std::fs::Dir>,
    directory: &Path,
    failure: LoadFailureMode,
    invalid: InvalidSource,
    visit: &mut dyn FnMut(PathBuf) -> Result<(), CompilerError>,
) -> Result<bool, CompilerError> {
    request.control().charge_work(2)?;
    let opened = open();
    request.control().poll()?;
    let opened = match opened {
        Ok(opened) => opened,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(entry_error(request, failure, directory, &error)),
    };
    match directory::for_each_path(request, &opened, directory, failure, invalid, visit) {
        Ok(()) => Ok(true),
        Err(directory::EntryError::Compiler(error)) => Err(error),
        Err(directory::EntryError::Io(error)) => {
            Err(entry_error(request, failure, directory, &error))
        }
    }
}

fn entry_error(
    request: &CompilerRequest,
    failure: LoadFailureMode,
    directory: &Path,
    error: &std::io::Error,
) -> CompilerError {
    failure.resolve(
        request.control(),
        LoadError::unreadable_in(request.control(), directory, error),
    )
}

#[cfg(test)]
#[cfg(not(target_family = "wasm"))]
mod tests;
