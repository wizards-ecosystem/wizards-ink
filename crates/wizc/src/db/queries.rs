use std::sync::Arc;

#[cfg(test)]
use crate::check::ReadyChecked;
use crate::check::{Checked, InferenceArchive};
use crate::compiler_control::{CompilerError, publish_default};
use crate::lower::Lowered;
use crate::project::{self, ModuleData, ModuleImports, ProgramModule};
use crate::syntax::lexer::Lexed;
use crate::syntax::parser::Parsed;

use super::accounting::CompletedPhase;
use super::check_output::{AnalyzedModules, CheckOutput, ResultHandleProducer};
use super::operation::{self, ProgramInputs, Request};
use super::spine::{self, ProgramVersion};
use super::{AnalysisPurpose, AnalysisRole, Db, ModuleFile, Program, SourceFile, frontend};

type SourcePhase = fn(&dyn Db, SourceFile) -> Result<Arc<CompletedPhase>, CompilerError>;

pub(crate) struct CheckedProgram {
    pub(crate) modules: Vec<ModuleData>,
    pub(crate) checked: Arc<Checked>,
    pub(crate) inference: Option<InferenceArchive>,
}

impl Request {
    pub(crate) fn lex(&self, db: &dyn Db, file: SourceFile) -> Result<Arc<Lexed>, CompilerError> {
        self.source_query(db, file, frontend::lex, frontend::lexed)
    }

    pub(crate) fn lex_for_role(
        &self,
        db: &dyn Db,
        file: SourceFile,
        role: &AnalysisRole,
    ) -> Result<Arc<Lexed>, CompilerError> {
        operation::require_detached(self)?;
        self.admit_source_input(db, file)?;
        with_result_handle(
            self,
            || operation::run(db, self, role, || source_phase(db, file, frontend::lex)),
            |phase| frontend::lexed(phase),
        )
    }

    pub(crate) fn parse(
        &self,
        db: &dyn Db,
        file: SourceFile,
    ) -> Result<Arc<Parsed>, CompilerError> {
        self.source_query(db, file, frontend::parse, frontend::parsed)
    }

    pub(crate) fn lower_source(
        &self,
        db: &dyn Db,
        file: SourceFile,
    ) -> Result<Arc<Lowered>, CompilerError> {
        self.source_query(db, file, frontend::lower, frontend::lowered)
    }

    #[cfg(test)]
    pub(super) fn analyze(
        &self,
        db: &dyn Db,
        module: ModuleFile,
    ) -> Result<Arc<ModuleData>, CompilerError> {
        operation::require_detached(self)?;
        let (admitted, source) = self.admit_module_input(db, module)?;
        with_result_handle(
            self,
            || {
                operation::run(db, self, &role(admitted.source.file), || {
                    module_phase(db, module, source)
                })
            },
            |phase| frontend::analyzed(phase),
        )
    }

    pub(crate) fn analyze_for_role(
        &self,
        db: &dyn Db,
        module: ModuleFile,
        role: &AnalysisRole,
    ) -> Result<Arc<ModuleData>, CompilerError> {
        operation::require_detached(self)?;
        let (_, source) = self.admit_module_input(db, module)?;
        with_result_handle(
            self,
            || operation::run(db, self, role, || module_phase(db, module, source)),
            |phase| frontend::analyzed(phase),
        )
    }

    pub(crate) fn check_program_for_role(
        &self,
        db: &dyn Db,
        program: Program,
        role: &AnalysisRole,
    ) -> Result<Arc<Checked>, CompilerError> {
        with_result_handle(
            self,
            || self.checked_program_for_role(db, program, role),
            |(program, _)| &program.checked,
        )
    }

    /// The check of `program` and the version it checked, which a session keeps to reuse its cells.
    pub(crate) fn checked_program_for_role(
        &self,
        db: &dyn Db,
        program: Program,
        role: &AnalysisRole,
    ) -> Result<(Arc<CheckedProgram>, ProgramVersion), CompilerError> {
        self.checked_program_reusing_for_role(db, program, role, None)
    }

    pub(crate) fn checked_program_reusing_for_role(
        &self,
        db: &dyn Db,
        program: Program,
        role: &AnalysisRole,
        previous: Option<&CheckedProgram>,
    ) -> Result<(Arc<CheckedProgram>, ProgramVersion), CompilerError> {
        operation::require_detached(self)?;
        self.control().restart_diagnostics();
        let inputs = self.admit_program_inputs(db, program)?;
        let checked = operation::run(db, self, role, || {
            for &(module, source) in &inputs.modules {
                operation::seed_module(db, module, source)?;
            }
            self.count_program_inputs(db, &inputs)?;
            spine::checked_recording(db, program.0, || {
                check_work_recording(db, &inputs, previous)
            })
        })?;
        Ok((checked, ProgramVersion(program.0)))
    }

