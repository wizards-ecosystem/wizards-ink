//! Loading a program from disk: the entry file plus project-local imports
//! (`import name as local_name` → `name.wzi` beside the importer, or in a sibling `src/`).

mod analysis;
mod discovery;
mod identity;
mod loading;
mod materialize;
mod provenance;
mod read;

#[cfg(test)]
pub(crate) use analysis::reanalyze_source;
pub use analysis::{
    analyze_source, analyze_source_with_request, check_modules, check_modules_with_request,
    with_prelude, with_prelude_with_request,
};
pub(crate) use analysis::{
    check_path_role_with_request, check_role_with_request, input as module_input,
    prelude as prelude_with_request,
};
pub use discovery::{
    FormatSource, FormatSourceFile, discover_format_sources_with_request,
    path_is_directory_with_request,
};
pub use identity::{
    file_key, file_key_with_request, is_virtual_uri, is_virtual_uri_with_request, same_file,
    same_file_with_request,
};
pub(crate) use identity::{
    file_key_arc_with_request, file_key_with_budget, is_virtual_uri_with_budget,
    path_text_with_request,
};
#[cfg(test)]
pub(crate) use loading::MODULE_DATA_RETIREMENT_WORK;
#[doc(hidden)]
pub use loading::{
    admit_module_data_collection_owner, admit_module_data_owner,
    charge_module_data_collection_retirement_walk, charge_module_data_retirement_walk,
};
pub(crate) use loading::{
    append_prelude_with_analyzer, append_prelude_with_analyzer_capacity,
    load_program_with_analyzer, load_project_recoverable_with_analyzer, load_project_with_analyzer,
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
pub(crate) use provenance::AnalysisIdentity;
pub use read::{read_source_in_batch_with_request, read_source_with_request};

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(not(target_family = "wasm"))]
use cap_std::ambient_authority;
#[cfg(not(target_family = "wasm"))]
use cap_std::fs::Dir;

use crate::ast;
use crate::check;
#[cfg(all(not(target_family = "wasm"), windows))]
pub(super) use crate::compiler_control::materialize::retire_text as charge_text_retirement_walk;
use crate::compiler_control::materialize::{
    Budget, append_owned_text, copy_owned_text, format_owned_text, retire_text, text_eq,
};
use crate::compiler_control::{
    CompilerControl, CompilerError, CompilerRequest, CompilerUsage, LOGICAL_NODE_BYTES,
};
use crate::diagnostics::Diagnostic;
use crate::lower::Lowered;
use crate::syntax::lexer::Lexed;
use crate::syntax::parser::Parsed;

/// Why a program could not be loaded, as data.
///
/// Loading fails before there is a file to put a span in, so this is not a
/// [Diagnostic], but a frontend that was asked for JSON still has to answer
/// in JSON, and prose on stderr is not an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadError {
    pub code: &'static str,
    pub path: String,
    pub message: String,
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for LoadError {}

