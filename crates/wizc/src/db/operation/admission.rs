pub(super) mod module;
pub(super) mod target;

use std::sync::Arc;

use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{admit_collection_shell, finish_collection};
use crate::db::accounting::{ArenaStore, ModuleHandle, ModuleTexts, ProgramHandle};
use crate::db::root::Owned;
use crate::db::{Db, ModuleFile, Program, SourceFile};
use crate::project::{self, ModuleData};

use super::{Request, RequestLease};
use module::AdmittedModule;

/// What admitting a program hands its operation: its files' modules, then its implicit prelude.
pub(in crate::db) struct ProgramInputs {
    pub(in crate::db) modules: Vec<(ModuleFile, SourceFile)>,
    pub(in crate::db) program_len: usize,
    pub(in crate::db) entry: usize,
}

impl Request {
    /// Admits `program`, its modules and target, then makes the request's root in `db` an owner.
    pub(in crate::db) fn admit_program_inputs(
        &self,
        db: &dyn Db,
        program: Program,
    ) -> Result<ProgramInputs, CompilerError> {
        self.poll()?;
        let meter = self.control();
        let store = db.arena_store();
        let parts = store.resolve_program(meter, program.0)?;
        let count = parts
            .modules
            .len()
            .checked_add(usize::from(parts.implicit_prelude.is_some()))
            .ok_or_else(|| meter.overflow_error())?;
        let admission = |module: ModuleHandle| self.admit_stored_module(store, module);
        let admitted_prelude = parts.implicit_prelude.map(admission).transpose()?;
        let admitted = self.admit_target(
            parts.modules.iter().map(|&module| admission(module)),
            parts.entry,
            admitted_prelude,
        )?;
        if admitted.modules.len() != parts.modules.len() {
            return Err(meter.stop_error(CompilerError::Invalidated));
        }
        let bound = self.bind(db)?;
        store.adopt(meter, bound.root(), Owned::Program(program.0))?;
        let mut modules = Vec::new();
        let mut capacity = 0;
        meter.reserve_vec(&mut modules, &mut capacity, count)?;
        for module in parts.modules.iter().copied().chain(parts.implicit_prelude) {
            meter.work(1)?;
            let source = store.module_source(meter, module)?;
            modules.push((ModuleFile(module), SourceFile(source)));
        }
        Ok(ProgramInputs {
            modules,
            program_len: parts.modules.len(),
            entry: parts.entry,
        })
    }

    /// Admits `module`, then makes the request's root in `db` an owner.
    pub(in crate::db) fn admit_module_input(
        &self,
        db: &dyn Db,
        module: ModuleFile,
    ) -> Result<(AdmittedModule, SourceFile), CompilerError> {
        let texts = db.arena_store().resolve_module(self.control(), module.0)?;
        let admitted = self.admit_stored_texts(&texts)?;
        let bound = self.bind(db)?;
        bound
            .store()
            .adopt(self.control(), bound.root(), Owned::Module(module.0))?;
        Ok((admitted, SourceFile(texts.source)))
    }

    /// Admits a module over `path` and `text` and interns it and its source under the root.
    pub(in crate::db) fn retain_module_input(
        &self,
        db: &dyn Db,
        path: &str,
        text: &str,
        name: &str,
        standard: bool,
    ) -> Result<ModuleHandle, CompilerError> {
        let admitted = self.admit_module(path, text, name, standard)?;
        let bound = self.bind(db)?;
        let store = bound.store();
        let source = store.retain_source(
            self.control(),
            bound.root(),
            &admitted.source.file,
            &admitted.source.text,
        )?;
        store.retain_module(
            self.control(),
            bound.root(),
            &admitted.name,
            &admitted.original_path,
            source,
            admitted.standard,
        )
    }

    /// Interns the program over `files` under the root; the prelude is implicit unless a file is it.
    pub(in crate::db) fn retain_program_input(
        &self,
        db: &dyn Db,
        files: &[ModuleFile],
        entry: usize,
    ) -> Result<ProgramHandle, CompilerError> {
        self.poll()?;
        let meter = self.control();
        let bound = self.bind(db)?;
        let store = bound.store();
        let mut modules = Vec::new();
        let mut capacity = 0;
        meter.reserve_vec(&mut modules, &mut capacity, files.len())?;
        let mut has_prelude = false;
        for file in files {
            meter.work(1)?;
            has_prelude |= store.is_prelude(meter, file.0)?;
            modules.push(file.0);
        }
        let implicit_prelude = if has_prelude {
            None
        } else {
            Some(ModuleFile::prelude(self, db)?.0)
        };
        store.retain_program(meter, bound.root(), &modules, entry, implicit_prelude)
    }

    pub(crate) fn admit_modules(
        &self,
        modules: &[ModuleData],
        entry: usize,
        implicit_prelude: Option<&ModuleData>,
    ) -> Result<(), CompilerError> {
        let meter = self.control();
        admit_collection_shell(meter)?;
        let mut program = Vec::new();
        let mut capacity = 0;
        let counted = (|| {
            meter.reserve_vec(
                &mut program,
                &mut capacity,
                modules.len() + usize::from(implicit_prelude.is_some()),
            )?;
            for module in modules.iter().chain(implicit_prelude) {
                meter.work(1)?;
                program.push(project::ProgramModule {
                    name: module.name.as_str(),
                    standard: module.is_standard(),
                });
            }
            project::count_in_program_order(self, &program, entry, |index| {
                let module = modules
                    .get(index)
                    .or(implicit_prelude)
                    .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                let imports = if module.is_standard() {
                    Vec::new()
                } else {
                    project::local_imports(self, module.ast())?
                };
                Ok((module.ast().import_edges, imports))
            })
        })();
        finish_collection(meter, program, capacity != 0, counted, |meter, _| {
            meter.work(1)
        })?;
        let admission = |module: &ModuleData| {
            self.admit_module(
                &module.path,
                &module.source,
                &module.name,
                module.is_standard(),
            )
        };
        let implicit_prelude = implicit_prelude.map(admission).transpose()?;
        self.admit_target(modules.iter().map(admission), entry, implicit_prelude)
            .map(|_| ())
    }

    fn admit_stored_module(
        &self,
        store: &ArenaStore,
        module: ModuleHandle,
    ) -> Result<AdmittedModule, CompilerError> {
        let texts = store.resolve_module(self.control(), module)?;
        self.admit_stored_texts(&texts)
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

    fn admit_stored_texts(&self, texts: &ModuleTexts) -> Result<AdmittedModule, CompilerError> {
        let source =
            self.admit_immutable_source(Arc::clone(&texts.path), Arc::clone(&texts.text))?;
        self.module_registry()?.admit(
            self.control(),
            source,
            &texts.path,
            &texts.name,
            texts.standard,
        )
    }

    fn admit_module(
        &self,
        path: &str,
        text: &str,
        name: &str,
        standard: bool,
    ) -> Result<AdmittedModule, CompilerError> {
        let source = self.admit_source(path, text)?;
        self.module_registry()?
            .admit(self.control(), source, path, name, standard)
    }

    fn target_registry(&self) -> Result<RequestLease<'_, target::TargetRegistry>, CompilerError> {
        RequestLease::take(&self.control, &self.targets)
    }

    fn module_registry(&self) -> Result<RequestLease<'_, module::ModuleRegistry>, CompilerError> {
        RequestLease::take(&self.control, &self.modules)
    }
}

#[cfg(test)]
mod tests;
