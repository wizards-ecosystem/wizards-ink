//! The compiler-question catalogue shared by the plain service and MCP; LSP maps its operations through [`Service`].
//! `members` answers `[]` for no member access and for no candidates; widening that is an [ADR-0110] schema change.

#[path = "queries/answers.rs"]
mod answers;
#[path = "queries/catalogue.rs"]
mod catalogue;
#[path = "queries/edit.rs"]
mod edit;
#[path = "queries/limits.rs"]
mod limits;

pub(crate) use answers::{
    QueryAnswer, QueryError, SUSPENSION_NOTE, prepare_query_answer, prepare_query_error,
    rename_query_error, request_error,
};
pub(crate) use catalogue::{ParamRule, ParamType, QUERIES, Query};

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;
use wizc::api::{At, FileDiagnostic, ProgramView, Session, SourcePositions};
use wizc::compiler_control::{CompilerError, CompilerRequest};

use crate::compiler::{admit_scalar_collection_owner, admit_scalar_owner};

use catalogue::{QueryKind, number, required_text, validate_query, value_text};
use edit::BufferChange;
use limits::{
    ServiceLimits, append_transferred_values, charge_collection_retirement_walk, checked_sum,
    collect_program_membership_with_request, dropped_programs_retirement_work,
    open_program_after_target_retirement_work, open_program_retirement_work,
    option_scalar_retirement_work, program_target_retirement_work, resident_target_text_bytes,
    service_base_retirement_work,
};

/// A workspace: one session per program the client has opened.
pub(crate) struct Service {
    programs: Vec<OpenProgram>,
    buffers: Vec<(String, String)>,
    /// The one most recently opened or edited, for queries with no file.
    current: Option<usize>,
    /// The directory every opened file must be under; `None` answers about any path it is given.
    root: Option<Arc<wizc::project::ConfinedSourceRoot>>,
    limits: ServiceLimits,
}

impl Service {
    pub(crate) fn new() -> Self {
        Self {
            programs: Vec::new(),
            buffers: Vec::new(),
            current: None,
            root: None,
            limits: ServiceLimits::V1,
        }
    }

    pub(crate) fn within(root: Arc<wizc::project::ConfinedSourceRoot>) -> Self {
        Self {
            root: Some(root),
            ..Self::new()
        }
    }

    pub(crate) fn within_with_request(
        request: &CompilerRequest,
        root: &Arc<wizc::project::ConfinedSourceRoot>,
    ) -> Result<Self, CompilerError> {
        let retirement = service_base_retirement_work(request, false, true)?;
        request.work(retirement)?;
        Ok(Self::within(Arc::clone(root)))
    }

    pub(crate) fn retirement_work_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<u64, CompilerError> {
        request.poll()?;
        let mut work =
            service_base_retirement_work(request, self.current.is_some(), self.root.is_some())?;
        request.work(1)?;
        request.work(1)?;
        for program in &self.programs {
            work = checked_sum(
                request,
                work,
                open_program_retirement_work(request, program)?,
            )?;
        }

        request.work(1)?;
        for _ in &self.buffers {
            request.work(3)?;
            work = checked_sum(request, work, 3)?;
        }

        option_scalar_retirement_work(request, self.current.is_some())?;
        option_scalar_retirement_work(request, self.root.is_some())?;
        request.poll()?;
        Ok(work)
    }

    #[cfg(test)]
    pub(crate) fn session_of(&self, file: &str) -> Option<&Session> {
        self.find(file).map(|index| &self.programs[index].session)
    }

