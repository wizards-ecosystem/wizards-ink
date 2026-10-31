use std::path::PathBuf;

use wizc::api::{PreparedSessionEdit, ProgramView, RetainedInputUsage, Session};

use crate::compiler::{admit_scalar_collection_owner, admit_scalar_owner};

use super::{
    CompilerError, CompilerRequest, OpenProgram, ProgramTarget, QueryError, Service,
    WorkspacePrograms, WorkspaceView, add_retirement_work,
    open_program_after_target_retirement_work, open_program_retirement_work,
    path_text_with_request, program_target_retirement_work, request_error,
    resident_target_text_bytes,
};

pub(super) enum BufferChange<'input> {
    Open {
        file: &'input str,
        source: &'input str,
    },
    Edit {
        file: &'input str,
        source: &'input str,
    },
    Close {
        file: &'input str,
    },
}

enum Undo {
    Replaced(usize, (String, String)),
    Inserted(Vec<(String, String)>),
    Removed(usize, (String, String)),
}

struct BufferEdit<'buffers> {
    buffers: &'buffers mut Vec<(String, String)>,
    undo: Option<Undo>,
}

impl<'buffers> BufferEdit<'buffers> {
    fn new(
        request: &CompilerRequest,
        buffers: &'buffers mut Vec<(String, String)>,
        file: &str,
        source: Option<&str>,
    ) -> Result<Self, CompilerError> {
        let mut index = None;
        for (candidate, (open, _)) in buffers.iter().enumerate() {
            request.work(1)?;
            if wizc::project::same_file_with_request(request, open, file)? {
                index = Some(candidate);
                break;
            }
        }
        let undo = match (index, source) {
            (Some(index), Some(source)) => {
                request.work(1)?;
                let retirement = buffer_retirement_work(request)?;
                request.work(retirement)?;
                let file = request.copy_text(file)?;
                let source = request.copy_text(source)?;
                let previous = std::mem::replace(&mut buffers[index], (file, source));
                Some(Undo::Replaced(index, previous))
            }
            (None, Some(source)) => {
                request.work(1)?;
                let required = buffers
                    .len()
                    .checked_add(1)
                    .ok_or_else(|| request.fail(CompilerError::AllocationFailed))?;
                let retirement =
                    buffer_transition_retirement_work(request, buffers.len(), required)?;
                request.work(retirement)?;
                let mut next = Vec::new();
                let mut capacity = 0;
                request.reserve_vec(&mut next, &mut capacity, required)?;
                for (open, candidate) in buffers.iter() {
                    request.work(1)?;
                    let open = request.copy_text(open)?;
                    let candidate = request.copy_text(candidate)?;
                    request.push_vec(&mut next, &mut capacity, (open, candidate))?;
                }
                let file = request.copy_text(file)?;
                let source = request.copy_text(source)?;
                request.push_vec(&mut next, &mut capacity, (file, source))?;
                Some(Undo::Inserted(next))
            }
            (Some(index), None) => {
                let shifted = buffers
                    .len()
                    .checked_sub(index + 1)
                    .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
                let rollback_work = shifted
                    .checked_add(1)
                    .and_then(|value| value.checked_mul(2))
                    .and_then(|value| u64::try_from(value).ok())
                    .ok_or_else(|| request.fail(CompilerError::AllocationFailed))?;
                request.work(rollback_work)?;
                let retirement = buffer_retirement_work(request)?;
                request.work(retirement)?;
                Some(Undo::Removed(index, buffers.remove(index)))
            }
            (None, None) => None,
        };
        Ok(Self { buffers, undo })
    }

    fn commit(mut self) {
        if let Some(Undo::Inserted(next)) = self.undo.take() {
            *self.buffers = next;
        }
    }

    fn values(&self) -> &[(String, String)] {
        match &self.undo {
            Some(Undo::Inserted(next)) => next,
            _ => self.buffers,
        }
    }
}

impl Drop for BufferEdit<'_> {
    fn drop(&mut self) {
        match self.undo.take() {
            Some(Undo::Replaced(index, previous)) => self.buffers[index] = previous,
            Some(Undo::Inserted(_)) => {}
            Some(Undo::Removed(index, previous)) => self.buffers.insert(index, previous),
            None => {}
        }
    }
}

