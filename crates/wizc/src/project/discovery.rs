#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
mod walk;

use std::path::{Path, PathBuf};

use crate::compiler_control::materialize::{retire_aggregate_owner, retire_collection};
use crate::compiler_control::{CompilerError, CompilerRequest};

use super::{LoadError, stop_load_error};

#[derive(Debug)]
pub struct FormatSource {
    pub display: String,
    pub file: Result<FormatSourceFile, LoadError>,
}

impl FormatSource {
    #[doc(hidden)]
    pub fn transfer_collection_with_request(
        request: &CompilerRequest,
        sources: Vec<Self>,
    ) -> Result<Vec<Self>, CompilerError> {
        let allocated = !sources.is_empty();
        retire_collection(request.control(), sources.iter(), allocated, |_, _| Ok(()))?;
        Ok(sources)
    }

    #[doc(hidden)]
    pub fn into_parts_with_request(
        self,
        request: &CompilerRequest,
    ) -> Result<(String, Result<FormatSourceFile, LoadError>), CompilerError> {
        let Self { display, file } = self;
        retire_aggregate_owner(request.control())?;
        Ok((display, file))
    }
}

#[derive(Debug)]
pub struct FormatSourceFile {
    pub target: PathBuf,
    pub text: String,
}

impl FormatSourceFile {
    #[doc(hidden)]
    pub fn into_parts_with_request(
        self,
        request: &CompilerRequest,
    ) -> Result<(PathBuf, String), CompilerError> {
        let Self { target, text } = self;
        retire_aggregate_owner(request.control())?;
        Ok((target, text))
    }
}

pub fn discover_format_sources_with_request(
    request: &CompilerRequest,
    paths: &[PathBuf],
) -> Result<Vec<FormatSource>, CompilerError> {
    request.poll()?;

    #[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
    {
        walk::discover(request, paths)
    }

    #[cfg(not(all(not(target_family = "wasm"), any(unix, windows))))]
    {
        let path = paths.first().map_or(Path::new("."), PathBuf::as_path);
        Err(operation_io(
            request,
            path,
            &std::io::Error::from(std::io::ErrorKind::Unsupported),
        ))
    }
}

pub fn path_is_directory_with_request(
    request: &CompilerRequest,
    path: &Path,
) -> Result<bool, CompilerError> {
    request.poll()?;
    #[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
    {
        walk::path_is_directory(request, path)
    }
    #[cfg(not(all(not(target_family = "wasm"), any(unix, windows))))]
    {
        let error = LoadError::unreadable_with_control(
            request.control(),
            path,
            &std::io::Error::from(std::io::ErrorKind::Unsupported),
        )?;
        Err(CompilerError::Load(error))
    }
}

fn operation_io(request: &CompilerRequest, path: &Path, error: &std::io::Error) -> CompilerError {
    stop_load_error(
        request,
        LoadError::unreadable_with_control(request.control(), path, error),
    )
}
