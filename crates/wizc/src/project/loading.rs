pub(super) mod access;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::RootDatabase;
use crate::compiler_control::materialize::{
    Budget, admit_collection_shell, copy_owned_text, retire_collection, retire_text,
};
use crate::compiler_control::{
    CompilerError, CompilerProfile, CompilerRequest, LOGICAL_NODE_BYTES, canonical_sort_work,
};

#[cfg(not(target_family = "wasm"))]
use super::ConfinedSourceRoot;
use super::{
    LoadError, ModuleData, PRELUDE, analysis, charge_path_retirement_walk, copy_path_with_request,
    file_key_with_request, is_virtual_uri_with_request, join_path_with_request, local_imports,
    module_name_with_request, path_extension_is_with_request, path_file_name_is_with_request,
    path_file_stem_is_with_request, path_text_with_request, same_file_with_request,
    stop_load_error,
};
use access::{AmbientSourceAccess, InvalidSource, SourceAccess};

pub(crate) const MODULE_DATA_RETIREMENT_WORK: u64 = 9;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LoadFailureMode {
    Stop,
    Recover,
}

impl LoadFailureMode {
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

struct ProjectModules<'modules, Analyze> {
    modules: &'modules mut Vec<ModuleData>,
    capacity: &'modules mut u64,
    analyze: &'modules mut Analyze,
}

pub fn admit_module_data_collection_owner(request: &CompilerRequest) -> Result<(), CompilerError> {
    admit_collection_shell(request.control())
}

pub fn admit_module_data_owner(request: &CompilerRequest) -> Result<(), CompilerError> {
    request.work(MODULE_DATA_RETIREMENT_WORK)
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
        LoadFailureMode::Stop,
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
    load_program_with_access(
        request,
        entry,
        sources,
        root,
        LoadFailureMode::Stop,
        analyze,
    )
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
        LoadFailureMode::Stop,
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
        LoadFailureMode::Recover,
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
    load_project_with_access(
        request,
        root,
        sources,
        confined,
        LoadFailureMode::Stop,
        analyze,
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

fn load_program_with_access(
    request: &CompilerRequest,
    entry: &Path,
    sources: &[(String, String)],
    access: &impl SourceAccess,
    failure: LoadFailureMode,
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

fn retire_module_data_collection(
    budget: &dyn Budget,
    modules: &[ModuleData],
) -> Result<(), CompilerError> {
    retire_collection(budget, modules.iter(), true, |budget, _| {
        budget.work(MODULE_DATA_RETIREMENT_WORK)
    })
}

fn load_project_with_access(
    request: &CompilerRequest,
    root: &Path,
    sources: &[(String, String)],
    access: &impl SourceAccess,
    failure: LoadFailureMode,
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

fn new_module_collection(
    request: &CompilerRequest,
) -> Result<(Vec<ModuleData>, u64), CompilerError> {
    admit_module_data_collection_owner(request)?;
    Ok((Vec::new(), 0))
}

fn read_source(
    request: &CompilerRequest,
    path: &Path,
    sources: &[(String, String)],
    access: &impl SourceAccess,
    failure: LoadFailureMode,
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

fn admit_scalar_collection_owner(request: &CompilerRequest) -> Result<(), CompilerError> {
    admit_collection_shell(request.control())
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

fn find_modules(
    request: &CompilerRequest,
    search_dirs: &[PathBuf],
    name: &str,
    sources: &[(String, String)],
    access: &impl SourceAccess,
    failure: LoadFailureMode,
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

fn load_error(
    request: &CompilerRequest,
    failure: LoadFailureMode,
    error: Result<LoadError, CompilerError>,
) -> CompilerError {
    failure.resolve(request, error)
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

fn load_project_directory(
    request: &CompilerRequest,
    root: &Path,
    name: &str,
    sources: &[(String, String)],
    access: &impl SourceAccess,
    failure: LoadFailureMode,
    project: &mut ProjectModules<
        '_,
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

fn stop(request: &CompilerRequest, error: CompilerError) -> CompilerError {
    request.control().stop(error.clone());
    request.control().stop_reason().unwrap_or(error)
}

fn find_module(
    request: &CompilerRequest,
    directory: &Path,
    import: &str,
    sources: &[(String, String)],
    access: &impl SourceAccess,
    failure: LoadFailureMode,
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

fn load_project_module(
    request: &CompilerRequest,
    path: &Path,
    sources: &[(String, String)],
    access: &impl SourceAccess,
    failure: LoadFailureMode,
    project: &mut ProjectModules<
        '_,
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

#[cfg(test)]
mod tests;