    pub(crate) fn view(&self) -> WorkspaceView<'_> {
        WorkspaceView {
            programs: WorkspacePrograms::Published(&self.programs),
            current: self.current,
        }
    }

    pub(crate) fn sessions(&self) -> impl Iterator<Item = &Session> {
        self.programs.iter().map(|program| &program.session)
    }

    #[cfg(test)]
    pub(crate) fn open_buffer(&mut self, file: &str, source: String) -> Result<(), QueryError> {
        let request = CompilerRequest::new(wizc::compiler_control::CompilerProfile::default());
        let opened = self.open_buffer_with_request(&request, file, source);
        publish_prepared_query(&request, opened)
    }

    #[cfg(test)]
    pub(crate) fn open_buffer_with_request(
        &mut self,
        request: &CompilerRequest,
        file: &str,
        source: String,
    ) -> Result<(), QueryError> {
        self.open_buffer_prepared_with_request(request, file, source, || Ok(()))
    }

    #[cfg(test)]
    pub(crate) fn open_buffer_prepared_with_request<R>(
        &mut self,
        request: &CompilerRequest,
        file: &str,
        source: String,
        prepare: impl FnOnce() -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        self.open_buffer_view_prepared_with_request(request, file, source, |_| prepare())
    }

    pub(crate) fn open_buffer_view_prepared_with_request<R>(
        &mut self,
        request: &CompilerRequest,
        file: &str,
        source: String,
        prepare: impl FnOnce(WorkspaceView<'_>) -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        self.change_buffer_view_prepared_with_request(
            request,
            BufferChange::Open {
                file,
                source: &source,
            },
            prepare,
        )
    }

    #[cfg(test)]
    pub(crate) fn close(&mut self, file: &str) -> Result<(), QueryError> {
        let request = CompilerRequest::new(wizc::compiler_control::CompilerProfile::default());
        let closed = self.close_with_request(&request, file);
        publish_prepared_query(&request, closed)
    }

    #[cfg(test)]
    pub(crate) fn close_with_request(
        &mut self,
        request: &CompilerRequest,
        file: &str,
    ) -> Result<(), QueryError> {
        self.close_prepared_with_request(request, file, || Ok(()))
    }

    #[cfg(test)]
    pub(crate) fn close_prepared_with_request<R>(
        &mut self,
        request: &CompilerRequest,
        file: &str,
        prepare: impl FnOnce() -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        self.close_view_prepared_with_request(request, file, |_| prepare())
    }

    pub(crate) fn close_view_prepared_with_request<R>(
        &mut self,
        request: &CompilerRequest,
        file: &str,
        prepare: impl FnOnce(WorkspaceView<'_>) -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        self.change_buffer_view_prepared_with_request(
            request,
            BufferChange::Close { file },
            prepare,
        )
    }

    #[cfg(test)]
    pub(crate) fn call(&mut self, method: &str, params: &Value) -> Result<Value, QueryError> {
        self.call_with_transport(method, params, &[])
    }

    /// Permits names owned by a frontend wrapper without copying its payload.
    #[cfg(test)]
    pub(crate) fn call_with_transport(
        &mut self,
        method: &str,
        params: &Value,
        transport_params: &[&str],
    ) -> Result<Value, QueryError> {
        let request = CompilerRequest::new(wizc::compiler_control::CompilerProfile::default());
        let answer = if transport_params.is_empty() {
            self.call_with_request(&request, method, params)
        } else {
            self.call_prepared_with_request(&request, method, params, transport_params, |answer| {
                Ok(answer.to_value())
            })
        };
        publish_prepared_query(&request, answer)
    }

    #[cfg(test)]
    pub(crate) fn call_with_request(
        &mut self,
        request: &CompilerRequest,
        method: &str,
        params: &Value,
    ) -> Result<Value, QueryError> {
        self.call_prepared_with_request(
            request,
            method,
            params,
            &[],
            |answer| Ok(answer.to_value()),
        )
    }

    pub(crate) fn open_project_recoverable_prepared_with_request<'request, R>(
        &mut self,
        request: &'request CompilerRequest,
        root: &str,
        prepare: impl FnOnce(&QueryAnswer<'request>) -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        request.poll()?;
        let target_retirement = program_target_retirement_work(request)?;
        request.work(target_retirement)?;
        let target = ProgramTarget::Project(PathBuf::from(request.copy_text(root)?));
        self.open_target_prepared_with_request(request, target, ProjectLoadMode::Recover, prepare)
    }

    pub(crate) fn call_prepared_with_request<'request, R>(
        &mut self,
        request: &'request CompilerRequest,
        method: &str,
        params: &Value,
        transport_params: &[&str],
        prepare: impl FnOnce(&QueryAnswer<'request>) -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        request.poll()?;
        let kind = validate_query(request, method, params, transport_params)?;
        match kind {
            QueryKind::Open => self.open_query(request, params, prepare),
            QueryKind::Edit => self.edit_query(request, params, prepare),
            QueryKind::AuthorityTransition => {
                self.authority_transition_query(request, params, prepare)
            }
            kind => {
                let value = self.read_query(request, kind, params)?;
                let response = prepare_query_answer(request, value, prepare)?;
                request.try_publish()?;
                Ok(response)
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn read_with_request(
        &self,
        request: &CompilerRequest,
        method: &str,
        params: &Value,
        transport_params: &[&str],
    ) -> Result<Value, QueryError> {
        request.poll()?;
        let kind = validate_query(request, method, params, transport_params)?;
        let answer = self.read_query(request, kind, params)?;
        prepare_query_answer(request, answer, |answer| Ok(answer.to_value()))
    }

    pub(crate) fn for_file_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
    ) -> Result<&Session, QueryError> {
        self.any_open_with_request(request)?;
        match self.find_with_request(request, file)? {
            Some(index) => Ok(&self.programs[index].session),
            None => Err(request_error(request, format_args!("`{file}` is not open"))),
        }
    }

    #[cfg(test)]
    fn find(&self, file: &str) -> Option<usize> {
        self.view().find(file)
    }

    fn open_target_prepared_with_request<'request, R>(
        &mut self,
        request: &'request CompilerRequest,
        target: ProgramTarget,
        failure: ProjectLoadMode,
        prepare: impl FnOnce(&QueryAnswer<'request>) -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        if let Some(root) = &self.root {
            match &target {
                ProgramTarget::File(path) | ProgramTarget::Project(path) => {
                    root.admit_with_request(request, path)?;
                }
                ProgramTarget::Virtual(_) => {}
            }
        }
        for (index, program) in self.programs.iter().enumerate() {
            request.work(1)?;
            if program.target.same_as_with_request(request, &target)? {
                return self.answer_open_program(request, index, prepare);
            }
        }
        let session = self.load_target(request, &target, failure)?;
        let abandoned_retirement = open_program_after_target_retirement_work(request, &session)?;
        request.work(abandoned_retirement)?;
        let files = session.view().files_with_request(request)?;
        let retained =
            collect_program_membership_with_request(request, self.programs.len(), |index| {
                let program = &self.programs[index];
                let keep = match (&target, &program.target) {
                    (ProgramTarget::Project(_), ProgramTarget::File(entry)) => session
                        .index_of_with_request(request, path_text_with_request(request, entry)?)?
                        .is_none(),
                    _ => true,
                };
                Ok(keep)
            })?;
        let required = self
            .programs
            .len()
            .checked_add(1)
            .ok_or_else(|| request.fail(CompilerError::AllocationFailed))?;
        charge_collection_retirement_walk(request, retained.len())?;
        let committed_retirement =
            dropped_programs_retirement_work(request, &self.programs, &retained)?;
        let commit_work = u64::try_from(self.programs.len())
            .map_err(|_| request.fail(CompilerError::AllocationFailed))?
            .checked_add(4)
            .and_then(|work| work.checked_add(committed_retirement))
            .ok_or_else(|| request.fail(CompilerError::AllocationFailed))?;
        request.work(commit_work)?;
        let mut next_programs = Vec::new();
        let mut next_capacity = 0;
        request.reserve_vec(&mut next_programs, &mut next_capacity, required)?;
        let target_text_bytes = resident_target_text_bytes(
            request,
            self.programs
                .iter()
                .zip(&retained)
                .filter_map(|(program, keep)| keep.then_some(&program.target))
                .chain(std::iter::once(&target)),
        )?;
        self.limits.admit(
            request,
            self.programs
                .iter()
                .zip(&retained)
                .filter(|(_, keep)| **keep)
                .map(|(program, _)| program.session.retained_input_usage_with_request(request))
                .chain(std::iter::once(
                    session.retained_input_usage_with_request(request),
                )),
            target_text_bytes,
            &self.buffers,
        )?;
        let response = prepare_query_answer(
            request,
            QueryAnswer::Files {
                files,
                workspace: None,
            },
            prepare,
        )?;
        request.try_publish()?;
        for (program, keep) in std::mem::take(&mut self.programs).into_iter().zip(retained) {
            if keep {
                next_programs.push(program);
            }
        }
        next_programs.push(OpenProgram { target, session });
        self.programs = next_programs;
        self.current = Some(self.programs.len() - 1);
        Ok(response)
    }

    fn open_query<'request, R>(
        &mut self,
        request: &'request CompilerRequest,
        params: &Value,
        prepare: impl FnOnce(&QueryAnswer<'request>) -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        // A covered file opens nothing: a second copy is one `edit` never reaches.
        if let Some(file) = params.get("file").and_then(Value::as_str)
            && let Some(index) = self.find_with_request(request, file)?
        {
            return self.answer_open_program(request, index, prepare);
        }
        let target_retirement = program_target_retirement_work(request)?;
        request.work(target_retirement)?;
        let target = if let Some(file) = params.get("file") {
            ProgramTarget::File(PathBuf::from(
                request.copy_text(value_text(request, file, "file")?)?,
            ))
        } else if let Some(root) = params.get("root") {
            ProgramTarget::Project(PathBuf::from(
                request.copy_text(value_text(request, root, "root")?)?,
            ))
        } else {
            return Err(request_error(
                request,
                format_args!("open needs exactly one of `file` or `root`"),
            ));
        };
        self.open_target_prepared_with_request(request, target, ProjectLoadMode::Stop, prepare)
    }

    fn edit_query<'request, R>(
        &mut self,
        request: &'request CompilerRequest,
        params: &Value,
        prepare: impl FnOnce(&QueryAnswer<'request>) -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        let file = required_text(request, params, "file", format_args!("edit needs `file`"))?;
        let source = required_text(
            request,
            params,
            "source",
            format_args!("edit needs `source`"),
        )?;
        self.change_buffer_prepared_with_request(
            request,
            BufferChange::Edit { file, source },
            || prepare_query_answer(request, QueryAnswer::Edited, prepare),
        )
    }

    fn authority_transition_query<'request, R>(
        &mut self,
        request: &'request CompilerRequest,
        params: &Value,
        prepare: impl FnOnce(&QueryAnswer<'request>) -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        let file = value_text(request, &params["file"], "file")?;
        let source = value_text(request, &params["source"], "source")?;
        let revision = expected_revision(request, params)?;
        if let Some(root) = &self.root {
            root.admit_with_request(request, Path::new(file))?;
        }
        let index = self.sole_program_of(request, file)?;
        let before = At {
            line: number(request, &params["beforeLine"], "beforeLine")?,
            column: number(request, &params["beforeColumn"], "beforeColumn")?,
        };
        let after = At {
            line: number(request, &params["afterLine"], "afterLine")?,
            column: number(request, &params["afterColumn"], "afterColumn")?,
        };
        let answer = self.programs[index]
            .session
            .authority_transition_utf16_with_request(
                request, file, source, revision, before, after,
            )?;
        let response =
            prepare_query_answer(request, QueryAnswer::AuthorityTransition(answer), prepare)?;
        request.try_publish()?;
        Ok(response)
    }

    fn read_query<'request>(
        &self,
        request: &'request CompilerRequest,
        kind: QueryKind,
        params: &Value,
    ) -> Result<QueryAnswer<'request>, QueryError> {
        match kind {
            QueryKind::Open | QueryKind::Edit | QueryKind::AuthorityTransition => {
                Err(request_error(
                    request,
                    format_args!("a read-only query cannot open or edit a program"),
                ))
            }
            QueryKind::Diagnostics => {
                self.any_open_with_request(request)?;
                Ok(QueryAnswer::Diagnostics(self.view().diagnostics(request)?))
            }
            QueryKind::TypeAt => {
                let at = self.session_at(request, params)?;
                Ok(QueryAnswer::TypeAt(
                    at.session
                        .type_at_with_request(request, at.file, at.offset)?,
                ))
            }
            QueryKind::ExpectedType => {
                let at = self.session_at(request, params)?;
                Ok(QueryAnswer::ExpectedType(
                    at.session
                        .expected_type_with_request(request, at.file, at.offset)?,
                ))
            }
            QueryKind::AllowedEffects => {
                let at = self.session_at(request, params)?;
                Ok(QueryAnswer::AllowedEffects(
                    at.session
                        .allowed_effects_with_request(request, at.file, at.offset)?,
                ))
            }
            QueryKind::Symbols => {
                let at = self.session_at(request, params)?;
                Ok(QueryAnswer::Symbols(
                    at.session
                        .symbols_with_request(request, at.file, at.offset)?,
                ))
            }
            QueryKind::Members => {
                let at = self.session_at(request, params)?;
                Ok(QueryAnswer::Symbols(
                    at.session
                        .members_with_request(request, at.file, at.offset)?,
                ))
            }
            QueryKind::Hover => {
                let at = self.session_at(request, params)?;
                Ok(QueryAnswer::Hover(
                    at.session.hover_with_request(request, at.file, at.offset)?,
                ))
            }
            QueryKind::Definition => {
                let at = self.session_at(request, params)?;
                Ok(QueryAnswer::Definition(
                    at.session
                        .definition_with_request(request, at.file, at.offset)?,
                ))
            }
            QueryKind::Rename => self.rename_query(request, params),
            QueryKind::Holes => Ok(QueryAnswer::Holes(
                self.gather_from_sessions(request, |session| session.holes_with_request(request))?,
            )),
            QueryKind::Fits => {
                let at = self.session_at(request, params)?;
                Ok(QueryAnswer::Fits(
                    at.session.fits_with_request(request, at.file, at.offset)?,
                ))
            }
            QueryKind::ContextFor => {
                let at = self.session_at(request, params)?;
                Ok(QueryAnswer::ContextFor(
                    at.session
                        .context_for_with_request(request, at.file, at.offset)?,
                ))
            }
            QueryKind::PrefixTypability => self.prefix_typability_query(request, params),
            QueryKind::Effects => Ok(QueryAnswer::Effects(
                self.gather_from_sessions(request, |session| {
                    session.effects_with_request(request)
                })?,
            )),
            QueryKind::Capabilities => self.capabilities_query(request, params),
            QueryKind::Format => self.format_query(request, params),
            QueryKind::Explain => explain_query(request, params),
            QueryKind::Explained => Ok(QueryAnswer::Explained(
                wizc::explain::explained_with_request(request)?,
            )),
            QueryKind::Sarif => self.sarif_query(request),
        }
    }

    fn any_open_with_request(&self, request: &CompilerRequest) -> Result<(), QueryError> {
        request.work(1)?;
        if self.programs.is_empty() {
            return Err(request_error(
                request,
                format_args!("no program is open: call `open` first"),
            ));
        }
        Ok(())
    }

    fn find_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
    ) -> Result<Option<usize>, CompilerError> {
        self.view().find_with_request(request, file)
    }

    fn answer_open_program<'request, R>(
        &mut self,
        request: &'request CompilerRequest,
        index: usize,
        prepare: impl FnOnce(&QueryAnswer<'request>) -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        let files = self.programs[index]
            .session
            .view()
            .files_with_request(request)?;
        let response = prepare_query_answer(
            request,
            QueryAnswer::Files {
                files,
                workspace: None,
            },
            prepare,
        )?;
        request.work(1)?;
        request.try_publish()?;
        self.current = Some(index);
        Ok(response)
    }

    fn load_target(
        &self,
        request: &CompilerRequest,
        target: &ProgramTarget,
        failure: ProjectLoadMode,
    ) -> Result<Session, CompilerError> {
        target.load_confined_with_failure(request, &self.buffers, self.root.as_deref(), failure)
    }

    fn sole_program_of(&self, request: &CompilerRequest, file: &str) -> Result<usize, QueryError> {
        let mut selected = None;
        for (index, program) in self.programs.iter().enumerate() {
            request.work(1)?;
            if program
                .session
                .index_of_with_request(request, file)?
                .is_some()
            {
                if selected.is_some() {
                    return Err(request_error(
                        request,
                        format_args!("`{file}` belongs to more than one published program"),
                    ));
                }
                selected = Some(index);
            }
        }
        selected.ok_or_else(|| request_error(request, format_args!("`{file}` is not open")))
    }

    fn session_at<'params>(
        &self,
        request: &CompilerRequest,
        params: &'params Value,
    ) -> Result<SessionAt<'_, 'params>, QueryError> {
        let (file, offset) = self.position_with_request(request, params)?;
        let session = self.for_file_with_request(request, file)?;
        Ok(SessionAt {
            session,
            file,
            offset,
        })
    }

    fn rename_query<'request>(
        &self,
        request: &'request CompilerRequest,
        params: &Value,
    ) -> Result<QueryAnswer<'request>, QueryError> {
        let (file, offset) = self.position_with_request(request, params)?;
        let new_name = required_text(
            request,
            params,
            "new_name",
            format_args!("rename needs `new_name`"),
        )?;
        let session = self.for_file_with_request(request, file)?;
        session
            .rename_with_request(request, file, offset, new_name)
            .map(QueryAnswer::Rename)
            .map_err(|failure| rename_query_error(request, failure))
    }

    fn gather_from_sessions<T>(
        &self,
        request: &CompilerRequest,
        mut gather: impl FnMut(&Session) -> Result<Vec<T>, CompilerError>,
    ) -> Result<Vec<T>, QueryError> {
        self.any_open_with_request(request)?;
        let mut all = Vec::new();
        let mut capacity = 0;
        for session in self.sessions() {
            request.work(1)?;
            let values = gather(session)?;
            append_transferred_values(request, &mut all, &mut capacity, values)?;
        }
        Ok(all)
    }

    fn prefix_typability_query<'request>(
        &self,
        request: &'request CompilerRequest,
        params: &Value,
    ) -> Result<QueryAnswer<'request>, QueryError> {
        let (file, offset) = self.position_with_request(request, params)?;
        let revision = expected_revision(request, params)?;
        let session = self.for_file_with_request(request, file)?;
        Ok(QueryAnswer::PrefixTypability(
            session.prefix_typability_with_request(request, file, offset, revision)?,
        ))
    }

    fn capabilities_query<'request>(
        &self,
        request: &'request CompilerRequest,
        params: &Value,
    ) -> Result<QueryAnswer<'request>, QueryError> {
        let file = required_text(
            request,
            params,
            "file",
            format_args!("capabilities needs `file`"),
        )?;
        let session = self.for_file_with_request(request, file)?;
        Ok(QueryAnswer::Capabilities(
            wizc::authority::manifest_with_request(session, request)?,
        ))
    }

    fn format_query<'request>(
        &self,
        request: &'request CompilerRequest,
        params: &Value,
    ) -> Result<QueryAnswer<'request>, QueryError> {
        let file = required_text(request, params, "file", format_args!("format needs `file`"))?;
        let session = self.for_file_with_request(request, file)?;
        match session.format_with_request(request, file) {
            Ok(Some(text)) => Ok(QueryAnswer::Formatted(text)),
            Err(wizc::fmt::FormatError::Diagnostics(diagnostics)) => {
                Ok(QueryAnswer::FormatDiagnostics(diagnostics))
            }
            Err(wizc::fmt::FormatError::Compiler(error)) => Err(error.into()),
            Ok(None) => Err(request_error(request, format_args!("`{file}` is not open"))),
        }
    }

    fn sarif_query<'request>(
        &self,
        request: &'request CompilerRequest,
    ) -> Result<QueryAnswer<'request>, QueryError> {
        self.any_open_with_request(request)?;
        let mut found = Vec::new();
        let mut found_capacity = 0;
        let mut sources = Vec::new();
        let mut source_capacity = 0;
        for session in self.sessions() {
            request.work(1)?;
            let diagnostics = session.diagnostics_with_request(request)?;
            append_transferred_values(request, &mut found, &mut found_capacity, diagnostics)?;
            let required = sources
                .len()
                .checked_add(session.modules.len())
                .ok_or_else(|| request.fail(CompilerError::AllocationFailed))?;
            if sources.is_empty() && required != 0 {
                admit_scalar_collection_owner(request)?;
            }
            request.reserve_vec(&mut sources, &mut source_capacity, required)?;
            for module in &session.modules {
                admit_scalar_owner(request)?;
                request.push_vec(
                    &mut sources,
                    &mut source_capacity,
                    (module.path.as_str(), module.source.as_str()),
                )?;
            }
        }
        let report = wizc::api::owned_sarif_report_with_request(request, found, &sources)?;
        let retirement = u64::try_from(sources.len())
            .ok()
            .and_then(|work| work.checked_add(u64::from(!sources.is_empty())))
            .ok_or_else(|| request.fail(CompilerError::AllocationFailed))?;
        request.work(retirement)?;
        drop(sources);
        Ok(QueryAnswer::Sarif(report))
    }

    /// A file and an offset from an editor's line and column.
    fn position_with_request<'params>(
        &self,
        request: &CompilerRequest,
        params: &'params Value,
    ) -> Result<(&'params str, u32), QueryError> {
        let file = required_text(
            request,
            params,
            "file",
            format_args!("this query needs `file`"),
        )?;
        let line = number(
            request,
            params
                .get("line")
                .ok_or_else(|| request_error(request, format_args!("this query needs `line`")))?,
            "line",
        )?;
        let column = number(
            request,
            params
                .get("column")
                .ok_or_else(|| request_error(request, format_args!("this query needs `column`")))?,
            "column",
        )?;
        let session = self.for_file_with_request(request, file)?;
        let positions = session
            .view()
            .positions_with_request(request, file)?
            .ok_or_else(|| request_error(request, format_args!("`{file}` is not open")))?;
        let offset = positions.scalar_offset(line, column)?;
        positions.retire_with_request(request)?;
        let offset = offset.ok_or_else(|| {
            request_error(
                request,
                format_args!("{file}:{line}:{column} is not in the file"),
            )
        })?;
        Ok((file, offset))
    }

    #[cfg(test)]
    #[must_use]
    fn with_limits(limits: ServiceLimits) -> Self {
        Self {
            limits,
            ..Self::new()
        }
    }
}

