use super::*;
use crate::compiler_control::{LOGICAL_NODE_BYTES, LOGICAL_SLOT_BYTES};

struct DatabaseModules {
    db: RootDatabase,
    role: AnalysisRole,
    files: Vec<ModuleFile>,
    capacity: u64,
}

impl DatabaseModules {
    fn new(role: AnalysisRole) -> Self {
        Self {
            db: RootDatabase::default(),
            role,
            files: Vec::new(),
            capacity: 0,
        }
    }

    fn analyze(
        &mut self,
        request: &CompilerRequest,
        name: &str,
        path: &str,
        source: String,
        is_prelude: bool,
    ) -> Result<ModuleData, CompilerError> {
        let control = request.control();
        let required = self
            .files
            .len()
            .checked_add(1)
            .ok_or_else(|| control.stop_error(control.budget_error()))?;
        request.reserve_vec(&mut self.files, &mut self.capacity, required)?;
        control.charge_work(1)?;
        let module = self.db.with_database(|db| {
            project::module_input(request, db, name, path, source, is_prelude)
        })?;
        self.files.push(module);
        self.db.with_database(|db| {
            request
                .analyze_in(db, module, &self.role)?
                .copy_with_meter(control)
        })
    }
}

fn analyze_temporary_modules(
    request: &CompilerRequest,
    modules: Vec<ModuleData>,
    analyze: &mut impl FnMut(&str, &str, String, bool) -> Result<ModuleData, CompilerError>,
) -> Result<Vec<ModuleData>, CompilerError> {
    project::admit_module_data_collection_owner(request)?;
    let mut analyzed = Vec::new();
    let mut capacity = 0;
    let prepared = (|| -> Result<(), CompilerError> {
        request.reserve_vec(&mut analyzed, &mut capacity, modules.len())?;
        for module in modules {
            request.control().charge_work(1)?;
            let is_prelude = module.is_prelude();
            project::admit_module_data_owner(request)?;
            let module = analyze(&module.name, &module.path, module.source, is_prelude)?;
            request.control().charge_work(1)?;
            analyzed.push(module);
        }
        project::append_prelude_with_analyzer_capacity(
            request,
            &mut analyzed,
            &mut capacity,
            analyze,
        )
    })();
    if let Err(error) = prepared {
        if request.poll().is_ok() {
            project::charge_module_data_collection_retirement_walk(request, &analyzed)?;
        }
        drop(analyzed);
        return Err(error);
    }
    Ok(analyzed)
}

fn assemble_buffer_with_analyzer(
    request: &CompilerRequest,
    file: &str,
    source: &str,
    analyze: impl FnOnce(
        &CompilerRequest,
        &RootDatabase,
        &str,
        &str,
        String,
    ) -> Result<ModuleData, CompilerError>,
) -> Result<Session, CompilerError> {
    request.poll()?;
    let name = buffer_module_name_with_request(request, file)?;
    let name = copy_temporary_text(request.control(), name)?;
    let source = copy_temporary_text(request.control(), source)?;
    let db = RootDatabase::default();
    project::admit_module_data_owner(request)?;
    let module = analyze(request, &db, &name, file, source)?;
    project::admit_module_data_collection_owner(request)?;
    let mut modules = Vec::new();
    let mut capacity = 0;
    request.push_vec(&mut modules, &mut capacity, module)?;
    request.poll()?;
    project::charge_module_data_collection_retirement_walk(request, &modules)?;
    Session::from_modules_with_request(request, modules, 0)
}

fn buffer_module_name_with_request<'a>(
    request: &CompilerRequest,
    file: &'a str,
) -> Result<&'a str, CompilerError> {
    let name = if project::is_virtual_uri_with_request(request, file)? {
        "buffer"
    } else {
        project::module_stem_text_with_request(request, Path::new(file))?.unwrap_or("buffer")
    };
    Ok(name)
}

impl Session {
    /// Opens an entry file and everything it imports.
    pub fn open(entry: &Path) -> Result<Self, CompilerError> {
        publish_default(|request| Self::open_with_request(request, entry))
    }

    pub fn open_with_request(
        request: &CompilerRequest,
        entry: &Path,
    ) -> Result<Self, CompilerError> {
        Self::open_with_sources_with_request(request, entry, &[])
    }

    /// Opens a program with editor-held source taking precedence over disk.
    pub fn open_with_sources(
        entry: &Path,
        sources: &[(String, String)],
    ) -> Result<Self, CompilerError> {
        publish_default(|request| Self::open_with_sources_with_request(request, entry, sources))
    }

