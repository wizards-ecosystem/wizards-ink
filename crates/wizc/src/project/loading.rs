pub(super) mod access;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::RootDatabase;
use crate::ast;
use crate::compiler_control::CompilerControl;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    admit_collection_shell, copy_prepaid_text, finish_collection, next_len, retire_collection,
    retire_text, text_eq, u64_len,
};
use crate::compiler_control::{
    CompilerError, CompilerRequest, LOGICAL_NODE_BYTES, ProgramSize, canonical_sort_work,
};
use crate::level::Level;
use crate::package::{self, PackageScope};

#[cfg(not(target_family = "wasm"))]
use super::ConfinedSourceRoot;
use super::{
    LoadError, MODULE_DATA_RETIREMENT_WORK, ModuleData, PRELUDE, analysis,
    charge_path_retirement_walk, copy_path_with_request, file_key_with_request,
    is_virtual_uri_with_request, join_path_with_request, module_stem_text_with_request,
    path_extension_is_with_request, path_file_name_is_with_request, path_file_stem_is_with_request,
    path_text_with_request, publish_default, same_file_with_request,
};
use access::{AmbientSourceAccess, InvalidSource, SourceAccess};

type ModuleAnalyzer<'load> =
    dyn FnMut(&str, &str, &str, ModuleOrigin) -> Result<ModuleData, CompilerError> + 'load;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModuleOrigin {
    Standard,
    Program(Level),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LoadFailureMode {
    Stop,
    Recover,
}

impl LoadFailureMode {
    pub(super) fn resolve(
        self,
        meter: &CompilerControl,
        outcome: Result<LoadError, CompilerError>,
    ) -> CompilerError {
        match outcome {
            Ok(error) if self == Self::Recover => CompilerError::Load(error),
            Ok(error) => meter.stop_error(CompilerError::Load(error)),
            Err(error) => meter.stop_error(error),
        }
    }
}

struct LoadedModules<'load, 'analyzer> {
    modules: &'load mut Vec<ModuleData>,
    capacity: &'load mut u64,
    analyze: &'load mut ModuleAnalyzer<'analyzer>,
    // Only a program loaded from its entry is loaded in program order, so only it is counted as it loads.
    size: Option<ProgramSize>,
    // The package the program modules being loaded belong to; a dependency's modules are named under it.
    scope: Option<Arc<PackageScope>>,
    // The level that package is read at.
    level: Level,
}

impl<'load, 'analyzer> LoadedModules<'load, 'analyzer> {
    fn new(
        modules: &'load mut Vec<ModuleData>,
        capacity: &'load mut u64,
        analyze: &'load mut ModuleAnalyzer<'analyzer>,
        size: Option<ProgramSize>,
    ) -> Self {
        Self {
            modules,
            capacity,
            analyze,
            size,
            scope: None,
            level: Level::CURRENT,
        }
    }

    fn enter(&mut self, scope: &Arc<PackageScope>, level: Level) {
        self.scope = Some(Arc::clone(scope));
        self.level = level;
    }

    fn program(&self) -> ModuleOrigin {
        ModuleOrigin::Program(self.level)
    }

    fn analyze_module(
        &mut self,
        request: &CompilerRequest,
        name: &str,
        path: &str,
        source: &str,
        origin: ModuleOrigin,
    ) -> Result<ModuleData, CompilerError> {
        admit_module_data_owner(request)?;
        let mut module = (self.analyze)(name, path, source, origin)?;
        if matches!(origin, ModuleOrigin::Program(_)) {
            module.package.clone_from(&self.scope);
        }
        Ok(module)
    }

    /// The name a module of the package being loaded goes by: bare for the root, `package.module` below it.
    fn qualify(&self, request: &CompilerRequest, stem: String) -> Result<String, CompilerError> {
        let Some(scope) = self.scope.as_ref().filter(|scope| !scope.label.is_empty()) else {
            return Ok(stem);
        };
        let qualified = request.format_text(format_args!("{}.{stem}", scope.label))?;
        retire_text(request.control(), &stem)?;
        Ok(qualified)
    }

    fn push(&mut self, request: &CompilerRequest, module: ModuleData) -> Result<(), CompilerError> {
        if let Some(size) = &mut self.size {
            size.count_module(request.control())?;
            size.count_import_edges(request.control(), module.ast().import_edges)?;
        }
        push(request, self.modules, self.capacity, module)
    }

    /// The prelude, unless present, and every standard module any loaded module imports, each once.
    fn append_prelude(&mut self, request: &CompilerRequest) -> Result<(), CompilerError> {
        if !has_standard(request, self.modules, PRELUDE)? {
            self.append_standard(request, &crate::standard::PRELUDE_SOURCE, PRELUDE)?;
        }
        let mut index = 0;
        while index < self.modules.len() {
            request.control().charge_work(1)?;
            for import in standard_imports(request, self.modules[index].ast())? {
                if !has_standard(request, self.modules, import.name)? {
                    self.append_standard(request, import, import.path)?;
                }
            }
            index += 1;
        }
        request.poll()
    }

    fn append_standard(
        &mut self,
        request: &CompilerRequest,
        standard: &'static crate::standard::StandardSource,
        path: &str,
    ) -> Result<(), CompilerError> {
        request.admit_source(path, standard.text)?;
        let source = copy_prepaid_text(request.control(), standard.text)?;
        let module = self.analyze_module(
            request,
            standard.name,
            path,
            &source,
            ModuleOrigin::Standard,
        )?;
        self.push(request, module)
    }
}

struct SourceLookup<'load, Access: ?Sized> {
    request: &'load CompilerRequest,
    sources: &'load [(String, String)],
    access: &'load Access,
    failure: LoadFailureMode,
}

