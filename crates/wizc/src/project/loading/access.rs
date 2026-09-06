use std::path::{Path, PathBuf};

use crate::compiler_control::{CompilerError, CompilerRequest};

use super::{LoadError, load_error, path_node, push};
use crate::project::read;

pub(super) trait SourceAccess {
    fn entries(
        &self,
        request: &CompilerRequest,
        directory: &Path,
    ) -> Result<Option<Vec<PathBuf>>, CompilerError>;
    fn read_source(&self, request: &CompilerRequest, path: &Path) -> Result<String, CompilerError>;
}

pub(super) struct AmbientSourceAccess;

impl SourceAccess for AmbientSourceAccess {
    fn entries(
        &self,
        request: &CompilerRequest,
        directory: &Path,
    ) -> Result<Option<Vec<PathBuf>>, CompilerError> {
        request.control().poll()?;
        let mut entries = match std::fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(load_error(request, LoadError::unreadable(directory, error))),
        };
        let mut paths = Vec::new();
        let mut capacity = 0;
        loop {
            request.control().charge_work(1)?;
            let Some(entry) = entries.next() else { break };
            let entry = entry
                .map_err(|error| load_error(request, LoadError::unreadable(directory, error)))?;
            path_node(request)?;
            push(request, &mut paths, &mut capacity, entry.path())?;
        }
        Ok(Some(paths))
    }

    fn read_source(&self, request: &CompilerRequest, path: &Path) -> Result<String, CompilerError> {
        request.control().poll()?;
        let file = std::fs::File::open(path)
            .map_err(|error| load_error(request, LoadError::unreadable(path, error)))?;
        read::source(request.control(), file, path)
    }
}

#[cfg(not(target_family = "wasm"))]
impl SourceAccess for crate::project::ConfinedSourceRoot {
    fn entries(
        &self,
        request: &CompilerRequest,
        directory: &Path,
    ) -> Result<Option<Vec<PathBuf>>, CompilerError> {
        request.control().poll()?;
        let relative = self
            .relative(directory)
            .map_err(|error| load_error(request, error))?;
        let mut entries = match self.directory.read_dir(relative) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(load_error(request, LoadError::unreadable(directory, error))),
        };
        let mut paths = Vec::new();
        let mut capacity = 0;
        loop {
            request.control().charge_work(1)?;
            let Some(entry) = entries.next() else { break };
            let entry = entry
                .map_err(|error| load_error(request, LoadError::unreadable(directory, error)))?;
            path_node(request)?;
            push(
                request,
                &mut paths,
                &mut capacity,
                directory.join(entry.file_name()),
            )?;
        }
        Ok(Some(paths))
    }

    fn read_source(&self, request: &CompilerRequest, path: &Path) -> Result<String, CompilerError> {
        request.control().poll()?;
        let relative = self
            .relative(path)
            .map_err(|error| load_error(request, error))?;
        let file = self
            .directory
            .open(relative)
            .map_err(|error| load_error(request, LoadError::unreadable(path, error)))?;
        read::source(request.control(), file, path)
    }
}
