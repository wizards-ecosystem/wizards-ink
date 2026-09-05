//! Loading a program from disk: the entry file plus project-local imports
//! (`import name as local_name` → `name.wzi` beside the importer, or in a sibling `src/`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(not(target_family = "wasm"))]
use cap_std::ambient_authority;
#[cfg(not(target_family = "wasm"))]
use cap_std::fs::Dir;

use crate::ast;
use crate::check::{self, Checked};
use crate::diagnostics::Diagnostic;
use crate::lower::{self, Lowered};
use crate::syntax::lexer::{self, Lexed};
use crate::syntax::parser::{self, Parsed};

/// Why a program could not be loaded, as data.
///
/// Loading fails before there is a file to put a span in, so this is not a
/// [Diagnostic] — but a frontend that was asked for JSON still has to answer
/// in JSON, and prose on stderr is not an answer.
#[derive(Debug, Clone)]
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

trait SourceAccess {
    fn entries(&self, directory: &Path) -> Result<Option<Vec<PathBuf>>, LoadError>;
    fn read_to_string(&self, path: &Path) -> Result<String, LoadError>;
}

struct AmbientSourceAccess;

impl SourceAccess for AmbientSourceAccess {
    fn entries(&self, directory: &Path) -> Result<Option<Vec<PathBuf>>, LoadError> {
        let entries = match std::fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(LoadError::unreadable(directory, error)),
        };
        let mut paths = Vec::new();
        for entry in entries {
            paths.push(
                entry
                    .map_err(|error| LoadError::unreadable(directory, error))?
                    .path(),
            );
        }
        Ok(Some(paths))
    }

    fn read_to_string(&self, path: &Path) -> Result<String, LoadError> {
        std::fs::read_to_string(path).map_err(|error| LoadError::unreadable(path, error))
    }
}

#[cfg(not(target_family = "wasm"))]
impl SourceAccess for ConfinedSourceRoot {
    fn entries(&self, directory: &Path) -> Result<Option<Vec<PathBuf>>, LoadError> {
        let relative = self.relative(directory)?;
        let entries = match self.directory.read_dir(relative) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(LoadError::unreadable(directory, error)),
        };
        let mut paths = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| LoadError::unreadable(directory, error))?;
            paths.push(directory.join(entry.file_name()));
        }
        Ok(Some(paths))
    }

    fn read_to_string(&self, path: &Path) -> Result<String, LoadError> {
        let relative = self.relative(path)?;
        self.directory
            .read_to_string(relative)
            .map_err(|error| LoadError::unreadable(path, error))
    }
}

#[derive(Clone)]
pub struct ModuleData {
    pub name: String,
    pub path: String,
    pub source: String,
    pub lexed: Arc<Lexed>,
    pub parsed: Arc<Parsed>,
    pub(crate) lowered: Arc<Lowered>,
    execution_identity: Arc<()>,
    prelude: bool,
}

impl ModuleData {
    pub(crate) fn from_analysis(
        name: String,
        path: String,
        source: String,
        lexed: Arc<Lexed>,
        parsed: Arc<Parsed>,
        lowered: Arc<Lowered>,
        prelude: bool,
    ) -> ModuleData {
        ModuleData {
            name,
            path,
            source,
            lexed,
            parsed,
            lowered,
            execution_identity: Arc::new(()),
            prelude,
        }
    }

    pub fn ast(&self) -> &ast::Module {
        &self.lowered.module
    }

