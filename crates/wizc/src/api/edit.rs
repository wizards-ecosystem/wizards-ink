use std::sync::Arc;

use crate::check::Checked;
use crate::compiler_control::materialize::{Budget, text_eq};
use crate::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use crate::db::{ModuleFile, Program};
use crate::project::{self, ModuleData};

use super::{ProgramView, RetainedInputUsage, Session};

#[derive(Debug)]
enum Change {
    Unchanged,
    Edited(Box<Edited>),
    Refreshed(Box<Session>),
}

#[derive(Debug)]
struct Edited {
    index: usize,
    module_file: ModuleFile,
    modules: Vec<ModuleData>,
    checked: Arc<Checked>,
    revision: u64,
    indices: super::positions::ProgramIndices,
}

/// A checked edit that publishes only when committed. Dropping it preserves the
/// published session; the version it staged and its query work remain the
/// session's spare, available for reuse.
#[must_use]
#[derive(Debug)]
pub struct PreparedSessionEdit<'session> {
    session: &'session mut Session,
    change: Change,
}

impl PreparedSessionEdit<'_> {
    pub fn view(&self) -> ProgramView<'_> {
        match &self.change {
            Change::Unchanged => self.session.view(),
            Change::Edited(edited) => {
                ProgramView::indexed(&edited.modules, &edited.checked, &edited.indices)
            }
            Change::Refreshed(next) => next.view(),
        }
    }

    pub fn commit(self) {
        match self.change {
            Change::Unchanged => {}
            Change::Edited(edited) => {
                let Edited {
                    index,
                    module_file,
                    modules,
                    checked,
                    revision,
                    indices,
                } = *edited;
                self.session.module_files[index] = module_file;
                self.session.versions.publish();
                self.session.modules = modules;
                self.session.checked = checked;
                self.session.revisions[index] = revision;
                self.session.indices = indices;
            }
            Change::Refreshed(next) => *self.session = *next,
        }
    }

    #[doc(hidden)]
    pub fn retained_input_usage_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<RetainedInputUsage, CompilerError> {
        match &self.change {
            Change::Unchanged | Change::Edited(_) => {
                self.session.retained_input_usage_with_request(request)
            }
            Change::Refreshed(next) => {
                let current = self.session.retained_input_usage_with_request(request)?;
                let next = next.retained_input_usage_with_request(request)?;
                Ok(RetainedInputUsage {
                    module_occurrences: current.module_occurrences.max(next.module_occurrences),
                    text_bytes: current.text_bytes.max(next.text_bytes),
                })
            }
        }
    }

    /// Abandons a service-owned candidate without retaining it as a cache.
    #[doc(hidden)]
    pub fn discard(self) {
        let Self { session, change } = self;
        if matches!(change, Change::Edited(_)) {
            session.versions.discard_spare();
        }
    }
}

impl Session {
    #[doc(hidden)]
    pub fn retained_input_usage_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<RetainedInputUsage, CompilerError> {
        request.poll()?;
        let mut usage = retained_input_usage(request, &self.modules)?;
        if let Some(spare) = self.versions.spare(request.control())? {
            add_retained_input_usage(request, &mut usage, &spare.modules)?;
        }
        request.poll()?;
        Ok(usage)
    }

    /// Measures this session's structural retirement. The walk is charged as
    /// it runs; a caller that will drop the session also charges the result.
    #[doc(hidden)]
    pub fn retirement_work_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<u64, CompilerError> {
        request.poll()?;
        let work = session_retirement_work(request, self)?;
        request.poll()?;
        Ok(work)
    }

    #[doc(hidden)]
    pub fn into_modules_with_request(
        self,
        request: &CompilerRequest,
    ) -> Result<(Vec<ModuleData>, usize), CompilerError> {
        request.poll()?;
        let retirement = session_without_modules_retirement_work(request, &self)?;
        request.work(retirement)?;
        let Self {
            modules,
            checked,
            entry,
            db,
            module_files,
            indices,
            versions,
            revisions,
            complete_project,
            role,
        } = self;
        drop((
            checked,
            db,
            module_files,
            indices,
            versions,
            revisions,
            complete_project,
            role,
        ));
        request.poll()?;
        Ok((modules, entry))
    }