impl<Access: SourceAccess + ?Sized> SourceLookup<'_, Access> {
    fn load_program(
        &self,
        entry: &Path,
        analyze: &mut ModuleAnalyzer<'_>,
    ) -> Result<Vec<ModuleData>, CompilerError> {
        let request = self.request;
        let root = project_root(request, entry)?;
        let graph = self.package_graph(&root)?;
        let (mut modules, mut module_capacity) = new_module_collection(request)?;
        let mut loaded_modules = LoadedModules::new(
            &mut modules,
            &mut module_capacity,
            analyze,
            Some(ProgramSize::default()),
        );
        if let Some(graph) = &graph {
            loaded_modules.enter(&graph.root, graph.root_file.level);
        }
        let source = self.read_with(entry, || {
            self.access.read_entry(request, entry, self.failure)
        })?;
        let name = module_name_with_request(request, entry, self.failure)?;
        let path = path_text_with_request(request, entry)?;
        let entry_module = loaded_modules.analyze_module(
            request,
            &name,
            &path,
            &source,
            loaded_modules.program(),
        )?;
        retire_text(request.control(), &path)?;
        let search_directories = program_search_directories(request, entry)?;
        self.refuse_entry_duplicates(&search_directories, &name)?;
        loaded_modules.push(request, entry_module)?;
        admit_scalar_collection_owner(request)?;
        let mut seen = HashSet::new();
        let mut seen_capacity = 0;
        insert_seen(request, &mut seen, &mut seen_capacity, name)?;
        self.load_imports(
            &search_directories,
            &mut seen,
            &mut seen_capacity,
            &mut loaded_modules,
        )?;
        if let Some(graph) = &graph {
            self.load_dependencies(&root, graph, &mut loaded_modules)?;
        }
        loaded_modules.append_prelude(request)?;
        retire_paths(request, &search_directories)?;
        retire_collection(request.control(), seen.iter(), true, |meter, name| {
            retire_text(meter, name)
        })?;
        request.control().poll()?;
        Ok(modules)
    }

    fn read_with(
        &self,
        path: &Path,
        read: impl FnOnce() -> Result<String, CompilerError>,
    ) -> Result<String, CompilerError> {
        let request = self.request;
        request.control().poll()?;
        let spelling = path_text_with_request(request, path)?;
        let loaded = (|| {
            for (file, source) in self.sources {
                request.control().charge_work(1)?;
                if same_file_with_request(request, file, &spelling)? {
                    request.admit_source(&spelling, source)?;
                    return copy_prepaid_text(request.control(), source);
                }
            }
            let source = read()?;
            request.admit_source(&spelling, &source)?;
            Ok(source)
        })();
        if request.poll().is_ok() {
            retire_text(request.control(), &spelling)?;
        }
        loaded
    }

    fn refuse_entry_duplicates(
        &self,
        search_directories: &[PathBuf],
        name: &str,
    ) -> Result<(), CompilerError> {
        let matches = self.find_modules(search_directories, name)?;
        self.refuse_duplicate_module(name, &matches)?;
        retire_paths(self.request, &matches)
    }

    fn load_imports(
        &self,
        search_directories: &[PathBuf],
        seen: &mut HashSet<String>,
        seen_capacity: &mut u64,
        modules: &mut LoadedModules<'_, '_>,
    ) -> Result<(), CompilerError> {
        let request = self.request;
        let mut cursor = 0;
        while cursor < modules.modules.len() {
            request.control().charge_work(1)?;
            let wanted = local_imports(request, modules.modules[cursor].ast())?;
            cursor += 1;
            retire_collection(request.control(), wanted.into_iter(), true, |_, import| {
                self.load_import(&import, search_directories, seen, seen_capacity, modules)
            })?;
        }
        Ok(())
    }

    fn find_modules(
        &self,
        search_directories: &[PathBuf],
        name: &str,
    ) -> Result<Vec<PathBuf>, CompilerError> {
        let request = self.request;
        admit_scalar_collection_owner(request)?;
        let mut matches = Vec::new();
        let mut capacity = 0;
        for directory in search_directories {
            request.control().charge_work(1)?;
            let Some(path) = self.find_module(directory, name)? else {
                continue;
            };
            if contains_path(request, &matches, &path)? {
                charge_path_retirement_walk(request)?;
            } else {
                push(request, &mut matches, &mut capacity, path)?;
            }
        }
        Ok(matches)
    }

    fn refuse_duplicate_module(
        &self,
        name: &str,
        matches: &[PathBuf],
    ) -> Result<(), CompilerError> {
        if matches.len() > 1 {
            return Err(self.failure.resolve(
                self.request.control(),
                LoadError::duplicate_module_in(
                    self.request.control(),
                    name,
                    &matches[0],
                    &matches[1],
                ),
            ));
        }
        Ok(())
    }

    fn load_import(
        &self,
        import: &str,
        search_directories: &[PathBuf],
        seen: &mut HashSet<String>,
        seen_capacity: &mut u64,
        modules: &mut LoadedModules<'_, '_>,
    ) -> Result<(), CompilerError> {
        let request = self.request;
        let meter = request.control();
        meter.work(import.len() as u64)?;
        if seen.contains(import) {
            return retire_text(meter, import);
        }
        let matches = self.find_modules(search_directories, import)?;
        self.refuse_duplicate_module(import, &matches)?;
        let mut path = None;
        retire_collection(meter, matches.into_iter(), true, |_, candidate| {
            path = Some(candidate);
            Ok(())
        })?;
        let name = copy_prepaid_text(meter, import)?;
        insert_seen(request, seen, seen_capacity, name)?;
        let Some(path) = path else {
            return retire_text(meter, import);
        };
        let source = self.read_source(&path)?;
        let path = path_text_with_request(request, &path)?;
        let module = modules.analyze_module(request, import, &path, &source, modules.program())?;
        modules.push(request, module)?;
        retire_text(meter, &path)?;
        charge_path_retirement_walk(request)?;
        retire_text(meter, import)
    }

    fn find_module(
        &self,
        directory: &Path,
        import: &str,
    ) -> Result<Option<PathBuf>, CompilerError> {
        let request = self.request;
        let mut found = None;
        self.access.visit_source_paths(
            request,
            directory,
            self.failure,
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
        for (file, _) in self.sources {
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

    fn read_source(&self, path: &Path) -> Result<String, CompilerError> {
        self.read_with(path, || {
            self.access.read_source(self.request, path, self.failure)
        })
    }

    fn load_project(
        &self,
        root: &Path,
        analyze: &mut ModuleAnalyzer<'_>,
    ) -> Result<(Vec<ModuleData>, usize), CompilerError> {
        let request = self.request;
        let graph = self.package_graph(root)?;
        let (mut modules, mut module_capacity) = new_module_collection(request)?;
        let mut project = LoadedModules::new(&mut modules, &mut module_capacity, analyze, None);
        if let Some(graph) = &graph {
            project.enter(&graph.root, graph.root_file.level);
        }
        let loaded = self.load_project_modules(root, graph.as_ref(), &mut project);
        match loaded {
            Ok(entry) => Ok((modules, entry)),
            Err(error) if request.poll().is_ok() => {
                charge_module_data_collection_retirement_walk(request, &modules)?;
                Err(error)
            }
            Err(error) => Err(error),
        }
    }

    fn load_project_modules(
        &self,
        root: &Path,
        graph: Option<&package::Loaded>,
        project: &mut LoadedModules<'_, '_>,
    ) -> Result<usize, CompilerError> {
        let request = self.request;
        for name in ["src", "tests"] {
            self.load_project_directory(root, name, project)?;
        }
        if project.modules.is_empty() {
            return Err(self.failure.resolve(
                request.control(),
                LoadError::no_sources_in(request.control(), root),
            ));
        }
        let mut entry = 0;
        for (index, module) in project.modules.iter().enumerate() {
            request.control().charge_work(1)?;
            if module.name == "main" {
                entry = index;
                break;
            }
        }
        if let Some(graph) = graph {
            self.load_dependencies(root, graph, project)?;
        }
        project.append_prelude(request)?;
        request.control().poll()?;
        Ok(entry)
    }

    fn load_project_directory(
        &self,
        root: &Path,
        name: &str,
        project: &mut LoadedModules<'_, '_>,
    ) -> Result<(), CompilerError> {
        let request = self.request;
        let directory = join_path_with_request(request, root, Path::new(name))?;
        admit_scalar_collection_owner(request)?;
        let mut paths = Vec::new();
        let mut path_capacity = 0;
        let loaded =
            self.load_directory_modules(&directory, &mut paths, &mut path_capacity, project);
        if request.poll().is_ok() {
            retire_paths(request, &paths)?;
            drop(paths);
            charge_path_retirement_walk(request)?;
            drop(directory);
        }
        loaded
    }

    fn load_directory_modules(
        &self,
        directory: &Path,
        paths: &mut Vec<PathBuf>,
        path_capacity: &mut u64,
        project: &mut LoadedModules<'_, '_>,
    ) -> Result<(), CompilerError> {
        let request = self.request;
        let buffered = self.has_buffered_child(directory)?;
        request.control().charge_work(1)?;
        let present = self.access.visit_source_paths(
            request,
            directory,
            self.failure,
            InvalidSource::Reject,
            &mut |path| push(request, paths, path_capacity, path),
        )?;
        if !present && !buffered {
            return Ok(());
        }
        self.add_buffered_paths(directory, paths, path_capacity)?;
        sort_paths(request, paths)?;
        for path in paths.iter() {
            self.load_project_module(path, project)?;
        }
        Ok(())
    }

    #[cfg(not(target_family = "wasm"))]
    fn package_graph(&self, root: &Path) -> Result<Option<package::Loaded>, CompilerError> {
        let request = self.request;
        if let Some(graph) = self.access.staged_graph() {
            return Ok(Some(graph.clone()));
        }
        let Some(project) = self.access.package_project(request, root)? else {
            return Ok(None);
        };
        package::load_graph(request, &project).map_err(|error| match error {
            CompilerError::Load(load) => self.failure.resolve(request.control(), Ok(load)),
            other => other,
        })
    }

    #[cfg(target_family = "wasm")]
    #[expect(
        clippy::unused_self,
        clippy::unnecessary_wraps,
        reason = "a browser has no package cache to read"
    )]
    fn package_graph(&self, _root: &Path) -> Result<Option<package::Loaded>, CompilerError> {
        Ok(None)
    }

    /// Each active dependency's `src/`, after the root package's modules.
    fn load_dependencies(
        &self,
        root: &Path,
        graph: &package::Loaded,
        project: &mut LoadedModules<'_, '_>,
    ) -> Result<(), CompilerError> {
        let request = self.request;
        for member in &graph.members {
            project.enter(&member.scope, member.level);
            let directory = join_path_with_request(request, root, Path::new(&member.directory))?;
            self.load_hashed_sources(&directory, member, project)?;
            charge_path_retirement_walk(request)?;
        }
        project.enter(&graph.root, graph.root_file.level);
        Ok(())
    }

    /// A dependency's `src/` from the bytes its tree digest covered, never from the disk again.
    fn load_hashed_sources(
        &self,
        directory: &Path,
        member: &package::Member,
        project: &mut LoadedModules<'_, '_>,
    ) -> Result<(), CompilerError> {
        let request = self.request;
        let source_directory = join_path_with_request(request, directory, Path::new("src"))?;
        let mut sources = Vec::with_capacity(member.sources.len());
        for (name, text) in &member.sources {
            request.control().charge_work(1)?;
            let file = join_path_with_request(request, &source_directory, Path::new(name))?;
            sources.push((path_text_with_request(request, &file)?, text.clone()));
        }
        let hashed = SourceLookup {
            request,
            sources: &sources,
            access: &access::HashedSources,
            failure: self.failure,
        };
        hashed.load_project_directory(directory, "src", project)
    }

    fn has_buffered_child(&self, directory: &Path) -> Result<bool, CompilerError> {
        for (file, _) in self.sources {
            self.request.control().charge_work(1)?;
            if let Some(parent) = Path::new(file).parent()
                && same_file_path(self.request, parent, directory)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn add_buffered_paths(
        &self,
        directory: &Path,
        paths: &mut Vec<PathBuf>,
        path_capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        let request = self.request;
        for (file, _) in self.sources {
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
            if !same_file_path(request, parent, directory)? {
                continue;
            }
            if !contains_path(request, paths, path)? {
                push(
                    request,
                    paths,
                    path_capacity,
                    copy_path_with_request(request, path)?,
                )?;
            }
        }
        Ok(())
    }

    fn load_project_module(
        &self,
        path: &Path,
        project: &mut LoadedModules<'_, '_>,
    ) -> Result<(), CompilerError> {
        let request = self.request;
        request.control().charge_work(1)?;
        let name = module_name_with_request(request, path, self.failure)?;
        let name = project.qualify(request, name)?;
        let mut rendered_path = None;
        let loaded = (|| {
            for known in project.modules.iter() {
                request.control().charge_work(1 + name.len() as u64)?;
                if known.name == name {
                    return Err(self.failure.resolve(
                        request.control(),
                        LoadError::duplicate_module_in(
                            request.control(),
                            &name,
                            Path::new(&known.path),
                            path,
                        ),
                    ));
                }
            }
            let source = self.read_source(path)?;
            let rendered_path = rendered_path.insert(path_text_with_request(request, path)?);
            let origin = project.program();
            let module = project.analyze_module(request, &name, rendered_path, &source, origin)?;
            project.push(request, module)
        })();
        if request.poll().is_ok() {
            if let Some(path) = &rendered_path {
                retire_text(request.control(), path)?;
            }
            retire_text(request.control(), &name)?;
        }
        loaded
    }
}

pub(crate) fn admit_module_data_collection_owner(
    request: &CompilerRequest,
) -> Result<(), CompilerError> {
    admit_collection_shell(request.control())
}

pub(crate) fn admit_module_data_owner(request: &CompilerRequest) -> Result<(), CompilerError> {
    request.work(MODULE_DATA_RETIREMENT_WORK)
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn load_program_confined_with_analyzer(
    request: &CompilerRequest,
    root: &ConfinedSourceRoot,
    entry: &Path,
    sources: &[(String, String)],
    analyze: &mut ModuleAnalyzer<'_>,
) -> Result<Vec<ModuleData>, CompilerError> {
    let lookup = SourceLookup {
        request,
        sources,
        access: root,
        failure: LoadFailureMode::Stop,
    };
    lookup.load_program(entry, analyze)
}

pub(crate) fn charge_module_data_retirement_walk(
    request: &CompilerRequest,
) -> Result<(), CompilerError> {
    request.poll()?;
    request.work(MODULE_DATA_RETIREMENT_WORK)?;
    request.poll()
}

pub(crate) fn charge_module_data_collection_retirement_walk(
    request: &CompilerRequest,
    modules: &[ModuleData],
) -> Result<(), CompilerError> {
    retire_module_data_collection(request.control(), modules)
}

pub(crate) fn load_project_recoverable_with_analyzer(
    request: &CompilerRequest,
    root: &Path,
    sources: &[(String, String)],
    analyze: &mut ModuleAnalyzer<'_>,
) -> Result<(Vec<ModuleData>, usize), CompilerError> {
    ambient_lookup(request, sources, LoadFailureMode::Recover).load_project(root, analyze)
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn load_project_staged_with_analyzer(
    request: &CompilerRequest,
    root: &Path,
    graph: &package::Loaded,
    analyze: &mut ModuleAnalyzer<'_>,
) -> Result<(Vec<ModuleData>, usize), CompilerError> {
    let lookup = SourceLookup {
        request,
        sources: &[],
        access: &access::StagedGraphAccess {
            graph,
            own: &access::AmbientSourceAccess,
        },
        failure: LoadFailureMode::Stop,
    };
    lookup.load_project(root, analyze)
}

/// A project whose `src/` is `files` held in memory, by file name, over `graph` when it has dependencies: nothing is
/// listed or read from the disk.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn load_project_hashed_with_analyzer(
    request: &CompilerRequest,
    root: &Path,
    files: &[(String, String)],
    graph: Option<&package::Loaded>,
    analyze: &mut ModuleAnalyzer<'_>,
) -> Result<(Vec<ModuleData>, usize), CompilerError> {
    let source_directory = join_path_with_request(request, root, Path::new("src"))?;
    let mut sources = Vec::with_capacity(files.len());
    for (name, text) in files {
        request.control().charge_work(1)?;
        let file = join_path_with_request(request, &source_directory, Path::new(name))?;
        sources.push((path_text_with_request(request, &file)?, text.clone()));
    }
    let staged = graph.map(|graph| access::StagedGraphAccess {
        graph,
        own: &access::HashedSources,
    });
    let access: &dyn SourceAccess = match &staged {
        Some(staged) => staged,
        None => &access::HashedSources,
    };
    let lookup = SourceLookup {
        request,
        sources: &sources,
        access,
        failure: LoadFailureMode::Stop,
    };
    lookup.load_project(root, analyze)
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn load_project_confined_with_analyzer(
    request: &CompilerRequest,
    confined: &ConfinedSourceRoot,
    root: &Path,
    sources: &[(String, String)],
    analyze: &mut ModuleAnalyzer<'_>,
) -> Result<(Vec<ModuleData>, usize), CompilerError> {
    let lookup = SourceLookup {
        request,
        sources,
        access: confined,
        failure: LoadFailureMode::Stop,
    };
    lookup.load_project(root, analyze)
}

pub(crate) fn append_prelude_with_analyzer(
    request: &CompilerRequest,
    modules: &mut Vec<ModuleData>,
    analyze: &mut ModuleAnalyzer<'_>,
) -> Result<(), CompilerError> {
    append_prelude_with_analyzer_capacity(request, modules, &mut 0, analyze)
}

pub(crate) fn append_prelude_with_analyzer_capacity(
    request: &CompilerRequest,
    modules: &mut Vec<ModuleData>,
    capacity: &mut u64,
    analyze: &mut ModuleAnalyzer<'_>,
) -> Result<(), CompilerError> {
    LoadedModules::new(modules, capacity, analyze, None).append_prelude(request)
}

/// The standard package itself: every standard module written in Wizzy, by name, then the prelude.
pub(crate) fn load_standard_with_analyzer(
    request: &CompilerRequest,
    analyze: &mut ModuleAnalyzer<'_>,
) -> Result<Vec<ModuleData>, CompilerError> {
    let (mut modules, mut capacity) = new_module_collection(request)?;
    let mut loaded = LoadedModules::new(&mut modules, &mut capacity, analyze, None);
    let mut sources = crate::standard::MODULES;
    request.control().sort(
        crate::standard::MODULE_COUNT as u64,
        (crate::standard::MODULE_COUNT * 16) as u64,
    )?;
    sources.sort_by_key(|source| source.name);
    for source in sources {
        let path = request.format_text(format_args!("std/{}.wzi", source.imported_name()))?;
        loaded.append_standard(request, source, &path)?;
        retire_text(request.control(), &path)?;
    }
    loaded.append_standard(request, &crate::standard::PRELUDE_SOURCE, "std/prelude.wzi")?;
    Ok(modules)
}

/// One module of a program as its limits see it: its name and whether it is standard.
pub(crate) struct ProgramModule<Name> {
    pub(crate) name: Name,
    pub(crate) standard: bool,
}

/// What a module imports as the count walks it: its import edges, and the project-local and standard
/// modules it names. A standard module names no local ones.
pub(crate) struct ModuleImports {
    edges: u64,
    local: Vec<String>,
    standard: Vec<&'static crate::standard::StandardSource>,
}

impl ModuleImports {
    pub(crate) fn of(
        request: &CompilerRequest,
        module: &ast::Module,
        owner: &str,
        scope: Option<&PackageScope>,
        edges: u64,
        standard: bool,
    ) -> Result<Self, CompilerError> {
        let local = if standard {
            Vec::new()
        } else {
            qualified_imports(request, module, owner, scope)?
        };
        Ok(Self {
            edges,
            local,
            standard: standard_imports(request, module)?,
        })
    }
}

/// Counts the modules and import edges of the program `entry` reaches, in program order, whatever order
/// the `len` modules are held in: the entry, then its local imports breadth-first in source order, then the
/// prelude, then each standard module those modules import, in the order they import it. A held module
/// the entry does not reach is not part of its program. `imports` is asked only once the count reaches a
/// module, so a module is analyzed only then.
pub(crate) fn count_in_program_order<Name: AsRef<str>>(
    request: &CompilerRequest,
    len: usize,
    entry: usize,
    mut module: impl FnMut(usize) -> Result<ProgramModule<Name>, CompilerError>,
    mut imports: impl FnMut(usize) -> Result<ModuleImports, CompilerError>,
) -> Result<(), CompilerError> {
    let meter = request.control();
    admit_collection_shell(meter)?;
    let mut modules = Vec::new();
    let mut capacity = 0;
    let counted = (|| {
        meter.reserve_vec(&mut modules, &mut capacity, len)?;
        for index in 0..len {
            meter.charge_work(1)?;
            modules.push(module(index)?);
        }
        count_reached(request, &modules, entry, &mut imports)
    })();
    finish_collection(meter, modules, capacity != 0, counted, |meter, _| {
        meter.work(1)
    })
}

/// Where a module of `name` is held, among `names` sorted with standard modules after local ones.
fn held_position(
    meter: &CompilerControl,
    names: &[(bool, &str, usize)],
    standard: bool,
    name: &str,
) -> Result<Option<usize>, CompilerError> {
    let lookup_work = u64::from(usize::BITS - names.len().leading_zeros()) + 1;
    meter.work(lookup_work + u64_len(meter, name.len())?)?;
    let first = names.partition_point(|&(held, held_name, _)| (held, held_name) < (standard, name));
    Ok(match names.get(first) {
        Some(&(held, held_name, found)) if held == standard && held_name == name => Some(found),
        _ => None,
    })
}

fn count_reached<Name: AsRef<str>>(
    request: &CompilerRequest,
    modules: &[ProgramModule<Name>],
    entry: usize,
    imports: &mut impl FnMut(usize) -> Result<ModuleImports, CompilerError>,
) -> Result<(), CompilerError> {
    let meter = request.control();
    let len = modules.len();
    let mut size = ProgramSize::default();
    admit_collection_shell(meter)?;
    let mut placed = Vec::new();
    let mut placed_capacity = 0;
    meter.reserve_vec(&mut placed, &mut placed_capacity, len)?;
    admit_collection_shell(meter)?;
    let mut names = Vec::new();
    let mut names_capacity = 0;
    meter.reserve_vec(&mut names, &mut names_capacity, len)?;
    admit_collection_shell(meter)?;
    let mut queue = Vec::new();
    let mut queue_capacity = 0;
    meter.reserve_vec(&mut queue, &mut queue_capacity, len)?;
    admit_collection_shell(meter)?;
    let mut wanted: Vec<&'static str> = Vec::new();
    let mut wanted_capacity = 0;
    let counted = (|| {
        let mut key_bytes = 0u64;
        for (index, module) in modules.iter().enumerate() {
            meter.charge_work(1)?;
            placed.push(false);
            key_bytes = key_bytes
                .checked_add(u64_len(meter, module.name.as_ref().len())?)
                .ok_or_else(|| meter.overflow_error())?;
            names.push((module.standard, module.name.as_ref(), index));
        }
        meter.sort(u64_len(meter, len)?, key_bytes)?;
        names.sort_unstable();
        let find = |standard, name: &str| held_position(meter, &names, standard, name);
        if entry < len && !modules[entry].standard {
            placed[entry] = true;
            queue.push(entry);
        }
        let (mut cursor, mut wanted_cursor, mut prelude) = (0, 0, true);
        loop {
            meter.charge_work(1)?;
            if let Some(&index) = queue.get(cursor) {
                cursor += 1;
                size.count_module(meter)?;
                let ModuleImports {
                    edges,
                    local,
                    standard,
                } = imports(index)?;
                size.count_import_edges(meter, edges)?;
                retire_collection(meter, local.into_iter(), true, |meter, import| {
                    if let Some(found) = find(false, &import)?
                        && !placed[found]
                    {
                        placed[found] = true;
                        queue.push(found);
                    }
                    retire_text(meter, &import)
                })?;
                for source in standard {
                    let required = next_len(meter, wanted.len())?;
                    meter.reserve_vec(&mut wanted, &mut wanted_capacity, required)?;
                    wanted.push(source.name);
                }
                continue;
            }
            let name = if prelude {
                prelude = false;
                PRELUDE
            } else if let Some(&name) = wanted.get(wanted_cursor) {
                wanted_cursor += 1;
                name
            } else {
                break;
            };
            if let Some(found) = find(true, name)?
                && !placed[found]
            {
                placed[found] = true;
                queue.push(found);
            }
        }
        meter.poll()
    })();
    let counted = finish_collection(meter, wanted, wanted_capacity != 0, counted, |meter, _| {
        meter.work(1)
    });
    let counted = finish_collection(meter, queue, queue_capacity != 0, counted, |meter, _| {
        meter.work(1)
    });
    let counted = finish_collection(meter, names, names_capacity != 0, counted, |meter, _| {
        meter.work(1)
    });
    finish_collection(meter, placed, placed_capacity != 0, counted, |meter, _| {
        meter.work(1)
    })
}

/// Project-local modules imports name, by the module or by a type inside it ([ADR-0093]).
pub(crate) fn local_imports(
    request: &CompilerRequest,
    module: &ast::Module,
) -> Result<Vec<String>, CompilerError> {
    let meter = request.control();
    meter.work(1)?;
    let mut imports = Vec::new();
    let mut capacity = 0;
    for item in &module.items {
        meter.charge_work(1)?;
        let ast::Item::Import(import) = item else {
            continue;
        };
        let Some(name) = local_import_name(meter, import)? else {
            continue;
        };
        meter.charge_storage(LOGICAL_NODE_BYTES)?;
        let name = copy_prepaid_text(meter, name)?;
        let required = next_len(meter, imports.len())?;
        meter.reserve_vec(&mut imports, &mut capacity, required)?;
        imports.push(name);
    }
    meter.poll()?;
    Ok(imports)
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn imports_local_module(
    request: &CompilerRequest,
    module: &ast::Module,
    name: &str,
) -> Result<bool, CompilerError> {
    let meter = request.control();
    meter.work(1)?;
    for item in &module.items {
        meter.charge_work(1)?;
        let ast::Item::Import(import) = item else {
            continue;
        };
        if let Some(local) = local_import_name(meter, import)?
            && text_eq(meter, local, name)?
        {
            return Ok(true);
        }
    }
    meter.poll()?;
    Ok(false)
}

fn local_import_name<'import>(
    meter: &CompilerControl,
    import: &'import ast::Import,
) -> Result<Option<&'import str>, CompilerError> {
    Ok(match import.path.as_slice() {
        [name] => Some(name.text.as_str()),
        [name, ty]
            if crate::naming::is_canonical_in(
                meter,
                &ty.text,
                crate::naming::NameClass::UpperCamel,
            )? && !text_eq(meter, &name.text, "std")? =>
        {
            Some(name.text.as_str())
        }
        _ => None,
    })
}

/// Where an `import` names a module: one of this package's, or one of a dependency's.
pub(crate) enum ImportTarget<'path> {
    Module(&'path str),
    Package {
        package: &'path str,
        module: &'path str,
    },
}

/// The module an import path names, with a trailing type or interface name set aside ([ADR-0093]).
pub(crate) fn import_target<'path>(
    meter: &CompilerControl,
    path: &'path [ast::Name],
) -> Result<Option<ImportTarget<'path>>, CompilerError> {
    meter.work(1)?;
    let module_path = match path.split_last() {
        Some((last, prefix))
            if !prefix.is_empty()
                && crate::naming::is_canonical_in(
                    meter,
                    &last.text,
                    crate::naming::NameClass::UpperCamel,
                )?
                && !matches!(prefix, [root] if text_eq(meter, &root.text, "std")?) =>
        {
            prefix
        }
        _ => path,
    };
    Ok(match module_path {
        [root, _] if text_eq(meter, &root.text, "std")? => None,
        [name] => Some(ImportTarget::Module(&name.text)),
        [package, module] => Some(ImportTarget::Package {
            package: &package.text,
            module: &module.text,
        }),
        _ => None,
    })
}

/// The modules `module` imports that the program may hold, by the names the program holds them under.
pub(crate) fn qualified_imports(
    request: &CompilerRequest,
    module: &ast::Module,
    owner: &str,
    scope: Option<&PackageScope>,
) -> Result<Vec<String>, CompilerError> {
    let meter = request.control();
    meter.work(1)?;
    let mut imports = Vec::new();
    let mut capacity = 0;
    for item in &module.items {
        meter.charge_work(1)?;
        let ast::Item::Import(import) = item else {
            continue;
        };
        let name = match import_target(meter, &import.path)? {
            Some(ImportTarget::Module(name)) => package::qualify(owner, name),
            Some(ImportTarget::Package { package, module }) => {
                let label = scope
                    .and_then(|scope| scope.dependency(package))
                    .unwrap_or(package);
                package::qualify(label, module)
            }
            None => continue,
        };
        meter.charge_storage(LOGICAL_NODE_BYTES)?;
        meter.work(name.len() as u64)?;
        let required = next_len(meter, imports.len())?;
        meter.reserve_vec(&mut imports, &mut capacity, required)?;
        imports.push(name);
    }
    meter.poll()?;
    Ok(imports)
}

/// Whether two versions of a module import the same standard modules, in the same order.
pub(crate) fn same_standard_imports(
    request: &CompilerRequest,
    before: &ast::Module,
    after: &ast::Module,
) -> Result<bool, CompilerError> {
    let before = standard_imports(request, before)?;
    let after = standard_imports(request, after)?;
    request.work(u64_len(request.control(), before.len())?)?;
    Ok(before.len() == after.len()
        && before
            .iter()
            .zip(&after)
            .all(|(before, after)| std::ptr::eq(*before, *after)))
}

/// The standard modules written in Wizzy that `module` imports, by module or by a type inside one.
pub(crate) fn standard_imports(
    request: &CompilerRequest,
    module: &ast::Module,
) -> Result<Vec<&'static crate::standard::StandardSource>, CompilerError> {
    let meter = request.control();
    let mut found = Vec::new();
    let mut capacity = 0;
    for item in &module.items {
        meter.charge_work(1)?;
        let ast::Item::Import(import) = item else {
            continue;
        };
        let [root, name, ..] = import.path.as_slice() else {
            continue;
        };
        if !text_eq(meter, &root.text, "std")? {
            continue;
        }
        let Some(source) = crate::standard::imported(meter, &name.text)? else {
            continue;
        };
        let required = next_len(meter, found.len())?;
        meter.reserve_vec(&mut found, &mut capacity, required)?;
        found.push(source);
    }
    Ok(found)
}

