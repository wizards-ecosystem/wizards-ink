//! The compiler-question catalogue shared by the plain service and MCP.
//!
//! The CLI, JSON-RPC service, LSP server, and MCP server are thin clients of one
//! compiler query engine ([docs/design/compiler-architecture.md]). The service
//! and MCP literally share this catalogue. LSP maps the editor operations it
//! supports through [`Service`], rather than exposing every catalogue entry.
//!
//! Catalogued `members` answers with a list, so "no member access" and "no
//! candidates" both answer `[]`; LSP keeps that distinction through the typed
//! compiler query. Widening the wire answer is an [ADR-0110] schema change.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;
use wizc::api::{At, FileDiagnostic, ProgramView, Session, SourcePositions};
#[cfg(test)]
use wizc::compiler_control::CompilerProfile;
use wizc::compiler_control::{CompilerError, CompilerRequest};

use crate::compiler::{admit_scalar_collection_owner, admit_scalar_owner};

#[path = "queries/answers.rs"]
mod answers;
#[path = "queries/catalogue.rs"]
mod catalogue;
#[path = "queries/edit.rs"]
mod edit;
#[path = "queries/limits.rs"]
mod limits;
#[cfg(test)]
pub(crate) use answers::publish_prepared_query;
pub(crate) use answers::{
    QueryAnswer, QueryError, SUSPENSION_NOTE, prepare_query_answer, prepare_query_error,
    rename_query_error, request_error,
};
pub use catalogue::{ParamRule, ParamType, QUERIES, Query};
use catalogue::{QueryKind, number, validate_query, value_text};
use edit::BufferChange;
use limits::{
    ServiceLimits, add_retirement_work, append_transferred_values,
    charge_program_membership_retirement_walk, collect_program_membership_with_request,
    open_program_after_target_retirement_work, open_program_retirement_work,
    option_scalar_retirement_work, program_target_retirement_work, resident_target_text_bytes,
    service_base_retirement_work,
};

/// A workspace: one session per program the client has opened. An editor has
/// several files open at once, and opening the second must not blind the
/// server to the first.
pub struct Service {
    programs: Vec<OpenProgram>,
    buffers: Vec<(String, String)>,
    /// The one most recently opened or edited, for queries with no file.
    current: Option<usize>,
    /// The directory every opened file must be under, when the client is not
    /// the one who chose the files. `None` answers about any path it is given.
    root: Option<Arc<wizc::project::ConfinedSourceRoot>>,
    limits: ServiceLimits,
}

struct OpenProgram {
    target: ProgramTarget,
    session: Session,
}

#[derive(Clone, Copy)]
enum WorkspacePrograms<'a> {
    Published(&'a [OpenProgram]),
    Prepared(&'a [ProgramView<'a>]),
}

#[derive(Clone, Copy)]
pub(crate) struct WorkspaceView<'a> {
    programs: WorkspacePrograms<'a>,
    current: Option<usize>,
}

impl<'a> WorkspaceView<'a> {
    fn len(self) -> usize {
        match self.programs {
            WorkspacePrograms::Published(programs) => programs.len(),
            WorkspacePrograms::Prepared(programs) => programs.len(),
        }
    }

    fn get(self, index: usize) -> Option<ProgramView<'a>> {
        match self.programs {
            WorkspacePrograms::Published(programs) => {
                programs.get(index).map(|program| program.session.view())
            }
            WorkspacePrograms::Prepared(programs) => programs.get(index).copied(),
        }
    }

    pub(crate) fn sessions(self) -> impl ExactSizeIterator<Item = ProgramView<'a>> {
        (0..self.len()).map(move |index| self.get(index).expect("workspace membership"))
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

    #[cfg(test)]
    pub(crate) fn session_of(self, file: &str) -> Option<ProgramView<'a>> {
        self.get(self.find(file)?)
    }

    pub(crate) fn session_of_with_request(
        self,
        request: &CompilerRequest,
        file: &str,
    ) -> Result<Option<ProgramView<'a>>, CompilerError> {
        match self.find_with_request(request, file)? {
            Some(index) => Ok(self.get(index)),
            None => Ok(None),
        }
    }

    pub(crate) fn positions_with_request<'r>(
        self,
        request: &'r CompilerRequest,
        file: &str,
    ) -> Result<Option<SourcePositions<'r>>, QueryError> {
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
}

