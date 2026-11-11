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

pub(super) use analysis::{
    PreviousCheck, charge_shown_diagnostics, check_loaded_recording, check_path_role_with_request,
    check_role_with_request, module_input, prelude_with_request,
};
pub use analysis::{
    analyze_source, analyze_source_with_request, check_modules, check_modules_with_request,
    with_prelude, with_prelude_with_request,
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
pub(super) use identity::{file_key_arc_with_request, file_key_in, path_text_with_request};
pub(super) use loading::{
    ModuleImports, ModuleOrigin, ProgramModule, append_prelude_with_analyzer,
    append_prelude_with_analyzer_capacity, count_in_program_order, load_program_with_analyzer,
    load_project_recoverable_with_analyzer, load_project_with_analyzer, local_imports,
    same_standard_imports, standard_imports,
};
#[doc(hidden)]
pub use loading::{
    admit_module_data_collection_owner, admit_module_data_owner,
    charge_module_data_collection_retirement_walk, charge_module_data_retirement_walk,
};
pub use loading::{
    load_program, load_program_with_request, load_program_with_sources, load_project,
    load_project_with_request, load_project_with_sources,
};
#[cfg(not(target_family = "wasm"))]
pub(super) use loading::{
    load_program_confined_with_analyzer, load_project_confined_with_analyzer,
    load_project_staged_with_analyzer,
};
pub(super) use materialize::copy_modules;
#[doc(hidden)]
pub use paths::copy_path_with_request;
pub(super) use paths::{
    charge_path_retirement_walk, join_path_with_request, path_extension_is_with_request,
    path_file_name_is_with_request, path_file_stem_is_with_request, replace_file_name_with_request,
};
pub use paths::{
    module_path_text_with_request, module_stem_text_with_request, path_display_with_request,
};
pub(super) use provenance::AnalysisIdentity;
pub use read::{read_source_in_batch_with_request, read_source_with_request};

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use crate::ast;
use crate::compiler_control::materialize::{copy_prepaid_text, format_prepaid_text, retire_text};
use crate::compiler_control::{
    CompilerControl, CompilerError, CompilerRequest, CompilerUsage, LOGICAL_NODE_BYTES,
    publish_default,
};
use crate::diagnostics::Diagnostic;
use crate::lower::Lowered;
use crate::syntax::lexer::Lexed;
use crate::syntax::parser::Parsed;

pub(super) const MODULE_DATA_RETIREMENT_WORK: u64 = 9;

/// The prelude's reserved display name, not its identity: a host path cannot forge prelude status.
pub const PRELUDE: &str = "<prelude>";

/// Why a program could not be loaded, as data: loading fails before a [Diagnostic] has a span.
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
        let path = copy_prepaid_text(control, file)?;
        let message = format_prepaid_text(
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
    fn unreadable(path: &Path, error: &std::io::Error) -> Self {
        Self {
            code: "cannot-read",
            path: path.display().to_string(),
            message: format!("cannot read {}: {error}", path.display()),
        }
    }

    fn unreadable_in(
        control: &CompilerControl,
        path: &Path,
        error: &std::io::Error,
    ) -> Result<Self, CompilerError> {
        Self::admit(control)?;
        let path = identity::path_text_in(control, path)?;
        let reason = controlled_io_error_reason(error);
        let message = format_prepaid_text(control, format_args!("cannot read {path}: {reason}"))?;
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
    fn outside_root_in(
        control: &CompilerControl,
        path: &Path,
        root: &Path,
    ) -> Result<Self, CompilerError> {
        Self::admit(control)?;
        let path = identity::path_text_in(control, path)?;
        let root = identity::path_text_in(control, root)?;
        let message = format_prepaid_text(
            control,
            format_args!("`{path}` is outside `{root}`, which is all this service answers about"),
        )?;
        retire_text(control, &root)?;
        Self::finish(control, "outside-root", path, message)
    }

    fn invalid_module_path_in(
        control: &CompilerControl,
        path: &Path,
    ) -> Result<Self, CompilerError> {
        Self::admit(control)?;
        let path = identity::path_text_in(control, path)?;
        let message = format_prepaid_text(
            control,
            format_args!("module path is not valid Unicode: {path}"),
        )?;
        Self::finish(control, "invalid-module-path", path, message)
    }

    fn not_regular(request: &CompilerRequest, path: &Path) -> Result<Self, CompilerError> {
        let control = request.control();
        Self::admit(control)?;
        let path = path_display_with_request(request, path)?;
        let message =
            format_prepaid_text(control, format_args!("{path} is not a regular source file"))?;
        Self::finish(control, "not-regular-file", path, message)
    }

    fn duplicate_module_in(
        control: &CompilerControl,
        name: &str,
        first: &Path,
        second: &Path,
    ) -> Result<Self, CompilerError> {
        Self::admit(control)?;
        let first = identity::path_text_in(control, first)?;
        let second = identity::path_text_in(control, second)?;
        let message = format_prepaid_text(
            control,
            format_args!(
                "two files are both module `{name}`: {first} and {second}; an `import {name}` cannot say which"
            ),
        )?;
        retire_text(control, &first)?;
        Self::finish(control, "duplicate-module", second, message)
    }

    fn no_sources_in(control: &CompilerControl, root: &Path) -> Result<Self, CompilerError> {
        Self::admit(control)?;
        let root = identity::path_text_in(control, root)?;
        let message = format_prepaid_text(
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
    pub(super) lowered: Arc<Lowered>,
    execution_identity: Arc<AnalysisIdentity>,
    /// The embedded source this module came from instead of a file.
    standard: Option<&'static crate::standard::StandardSource>,
    /// The package scope the loader read this module under; `None` outside a package project.
    pub package: Option<Arc<crate::package::PackageScope>>,
}

impl ModuleData {
    pub fn ast(&self) -> &ast::Module {
        &self.lowered.module
    }

    pub fn unit(&self) -> crate::interp::ModuleUnit<'_> {
        crate::interp::ModuleUnit::bound(self)
    }

    pub(super) fn execution_identity(&self) -> &Arc<AnalysisIdentity> {
        &self.execution_identity
    }

    pub fn is_prelude(&self) -> bool {
        self.standard.is_some_and(|source| source.name == PRELUDE)
    }

    /// Whether this module came from the embedded standard sources.
    pub fn is_standard(&self) -> bool {
        self.standard.is_some()
    }

    /// The analyzed input's name: a standard source's own, whatever `name` has since become.
    pub(super) fn input_name(&self) -> &str {
        self.standard.map_or(&self.name, |source| source.name)
    }

    pub fn syntax_diagnostics(&self) -> Vec<Diagnostic> {
        let mut diagnostics = crate::syntax::diagnostics(&self.lexed, &self.parsed);
        if diagnostics.is_empty() {
            diagnostics.extend(self.lowered.diagnostics.iter().cloned());
            diagnostics.sort_by_key(|diagnostic| (diagnostic.span.start, diagnostic.span.end));
        }
        diagnostics
    }
}

#[cfg(test)]
pub(super) fn reanalyze_source(
    request: &CompilerRequest,
    db: &crate::RootDatabase,
    role: &crate::db::AnalysisRole,
    module: &ModuleData,
    name: &str,
    path: &str,
    source: &str,
) -> Result<ModuleData, CompilerError> {
    db.with_database(|db| {
        if module.is_standard() {
            analysis::analyze(
                request,
                db,
                role,
                module.input_name(),
                path,
                source,
                ModuleOrigin::Standard,
            )
        } else {
            analysis::analyze(request, db, role, name, path, source, ModuleOrigin::Program)
        }
    })
}

#[cfg(test)]
pub(super) fn check_loaded_recording_afresh(
    budget: &dyn crate::compiler_control::budget::Budget,
    modules: &[ModuleData],
    entry: usize,
    fallback_prelude: Option<&ModuleData>,
    previous: Option<&crate::check::InferenceArchive>,
    counters: &crate::check::InferenceCounters,
    output: &mut Option<crate::check::InferenceArchive>,
) -> Result<crate::check::PreparedChecked, CompilerError> {
    check_loaded_recording(
        budget,
        modules,
        entry,
        fallback_prelude,
        PreviousCheck {
            archive: previous,
            world: None,
        },
        counters,
        output,
    )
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
    outcome: Result<LoadError, CompilerError>,
) -> CompilerError {
    match outcome {
        Ok(error) => request.fail(CompilerError::Load(error)),
        Err(error) => request.fail(error),
    }
}

#[cfg(test)]
mod tests;
