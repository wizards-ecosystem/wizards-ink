use std::sync::Arc;

use salsa::Setter;

use super::{ProgramView, Session};
use crate::check::Checked;
use crate::compiler_control::materialize::{Budget, text_eq};
use crate::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use crate::db::{ModuleFile, Program};
use crate::project::{self, ModuleData};

pub(super) struct InputSlots<T> {
    active: T,
    spare: Option<T>,
}

impl<T> InputSlots<T> {
    pub(super) fn new(active: T) -> Self {
        Self {
            active,
            spare: None,
        }
    }

    pub(super) fn has_spare(&self) -> bool {
        self.spare.is_some()
    }

    fn publish(&mut self, next: T) {
        self.spare = Some(std::mem::replace(&mut self.active, next));
    }
}

enum Change {
    Unchanged,
    Edited(Box<Edited>),
    Refreshed(Box<Session>),
}

struct Edited {
    index: usize,
    module_file: ModuleFile,
    program: Program,
    modules: Vec<ModuleData>,
    checked: Arc<Checked>,
    revision: u64,
}

/// A checked edit that publishes only when committed. Dropping it preserves the
/// published session; its spare inputs and query work remain available for reuse.
#[must_use]
pub struct PreparedSessionEdit<'session> {
    session: &'session mut Session,
    change: Change,
}

impl PreparedSessionEdit<'_> {
    pub fn view(&self) -> ProgramView<'_> {
        match &self.change {
            Change::Unchanged => self.session.view(),
            Change::Edited(edited) => ProgramView::new(&edited.modules, &edited.checked),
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
                    program,
                    modules,
                    checked,
                    revision,
                } = *edited;
                self.session.module_files[index].publish(module_file);
                self.session.program.publish(program);
                self.session.versions.publish();
                self.session.modules = modules;
                self.session.checked = checked;
                self.session.revisions[index] = revision;
            }
            Change::Refreshed(next) => *self.session = *next,
        }
    }
}

impl Session {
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
        let Session {
            modules,
            checked,
            entry,
            db,
            program,
            module_files,
            versions,
            revisions,
            complete_project,
            role,
        } = self;
        drop((
            checked,
            db,
            program,
            module_files,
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

    pub fn prepare_edit_with_request(
        &mut self,
        request: &CompilerRequest,
        file: &str,
        source: &str,
    ) -> Result<Option<PreparedSessionEdit<'_>>, CompilerError> {
        #[cfg(feature = "stack-profile")]
        crate::stack_profile::sample("query.edit");
        request.poll()?;
        let Some(index) = self.index_of_with_request(request, file)? else {
            return Ok(None);
        };
        let control = request.control();
        request.work(3)?;
        let slots = self
            .module_files
            .get(index)
            .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
        let active = slots.active;
        let spare = slots.spare;
        request.work(1)?;
        let active_source = self.db.with_database(|db| active.source(db));
        request.work(1)?;
        let path = self.db.with_database(|db| active_source.path(db));
        request.admit_source(path, source)?;
        request.work(1)?;
        let published = self
            .modules
            .get(index)
            .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
        if text_eq(control, &published.source, source)? {
            request.work(1)?;
            return Ok(Some(PreparedSessionEdit {
                session: self,
                change: Change::Unchanged,
            }));
        }
        request.work(1)?;
        let name = self.db.with_database(|db| active.name(db));
        request.admit_module(path, source, name, false)?;
        let module_file = match spare {
            Some(module_file) => {
                request.work(1)?;
                let source_file = self.db.with_database(|db| module_file.source(db));
                request.work(1)?;
                let previous = self.db.with_database(|db| source_file.text(db));
                if !text_eq(control, previous, source)? {
                    let retirement = scalar_retirement_work(request)?;
                    request.work(add_work(request, retirement, 1)?)?;
                    let source = request.copy_text(source)?;
                    self.db
                        .with_database_mut(|db| source_file.set_text(db).to(source));
                }
                module_file
            }
            None => {
                let retirement = option_handle_retirement_work(request, false)?;
                request.work(add_work(request, retirement, 1)?)?;
                request.work(1)?;
                let source = request.copy_text(source)?;
                let module_file = self.db.with_database(|db| {
                    project::module_input(request, db, name, path, source, false)
                })?;
                self.module_files
                    .get_mut(index)
                    .ok_or_else(|| request.fail(CompilerError::Invalidated))?
                    .spare = Some(module_file);
                module_file
            }
        };
        request.work(1)?;
        let mut files = Vec::new();
        let mut capacity = 0;
        request.reserve_vec(&mut files, &mut capacity, self.module_files.len())?;
        for (candidate, slots) in self.module_files.iter().enumerate() {
            control.charge_work(1)?;
            let file = if candidate == index {
                module_file
            } else {
                slots.active
            };
            request.push_vec(&mut files, &mut capacity, file)?;
        }
        request.work(1)?;
        let program_spare = self.program.spare;
        let program = match program_spare {
            Some(program) => {
                request.work(1)?;
                let previous = self.db.with_database(|db| program.files(db));
                if !same_files(request, previous, &files)? {
                    let retirement = scalar_vec_retirement_work(request, previous)?;
                    let publication = add_work(request, retirement, 1)?;
                    request.work(publication)?;
                    self.db
                        .with_database_mut(|db| program.set_files(db).to(files));
                } else {
                    let retirement = scalar_vec_retirement_work(request, &files)?;
                    request.work(retirement)?;
                }
                program
            }
            None => {
                control.charge_work(1)?;
                request.work(2)?;
                let entry = self.db.with_database(|db| self.program.active.entry(db));
                let program = self
                    .db
                    .with_database(|db| Program::new(request, db, files, entry))?;
                let retirement = option_handle_retirement_work(request, false)?;
                request.work(add_work(request, retirement, 1)?)?;
                self.program.spare = Some(program);
                program
            }
        };
        request.work(1)?;
        let (pair, version) = self
            .db
            .with_database(|db| request.checked_program_in(db, program, &self.role))?;
        self.db
            .with_database(|db| self.versions.stage(control, db, version))?;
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
        let publication = edited_publication_work(request, self, index, &modules)?;
        request.work(publication)?;
        Ok(Some(PreparedSessionEdit {
            session: self,
            change: Change::Edited(Box::new(Edited {
                index,
                module_file,
                program,
                modules,
                checked,
                revision,
            })),
        }))
    }

    /// Prepares a rebuilt graph while retaining the published revision history.
    pub fn prepare_refresh(
        &mut self,
        next: Session,
    ) -> Result<PreparedSessionEdit<'_>, CompilerError> {
        let request = CompilerRequest::new(CompilerProfile::default());
        let prepared = self.prepare_refresh_with_request(&request, next)?;
        request.try_publish()?;
        Ok(prepared)
    }