#[derive(Clone)]
enum ProgramTarget {
    File(PathBuf),
    Project(PathBuf),
    Virtual(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProjectLoadFailure {
    Stop,
    Recover,
}

impl Service {
    pub fn new() -> Service {
        Service {
            programs: Vec::new(),
            buffers: Vec::new(),
            current: None,
            root: None,
            limits: ServiceLimits::V1,
        }
    }

    #[cfg(test)]
    fn with_limits(limits: ServiceLimits) -> Service {
        Service {
            limits,
            ..Service::new()
        }
    }

    pub(crate) fn within(root: Arc<wizc::project::ConfinedSourceRoot>) -> Service {
        Service {
            root: Some(root),
            ..Service::new()
        }
    }

    pub(crate) fn within_with_request(
        request: &CompilerRequest,
        root: &Arc<wizc::project::ConfinedSourceRoot>,
    ) -> Result<Service, CompilerError> {
        let retirement = service_base_retirement_work(request, false, true)?;
        request.work(retirement)?;
        Ok(Service::within(Arc::clone(root)))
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
            work = add_retirement_work(
                request,
                work,
                open_program_retirement_work(request, program)?,
            )?;
        }

        request.work(1)?;
        for _ in &self.buffers {
            request.work(3)?;
            work = add_retirement_work(request, work, 3)?;
        }

        option_scalar_retirement_work(request, self.current.is_some())?;
        option_scalar_retirement_work(request, self.root.is_some())?;
        request.poll()?;
        Ok(work)
    }

    fn load_target(
        &self,
        request: &CompilerRequest,
        target: &ProgramTarget,
        failure: ProjectLoadFailure,
    ) -> Result<Session, CompilerError> {
        target.load_confined_with_failure(request, &self.buffers, self.root.as_deref(), failure)
    }

    /// The session that knows a file, if any.
    #[cfg(test)]
    pub fn session_of(&self, file: &str) -> Option<&Session> {
        self.find(file).map(|index| &self.programs[index].session)
    }

    pub(crate) fn view(&self) -> WorkspaceView<'_> {
        WorkspaceView {
            programs: WorkspacePrograms::Published(&self.programs),
            current: self.current,
        }
    }

    /// Every open program, so a whole-workspace answer misses nothing.
    pub fn sessions(&self) -> impl Iterator<Item = &Session> {
        self.programs.iter().map(|program| &program.session)
    }

