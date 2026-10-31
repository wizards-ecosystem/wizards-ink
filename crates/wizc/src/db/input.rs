//! A request's inputs: handles to the source, module and program records it
//! admitted, owned by the root of the use or the request that admitted them.

use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::standard::StandardSource;

use super::Db;
use super::accounting::{ModuleHandle, ProgramHandle, SourceHandle};
use super::operation;

#[cfg(test)]
pub(super) const PRELUDE_SOURCE: &str = crate::standard::PRELUDE_SOURCE.text;

/// A source input: the source version its path and text name, which is a
/// canonical file and its exact text.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct SourceFile(pub(super) SourceHandle);

impl SourceFile {
    pub(crate) fn new(
        request: &CompilerRequest,
        db: &dyn Db,
        path: String,
        text: String,
    ) -> Result<Self, CompilerError> {
        request.poll()?;
        request.retain_source_input(db, &path, &text).map(Self)
    }
}

/// A module input: the module version its name, its path spelling, its source
/// and whether it is a standard source.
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

    /// A standard source. Its text comes from the compiler, never from the
    /// caller, so nothing outside it can claim to be one.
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

/// A program input: the program version its modules in order, its entry and,
/// when none of its modules is the prelude, the implicit prelude name.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Program(pub(super) ProgramHandle);

impl Program {
    pub(crate) fn new(
        request: &CompilerRequest,
        db: &dyn Db,
        files: &[ModuleFile],
        entry: usize,
    ) -> Result<Self, CompilerError> {
        request.retain_program_input(db, files, entry).map(Self)
    }
}

#[cfg(test)]
mod tests;
