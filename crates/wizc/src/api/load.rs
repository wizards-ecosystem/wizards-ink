use std::path::Path;
use std::sync::Arc;

use crate::RootDatabase;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    copy_prepaid_text, finish_owned, next_len, retire_collection, retire_owned_text, text_eq,
};
use crate::compiler_control::{
    CompilerError, CompilerRequest, LOGICAL_NODE_BYTES, LOGICAL_SLOT_BYTES,
};
use crate::db::{AnalysisRole, Database, ModuleFile, Program, Versions};
use crate::level::Level;
use crate::package::Packages;
use crate::project::{self, ModuleData, ModuleOrigin};

use super::{ProgramView, Session, positions, publish_default};

fn packages_of(
    request: &CompilerRequest,
    modules: &[ModuleData],
) -> Result<Option<Arc<Packages>>, CompilerError> {
    let mut scopes = Vec::new();
    for module in modules {
        request.control().charge_work(1)?;
        scopes.extend(module.package.iter().cloned());
    }
    Ok((!scopes.is_empty()).then(|| Arc::new(Packages::of(scopes))))
}

struct DatabaseModules {
    db: RootDatabase,
    role: AnalysisRole,
    files: Vec<ModuleFile>,
    capacity: u64,
    packages: Option<Arc<Packages>>,
}

impl DatabaseModules {
    fn new(request: &CompilerRequest, role: AnalysisRole) -> Self {
        request.control().restart_diagnostics();
        Self {
            db: RootDatabase::default(),
            role,
            files: Vec::new(),
            capacity: 0,
            packages: None,
        }
    }

    fn analyze(
        &mut self,
        request: &CompilerRequest,
        name: &str,
        path: &str,
        source: &str,
        origin: ModuleOrigin,
    ) -> Result<ModuleData, CompilerError> {
        let meter = request.control();
        let required = next_len(meter, self.files.len())?;
        request.reserve_vec(&mut self.files, &mut self.capacity, required)?;
        meter.charge_work(1)?;
        let db = self.db.database();
        let module = project::module_input(request, db, name, path, source, origin)?;
        self.files.push(module);
        request
            .analyze_for_role(db, module, &self.role)?
            .copy_in(meter)
    }
}