impl LoadError {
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
    ) -> Result<LoadError, CompilerError> {
        control.poll()?;
        Ok(LoadError {
            code,
            path,
            message,
        })
    }

    #[cfg(not(target_family = "wasm"))]
    fn unreadable(path: &Path, error: std::io::Error) -> LoadError {
        LoadError {
            code: "cannot-read",
            path: path.display().to_string(),
            message: format!("cannot read {}: {error}", path.display()),
        }
    }

    fn unreadable_with_control(
        control: &CompilerControl,
        path: &Path,
        error: &std::io::Error,
    ) -> Result<LoadError, CompilerError> {
        Self::admit(control)?;
        let path = identity::path_text_with_control(control, path)?;
        let reason = controlled_io_error_reason(error);
        let message = format_owned_text(control, format_args!("cannot read {path}: {reason}"))?;
        Self::finish(control, "cannot-read", path, message)
    }

    #[cfg(not(target_family = "wasm"))]
    fn outside_root(path: &Path, root: &Path) -> LoadError {
        LoadError {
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
    ) -> Result<LoadError, CompilerError> {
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

    #[cfg(test)]
    #[cfg(unix)]
    fn invalid_module_path(path: &Path) -> LoadError {
        LoadError {
            code: "invalid-module-path",
            path: path.display().to_string(),
            message: format!(
                "module path has no valid Unicode filename stem: {}",
                path.display()
            ),
        }
    }

    fn invalid_module_path_with_control(
        control: &CompilerControl,
        path: &Path,
    ) -> Result<LoadError, CompilerError> {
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
    ) -> Result<LoadError, CompilerError> {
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
    ) -> Result<LoadError, CompilerError> {
        Self::admit(control)?;
        let root = identity::path_text_with_control(control, root)?;
        let message = format_owned_text(
            control,
            format_args!("no .wzi files under {root}/src or {root}/tests"),
        )?;
        Self::finish(control, "no-sources", root, message)
    }

    #[doc(hidden)]
    pub fn missing_buffer_with_request(
        request: &CompilerRequest,
        file: &str,
    ) -> Result<LoadError, CompilerError> {
        let control = request.control();
        Self::admit(control)?;
        let path = copy_owned_text(control, file)?;
        let message = format_owned_text(
            control,
            format_args!("virtual document `{file}` has no open buffer"),
        )?;
        Self::finish(control, "missing-buffer", path, message)
    }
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

fn scan_bytes(budget: &dyn Budget, bytes: usize) -> Result<(), CompilerError> {
    let bytes = u64::try_from(bytes).map_err(|_| budget.overflow_error())?;
    budget.work(
        bytes
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?,
    )
}

fn scan_pair(budget: &dyn Budget, left: usize, right: usize) -> Result<(), CompilerError> {
    let bytes = left
        .checked_add(right)
        .ok_or_else(|| budget.overflow_error())?;
    scan_bytes(budget, bytes)
}

fn path_file_stem_with_budget<'a>(
    budget: &dyn Budget,
    path: &'a Path,
) -> Result<Option<&'a OsStr>, CompilerError> {
    scan_bytes(budget, path.as_os_str().len())?;
    Ok(path.file_stem())
}

fn os_str_text_with_budget<'a>(
    budget: &dyn Budget,
    text: &'a OsStr,
) -> Result<Option<&'a str>, CompilerError> {
    scan_bytes(budget, text.len())?;
    Ok(text.to_str())
}

pub fn module_stem_text_with_request<'a>(
    request: &CompilerRequest,
    path: &'a Path,
) -> Result<Option<&'a str>, CompilerError> {
    let budget = request.control();
    let Some(stem) = path_file_stem_with_budget(budget, path)? else {
        return Ok(None);
    };
    os_str_text_with_budget(budget, stem)
}

pub fn module_path_text_with_request<'a>(
    request: &CompilerRequest,
    path: &'a Path,
) -> Result<&'a str, CompilerError> {
    scan_bytes(request.control(), path.as_os_str().len())?;
    path.to_str().ok_or_else(|| {
        stop_load_error(
            request,
            LoadError::invalid_module_path_with_control(request.control(), path),
        )
    })
}

pub fn path_display_with_request(
    request: &CompilerRequest,
    path: &Path,
) -> Result<String, CompilerError> {
    let meter = request.control();
    let mut remaining = path.as_os_str().as_encoded_bytes();
    let mut output = String::new();
    let mut capacity = 0;
    while !remaining.is_empty() {
        match std::str::from_utf8(remaining) {
            Ok(text) => {
                scan_bytes(meter, remaining.len())?;
                append_owned_text(meter, &mut output, &mut capacity, text)?;
                remaining = &[];
            }
            Err(error) => {
                let valid = error.valid_up_to();
                let invalid = error.error_len().unwrap_or(remaining.len() - valid);
                scan_bytes(
                    meter,
                    valid
                        .checked_add(invalid)
                        .ok_or_else(|| meter.overflow_error())?,
                )?;
                let text = std::str::from_utf8(&remaining[..valid])
                    .map_err(|_| meter.stop_error(CompilerError::Invalidated))?;
                append_owned_text(meter, &mut output, &mut capacity, text)?;
                append_owned_text(meter, &mut output, &mut capacity, "\u{fffd}")?;
                remaining = &remaining[valid + invalid..];
            }
        }
    }
    meter.poll()?;
    Ok(output)
}