    pub fn unit(&self) -> crate::interp::ModuleUnit<'_> {
        crate::interp::ModuleUnit::bound(self)
    }

    pub(crate) fn execution_identity(&self) -> &Arc<()> {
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

/// A stable identity key for a file name supplied by a frontend.
pub fn file_key(file: &str) -> String {
    file_key_for(file, cfg!(windows))
}

pub fn same_file(left: &str, right: &str) -> bool {
    file_key(left) == file_key(right)
}

/// Non-file document URIs are document identities, not filesystem paths.
pub fn is_virtual_uri(text: &str) -> bool {
    let Some(colon) = text.find(':') else {
        return false;
    };
    if colon == 1 && text.as_bytes()[0].is_ascii_alphabetic() {
        return false;
    }
    let scheme = &text[..colon];
    !scheme.eq_ignore_ascii_case("file")
        && !scheme.is_empty()
        && scheme.as_bytes()[0].is_ascii_alphabetic()
        && scheme
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
}

fn file_key_for(file: &str, windows: bool) -> String {
    if is_virtual_uri(file) {
        return format!("u\0{file}");
    }
    let mut path = if windows {
        file.replace('\\', "/")
    } else {
        file.to_string()
    };
    let unc = path.starts_with("//");
    let rooted = path.starts_with('/');
    let drive_rooted =
        windows && path.as_bytes().get(1) == Some(&b':') && path.as_bytes().get(2) == Some(&b'/');
    let body = path
        .split('/')
        .filter(|component| !component.is_empty() && *component != ".")
        .collect::<Vec<_>>()
        .join("/");
    path = if unc {
        format!("//{body}")
    } else if rooted {
        format!("/{body}")
    } else {
        body
    };
    if drive_rooted && path.ends_with(':') {
        path.push('/');
    }
    if windows {
        path.make_ascii_lowercase();
    }
    format!("p\0{path}")
}

/// Library functions written in Wizzy, compiled with every program.
///
/// A prelude function is an ordinary function: its effects are inferred, and a
/// callback it takes runs on the Wizzy stack rather than the host's, which is
/// what lets a callback block ([docs/design/concurrency.md]).
pub(crate) fn prelude() -> ModuleData {
    let mut module = analyze_source(PRELUDE, PRELUDE, include_str!("prelude.wzi").to_string());
    module.prelude = true;
    module
}

/// Every module of a program: what was asked for, and the prelude behind it.
///
/// The prelude goes last so the entry module keeps its index, and adding it
/// twice is not a thing that happens — every way of assembling a program ends
/// up here.
pub fn with_prelude(mut modules: Vec<ModuleData>) -> Vec<ModuleData> {
    if !modules.iter().any(|m| m.is_prelude()) {
        modules.push(prelude());
    }
    modules
}

pub fn analyze_source(name: &str, path: &str, source: String) -> ModuleData {
    let lexed = Arc::new(lexer::lex(&source));
    let parsed = Arc::new(parser::parse(&source, &lexed));
    let lowered = Arc::new(lower::lower(&source, &lexed, &parsed.tree));
    ModuleData::from_analysis(
        name.to_string(),
        path.to_string(),
        source,
        lexed,
        parsed,
        lowered,
        false,
    )
}

pub(crate) fn reanalyze_source(
    module: &ModuleData,
    name: &str,
    path: &str,
    source: String,
) -> ModuleData {
    if module.is_prelude() {
        prelude()
    } else {
        analyze_source(name, path, source)
    }
}

/// Loads the entry file and, transitively, every project-local import that
/// exists on disk. Missing modules surface as `unknown-module` at check time.
/// The entry module is always first.
pub fn load_program(entry: &Path) -> Result<Vec<ModuleData>, LoadError> {
    load_program_with_sources(entry, &[])
}

/// Loads a program while preferring editor-held source for matching files.
pub fn load_program_with_sources(
    entry: &Path,
    sources: &[(String, String)],
) -> Result<Vec<ModuleData>, LoadError> {
    load_program_with_analyzer(entry, sources, &mut direct_analysis)
}

pub(crate) fn load_program_with_analyzer(
    entry: &Path,
    sources: &[(String, String)],
    analyze: &mut impl FnMut(&str, &str, String, bool) -> ModuleData,
) -> Result<Vec<ModuleData>, LoadError> {
    load_program_with_access(entry, sources, &AmbientSourceAccess, analyze)
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn load_program_confined_with_analyzer(
    root: &ConfinedSourceRoot,
    entry: &Path,
    sources: &[(String, String)],
    analyze: &mut impl FnMut(&str, &str, String, bool) -> ModuleData,
) -> Result<Vec<ModuleData>, LoadError> {
    load_program_with_access(entry, sources, root, analyze)
}

fn load_program_with_access(
    entry: &Path,
    sources: &[(String, String)],
    access: &impl SourceAccess,
    analyze: &mut impl FnMut(&str, &str, String, bool) -> ModuleData,
) -> Result<Vec<ModuleData>, LoadError> {
    let source = read_source(entry, sources, access)?;
    let name = module_name(entry)?;
    let entry_module = analyze(&name, &entry.display().to_string(), source, false);

    // A bare `main.wzi` has the parent `""`, which `read_dir` cannot open.
    let dir = entry
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut search_dirs: Vec<PathBuf> = vec![dir.to_path_buf()];
    if dir.file_name().is_some_and(|n| n == "tests")
        && let Some(root) = dir.parent()
    {
        search_dirs.push(root.join("src"));
    }

    let entry_matches = find_modules(&search_dirs, &name, sources, access)?;
    if entry_matches.len() > 1 {
        return Err(duplicate_module(
            &name,
            &entry_matches[0],
            &entry_matches[1],
        ));
    }

    let mut modules = vec![entry_module];
    let mut loaded: HashSet<String> = HashSet::from([name]);
    let mut cursor = 0;
    while cursor < modules.len() {
        let wanted = local_imports(&modules[cursor].lowered.module);
        cursor += 1;
        for import in wanted {
            if loaded.contains(&import) {
                continue;
            }
            let mut matches = find_modules(&search_dirs, &import, sources, access)?;
            if matches.len() > 1 {
                return Err(duplicate_module(&import, &matches[0], &matches[1]));
            }
            let Some(path) = matches.pop() else {
                continue;
            };
            let source = read_source(&path, sources, access)?;
            loaded.insert(import.clone());
            modules.push(analyze(&import, &path.display().to_string(), source, false));
        }
    }
    append_prelude(&mut modules, analyze);
    Ok(modules)
}

fn find_modules(
    search_dirs: &[PathBuf],
    name: &str,
    sources: &[(String, String)],
    access: &impl SourceAccess,
) -> Result<Vec<PathBuf>, LoadError> {
    let mut matches = Vec::new();
    for dir in search_dirs {
        if let Some(path) = find_module(dir, name, sources, access)?
            && !matches
                .iter()
                .any(|known: &PathBuf| same_file(&known.to_string_lossy(), &path.to_string_lossy()))
        {
            matches.push(path);
        }
    }
    Ok(matches)
}

fn duplicate_module(name: &str, first: &Path, second: &Path) -> LoadError {
    LoadError {
        code: "duplicate-module",
        path: second.display().to_string(),
        message: format!(
            "two files are both module `{name}`: {} and {}; an `import {name}` cannot say which",
            first.display(),
            second.display()
        ),
    }
}

/// `dir/import.wzi`, matching the path exactly and independent of its binding.
///
/// Asking the filesystem whether the path exists asks the *filesystem's* idea
/// of a name: NTFS says yes to `A.wzi` for `a.wzi`, so `import A` found `a.wzi`
/// and registered it under `A` — while loading the same tree as a project named
/// it `a` from the file, and the two never agreed. Worse, it let a program
/// compile here and fail on Linux. Reading the directory and comparing stems
/// asks Wizzy's idea of a name, which is the same everywhere.
fn find_module(
    dir: &Path,
    import: &str,
    sources: &[(String, String)],
    access: &impl SourceAccess,
) -> Result<Option<PathBuf>, LoadError> {
    let disk = match access.entries(dir)? {
        Some(entries) => {
            let mut found = None;
            for path in entries {
                if path.extension().is_some_and(|extension| extension == "wzi")
                    && path.file_stem().is_some_and(|stem| stem == import)
                {
                    found = Some(path);
                    break;
                }
            }
            found
        }
        None => None,
    };
    Ok(disk.or_else(|| {
        sources.iter().find_map(|(file, _)| {
            if is_virtual_uri(file) {
                return None;
            }
            let path = Path::new(file);
            (path.extension().is_some_and(|extension| extension == "wzi")
                && path.file_stem().is_some_and(|stem| stem == import)
                && path.parent().is_some_and(|parent| {
                    same_file(&parent.to_string_lossy(), &dir.to_string_lossy())
                }))
            .then(|| path.to_path_buf())
        })
    }))
}

/// Loads a whole project directory: every `.wzi` under `src/` and `tests/`.
/// The entry is `src/main.wzi` when present, otherwise the first module.
pub fn load_project(root: &Path) -> Result<(Vec<ModuleData>, usize), LoadError> {
    load_project_with_sources(root, &[])
}

/// Loads a project while including unsaved `.wzi` buffers under `src/` and `tests/`.
pub fn load_project_with_sources(
    root: &Path,
    sources: &[(String, String)],
) -> Result<(Vec<ModuleData>, usize), LoadError> {
    load_project_with_analyzer(root, sources, &mut direct_analysis)
}

pub(crate) fn load_project_with_analyzer(
    root: &Path,
    sources: &[(String, String)],
    analyze: &mut impl FnMut(&str, &str, String, bool) -> ModuleData,
) -> Result<(Vec<ModuleData>, usize), LoadError> {
    load_project_with_access(root, sources, &AmbientSourceAccess, analyze)
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn load_project_confined_with_analyzer(
    confined: &ConfinedSourceRoot,
    root: &Path,
    sources: &[(String, String)],
    analyze: &mut impl FnMut(&str, &str, String, bool) -> ModuleData,
) -> Result<(Vec<ModuleData>, usize), LoadError> {
    load_project_with_access(root, sources, confined, analyze)
}

fn load_project_with_access(
    root: &Path,
    sources: &[(String, String)],
    access: &impl SourceAccess,
    analyze: &mut impl FnMut(&str, &str, String, bool) -> ModuleData,
) -> Result<(Vec<ModuleData>, usize), LoadError> {
    let mut modules = Vec::new();
    for dir in ["src", "tests"] {
        let dir = root.join(dir);
        let buffered = sources.iter().any(|(file, _)| {
            Path::new(file)
                .parent()
                .is_some_and(|parent| same_file(&parent.to_string_lossy(), &dir.to_string_lossy()))
        });
        let entries = access.entries(&dir)?;
        if entries.is_none() && !buffered {
            continue;
        }
        let mut paths: Vec<PathBuf> = {
            let mut paths = Vec::new();
            for path in entries.into_iter().flatten() {
                if path.extension().is_some_and(|extension| extension == "wzi") {
                    paths.push(path);
                }
            }
            paths
        };
        for (file, _) in sources {
            if is_virtual_uri(file) {
                continue;
            }
            let path = Path::new(file);
            if path.extension().is_some_and(|extension| extension == "wzi")
                && path.parent().is_some_and(|parent| {
                    same_file(&parent.to_string_lossy(), &dir.to_string_lossy())
                })
                && !paths
                    .iter()
                    .any(|known| same_file(&known.to_string_lossy(), &path.to_string_lossy()))
            {
                paths.push(path.to_path_buf());
            }
        }
        paths.sort_by_key(|path| file_key(&path.to_string_lossy()));
        for path in paths {
            let name = module_name(&path)?;
            // Two files of the same name are one module name, and an `import`
            // of it can only mean one of them. Both used to load and the later
            // one won, so a program in `src/` silently ran the copy in
            // `tests/`.
            if let Some(first) = modules.iter().find(|m: &&ModuleData| m.name == name) {
                return Err(duplicate_module(&name, Path::new(&first.path), &path));
            }
            let source = read_source(&path, sources, access)?;
            modules.push(analyze(&name, &path.display().to_string(), source, false));
        }
    }
    if modules.is_empty() {
        return Err(LoadError {
            code: "no-sources",
            path: root.display().to_string(),
            message: format!(
                "no .wzi files under {}/src or {}/tests",
                root.display(),
                root.display()
            ),
        });
    }
    let entry = modules.iter().position(|m| m.name == "main").unwrap_or(0);
    append_prelude(&mut modules, analyze);
    Ok((modules, entry))
}

fn direct_analysis(name: &str, path: &str, source: String, is_prelude: bool) -> ModuleData {
    let mut module = analyze_source(name, path, source);
    module.prelude = is_prelude;
    module
}

fn append_prelude(
    modules: &mut Vec<ModuleData>,
    analyze: &mut impl FnMut(&str, &str, String, bool) -> ModuleData,
) {
    if !modules.iter().any(ModuleData::is_prelude) {
        modules.push(analyze(
            PRELUDE,
            PRELUDE,
            include_str!("prelude.wzi").to_string(),
            true,
        ));
    }
}

fn read_source(
    path: &Path,
    sources: &[(String, String)],
    access: &impl SourceAccess,
) -> Result<String, LoadError> {
    if let Some((_, source)) = sources
        .iter()
        .find(|(file, _)| same_file(file, &path.to_string_lossy()))
    {
        return Ok(source.clone());
    }
    access.read_to_string(path)
}

pub fn check_modules(modules: &[ModuleData], entry: usize) -> Checked {
    let refs: Vec<(String, &ast::Module)> = modules
        .iter()
        .map(|m| (m.name.clone(), &m.lowered.module))
        .collect();
    let mut checked = match modules.iter().position(ModuleData::is_prelude) {
        Some(prelude) => check::check_loaded_program(&refs, entry, prelude),
        None => check::check_program(&refs, entry),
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
    checked.bind_execution_modules(modules);
    checked
}

fn module_name(path: &Path) -> Result<String, LoadError> {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .map(str::to_string)
        .ok_or_else(|| LoadError::invalid_module_path(path))
}

/// A project-local module named by an import, whether the path names the
/// module or a type inside it ([ADR-0093]).
pub(crate) fn local_imports(module: &ast::Module) -> Vec<String> {
    module
        .items
        .iter()
        .filter_map(|item| match item {
            ast::Item::Import(import) => match import.path.as_slice() {
                [name] => Some(name.text.clone()),
                [name, ty]
                    if crate::naming::is_canonical(
                        &ty.text,
                        crate::naming::NameClass::UpperCamel,
                    ) =>
                {
                    Some(name.text.clone())
                }
                _ => None,
            },
            _ => None,
        })
        .collect()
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
        );
        assert!(!user.is_prelude());

        let modules = with_prelude(vec![user]);
        assert_eq!(modules.len(), 2);
        assert!(!modules[0].is_prelude());
        assert!(modules[1].is_prelude());

        let checked = crate::check::check_program(&[(PRELUDE.to_string(), modules[0].ast())], 0);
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