struct SessionAt<'session, 'params> {
    session: &'session Session,
    file: &'params str,
    offset: u32,
}

struct OpenProgram {
    target: ProgramTarget,
    session: Session,
}

#[derive(Clone, Copy)]
enum WorkspacePrograms<'open_program> {
    Published(&'open_program [OpenProgram]),
    Prepared(&'open_program [ProgramView<'open_program>]),
}

#[derive(Clone, Copy)]
pub(crate) struct WorkspaceView<'programs> {
    programs: WorkspacePrograms<'programs>,
    current: Option<usize>,
}

impl<'programs> WorkspaceView<'programs> {
    pub(crate) fn sessions(self) -> impl ExactSizeIterator<Item = ProgramView<'programs>> {
        (0..self.len()).map(move |index| self.get(index).expect("workspace membership"))
    }

    #[cfg(test)]
    pub(crate) fn session_of(self, file: &str) -> Option<ProgramView<'programs>> {
        self.get(self.find(file)?)
    }

    pub(crate) fn session_of_with_request(
        self,
        request: &CompilerRequest,
        file: &str,
    ) -> Result<Option<ProgramView<'programs>>, CompilerError> {
        match self.find_with_request(request, file)? {
            Some(index) => Ok(self.get(index)),
            None => Ok(None),
        }
    }

    pub(crate) fn positions_with_request<'request>(
        self,
        request: &'request CompilerRequest,
        file: &str,
    ) -> Result<Option<SourcePositions<'request>>, QueryError> {
        request.work(1)?;
        if let Some(program) = self.current.and_then(|index| self.get(index))
            && let Some(positions) = program.positions_with_request(request, file)?
        {
            return Ok(Some(positions));
        }
        for index in (0..self.len()).rev() {
            request.work(1)?;
            if let Some(program) = self.get(index)
                && let Some(positions) = program.positions_with_request(request, file)?
            {
                return Ok(Some(positions));
            }
        }
        request.poll()?;
        Ok(None)
    }

    pub(crate) fn diagnostics(
        self,
        request: &CompilerRequest,
    ) -> Result<Vec<FileDiagnostic>, QueryError> {
        Ok(wizc::api::workspace_diagnostics_with_request(
            request,
            self.sessions(),
        )?)
    }

    fn len(self) -> usize {
        match self.programs {
            WorkspacePrograms::Published(programs) => programs.len(),
            WorkspacePrograms::Prepared(programs) => programs.len(),
        }
    }

    fn get(self, index: usize) -> Option<ProgramView<'programs>> {
        match self.programs {
            WorkspacePrograms::Published(programs) => {
                programs.get(index).map(|program| program.session.view())
            }
            WorkspacePrograms::Prepared(programs) => programs.get(index).copied(),
        }
    }

    #[cfg(test)]
    fn find(self, file: &str) -> Option<usize> {
        self.current
            .filter(|index| {
                self.get(*index)
                    .is_some_and(|program| program.index_of(file).unwrap().is_some())
            })
            .or_else(|| {
                (0..self.len()).rposition(|index| {
                    self.get(index)
                        .is_some_and(|program| program.index_of(file).unwrap().is_some())
                })
            })
    }

    fn find_with_request(
        self,
        request: &CompilerRequest,
        file: &str,
    ) -> Result<Option<usize>, CompilerError> {
        if let Some(index) = self.current
            && let Some(program) = self.get(index)
            && program.index_of_with_request(request, file)?.is_some()
        {
            return Ok(Some(index));
        }
        for index in (0..self.len()).rev() {
            request.work(1)?;
            if let Some(program) = self.get(index)
                && program.index_of_with_request(request, file)?.is_some()
            {
                return Ok(Some(index));
            }
        }
        request.poll()?;
        Ok(None)
    }
}