pub(crate) fn path_extension_is_with_request(
    request: &CompilerRequest,
    path: &Path,
    expected: &str,
) -> Result<bool, CompilerError> {
    let budget = request.control();
    scan_bytes(budget, path.as_os_str().len())?;
    let Some(extension) = path.extension() else {
        return Ok(false);
    };
    scan_pair(budget, extension.len(), expected.len())?;
    Ok(extension == expected)
}

pub(crate) fn path_file_stem_is_with_request(
    request: &CompilerRequest,
    path: &Path,
    expected: &str,
) -> Result<bool, CompilerError> {
    let budget = request.control();
    let Some(stem) = path_file_stem_with_budget(budget, path)? else {
        return Ok(false);
    };
    scan_pair(budget, stem.len(), expected.len())?;
    Ok(stem == expected)
}

pub(crate) fn path_file_name_is_with_request(
    request: &CompilerRequest,
    path: &Path,
    expected: &str,
) -> Result<bool, CompilerError> {
    let budget = request.control();
    scan_bytes(budget, path.as_os_str().len())?;
    let Some(name) = path.file_name() else {
        return Ok(false);
    };
    scan_pair(budget, name.len(), expected.len())?;
    Ok(name == expected)
}

fn path_overflow(request: &CompilerRequest) -> CompilerError {
    request.fail(request.control().budget_error())
}

fn charge_path_allocation(request: &CompilerRequest, bytes: usize) -> Result<usize, CompilerError> {
    let capacity = bytes.max(4);
    let work = u64::try_from(bytes).map_err(|_| path_overflow(request))?;
    let work = work.checked_add(1).ok_or_else(|| path_overflow(request))?;
    let storage = u64::try_from(capacity).map_err(|_| path_overflow(request))?;
    let storage = storage
        .checked_add(LOGICAL_NODE_BYTES)
        .ok_or_else(|| path_overflow(request))?;
    request.control().charge(CompilerUsage {
        work,
        storage,
        ..CompilerUsage::default()
    })?;
    Ok(capacity)
}

fn prepare_path(request: &CompilerRequest, capacity: usize) -> Result<PathBuf, CompilerError> {
    request.poll()?;
    let mut output = PathBuf::new();
    output
        .try_reserve_exact(capacity)
        .map_err(|_| request.fail(CompilerError::AllocationFailed))?;
    request.poll()?;
    Ok(output)
}

#[doc(hidden)]
pub fn copy_path_with_request(
    request: &CompilerRequest,
    path: &Path,
) -> Result<PathBuf, CompilerError> {
    let capacity = charge_path_allocation(request, path.as_os_str().len())?;
    let mut output = prepare_path(request, capacity)?;
    output.push(path);
    request.poll()?;
    Ok(output)
}

pub(crate) fn join_path_with_request(
    request: &CompilerRequest,
    base: &Path,
    path: &Path,
) -> Result<PathBuf, CompilerError> {
    let bytes = base
        .as_os_str()
        .len()
        .checked_add(path.as_os_str().len())
        .and_then(|bytes| bytes.checked_add(1))
        .ok_or_else(|| path_overflow(request))?;
    let capacity = charge_path_allocation(request, bytes)?;
    let mut output = prepare_path(request, capacity)?;
    output.push(base);
    output.push(path);
    request.poll()?;
    Ok(output)
}

pub(crate) fn replace_file_name_with_request(
    request: &CompilerRequest,
    path: &Path,
    file_name: &OsStr,
) -> Result<PathBuf, CompilerError> {
    let bytes = path
        .as_os_str()
        .len()
        .checked_add(file_name.len())
        .and_then(|bytes| bytes.checked_add(1))
        .ok_or_else(|| path_overflow(request))?;
    let capacity = charge_path_allocation(request, bytes)?;
    let mut output = prepare_path(request, capacity)?;
    output.push(path);
    output.set_file_name(file_name);
    request.poll()?;
    Ok(output)
}

