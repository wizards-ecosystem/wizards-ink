use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::check::Checked;
use crate::compiler_control::{CompilerError, CompilerProfile};
use crate::lower::Lowered;
use crate::project::{self, ModuleData};
use crate::syntax::lexer::Lexed;
use crate::syntax::parser::Parsed;

use super::operation::{self, Request};
use super::{AnalysisPurpose, AnalysisRole, Db, ModuleFile, Program, SourceFile, frontend};

pub(crate) struct CheckedProgram {
    pub(crate) modules: Vec<ModuleData>,
    pub(crate) checked: Arc<Checked>,
}

fn role(root: Arc<str>) -> AnalysisRole {
    AnalysisRole {
        root,
        purpose: AnalysisPurpose::Check,
    }
}

impl Request {
    pub fn lex(&self, db: &dyn Db, file: SourceFile) -> Result<Arc<Lexed>, CompilerError> {
        operation::require_detached(self)?;
        let key = self.source_key(file.path(db), file.text(db))?;
        operation::run(db, self, &role(key.file), || {
            frontend::lexed(&frontend::lex(db, file))
        })
    }

    pub(crate) fn lex_in(
        &self,
        db: &dyn Db,
        file: SourceFile,
        role: &AnalysisRole,
    ) -> Result<Arc<Lexed>, CompilerError> {
        operation::require_detached(self)?;
        self.admit_source(file.path(db), file.text(db))?;
        operation::run(db, self, role, || frontend::lexed(&frontend::lex(db, file)))
    }

    pub fn parse(&self, db: &dyn Db, file: SourceFile) -> Result<Arc<Parsed>, CompilerError> {
        operation::require_detached(self)?;
        let key = self.source_key(file.path(db), file.text(db))?;
        operation::run(db, self, &role(key.file), || {
            frontend::parsed(&frontend::parse(db, file))
        })
    }

    pub fn lower_source(
        &self,
        db: &dyn Db,
        file: SourceFile,
    ) -> Result<Arc<Lowered>, CompilerError> {
        operation::require_detached(self)?;
        let key = self.source_key(file.path(db), file.text(db))?;
        operation::run(db, self, &role(key.file), || lower_attached(db, file))
    }

    pub fn analyze(
        &self,
        db: &dyn Db,
        module: ModuleFile,
    ) -> Result<Arc<ModuleData>, CompilerError> {
        operation::require_detached(self)?;
        let key = self.input_module_key(db, module)?;
        operation::run(db, self, &role(key.source.file), || {
            analyze_attached(db, module)
        })
    }

    pub(crate) fn analyze_in(
        &self,
        db: &dyn Db,
        module: ModuleFile,
        role: &AnalysisRole,
    ) -> Result<Arc<ModuleData>, CompilerError> {
        operation::require_detached(self)?;
        self.input_module_key(db, module)?;
        operation::run(db, self, role, || analyze_attached(db, module))
    }

    pub fn check_program(
        &self,
        db: &dyn Db,
        program: Program,
    ) -> Result<Arc<Checked>, CompilerError> {
        operation::require_detached(self)?;
        let root = program
            .files(db)
            .get(program.entry(db))
            .map_or("<invalid-program>", |module| module.source(db).path(db));
        let root = project::file_key_with_budget(self.control(), root)?;
        self.check_program_in(db, program, &role(root.into()))
    }

    pub(crate) fn check_program_in(
        &self,
        db: &dyn Db,
        program: Program,
        role: &AnalysisRole,
    ) -> Result<Arc<Checked>, CompilerError> {
        self.checked_program_in(db, program, role)
            .map(|program| Arc::clone(&program.checked))
    }

    pub(crate) fn checked_program_in(
        &self,
        db: &dyn Db,
        program: Program,
        role: &AnalysisRole,
    ) -> Result<Arc<CheckedProgram>, CompilerError> {
        operation::require_detached(self)?;
        let mut has_prelude = false;
        for module in program.files(db) {
            has_prelude |= super::input::module_view(self, db, *module)?.is_prelude;
        }
        let implicit_prelude = if has_prelude {
            None
        } else {
            Some(project::prelude_input(self, db)?)
        };
        self.admit_program_inputs(db, program, implicit_prelude)?;
        operation::run(db, self, role, || {
            for module in program.files(db) {
                analyze_attached(db, *module);
            }
            if let Some(prelude) = implicit_prelude {
                analyze_attached(db, prelude);
            }
            check_memo(db, program, implicit_prelude)
        })
    }
}

pub fn lex(db: &dyn Db, file: SourceFile) -> Result<Arc<Lexed>, CompilerError> {
    single(|request| request.lex(db, file))
}

pub fn parse(db: &dyn Db, file: SourceFile) -> Result<Arc<Parsed>, CompilerError> {
    single(|request| request.parse(db, file))
}

pub fn lower_source(db: &dyn Db, file: SourceFile) -> Result<Arc<Lowered>, CompilerError> {
    single(|request| request.lower_source(db, file))
}

pub fn analyze(db: &dyn Db, module: ModuleFile) -> Result<Arc<ModuleData>, CompilerError> {
    single(|request| request.analyze(db, module))
}

pub fn check_program(db: &dyn Db, program: Program) -> Result<Arc<Checked>, CompilerError> {
    single(|request| request.check_program(db, program))
}

fn single<T>(work: impl FnOnce(&Request) -> Result<T, CompilerError>) -> Result<T, CompilerError> {
    let request = Request::new(CompilerProfile::default());
    let value = work(&request)?;
    request.try_publish()?;
    Ok(value)
}

pub(crate) fn single_source<T>(
    source: &str,
    work: impl FnOnce(&Request, &super::RootDatabase, SourceFile) -> Result<T, CompilerError>,
) -> Result<T, CompilerError> {
    single(|request| {
        request.admit_source("<source>", source)?;
        let db = super::RootDatabase::default();
        request.control().charge_work(1)?;
        request
            .control()
            .charge_storage(crate::compiler_control::LOGICAL_NODE_BYTES)?;
        let file = SourceFile::new(
            &db,
            request.copy_text("<source>")?,
            request.copy_text(source)?,
        );
        work(request, &db, file)
    })
}

fn lower_attached(db: &dyn Db, file: SourceFile) -> Arc<Lowered> {
    frontend::lowered(&frontend::lower(db, file))
}

fn analyze_attached(db: &dyn Db, module: ModuleFile) -> Arc<ModuleData> {
    frontend::analyzed(&frontend::analyze(db, module))
}

#[salsa::tracked(returns(clone), no_eq)]
fn check_memo(
    db: &dyn Db,
    program: Program,
    implicit_prelude: Option<ModuleFile>,
) -> Arc<CheckedProgram> {
    db.query_counters().check.fetch_add(1, Ordering::Relaxed);
    let modules: Vec<ModuleData> = program
        .files(db)
        .iter()
        .map(|module| (*analyze_attached(db, *module)).clone())
        .collect();
    let prelude = implicit_prelude.map(|module| analyze_attached(db, module));
    let (request, _) = operation::context(db);
    let checked = Arc::new(operation::outcome(
        db,
        project::check_modules_inner(
            request.control(),
            &modules,
            program.entry(db),
            prelude.as_deref(),
        ),
    ));
    Arc::new(CheckedProgram { modules, checked })
}
