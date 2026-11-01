//! Loading a program from disk: the entry file plus project-local imports
//! (`import name as local_name` → `name.wzi` beside the importer, or in a sibling `src/`).

mod analysis;
#[cfg(not(target_family = "wasm"))]
mod confined;
mod discovery;
mod identity;
mod loading;
mod materialize;
mod paths;
mod provenance;
mod read;

#[cfg(all(not(target_family = "wasm"), windows))]
pub(super) use crate::compiler_control::materialize::retire_text as charge_text_retirement_walk;
pub use analysis::{
    analyze_source, analyze_source_with_request, check_modules, check_modules_with_request,
    with_prelude, with_prelude_with_request,
};
pub(crate) use analysis::{
    check_modules_recording_with_world_inner, check_path_role_with_request,
    check_role_with_request, input as module_input, prelude as prelude_with_request,
};
#[cfg(not(target_family = "wasm"))]
pub use confined::ConfinedSourceRoot;
pub use discovery::{
    FormatSource, FormatSourceFile, discover_format_sources_with_request,
    path_is_directory_with_request,
};
pub use identity::{
    file_key, file_key_with_request, is_virtual_uri, is_virtual_uri_with_request, same_file,
    same_file_with_request,
};
pub(crate) use identity::{
    file_key_arc_with_request, file_key_with_budget, path_text_with_request,
};
#[doc(hidden)]
pub use loading::{
    admit_module_data_collection_owner, admit_module_data_owner,
    charge_module_data_collection_retirement_walk, charge_module_data_retirement_walk,
};
pub(crate) use loading::{
    append_prelude_with_analyzer, append_prelude_with_analyzer_capacity,
    load_program_with_analyzer, load_project_recoverable_with_analyzer, load_project_with_analyzer,
    local_imports,
};
pub use loading::{
    load_program, load_program_with_request, load_program_with_sources, load_project,
    load_project_with_request, load_project_with_sources,
};
#[cfg(not(target_family = "wasm"))]
pub(crate) use loading::{
    load_program_confined_with_analyzer, load_project_confined_with_analyzer,
};
pub(crate) use materialize::copy_modules;
#[doc(hidden)]
pub use paths::copy_path_with_request;
pub(crate) use paths::{
    charge_path_retirement_walk, join_path_with_request, path_extension_is_with_request,
    path_file_name_is_with_request, path_file_stem_is_with_request, replace_file_name_with_request,
};
pub use paths::{
    module_path_text_with_request, module_stem_text_with_request, path_display_with_request,
};
pub(crate) use provenance::AnalysisIdentity;
pub use read::{read_source_in_batch_with_request, read_source_with_request};

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use crate::ast;
use crate::compiler_control::materialize::{copy_owned_text, format_owned_text, retire_text};
use crate::compiler_control::{
    CompilerControl, CompilerError, CompilerProfile, CompilerRequest, CompilerUsage,
    LOGICAL_NODE_BYTES,
};
use crate::diagnostics::Diagnostic;
use crate::lower::Lowered;
use crate::syntax::lexer::Lexed;
use crate::syntax::parser::Parsed;

pub(crate) const MODULE_DATA_RETIREMENT_WORK: u64 = 9;

/// What the prelude is called, as a module and as a file.
///
/// This is a reserved display name, not the prelude's identity. Prelude status
/// is private metadata, so a host path or raw checker module cannot forge it.
pub const PRELUDE: &str = "<prelude>";

/// Why a program could not be loaded, as data.
///
/// Loading fails before there is a file to put a span in, so this is not a
/// [Diagnostic], but a frontend that was asked for JSON still has to answer
/// in JSON, and prose on stderr is not an answer.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LoadError {
    pub code: &'static str,
    pub path: String,
    pub message: String,
}

impl LoadError {
    #[doc(hidden)]
    pub fn missing_buffer_with_request(
        request: &CompilerRequest,
        file: &str,
    ) -> Result<Self, CompilerError> {
        let control = request.control();
        Self::admit(control)?;
        let path = copy_owned_text(control, file)?;
        let message = format_owned_text(
            control,
            format_args!("virtual document `{file}` has no open buffer"),
        )?;
        Self::finish(control, "missing-buffer", path, message)
    }