enum PreparedProgram<'session> {
    Unchanged(&'session Session),
    Edited(Option<PreparedSessionEdit<'session>>),
}

impl PreparedProgram<'_> {
    fn view(&self) -> ProgramView<'_> {
        match self {
            Self::Unchanged(session) => session.view(),
            Self::Edited(edit) => edit.as_ref().expect("prepared edit").view(),
        }
    }

    fn retained_input_usage_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<RetainedInputUsage, CompilerError> {
        match self {
            Self::Unchanged(session) => session.retained_input_usage_with_request(request),
            Self::Edited(edit) => edit
                .as_ref()
                .expect("prepared edit")
                .retained_input_usage_with_request(request),
        }
    }

    fn commit(mut self) {
        if let Self::Edited(edit) = &mut self {
            edit.take().expect("prepared edit").commit();
        }
    }
}

impl Drop for PreparedProgram<'_> {
    fn drop(&mut self) {
        if let Self::Edited(edit) = self
            && let Some(edit) = edit.take()
        {
            edit.discard();
        }
    }
}

impl Service {
    #[cfg(test)]
    pub(super) fn change_buffer(&mut self, change: BufferChange<'_>) -> Result<(), QueryError> {
        let request = CompilerRequest::new(wizc::compiler_control::CompilerProfile::default());
        let changed = self.change_buffer_prepared_with_request(&request, change, || Ok(()));
        super::publish_prepared_query(&request, changed)
    }

    pub(super) fn change_buffer_prepared_with_request<R>(
        &mut self,
        request: &CompilerRequest,
        change: BufferChange<'_>,
        prepare: impl FnOnce() -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        self.change_buffer_view_prepared_with_request(request, change, |_| prepare())
    }

