use crate::compiler_control::CompilerError;
use crate::db::accounting::{ModuleKey, ProgramKey};
use crate::db::{Db, ModuleFile, Program};
use crate::project::ModuleData;

use super::Request;

mod key;
mod module;
mod target;

#[derive(Default)]
pub(super) struct Admissions {
    modules: module::ModuleRegistry,
    targets: target::TargetRegistry,
}

impl Request {
    pub(in crate::db) fn admit_program_inputs(
        &self,
        db: &dyn Db,
        program: Program,
        implicit_prelude: Option<ModuleFile>,
    ) -> Result<ProgramKey, CompilerError> {
        self.poll()?;
        let files = program.files(db);
        let entry = program.entry(db);
        let implicit_prelude = implicit_prelude
            .map(|module| self.input_module_key(db, module))
            .transpose()?;
        self.admit_target(
            files
                .iter()
                .map(|module| self.input_module_key(db, *module)),
            entry,
            implicit_prelude,
        )
    }

    pub(in crate::db) fn input_module_key(
        &self,
        db: &dyn Db,
        module: ModuleFile,
    ) -> Result<ModuleKey, CompilerError> {
        let view = crate::db::input::module_view(self, db, module)?;
        self.module_key(view.path, view.text, view.name, view.is_prelude)
    }

    pub(crate) fn admit_modules(
        &self,
        modules: &[ModuleData],
        entry: usize,
        implicit_prelude: Option<&ModuleData>,
    ) -> Result<(), CompilerError> {
        let module_key = |module: &ModuleData| {
            self.module_key(
                &module.path,
                &module.source,
                &module.name,
                module.is_prelude(),
            )
        };
        let implicit_prelude = implicit_prelude.map(module_key).transpose()?;
        self.admit_target(modules.iter().map(module_key), entry, implicit_prelude)
            .map(|_| ())
    }

    fn admit_target(
        &self,
        modules: impl IntoIterator<Item = Result<ModuleKey, CompilerError>>,
        entry: usize,
        implicit_prelude: Option<ModuleKey>,
    ) -> Result<ProgramKey, CompilerError> {
        let key = target::prepare(self.control(), modules, entry, implicit_prelude)?;
        let mut admissions = self
            .admissions
            .lock()
            .expect("compiler admissions poisoned");
        admissions.targets.admit(self.control(), key)
    }

    pub(crate) fn admit_module(
        &self,
        path: &str,
        text: &str,
        name: &str,
        is_prelude: bool,
    ) -> Result<(), CompilerError> {
        self.module_key(path, text, name, is_prelude).map(|_| ())
    }

    pub(in crate::db) fn module_key(
        &self,
        path: &str,
        text: &str,
        name: &str,
        is_prelude: bool,
    ) -> Result<ModuleKey, CompilerError> {
        let source = self.source_key(path, text)?;
        let mut admissions = self
            .admissions
            .lock()
            .expect("compiler admissions poisoned");
        admissions
            .modules
            .admit(self.control(), source, path, name, is_prelude)
    }

    pub(in crate::db) fn module_key_guard(
        &self,
        path: &str,
        text: &str,
        name: &str,
        is_prelude: bool,
    ) -> Result<ModuleKey, CompilerError> {
        let source = self.source_key_guard(path, text)?;
        let admissions = self
            .admissions
            .lock()
            .expect("compiler admissions poisoned");
        admissions
            .modules
            .guard(self.control(), source, path, name, is_prelude)
    }
}

#[cfg(test)]
mod tests;
