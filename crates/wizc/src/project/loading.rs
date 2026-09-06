mod access;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::RootDatabase;
use crate::compiler_control::{
    CompilerError, CompilerProfile, CompilerRequest, LOGICAL_NODE_BYTES, canonical_sort_work,
};

#[cfg(not(target_family = "wasm"))]
use super::ConfinedSourceRoot;
use super::{
    LoadError, ModuleData, PRELUDE, analysis, file_key, is_virtual_uri, local_imports, module_name,
    same_file,
};
use access::{AmbientSourceAccess, SourceAccess};

fn stop(request: &CompilerRequest, error: CompilerError) -> CompilerError {
    request.control().stop(error.clone());
    request.control().stop_reason().unwrap_or(error)
}

fn load_error(request: &CompilerRequest, error: LoadError) -> CompilerError {
    stop(request, CompilerError::Load(error))
}

fn push<T>(
    request: &CompilerRequest,
    values: &mut Vec<T>,
    capacity: &mut u64,
    value: T,
) -> Result<(), CompilerError> {
    request.control().charge_work(1)?;
    let required = values
        .len()
        .checked_add(1)
        .ok_or_else(|| stop(request, request.control().budget_error()))?;
    request.control().reserve_vec(values, capacity, required)?;
    values.push(value);
    Ok(())
}

fn path_node(request: &CompilerRequest) -> Result<(), CompilerError> {
    request.control().charge_work(1)?;
    request.control().charge_storage(LOGICAL_NODE_BYTES)
}

fn copy_path(request: &CompilerRequest, path: &Path) -> Result<PathBuf, CompilerError> {
    path_node(request)?;
    let bytes = path.as_os_str().len();
    request.control().charge_work(bytes as u64)?;
    request.control().charge_storage(bytes.max(4) as u64)?;
    let mut output = PathBuf::new();
    output
        .try_reserve_exact(bytes.max(4))
        .map_err(|_| stop(request, CompilerError::AllocationFailed))?;
    output.push(path);
    request.control().poll()?;
    Ok(output)
}

/// Loads the entry first, followed by its discovered local imports and prelude.
pub fn load_program(entry: &Path) -> Result<Vec<ModuleData>, CompilerError> {
    load_program_with_sources(entry, &[])
}

pub fn load_program_with_sources(
    entry: &Path,
    sources: &[(String, String)],
) -> Result<Vec<ModuleData>, CompilerError> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let modules = load_program_with_request(&request, entry, sources)?;
    request.try_publish()?;
    Ok(modules)
}

pub fn load_program_with_request(
    request: &CompilerRequest,
    entry: &Path,
    sources: &[(String, String)],
) -> Result<Vec<ModuleData>, CompilerError> {
    request.control().poll()?;
    let db = RootDatabase::default();
    let role = analysis::role(&entry.to_string_lossy());
    load_program_with_analyzer(
        request,
        entry,
        sources,
        &mut |name, path, source, prelude| {
            analysis::analyze(request, &db, &role, name, path, source, prelude)
        },
    )
}