    /// Checks a candidate without publishing its source, tables, or revision.
    pub fn prepare_edit(
        &mut self,
        file: &str,
        source: String,
    ) -> Result<Option<PreparedSessionEdit<'_>>, CompilerError> {
        let request = CompilerRequest::new(CompilerProfile::default());
        let prepared = self.prepare_edit_with_request(&request, file, &source)?;
        request.try_publish()?;
        Ok(prepared)
    }

    /// Builds the candidate from new records: the edited module's version and
    /// a program over it and the other active modules, which the request's
    /// root owns until the session's spare root adopts the checked version.
    pub fn prepare_edit_with_request(
        &mut self,
        request: &CompilerRequest,
        file: &str,
        source: &str,
    ) -> Result<Option<PreparedSessionEdit<'_>>, CompilerError> {
        #[cfg(feature = "stack-profile")]
        crate::stack_profile::sample("query.edit");
        request.poll()?;
        self.indices
            .validate_snapshot(request.control(), &self.modules, &self.checked)?;
        let Some(index) = self.index_of_with_request(request, file)? else {
            return Ok(None);
        };
        let control = request.control();
        request.work(3)?;
        let published = self
            .modules
            .get(index)
            .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
        request.admit_source(&published.path, source)?;
        request.work(1)?;
        if text_eq(control, &published.source, source)? {
            request.work(1)?;
            return Ok(Some(PreparedSessionEdit {
                session: self,
                change: Change::Unchanged,
            }));
        }
        request.work(1)?;
        let db = self.db.database();
        let module_file = ModuleFile::new(request, db, &published.path, source, &published.name)?;
        request.work(1)?;
        let mut files = Vec::new();
        let mut capacity = 0;
        request.reserve_vec(&mut files, &mut capacity, self.module_files.len())?;
        for (candidate, &active) in self.module_files.iter().enumerate() {
            control.charge_work(1)?;
            let file = if candidate == index {
                module_file
            } else {
                active
            };
            request.push_vec(&mut files, &mut capacity, file)?;
        }
        request.work(1)?;
        let program = Program::new(request, db, &files, self.entry)?;
        request.work(1)?;
        let previous = self.versions.published(control)?;
        let (pair, version) =
            request.checked_program_reusing_in(db, program, &self.role, Some(&previous))?;
        request.work(1)?;
        let modules = project::copy_modules(request, &pair.modules)?;
        control.charge_work(1)?;
        control.charge_storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
        let checked = Arc::clone(&pair.checked);
        request.work(1)?;
        let revision = self
            .revisions
            .get(index)
            .copied()
            .ok_or_else(|| request.fail(CompilerError::Invalidated))?
            .checked_add(1)
            .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
        request.nodes(1)?;
        request.work(1)?;
        let indices = super::positions::module_indices(
            request.control(),
            &modules,
            &self.indices.values,
            &checked,
        )?;
        self.indices.prepare_retirement(control)?;
        indices.prepare_retirement(control)?;
        let publication = edited_publication_work(request, self, &modules)?;
        request.work(publication)?;
        self.versions.stage(control, db, version)?;
        Ok(Some(PreparedSessionEdit {
            session: self,
            change: Change::Edited(Box::new(Edited {
                index,
                module_file,
                modules,
                checked,
                revision,
                indices,
            })),
        }))
    }

    /// Prepares a rebuilt graph while retaining the published revision history.
    pub fn prepare_refresh(
        &mut self,
        next: Self,
    ) -> Result<PreparedSessionEdit<'_>, CompilerError> {
        let request = CompilerRequest::new(CompilerProfile::default());
        let prepared = self.prepare_refresh_with_request(&request, next)?;
        request.try_publish()?;
        Ok(prepared)
    }

    pub fn prepare_refresh_with_request(
        &mut self,
        request: &CompilerRequest,
        mut next: Self,
    ) -> Result<PreparedSessionEdit<'_>, CompilerError> {
        request.poll()?;
        request.work(3)?;
        next.db.with_database(|db| {
            let program = Program::new(request, db, &next.module_files, next.entry)?;
            request.check_program_in(db, program, &next.role)
        })?;
        let mut revisions = Vec::new();
        let mut revisions_capacity = 0;
        request.reserve_vec(&mut revisions, &mut revisions_capacity, next.modules.len())?;
        for module in &next.modules {
            request.work(1)?;
            let mut revision = 0;
            for (index, old) in self.modules.iter().enumerate() {
                request.work(1)?;
                if !project::same_file_with_request(request, &old.path, &module.path)? {
                    continue;
                }
                request.work(1)?;
                let previous = self
                    .revisions
                    .get(index)
                    .copied()
                    .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
                let changed = u64::from(!text_eq(request.control(), &old.source, &module.source)?);
                revision = previous
                    .checked_add(changed)
                    .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
                break;
            }
            request.push_vec(&mut revisions, &mut revisions_capacity, revision)?;
        }
        let revisions_retirement = scalar_vec_retirement_work(request, &next.revisions)?;
        request.work(add_work(request, revisions_retirement, 1)?)?;
        next.revisions = revisions;
        request.nodes(1)?;
        request.work(1)?;
        let publication = refreshed_publication_work(request, self, &next)?;
        request.work(publication)?;
        request.poll()?;
        Ok(PreparedSessionEdit {
            session: self,
            change: Change::Refreshed(Box::new(next)),
        })
    }
}