    /// Opens a program from source the client is holding, which may never have
    /// been written to disk.
    #[cfg(test)]
    pub fn open_buffer(&mut self, file: &str, source: String) -> Result<(), QueryError> {
        let request = CompilerRequest::new(CompilerProfile::default());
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

    /// Forgets a document the client closed.
    ///
    /// Only the program it *anchors* goes with it: closing a module someone
    /// peeked at must not take the file that imports it, which is still open
    /// in front of the user.
    #[cfg(test)]
    pub fn close(&mut self, file: &str) -> Result<(), QueryError> {
        let request = CompilerRequest::new(CompilerProfile::default());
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
    fn find(&self, file: &str) -> Option<usize> {
        self.view().find(file)
    }

    fn find_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
    ) -> Result<Option<usize>, CompilerError> {
        self.view().find_with_request(request, file)
    }

    /// Runs one query. `Err` is a message for the client, never a panic: a
    /// service that dies on a malformed request is a service an editor cannot
    /// keep open.
    #[cfg(test)]
    pub fn call(&mut self, method: &str, params: &Value) -> Result<Value, QueryError> {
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
        let request = CompilerRequest::new(CompilerProfile::default());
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
        self.open_target_prepared_with_request(
            request,
            target,
            ProjectLoadFailure::Recover,
            prepare,
        )
    }

    fn open_target_prepared_with_request<'request, R>(
        &mut self,
        request: &'request CompilerRequest,
        target: ProgramTarget,
        failure: ProjectLoadFailure,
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
        let mut existing = None;
        for (index, program) in self.programs.iter().enumerate() {
            request.work(1)?;
            if program.target.same_as_with_request(request, &target)? {
                existing = Some(index);
                break;
            }
        }
        if let Some(index) = existing {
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
            return Ok(response);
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
        charge_program_membership_retirement_walk(request, &retained)?;
        let mut committed_retirement = 0;
        for (program, keep) in self.programs.iter().zip(&retained) {
            request.work(1)?;
            if !keep {
                committed_retirement = add_retirement_work(
                    request,
                    committed_retirement,
                    open_program_retirement_work(request, program)?,
                )?;
            }
        }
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
            QueryKind::Open => {
                // Opening a file that is already covered is a no-op, not a
                // second copy that `edit` will never reach.
                if let Some(file) = params.get("file").and_then(Value::as_str)
                    && let Some(index) = self.find_with_request(request, file)?
                {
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
                    return Ok(response);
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
                self.open_target_prepared_with_request(
                    request,
                    target,
                    ProjectLoadFailure::Stop,
                    prepare,
                )
            }
            QueryKind::Edit => {
                let file = value_text(
                    request,
                    params
                        .get("file")
                        .ok_or_else(|| request_error(request, format_args!("edit needs `file`")))?,
                    "file",
                )?;
                let source = value_text(
                    request,
                    params.get("source").ok_or_else(|| {
                        request_error(request, format_args!("edit needs `source`"))
                    })?,
                    "source",
                )?;
                self.change_buffer_prepared_with_request(
                    request,
                    BufferChange::Edit { file, source },
                    || prepare_query_answer(request, QueryAnswer::Edited, prepare),
                )
            }
            QueryKind::AuthorityTransition => {
                let file = value_text(request, &params["file"], "file")?;
                let source = value_text(request, &params["source"], "source")?;
                let revision = params["expectedRevision"].as_u64().ok_or_else(|| {
                    request_error(
                        request,
                        format_args!("expectedRevision must be an unsigned integer"),
                    )
                })?;
                if let Some(root) = &self.root {
                    root.admit_with_request(request, Path::new(file))?;
                }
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
                let index = selected
                    .ok_or_else(|| request_error(request, format_args!("`{file}` is not open")))?;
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
                let response = prepare_query_answer(
                    request,
                    QueryAnswer::AuthorityTransition(answer),
                    prepare,
                )?;
                request.try_publish()?;
                Ok(response)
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
                let (file, offset) = self.position_with_request(request, params)?;
                let session = self.for_file_with_request(request, file)?;
                Ok(QueryAnswer::TypeAt(
                    session.type_at_with_request(request, file, offset)?,
                ))
            }
            QueryKind::ExpectedType => {
                let (file, offset) = self.position_with_request(request, params)?;
                let session = self.for_file_with_request(request, file)?;
                Ok(QueryAnswer::ExpectedType(
                    session.expected_type_with_request(request, file, offset)?,
                ))
            }
            QueryKind::AllowedEffects => {
                let (file, offset) = self.position_with_request(request, params)?;
                let session = self.for_file_with_request(request, file)?;
                Ok(QueryAnswer::AllowedEffects(
                    session.allowed_effects_with_request(request, file, offset)?,
                ))
            }
            QueryKind::Symbols => {
                let (file, offset) = self.position_with_request(request, params)?;
                let session = self.for_file_with_request(request, file)?;
                Ok(QueryAnswer::Symbols(
                    session.symbols_with_request(request, file, offset)?,
                ))
            }
            QueryKind::Members => {
                let (file, offset) = self.position_with_request(request, params)?;
                let session = self.for_file_with_request(request, file)?;
                Ok(QueryAnswer::Symbols(
                    session.members_with_request(request, file, offset)?,
                ))
            }
            QueryKind::Hover => {
                let (file, offset) = self.position_with_request(request, params)?;
                let session = self.for_file_with_request(request, file)?;
                Ok(QueryAnswer::Hover(
                    session.hover_with_request(request, file, offset)?,
                ))
            }
            QueryKind::Definition => {
                let (file, offset) = self.position_with_request(request, params)?;
                let session = self.for_file_with_request(request, file)?;
                Ok(QueryAnswer::Definition(
                    session.definition_with_request(request, file, offset)?,
                ))
            }
            QueryKind::Rename => {
                let (file, offset) = self.position_with_request(request, params)?;
                let new_name = value_text(
                    request,
                    params.get("new_name").ok_or_else(|| {
                        request_error(request, format_args!("rename needs `new_name`"))
                    })?,
                    "new_name",
                )?;
                let session = self.for_file_with_request(request, file)?;
                session
                    .rename_with_request(request, file, offset, new_name)
                    .map(QueryAnswer::Rename)
                    .map_err(|failure| rename_query_error(request, failure))
            }
            QueryKind::Holes => {
                self.any_open_with_request(request)?;
                let mut all = Vec::new();
                let mut capacity = 0;
                for session in self.sessions() {
                    request.work(1)?;
                    let holes = session.holes_with_request(request)?;
                    append_transferred_values(request, &mut all, &mut capacity, holes)?;
                }
                Ok(QueryAnswer::Holes(all))
            }
            QueryKind::Fits => {
                let (file, offset) = self.position_with_request(request, params)?;
                let session = self.for_file_with_request(request, file)?;
                Ok(QueryAnswer::Fits(
                    session.fits_with_request(request, file, offset)?,
                ))
            }
            QueryKind::ContextFor => {
                let (file, offset) = self.position_with_request(request, params)?;
                let session = self.for_file_with_request(request, file)?;
                Ok(QueryAnswer::ContextFor(
                    session.context_for_with_request(request, file, offset)?,
                ))
            }
            QueryKind::PrefixTypability => {
                let (file, offset) = self.position_with_request(request, params)?;
                let revision = params["expectedRevision"].as_u64().ok_or_else(|| {
                    request_error(
                        request,
                        format_args!("expectedRevision must be an unsigned integer"),
                    )
                })?;
                let session = self.for_file_with_request(request, file)?;
                Ok(QueryAnswer::PrefixTypability(
                    session.prefix_typability_with_request(request, file, offset, revision)?,
                ))
            }
            QueryKind::Effects => {
                self.any_open_with_request(request)?;
                let mut all = Vec::new();
                let mut capacity = 0;
                for session in self.sessions() {
                    request.work(1)?;
                    let effects = session.effects_with_request(request)?;
                    append_transferred_values(request, &mut all, &mut capacity, effects)?;
                }
                Ok(QueryAnswer::Effects(all))
            }
            QueryKind::Capabilities => {
                let file = value_text(
                    request,
                    params.get("file").ok_or_else(|| {
                        request_error(request, format_args!("capabilities needs `file`"))
                    })?,
                    "file",
                )?;
                let session = self.for_file_with_request(request, file)?;
                Ok(QueryAnswer::Capabilities(
                    wizc::authority::manifest_with_request(session, request)?,
                ))
            }
            QueryKind::Format => {
                let file = value_text(
                    request,
                    params.get("file").ok_or_else(|| {
                        request_error(request, format_args!("format needs `file`"))
                    })?,
                    "file",
                )?;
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
            QueryKind::Explain => {
                let code = value_text(
                    request,
                    params.get("code").ok_or_else(|| {
                        request_error(request, format_args!("explain needs `code`"))
                    })?,
                    "code",
                )?;
                admit_scalar_owner(request)?;
                Ok(QueryAnswer::Explain {
                    code: request.copy_text(code)?,
                    explanation: wizc::explain::explain_with_request(request, code)?,
                })
            }
            QueryKind::Explained => Ok(QueryAnswer::Explained(
                wizc::explain::explained_with_request(request)?,
            )),
            QueryKind::Sarif => {
                self.any_open_with_request(request)?;
                let mut found = Vec::new();
                let mut found_capacity = 0;
                let mut sources = Vec::new();
                let mut source_capacity = 0;
                for session in self.sessions() {
                    request.work(1)?;
                    let diagnostics = session.diagnostics_with_request(request)?;
                    append_transferred_values(
                        request,
                        &mut found,
                        &mut found_capacity,
                        diagnostics,
                    )?;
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

    /// A file and an offset from an editor's line and column.
    fn position_with_request<'params>(
        &self,
        request: &CompilerRequest,
        params: &'params Value,
    ) -> Result<(&'params str, u32), QueryError> {
        let file = value_text(
            request,
            params
                .get("file")
                .ok_or_else(|| request_error(request, format_args!("this query needs `file`")))?,
            "file",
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
}

impl ProgramTarget {
    fn load_confined(
        &self,
        request: &CompilerRequest,
        sources: &[(String, String)],
        confined: Option<&wizc::project::ConfinedSourceRoot>,
    ) -> Result<Session, CompilerError> {
        self.load_confined_with_failure(request, sources, confined, ProjectLoadFailure::Stop)
    }

    fn load_confined_with_failure(
        &self,
        request: &CompilerRequest,
        sources: &[(String, String)],
        confined: Option<&wizc::project::ConfinedSourceRoot>,
        failure: ProjectLoadFailure,
    ) -> Result<Session, CompilerError> {
        match self {
            ProgramTarget::File(file) => match confined {
                Some(root) => {
                    Session::open_confined_with_sources_with_request(request, root, file, sources)
                }
                None => Session::open_with_sources_with_request(request, file, sources),
            },
            ProgramTarget::Project(project) => match confined {
                Some(root) => Session::open_project_confined_with_sources_with_request(
                    request, root, project, sources,
                ),
                None if failure == ProjectLoadFailure::Recover => {
                    Session::open_project_recoverable_with_sources_with_request(
                        request, project, sources,
                    )
                }
                None => Session::open_project_with_sources_with_request(request, project, sources),
            },
            ProgramTarget::Virtual(file) => {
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
        other: &ProgramTarget,
    ) -> Result<bool, CompilerError> {
        match (self, other) {
            (ProgramTarget::File(left), ProgramTarget::File(right))
            | (ProgramTarget::Project(left), ProgramTarget::Project(right)) => {
                Ok(wizc::project::same_file_with_request(
                    request,
                    path_text_with_request(request, left)?,
                    path_text_with_request(request, right)?,
                )?)
            }
            (ProgramTarget::Virtual(left), ProgramTarget::Virtual(right)) => {
                Ok(wizc::project::same_file_with_request(request, left, right)?)
            }
            _ => Ok(false),
        }
    }

    #[cfg(test)]
    fn is_document(&self, file: &str) -> bool {
        match self {
            ProgramTarget::File(entry) => wizc::project::same_file(&entry.to_string_lossy(), file),
            ProgramTarget::Virtual(open) => wizc::project::same_file(open, file),
            ProgramTarget::Project(_) => false,
        }
    }

    #[cfg(test)]
    fn same_as(&self, other: &ProgramTarget) -> bool {
        match (self, other) {
            (ProgramTarget::File(left), ProgramTarget::File(right))
            | (ProgramTarget::Project(left), ProgramTarget::Project(right)) => {
                wizc::project::same_file(&left.to_string_lossy(), &right.to_string_lossy())
            }
            (ProgramTarget::Virtual(left), ProgramTarget::Virtual(right)) => {
                wizc::project::same_file(left, right)
            }
            _ => false,
        }
    }
}

impl Default for Service {
    fn default() -> Self {
        Service::new()
    }
}

fn path_text_with_request<'a>(
    request: &CompilerRequest,
    path: &'a Path,
) -> Result<&'a str, CompilerError> {
    wizc::project::module_path_text_with_request(request, path)
}

#[cfg(test)]
#[path = "queries/tests.rs"]
mod tests;