pub(super) struct CandidateModule {
    pub(super) name: String,
    pub(super) path: String,
    pub(super) source: String,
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
        Self::open_from_sources_with_request(request, entry, &[])
    }

    /// Opens a program with editor-held source taking precedence over disk.
    pub fn open_from_sources_with_request(
        request: &CompilerRequest,
        entry: &Path,
        sources: &[(String, String)],
    ) -> Result<Self, CompilerError> {
        request.poll()?;
        let role = project::check_path_role_with_request(request, entry)?;
        let mut inputs = DatabaseModules::new(request, role);
        let modules = project::load_program_with_analyzer(
            request,
            entry,
            sources,
            &mut |name, path, source, origin| inputs.analyze(request, name, path, source, origin),
        )?;
        Self::assemble_loaded_database(request, inputs, modules, 0, false)
    }

    /// Opens a program through a retained source-directory capability.
    #[cfg(not(target_family = "wasm"))]
    pub fn open_confined_from_sources_with_request(
        request: &CompilerRequest,
        root: &project::ConfinedSourceRoot,
        entry: &Path,
        sources: &[(String, String)],
    ) -> Result<Self, CompilerError> {
        request.poll()?;
        let role = project::check_path_role_with_request(request, entry)?;
        let mut inputs = DatabaseModules::new(request, role);
        let modules = project::load_program_confined_with_analyzer(
            request,
            root,
            entry,
            sources,
            &mut |name, path, source, origin| inputs.analyze(request, name, path, source, origin),
        )?;
        Self::assemble_loaded_database(request, inputs, modules, 0, false)
    }

    /// Opens the entire standard package, including bodies no application reaches.
    pub fn open_standard_with_request(request: &CompilerRequest) -> Result<Self, CompilerError> {
        request.poll()?;
        let role = project::check_role_with_request(request, project::PRELUDE)?;
        let mut inputs = DatabaseModules::new(request, role);
        let modules =
            project::load_standard_with_analyzer(request, &mut |name, path, source, origin| {
                inputs.analyze(request, name, path, source, origin)
            })?;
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
        Self::open_project_from_sources_with_request(request, root, &[])
    }

    /// Opens a project with editor-held source taking precedence over disk.
    pub fn open_project_from_sources_with_request(
        request: &CompilerRequest,
        root: &Path,
        sources: &[(String, String)],
    ) -> Result<Self, CompilerError> {
        Self::open_project_from_sources_policy(request, root, sources, false)
    }

    #[doc(hidden)]
    pub fn open_project_recoverable_from_sources_with_request(
        request: &CompilerRequest,
        root: &Path,
        sources: &[(String, String)],
    ) -> Result<Self, CompilerError> {
        Self::open_project_from_sources_policy(request, root, sources, true)
    }

    /// Opens a project with a resolved package graph standing in for its lock, so a dependency can be read before it is locked.
    #[cfg(not(target_family = "wasm"))]
    pub fn open_project_staged_with_request(
        request: &CompilerRequest,
        root: &Path,
        graph: &crate::package::Loaded,
    ) -> Result<Self, CompilerError> {
        request.poll()?;
        let role = project::check_path_role_with_request(request, root)?;
        let mut inputs = DatabaseModules::new(request, role);
        let (modules, entry) = project::load_project_staged_with_analyzer(
            request,
            root,
            graph,
            &mut |name, path, source, origin| inputs.analyze(request, name, path, source, origin),
        )?;
        Self::assemble_loaded_database(request, inputs, modules, entry, true)
    }

    /// Opens a project whose `src/` is `files` held in memory, by file name, over `graph` when it has dependencies;
    /// nothing is read from the disk.
    #[cfg(not(target_family = "wasm"))]
    pub fn open_project_hashed_with_request(
        request: &CompilerRequest,
        root: &Path,
        files: &[(String, String)],
        graph: Option<&crate::package::Loaded>,
    ) -> Result<Self, CompilerError> {
        request.poll()?;
        let role = project::check_path_role_with_request(request, root)?;
        let mut inputs = DatabaseModules::new(request, role);
        let (modules, entry) = project::load_project_hashed_with_analyzer(
            request,
            root,
            files,
            graph,
            &mut |name, path, source, origin| inputs.analyze(request, name, path, source, origin),
        )?;
        Self::assemble_loaded_database(request, inputs, modules, entry, true)
    }

    /// Opens a project through a retained source-directory capability.
    #[cfg(not(target_family = "wasm"))]
    pub fn open_project_confined_from_sources_with_request(
        request: &CompilerRequest,
        confined: &project::ConfinedSourceRoot,
        root: &Path,
        sources: &[(String, String)],
    ) -> Result<Self, CompilerError> {
        request.poll()?;
        let role = project::check_path_role_with_request(request, root)?;
        let mut inputs = DatabaseModules::new(request, role);
        let (modules, entry) = project::load_project_confined_with_analyzer(
            request,
            confined,
            root,
            sources,
            &mut |name, path, source, origin| inputs.analyze(request, name, path, source, origin),
        )?;
        let retained = confined.try_clone_with_request(request)?;
        match Self::assemble_loaded_database(request, inputs, modules, entry, true) {
            Ok(mut session) => {
                session.confined = Some(retained);
                Ok(session)
            }
            Err(error) => {
                if request.poll().is_ok() {
                    retained.retirement_work_with_request(request)?;
                }
                Err(error)
            }
        }
    }

    /// Opens one live editor buffer as a standalone program.
    pub fn from_buffer_with_request(
        request: &CompilerRequest,
        file: &str,
        source: &str,
    ) -> Result<Self, CompilerError> {
        assemble_buffer_with_analyzer(request, file, source, |request, db, name, path, source| {
            project::analyze_source_with_request(request, db, name, path, source, Level::CURRENT)
        })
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

    pub(super) fn with_candidate<T, E: From<CompilerError>>(
        &self,
        request: &CompilerRequest,
        role: &AnalysisRole,
        entry: usize,
        mut changed: impl FnMut(usize, &ModuleData) -> Result<Option<CandidateModule>, E>,
        ask: impl FnOnce(ProgramView<'_>) -> Result<T, E>,
    ) -> Result<T, E> {
        let meter = request.control();
        let previous = self.versions.published(meter)?;
        meter.work(1)?;
        if !Arc::ptr_eq(&self.checked, &previous.checked)
            || self.modules.len() != previous.modules.len()
            || self.modules.len() != self.module_files.len()
        {
            return Err(request.fail(CompilerError::Invalidated).into());
        }
        for (public, admitted) in self.modules.iter().zip(&previous.modules) {
            meter.work(1)?;
            if !text_eq(meter, &public.name, &admitted.name)?
                || !text_eq(meter, &public.path, &admitted.path)?
                || !super::positions::snapshot_text_eq(meter, &public.source, &admitted.source)?
                || !Arc::ptr_eq(&public.lexed, &admitted.lexed)
                || !Arc::ptr_eq(&public.parsed, &admitted.parsed)
                || !Arc::ptr_eq(&public.lowered, &admitted.lowered)
                || public.is_standard() != admitted.is_standard()
            {
                return Err(request.fail(CompilerError::Invalidated).into());
            }
        }
        self.db.with_database(|db| {
            let mut files = Vec::new();
            let mut capacity = 0;
            request.reserve_vec(&mut files, &mut capacity, self.module_files.len())?;
            let result = (|| {
                self.push_candidate_files(request, db, &mut changed, &mut files, &mut capacity)?;
                let program =
                    Program::in_packages(request, db, &files, entry, self.packages.as_ref())?;
                // A candidate's check decides the answer and is never shown, so it is a speculation.
                let (pair, version) = meter.speculate(|| {
                    request.checked_program_reusing_for_role(db, program, role, Some(&previous))
                })?;
                let versions = Versions::new(meter, db, version)?;
                let result = ask(ProgramView::new(&pair.modules, &pair.checked));
                if let Some(inference) = &pair.inference {
                    inference.prepare_retirement(meter)?;
                }
                meter.work(5)?;
                drop((pair, versions));
                result
            })();
            let result = finish_owned(meter, files, result, |budget, files| {
                retire_collection(budget, files.iter(), capacity != 0, |budget, _| {
                    budget.work(1)
                })
            });
            meter.work(2)?;
            result
        })
    }

    fn assemble_loaded_database(
        request: &CompilerRequest,
        mut inputs: DatabaseModules,
        modules: Vec<ModuleData>,
        entry: usize,
        complete_project: bool,
    ) -> Result<Self, CompilerError> {
        request.poll()?;
        inputs.packages = packages_of(request, &modules)?;
        project::charge_module_data_collection_retirement_walk(request, &modules)?;
        drop(modules);
        Self::assemble_database(request, inputs, entry, complete_project)
    }

    fn open_project_from_sources_policy(
        request: &CompilerRequest,
        root: &Path,
        sources: &[(String, String)],
        recover_load: bool,
    ) -> Result<Self, CompilerError> {
        request.poll()?;
        let role = project::check_path_role_with_request(request, root)?;
        let mut inputs = DatabaseModules::new(request, role);
        let loaded = {
            let mut analyze = |name: &str, path: &str, source: &str, origin: ModuleOrigin| {
                inputs.analyze(request, name, path, source, origin)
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
        let (modules, entry) = loaded?;
        Self::assemble_loaded_database(request, inputs, modules, entry, true)
    }

    pub(super) fn assemble(
        request: &CompilerRequest,
        role: AnalysisRole,
        modules: Vec<ModuleData>,
        entry: usize,
        complete_project: bool,
    ) -> Result<Self, CompilerError> {
        request.poll()?;
        let mut inputs = DatabaseModules::new(request, role);
        inputs.packages = packages_of(request, &modules)?;
        let analyzed = {
            let mut analyze = |name: &str, path: &str, source: &str, origin| {
                inputs.analyze(request, name, path, source, origin)
            };
            analyze_temporary_modules(request, modules, &mut analyze)?
        };
        request.poll()?;
        project::charge_module_data_collection_retirement_walk(request, &analyzed)?;
        drop(analyzed);
        Self::assemble_database(request, inputs, entry, complete_project)
    }

    fn push_candidate_files<E: From<CompilerError>>(
        &self,
        request: &CompilerRequest,
        db: &Database,
        changed: &mut impl FnMut(usize, &ModuleData) -> Result<Option<CandidateModule>, E>,
        files: &mut Vec<ModuleFile>,
        capacity: &mut u64,
    ) -> Result<(), E> {
        let meter = request.control();
        for (index, module) in self.modules.iter().enumerate() {
            meter.work(1)?;
            let file = match changed(index, module)? {
                Some(CandidateModule { name, path, source }) => {
                    let file =
                        project::module_input(request, db, &name, &path, &source, module.origin())?;
                    drop(source);
                    retire_owned_text(meter, name)?;
                    retire_owned_text(meter, path)?;
                    file
                }
                None => self.module_files[index],
            };
            request.push_vec(files, capacity, file)?;
        }
        Ok(())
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
            packages,
        } = inputs;
        let meter = request.control();
        request.work(1)?;
        meter.charge_work(1)?;
        let database = db.database();
        let program =
            Program::in_packages(request, database, &module_files, entry, packages.as_ref())?;
        let (pair, version) = request.checked_program_for_role(database, program, &role)?;
        let versions = Versions::new(meter, database, version)?;
        let modules = project::copy_modules(request, &pair.modules)?;
        meter.charge_storage(LOGICAL_SLOT_BYTES)?;
        meter.charge_work(1)?;
        let checked = Arc::clone(&pair.checked);
        request.work(1)?;
        let mut revisions = Vec::new();
        let mut revisions_capacity = 0;
        request.reserve_vec(&mut revisions, &mut revisions_capacity, modules.len())?;
        for _ in &modules {
            meter.charge_work(1)?;
            revisions.push(0);
        }
        meter.charge_storage(2 * LOGICAL_NODE_BYTES + LOGICAL_SLOT_BYTES)?;
        meter.charge_work(2)?;
        request.poll()?;
        let indices = positions::ProgramIndices::new(request.control(), &modules, &[], &checked)?;
        Ok(Self {
            modules,
            checked,
            entry,
            db,
            module_files,
            indices,
            versions,
            revisions,
            complete_project,
            role,
            packages,
            #[cfg(not(target_family = "wasm"))]
            confined: None,
        })
    }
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
    let name = copy_prepaid_text(request.control(), name)?;
    let source = copy_prepaid_text(request.control(), source)?;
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

fn analyze_temporary_modules(
    request: &CompilerRequest,
    modules: Vec<ModuleData>,
    analyze: &mut impl FnMut(&str, &str, &str, ModuleOrigin) -> Result<ModuleData, CompilerError>,
) -> Result<Vec<ModuleData>, CompilerError> {
    project::admit_module_data_collection_owner(request)?;
    let mut analyzed = Vec::new();
    let mut capacity = 0;
    let prepared = (|| -> Result<(), CompilerError> {
        request.reserve_vec(&mut analyzed, &mut capacity, modules.len())?;
        for module in modules {
            request.control().charge_work(1)?;
            let origin = module.origin();
            project::admit_module_data_owner(request)?;
            let module = analyze(module.input_name(), &module.path, &module.source, origin)?;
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

fn buffer_module_name_with_request<'file>(
    request: &CompilerRequest,
    file: &'file str,
) -> Result<&'file str, CompilerError> {
    let name = if project::is_virtual_uri_with_request(request, file)? {
        "buffer"
    } else {
        project::module_stem_text_with_request(request, Path::new(file))?.unwrap_or("buffer")
    };
    Ok(name)
}