#[derive(Clone)]
enum ProgramTarget {
    File(PathBuf),
    Project(PathBuf),
    Virtual(String),
}

impl ProgramTarget {
    fn load_confined(
        &self,
        request: &CompilerRequest,
        sources: &[(String, String)],
        confined: Option<&wizc::project::ConfinedSourceRoot>,
    ) -> Result<Session, CompilerError> {
        self.load_confined_with_failure(request, sources, confined, ProjectLoadMode::Stop)
    }

    fn load_confined_with_failure(
        &self,
        request: &CompilerRequest,
        sources: &[(String, String)],
        confined: Option<&wizc::project::ConfinedSourceRoot>,
        failure: ProjectLoadMode,
    ) -> Result<Session, CompilerError> {
        match self {
            Self::File(file) => match confined {
                Some(root) => {
                    Session::open_confined_from_sources_with_request(request, root, file, sources)
                }
                None => Session::open_from_sources_with_request(request, file, sources),
            },
            Self::Project(project) => match confined {
                Some(root) => Session::open_project_confined_from_sources_with_request(
                    request, root, project, sources,
                ),
                None if failure == ProjectLoadMode::Recover => {
                    Session::open_project_recoverable_from_sources_with_request(
                        request, project, sources,
                    )
                }
                None => Session::open_project_from_sources_with_request(request, project, sources),
            },
            Self::Virtual(file) => {
                let mut found = None;
                for (open, source) in sources {
                    request.work(1)?;
                    if wizc::project::same_file_with_request(request, open, file)? {
                        found = Some(source.as_str());
                        break;
                    }
                }
                let Some(source) = found else {
                    return Err(CompilerError::Load(
                        wizc::project::LoadError::missing_buffer_with_request(request, file)?,
                    ));
                };
                Session::from_buffer_with_request(request, file, source)
            }
        }
    }