fn retained_input_usage(
    request: &CompilerRequest,
    modules: &[ModuleData],
) -> Result<RetainedInputUsage, CompilerError> {
    let mut usage = RetainedInputUsage::default();
    add_retained_input_usage(request, &mut usage, modules)?;
    Ok(usage)
}

fn add_retained_input_usage(
    request: &CompilerRequest,
    usage: &mut RetainedInputUsage,
    modules: &[ModuleData],
) -> Result<(), CompilerError> {
    for module in modules {
        request.work(1)?;
        usage.module_occurrences = usage
            .module_occurrences
            .checked_add(1)
            .ok_or_else(|| request.fail(CompilerError::AllocationFailed))?;
        for text in [&module.name, &module.path, &module.source] {
            request.work(1)?;
            let bytes = u64::try_from(text.len())
                .map_err(|_| request.fail(CompilerError::AllocationFailed))?;
            usage.text_bytes = usage
                .text_bytes
                .checked_add(bytes)
                .ok_or_else(|| request.fail(CompilerError::AllocationFailed))?;
        }
    }
    Ok(())
}

fn session_retirement_work(
    request: &CompilerRequest,
    session: &Session,
) -> Result<u64, CompilerError> {
    session.indices.prepare_retirement(request.control())?;
    request.work(1)?;
    let mut work = 1;
    work = add_work(
        request,
        work,
        module_vec_retirement_work(request, &session.modules)?,
    )?;
    work = add_work(request, work, scalar_retirement_work(request)?)?;
    work = add_work(request, work, scalar_retirement_work(request)?)?;
    work = add_work(
        request,
        work,
        scalar_vec_retirement_work(request, &session.module_files)?,
    )?;
    work = add_work(
        request,
        work,
        active_and_spare_retirement_work(request, session.versions.has_spare())?,
    )?;
    work = add_work(
        request,
        work,
        scalar_vec_retirement_work(request, &session.revisions)?,
    )?;
    work = add_work(request, work, scalar_retirement_work(request)?)?;
    add_work(request, work, role_retirement_work(request)?)
}