    fn count_program_inputs(
        &self,
        db: &dyn Db,
        inputs: &ProgramInputs,
    ) -> Result<(), CompilerError> {
        let store = db.arena_store();
        project::count_in_program_order(
            self,
            inputs.modules.len(),
            inputs.entry,
            |index| {
                let texts = store.resolve_module(self.control(), inputs.modules[index].0.0)?;
                Ok(ProgramModule {
                    name: texts.name,
                    standard: texts.standard,
                })
            },
            |index| {
                let analyzed = analyze_attached(db, inputs.modules[index].0)?;
                ModuleImports::of(
                    self,
                    analyzed.ast(),
                    crate::package::owner_of(&analyzed.name),
                    inputs
                        .packages
                        .as_ref()
                        .and_then(|packages| {
                            packages.scope(crate::package::owner_of(&analyzed.name))
                        })
                        .map(|scope| &**scope),
                    analyzed.ast().import_edges,
                    analyzed.is_standard(),
                )
            },
        )
    }

    fn source_query<T>(
        &self,
        db: &dyn Db,
        file: SourceFile,
        phase: SourcePhase,
        select: impl FnOnce(&CompletedPhase) -> &Arc<T>,
    ) -> Result<Arc<T>, CompilerError> {
        operation::require_detached(self)?;
        let canonical = self.admit_source_input(db, file)?;
        with_result_handle(
            self,
            || operation::run(db, self, &role(canonical), || source_phase(db, file, phase)),
            |completed| select(completed),
        )
    }
}

pub(crate) fn single_source<T>(
    source: &str,
    work: impl FnOnce(&Request, &super::Database, SourceFile) -> Result<T, CompilerError>,
) -> Result<T, CompilerError> {
    publish_default(|request| single_source_with_request(request, source, work))
}

/// `work` over `source`, as one use of a database of its own.
pub(crate) fn single_source_with_request<T>(
    request: &Request,
    source: &str,
    work: impl FnOnce(&Request, &super::Database, SourceFile) -> Result<T, CompilerError>,
) -> Result<T, CompilerError> {
    operation::require_detached(request)?;
    request.admit_source("<source>", source)?;
    let db = super::RootDatabase::default();
    db.with_database(|db| {
        let file = SourceFile::new(
            request,
            db,
            &request.copy_text("<source>")?,
            &request.copy_text(source)?,
        )?;
        work(request, db, file)
    })
}

/// The whole-program check of the admitted `inputs`, ready for the program cell to publish.
#[cfg(test)]
pub(super) fn check_work(
    db: &dyn Db,
    inputs: &ProgramInputs,
) -> Result<(Vec<ModuleData>, ReadyChecked), CompilerError> {
    let output = check_work_recording(db, inputs, None)?;
    if let Some(inference) = output.inference {
        inference.prepare_retirement(operation::context(db).request.control())?;
    }
    Ok((output.modules, output.ready))
}

fn role(root: Arc<str>) -> AnalysisRole {
    AnalysisRole {
        root,
        purpose: AnalysisPurpose::Check,
    }
}

fn with_result_handle<S, T>(
    request: &Request,
    operation: impl FnOnce() -> Result<S, CompilerError>,
    select: impl FnOnce(&S) -> &Arc<T>,
) -> Result<Arc<T>, CompilerError> {
    let handle = ResultHandleProducer::prepare(request.control())?;
    let produced = operation()?;
    Ok(handle.create(select(&produced)))
}

/// A source phase in an operation over an input its request admitted.
fn source_phase(
    db: &dyn Db,
    file: SourceFile,
    phase: SourcePhase,
) -> Result<Arc<CompletedPhase>, CompilerError> {
    operation::seed_source(db, file)?;
    phase(db, file)
}

fn module_phase(
    db: &dyn Db,
    module: ModuleFile,
    source: SourceFile,
) -> Result<Arc<CompletedPhase>, CompilerError> {
    operation::seed_module(db, module, source)?;
    frontend::analyze(db, module)
}

fn analyze_attached(db: &dyn Db, module: ModuleFile) -> Result<Arc<ModuleData>, CompilerError> {
    let phase = frontend::analyze(db, module)?;
    Ok(Arc::clone(frontend::analyzed(&phase)))
}

fn check_work_recording(
    db: &dyn Db,
    inputs: &ProgramInputs,
    previous: Option<&CheckedProgram>,
) -> Result<CheckOutput, CompilerError> {
    let request = operation::context(db).request;
    let meter = request.control();
    let has_implicit_prelude = inputs.modules.len() > inputs.program_len;
    let mut sources = AnalyzedModules::prepare(meter, inputs.program_len, has_implicit_prelude)?;
    for &(module, _) in &inputs.modules {
        let analyzed = analyze_attached(db, module)?;
        sources.push(meter, || analyzed)?;
    }
    let mut modules = project::copy_modules(&request, sources.program_modules())?;
    if let Some(packages) = &inputs.packages {
        for module in modules.iter_mut().filter(|module| !module.is_standard()) {
            meter.charge_work(1)?;
            module.package = packages
                .scope(crate::package::owner_of(&module.name))
                .cloned();
        }
    }
    let mut inference = None;
    let checked = project::check_loaded_recording(
        meter,
        &modules,
        inputs.entry,
        sources.fallback(),
        project::PreviousCheck {
            archive: previous.and_then(|program| program.inference.as_ref()),
            world: previous.map(|program| (program.checked.as_ref(), program.modules.as_slice())),
        },
        &db.query_counters().inference,
        &mut inference,
    );
    let checked = sources.finish_checked(meter, checked)?;
    let ready = checked.prepare_publish(meter, meter.poll())?;
    Ok(CheckOutput {
        modules,
        ready,
        inference,
    })
}

#[cfg(test)]
mod tests;