    fn admit(control: &CompilerControl) -> Result<(), CompilerError> {
        control.charge(CompilerUsage {
            work: 1,
            storage: LOGICAL_NODE_BYTES,
            ..CompilerUsage::default()
        })
    }

    fn finish(
        control: &CompilerControl,
        code: &'static str,
        path: String,
        message: String,
    ) -> Result<Self, CompilerError> {
        control.poll()?;
        Ok(Self {
            code,
            path,
            message,
        })
    }

    #[cfg(not(target_family = "wasm"))]
    fn unreadable(path: &Path, error: std::io::Error) -> Self {
        Self {
            code: "cannot-read",
            path: path.display().to_string(),
            message: format!("cannot read {}: {error}", path.display()),
        }
    }

    fn unreadable_with_control(
        control: &CompilerControl,
        path: &Path,
        error: &std::io::Error,
    ) -> Result<Self, CompilerError> {
        Self::admit(control)?;
        let path = identity::path_text_with_control(control, path)?;
        let reason = controlled_io_error_reason(error);
        let message = format_owned_text(control, format_args!("cannot read {path}: {reason}"))?;
        Self::finish(control, "cannot-read", path, message)
    }

    #[cfg(not(target_family = "wasm"))]
    fn outside_root(path: &Path, root: &Path) -> Self {
        Self {
            code: "outside-root",
            path: path.display().to_string(),
            message: format!(
                "`{}` is outside `{}`, which is all this service answers about",
                path.display(),
                root.display()
            ),
        }
    }

    #[cfg(not(target_family = "wasm"))]
    fn outside_root_with_control(
        control: &CompilerControl,
        path: &Path,
        root: &Path,
    ) -> Result<Self, CompilerError> {
        Self::admit(control)?;
        let path = identity::path_text_with_control(control, path)?;
        let root = identity::path_text_with_control(control, root)?;
        let message = format_owned_text(
            control,
            format_args!("`{path}` is outside `{root}`, which is all this service answers about"),
        )?;
        retire_text(control, &root)?;
        Self::finish(control, "outside-root", path, message)
    }

    fn invalid_module_path_with_control(
        control: &CompilerControl,
        path: &Path,
    ) -> Result<Self, CompilerError> {
        Self::admit(control)?;
        let path = identity::path_text_with_control(control, path)?;
        let message = format_owned_text(
            control,
            format_args!("module path has no valid Unicode filename stem: {path}"),
        )?;
        Self::finish(control, "invalid-module-path", path, message)
    }

    fn duplicate_module_with_control(
        control: &CompilerControl,
        name: &str,
        first: &Path,
        second: &Path,
    ) -> Result<Self, CompilerError> {
        Self::admit(control)?;
        let first = identity::path_text_with_control(control, first)?;
        let second = identity::path_text_with_control(control, second)?;
        let message = format_owned_text(
            control,
            format_args!(
                "two files are both module `{name}`: {first} and {second}; an `import {name}` cannot say which"
            ),
        )?;
        retire_text(control, &first)?;
        Self::finish(control, "duplicate-module", second, message)
    }

    fn no_sources_with_control(
        control: &CompilerControl,
        root: &Path,
    ) -> Result<Self, CompilerError> {
        Self::admit(control)?;
        let root = identity::path_text_with_control(control, root)?;
        let message = format_owned_text(
            control,
            format_args!("no .wzi files under {root}/src or {root}/tests"),
        )?;
        Self::finish(control, "no-sources", root, message)
    }
}

impl fmt::Display for LoadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for LoadError {}

#[derive(Clone, Debug)]
pub struct ModuleData {
    pub name: String,
    pub path: String,
    pub source: String,
    pub lexed: Arc<Lexed>,
    pub parsed: Arc<Parsed>,
    pub(crate) lowered: Arc<Lowered>,
    execution_identity: Arc<AnalysisIdentity>,
    /// The standard source the compiler supplied this module from, rather
    /// than a file: the prelude or a module such as `std.json`.
    standard: Option<&'static crate::standard::StandardSource>,
}

