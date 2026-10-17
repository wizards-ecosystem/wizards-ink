pub(super) mod access;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::RootDatabase;
#[cfg(test)]
use crate::compiler_control::materialize::COLLECTION_SHELL_RETIREMENT_WORK;
use crate::compiler_control::materialize::{
    Budget, admit_collection_shell, copy_owned_text, retire_collection, retire_text,
};
use crate::compiler_control::{
    CompilerError, CompilerProfile, CompilerRequest, LOGICAL_NODE_BYTES, canonical_sort_work,
};

#[cfg(not(target_family = "wasm"))]
use super::ConfinedSourceRoot;
#[cfg(test)]
use super::module_stem_text_with_request;
use super::{
    LoadError, ModuleData, PRELUDE, analysis, charge_path_retirement_walk, copy_path_with_request,
    file_key_with_request, is_virtual_uri_with_request, join_path_with_request, local_imports,
    module_name_with_request, path_extension_is_with_request, path_file_name_is_with_request,
    path_file_stem_is_with_request, path_text_with_request, same_file_with_request,
    stop_load_error,
};
use access::{AmbientSourceAccess, InvalidSource, SourceAccess};

fn stop(request: &CompilerRequest, error: CompilerError) -> CompilerError {
    request.control().stop(error.clone());
    request.control().stop_reason().unwrap_or(error)
}

pub(crate) const MODULE_DATA_RETIREMENT_WORK: u64 = 9;

pub fn admit_module_data_collection_owner(request: &CompilerRequest) -> Result<(), CompilerError> {
    admit_collection_shell(request.control())
}

pub fn admit_module_data_owner(request: &CompilerRequest) -> Result<(), CompilerError> {
    request.work(MODULE_DATA_RETIREMENT_WORK)
}

fn admit_scalar_collection_owner(request: &CompilerRequest) -> Result<(), CompilerError> {
    admit_collection_shell(request.control())
}

fn new_module_collection(
    request: &CompilerRequest,
) -> Result<(Vec<ModuleData>, u64), CompilerError> {
    admit_module_data_collection_owner(request)?;
    Ok((Vec::new(), 0))
}