/// A retained directory capability for source loading without ambient path access.
#[cfg(not(target_family = "wasm"))]
pub struct ConfinedSourceRoot {
    named: PathBuf,
    ambient_base: PathBuf,
    directory: Dir,
}

#[cfg(not(target_family = "wasm"))]
impl ConfinedSourceRoot {
    pub fn open(root: &Path) -> Result<ConfinedSourceRoot, LoadError> {
        let ambient_base =
            std::env::current_dir().map_err(|error| LoadError::unreadable(root, error))?;
        let named = if root.is_absolute() {
            std::path::absolute(root)
        } else {
            std::path::absolute(ambient_base.join(root))
        }
        .map_err(|error| LoadError::unreadable(root, error))?;
        let directory = Dir::open_ambient_dir(&named, ambient_authority())
            .map_err(|error| LoadError::unreadable(root, error))?;
        if !directory
            .dir_metadata()
            .map_err(|error| LoadError::unreadable(root, error))?
            .is_dir()
        {
            return Err(LoadError::unreadable(
                root,
                std::io::Error::other("the confinement root is not a directory"),
            ));
        }
        Ok(ConfinedSourceRoot {
            named,
            ambient_base,
            directory,
        })
    }

    pub fn admit(&self, path: &Path) -> Result<(), LoadError> {
        self.relative(path).map(|_| ())
    }

    /// Checks a path under this root as part of a compiler request.
    pub fn admit_with_request(
        &self,
        request: &CompilerRequest,
        path: &Path,
    ) -> Result<(), CompilerError> {
        self.relative_with_request(request, path).map(|_| ())
    }

    fn relative(&self, path: &Path) -> Result<PathBuf, LoadError> {
        self.relative_path(path).map_err(|error| match error {
            RelativeError::Unreadable(error) => LoadError::unreadable(path, error),
            RelativeError::OutsideRoot => LoadError::outside_root(path, &self.named),
        })
    }

    fn relative_with_request(
        &self,
        request: &CompilerRequest,
        path: &Path,
    ) -> Result<PathBuf, CompilerError> {
        self.relative_path_with_request(request, path)
            .map_err(|error| {
                let error = match error {
                    RelativeWithRequestError::Compiler(error) => return error,
                    RelativeWithRequestError::OutsideRoot => {
                        LoadError::outside_root_with_control(request.control(), path, &self.named)
                    }
                };
                stop_load_error(request, error)
            })
    }

    fn relative_path(&self, path: &Path) -> Result<PathBuf, RelativeError> {
        if forbidden_windows_path(path) {
            return Err(RelativeError::OutsideRoot);
        }
        let absolute = if path.is_absolute() {
            std::path::absolute(path)
        } else {
            std::path::absolute(self.ambient_base.join(path))
        }
        .map_err(RelativeError::Unreadable)?;
        confined_relative(&absolute, &self.named).map_err(|()| RelativeError::OutsideRoot)
    }

    fn relative_path_with_request(
        &self,
        request: &CompilerRequest,
        path: &Path,
    ) -> Result<PathBuf, RelativeWithRequestError> {
        request.poll().map_err(RelativeWithRequestError::Compiler)?;
        scan_bytes(request.control(), path.as_os_str().len())
            .map_err(RelativeWithRequestError::Compiler)?;
        if forbidden_windows_path(path) {
            return Err(RelativeWithRequestError::OutsideRoot);
        }
        let absolute = absolute_path_with_request(request, path, &self.ambient_base)?;
        let relative = confined_relative_with_request(request, &absolute, &self.named);
        if request.poll().is_ok() {
            charge_path_retirement_walk(request).map_err(RelativeWithRequestError::Compiler)?;
        }
        relative
    }
}

#[cfg(not(target_family = "wasm"))]
enum RelativeError {
    Unreadable(std::io::Error),
    OutsideRoot,
}

