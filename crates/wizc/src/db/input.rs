//! A request's inputs: handles to the source, module and program records it
//! admitted, owned by the root of the use or the request that admitted them.

use std::sync::Arc;

use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::package::Packages;
use crate::standard::StandardSource;

use super::Db;
use super::accounting::{ModuleHandle, ProgramHandle, SourceHandle};
use super::operation;

#[cfg(test)]
pub(super) const PRELUDE_SOURCE: &str = crate::standard::PRELUDE_SOURCE.text;

/// A source input: the source version its path and text name.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct SourceFile(pub(super) SourceHandle);

impl SourceFile {
    pub(crate) fn new(
        request: &CompilerRequest,
        db: &dyn Db,
        path: &str,
        text: &str,
    ) -> Result<Self, CompilerError> {
        request.poll()?;
        request.retain_source_input(db, path, text).map(Self)
    }
}

/// A module input: the module version its name, spelling, source and origin name.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct ModuleFile(pub(super) ModuleHandle);

impl ModuleFile {
    pub(crate) fn new(
        request: &CompilerRequest,
        db: &dyn Db,
        path: &str,
        text: &str,
        name: &str,
    ) -> Result<Self, CompilerError> {
        request
            .retain_module_input(db, path, text, name, false)
            .map(Self)
    }

    /// The prelude, which checks every program that has none of its own.
    pub(crate) fn prelude(request: &CompilerRequest, db: &dyn Db) -> Result<Self, CompilerError> {
        Self::standard(request, db, &crate::standard::PRELUDE_SOURCE)
    }

    /// A standard source; its text comes from the compiler, so nothing outside can claim to be one.
    pub(crate) fn standard(
        request: &CompilerRequest,
        db: &dyn Db,
        source: &'static StandardSource,
    ) -> Result<Self, CompilerError> {
        operation::require_detached(request)?;
        request
            .retain_module_input(db, source.path, source.text, source.name, true)
            .map(Self)
    }
}

/// A program input: the program version its modules, entry and implicit prelude name.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Program(pub(super) ProgramHandle);

impl Program {
    #[cfg(test)]
    pub(crate) fn new(
        request: &CompilerRequest,
        db: &dyn Db,
        files: &[ModuleFile],
        entry: usize,
    ) -> Result<Self, CompilerError> {
        Self::in_packages(request, db, files, entry, None)
    }

    /// A program whose modules belong to the packages `packages` describes.
    pub(crate) fn in_packages(
        request: &CompilerRequest,
        db: &dyn Db,
        files: &[ModuleFile],
        entry: usize,
        packages: Option<&Arc<Packages>>,
    ) -> Result<Self, CompilerError> {
        request
            .retain_program_input(db, files, entry, packages)
            .map(Self)
    }
}

#[cfg(test)]
mod tests;