/// The entry first, followed by its discovered local imports and prelude.
pub fn load_program(entry: &Path) -> Result<Vec<ModuleData>, CompilerError> {
    load_program_with_sources(entry, &[])
}

pub fn load_program_with_sources(
    entry: &Path,
    sources: &[(String, String)],
) -> Result<Vec<ModuleData>, CompilerError> {
    publish_default(|request| load_program_with_request(request, entry, sources))
}

pub fn load_program_with_request(
    request: &CompilerRequest,
    entry: &Path,
    sources: &[(String, String)],
) -> Result<Vec<ModuleData>, CompilerError> {
    with_fresh_analyzer(request, entry, |analyze| {
        load_program_with_analyzer(request, entry, sources, analyze)
    })
}

pub(crate) fn load_program_with_analyzer(
    request: &CompilerRequest,
    entry: &Path,
    sources: &[(String, String)],
    analyze: &mut ModuleAnalyzer<'_>,
) -> Result<Vec<ModuleData>, CompilerError> {
    ambient_lookup(request, sources, LoadFailureMode::Stop).load_program(entry, analyze)
}

pub fn load_project(root: &Path) -> Result<(Vec<ModuleData>, usize), CompilerError> {
    load_project_with_sources(root, &[])
}

pub fn load_project_with_sources(
    root: &Path,
    sources: &[(String, String)],
) -> Result<(Vec<ModuleData>, usize), CompilerError> {
    publish_default(|request| load_project_with_request(request, root, sources))
}