    fn same_as_with_request(
        &self,
        request: &CompilerRequest,
        other: &Self,
    ) -> Result<bool, CompilerError> {
        match (self, other) {
            (Self::File(left), Self::File(right)) | (Self::Project(left), Self::Project(right)) => {
                Ok(wizc::project::same_file_with_request(
                    request,
                    path_text_with_request(request, left)?,
                    path_text_with_request(request, right)?,
                )?)
            }
            (Self::Virtual(left), Self::Virtual(right)) => {
                Ok(wizc::project::same_file_with_request(request, left, right)?)
            }
            _ => Ok(false),
        }
    }

    #[cfg(test)]
    fn is_document(&self, file: &str) -> bool {
        match self {
            Self::File(entry) => wizc::project::same_file(&entry.to_string_lossy(), file),
            Self::Virtual(open) => wizc::project::same_file(open, file),
            Self::Project(_) => false,
        }
    }

    #[cfg(test)]
    fn same_as(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::File(left), Self::File(right)) | (Self::Project(left), Self::Project(right)) => {
                wizc::project::same_file(&left.to_string_lossy(), &right.to_string_lossy())
            }
            (Self::Virtual(left), Self::Virtual(right)) => wizc::project::same_file(left, right),
            _ => false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProjectLoadMode {
    Stop,
    Recover,
}

#[cfg(test)]
pub(crate) fn publish_prepared_query<T>(
    request: &CompilerRequest,
    result: Result<T, QueryError>,
) -> Result<T, QueryError> {
    match result {
        Ok(value) => Ok(value),
        Err(error @ QueryError::Request(_)) => {
            request.try_publish()?;
            Err(error)
        }
        Err(error @ QueryError::Compiler(_)) => match request.poll() {
            Ok(()) => {
                request.try_publish()?;
                Err(error)
            }
            Err(sticky) => Err(QueryError::Compiler(sticky)),
        },
    }
}

fn path_text_with_request<'path>(
    request: &CompilerRequest,
    path: &'path Path,
) -> Result<&'path str, CompilerError> {
    wizc::project::module_path_text_with_request(request, path)
}

fn expected_revision(request: &CompilerRequest, params: &Value) -> Result<u64, QueryError> {
    params["expectedRevision"].as_u64().ok_or_else(|| {
        request_error(
            request,
            format_args!("expectedRevision must be an unsigned integer"),
        )
    })
}

fn explain_query<'request>(
    request: &'request CompilerRequest,
    params: &Value,
) -> Result<QueryAnswer<'request>, QueryError> {
    let code = required_text(
        request,
        params,
        "code",
        format_args!("explain needs `code`"),
    )?;
    admit_scalar_owner(request)?;
    Ok(QueryAnswer::Explain {
        code: request.copy_text(code)?,
        explanation: wizc::explain::explain_with_request(request, code)?,
    })
}

#[cfg(test)]
#[path = "queries/tests.rs"]
mod tests;
