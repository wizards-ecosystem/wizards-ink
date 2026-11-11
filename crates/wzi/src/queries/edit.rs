use std::path::PathBuf;

use wizc::api::{PreparedSessionEdit, ProgramView, RetainedInputUsage, Session};
use wizc::compiler_control::{CompilerError, CompilerRequest};

use crate::compiler::{
    admit_scalar_collection_owner, admit_scalar_owner, charge_collection_retirement_walk,
    charge_lookup, checked_capacity, checked_sum, request_size,
};

use super::answers::{QueryError, request_error};
use super::limits::resident_target_text_bytes;
use super::retirement::{
    dropped_programs_retirement_work, open_program_after_target_retirement_work,
    program_target_retirement_work,
};
use super::{
    OpenProgram, ProgramTarget, Service, WorkspacePrograms, WorkspaceView, path_text_with_request,
};

#[derive(Clone, Copy)]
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

impl<'input> BufferChange<'input> {
    fn file(&self) -> &'input str {
        match self {
            Self::Open { file, .. } | Self::Edit { file, .. } | Self::Close { file } => file,
        }
    }

    fn source(&self) -> Option<&'input str> {
        match self {
            Self::Open { source, .. } | Self::Edit { source, .. } => Some(source),
            Self::Close { .. } => None,
        }
    }
}

struct ChangePlan {
    closing: bool,
    affected: Vec<usize>,
    anchored_program_count: Option<usize>,
    retained: Vec<bool>,
    retained_count: usize,
    next_current: Option<usize>,
}

enum Undo {
    Replaced(usize, (String, String)),
    Pending(Vec<(String, String)>),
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
        for (position, (open, _)) in buffers.iter().enumerate() {
            request.work(1)?;
            if wizc::project::same_file_with_request(request, open, file)? {
                index = Some(position);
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
                let required = checked_capacity(request, buffers.len(), 1)?;
                let retirement = buffers_retirement_work(request, required)?;
                request.work(retirement)?;
                let mut next = Vec::new();
                let mut capacity = 0;
                request.reserve_vec(&mut next, &mut capacity, required)?;
                for (open, text) in &*buffers {
                    request.work(1)?;
                    let open = request.copy_text(open)?;
                    let text = request.copy_text(text)?;
                    request.push_vec(&mut next, &mut capacity, (open, text))?;
                }
                let file = request.copy_text(file)?;
                let source = request.copy_text(source)?;
                request.push_vec(&mut next, &mut capacity, (file, source))?;
                Some(Undo::Pending(next))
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
        if let Some(Undo::Pending(next)) = self.undo.take() {
            *self.buffers = next;
        }
    }

    fn values(&self) -> &[(String, String)] {
        match &self.undo {
            Some(Undo::Pending(next)) => next,
            _ => self.buffers,
        }
    }
}

impl Drop for BufferEdit<'_> {
    fn drop(&mut self) {
        match self.undo.take() {
            Some(Undo::Replaced(index, previous)) => self.buffers[index] = previous,
            Some(Undo::Removed(index, previous)) => self.buffers.insert(index, previous),
            Some(Undo::Pending(_)) | None => {}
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

struct EditedDocument<'edit> {
    file: &'edit str,
    source: Option<&'edit str>,
    buffers: &'edit [(String, String)],
    root: Option<&'edit wizc::project::ConfinedSourceRoot>,
}

impl EditedDocument<'_> {
    fn required_source(&self, request: &CompilerRequest) -> Result<&str, CompilerError> {
        self.source
            .ok_or_else(|| request.fail(CompilerError::Invalidated))
    }
}

impl Service {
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
        admit: impl FnMut(usize) -> Result<(), QueryError>,
        prepare: impl FnOnce(WorkspaceView<'_>) -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        request.poll()?;
        let file = change.file();
        let ChangePlan {
            closing,
            affected,
            anchored_program_count,
            retained,
            retained_count,
            next_current,
        } = self.plan_change(request, change)?;
        let Self {
            programs,
            buffers,
            current,
            root,
            limits,
        } = self;
        let buffer = BufferEdit::new(request, buffers, file, change.source())?;
        let document = EditedDocument {
            file,
            source: buffered_source(request, buffer.values(), file)?,
            buffers: buffer.values(),
            root: root.as_deref(),
        };
        let anchor = anchored_program_count
            .is_some()
            .then(|| load_anchor(request, &document))
            .transpose()?;
        let target_text_bytes = resident_target_text_bytes(
            request,
            programs
                .iter()
                .zip(&retained)
                .filter_map(|(program, keep)| keep.then_some(&program.target))
                .chain(anchor.iter().map(|anchor| &anchor.target)),
        )?;
        let committed_retirement = dropped_programs_retirement_work(request, programs, &retained)?;
        charge_abandoned_anchor(request, anchor.as_ref())?;
        let plans = plan_edits(request, programs, &affected, &document, closing)?;
        let programs_len = programs.len();
        let prepared = prepare_programs(
            request,
            programs,
            plans,
            &retained,
            retained_count,
            &document,
            admit,
        )?;
        let commit_work = change_commit_work(
            request,
            prepared.len(),
            committed_retirement,
            programs_len,
            closing,
            anchor.is_some(),
        )?;
        request.work(commit_work)?;
        let anchored_programs = anchored_program_count
            .map(|required| reserve_programs(request, required))
            .transpose()?;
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
        let response = answer_prepared(request, &prepared, anchor.as_ref(), next_current, prepare)?;
        request.try_publish()?;
        for edit in prepared {
            edit.commit();
        }
        if closing {
            let mut retained = retained.into_iter();
            programs.retain(|_| retained.next().expect("prepared membership"));
        }
        if let Some(anchor) = anchor {
            let reserved = anchored_programs.expect("anchor capacity was prepared");
            install_anchor(programs, reserved, anchor);
        }
        *current = next_current;
        buffer.commit();
        Ok(response)
    }