fn analyze_owned_module(
    request: &CompilerRequest,
    analyze: &mut impl FnMut(&str, &str, String, bool) -> Result<ModuleData, CompilerError>,
    name: &str,
    path: &str,
    source: String,
    prelude: bool,
) -> Result<ModuleData, CompilerError> {
    admit_module_data_owner(request)?;
    analyze(name, path, source, prelude)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LoadFailure {
    Stop,
    Recover,
}

impl LoadFailure {
    pub(super) fn resolve(
        self,
        request: &CompilerRequest,
        error: Result<LoadError, CompilerError>,
    ) -> CompilerError {
        match error {
            Ok(error) if self == Self::Recover => CompilerError::Load(error),
            error => stop_load_error(request, error),
        }
    }
}

fn load_error(
    request: &CompilerRequest,
    failure: LoadFailure,
    error: Result<LoadError, CompilerError>,
) -> CompilerError {
    failure.resolve(request, error)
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
    let role = analysis::check_path_role_with_request(request, entry)?;
    load_program_with_analyzer(
        request,
        entry,
        sources,
        &mut |name, path, source, prelude| {
            db.with_database(|db| {
                analysis::analyze(request, db, &role, name, path, source, prelude)
            })
        },
    )
}

pub(crate) fn load_program_with_analyzer(
    request: &CompilerRequest,
    entry: &Path,
    sources: &[(String, String)],
    analyze: &mut impl FnMut(&str, &str, String, bool) -> Result<ModuleData, CompilerError>,
) -> Result<Vec<ModuleData>, CompilerError> {
    load_program_with_access(
        request,
        entry,
        sources,
        &AmbientSourceAccess,
        LoadFailure::Stop,
        analyze,
    )
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn load_program_confined_with_analyzer(
    request: &CompilerRequest,
    root: &ConfinedSourceRoot,
    entry: &Path,
    sources: &[(String, String)],
    analyze: &mut impl FnMut(&str, &str, String, bool) -> Result<ModuleData, CompilerError>,
) -> Result<Vec<ModuleData>, CompilerError> {
    load_program_with_access(request, entry, sources, root, LoadFailure::Stop, analyze)
}

fn load_program_with_access(
    request: &CompilerRequest,
    entry: &Path,
    sources: &[(String, String)],
    access: &impl SourceAccess,
    failure: LoadFailure,
    analyze: &mut impl FnMut(&str, &str, String, bool) -> Result<ModuleData, CompilerError>,
) -> Result<Vec<ModuleData>, CompilerError> {
    let (mut modules, mut module_capacity) = new_module_collection(request)?;
    let source = read_source(request, entry, sources, access, failure)?;
    let name = module_name_with_request(request, entry, failure)?;
    let path = path_text_with_request(request, entry)?;
    let entry_module = analyze_owned_module(request, analyze, &name, &path, source, false)?;
    retire_text(request.control(), &path)?;
    let directory = entry
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    admit_scalar_collection_owner(request)?;
    let mut search_dirs = Vec::new();
    let mut search_capacity = 0;
    push(
        request,
        &mut search_dirs,
        &mut search_capacity,
        copy_path_with_request(request, directory)?,
    )?;
    if path_file_name_is_with_request(request, directory, "tests")?
        && let Some(root) = directory.parent()
    {
        push(
            request,
            &mut search_dirs,
            &mut search_capacity,
            join_path_with_request(request, root, Path::new("src"))?,
        )?;
    }
    let matches = find_modules(request, &search_dirs, &name, sources, access, failure)?;
    if matches.len() > 1 {
        return Err(load_error(
            request,
            failure,
            LoadError::duplicate_module_with_control(
                request.control(),
                &name,
                &matches[0],
                &matches[1],
            ),
        ));
    }
    retire_collection(request.control(), matches.iter(), true, |_, _| {
        charge_path_retirement_walk(request)
    })?;
    drop(matches);
    push(request, &mut modules, &mut module_capacity, entry_module)?;
    admit_scalar_collection_owner(request)?;
    let mut loaded = HashSet::new();
    let mut loaded_capacity = 0;
    insert_loaded(request, &mut loaded, &mut loaded_capacity, name)?;
    let mut cursor = 0;
    while cursor < modules.len() {
        request.control().charge_work(1)?;
        let wanted = local_imports(request, modules[cursor].ast())?;
        cursor += 1;
        retire_collection(
            request.control(),
            wanted.into_iter(),
            true,
            |meter, import| {
                meter.work(import.len() as u64)?;
                if loaded.contains(&import) {
                    retire_text(meter, &import)?;
                    return Ok(());
                }
                let matches =
                    find_modules(request, &search_dirs, &import, sources, access, failure)?;
                if matches.len() > 1 {
                    return Err(load_error(
                        request,
                        failure,
                        LoadError::duplicate_module_with_control(
                            request.control(),
                            &import,
                            &matches[0],
                            &matches[1],
                        ),
                    ));
                }
                let mut path = None;
                retire_collection(meter, matches.into_iter(), true, |_, candidate| {
                    path = Some(candidate);
                    Ok(())
                })?;
                let Some(path) = path else {
                    retire_text(meter, &import)?;
                    return Ok(());
                };
                let source = read_source(request, &path, sources, access, failure)?;
                let name = copy_owned_text(meter, &import)?;
                insert_loaded(request, &mut loaded, &mut loaded_capacity, name)?;
                let path = path_text_with_request(request, &path)?;
                let module = analyze_owned_module(request, analyze, &import, &path, source, false)?;
                push(request, &mut modules, &mut module_capacity, module)?;
                retire_text(meter, &path)?;
                charge_path_retirement_walk(request)?;
                retire_text(meter, &import)
            },
        )?;
    }
    append_prelude(request, &mut modules, &mut module_capacity, analyze)?;
    retire_collection(request.control(), search_dirs.iter(), true, |_, _| {
        charge_path_retirement_walk(request)
    })?;
    retire_collection(request.control(), loaded.iter(), true, |meter, name| {
        retire_text(meter, name)
    })?;
    request.control().poll()?;
    Ok(modules)
}

fn insert_loaded(
    request: &CompilerRequest,
    loaded: &mut HashSet<String>,
    capacity: &mut u64,
    name: String,
) -> Result<(), CompilerError> {
    request.control().charge_work(1 + name.len() as u64)?;
    request.control().charge_storage(LOGICAL_NODE_BYTES)?;
    let required = loaded
        .len()
        .checked_add(1)
        .ok_or_else(|| stop(request, request.control().budget_error()))?;
    request.reserve_set(loaded, capacity, required)?;
    loaded.insert(name);
    request.control().poll()
}

fn find_modules(
    request: &CompilerRequest,
    search_dirs: &[PathBuf],
    name: &str,
    sources: &[(String, String)],
    access: &impl SourceAccess,
    failure: LoadFailure,
) -> Result<Vec<PathBuf>, CompilerError> {
    admit_scalar_collection_owner(request)?;
    let mut matches: Vec<PathBuf> = Vec::new();
    let mut capacity = 0;
    for directory in search_dirs {
        request.control().charge_work(1)?;
        if let Some(path) = find_module(request, directory, name, sources, access, failure)? {
            let mut duplicate = false;
            for known in &matches {
                request.control().charge_work(1)?;
                if same_file_path(request, known, &path)? {
                    duplicate = true;
                    break;
                }
            }
            if !duplicate {
                push(request, &mut matches, &mut capacity, path)?;
            } else {
                charge_path_retirement_walk(request)?;
            }
        }
    }
    Ok(matches)
}

fn same_file_path(
    request: &CompilerRequest,
    left: &Path,
    right: &Path,
) -> Result<bool, CompilerError> {
    let left = path_text_with_request(request, left)?;
    let right = path_text_with_request(request, right)?;
    let same = same_file_with_request(request, &left, &right)?;
    retire_text(request.control(), &left)?;
    retire_text(request.control(), &right)?;
    Ok(same)
}

fn find_module(
    request: &CompilerRequest,
    directory: &Path,
    import: &str,
    sources: &[(String, String)],
    access: &impl SourceAccess,
    failure: LoadFailure,
) -> Result<Option<PathBuf>, CompilerError> {
    let mut found = None;
    access.visit_source_paths(
        request,
        directory,
        failure,
        InvalidSource::Skip,
        &mut |path| {
            request.control().charge_work(1)?;
            let matches = path_file_stem_is_with_request(request, &path, import)?;
            if found.is_none() && matches {
                found = Some(path);
            } else {
                charge_path_retirement_walk(request)?;
            }
            Ok(())
        },
    )?;
    if found.is_some() {
        return Ok(found);
    }
    for (file, _) in sources {
        request.control().charge_work(1)?;
        if is_virtual_uri_with_request(request, file)? {
            continue;
        }
        let path = Path::new(file);
        if !path_extension_is_with_request(request, path, "wzi")?
            || !path_file_stem_is_with_request(request, path, import)?
        {
            continue;
        }
        if let Some(parent) = path.parent()
            && same_file_path(request, parent, directory)?
        {
            return Ok(Some(copy_path_with_request(request, path)?));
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
    let role = analysis::check_path_role_with_request(request, root)?;
    load_project_with_analyzer(
        request,
        root,
        sources,
        &mut |name, path, source, prelude| {
            db.with_database(|db| {
                analysis::analyze(request, db, &role, name, path, source, prelude)
            })
        },
    )
}

pub fn charge_module_data_retirement_walk(
    request: &CompilerRequest,
    _module: &ModuleData,
) -> Result<(), CompilerError> {
    request.poll()?;
    request.work(MODULE_DATA_RETIREMENT_WORK)?;
    request.poll()
}

pub fn charge_module_data_collection_retirement_walk(
    request: &CompilerRequest,
    modules: &[ModuleData],
) -> Result<(), CompilerError> {
    retire_module_data_collection(request.control(), modules)
}

fn retire_module_data_collection(
    meter: &dyn Budget,
    modules: &[ModuleData],
) -> Result<(), CompilerError> {
    retire_collection(meter, modules.iter(), true, |meter, _| {
        meter.work(MODULE_DATA_RETIREMENT_WORK)
    })
}

pub(crate) fn load_project_with_analyzer(
    request: &CompilerRequest,
    root: &Path,
    sources: &[(String, String)],
    analyze: &mut impl FnMut(&str, &str, String, bool) -> Result<ModuleData, CompilerError>,
) -> Result<(Vec<ModuleData>, usize), CompilerError> {
    load_project_with_access(
        request,
        root,
        sources,
        &AmbientSourceAccess,
        LoadFailure::Stop,
        analyze,
    )
}

pub(crate) fn load_project_recoverable_with_analyzer(
    request: &CompilerRequest,
    root: &Path,
    sources: &[(String, String)],
    analyze: &mut impl FnMut(&str, &str, String, bool) -> Result<ModuleData, CompilerError>,
) -> Result<(Vec<ModuleData>, usize), CompilerError> {
    load_project_with_access(
        request,
        root,
        sources,
        &AmbientSourceAccess,
        LoadFailure::Recover,
        analyze,
    )
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn load_project_confined_with_analyzer(
    request: &CompilerRequest,
    confined: &ConfinedSourceRoot,
    root: &Path,
    sources: &[(String, String)],
    analyze: &mut impl FnMut(&str, &str, String, bool) -> Result<ModuleData, CompilerError>,
) -> Result<(Vec<ModuleData>, usize), CompilerError> {
    load_project_with_access(request, root, sources, confined, LoadFailure::Stop, analyze)
}

fn load_project_with_access(
    request: &CompilerRequest,
    root: &Path,
    sources: &[(String, String)],
    access: &impl SourceAccess,
    failure: LoadFailure,
    analyze: &mut impl FnMut(&str, &str, String, bool) -> Result<ModuleData, CompilerError>,
) -> Result<(Vec<ModuleData>, usize), CompilerError> {
    let (mut modules, mut module_capacity) = new_module_collection(request)?;
    let loaded = (|| -> Result<usize, CompilerError> {
        {
            let mut project = ProjectModules {
                modules: &mut modules,
                capacity: &mut module_capacity,
                analyze,
            };
            for name in ["src", "tests"] {
                load_project_directory(
                    request,
                    root,
                    name,
                    sources,
                    access,
                    failure,
                    &mut project,
                )?;
            }
        }
        if modules.is_empty() {
            return Err(load_error(
                request,
                failure,
                LoadError::no_sources_with_control(request.control(), root),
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
        Ok(entry)
    })();
    match loaded {
        Ok(entry) => Ok((modules, entry)),
        Err(error) if request.poll().is_ok() => {
            charge_module_data_collection_retirement_walk(request, &modules)?;
            Err(error)
        }
        Err(error) => Err(error),
    }
}

struct ProjectModules<'a, Analyze> {
    modules: &'a mut Vec<ModuleData>,
    capacity: &'a mut u64,
    analyze: &'a mut Analyze,
}

fn load_project_directory(
    request: &CompilerRequest,
    root: &Path,
    name: &str,
    sources: &[(String, String)],
    access: &impl SourceAccess,
    failure: LoadFailure,
    project: &mut ProjectModules<
        impl FnMut(&str, &str, String, bool) -> Result<ModuleData, CompilerError>,
    >,
) -> Result<(), CompilerError> {
    let directory = join_path_with_request(request, root, Path::new(name))?;
    admit_scalar_collection_owner(request)?;
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut path_capacity = 0;
    let loaded = (|| {
        let mut buffered = false;
        for (file, _) in sources {
            request.control().charge_work(1)?;
            if let Some(parent) = Path::new(file).parent()
                && same_file_path(request, parent, &directory)?
            {
                buffered = true;
                break;
            }
        }
        request.control().charge_work(1)?;
        let present = access.visit_source_paths(
            request,
            &directory,
            failure,
            InvalidSource::Reject,
            &mut |path| {
                push(request, &mut paths, &mut path_capacity, path)?;
                Ok(())
            },
        )?;
        if !present && !buffered {
            return Ok(());
        }
        for (file, _) in sources {
            request.control().charge_work(1)?;
            if is_virtual_uri_with_request(request, file)? {
                continue;
            }
            let path = Path::new(file);
            if !path_extension_is_with_request(request, path, "wzi")? {
                continue;
            }
            let Some(parent) = path.parent() else {
                continue;
            };
            if !same_file_path(request, parent, &directory)? {
                continue;
            }
            let mut duplicate = false;
            for known in &paths {
                request.control().charge_work(1)?;
                if same_file_path(request, known, path)? {
                    duplicate = true;
                    break;
                }
            }
            if !duplicate {
                push(
                    request,
                    &mut paths,
                    &mut path_capacity,
                    copy_path_with_request(request, path)?,
                )?;
            }
        }
        sort_paths(request, &mut paths)?;
        for path in &paths {
            load_project_module(request, path, sources, access, failure, project)?;
        }
        Ok(())
    })();
    if request.poll().is_ok() {
        retire_collection(request.control(), paths.iter(), true, |_, _| {
            charge_path_retirement_walk(request)
        })?;
        drop(paths);
        charge_path_retirement_walk(request)?;
        drop(directory);
    }
    loaded
}

fn load_project_module(
    request: &CompilerRequest,
    path: &Path,
    sources: &[(String, String)],
    access: &impl SourceAccess,
    failure: LoadFailure,
    project: &mut ProjectModules<
        impl FnMut(&str, &str, String, bool) -> Result<ModuleData, CompilerError>,
    >,
) -> Result<(), CompilerError> {
    request.control().charge_work(1)?;
    let name = module_name_with_request(request, path, failure)?;
    let mut rendered_path = None;
    let loaded = (|| {
        for known in project.modules.iter() {
            request.control().charge_work(1 + name.len() as u64)?;
            if known.name == name {
                return Err(load_error(
                    request,
                    failure,
                    LoadError::duplicate_module_with_control(
                        request.control(),
                        &name,
                        Path::new(&known.path),
                        path,
                    ),
                ));
            }
        }
        let source = read_source(request, path, sources, access, failure)?;
        let rendered_path = rendered_path.insert(path_text_with_request(request, path)?);
        let module = analyze_owned_module(
            request,
            project.analyze,
            &name,
            rendered_path,
            source,
            false,
        )?;
        push(request, project.modules, project.capacity, module)
    })();
    if request.poll().is_ok() {
        if let Some(path) = &rendered_path {
            retire_text(request.control(), path)?;
        }
        retire_text(request.control(), &name)?;
    }
    loaded
}

fn sort_paths(request: &CompilerRequest, paths: &mut Vec<PathBuf>) -> Result<(), CompilerError> {
    admit_scalar_collection_owner(request)?;
    let mut keyed = Vec::new();
    let mut capacity = 0;
    let mut key_bytes = 0u64;
    for (index, path) in paths.drain(..).enumerate() {
        request.control().charge_work(1)?;
        request.control().charge_storage(LOGICAL_NODE_BYTES)?;
        let spelling = path_text_with_request(request, &path)?;
        let key = file_key_with_request(request, &spelling)?;
        retire_text(request.control(), &spelling)?;
        let raw_bytes = u64::try_from(path.as_os_str().len())
            .map_err(|_| stop(request, request.control().budget_error()))?;
        key_bytes = key_bytes
            .checked_add(key.len() as u64)
            .and_then(|bytes| bytes.checked_add(raw_bytes))
            .and_then(|bytes| bytes.checked_add(8))
            .ok_or_else(|| stop(request, request.control().budget_error()))?;
        push(request, &mut keyed, &mut capacity, (key, index, path))?;
    }
    let work = canonical_sort_work(keyed.len() as u64, key_bytes)
        .ok_or_else(|| stop(request, request.control().budget_error()))?;
    request.control().charge_work(work)?;
    keyed.sort_unstable_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then_with(|| left.2.as_os_str().cmp(right.2.as_os_str()))
            .then(left.1.cmp(&right.1))
    });
    retire_collection(
        request.control(),
        keyed.into_iter(),
        true,
        |meter, (key, _, path)| {
            paths.push(path);
            retire_text(meter, &key)
        },
    )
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

/// Appends the prelude, unless the program has it, and every standard module
/// a loaded module imports, each once: a standard module's own imports are
/// followed too.
fn append_prelude(
    request: &CompilerRequest,
    modules: &mut Vec<ModuleData>,
    capacity: &mut u64,
    analyze: &mut impl FnMut(&str, &str, String, bool) -> Result<ModuleData, CompilerError>,
) -> Result<(), CompilerError> {
    if !has_standard(request, modules, PRELUDE)? {
        append_standard(
            request,
            modules,
            capacity,
            analyze,
            &crate::standard::PRELUDE_SOURCE,
        )?;
    }
    let mut index = 0;
    while index < modules.len() {
        request.control().charge_work(1)?;
        for import in standard_imports(request, modules[index].ast())? {
            if !has_standard(request, modules, import.name)? {
                append_standard(request, modules, capacity, analyze, import)?;
            }
        }
        index += 1;
    }
    request.poll()
}

fn has_standard(
    request: &CompilerRequest,
    modules: &[ModuleData],
    name: &str,
) -> Result<bool, CompilerError> {
    for module in modules {
        request.control().charge_work(1)?;
        if module.is_standard()
            && crate::compiler_control::materialize::text_eq(request.control(), &module.name, name)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn append_standard(
    request: &CompilerRequest,
    modules: &mut Vec<ModuleData>,
    capacity: &mut u64,
    analyze: &mut impl FnMut(&str, &str, String, bool) -> Result<ModuleData, CompilerError>,
    standard: &'static crate::standard::StandardSource,
) -> Result<(), CompilerError> {
    request.admit_source(standard.path, standard.text)?;
    let source = copy_owned_text(request.control(), standard.text)?;
    let module =
        analyze_owned_module(request, analyze, standard.name, standard.path, source, true)?;
    push(request, modules, capacity, module)
}

/// The standard modules written in Wizzy that `module` imports, by module
/// or by a type inside one.
fn standard_imports(
    request: &CompilerRequest,
    module: &crate::ast::Module,
) -> Result<Vec<&'static crate::standard::StandardSource>, CompilerError> {
    let control = request.control();
    let mut found = Vec::new();
    let mut capacity = 0;
    for item in &module.items {
        control.charge_work(1)?;
        let crate::ast::Item::Import(import) = item else {
            continue;
        };
        let [root, name, ..] = import.path.as_slice() else {
            continue;
        };
        if !crate::compiler_control::materialize::text_eq(control, &root.text, "std")? {
            continue;
        }
        let Some(source) = crate::standard::imported(control, &name.text)? else {
            continue;
        };
        let required = found
            .len()
            .checked_add(1)
            .ok_or_else(|| control.stop_error(control.budget_error()))?;
        control.reserve_vec(&mut found, &mut capacity, required)?;
        found.push(source);
    }
    Ok(found)
}

fn read_source(
    request: &CompilerRequest,
    path: &Path,
    sources: &[(String, String)],
    access: &impl SourceAccess,
    failure: LoadFailure,
) -> Result<String, CompilerError> {
    request.control().poll()?;
    let spelling = path_text_with_request(request, path)?;
    let loaded = (|| {
        for (file, source) in sources {
            request.control().charge_work(1)?;
            if same_file_with_request(request, file, &spelling)? {
                request.admit_source(&spelling, source)?;
                return copy_owned_text(request.control(), source);
            }
        }
        let source = access.read_source(request, path, failure)?;
        request.admit_source(&spelling, &source)?;
        Ok(source)
    })();
    if request.poll().is_ok() {
        retire_text(request.control(), &spelling)?;
    }
    loaded
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler_control::{CompilerLimits, CompilerUsage};

    #[derive(Debug, PartialEq, Eq)]
    enum RetirementEvent {
        Charge(CompilerUsage),
        Poll,
    }

    #[derive(Default)]
    struct RetirementTrace {
        events: std::cell::RefCell<Vec<RetirementEvent>>,
    }

    impl Budget for RetirementTrace {
        fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
            self.events
                .borrow_mut()
                .push(RetirementEvent::Charge(usage));
            Ok(())
        }

        fn poll(&self) -> Result<(), CompilerError> {
            self.events.borrow_mut().push(RetirementEvent::Poll);
            Ok(())
        }

        fn stop_error(&self, error: CompilerError) -> CompilerError {
            error
        }

        fn overflow_error(&self) -> CompilerError {
            CompilerError::Invalidated
        }
    }

    struct FakeAccess {
        entries: Vec<PathBuf>,
        present: bool,
        visited: std::cell::Cell<usize>,
    }

    struct PartialFailureAccess {
        entry: PathBuf,
        entered: std::cell::Cell<usize>,
        visited: std::cell::Cell<usize>,
        entry_work: std::cell::Cell<u64>,
    }

    #[test]
    fn module_collection_finish_has_one_leading_and_one_final_poll() {
        let budget = RetirementTrace::default();
        let modules = Vec::<ModuleData>::new();
        crate::compiler_control::materialize::finish_owned(
            &budget,
            modules,
            Ok::<(), CompilerError>(()),
            |meter, modules| retire_module_data_collection(meter, modules),
        )
        .unwrap();

        assert_eq!(
            &*budget.events.borrow(),
            &[
                RetirementEvent::Poll,
                RetirementEvent::Charge(CompilerUsage {
                    work: COLLECTION_SHELL_RETIREMENT_WORK,
                    ..CompilerUsage::default()
                }),
                RetirementEvent::Poll,
            ]
        );
    }

    impl SourceAccess for FakeAccess {
        fn visit_source_paths(
            &self,
            request: &CompilerRequest,
            directory: &Path,
            _failure: LoadFailure,
            _invalid: InvalidSource,
            visit: &mut dyn FnMut(PathBuf) -> Result<(), CompilerError>,
        ) -> Result<bool, CompilerError> {
            if !self.present {
                return Ok(false);
            }
            for entry in &self.entries {
                if entry.parent() != Some(directory) {
                    continue;
                }
                self.visited.set(self.visited.get() + 1);
                visit(copy_path_with_request(request, entry)?)?;
            }
            Ok(true)
        }

        fn read_source(
            &self,
            _request: &CompilerRequest,
            path: &Path,
            _failure: LoadFailure,
        ) -> Result<String, CompilerError> {
            panic!("unexpected disk read for {}", path.display())
        }
    }

    impl SourceAccess for PartialFailureAccess {
        fn visit_source_paths(
            &self,
            request: &CompilerRequest,
            directory: &Path,
            failure: LoadFailure,
            _invalid: InvalidSource,
            visit: &mut dyn FnMut(PathBuf) -> Result<(), CompilerError>,
        ) -> Result<bool, CompilerError> {
            self.entered.set(self.entered.get() + 1);
            self.entry_work.set(request.usage().work);
            if self.entry.parent() == Some(directory) {
                let path = copy_path_with_request(request, &self.entry)?;
                self.visited.set(self.visited.get() + 1);
                visit(path)?;
            }
            let error = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "y");
            Err(load_error(
                request,
                failure,
                LoadError::unreadable_with_control(request.control(), directory, &error),
            ))
        }

        fn read_source(
            &self,
            _request: &CompilerRequest,
            path: &Path,
            _failure: LoadFailure,
        ) -> Result<String, CompilerError> {
            panic!("unexpected disk read for {}", path.display())
        }
    }

    fn unreadable(request: &CompilerRequest) -> CompilerError {
        let error = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "y");
        load_error(
            request,
            LoadFailure::Stop,
            LoadError::unreadable_with_control(request.control(), Path::new("x"), &error),
        )
    }

    fn request(work: u64, storage: u64) -> CompilerRequest {
        CompilerRequest::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        )
    }

    fn sorted_paths(mut paths: Vec<PathBuf>) -> (Vec<PathBuf>, CompilerUsage) {
        let request = CompilerRequest::new(CompilerProfile::default());
        sort_paths(&request, &mut paths).unwrap();
        let usage = request.usage();
        request.try_publish().unwrap();
        (paths, usage)
    }

    #[derive(Clone, Copy)]
    enum PartialModuleLoad {
        Program,
        Project,
    }

    fn partial_module_load(
        shape: PartialModuleLoad,
        request: &CompilerRequest,
        calls: &std::cell::Cell<usize>,
        second_entry_work: &std::cell::Cell<u64>,
    ) -> Result<(), CompilerError> {
        let root = PathBuf::from("partial-module-owner");
        let access = FakeAccess {
            entries: Vec::new(),
            present: false,
            visited: std::cell::Cell::new(0),
        };
        let mut analyze = |name: &str, path: &str, source: String, _prelude: bool| {
            calls.set(calls.get() + 1);
            if calls.get() == 2 {
                second_entry_work.set(request.usage().work);
                assert!(request.cancel_handle().cancel());
                return Err(CompilerError::Cancelled);
            }
            analysis::analyze_source(name, path, source)
        };
        match shape {
            PartialModuleLoad::Program => {
                let entry = root.join("main.wzi");
                let sources = vec![
                    (
                        entry.display().to_string(),
                        "import dep\nfn main() {}\n".to_string(),
                    ),
                    (
                        root.join("dep.wzi").display().to_string(),
                        "fn value() {}\n".to_string(),
                    ),
                ];
                load_program_with_access(
                    request,
                    &entry,
                    &sources,
                    &access,
                    LoadFailure::Stop,
                    &mut analyze,
                )
                .map(drop)
            }
            PartialModuleLoad::Project => {
                let sources = vec![
                    (
                        root.join("src/a.wzi").display().to_string(),
                        "fn a() {}\n".to_string(),
                    ),
                    (
                        root.join("src/b.wzi").display().to_string(),
                        "fn b() {}\n".to_string(),
                    ),
                ];
                load_project_with_access(
                    request,
                    &root,
                    &sources,
                    &access,
                    LoadFailure::Stop,
                    &mut analyze,
                )
                .map(drop)
            }
        }
    }

    #[test]
    fn program_and_project_modules_precharge_partial_owner_retirement() {
        for shape in [PartialModuleLoad::Program, PartialModuleLoad::Project] {
            let measured = CompilerRequest::new(CompilerProfile::default());
            let calls = std::cell::Cell::new(0);
            let boundary = std::cell::Cell::new(0);
            assert_eq!(
                partial_module_load(shape, &measured, &calls, &boundary),
                Err(CompilerError::Cancelled)
            );
            assert_eq!(calls.get(), 2);
            let boundary = boundary.get();
            assert!(boundary > COLLECTION_SHELL_RETIREMENT_WORK + MODULE_DATA_RETIREMENT_WORK);
            assert_eq!(measured.usage().work, boundary);
            assert_eq!(measured.try_publish(), Err(CompilerError::Cancelled));

            let exact = request(boundary, CompilerLimits::V1.storage);
            let calls = std::cell::Cell::new(0);
            let exact_boundary = std::cell::Cell::new(0);
            assert_eq!(
                partial_module_load(shape, &exact, &calls, &exact_boundary),
                Err(CompilerError::Cancelled)
            );
            assert_eq!(calls.get(), 2);
            assert_eq!(exact_boundary.get(), boundary);
            assert_eq!(exact.usage().work, boundary);
            assert_eq!(exact.try_publish(), Err(CompilerError::Cancelled));

            let one_under = request(boundary - 1, CompilerLimits::V1.storage);
            let calls = std::cell::Cell::new(0);
            let refused_boundary = std::cell::Cell::new(0);
            let error = partial_module_load(shape, &one_under, &calls, &refused_boundary)
                .expect_err("second module owner requires its whole retirement permit");
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(calls.get(), 1);
            assert_eq!(refused_boundary.get(), 0);
            assert_eq!(
                one_under.usage().work,
                boundary - MODULE_DATA_RETIREMENT_WORK
            );
            assert_eq!(one_under.try_publish(), Err(error));

            let no_shell = request(0, CompilerLimits::V1.storage);
            let calls = std::cell::Cell::new(0);
            let boundary = std::cell::Cell::new(0);
            let error = partial_module_load(shape, &no_shell, &calls, &boundary)
                .expect_err("module collection requires its retirement permit");
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(calls.get(), 0);
            assert_eq!(boundary.get(), 0);
            assert_eq!(no_shell.usage(), CompilerUsage::default());
            assert_eq!(no_shell.try_publish(), Err(error));
        }
    }

    #[test]
    fn load_error_text_has_exact_limits_and_sticky_abnormal_exits() {
        let measured = CompilerRequest::new(CompilerProfile::default());
        let expected = unreadable(&measured);
        assert_eq!(
            expected,
            CompilerError::Load(LoadError {
                code: "cannot-read",
                path: "x".into(),
                message: "cannot read x: permission denied".into(),
            })
        );
        let usage = measured.usage();
        assert_eq!(
            usage,
            CompilerUsage {
                work: 65,
                storage: 116,
                ..CompilerUsage::default()
            }
        );
        assert_eq!(unreadable(&measured), expected);
        assert_eq!(measured.usage(), usage);
        assert_eq!(measured.try_publish(), Err(expected.clone()));

        let exact = request(usage.work, usage.storage);
        assert_eq!(unreadable(&exact), expected);
        assert_eq!(exact.usage(), usage);

        for limited in [
            request(usage.work - 1, usage.storage),
            request(usage.work, usage.storage - 1),
        ] {
            let error = unreadable(&limited);
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(limited.poll(), Err(error.clone()));
            assert_eq!(limited.try_publish(), Err(error));
        }

        let cancelled = request(usage.work, usage.storage);
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(unreadable(&cancelled), CompilerError::Cancelled);
        assert_eq!(cancelled.usage(), CompilerUsage::default());
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    }

    #[test]
    fn joined_paths_refuse_before_allocating_a_result() {
        let base = Path::new("root");
        let child = Path::new("src");
        let measured = CompilerRequest::new(CompilerProfile::default());
        let expected = join_path_with_request(&measured, base, child).unwrap();
        assert_eq!(expected, base.join(child));
        let usage = measured.usage();
        assert_eq!(
            usage,
            CompilerUsage {
                work: 9,
                storage: 72,
                ..CompilerUsage::default()
            }
        );

        let exact = request(usage.work, usage.storage);
        assert_eq!(join_path_with_request(&exact, base, child), Ok(expected));
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();

        for limited in [
            request(usage.work - 1, usage.storage),
            request(usage.work, usage.storage - 1),
        ] {
            let error = join_path_with_request(&limited, base, child).unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(limited.usage(), CompilerUsage::default());
            assert_eq!(limited.poll(), Err(error.clone()));
            assert_eq!(limited.try_publish(), Err(error));
        }

        let cancelled = request(usage.work, usage.storage);
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            join_path_with_request(&cancelled, base, child),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(cancelled.usage(), CompilerUsage::default());
    }

    #[test]
    fn loaded_name_reservation_has_exact_limits_and_preserves_the_set_on_refusal() {
        let measured = CompilerRequest::new(CompilerProfile::default());
        let mut measured_set = HashSet::new();
        let mut measured_capacity = 0;
        insert_loaded(
            &measured,
            &mut measured_set,
            &mut measured_capacity,
            "x".into(),
        )
        .unwrap();
        assert_eq!(measured_set, HashSet::from(["x".to_string()]));
        assert_eq!(measured_capacity, 4);
        let usage = measured.usage();
        assert_eq!(
            usage,
            CompilerUsage {
                work: 2,
                storage: 96,
                ..CompilerUsage::default()
            }
        );

        let exact = request(usage.work, usage.storage);
        let mut exact_set = HashSet::new();
        let mut exact_capacity = 0;
        insert_loaded(&exact, &mut exact_set, &mut exact_capacity, "x".into()).unwrap();
        assert_eq!(exact_set, measured_set);
        assert_eq!(exact_capacity, measured_capacity);
        assert_eq!(exact.usage(), usage);

        for limited in [
            request(usage.work - 1, usage.storage),
            request(usage.work, usage.storage - 1),
        ] {
            let mut values = HashSet::new();
            let mut capacity = 0;
            let error =
                insert_loaded(&limited, &mut values, &mut capacity, "x".into()).unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert!(values.is_empty());
            assert_eq!(capacity, 0);
            assert_eq!(limited.poll(), Err(error.clone()));
            assert_eq!(limited.try_publish(), Err(error));
        }

        let cancelled = request(usage.work, usage.storage);
        assert!(cancelled.cancel_handle().cancel());
        let mut values = HashSet::new();
        let mut capacity = 0;
        assert_eq!(
            insert_loaded(&cancelled, &mut values, &mut capacity, "x".into()),
            Err(CompilerError::Cancelled)
        );
        assert!(values.is_empty());
        assert_eq!(capacity, 0);
        assert_eq!(cancelled.usage(), CompilerUsage::default());
    }

    #[test]
    fn module_path_scans_and_stem_copy_have_exact_request_limits() {
        let path = Path::new("src/Main.wzi");
        let scans = CompilerRequest::new(CompilerProfile::default());
        assert_eq!(
            module_stem_text_with_request(&scans, path).unwrap(),
            Some("Main")
        );
        let scan_work = scans.usage().work;
        scans.try_publish().unwrap();

        let no_name_owner = request(scan_work, CompilerLimits::V1.storage);
        let error = module_name_with_request(&no_name_owner, path, LoadFailure::Stop).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(no_name_owner.usage().work, scan_work);
        assert_eq!(no_name_owner.usage().storage, 0);
        assert_eq!(no_name_owner.try_publish(), Err(error));

        let no_name_copy = request(scan_work + 1, CompilerLimits::V1.storage);
        let error = module_name_with_request(&no_name_copy, path, LoadFailure::Stop).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(no_name_copy.usage().work, scan_work);
        assert_eq!(no_name_copy.usage().storage, 0);
        assert_eq!(no_name_copy.try_publish(), Err(error));

        let measured = CompilerRequest::new(CompilerProfile::default());
        assert!(path_extension_is_with_request(&measured, path, "wzi").unwrap());
        assert!(path_file_stem_is_with_request(&measured, path, "Main").unwrap());
        assert_eq!(
            module_name_with_request(&measured, path, LoadFailure::Stop).unwrap(),
            "Main"
        );
        let usage = measured.usage();
        assert!(usage.work > 0);
        assert!(usage.storage > 0);

        let exact = request(usage.work, usage.storage);
        assert!(path_extension_is_with_request(&exact, path, "wzi").unwrap());
        assert!(path_file_stem_is_with_request(&exact, path, "Main").unwrap());
        assert_eq!(
            module_name_with_request(&exact, path, LoadFailure::Stop).unwrap(),
            "Main"
        );
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();

        for limited in [
            request(usage.work - 1, usage.storage),
            request(usage.work, usage.storage - 1),
        ] {
            let result = (|| {
                path_extension_is_with_request(&limited, path, "wzi")?;
                path_file_stem_is_with_request(&limited, path, "Main")?;
                module_name_with_request(&limited, path, LoadFailure::Stop)
            })();
            let error = result.unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(limited.poll(), Err(error.clone()));
            assert_eq!(limited.try_publish(), Err(error));
        }

        let cancelled = request(usage.work, usage.storage);
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            path_extension_is_with_request(&cancelled, path, "wzi"),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(cancelled.usage(), CompilerUsage::default());
    }

    #[test]
    fn module_lookup_scans_the_directory_before_returning_an_exact_match() {
        let directory = Path::new("root");
        let wanted = directory.join("wanted.wzi");
        let later = directory.join("a-much-longer-ignored-name.wzi");
        let lookup = |entries| {
            let access = FakeAccess {
                entries,
                present: true,
                visited: std::cell::Cell::new(0),
            };
            let request = CompilerRequest::new(CompilerProfile::default());
            let found = find_module(
                &request,
                directory,
                "wanted",
                &[],
                &access,
                LoadFailure::Stop,
            );
            let visited = access.visited.get();
            let usage = request.usage();
            request.try_publish().unwrap();
            (found, visited, usage)
        };

        let forward = lookup(vec![wanted.clone(), later.clone()]);
        let reverse = lookup(vec![later, wanted.clone()]);
        assert_eq!(forward.0, Ok(Some(wanted.clone())));
        assert_eq!(reverse.0, forward.0);
        assert_eq!(forward.1, 2);
        assert_eq!(reverse.1, forward.1);
        assert_eq!(reverse.2, forward.2);

        for entries in [
            vec![
                wanted.clone(),
                directory.join("a-much-longer-ignored-name.wzi"),
            ],
            vec![directory.join("a-much-longer-ignored-name.wzi"), wanted],
        ] {
            let access = FakeAccess {
                entries,
                present: true,
                visited: std::cell::Cell::new(0),
            };
            let limited = request(forward.2.work - 1, CompilerLimits::V1.storage);
            let error = find_module(
                &limited,
                directory,
                "wanted",
                &[],
                &access,
                LoadFailure::Stop,
            )
            .unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(limited.poll(), Err(error.clone()));
            assert_eq!(limited.try_publish(), Err(error));
        }
    }

    #[test]
    fn editor_only_modules_survive_missing_directories_in_sorted_order() {
        let root = PathBuf::from("editor-only-project");
        let sources = vec![
            (
                root.join("src/zeta.wzi").display().to_string(),
                String::new(),
            ),
            (
                format!("untitled:{}", root.join("src/ghost.wzi").display()),
                String::new(),
            ),
            (
                root.join("src/alpha.wzi").display().to_string(),
                String::new(),
            ),
            (
                root.join("tests/beta.wzi").display().to_string(),
                String::new(),
            ),
        ];
        let access = FakeAccess {
            entries: Vec::new(),
            present: false,
            visited: std::cell::Cell::new(0),
        };
        let request = CompilerRequest::new(CompilerProfile::default());
        let db = RootDatabase::default();
        let role = analysis::check_path_role_with_request(&request, &root).unwrap();
        let (modules, _) = load_project_with_access(
            &request,
            &root,
            &sources,
            &access,
            LoadFailure::Stop,
            &mut |name, path, source, prelude| {
                db.with_database(|db| {
                    analysis::analyze(&request, db, &role, name, path, source, prelude)
                })
            },
        )
        .unwrap();

        assert_eq!(
            modules
                .iter()
                .filter(|module| !module.is_prelude())
                .map(|module| module.name.as_str())
                .collect::<Vec<_>>(),
            ["alpha", "zeta", "beta"]
        );
        assert_eq!(access.visited.get(), 0);
        request.try_publish().unwrap();
    }

    #[test]
    fn path_sort_ties_use_the_native_spelling() {
        let upper = PathBuf::from("src/A.wzi");
        let lower = PathBuf::from("src/a.wzi");
        let (forward, forward_usage) = sorted_paths(vec![upper.clone(), lower.clone()]);
        let (reverse, reverse_usage) = sorted_paths(vec![lower.clone(), upper.clone()]);
        assert_eq!(forward, [upper, lower]);
        assert_eq!(reverse, forward);
        assert_eq!(reverse_usage, forward_usage);
    }

    #[cfg(unix)]
    #[test]
    fn lossy_path_sort_ties_have_one_raw_order_and_bill() {
        use std::os::unix::ffi::OsStringExt;

        let shorter = PathBuf::from(std::ffi::OsString::from_vec(b"src/x\xff.wzi".to_vec()));
        let longer = PathBuf::from(std::ffi::OsString::from_vec(b"src/x\xe2\x82.wzi".to_vec()));
        assert_eq!(shorter.to_string_lossy(), longer.to_string_lossy());

        let (forward, forward_usage) = sorted_paths(vec![shorter.clone(), longer.clone()]);
        let (reverse, reverse_usage) = sorted_paths(vec![longer, shorter]);
        assert_eq!(reverse, forward);
        assert_eq!(reverse_usage, forward_usage);
    }

    #[test]
    fn partial_directory_enumeration_prepays_path_collection_retirement() {
        let root = PathBuf::from("partial-directory-enumeration");
        let entry = root.join("src/main.wzi");
        let access = PartialFailureAccess {
            entry: entry.clone(),
            entered: std::cell::Cell::new(0),
            visited: std::cell::Cell::new(0),
            entry_work: std::cell::Cell::new(0),
        };
        let measured = CompilerRequest::new(CompilerProfile::default());
        let result = load_project_with_access(
            &measured,
            &root,
            &[],
            &access,
            LoadFailure::Recover,
            &mut |_, _, _, _| panic!("enumeration failure reached analysis"),
        );
        let Err(CompilerError::Load(error)) = result else {
            panic!("directory I/O failure did not remain recoverable")
        };
        assert_eq!(error.code, "cannot-read");
        assert_eq!(access.entered.get(), 1);
        assert_eq!(access.visited.get(), 1);
        assert_eq!(measured.poll(), Ok(()));

        let boundary = access.entry_work.get();
        assert!(boundary > 0);
        let exact = request(boundary, CompilerLimits::V1.storage);
        let exact_access = PartialFailureAccess {
            entry: entry.clone(),
            entered: std::cell::Cell::new(0),
            visited: std::cell::Cell::new(0),
            entry_work: std::cell::Cell::new(0),
        };
        let error = match load_project_with_access(
            &exact,
            &root,
            &[],
            &exact_access,
            LoadFailure::Recover,
            &mut |_, _, _, _| panic!("work refusal reached analysis"),
        ) {
            Ok(_) => panic!("exact boundary unexpectedly loaded a project"),
            Err(error) => error,
        };
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(exact_access.entered.get(), 1);
        assert_eq!(exact_access.visited.get(), 0);
        assert_eq!(exact.usage().work, boundary);

        let one_under = request(boundary - 1, CompilerLimits::V1.storage);
        let limited_access = PartialFailureAccess {
            entry,
            entered: std::cell::Cell::new(0),
            visited: std::cell::Cell::new(0),
            entry_work: std::cell::Cell::new(0),
        };
        let error = match load_project_with_access(
            &one_under,
            &root,
            &[],
            &limited_access,
            LoadFailure::Recover,
            &mut |_, _, _, _| panic!("work refusal reached analysis"),
        ) {
            Ok(_) => panic!("one-under boundary unexpectedly loaded a project"),
            Err(error) => error,
        };
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(limited_access.entered.get(), 0);
        assert_eq!(limited_access.visited.get(), 0);
        assert_eq!(one_under.usage().work, boundary - 1);
    }
}