#[cfg(not(target_family = "wasm"))]
enum RelativeWithRequestError {
    Compiler(CompilerError),
    OutsideRoot,
}

#[cfg(not(target_family = "wasm"))]
fn absolute_path_with_request(
    request: &CompilerRequest,
    path: &Path,
    ambient_base: &Path,
) -> Result<PathBuf, RelativeWithRequestError> {
    scan_bytes(request.control(), path.as_os_str().len())
        .map_err(RelativeWithRequestError::Compiler)?;
    let absolute = if path.is_absolute() {
        copy_path_with_request(request, path)
    } else {
        join_path_with_request(request, ambient_base, path)
    };
    absolute.map_err(RelativeWithRequestError::Compiler)
}

#[cfg(windows)]
fn confined_relative(path: &Path, root: &Path) -> Result<PathBuf, ()> {
    let path_components: Vec<_> = path.components().collect();
    let root_components: Vec<_> = root.components().collect();
    if path_components.len() < root_components.len()
        || !path_components
            .iter()
            .zip(&root_components)
            .all(|(path, root)| path.as_os_str().eq_ignore_ascii_case(root.as_os_str()))
    {
        return Err(());
    }
    Ok(path_components[root_components.len()..]
        .iter()
        .map(|component| component.as_os_str())
        .collect())
}

#[cfg(all(not(target_family = "wasm"), windows))]
fn confined_relative_with_request(
    request: &CompilerRequest,
    path: &Path,
    root: &Path,
) -> Result<PathBuf, RelativeWithRequestError> {
    let mut path_components = path.components();
    for root_component in root.components() {
        let Some(path_component) = path_components.next() else {
            return Err(RelativeWithRequestError::OutsideRoot);
        };
        scan_pair(
            request.control(),
            path_component.as_os_str().len(),
            root_component.as_os_str().len(),
        )
        .map_err(RelativeWithRequestError::Compiler)?;
        if !path_component
            .as_os_str()
            .eq_ignore_ascii_case(root_component.as_os_str())
        {
            return Err(RelativeWithRequestError::OutsideRoot);
        }
    }
    path_from_components_with_request(request, path_components)
        .map_err(RelativeWithRequestError::Compiler)
}

#[cfg(all(not(target_family = "wasm"), windows))]
fn path_from_components_with_request(
    request: &CompilerRequest,
    components: std::path::Components<'_>,
) -> Result<PathBuf, CompilerError> {
    let mut bytes = 0usize;
    for component in components.clone() {
        scan_bytes(request.control(), component.as_os_str().len())?;
        if bytes != 0 {
            bytes = bytes.checked_add(1).ok_or_else(|| path_overflow(request))?;
        }
        bytes = bytes
            .checked_add(component.as_os_str().len())
            .ok_or_else(|| path_overflow(request))?;
    }
    let capacity = charge_path_allocation(request, bytes)?;
    let mut output = PathBuf::new();
    output
        .try_reserve_exact(capacity)
        .map_err(|_| request.fail(CompilerError::AllocationFailed))?;
    for component in components {
        output.push(component.as_os_str());
    }
    request.poll()?;
    Ok(output)
}

#[cfg(all(not(target_family = "wasm"), not(windows)))]
fn confined_relative(path: &Path, root: &Path) -> Result<PathBuf, ()> {
    path.strip_prefix(root)
        .map(Path::to_path_buf)
        .map_err(|_| ())
}

#[cfg(all(not(target_family = "wasm"), not(windows)))]
fn confined_relative_with_request(
    request: &CompilerRequest,
    path: &Path,
    root: &Path,
) -> Result<PathBuf, RelativeWithRequestError> {
    scan_pair(
        request.control(),
        path.as_os_str().len(),
        root.as_os_str().len(),
    )
    .map_err(RelativeWithRequestError::Compiler)?;
    let relative = path
        .strip_prefix(root)
        .map_err(|_| RelativeWithRequestError::OutsideRoot)?;
    copy_path_with_request(request, relative).map_err(RelativeWithRequestError::Compiler)
}

