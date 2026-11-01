pub(super) mod module;
pub(super) mod target;

pub(in crate::db) use module::AdmittedModule;

use std::sync::Arc;

use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;
use crate::db::accounting::{ArenaStore, ModuleHandle, ModuleTexts, ProgramHandle};
use crate::db::root::Owned;
use crate::db::{Db, ModuleFile, Program, SourceFile};
use crate::project::ModuleData;

use super::{Request, RequestLease};

/// What admitting a program hands its operation: its files' modules, then its implicit prelude.
pub(in crate::db) struct ProgramInputs {
    pub(in crate::db) modules: Vec<(ModuleFile, SourceFile)>,
    pub(in crate::db) files: usize,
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
        let control = self.control();
        let store = db.arena_store();
        let parts = store.resolve_program(control, program.0)?;
        let admission = |module: ModuleHandle| self.stored_module_admission(store, module);
        let admitted_prelude = parts.implicit_prelude.map(admission).transpose()?;
        let admitted = self.admit_target(
            parts.modules.iter().map(|&module| admission(module)),
            parts.entry,
            admitted_prelude,
        )?;
        if admitted.modules.len() != parts.modules.len() {
            return Err(control.stop_error(CompilerError::Invalidated));
        }
        let bound = self.bind(db)?;
        store.adopt(control, bound.root(), Owned::Program(program.0))?;
        let count = parts
            .modules
            .len()
            .checked_add(usize::from(parts.implicit_prelude.is_some()))
            .ok_or_else(|| control.overflow_error())?;
        let mut modules = Vec::new();
        let mut capacity = 0;
        control.reserve_vec(&mut modules, &mut capacity, count)?;
        for module in parts.modules.iter().copied().chain(parts.implicit_prelude) {
            control.work(1)?;
            let source = store.module_source(control, module)?;
            modules.push((ModuleFile(module), SourceFile(source)));
        }
        Ok(ProgramInputs {
            modules,
            files: parts.modules.len(),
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
        let admitted = self.stored_texts_admission(&texts)?;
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
        let admitted = self.module_admission(path, text, name, standard)?;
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
        let control = self.control();
        let bound = self.bind(db)?;
        let store = bound.store();
        let mut modules = Vec::new();
        let mut capacity = 0;
        control.reserve_vec(&mut modules, &mut capacity, files.len())?;
        let mut has_prelude = false;
        for file in files {
            control.work(1)?;
            has_prelude |= store.is_prelude(control, file.0)?;
            modules.push(file.0);
        }
        let implicit_prelude = match has_prelude {
            true => None,
            false => Some(ModuleFile::prelude(self, db)?.0),
        };
        store.retain_program(control, bound.root(), &modules, entry, implicit_prelude)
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
                module.is_standard(),
            )
        };
        let implicit_prelude = implicit_prelude.map(admission).transpose()?;
        self.admit_target(modules.iter().map(admission), entry, implicit_prelude)
            .map(|_| ())
    }

    pub(in crate::db) fn module_admission(
        &self,
        path: &str,
        text: &str,
        name: &str,
        standard: bool,
    ) -> Result<AdmittedModule, CompilerError> {
        let source = self.source_admission(path, text)?;
        self.module_registry()?
            .admit(self.control(), source, path, name, standard)
    }

    fn stored_module_admission(
        &self,
        store: &ArenaStore,
        module: ModuleHandle,
    ) -> Result<AdmittedModule, CompilerError> {
        let texts = store.resolve_module(self.control(), module)?;
        self.stored_texts_admission(&texts)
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

    fn stored_texts_admission(&self, texts: &ModuleTexts) -> Result<AdmittedModule, CompilerError> {
        let source =
            self.immutable_source_admission(Arc::clone(&texts.path), Arc::clone(&texts.text))?;
        self.module_registry()?.admit(
            self.control(),
            source,
            &texts.path,
            &texts.name,
            texts.standard,
        )
    }

    fn module_registry(&self) -> Result<RequestLease<'_, module::ModuleRegistry>, CompilerError> {
        RequestLease::take(&self.control, &self.modules)
    }

    fn target_registry(&self) -> Result<RequestLease<'_, target::TargetRegistry>, CompilerError> {
        RequestLease::take(&self.control, &self.targets)
    }
}

#[cfg(test)]
mod tests;
