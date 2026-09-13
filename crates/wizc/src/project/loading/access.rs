use std::path::{Path, PathBuf};

use crate::compiler_control::{CompilerError, CompilerRequest};

use super::{LoadError, LoadFailure, load_error};
use crate::project::read;

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
mod directory;

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
pub(in crate::project) use directory::{
    DiscoveryEntry, EntryError, PathKind, canonical_file_path, file_is_regular,
    for_each_discovery_entry, inspect_path, inspect_path_follow, open_directory_follow,
    open_directory_nofollow, open_file_follow, open_file_nofollow,
};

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
        failure: LoadFailure,
        invalid: InvalidSource,
        visit: &mut dyn FnMut(PathBuf) -> Result<(), CompilerError>,
    ) -> Result<bool, CompilerError>;
    fn read_source(
        &self,
        request: &CompilerRequest,
        path: &Path,
        failure: LoadFailure,
    ) -> Result<String, CompilerError>;
}

pub(super) struct AmbientSourceAccess;

impl SourceAccess for AmbientSourceAccess {
    fn visit_source_paths(
        &self,
        request: &CompilerRequest,
        directory: &Path,
        failure: LoadFailure,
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
        failure: LoadFailure,
    ) -> Result<String, CompilerError> {
        match failure {
            LoadFailure::Stop => read::read_source_with_request(request, path),
            LoadFailure::Recover => read::read_source_in_batch_with_request(request, path),
        }
    }
}

#[cfg(not(target_family = "wasm"))]
impl SourceAccess for crate::project::ConfinedSourceRoot {
    fn visit_source_paths(
        &self,
        request: &CompilerRequest,
        directory: &Path,
        failure: LoadFailure,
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
        failure: LoadFailure,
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
            LoadFailure::Stop => read::source(request.control(), file, path),
            LoadFailure::Recover => read::source_in_batch(request.control(), file, path),
        }
    }
}

fn entry_error(
    request: &CompilerRequest,
    failure: LoadFailure,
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
    failure: LoadFailure,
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

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use crate::compiler_control::{CompilerLimits, CompilerProfile};

    use super::*;

    fn request(work: u64, storage: u64) -> CompilerRequest {
        CompilerRequest::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        )
    }

    #[test]
    fn confined_file_open_and_retirement_have_exact_limits() {
        let root = std::env::temp_dir().join(format!(
            "wizzy-confined-source-open-accounting-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("main.wzi");
        std::fs::write(&path, []).unwrap();
        let confined = crate::project::ConfinedSourceRoot::open(&root).unwrap();

        let measured = CompilerRequest::new(CompilerProfile::default());
        assert_eq!(
            confined
                .read_source(&measured, &path, LoadFailure::Stop)
                .unwrap(),
            ""
        );
        let usage = measured.usage();
        measured.try_publish().unwrap();

        let exact = request(usage.work, usage.storage);
        assert_eq!(
            confined
                .read_source(&exact, &path, LoadFailure::Stop)
                .unwrap(),
            ""
        );
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();

        let limited = request(usage.work - 1, usage.storage);
        let error = confined
            .read_source(&limited, &path, LoadFailure::Stop)
            .unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(limited.poll(), Err(error));

        drop(confined);
        std::fs::remove_dir_all(root).unwrap();
    }
}