#[cfg(all(not(target_family = "wasm"), windows))]
fn forbidden_windows_path(path: &Path) -> bool {
    use std::path::{Component, Prefix};

    match path.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(_) => !path.is_absolute(),
            Prefix::Verbatim(_)
            | Prefix::VerbatimUNC(_, _)
            | Prefix::VerbatimDisk(_)
            | Prefix::DeviceNS(_)
            | Prefix::UNC(_, _) => true,
        },
        _ => false,
    }
}

#[cfg(all(not(target_family = "wasm"), not(windows)))]
fn forbidden_windows_path(_path: &Path) -> bool {
    false
}

#[derive(Clone)]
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

/// What the prelude is called, as a module and as a file.
///
/// This is a reserved display name, not the prelude's identity. Prelude status
/// is private metadata, so a host path or raw checker module cannot forge it.
pub const PRELUDE: &str = "<prelude>";

fn prelude_position(
    budget: &dyn Budget,
    modules: &[ModuleData],
) -> Result<Option<usize>, CompilerError> {
    for (index, module) in modules.iter().enumerate() {
        budget.work(1)?;
        if module.is_prelude() {
            return Ok(Some(index));
        }
    }
    Ok(None)
}

fn standard_position(
    budget: &dyn Budget,
    modules: &[ModuleData],
    name: &str,
) -> Result<Option<usize>, CompilerError> {
    for (index, module) in modules.iter().enumerate() {
        budget.work(1)?;
        if module.is_standard() && text_eq(budget, &module.name, name)? {
            return Ok(Some(index));
        }
    }
    Ok(None)
}

fn append_filename_diagnostic(
    budget: &dyn Budget,
    diagnostics: &mut check::FilenameDiagnostics,
    module: usize,
    path: &str,
) -> Result<(), CompilerError> {
    if is_virtual_uri_with_budget(budget, path)? {
        return Ok(());
    }
    let path = Path::new(path);
    let Some(stem) = path_file_stem_with_budget(budget, path)? else {
        return Ok(());
    };
    let Some(stem) = os_str_text_with_budget(budget, stem)? else {
        return Ok(());
    };
    if crate::naming::is_canonical_in(budget, stem, crate::naming::NameClass::Snake)? {
        return Ok(());
    }
    let canonical = crate::naming::canonicalize_in(budget, stem, crate::naming::NameClass::Snake)?;
    diagnostics.push_noncanonical(budget, module, stem, canonical)
}

pub(crate) fn check_modules_inner(
    budget: &dyn Budget,
    modules: &[ModuleData],
    entry: usize,
    fallback_prelude: Option<&ModuleData>,
) -> Result<check::PreparedChecked, CompilerError> {
    check_modules_inner_with_inference(budget, modules, entry, fallback_prelude, None)
}