fn session_without_modules_retirement_work(
    request: &CompilerRequest,
    session: &Session,
) -> Result<u64, CompilerError> {
    session.indices.prepare_retirement(request.control())?;
    request.work(1)?;
    let mut work = 1;
    work = add_work(request, work, scalar_retirement_work(request)?)?;
    work = add_work(request, work, scalar_retirement_work(request)?)?;
    work = add_work(
        request,
        work,
        scalar_vec_retirement_work(request, &session.module_files)?,
    )?;
    work = add_work(
        request,
        work,
        active_and_spare_retirement_work(request, session.versions.has_spare())?,
    )?;
    work = add_work(
        request,
        work,
        scalar_vec_retirement_work(request, &session.revisions)?,
    )?;
    work = add_work(request, work, scalar_retirement_work(request)?)?;
    add_work(request, work, role_retirement_work(request)?)
}

/// What publishing an edit retires, or what dropping the candidate does,
/// whichever is more: a commit replaces one module input, the modules, the
/// checked tables and a revision; a dropped candidate retires its index, its
/// module input, its checked tables, its revision and its modules.
fn edited_publication_work(
    request: &CompilerRequest,
    session: &Session,
    candidate_modules: &[ModuleData],
) -> Result<u64, CompilerError> {
    let mut committed = 8;
    committed = add_work(request, committed, scalar_retirement_work(request)?)?;
    committed = add_work(
        request,
        committed,
        module_vec_retirement_work(request, &session.modules)?,
    )?;
    committed = add_work(request, committed, scalar_retirement_work(request)?)?;
    committed = add_work(request, committed, scalar_retirement_work(request)?)?;

    request.work(1)?;
    let mut abandoned = 2;
    for _ in 0..4 {
        abandoned = add_work(request, abandoned, scalar_retirement_work(request)?)?;
    }
    abandoned = add_work(
        request,
        abandoned,
        module_vec_retirement_work(request, candidate_modules)?,
    )?;
    Ok(committed.max(abandoned))
}

fn scalar_vec_retirement_work<T>(
    request: &CompilerRequest,
    values: &[T],
) -> Result<u64, CompilerError> {
    request.work(1)?;
    let mut work = 1;
    for _ in values {
        work = add_work(request, work, scalar_retirement_work(request)?)?;
    }
    Ok(work)
}

fn add_work(request: &CompilerRequest, left: u64, right: u64) -> Result<u64, CompilerError> {
    left.checked_add(right)
        .ok_or_else(|| request.control().overflow_error())
}

fn refreshed_publication_work(
    request: &CompilerRequest,
    session: &Session,
    candidate: &Session,
) -> Result<u64, CompilerError> {
    let retired = add_work(request, session.retirement_work_with_request(request)?, 2)?;
    let abandoned = add_work(request, candidate.retirement_work_with_request(request)?, 2)?;
    Ok(retired.max(abandoned))
}

fn module_vec_retirement_work(
    request: &CompilerRequest,
    modules: &[ModuleData],
) -> Result<u64, CompilerError> {
    request.work(1)?;
    let mut work = 1;
    for module in modules {
        work = add_work(request, work, module_retirement_work(request, module)?)?;
    }
    Ok(work)
}

fn scalar_retirement_work(request: &CompilerRequest) -> Result<u64, CompilerError> {
    request.work(1)?;
    Ok(1)
}

/// An active owner and an optional spare one, each one scalar.
fn active_and_spare_retirement_work(
    request: &CompilerRequest,
    spare_present: bool,
) -> Result<u64, CompilerError> {
    request.work(1)?;
    let active = scalar_retirement_work(request)?;
    let spare = option_handle_retirement_work(request, spare_present)?;
    add_work(request, add_work(request, 1, active)?, spare)
}

fn role_retirement_work(request: &CompilerRequest) -> Result<u64, CompilerError> {
    request.work(3)?;
    Ok(3)
}

fn module_retirement_work(
    request: &CompilerRequest,
    _module: &ModuleData,
) -> Result<u64, CompilerError> {
    request.work(9)?;
    Ok(9)
}

fn option_handle_retirement_work(
    request: &CompilerRequest,
    present: bool,
) -> Result<u64, CompilerError> {
    request.work(1)?;
    if present {
        add_work(request, 1, scalar_retirement_work(request)?)
    } else {
        Ok(1)
    }
}

#[cfg(test)]
mod tests;
