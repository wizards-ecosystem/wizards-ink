//! Loading a program from disk: the entry file plus project-local imports
//! (`import name as local_name` → `name.wzi` beside the importer, or in a sibling `src/`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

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
}

pub struct ModuleData {
    pub name: String,
    pub path: String,
    pub source: String,
    pub lexed: Lexed,
    pub parsed: Parsed,
    pub lowered: Lowered,
}

impl ModuleData {
    pub fn is_prelude(&self) -> bool {
        self.path == PRELUDE
    }

    pub fn syntax_diagnostics(&self) -> Vec<Diagnostic> {
        let mut out = self.lexed.diagnostics.clone();
        out.extend(self.parsed.diagnostics.iter().cloned());
        if out.is_empty() {
            out.extend(self.lowered.diagnostics.iter().cloned());
        }
        out.sort_by_key(|d| (d.span.start, d.span.end));
        out
    }
}

/// What the prelude is called, as a module and as a file.
///
/// Not a name any file on disk can have, and that is the point: the prelude
/// is identified by something a user's `prelude.wzi` cannot forge, so a file
/// with that name is an ordinary module that imports and reports like any
/// other.
pub const PRELUDE: &str = "<prelude>";

/// Library functions written in Wizzy, compiled with every program.
///
/// A prelude function is an ordinary function: its effects are inferred, and a
/// callback it takes runs on the Wizzy stack rather than the host's, which is
/// what lets a callback block ([docs/design/concurrency.md]).
pub fn prelude() -> ModuleData {
    analyze_source(PRELUDE, PRELUDE, include_str!("prelude.wzi").to_string())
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
    let lexed = lexer::lex(&source);
    let parsed = parser::parse(&source, &lexed);
    let lowered = lower::lower(&source, &lexed, &parsed.tree);
    ModuleData {
        name: name.to_string(),
        path: path.to_string(),
        source,
        lexed,
        parsed,
        lowered,
    }
}

/// Loads the entry file and, transitively, every project-local import that
/// exists on disk. Missing modules surface as `unknown-module` at check time.
/// The entry module is always first.
pub fn load_program(entry: &Path) -> Result<Vec<ModuleData>, LoadError> {
    let source = std::fs::read_to_string(entry).map_err(|e| LoadError::unreadable(entry, e))?;
    let name = module_name(entry);
    let entry_module = analyze_source(&name, &entry.display().to_string(), source);

    let mut search_dirs: Vec<PathBuf> = Vec::new();
    if let Some(dir) = entry.parent() {
        search_dirs.push(dir.to_path_buf());
        if dir.file_name().is_some_and(|n| n == "tests")
            && let Some(root) = dir.parent()
        {
            search_dirs.push(root.join("src"));
        }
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
            let Some(path) = search_dirs.iter().find_map(|dir| find_module(dir, &import)) else {
                continue;
            };
            let source =
                std::fs::read_to_string(&path).map_err(|e| LoadError::unreadable(&path, e))?;
            loaded.insert(import.clone());
            modules.push(analyze_source(&import, &path.display().to_string(), source));
        }
    }
    Ok(with_prelude(modules))
}

/// `dir/import.wzi`, matching the path exactly and independent of its binding.
///
/// Asking the filesystem whether the path exists asks the *filesystem's* idea
/// of a name: NTFS says yes to `A.wzi` for `a.wzi`, so `import A` found `a.wzi`
/// and registered it under `A` — while loading the same tree as a project named
/// it `a` from the file, and the two never agreed. Worse, it let a program
/// compile here and fail on Linux. Reading the directory and comparing stems
/// asks Wizzy's idea of a name, which is the same everywhere.
fn find_module(dir: &Path, import: &str) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| {
            path.extension().is_some_and(|e| e == "wzi")
                && path.file_stem().is_some_and(|stem| stem == import)
        })
}

/// Loads a whole project directory: every `.wzi` under `src/` and `tests/`.
/// The entry is `src/main.wzi` when present, otherwise the first module.
pub fn load_project(root: &Path) -> Result<(Vec<ModuleData>, usize), LoadError> {
    let mut modules = Vec::new();
    for dir in ["src", "tests"] {
        let dir = root.join(dir);
        if !dir.is_dir() {
            continue;
        }
        let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map_err(|e| LoadError::unreadable(&dir, e))?
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|e| e == "wzi"))
            .collect();
        paths.sort();
        for path in paths {
            let name = module_name(&path);
            // Two files of the same name are one module name, and an `import`
            // of it can only mean one of them. Both used to load and the later
            // one won, so a program in `src/` silently ran the copy in
            // `tests/`.
            if let Some(first) = modules.iter().find(|m: &&ModuleData| m.name == name) {
                return Err(LoadError {
                    code: "duplicate-module",
                    path: path.display().to_string(),
                    message: format!(
                        "two files are both module `{name}`: {} and {} — an `import {name}` \
                         cannot say which",
                        first.path,
                        path.display()
                    ),
                });
            }
            let source =
                std::fs::read_to_string(&path).map_err(|e| LoadError::unreadable(&path, e))?;
            modules.push(analyze_source(&name, &path.display().to_string(), source));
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
    Ok((with_prelude(modules), entry))
}

pub fn check_modules(modules: &[ModuleData], entry: usize) -> Checked {
    let refs: Vec<(String, &ast::Module)> = modules
        .iter()
        .map(|m| (m.name.clone(), &m.lowered.module))
        .collect();
    let mut checked = check::check_program(&refs, entry);
    for (index, module) in modules.iter().enumerate() {
        if module.is_prelude() {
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
    checked
}

fn module_name(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "main".to_string())
}

/// A project-local module named by an import, whether the path names the
/// module or a type inside it ([ADR-0093]).
fn local_imports(module: &ast::Module) -> Vec<String> {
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