pub fn load_project_with_request(
    request: &CompilerRequest,
    root: &Path,
    sources: &[(String, String)],
) -> Result<(Vec<ModuleData>, usize), CompilerError> {
    with_fresh_analyzer(request, root, |analyze| {
        load_project_with_analyzer(request, root, sources, analyze)
    })
}

pub(crate) fn load_project_with_analyzer(
    request: &CompilerRequest,
    root: &Path,
    sources: &[(String, String)],
    analyze: &mut ModuleAnalyzer<'_>,
) -> Result<(Vec<ModuleData>, usize), CompilerError> {
    ambient_lookup(request, sources, LoadFailureMode::Stop).load_project(root, analyze)
}

/// The directory a program's package file sits in: the entry's directory, or the one above `src/` and `tests/`.
pub fn project_root(request: &CompilerRequest, entry: &Path) -> Result<PathBuf, CompilerError> {
    let directory = entry
        .parent()
        .filter(|directory| !directory.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let in_package_directory = path_file_name_is_with_request(request, directory, "src")?
        || path_file_name_is_with_request(request, directory, "tests")?;
    let root = match directory.parent() {
        Some(root) if in_package_directory => root,
        _ => directory,
    };
    copy_path_with_request(
        request,
        if root.as_os_str().is_empty() {
            Path::new(".")
        } else {
            root
        },
    )
}

fn push<T>(
    request: &CompilerRequest,
    values: &mut Vec<T>,
    capacity: &mut u64,
    value: T,
) -> Result<(), CompilerError> {
    request.control().charge_work(1)?;
    let required = next_len(request.control(), values.len())?;
    request.control().reserve_vec(values, capacity, required)?;
    values.push(value);
    Ok(())
}

fn has_standard(
    request: &CompilerRequest,
    modules: &[ModuleData],
    name: &str,
) -> Result<bool, CompilerError> {
    for module in modules {
        request.control().charge_work(1)?;
        if module.is_standard() && text_eq(request.control(), &module.name, name)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn new_module_collection(
    request: &CompilerRequest,
) -> Result<(Vec<ModuleData>, u64), CompilerError> {
    admit_module_data_collection_owner(request)?;
    Ok((Vec::new(), 0))
}

fn module_name_with_request(
    request: &CompilerRequest,
    path: &Path,
    failure: LoadFailureMode,
) -> Result<String, CompilerError> {
    let stem = module_stem_text_with_request(request, path)?;
    let Some(stem) = stem else {
        return Err(failure.resolve(
            request.control(),
            LoadError::invalid_module_path_in(request.control(), path),
        ));
    };
    copy_prepaid_text(request.control(), stem)
}

fn program_search_directories(
    request: &CompilerRequest,
    entry: &Path,
) -> Result<Vec<PathBuf>, CompilerError> {
    let directory = entry
        .parent()
        .filter(|directory| !directory.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    admit_scalar_collection_owner(request)?;
    let mut directories = Vec::new();
    let mut capacity = 0;
    push(
        request,
        &mut directories,
        &mut capacity,
        copy_path_with_request(request, directory)?,
    )?;
    if path_file_name_is_with_request(request, directory, "tests")?
        && let Some(root) = directory.parent()
    {
        push(
            request,
            &mut directories,
            &mut capacity,
            join_path_with_request(request, root, Path::new("src"))?,
        )?;
    }
    Ok(directories)
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn loose_import_name_with_request<'file>(
    request: &CompilerRequest,
    entry: &Path,
    file: &'file str,
) -> Result<Option<&'file str>, CompilerError> {
    if is_virtual_uri_with_request(request, file)? {
        return Ok(None);
    }
    let path = Path::new(file);
    if !path_extension_is_with_request(request, path, "wzi")? {
        return Ok(None);
    }
    let Some(name) = path.file_stem().and_then(|stem| stem.to_str()) else {
        return Ok(None);
    };
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let directories = program_search_directories(request, entry)?;
    let mut in_search_directory = false;
    for directory in &directories {
        request.control().charge_work(1)?;
        if same_file_path(request, parent, directory)? {
            in_search_directory = true;
        }
    }
    retire_paths(request, &directories)?;
    Ok(in_search_directory.then_some(name))
}

fn admit_scalar_collection_owner(request: &CompilerRequest) -> Result<(), CompilerError> {
    admit_collection_shell(request.control())
}

fn insert_seen(
    request: &CompilerRequest,
    seen: &mut HashSet<String>,
    capacity: &mut u64,
    name: String,
) -> Result<(), CompilerError> {
    request.control().charge_work(1 + name.len() as u64)?;
    request.control().charge_storage(LOGICAL_NODE_BYTES)?;
    let required = next_len(request.control(), seen.len())?;
    request.reserve_set(seen, capacity, required)?;
    seen.insert(name);
    request.control().poll()
}

fn retire_paths(request: &CompilerRequest, paths: &[PathBuf]) -> Result<(), CompilerError> {
    retire_collection(request.control(), paths.iter(), true, |_, _| {
        charge_path_retirement_walk(request)
    })
}

fn contains_path(
    request: &CompilerRequest,
    known: &[PathBuf],
    path: &Path,
) -> Result<bool, CompilerError> {
    for candidate in known {
        request.control().charge_work(1)?;
        if same_file_path(request, candidate, path)? {
            return Ok(true);
        }
    }
    Ok(false)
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
            .map_err(|_| request.control().overflow_error())?;
        key_bytes = key_bytes
            .checked_add(key.len() as u64)
            .and_then(|bytes| bytes.checked_add(raw_bytes))
            .and_then(|bytes| bytes.checked_add(8))
            .ok_or_else(|| request.control().overflow_error())?;
        push(request, &mut keyed, &mut capacity, (key, index, path))?;
    }
    let work = canonical_sort_work(keyed.len() as u64, key_bytes)
        .ok_or_else(|| request.control().overflow_error())?;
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

fn retire_module_data_collection(
    budget: &dyn Budget,
    modules: &[ModuleData],
) -> Result<(), CompilerError> {
    retire_collection(budget, modules.iter(), true, |budget, _| {
        budget.work(MODULE_DATA_RETIREMENT_WORK)
    })
}

fn ambient_lookup<'load>(
    request: &'load CompilerRequest,
    sources: &'load [(String, String)],
    failure: LoadFailureMode,
) -> SourceLookup<'load, AmbientSourceAccess> {
    SourceLookup {
        request,
        sources,
        access: &AmbientSourceAccess,
        failure,
    }
}

fn with_fresh_analyzer<T>(
    request: &CompilerRequest,
    path: &Path,
    load: impl FnOnce(&mut ModuleAnalyzer<'_>) -> Result<T, CompilerError>,
) -> Result<T, CompilerError> {
    request.control().poll()?;
    let db = RootDatabase::default();
    let role = analysis::check_path_role_with_request(request, path)?;
    load(&mut |name, path, source, origin| {
        db.with_database(|db| analysis::analyze(request, db, &role, name, path, source, origin))
    })
}
