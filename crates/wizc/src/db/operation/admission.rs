use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;
use crate::db::accounting::{ArenaStore, ModuleHandle, ProgramHandle, SourceHandle};
use crate::db::root::RootHandle;
use crate::db::{Db, ModuleFile, Program};
use crate::project::ModuleData;

use super::{Request, RequestLease};

pub(super) mod module;
pub(super) mod target;

pub(in crate::db) use module::AdmittedModule;

impl Request {
    fn module_registry(&self) -> Result<RequestLease<module::ModuleRegistry>, CompilerError> {
        RequestLease::take(&self.control, &self.modules)
    }

    fn target_registry(&self) -> Result<RequestLease<target::TargetRegistry>, CompilerError> {
        RequestLease::take(&self.control, &self.targets)
    }

    /// Admits a program's inputs to this request and to the database's arenas.
    pub(in crate::db) fn admit_program_inputs(
        &self,
        db: &dyn Db,
        program: Program,
        implicit_prelude: Option<ModuleFile>,
    ) -> Result<ProgramHandle, CompilerError> {
        self.poll()?;
        let files = program.files(db);
        let entry = program.entry(db);
        let implicit_prelude = implicit_prelude
            .map(|module| self.input_module_admission(db, module))
            .transpose()?;
        let admitted = self.admit_target(
            files
                .iter()
                .map(|module| self.input_module_admission(db, *module)),
            entry,
            implicit_prelude,
        )?;
        let bound = self.bind(db)?;
        let control = self.control();
        let store = bound.store();
        let root = bound.root();
        let mut modules = Vec::new();
        let mut capacity = 0;
        control.reserve_vec(&mut modules, &mut capacity, admitted.modules.len())?;
        for module in admitted.modules.iter() {
            control.work(1)?;
            modules.push(retain_admitted_module(store, control, root, module)?.0);
        }
        let prelude = admitted
            .implicit_prelude
            .as_ref()
            .map(|module| retain_admitted_module(store, control, root, module).map(|pair| pair.0))
            .transpose()?;
        store.retain_program(control, root, &modules, admitted.entry, prelude)
    }

    pub(in crate::db) fn input_module_admission(
        &self,
        db: &dyn Db,
        module: ModuleFile,
    ) -> Result<AdmittedModule, CompilerError> {
        let view = crate::db::input::module_view(self, db, module)?;
        self.module_admission(view.path, view.text, view.name, view.is_prelude)
    }

    pub(crate) fn admit_modules(
        &self,
        modules: &[ModuleData],
        entry: usize,
        implicit_prelude: Option<&ModuleData>,
    ) -> Result<(), CompilerError> {
        let admission = |module: &ModuleData| {
            self.module_admission(
                &module.path,
                &module.source,
                &module.name,
                module.is_prelude(),
            )
        };
        let implicit_prelude = implicit_prelude.map(admission).transpose()?;
        self.admit_target(modules.iter().map(admission), entry, implicit_prelude)
            .map(|_| ())
    }

    fn admit_target(
        &self,
        modules: impl IntoIterator<Item = Result<AdmittedModule, CompilerError>>,
        entry: usize,
        implicit_prelude: Option<AdmittedModule>,
    ) -> Result<target::AdmittedProgram, CompilerError> {
        let key = target::prepare(self.control(), modules, entry, implicit_prelude)?;
        self.target_registry()?.admit(self.control(), key)
    }

    pub(crate) fn admit_module(
        &self,
        path: &str,
        text: &str,
        name: &str,
        is_prelude: bool,
    ) -> Result<(), CompilerError> {
        self.module_admission(path, text, name, is_prelude)
            .map(|_| ())
    }

    pub(in crate::db) fn module_admission(
        &self,
        path: &str,
        text: &str,
        name: &str,
        is_prelude: bool,
    ) -> Result<AdmittedModule, CompilerError> {
        let source = self.source_admission(path, text)?;
        self.module_registry()?
            .admit(self.control(), source, path, name, is_prelude)
    }

    pub(in crate::db) fn admitted_module(
        &self,
        path: &str,
        text: &str,
        name: &str,
        is_prelude: bool,
    ) -> Result<AdmittedModule, CompilerError> {
        let source = self.admitted_source(path, text)?;
        self.module_registry()?
            .guard(self.control(), source, path, name, is_prelude)
    }
}

/// Retains an admitted module and its source under one root.
pub(in crate::db) fn retain_admitted_module(
    store: &ArenaStore,
    budget: &dyn Budget,
    root: RootHandle,
    module: &AdmittedModule,
) -> Result<(ModuleHandle, SourceHandle), CompilerError> {
    let source = store.retain_source(budget, root, &module.source.file, &module.source.text)?;
    let handle = store.retain_module(
        budget,
        root,
        &module.name,
        &module.original_path,
        source,
        module.is_prelude,
    )?;
    Ok((handle, source))
}

#[cfg(test)]
mod tests;