    pub fn open_with_sources_with_request(
        request: &CompilerRequest,
        entry: &Path,
        sources: &[(String, String)],
    ) -> Result<Self, CompilerError> {
        request.poll()?;
        let role = project::check_path_role_with_request(request, entry)?;
        let mut inputs = DatabaseModules::new(role);
        let modules = project::load_program_with_analyzer(
            request,
            entry,
            sources,
            &mut |name, path, source, is_prelude| {
                inputs.analyze(request, name, path, source, is_prelude)
            },
        )?;
        Self::assemble_loaded_database(request, inputs, modules, 0, false)
    }

    /// Opens a program through a retained source-directory capability.
    #[cfg(not(target_family = "wasm"))]
    pub fn open_confined_with_sources(
        root: &project::ConfinedSourceRoot,
        entry: &Path,
        sources: &[(String, String)],
    ) -> Result<Self, CompilerError> {
        publish_default(|request| {
            Self::open_confined_with_sources_with_request(request, root, entry, sources)
        })
    }

    #[cfg(not(target_family = "wasm"))]
    pub fn open_confined_with_sources_with_request(
        request: &CompilerRequest,
        root: &project::ConfinedSourceRoot,
        entry: &Path,
        sources: &[(String, String)],
    ) -> Result<Self, CompilerError> {
        request.poll()?;
        let role = project::check_path_role_with_request(request, entry)?;
        let mut inputs = DatabaseModules::new(role);
        let modules = project::load_program_confined_with_analyzer(
            request,
            root,
            entry,
            sources,
            &mut |name, path, source, is_prelude| {
                inputs.analyze(request, name, path, source, is_prelude)
            },
        )?;
        Self::assemble_loaded_database(request, inputs, modules, 0, false)
    }

    /// Opens a whole project directory.
    pub fn open_project(root: &Path) -> Result<Self, CompilerError> {
        publish_default(|request| Self::open_project_with_request(request, root))
    }

    pub fn open_project_with_request(
        request: &CompilerRequest,
        root: &Path,
    ) -> Result<Self, CompilerError> {
        Self::open_project_with_sources_with_request(request, root, &[])
    }

    /// Opens a project with editor-held source taking precedence over disk.
    pub fn open_project_with_sources(
        root: &Path,
        sources: &[(String, String)],
    ) -> Result<Self, CompilerError> {
        publish_default(|request| {
            Self::open_project_with_sources_with_request(request, root, sources)
        })
    }

    pub fn open_project_with_sources_with_request(
        request: &CompilerRequest,
        root: &Path,
        sources: &[(String, String)],
    ) -> Result<Self, CompilerError> {
        Self::open_project_with_sources_policy(request, root, sources, false)
    }

    #[doc(hidden)]
    pub fn open_project_recoverable_with_sources_with_request(
        request: &CompilerRequest,
        root: &Path,
        sources: &[(String, String)],
    ) -> Result<Self, CompilerError> {
        Self::open_project_with_sources_policy(request, root, sources, true)
    }

    fn open_project_with_sources_policy(
        request: &CompilerRequest,
        root: &Path,
        sources: &[(String, String)],
        recover_load: bool,
    ) -> Result<Self, CompilerError> {
        request.poll()?;
        let role = project::check_path_role_with_request(request, root)?;
        let mut inputs = DatabaseModules::new(role);
        let loaded = {
            let mut analyze = |name: &str, path: &str, source: String, is_prelude: bool| {
                inputs.analyze(request, name, path, source, is_prelude)
            };
            if recover_load {
                project::load_project_recoverable_with_analyzer(
                    request,
                    root,
                    sources,
                    &mut analyze,
                )
            } else {
                project::load_project_with_analyzer(request, root, sources, &mut analyze)
            }
        };
        match loaded {
            Ok((modules, entry)) => {
                Self::assemble_loaded_database(request, inputs, modules, entry, true)
            }
            Err(error) if recover_load && matches!(error, CompilerError::Load(_)) => {
                drop(inputs);
                Err(error)
            }
            Err(error) => Err(error),
        }
    }

    /// Opens a project through a retained source-directory capability.
    #[cfg(not(target_family = "wasm"))]
    pub fn open_project_confined_with_sources(
        confined: &project::ConfinedSourceRoot,
        root: &Path,
        sources: &[(String, String)],
    ) -> Result<Self, CompilerError> {
        publish_default(|request| {
            Self::open_project_confined_with_sources_with_request(request, confined, root, sources)
        })
    }