    pub fn prepare_refresh_with_request(
        &mut self,
        request: &CompilerRequest,
        mut next: Session,
    ) -> Result<PreparedSessionEdit<'_>, CompilerError> {
        request.poll()?;
        request.work(3)?;
        let next_program = next.program.active;
        next.db
            .with_database(|db| request.check_program_in(db, next_program, &next.role))?;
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

fn same_files(
    request: &CompilerRequest,
    left: &[ModuleFile],
    right: &[ModuleFile],
) -> Result<bool, CompilerError> {
    request.control().charge_work(1)?;
    if left.len() != right.len() {
        return Ok(false);
    }
    for (left, right) in left.iter().zip(right) {
        request.control().charge_work(1)?;
        if left != right {
            return Ok(false);
        }
    }
    request.poll()?;
    Ok(true)
}

fn add_work(request: &CompilerRequest, left: u64, right: u64) -> Result<u64, CompilerError> {
    left.checked_add(right)
        .ok_or_else(|| request.control().overflow_error())
}

fn scalar_retirement_work(request: &CompilerRequest) -> Result<u64, CompilerError> {
    request.work(1)?;
    Ok(1)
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

fn module_retirement_work(
    request: &CompilerRequest,
    _module: &ModuleData,
) -> Result<u64, CompilerError> {
    request.work(9)?;
    Ok(9)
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

fn input_slots_retirement_work<T>(
    request: &CompilerRequest,
    slots: &InputSlots<T>,
) -> Result<u64, CompilerError> {
    active_and_spare_retirement_work(request, slots.spare.is_some())
}

/// An active owner and an optional spare one, each one scalar.
fn active_and_spare_retirement_work(
    request: &CompilerRequest,
    has_spare: bool,
) -> Result<u64, CompilerError> {
    request.work(1)?;
    let active = scalar_retirement_work(request)?;
    let spare = option_handle_retirement_work(request, has_spare)?;
    add_work(request, add_work(request, 1, active)?, spare)
}

fn input_slots_vec_retirement_work<T>(
    request: &CompilerRequest,
    slots: &[InputSlots<T>],
) -> Result<u64, CompilerError> {
    request.work(1)?;
    let mut work = 1;
    for slot in slots {
        work = add_work(request, work, input_slots_retirement_work(request, slot)?)?;
    }
    Ok(work)
}

fn role_retirement_work(request: &CompilerRequest) -> Result<u64, CompilerError> {
    request.work(3)?;
    Ok(3)
}

fn session_retirement_work(
    request: &CompilerRequest,
    session: &Session,
) -> Result<u64, CompilerError> {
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
        input_slots_retirement_work(request, &session.program)?,
    )?;
    work = add_work(
        request,
        work,
        input_slots_vec_retirement_work(request, &session.module_files)?,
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
    request.work(1)?;
    let mut work = 1;
    work = add_work(request, work, scalar_retirement_work(request)?)?;
    work = add_work(request, work, scalar_retirement_work(request)?)?;
    work = add_work(
        request,
        work,
        input_slots_retirement_work(request, &session.program)?,
    )?;
    work = add_work(
        request,
        work,
        input_slots_vec_retirement_work(request, &session.module_files)?,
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

fn edited_publication_work(
    request: &CompilerRequest,
    session: &Session,
    index: usize,
    candidate_modules: &[ModuleData],
) -> Result<u64, CompilerError> {
    let slots = session
        .module_files
        .get(index)
        .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
    let mut committed = 8;
    committed = add_work(
        request,
        committed,
        option_handle_retirement_work(request, slots.spare.is_some())?,
    )?;
    committed = add_work(
        request,
        committed,
        option_handle_retirement_work(request, session.program.spare.is_some())?,
    )?;
    committed = add_work(
        request,
        committed,
        module_vec_retirement_work(request, &session.modules)?,
    )?;
    committed = add_work(request, committed, scalar_retirement_work(request)?)?;
    committed = add_work(request, committed, scalar_retirement_work(request)?)?;
    committed = add_work(request, committed, scalar_retirement_work(request)?)?;

    request.work(1)?;
    let mut abandoned = 2;
    for _ in 0..5 {
        abandoned = add_work(request, abandoned, scalar_retirement_work(request)?)?;
    }
    abandoned = add_work(
        request,
        abandoned,
        module_vec_retirement_work(request, candidate_modules)?,
    )?;
    Ok(committed.max(abandoned))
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

#[cfg(test)]
mod tests;