    fn plan_change(
        &self,
        request: &CompilerRequest,
        change: BufferChange<'_>,
    ) -> Result<ChangePlan, QueryError> {
        let file = change.file();
        let opening = matches!(change, BufferChange::Open { .. });
        let closing = matches!(change, BufferChange::Close { .. });
        let affected = self.affected_programs(request, file, closing)?;
        if !opening && !closing && affected.is_empty() {
            return Err(request_error(request, format_args!("`{file}` is not open")));
        }
        let needs_anchor = opening && self.needs_anchor(request, file, &affected)?;
        let retained = self.retained_programs(request, file, closing)?;
        let retained_count = count_retained(request, &retained)?;
        let next_current = if closing {
            retained_count.checked_sub(1)
        } else {
            self.current_after_change(request, &affected)?
        };
        let anchored_program_count = needs_anchor
            .then(|| anchored_program_count(request, self.programs.len()))
            .transpose()?;
        Ok(ChangePlan {
            closing,
            affected,
            anchored_program_count,
            retained,
            retained_count,
            next_current,
        })
    }

    fn affected_programs(
        &self,
        request: &CompilerRequest,
        file: &str,
        closing: bool,
    ) -> Result<Vec<usize>, CompilerError> {
        admit_scalar_collection_owner(request)?;
        let mut affected = Vec::new();
        let mut capacity = 0;
        for (index, program) in self.programs.iter().enumerate() {
            request.work(1)?;
            let anchored_by_closing =
                closing && target_is_document_with_request(request, &program.target, file)?;
            if !anchored_by_closing && program_affects_with_request(request, program, file)? {
                admit_scalar_owner(request)?;
                request.push_vec(&mut affected, &mut capacity, index)?;
            }
        }
        charge_collection_retirement_walk(request, affected.len())?;
        Ok(affected)
    }