    pub(super) fn change_buffer_view_prepared_with_request<R>(
        &mut self,
        request: &CompilerRequest,
        change: BufferChange<'_>,
        prepare: impl FnOnce(WorkspaceView<'_>) -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        self.change_buffer_with_admission(request, change, |_| Ok(()), prepare)
    }

    fn change_buffer_with_admission<R>(
        &mut self,
        request: &CompilerRequest,
        change: BufferChange<'_>,
        mut admit: impl FnMut(usize) -> Result<(), QueryError>,
        prepare: impl FnOnce(WorkspaceView<'_>) -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        request.poll()?;
        let (file, source, opening, closing) = match change {
            BufferChange::Open { file, source } => (file, Some(source), true, false),
            BufferChange::Edit { file, source } => (file, Some(source), false, false),
            BufferChange::Close { file } => (file, None, false, true),
        };
        admit_scalar_collection_owner(request)?;
        let mut affected = Vec::new();
        let mut affected_capacity = 0;
        for (index, program) in self.programs.iter().enumerate() {
            request.work(1)?;
            let include = if closing {
                if target_is_document_with_request(request, &program.target, file)? {
                    false
                } else {
                    program_affects_with_request(request, program, file)?
                }
            } else {
                program_affects_with_request(request, program, file)?
            };
            if include {
                admit_scalar_owner(request)?;
                request.push_vec(&mut affected, &mut affected_capacity, index)?;
            }
        }
        charge_edit_collection_retirement_walk(request, affected.len())?;
        if !opening && !closing && affected.is_empty() {
            return Err(request_error(request, format_args!("`{file}` is not open")));
        }
        let mut document_open = false;
        if opening && !affected.is_empty() {
            for program in &self.programs {
                request.work(1)?;
                if target_is_document_with_request(request, &program.target, file)? {
                    document_open = true;
                    break;
                }
            }
        }
        let mut project_affected = false;
        if opening && !affected.is_empty() && !document_open {
            for index in &affected {
                request.work(1)?;
                if matches!(self.programs[*index].target, ProgramTarget::Project(_)) {
                    project_affected = true;
                    break;
                }
            }
        }
        let needs_anchor =
            opening && (affected.is_empty() || (!document_open && !project_affected));
        admit_scalar_collection_owner(request)?;
        let mut retained = Vec::new();
        let mut retained_capacity = 0;
        for program in &self.programs {
            request.work(1)?;
            let keep =
                !closing || !target_is_document_with_request(request, &program.target, file)?;
            admit_scalar_owner(request)?;
            request.push_vec(&mut retained, &mut retained_capacity, keep)?;
        }
        charge_edit_collection_retirement_walk(request, retained.len())?;
        let mut retained_count = 0usize;
        for keep in &retained {
            request.work(1)?;
            retained_count = retained_count
                .checked_add(usize::from(*keep))
                .ok_or_else(|| request.fail(CompilerError::AllocationFailed))?;
        }
        let next_current = if closing {
            retained_count.checked_sub(1)
        } else if affected.is_empty() {
            Some(self.programs.len())
        } else {
            let mut current_affected = false;
            if let Some(current) = self.current {
                for affected in &affected {
                    request.work(1)?;
                    if *affected == current {
                        current_affected = true;
                        break;
                    }
                }
            }
            if current_affected {
                self.current
            } else {
                affected.last().copied()
            }
        };
        let anchored_program_count = needs_anchor
            .then(|| {
                self.programs
                    .len()
                    .checked_add(1)
                    .ok_or_else(|| request.fail(CompilerError::AllocationFailed))
            })
            .transpose()?;
        let Self {
            programs,
            buffers,
            current,
            root,
            limits,
        } = self;
        let buffer = BufferEdit::new(request, buffers, file, source)?;
        let mut source = None;
        for (open, candidate) in buffer.values() {
            request.work(1)?;
            if wizc::project::same_file_with_request(request, open, file)? {
                source = Some(candidate.as_str());
                break;
            }
        }
        let anchor = if needs_anchor {
            let target_retirement = program_target_retirement_work(request)?;
            request.work(target_retirement)?;
            let target = if wizc::project::is_virtual_uri_with_request(request, file)? {
                ProgramTarget::Virtual(request.copy_text(file)?)
            } else {
                ProgramTarget::File(PathBuf::from(request.copy_text(file)?))
            };
            let session = target.load_confined(request, buffer.values(), root.as_deref())?;
            Some(OpenProgram { target, session })
        } else {
            None
        };
        let target_text_bytes = resident_target_text_bytes(
            request,
            programs
                .iter()
                .zip(&retained)
                .filter_map(|(program, keep)| keep.then_some(&program.target))
                .chain(anchor.iter().map(|anchor| &anchor.target)),
        )?;
        let mut committed_retirement = 0;
        for (program, keep) in programs.iter().zip(&retained) {
            request.work(1)?;
            if !keep {
                committed_retirement = add_retirement_work(
                    request,
                    committed_retirement,
                    open_program_retirement_work(request, program)?,
                )?;
            }
        }
        let abandoned_retirement = match &anchor {
            Some(anchor) => open_program_after_target_retirement_work(request, &anchor.session)?,
            None => 0,
        };
        request.work(abandoned_retirement)?;
        admit_scalar_collection_owner(request)?;
        let mut plans = Vec::new();
        let mut plans_capacity = 0;
        for &index in &affected {
            request.work(1)?;
            let program = &programs[index];
            let reload = if closing
                || program
                    .session
                    .source_with_request(request, file)?
                    .is_none()
            {
                true
            } else {
                if matches!(program.target, ProgramTarget::File(_)) {
                    let before = program.session.local_imports_with_request(request, file)?;
                    let after = program.session.local_imports_after_edit_with_request(
                        request,
                        file,
                        source.ok_or_else(|| request.fail(CompilerError::Invalidated))?,
                    )?;
                    !same_optional_texts_with_request(request, before.as_deref(), after.as_deref())?
                } else {
                    false
                }
            };
            admit_scalar_owner(request)?;
            request.push_vec(&mut plans, &mut plans_capacity, (index, reload))?;
        }
        charge_edit_collection_retirement_walk(request, plans.len())?;
        admit_scalar_collection_owner(request)?;
        let mut prepared = Vec::new();
        let mut prepared_capacity = 0;
        request.reserve_vec(&mut prepared, &mut prepared_capacity, retained_count)?;
        let programs_len = programs.len();
        let mut plans = plans.into_iter().peekable();
        for (index, program) in programs.iter_mut().enumerate() {
            request.work(1)?;
            if plans.peek().is_some_and(|(next, _)| *next == index) {
                let (_, reload) = plans
                    .next()
                    .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
                admit_scalar_owner(request)?;
                if let Err(error) = admit(index) {
                    if request.poll().is_ok() {
                        charge_edit_collection_retirement_walk(request, prepared.len())?;
                    }
                    return Err(error);
                }
                let edit = if reload {
                    let next =
                        program
                            .target
                            .load_confined(request, buffer.values(), root.as_deref())?;
                    program
                        .session
                        .prepare_refresh_with_request(request, next)?
                } else {
                    let prepared_edit = program.session.prepare_edit_with_request(
                        request,
                        file,
                        source.ok_or_else(|| request.fail(CompilerError::Invalidated))?,
                    )?;
                    let Some(prepared_edit) = prepared_edit else {
                        let error =
                            request_error(request, format_args!("`{file}` is no longer open"));
                        if request.poll().is_ok() {
                            charge_edit_collection_retirement_walk(request, prepared.len())?;
                        }
                        return Err(error);
                    };
                    prepared_edit
                };
                request.push_vec(
                    &mut prepared,
                    &mut prepared_capacity,
                    PreparedProgram::Edited(Some(edit)),
                )?;
            } else if retained[index] {
                admit_scalar_owner(request)?;
                request.push_vec(
                    &mut prepared,
                    &mut prepared_capacity,
                    PreparedProgram::Unchanged(&program.session),
                )?;
            }
        }
        charge_edit_collection_retirement_walk(request, prepared.len())?;
        let mut commit_work = u64::try_from(prepared.len())
            .map_err(|_| request.fail(CompilerError::AllocationFailed))?
            .checked_add(2)
            .and_then(|work| work.checked_add(committed_retirement))
            .ok_or_else(|| request.fail(CompilerError::AllocationFailed))?;
        if closing {
            commit_work = commit_work
                .checked_add(
                    u64::try_from(programs_len)
                        .map_err(|_| request.fail(CompilerError::AllocationFailed))?,
                )
                .ok_or_else(|| request.fail(CompilerError::AllocationFailed))?;
        }
        if anchor.is_some() {
            let anchor_commit_work = u64::try_from(programs_len)
                .map_err(|_| request.fail(CompilerError::AllocationFailed))?
                .checked_add(3)
                .ok_or_else(|| request.fail(CompilerError::AllocationFailed))?;
            commit_work = commit_work
                .checked_add(anchor_commit_work)
                .ok_or_else(|| request.fail(CompilerError::AllocationFailed))?;
        }
        request.work(commit_work)?;
        let mut anchored_programs = if let Some(required) = anchored_program_count {
            let mut next = Vec::new();
            let mut capacity = 0;
            request.reserve_vec(&mut next, &mut capacity, required)?;
            Some(next)
        } else {
            None
        };
        limits.admit(
            request,
            prepared
                .iter()
                .map(|program| program.retained_input_usage_with_request(request))
                .chain(
                    anchor
                        .iter()
                        .map(|anchor| anchor.session.retained_input_usage_with_request(request)),
                ),
            target_text_bytes,
            buffer.values(),
        )?;
        let response = {
            let mut views = Vec::new();
            let mut capacity = 0;
            let required = prepared
                .len()
                .checked_add(usize::from(anchor.is_some()))
                .ok_or_else(|| request.fail(CompilerError::AllocationFailed))?;
            request.reserve_vec(&mut views, &mut capacity, required)?;
            for program in &prepared {
                request.push_vec(&mut views, &mut capacity, program.view())?;
            }
            if let Some(anchor) = &anchor {
                request.push_vec(&mut views, &mut capacity, anchor.session.view())?;
            }
            let view = WorkspaceView {
                programs: WorkspacePrograms::Prepared(&views),
                current: next_current,
            };
            prepare(view)?
        };
        request.try_publish()?;
        for edit in prepared {
            edit.commit();
        }
        if closing {
            let mut retained = retained.into_iter();
            programs.retain(|_| retained.next().expect("prepared membership"));
        }
        if let Some(anchor) = anchor {
            let mut next = anchored_programs
                .take()
                .expect("anchor capacity was prepared");
            next.append(&mut std::mem::take(programs));
            next.push(anchor);
            *programs = next;
        }
        *current = next_current;
        buffer.commit();
        Ok(response)
    }

    #[cfg(test)]
    fn change_buffer_with(
        &mut self,
        change: BufferChange<'_>,
        mut admit: impl FnMut(usize) -> Result<(), String>,
    ) -> Result<(), QueryError> {
        let request = CompilerRequest::new(wizc::compiler_control::CompilerProfile::default());
        let changed = self.change_buffer_with_admission(
            &request,
            change,
            |index| {
                admit(index).map_err(|message| request_error(&request, format_args!("{message}")))
            },
            |_| Ok(()),
        );
        super::publish_prepared_query(&request, changed)
    }
}

fn buffer_retirement_work(request: &CompilerRequest) -> Result<u64, CompilerError> {
    request.work(3)?;
    Ok(3)
}

fn buffer_transition_retirement_work(
    request: &CompilerRequest,
    published_count: usize,
    staged_count: usize,
) -> Result<u64, CompilerError> {
    buffers_retirement_work(request, published_count.max(staged_count))
}

fn target_is_document_with_request(
    request: &CompilerRequest,
    target: &ProgramTarget,
    file: &str,
) -> Result<bool, CompilerError> {
    match target {
        ProgramTarget::File(entry) => wizc::project::same_file_with_request(
            request,
            path_text_with_request(request, entry)?,
            file,
        ),
        ProgramTarget::Virtual(open) => wizc::project::same_file_with_request(request, open, file),
        ProgramTarget::Project(_) => Ok(false),
    }
}

fn program_affects_with_request(
    request: &CompilerRequest,
    program: &OpenProgram,
    file: &str,
) -> Result<bool, CompilerError> {
    if program
        .session
        .index_of_with_request(request, file)?
        .is_some()
    {
        return Ok(true);
    }
    target_covers_with_request(request, &program.target, file)
}

fn charge_edit_collection_retirement_walk(
    request: &CompilerRequest,
    length: usize,
) -> Result<(), CompilerError> {
    request.work(1)?;
    for _ in 0..length {
        request.work(1)?;
    }
    Ok(())
}

fn same_optional_texts_with_request(
    request: &CompilerRequest,
    left: Option<&[String]>,
    right: Option<&[String]>,
) -> Result<bool, CompilerError> {
    request.work(1)?;
    match (left, right) {
        (Some(left), Some(right)) => same_texts_with_request(request, left, right),
        (None, None) => Ok(true),
        _ => Ok(false),
    }
}

fn buffers_retirement_work(request: &CompilerRequest, count: usize) -> Result<u64, CompilerError> {
    request.work(1)?;
    let mut work = 1;
    for _ in 0..count {
        work = add_retirement_work(request, work, buffer_retirement_work(request)?)?;
    }
    Ok(work)
}

fn target_covers_with_request(
    request: &CompilerRequest,
    target: &ProgramTarget,
    file: &str,
) -> Result<bool, CompilerError> {
    match target {
        ProgramTarget::Project(root)
            if !wizc::project::is_virtual_uri_with_request(request, file)? =>
        {
            let Some(parent) = std::path::Path::new(file).parent() else {
                return Ok(false);
            };
            request.work(1)?;
            let Some(name) = parent.file_name().and_then(|name| name.to_str()) else {
                return Ok(false);
            };
            request.lookup(
                u64::try_from(name.len())
                    .map_err(|_| request.fail(CompilerError::AllocationFailed))?,
            )?;
            if name != "src" && name != "tests" {
                return Ok(false);
            }
            let Some(base) = parent.parent() else {
                return Ok(false);
            };
            wizc::project::same_file_with_request(
                request,
                path_text_with_request(request, base)?,
                path_text_with_request(request, root)?,
            )
        }
        ProgramTarget::File(entry) => wizc::project::same_file_with_request(
            request,
            path_text_with_request(request, entry)?,
            file,
        ),
        ProgramTarget::Virtual(open) => wizc::project::same_file_with_request(request, open, file),
        ProgramTarget::Project(_) => Ok(false),
    }
}

fn same_texts_with_request(
    request: &CompilerRequest,
    left: &[String],
    right: &[String],
) -> Result<bool, CompilerError> {
    request.work(1)?;
    if left.len() != right.len() {
        return Ok(false);
    }
    for (left, right) in left.iter().zip(right) {
        request.work(1)?;
        let bytes = left
            .len()
            .checked_add(right.len())
            .and_then(|value| u64::try_from(value).ok())
            .ok_or_else(|| request.fail(CompilerError::AllocationFailed))?;
        request.lookup(bytes)?;
        if left != right {
            return Ok(false);
        }
    }
    request.poll()?;
    Ok(true)
}

#[cfg(test)]
#[path = "edit/tests.rs"]
mod tests;