    #[cfg(not(target_family = "wasm"))]
    pub fn open_project_confined_with_sources_with_request(
        request: &CompilerRequest,
        confined: &project::ConfinedSourceRoot,
        root: &Path,
        sources: &[(String, String)],
    ) -> Result<Self, CompilerError> {
        request.poll()?;
        let role = project::check_path_role_with_request(request, root)?;
        let mut inputs = DatabaseModules::new(role);
        let (modules, entry) = project::load_project_confined_with_analyzer(
            request,
            confined,
            root,
            sources,
            &mut |name, path, source, is_prelude| {
                inputs.analyze(request, name, path, source, is_prelude)
            },
        )?;
        Self::assemble_loaded_database(request, inputs, modules, entry, true)
    }

    /// Opens one live editor buffer as a standalone program.
    pub fn from_buffer_with_request(
        request: &CompilerRequest,
        file: &str,
        source: &str,
    ) -> Result<Self, CompilerError> {
        assemble_buffer_with_analyzer(request, file, source, project::analyze_source_with_request)
    }

    pub fn from_modules(modules: Vec<ModuleData>, entry: usize) -> Result<Self, CompilerError> {
        publish_default(|request| Self::from_modules_with_request(request, modules, entry))
    }

    pub fn from_modules_with_request(
        request: &CompilerRequest,
        modules: Vec<ModuleData>,
        entry: usize,
    ) -> Result<Self, CompilerError> {
        request.poll()?;
        let role = project::check_role_with_request(
            request,
            modules
                .get(entry)
                .map_or("<invalid-program>", |module| &module.path),
        )?;
        Self::assemble(request, role, modules, entry, false)
    }

    pub(super) fn assemble(
        request: &CompilerRequest,
        role: AnalysisRole,
        modules: Vec<ModuleData>,
        entry: usize,
        complete_project: bool,
    ) -> Result<Self, CompilerError> {
        request.poll()?;
        let mut inputs = DatabaseModules::new(role);
        let analyzed = {
            let mut analyze = |name: &str, path: &str, source, is_prelude| {
                inputs.analyze(request, name, path, source, is_prelude)
            };
            analyze_temporary_modules(request, modules, &mut analyze)?
        };
        request.poll()?;
        project::charge_module_data_collection_retirement_walk(request, &analyzed)?;
        drop(analyzed);
        Self::assemble_database(request, inputs, entry, complete_project)
    }

    fn assemble_database(
        request: &CompilerRequest,
        inputs: DatabaseModules,
        entry: usize,
        complete_project: bool,
    ) -> Result<Self, CompilerError> {
        let DatabaseModules {
            db,
            role,
            files: module_files,
            capacity: _,
        } = inputs;
        let control = request.control();
        request.work(1)?;
        let mut slots = Vec::new();
        let mut slots_capacity = 0;
        request.reserve_vec(&mut slots, &mut slots_capacity, module_files.len())?;
        for file in &module_files {
            control.charge_storage(LOGICAL_NODE_BYTES)?;
            control.charge_work(1)?;
            slots.push(InputSlots::new(*file));
        }
        control.charge_work(1)?;
        let (program, pair, versions) = db.with_database(|database| {
            let program = Program::new(request, database, module_files, entry)?;
            let (pair, version) = request.checked_program_in(database, program, &role)?;
            let versions = Versions::new(control, database, version)?;
            Ok::<_, CompilerError>((program, pair, versions))
        })?;
        let modules = project::copy_modules(request, &pair.modules)?;
        control.charge_storage(LOGICAL_SLOT_BYTES)?;
        control.charge_work(1)?;
        let checked = Arc::clone(&pair.checked);
        request.work(1)?;
        let mut revisions = Vec::new();
        let mut revisions_capacity = 0;
        request.reserve_vec(&mut revisions, &mut revisions_capacity, modules.len())?;
        for _ in &modules {
            control.charge_work(1)?;
            revisions.push(0);
        }
        control.charge_storage(2 * LOGICAL_NODE_BYTES + LOGICAL_SLOT_BYTES)?;
        control.charge_work(2)?;
        request.poll()?;
        Ok(Session {
            modules,
            checked,
            entry,
            db,
            program: InputSlots::new(program),
            module_files: slots,
            versions,
            revisions,
            complete_project,
            role,
        })
    }

    fn assemble_loaded_database(
        request: &CompilerRequest,
        inputs: DatabaseModules,
        modules: Vec<ModuleData>,
        entry: usize,
        complete_project: bool,
    ) -> Result<Self, CompilerError> {
        request.poll()?;
        project::charge_module_data_collection_retirement_walk(request, &modules)?;
        drop(modules);
        Self::assemble_database(request, inputs, entry, complete_project)
    }
}

#[cfg(test)]
mod tests;