#[cfg(test)]
pub(crate) fn check_modules_recording_inner(
    budget: &dyn Budget,
    modules: &[ModuleData],
    entry: usize,
    fallback_prelude: Option<&ModuleData>,
    previous: Option<&check::InferenceArchive>,
    counters: &check::InferenceCounters,
    output: &mut Option<check::InferenceArchive>,
) -> Result<check::PreparedChecked, CompilerError> {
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

pub(crate) fn check_modules_recording_with_world_inner(
    budget: &dyn Budget,
    modules: &[ModuleData],
    entry: usize,
    fallback_prelude: Option<&ModuleData>,
    previous: (
        Option<&check::InferenceArchive>,
        Option<(&check::Checked, &[ModuleData])>,
    ),
    counters: &check::InferenceCounters,
    output: &mut Option<check::InferenceArchive>,
) -> Result<check::PreparedChecked, CompilerError> {
    let fallback = if prelude_position(budget, modules)?.is_none() {
        fallback_prelude
    } else {
        None
    };
    check::with_inference_sources(budget, modules, fallback, |sources| {
        let mut inference = check::InferenceRequest {
            sources,
            previous: previous.0,
            previous_world: previous
                .1
                .map(|(checked, previous_modules)| check::WorldReuse {
                    checked,
                    previous_modules,
                    modules,
                    fallback,
                }),
            counters,
            output: None,
        };
        let result = check_modules_inner_with_inference(
            budget,
            modules,
            entry,
            fallback_prelude,
            Some(&mut inference),
        );
        *output = inference.output;
        result
    })
}

fn check_modules_inner_with_inference(
    budget: &dyn Budget,
    modules: &[ModuleData],
    entry: usize,
    fallback_prelude: Option<&ModuleData>,
    inference: Option<&mut check::InferenceRequest<'_>>,
) -> Result<check::PreparedChecked, CompilerError> {
    let mut refs = check::ModuleReferences::new(budget)?;
    for module in modules {
        refs.push(budget, &module.name, module.ast())?;
    }
    let (prelude, bound_fallback) = match prelude_position(budget, modules)? {
        Some(prelude) => (prelude, None),
        None => {
            let Some(prelude) = fallback_prelude else {
                return Err(budget.stop_error(CompilerError::Invalidated));
            };
            budget.work(1)?;
            if !prelude.is_prelude() {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
            let prelude_index = refs.as_slice().len();
            refs.push(budget, PRELUDE, prelude.ast())?;
            (prelude_index, Some(prelude))
        }
    };
    let standard = check::StandardModules {
        prelude,
        json: standard_position(budget, modules, crate::standard::JSON.name)?,
    };
    let result = match inference {
        Some(inference) => check::check_loaded_program_recording(
            budget,
            refs.as_slice(),
            entry,
            standard,
            inference,
        ),
        None => check::check_loaded_program(budget, refs.as_slice(), entry, standard),
    };
    let checked = refs.finish_checked(budget, result)?;
    let checked = checked.with_filename_diagnostics(budget, |diagnostics| {
        for (index, module) in modules.iter().enumerate() {
            budget.work(1)?;
            if module.is_standard() {
                continue;
            }
            append_filename_diagnostic(budget, diagnostics, index, &module.path)?;
        }
        Ok(())
    })?;
    checked.bind_execution_modules(budget, modules, bound_fallback)
}

#[cfg(test)]
#[cfg(unix)]
fn module_name(path: &Path) -> Result<String, LoadError> {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .map(str::to_string)
        .ok_or_else(|| LoadError::invalid_module_path(path))
}

fn module_name_with_request(
    request: &CompilerRequest,
    path: &Path,
    failure: loading::LoadFailure,
) -> Result<String, CompilerError> {
    let stem = module_stem_text_with_request(request, path)?;
    let Some(stem) = stem else {
        return Err(failure.resolve(
            request,
            LoadError::invalid_module_path_with_control(request.control(), path),
        ));
    };
    copy_owned_text(request.control(), stem)
}

pub(super) fn charge_path_retirement_walk(request: &CompilerRequest) -> Result<(), CompilerError> {
    request.work(1)
}

/// A project-local module named by an import, whether the path names the
/// module or a type inside it ([ADR-0093]).
pub(crate) fn local_imports(
    request: &CompilerRequest,
    module: &ast::Module,
) -> Result<Vec<String>, CompilerError> {
    let control = request.control();
    control.work(1)?;
    let mut imports = Vec::new();
    let mut capacity = 0;
    for item in &module.items {
        control.charge_work(1)?;
        let ast::Item::Import(import) = item else {
            continue;
        };
        let name = match import.path.as_slice() {
            [name] => name,
            [name, ty] => {
                if !crate::naming::is_canonical_in(
                    control,
                    &ty.text,
                    crate::naming::NameClass::UpperCamel,
                )? {
                    continue;
                }
                name
            }
            _ => continue,
        };
        control.charge_storage(LOGICAL_NODE_BYTES)?;
        let name = copy_owned_text(control, &name.text)?;
        let required = imports
            .len()
            .checked_add(1)
            .ok_or_else(|| control.stop_error(control.budget_error()))?;
        control.reserve_vec(&mut imports, &mut capacity, required)?;
        imports.push(name);
    }
    control.poll()?;
    Ok(imports)
}

#[cfg(test)]
mod tests;