pub(crate) fn load_program_with_analyzer(
    request: &CompilerRequest,
    entry: &Path,
    sources: &[(String, String)],
    analyze: &mut impl FnMut(&str, &str, String, bool) -> Result<ModuleData, CompilerError>,
) -> Result<Vec<ModuleData>, CompilerError> {
    load_program_with_access(request, entry, sources, &AmbientSourceAccess, analyze)
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn load_program_confined_with_analyzer(
    request: &CompilerRequest,
    root: &ConfinedSourceRoot,
    entry: &Path,
    sources: &[(String, String)],
    analyze: &mut impl FnMut(&str, &str, String, bool) -> Result<ModuleData, CompilerError>,
) -> Result<Vec<ModuleData>, CompilerError> {
    load_program_with_access(request, entry, sources, root, analyze)
}

fn load_program_with_access(
    request: &CompilerRequest,
    entry: &Path,
    sources: &[(String, String)],
    access: &impl SourceAccess,
    analyze: &mut impl FnMut(&str, &str, String, bool) -> Result<ModuleData, CompilerError>,
) -> Result<Vec<ModuleData>, CompilerError> {
    let source = read_source(request, entry, sources, access)?;
    let name = module_name(entry).map_err(|error| load_error(request, error))?;
    let path = request
        .control()
        .format_text(format_args!("{}", entry.display()))?;
    let entry_module = analyze(&name, &path, source, false)?;
    let directory = entry
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut search_dirs = Vec::new();
    let mut search_capacity = 0;
    push(
        request,
        &mut search_dirs,
        &mut search_capacity,
        copy_path(request, directory)?,
    )?;
    if directory.file_name().is_some_and(|name| name == "tests")
        && let Some(root) = directory.parent()
    {
        path_node(request)?;
        push(
            request,
            &mut search_dirs,
            &mut search_capacity,
            root.join("src"),
        )?;
    }
    let matches = find_modules(request, &search_dirs, &name, sources, access)?;
    if matches.len() > 1 {
        return Err(load_error(
            request,
            duplicate_module(&name, &matches[0], &matches[1]),
        ));
    }
    let mut modules = Vec::new();
    let mut module_capacity = 0;
    push(request, &mut modules, &mut module_capacity, entry_module)?;
    let mut loaded = HashSet::new();
    insert_loaded(request, &mut loaded, name)?;
    let mut cursor = 0;
    while cursor < modules.len() {
        request.control().charge_work(1)?;
        let wanted = local_imports(request, modules[cursor].ast())?;
        cursor += 1;
        for import in wanted {
            request.control().charge_work(1 + import.len() as u64)?;
            if loaded.contains(&import) {
                continue;
            }
            let mut matches = find_modules(request, &search_dirs, &import, sources, access)?;
            if matches.len() > 1 {
                return Err(load_error(
                    request,
                    duplicate_module(&import, &matches[0], &matches[1]),
                ));
            }
            let Some(path) = matches.pop() else { continue };
            let source = read_source(request, &path, sources, access)?;
            let name = request.control().copy_text(&import)?;
            insert_loaded(request, &mut loaded, name)?;
            let path = request
                .control()
                .format_text(format_args!("{}", path.display()))?;
            let module = analyze(&import, &path, source, false)?;
            push(request, &mut modules, &mut module_capacity, module)?;
        }
    }
    append_prelude(request, &mut modules, &mut module_capacity, analyze)?;
    request.control().poll()?;
    Ok(modules)
}

fn insert_loaded(
    request: &CompilerRequest,
    loaded: &mut HashSet<String>,
    name: String,
) -> Result<(), CompilerError> {
    request.control().charge_work(1 + name.len() as u64)?;
    request.control().charge_storage(LOGICAL_NODE_BYTES)?;
    loaded
        .try_reserve(1)
        .map_err(|_| stop(request, CompilerError::AllocationFailed))?;
    loaded.insert(name);
    request.control().poll()
}

fn find_modules(
    request: &CompilerRequest,
    search_dirs: &[PathBuf],
    name: &str,
    sources: &[(String, String)],
    access: &impl SourceAccess,
) -> Result<Vec<PathBuf>, CompilerError> {
    let mut matches: Vec<PathBuf> = Vec::new();
    let mut capacity = 0;
    for directory in search_dirs {
        request.control().charge_work(1)?;
        if let Some(path) = find_module(request, directory, name, sources, access)? {
            let mut duplicate = false;
            for known in &matches {
                request.control().charge_work(1)?;
                if same_file_path(known, &path) {
                    duplicate = true;
                    break;
                }
            }
            if !duplicate {
                push(request, &mut matches, &mut capacity, path)?;
            }
        }
    }
    Ok(matches)
}

fn same_file_path(left: &Path, right: &Path) -> bool {
    same_file(&left.to_string_lossy(), &right.to_string_lossy())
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

fn find_module(
    request: &CompilerRequest,
    directory: &Path,
    import: &str,
    sources: &[(String, String)],
    access: &impl SourceAccess,
) -> Result<Option<PathBuf>, CompilerError> {
    if let Some(entries) = access.entries(request, directory)? {
        for path in entries {
            request.control().charge_work(1)?;
            if path.extension().is_some_and(|extension| extension == "wzi")
                && path.file_stem().is_some_and(|stem| stem == import)
            {
                return Ok(Some(path));
            }
        }
    }
    for (file, _) in sources {
        request.control().charge_work(1)?;
        if is_virtual_uri(file) {
            continue;
        }
        let path = Path::new(file);
        if path.extension().is_some_and(|extension| extension == "wzi")
            && path.file_stem().is_some_and(|stem| stem == import)
            && path
                .parent()
                .is_some_and(|parent| same_file_path(parent, directory))
        {
            return Ok(Some(copy_path(request, path)?));
        }
    }
    Ok(None)
}

pub fn load_project(root: &Path) -> Result<(Vec<ModuleData>, usize), CompilerError> {
    load_project_with_sources(root, &[])
}

pub fn load_project_with_sources(
    root: &Path,
    sources: &[(String, String)],
) -> Result<(Vec<ModuleData>, usize), CompilerError> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let program = load_project_with_request(&request, root, sources)?;
    request.try_publish()?;
    Ok(program)
}

pub fn load_project_with_request(
    request: &CompilerRequest,
    root: &Path,
    sources: &[(String, String)],
) -> Result<(Vec<ModuleData>, usize), CompilerError> {
    request.control().poll()?;
    let db = RootDatabase::default();
    let role = analysis::role(&root.to_string_lossy());
    load_project_with_analyzer(
        request,
        root,
        sources,
        &mut |name, path, source, prelude| {
            analysis::analyze(request, &db, &role, name, path, source, prelude)
        },
    )
}

pub(crate) fn load_project_with_analyzer(
    request: &CompilerRequest,
    root: &Path,
    sources: &[(String, String)],
    analyze: &mut impl FnMut(&str, &str, String, bool) -> Result<ModuleData, CompilerError>,
) -> Result<(Vec<ModuleData>, usize), CompilerError> {
    load_project_with_access(request, root, sources, &AmbientSourceAccess, analyze)
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn load_project_confined_with_analyzer(
    request: &CompilerRequest,
    confined: &ConfinedSourceRoot,
    root: &Path,
    sources: &[(String, String)],
    analyze: &mut impl FnMut(&str, &str, String, bool) -> Result<ModuleData, CompilerError>,
) -> Result<(Vec<ModuleData>, usize), CompilerError> {
    load_project_with_access(request, root, sources, confined, analyze)
}

fn load_project_with_access(
    request: &CompilerRequest,
    root: &Path,
    sources: &[(String, String)],
    access: &impl SourceAccess,
    analyze: &mut impl FnMut(&str, &str, String, bool) -> Result<ModuleData, CompilerError>,
) -> Result<(Vec<ModuleData>, usize), CompilerError> {
    let mut modules: Vec<ModuleData> = Vec::new();
    let mut module_capacity = 0;
    for name in ["src", "tests"] {
        path_node(request)?;
        let directory = root.join(name);
        let mut buffered = false;
        for (file, _) in sources {
            request.control().charge_work(1)?;
            if Path::new(file)
                .parent()
                .is_some_and(|parent| same_file_path(parent, &directory))
            {
                buffered = true;
                break;
            }
        }
        let entries = access.entries(request, &directory)?;
        if entries.is_none() && !buffered {
            continue;
        }
        let mut paths: Vec<PathBuf> = Vec::new();
        let mut path_capacity = 0;
        for path in entries.into_iter().flatten() {
            request.control().charge_work(1)?;
            if path.extension().is_some_and(|extension| extension == "wzi") {
                push(request, &mut paths, &mut path_capacity, path)?;
            }
        }
        for (file, _) in sources {
            request.control().charge_work(1)?;
            if is_virtual_uri(file) {
                continue;
            }
            let path = Path::new(file);
            if !path.extension().is_some_and(|extension| extension == "wzi")
                || !path
                    .parent()
                    .is_some_and(|parent| same_file_path(parent, &directory))
            {
                continue;
            }
            let mut duplicate = false;
            for known in &paths {
                request.control().charge_work(1)?;
                if same_file_path(known, path) {
                    duplicate = true;
                    break;
                }
            }
            if !duplicate {
                push(
                    request,
                    &mut paths,
                    &mut path_capacity,
                    copy_path(request, path)?,
                )?;
            }
        }
        sort_paths(request, &mut paths)?;
        for path in paths {
            request.control().charge_work(1)?;
            let name = module_name(&path).map_err(|error| load_error(request, error))?;
            for known in &modules {
                request.control().charge_work(1 + name.len() as u64)?;
                if known.name == name {
                    return Err(load_error(
                        request,
                        duplicate_module(&name, Path::new(&known.path), &path),
                    ));
                }
            }
            let source = read_source(request, &path, sources, access)?;
            let path = request
                .control()
                .format_text(format_args!("{}", path.display()))?;
            let module = analyze(&name, &path, source, false)?;
            push(request, &mut modules, &mut module_capacity, module)?;
        }
    }
    if modules.is_empty() {
        return Err(load_error(
            request,
            LoadError {
                code: "no-sources",
                path: root.display().to_string(),
                message: format!(
                    "no .wzi files under {}/src or {}/tests",
                    root.display(),
                    root.display()
                ),
            },
        ));
    }
    let mut entry = 0;
    for (index, module) in modules.iter().enumerate() {
        request.control().charge_work(1)?;
        if module.name == "main" {
            entry = index;
            break;
        }
    }
    append_prelude(request, &mut modules, &mut module_capacity, analyze)?;
    request.control().poll()?;
    Ok((modules, entry))
}

fn sort_paths(request: &CompilerRequest, paths: &mut Vec<PathBuf>) -> Result<(), CompilerError> {
    let mut keyed = Vec::new();
    let mut capacity = 0;
    let mut key_bytes = 0u64;
    for (index, path) in paths.drain(..).enumerate() {
        request.control().charge_work(1)?;
        request.control().charge_storage(LOGICAL_NODE_BYTES)?;
        let key = file_key(&path.to_string_lossy());
        key_bytes = key_bytes
            .checked_add(key.len() as u64 + 8)
            .ok_or_else(|| stop(request, request.control().budget_error()))?;
        push(request, &mut keyed, &mut capacity, (key, index, path))?;
    }
    let work = canonical_sort_work(keyed.len() as u64, key_bytes)
        .ok_or_else(|| stop(request, request.control().budget_error()))?;
    request.control().charge_work(work)?;
    keyed.sort_unstable_by(|left, right| left.0.cmp(&right.0).then(left.1.cmp(&right.1)));
    for (_, _, path) in keyed {
        request.control().charge_work(1)?;
        paths.push(path);
    }
    request.control().poll()
}

pub(crate) fn append_prelude_with_analyzer(
    request: &CompilerRequest,
    modules: &mut Vec<ModuleData>,
    analyze: &mut impl FnMut(&str, &str, String, bool) -> Result<ModuleData, CompilerError>,
) -> Result<(), CompilerError> {
    append_prelude(request, modules, &mut 0, analyze)
}

pub(crate) fn append_prelude_with_analyzer_capacity(
    request: &CompilerRequest,
    modules: &mut Vec<ModuleData>,
    capacity: &mut u64,
    analyze: &mut impl FnMut(&str, &str, String, bool) -> Result<ModuleData, CompilerError>,
) -> Result<(), CompilerError> {
    append_prelude(request, modules, capacity, analyze)
}

fn append_prelude(
    request: &CompilerRequest,
    modules: &mut Vec<ModuleData>,
    capacity: &mut u64,
    analyze: &mut impl FnMut(&str, &str, String, bool) -> Result<ModuleData, CompilerError>,
) -> Result<(), CompilerError> {
    for module in modules.iter() {
        request.control().charge_work(1)?;
        if module.is_prelude() {
            return Ok(());
        }
    }
    let source = include_str!("../prelude.wzi");
    request.admit_source(PRELUDE, source)?;
    let module = analyze(PRELUDE, PRELUDE, request.control().copy_text(source)?, true)?;
    push(request, modules, capacity, module)
}

fn read_source(
    request: &CompilerRequest,
    path: &Path,
    sources: &[(String, String)],
    access: &impl SourceAccess,
) -> Result<String, CompilerError> {
    request.control().poll()?;
    let spelling = request
        .control()
        .format_text(format_args!("{}", path.display()))?;
    for (file, source) in sources {
        request.control().charge_work(1)?;
        if same_file(file, &spelling) {
            request.admit_source(&spelling, source)?;
            return request.control().copy_text(source);
        }
    }
    let source = access.read_source(request, path)?;
    request.admit_source(&spelling, &source)?;
    Ok(source)
}