    fn needs_anchor(
        &self,
        request: &CompilerRequest,
        file: &str,
        affected: &[usize],
    ) -> Result<bool, CompilerError> {
        if affected.is_empty() {
            return Ok(true);
        }
        for program in &self.programs {
            request.work(1)?;
            if target_is_document_with_request(request, &program.target, file)? {
                return Ok(false);
            }
        }
        for index in affected {
            request.work(1)?;
            if matches!(self.programs[*index].target, ProgramTarget::Project(_)) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Closing drops only the program the file anchors, never one that merely imports it.
    fn retained_programs(
        &self,
        request: &CompilerRequest,
        file: &str,
        closing: bool,
    ) -> Result<Vec<bool>, CompilerError> {
        admit_scalar_collection_owner(request)?;
        let mut retained = Vec::new();
        let mut capacity = 0;
        for program in &self.programs {
            request.work(1)?;
            let keep =
                !closing || !target_is_document_with_request(request, &program.target, file)?;
            admit_scalar_owner(request)?;
            request.push_vec(&mut retained, &mut capacity, keep)?;
        }
        charge_collection_retirement_walk(request, retained.len())?;
        Ok(retained)
    }

    fn current_after_change(
        &self,
        request: &CompilerRequest,
        affected: &[usize],
    ) -> Result<Option<usize>, CompilerError> {
        if affected.is_empty() {
            return Ok(Some(self.programs.len()));
        }
        if let Some(current) = self.current {
            for index in affected {
                request.work(1)?;
                if *index == current {
                    return Ok(self.current);
                }
            }
        }
        Ok(affected.last().copied())
    }

    #[cfg(test)]
    fn change_buffer(&mut self, change: BufferChange<'_>) -> Result<(), QueryError> {
        let request = CompilerRequest::new(wizc::compiler_control::CompilerProfile::default());
        let changed = self.change_buffer_prepared_with_request(&request, change, || Ok(()));
        super::publish_prepared_query(&request, changed)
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

pub(super) fn target_is_document_with_request(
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

fn anchored_program_count(
    request: &CompilerRequest,
    programs_len: usize,
) -> Result<usize, CompilerError> {
    checked_capacity(request, programs_len, 1)
}

fn buffer_retirement_work(request: &CompilerRequest) -> Result<u64, CompilerError> {
    request.work(3)?;
    Ok(3)
}

fn buffers_retirement_work(request: &CompilerRequest, count: usize) -> Result<u64, CompilerError> {
    request.work(1)?;
    let mut work = 1;
    for _ in 0..count {
        work = checked_sum(request, work, buffer_retirement_work(request)?)?;
    }
    Ok(work)
}

fn buffered_source<'buffers>(
    request: &CompilerRequest,
    buffers: &'buffers [(String, String)],
    file: &str,
) -> Result<Option<&'buffers str>, CompilerError> {
    for (open, source) in buffers {
        request.work(1)?;
        if wizc::project::same_file_with_request(request, open, file)? {
            return Ok(Some(source.as_str()));
        }
    }
    Ok(None)
}

fn load_anchor(
    request: &CompilerRequest,
    document: &EditedDocument<'_>,
) -> Result<OpenProgram, CompilerError> {
    let target_retirement = program_target_retirement_work(request)?;
    request.work(target_retirement)?;
    let target = if wizc::project::is_virtual_uri_with_request(request, document.file)? {
        ProgramTarget::Virtual(request.copy_text(document.file)?)
    } else {
        ProgramTarget::File(PathBuf::from(request.copy_text(document.file)?))
    };
    let session = target.load_confined(request, document.buffers, document.root)?;
    Ok(OpenProgram { target, session })
}

fn charge_abandoned_anchor(
    request: &CompilerRequest,
    anchor: Option<&OpenProgram>,
) -> Result<(), CompilerError> {
    let retirement = match anchor {
        Some(anchor) => open_program_after_target_retirement_work(request, &anchor.session)?,
        None => 0,
    };
    request.work(retirement)
}

fn plan_edits(
    request: &CompilerRequest,
    programs: &[OpenProgram],
    affected: &[usize],
    document: &EditedDocument<'_>,
    closing: bool,
) -> Result<Vec<(usize, bool)>, CompilerError> {
    admit_scalar_collection_owner(request)?;
    let mut plans = Vec::new();
    let mut capacity = 0;
    for &index in affected {
        request.work(1)?;
        let reload = edit_reloads(request, &programs[index], document, closing)?;
        admit_scalar_owner(request)?;
        request.push_vec(&mut plans, &mut capacity, (index, reload))?;
    }
    charge_collection_retirement_walk(request, plans.len())?;
    Ok(plans)
}

fn prepare_programs<'session>(
    request: &CompilerRequest,
    programs: &'session mut [OpenProgram],
    plans: Vec<(usize, bool)>,
    retained: &[bool],
    retained_count: usize,
    document: &EditedDocument<'_>,
    mut admit: impl FnMut(usize) -> Result<(), QueryError>,
) -> Result<Vec<PreparedProgram<'session>>, QueryError> {
    admit_scalar_collection_owner(request)?;
    let mut prepared = Vec::new();
    let mut capacity = 0;
    request.reserve_vec(&mut prepared, &mut capacity, retained_count)?;
    let mut plans = plans.into_iter().peekable();
    for (index, program) in programs.iter_mut().enumerate() {
        request.work(1)?;
        if let Some((_, reload)) = plans.next_if(|(next, _)| *next == index) {
            admit_scalar_owner(request)?;
            if let Err(error) = admit(index) {
                return Err(refuse_preparation(request, prepared.len(), error));
            }
            let Some(edit) = prepare_edit(request, program, reload, document)? else {
                let file = document.file;
                let error = request_error(request, format_args!("`{file}` is no longer open"));
                return Err(refuse_preparation(request, prepared.len(), error));
            };
            request.push_vec(
                &mut prepared,
                &mut capacity,
                PreparedProgram::Edited(Some(edit)),
            )?;
        } else if retained[index] {
            admit_scalar_owner(request)?;
            request.push_vec(
                &mut prepared,
                &mut capacity,
                PreparedProgram::Unchanged(&program.session),
            )?;
        }
    }
    charge_collection_retirement_walk(request, prepared.len())?;
    Ok(prepared)
}

fn change_commit_work(
    request: &CompilerRequest,
    prepared_len: usize,
    committed_retirement: u64,
    programs_len: usize,
    closing: bool,
    anchored: bool,
) -> Result<u64, CompilerError> {
    let moved = checked_sum(request, request_size(request, prepared_len)?, 2)?;
    let mut commit_work = checked_sum(request, moved, committed_retirement)?;
    if closing {
        commit_work = checked_sum(request, commit_work, request_size(request, programs_len)?)?;
    }
    if anchored {
        let anchor_commit_work = checked_sum(request, request_size(request, programs_len)?, 3)?;
        commit_work = checked_sum(request, commit_work, anchor_commit_work)?;
    }
    Ok(commit_work)
}

fn reserve_programs(
    request: &CompilerRequest,
    required: usize,
) -> Result<Vec<OpenProgram>, CompilerError> {
    let mut programs = Vec::new();
    let mut capacity = 0;
    request.reserve_vec(&mut programs, &mut capacity, required)?;
    Ok(programs)
}

fn answer_prepared<R>(
    request: &CompilerRequest,
    prepared: &[PreparedProgram<'_>],
    anchor: Option<&OpenProgram>,
    current: Option<usize>,
    prepare: impl FnOnce(WorkspaceView<'_>) -> Result<R, QueryError>,
) -> Result<R, QueryError> {
    let mut views = Vec::new();
    let mut capacity = 0;
    let required = checked_capacity(request, prepared.len(), usize::from(anchor.is_some()))?;
    request.reserve_vec(&mut views, &mut capacity, required)?;
    for program in prepared {
        request.push_vec(&mut views, &mut capacity, program.view())?;
    }
    if let Some(anchor) = anchor {
        request.push_vec(&mut views, &mut capacity, anchor.session.view())?;
    }
    prepare(WorkspaceView {
        programs: WorkspacePrograms::Prepared(&views),
        current,
    })
}

fn install_anchor(
    programs: &mut Vec<OpenProgram>,
    mut reserved: Vec<OpenProgram>,
    anchor: OpenProgram,
) {
    reserved.append(&mut std::mem::take(programs));
    reserved.push(anchor);
    *programs = reserved;
}

fn count_retained(request: &CompilerRequest, retained: &[bool]) -> Result<usize, CompilerError> {
    let mut count = 0usize;
    for keep in retained {
        request.work(1)?;
        count = checked_capacity(request, count, usize::from(*keep))?;
    }
    Ok(count)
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

fn edit_reloads(
    request: &CompilerRequest,
    program: &OpenProgram,
    document: &EditedDocument<'_>,
    closing: bool,
) -> Result<bool, CompilerError> {
    if closing
        || program
            .session
            .source_with_request(request, document.file)?
            .is_none()
    {
        return Ok(true);
    }
    if !matches!(program.target, ProgramTarget::File(_)) {
        return Ok(false);
    }
    let before = program
        .session
        .local_imports_with_request(request, document.file)?;
    let after = program.session.local_imports_after_edit_with_request(
        request,
        document.file,
        document.required_source(request)?,
    )?;
    Ok(!same_optional_texts_with_request(
        request,
        before.as_deref(),
        after.as_deref(),
    )?)
}

fn refuse_preparation(
    request: &CompilerRequest,
    prepared_len: usize,
    error: QueryError,
) -> QueryError {
    if request.poll().is_ok()
        && let Err(charge) = charge_collection_retirement_walk(request, prepared_len)
    {
        return charge.into();
    }
    error
}

fn prepare_edit<'session>(
    request: &CompilerRequest,
    program: &'session mut OpenProgram,
    reload: bool,
    document: &EditedDocument<'_>,
) -> Result<Option<PreparedSessionEdit<'session>>, CompilerError> {
    if reload {
        let next = program
            .target
            .load_confined(request, document.buffers, document.root)?;
        let edit = program
            .session
            .prepare_refresh_with_request(request, next)?;
        return Ok(Some(edit));
    }
    program.session.prepare_edit_with_request(
        request,
        document.file,
        document.required_source(request)?,
    )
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
            let package_file = std::path::Path::new(file)
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name == wizc::package::PACKAGE_FILE || name == wizc::package::LOCK_FILE
                });
            if package_file {
                return wizc::project::same_file_with_request(
                    request,
                    path_text_with_request(request, parent)?,
                    path_text_with_request(request, root)?,
                );
            }
            let Some(name) = parent.file_name().and_then(|name| name.to_str()) else {
                return Ok(false);
            };
            charge_lookup(request, name.len())?;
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
        _ => target_is_document_with_request(request, target, file),
    }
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
mod tests;
