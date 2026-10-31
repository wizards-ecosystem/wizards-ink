use std::sync::Arc;

use crate::check::{Checked, ReadyChecked};
use crate::compiler_control::{CompilerError, CompilerProfile};
use crate::lower::Lowered;
use crate::project::{self, ModuleData};
use crate::syntax::lexer::Lexed;
use crate::syntax::parser::Parsed;

use super::accounting::CompletedPhase;
use super::check_output::ModuleSources;
use super::operation::{self, ProgramInputs, Request};
use super::spine::{self, ProgramVersion};
use super::{AnalysisPurpose, AnalysisRole, Db, ModuleFile, Program, SourceFile, frontend};

pub(crate) struct CheckedProgram {
    pub(crate) modules: Vec<ModuleData>,
    pub(crate) checked: Arc<Checked>,
    pub(crate) inference: Option<crate::check::InferenceArchive>,
}

fn role(root: Arc<str>) -> AnalysisRole {
    AnalysisRole {
        root,
        purpose: AnalysisPurpose::Check,
    }
}

type SourcePhase = fn(&dyn Db, SourceFile) -> Result<Arc<CompletedPhase>, CompilerError>;

/// Runs a source phase in an operation over an input its request admitted.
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

fn with_result_handle<S, T>(
    request: &Request,
    operation: impl FnOnce() -> Result<S, CompilerError>,
    select: impl FnOnce(&S) -> &Arc<T>,
) -> Result<Arc<T>, CompilerError> {
    let output = super::check_output::ResultHandleProducer::prepare(request.control())?;
    let source = operation()?;
    Ok(output.create(select(&source)))
}

impl Request {
    pub(crate) fn lex(&self, db: &dyn Db, file: SourceFile) -> Result<Arc<Lexed>, CompilerError> {
        operation::require_detached(self)?;
        let canonical = self.admit_source_input(db, file)?;
        with_result_handle(
            self,
            || {
                operation::run(db, self, &role(canonical), || {
                    source_phase(db, file, frontend::lex)
                })
            },
            |phase| frontend::lexed(phase),
        )
    }

    pub(crate) fn lex_in(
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
        operation::require_detached(self)?;
        let canonical = self.admit_source_input(db, file)?;
        with_result_handle(
            self,
            || {
                operation::run(db, self, &role(canonical), || {
                    source_phase(db, file, frontend::parse)
                })
            },
            |phase| frontend::parsed(phase),
        )
    }

    pub(crate) fn lower_source(
        &self,
        db: &dyn Db,
        file: SourceFile,
    ) -> Result<Arc<Lowered>, CompilerError> {
        operation::require_detached(self)?;
        let canonical = self.admit_source_input(db, file)?;
        with_result_handle(
            self,
            || {
                operation::run(db, self, &role(canonical), || {
                    source_phase(db, file, frontend::lower)
                })
            },
            |phase| frontend::lowered(phase),
        )
    }

    #[cfg(test)]
    pub(crate) fn analyze(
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

    pub(crate) fn analyze_in(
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

    pub(crate) fn check_program_in(
        &self,
        db: &dyn Db,
        program: Program,
        role: &AnalysisRole,
    ) -> Result<Arc<Checked>, CompilerError> {
        with_result_handle(
            self,
            || self.checked_program_in(db, program, role),
            |(program, _)| &program.checked,
        )
    }

    /// Checks `program` and names the version it checked, which a session
    /// keeps alive to reuse its cells.
    pub(crate) fn checked_program_in(
        &self,
        db: &dyn Db,
        program: Program,
        role: &AnalysisRole,
    ) -> Result<(Arc<CheckedProgram>, ProgramVersion), CompilerError> {
        self.checked_program_reusing_in(db, program, role, None)
    }

    pub(crate) fn checked_program_reusing_in(
        &self,
        db: &dyn Db,
        program: Program,
        role: &AnalysisRole,
        previous: Option<&CheckedProgram>,
    ) -> Result<(Arc<CheckedProgram>, ProgramVersion), CompilerError> {
        operation::require_detached(self)?;
        let inputs = self.admit_program_inputs(db, program)?;
        let checked = operation::run(db, self, role, || {
            for &(module, source) in &inputs.modules {
                operation::seed_module(db, module, source)?;
            }
            for &(module, _) in &inputs.modules {
                analyze_attached(db, module)?;
            }
            spine::checked_recording(db, program.0, || {
                check_work_recording(db, &inputs, previous)
            })
        })?;
        Ok((checked, ProgramVersion(program.0)))
    }
}

fn single<T>(work: impl FnOnce(&Request) -> Result<T, CompilerError>) -> Result<T, CompilerError> {
    let request = Request::new(CompilerProfile::default());
    let value = work(&request)?;
    request.try_publish()?;
    Ok(value)
}

pub(crate) fn single_source<T>(
    source: &str,
    work: impl FnOnce(&Request, &super::Database, SourceFile) -> Result<T, CompilerError>,
) -> Result<T, CompilerError> {
    single(|request| single_source_with_request(request, source, work))
}

/// Runs `work` over `source` as one use of a database of its own.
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
            request.copy_text("<source>")?,
            request.copy_text(source)?,
        )?;
        work(request, db, file)
    })
}

fn analyze_attached(db: &dyn Db, module: ModuleFile) -> Result<Arc<ModuleData>, CompilerError> {
    let phase = frontend::analyze(db, module)?;
    Ok(Arc::clone(frontend::analyzed(&phase)))
}

/// The whole-program check of the admitted `inputs` over their modules'
/// analyses, ready for the program cell to publish.
#[cfg(test)]
pub(super) fn check_work(
    db: &dyn Db,
    inputs: &ProgramInputs,
) -> Result<(Vec<ModuleData>, ReadyChecked), CompilerError> {
    let (modules, ready, inference) = check_work_recording(db, inputs, None)?;
    if let Some(inference) = inference {
        inference.prepare_retirement(operation::context(db).request.control())?;
    }
    Ok((modules, ready))
}

fn check_work_recording(
    db: &dyn Db,
    inputs: &ProgramInputs,
    previous: Option<&CheckedProgram>,
) -> Result<
    (
        Vec<ModuleData>,
        ReadyChecked,
        Option<crate::check::InferenceArchive>,
    ),
    CompilerError,
> {
    let request = operation::context(db).request;
    let control = request.control();
    let has_prelude = inputs.modules.len() > inputs.files;
    let mut sources = ModuleSources::prepare(control, inputs.files, has_prelude)?;
    for &(module, _) in &inputs.modules {
        let analyzed = analyze_attached(db, module)?;
        sources.push(control, || analyzed)?;
    }
    let modules = super::check_output::copy_modules(&request, &sources)?;
    let mut inference = None;
    let checked = project::check_modules_recording_with_world_inner(
        control,
        &modules,
        inputs.entry,
        sources.fallback(),
        (
            previous.and_then(|v| v.inference.as_ref()),
            previous.map(|v| (v.checked.as_ref(), v.modules.as_slice())),
        ),
        &db.query_counters().inference,
        &mut inference,
    );
    let checked = sources.finish_checked(control, checked)?;
    let ready = checked.prepare_publish(control, control.poll())?;
    Ok((modules, ready, inference))
}

#[cfg(test)]
mod tests;
