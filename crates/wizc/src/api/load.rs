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
        let module = project::module_input(request, &self.db, name, path, source, is_prelude)?;
        self.files.push(module);
        request
            .analyze_in(&self.db, module, &self.role)?
            .copy_with_meter(control)
    }
}

fn check_role(root: &str) -> AnalysisRole {
    AnalysisRole {
        root: project::file_key(root).into(),
        purpose: AnalysisPurpose::Check,
    }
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
        let role = check_role(&entry.to_string_lossy());
        let mut inputs = DatabaseModules::new(role);
        project::load_program_with_analyzer(
            request,
            entry,
            sources,
            &mut |name, path, source, is_prelude| {
                inputs.analyze(request, name, path, source, is_prelude)
            },
        )?;
        Self::assemble_database(request, inputs, 0, false)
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
        let role = check_role(&entry.to_string_lossy());
        let mut inputs = DatabaseModules::new(role);
        project::load_program_confined_with_analyzer(
            request,
            root,
            entry,
            sources,
            &mut |name, path, source, is_prelude| {
                inputs.analyze(request, name, path, source, is_prelude)
            },
        )?;
        Self::assemble_database(request, inputs, 0, false)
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
        request.poll()?;
        let role = check_role(&root.to_string_lossy());
        let mut inputs = DatabaseModules::new(role);
        let (_, entry) = project::load_project_with_analyzer(
            request,
            root,
            sources,
            &mut |name, path, source, is_prelude| {
                inputs.analyze(request, name, path, source, is_prelude)
            },
        )?;
        Self::assemble_database(request, inputs, entry, true)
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
        let role = check_role(&root.to_string_lossy());
        let mut inputs = DatabaseModules::new(role);
        let (_, entry) = project::load_project_confined_with_analyzer(
            request,
            confined,
            root,
            sources,
            &mut |name, path, source, is_prelude| {
                inputs.analyze(request, name, path, source, is_prelude)
            },
        )?;
        Self::assemble_database(request, inputs, entry, true)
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
        let role = check_role(
            modules
                .get(entry)
                .map_or("<invalid-program>", |module| &module.path),
        );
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
        let mut analyze = |name: &str, path: &str, source, is_prelude| {
            inputs.analyze(request, name, path, source, is_prelude)
        };
        let mut analyzed = Vec::new();
        let mut analyzed_capacity = 0;
        request.reserve_vec(&mut analyzed, &mut analyzed_capacity, modules.len())?;
        for module in modules {
            request.control().charge_work(1)?;
            let is_prelude = module.is_prelude();
            let module = analyze(&module.name, &module.path, module.source, is_prelude)?;
            request.control().charge_work(1)?;
            analyzed.push(module);
        }
        project::append_prelude_with_analyzer_capacity(
            request,
            &mut analyzed,
            &mut analyzed_capacity,
            &mut analyze,
        )?;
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
        let mut slots = Vec::new();
        let mut slots_capacity = 0;
        request.reserve_vec(&mut slots, &mut slots_capacity, module_files.len())?;
        for file in &module_files {
            control.charge_storage(LOGICAL_NODE_BYTES)?;
            control.charge_work(1)?;
            slots.push(InputSlots::new(*file));
        }
        control.charge_storage(LOGICAL_NODE_BYTES)?;
        control.charge_work(1)?;
        let program = Program::new(&db, module_files, entry);
        let pair = request.checked_program_in(&db, program, &role)?;
        let modules = project::copy_modules(control, &pair.modules)?;
        control.charge_storage(LOGICAL_SLOT_BYTES)?;
        control.charge_work(1)?;
        let checked = Arc::clone(&pair.checked);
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
            revisions,
            complete_project,
            role,
        })
    }
}

#[cfg(test)]
mod tests;
