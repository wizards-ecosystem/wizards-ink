//! Loading a program from disk: the entry file plus project-local imports
//! (`import name as local_name` → `name.wzi` beside the importer, or in a sibling `src/`).

mod analysis;
mod identity;
mod loading;
mod materialize;
mod provenance;
mod read;

pub use analysis::{
    analyze_source, analyze_source_with_request, check_modules, check_modules_with_request,
    with_prelude, with_prelude_with_request,
};
pub(crate) use analysis::{
    check_modules_in, input as module_input, prelude as prelude_with_request, prelude_input,
    reanalyze_source,
};
#[cfg(test)]
use identity::file_key_for;
pub(crate) use identity::file_key_with_budget;
pub use identity::{file_key, file_key_with_request, is_virtual_uri, same_file};
pub(crate) use loading::{
    append_prelude_with_analyzer, append_prelude_with_analyzer_capacity,
    load_program_with_analyzer, load_project_with_analyzer,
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

use std::path::Path;
#[cfg(not(target_family = "wasm"))]
use std::path::PathBuf;
use std::sync::Arc;

#[cfg(not(target_family = "wasm"))]
use cap_std::ambient_authority;
#[cfg(not(target_family = "wasm"))]
use cap_std::fs::Dir;

use crate::ast;
use crate::check::{self, Checked};
use crate::compiler_control::{CompilerError, CompilerRequest, LOGICAL_NODE_BYTES};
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
    fn unreadable(path: &Path, error: std::io::Error) -> LoadError {
        LoadError {
            code: "cannot-read",
            path: path.display().to_string(),
            message: format!("cannot read {}: {error}", path.display()),
        }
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
}

/// A retained directory capability for source loading without ambient path access.
#[cfg(not(target_family = "wasm"))]
pub struct ConfinedSourceRoot {
    named: PathBuf,
    directory: Dir,
}

#[cfg(not(target_family = "wasm"))]
impl ConfinedSourceRoot {
    pub fn open(root: &Path) -> Result<ConfinedSourceRoot, LoadError> {
        let named =
            std::path::absolute(root).map_err(|error| LoadError::unreadable(root, error))?;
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
        Ok(ConfinedSourceRoot { named, directory })
    }

    pub fn admit(&self, path: &Path) -> Result<(), LoadError> {
        self.relative(path).map(|_| ())
    }

    fn relative(&self, path: &Path) -> Result<PathBuf, LoadError> {
        if forbidden_windows_path(path) {
            return Err(LoadError::outside_root(path, &self.named));
        }
        let absolute =
            std::path::absolute(path).map_err(|error| LoadError::unreadable(path, error))?;
        confined_relative(&absolute, &self.named)
            .map_err(|_| LoadError::outside_root(path, &self.named))
    }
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

#[cfg(all(not(target_family = "wasm"), not(windows)))]
fn confined_relative(path: &Path, root: &Path) -> Result<PathBuf, ()> {
    path.strip_prefix(root)
        .map(Path::to_path_buf)
        .map_err(|_| ())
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
    prelude: bool,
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
        self.prelude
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

pub(crate) fn check_modules_inner(
    budget: &dyn crate::compiler_control::materialize::Budget,
    modules: &[ModuleData],
    entry: usize,
    fallback_prelude: Option<&ModuleData>,
) -> Result<Checked, CompilerError> {
    use crate::compiler_control::materialize::{copy_text, reserve_vec};
    let mut refs = Vec::new();
    reserve_vec(budget, &mut refs, &mut 0, modules.len())?;
    for module in modules {
        budget.work(1)?;
        budget.nodes(1)?;
        refs.push((copy_text(budget, &module.name)?, module.ast()));
    }
    let mut checked = match modules.iter().position(ModuleData::is_prelude) {
        Some(prelude) => check::check_loaded_program(budget, &refs, entry, prelude)?,
        None => {
            let prelude = fallback_prelude
                .filter(|module| module.is_prelude())
                .ok_or(CompilerError::Invalidated)?;
            check::check_program_with_prelude(budget, &refs, entry, prelude.ast())?
        }
    };
    for (index, module) in modules.iter().enumerate() {
        if module.is_prelude() {
            continue;
        }
        if is_virtual_uri(&module.path) {
            continue;
        }
        let stem = Path::new(&module.path)
            .file_stem()
            .map(|stem| stem.to_string_lossy());
        let Some(stem) = stem else {
            continue;
        };
        if crate::naming::is_canonical(&stem, crate::naming::NameClass::Snake) {
            continue;
        }
        let message = match crate::naming::canonicalize(&stem, crate::naming::NameClass::Snake) {
            Some(canonical) => format!(
                "`{stem}` is not a canonical module filename; use `{canonical}.wzi` (snake_case)"
            ),
            None => format!("`{stem}` is not a canonical module filename (snake_case)"),
        };
        checked.module_tables[index]
            .diagnostics
            .push(Diagnostic::error(
                "noncanonical-name",
                crate::span::Span::new(0, 0),
                message,
            ));
    }
    checked.bind_execution_modules(budget, modules)?;
    Ok(checked)
}

fn module_name(path: &Path) -> Result<String, LoadError> {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .map(str::to_string)
        .ok_or_else(|| LoadError::invalid_module_path(path))
}

/// A project-local module named by an import, whether the path names the
/// module or a type inside it ([ADR-0093]).
pub(crate) fn local_imports(
    request: &CompilerRequest,
    module: &ast::Module,
) -> Result<Vec<String>, CompilerError> {
    let control = request.control();
    let mut imports = Vec::new();
    let mut capacity = 0;
    for item in &module.items {
        control.charge_work(1)?;
        let ast::Item::Import(import) = item else {
            continue;
        };
        let name = match import.path.as_slice() {
            [name] => name,
            [name, ty]
                if crate::naming::is_canonical(&ty.text, crate::naming::NameClass::UpperCamel) =>
            {
                name
            }
            _ => continue,
        };
        control.charge_storage(LOGICAL_NODE_BYTES)?;
        let name = control.copy_text(&name.text)?;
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
mod tests {
    use super::{PRELUDE, analyze_source, file_key_for, is_virtual_uri, with_prelude};

    #[cfg(windows)]
    #[test]
    fn confined_sources_reject_windows_namespaces_before_filesystem_access() {
        for path in [
            r"\\server\share\source.wzi",
            r"\\?\UNC\server\share\source.wzi",
            r"\\.\COM1",
            r"\\?\C:\repo\source.wzi",
            r"\\?\GLOBALROOT\Device\HarddiskVolume1\source.wzi",
            r"C:source.wzi",
        ] {
            assert!(
                super::forbidden_windows_path(std::path::Path::new(path)),
                "{path}"
            );
        }
        assert!(!super::forbidden_windows_path(std::path::Path::new(
            r"C:\repo\source.wzi"
        )));
        assert!(!super::forbidden_windows_path(std::path::Path::new(
            r"src\source.wzi"
        )));
        assert_eq!(
            super::confined_relative(
                std::path::Path::new(r"C:\REPO\src\source.wzi"),
                std::path::Path::new(r"c:\repo"),
            ),
            Ok(std::path::PathBuf::from(r"src\source.wzi"))
        );
        assert!(
            super::confined_relative(
                std::path::Path::new(r"C:\repository\source.wzi"),
                std::path::Path::new(r"c:\repo"),
            )
            .is_err()
        );
    }

    #[test]
    fn file_identity_follows_the_target_filesystem() {
        assert_eq!(
            file_key_for(r".\A\b.wzi", true),
            file_key_for("a/b.wzi", true)
        );
        assert_ne!(
            file_key_for(r"A\b.wzi", false),
            file_key_for("a/b.wzi", false)
        );
        assert_ne!(
            file_key_for("A/b.wzi", false),
            file_key_for("a/b.wzi", false)
        );
        assert_eq!(
            file_key_for("A/./nested//file.wzi/", true),
            file_key_for("a/nested/file.wzi", true)
        );
        assert_eq!(
            file_key_for("A/./nested//file.wzi/", false),
            file_key_for("A/nested/file.wzi", false)
        );
    }

    #[test]
    fn a_virtual_uri_is_not_rewritten_as_a_path() {
        assert!(is_virtual_uri("untitled:Untitled-1"));
        assert!(is_virtual_uri("vscode-notebook-cell:/Book/Cell%201"));
        assert!(!is_virtual_uri("file:///tmp/main.wzi"));
        assert!(!is_virtual_uri("C:/src/main.wzi"));
        assert_ne!(
            file_key_for("untitled:Buffer", true),
            file_key_for("untitled:buffer", true)
        );
    }

    #[test]
    fn the_prelude_display_name_and_path_cannot_forge_prelude_status() {
        let user = analyze_source(
            PRELUDE,
            PRELUDE,
            "fn main() { let numbers: List<Int> = filled(1, 7) }\n".to_string(),
        )
        .unwrap();
        assert!(!user.is_prelude());

        let modules = with_prelude(vec![user]).unwrap();
        assert_eq!(modules.len(), 2);
        assert!(!modules[0].is_prelude());
        assert!(modules[1].is_prelude());

        let checked =
            crate::check::check_program(&[(PRELUDE.to_string(), modules[0].ast())], 0).unwrap();
        assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    }

    /// The loader's contract, checked without a filesystem: a filename whose
    /// stem is not valid Unicode is `invalid-module-path`, never a lossy name.
    #[cfg(unix)]
    #[test]
    fn a_non_unicode_stem_is_an_invalid_module_path() {
        use std::os::unix::ffi::OsStrExt;

        let path = std::path::Path::new(std::ffi::OsStr::from_bytes(b"src/bad\xff.wzi"));
        let error = super::module_name(path).expect_err("no module identity");
        assert_eq!(error.code, "invalid-module-path");
        assert_eq!(
            super::module_name(std::path::Path::new("src/good.wzi")).expect("a stem"),
            "good"
        );
    }
}