impl ModuleData {
    pub fn ast(&self) -> &ast::Module {
        &self.lowered.module
    }

    pub fn unit(&self) -> crate::interp::ModuleUnit<'_> {
        crate::interp::ModuleUnit::bound(self)
    }

    pub(crate) fn execution_identity(&self) -> &Arc<AnalysisIdentity> {
        &self.execution_identity
    }

    pub fn is_prelude(&self) -> bool {
        self.standard.is_some_and(|source| source.name == PRELUDE)
    }

    /// Whether the compiler supplied this module from its embedded standard
    /// sources, as it supplies the prelude.
    pub fn is_standard(&self) -> bool {
        self.standard.is_some()
    }

    /// The name this module's input is analyzed under: a standard source's
    /// own, whatever `name` has since been set to.
    pub(crate) fn input_name(&self) -> &str {
        self.standard.map_or(&self.name, |source| source.name)
    }

    pub fn syntax_diagnostics(&self) -> Vec<Diagnostic> {
        let mut out = crate::syntax::diagnostics(&self.lexed, &self.parsed);
        if out.is_empty() {
            out.extend(self.lowered.diagnostics.iter().cloned());
            out.sort_by_key(|d| (d.span.start, d.span.end));
        }
        out
    }
}

#[cfg(test)]
pub(crate) fn reanalyze_source(
    request: &CompilerRequest,
    db: &crate::RootDatabase,
    role: &crate::db::AnalysisRole,
    module: &ModuleData,
    name: &str,
    path: &str,
    source: String,
) -> Result<ModuleData, CompilerError> {
    db.with_database(|db| {
        if module.is_standard() {
            analysis::analyze(request, db, role, module.input_name(), path, source, true)
        } else {
            analysis::analyze(request, db, role, name, path, source, false)
        }
    })
}

#[cfg(test)]
pub(crate) fn check_modules_recording_inner(
    budget: &dyn crate::compiler_control::materialize::Budget,
    modules: &[ModuleData],
    entry: usize,
    fallback_prelude: Option<&ModuleData>,
    previous: Option<&crate::check::InferenceArchive>,
    counters: &crate::check::InferenceCounters,
    output: &mut Option<crate::check::InferenceArchive>,
) -> Result<crate::check::PreparedChecked, CompilerError> {
    check_modules_recording_with_world_inner(
        budget,
        modules,
        entry,
        fallback_prelude,
        (previous, None),
        counters,
        output,
    )
}

fn publish_default<T>(
    work: impl FnOnce(&CompilerRequest) -> Result<T, CompilerError>,
) -> Result<T, CompilerError> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let value = work(&request)?;
    request.try_publish()?;
    Ok(value)
}

fn controlled_io_error_reason(error: &std::io::Error) -> &'static str {
    match error.kind() {
        std::io::ErrorKind::NotFound => "not found",
        std::io::ErrorKind::PermissionDenied => "permission denied",
        std::io::ErrorKind::AlreadyExists => "already exists",
        std::io::ErrorKind::InvalidInput => "invalid input",
        std::io::ErrorKind::InvalidData => "invalid data",
        std::io::ErrorKind::TimedOut => "timed out",
        std::io::ErrorKind::Interrupted => "interrupted",
        std::io::ErrorKind::Unsupported => "unsupported operation",
        std::io::ErrorKind::UnexpectedEof => "unexpected end of file",
        std::io::ErrorKind::OutOfMemory => "out of memory",
        _ => "I/O error",
    }
}

fn stop_load_error(
    request: &CompilerRequest,
    error: Result<LoadError, CompilerError>,
) -> CompilerError {
    match error {
        Ok(error) => request.fail(CompilerError::Load(error)),
        Err(error) => request.fail(error),
    }
}

#[cfg(test)]
mod tests;
