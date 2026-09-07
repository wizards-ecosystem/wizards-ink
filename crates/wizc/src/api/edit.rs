use std::sync::Arc;

use salsa::Setter;

use super::{ProgramView, Session};
use crate::check::Checked;
use crate::compiler_control::materialize::text_eq;
use crate::compiler_control::{
    CompilerError, CompilerProfile, CompilerRequest, LOGICAL_NODE_BYTES,
};
use crate::project::{self, ModuleData};
use crate::{ModuleFile, Program, SourceFile};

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
                self.session.modules = modules;
                self.session.checked = checked;
                self.session.revisions[index] = revision;
            }
            Change::Refreshed(next) => *self.session = *next,
        }
    }
}

impl Session {
    /// Checks a candidate without publishing its source, tables, or revision.
    pub fn prepare_edit(
        &mut self,
        file: &str,
        source: String,
    ) -> Result<Option<PreparedSessionEdit<'_>>, CompilerError> {
        let request = CompilerRequest::new(CompilerProfile::default());
        let prepared = self.prepare_edit_with_request(&request, file, source)?;
        request.try_publish()?;
        Ok(prepared)
    }

    pub fn prepare_edit_with_request(
        &mut self,
        request: &CompilerRequest,
        file: &str,
        source: String,
    ) -> Result<Option<PreparedSessionEdit<'_>>, CompilerError> {
        #[cfg(feature = "stack-profile")]
        crate::stack_profile::sample("query.edit");
        request.poll()?;
        let Some(index) = self.index_of(file) else {
            return Ok(None);
        };
        let control = request.control();
        let active = self.module_files[index].active;
        let path = active.source(&self.db).path(&self.db);
        request.admit_source(path, &source)?;
        if text_eq(control, &self.modules[index].source, &source)? {
            return Ok(Some(PreparedSessionEdit {
                session: self,
                change: Change::Unchanged,
            }));
        }
        request.admit_module(path, &source, active.name(&self.db), false)?;
        let module_file = match self.module_files[index].spare {
            Some(module_file) => {
                let source_file = module_file.source(&self.db);
                if !text_eq(control, source_file.text(&self.db), &source)? {
                    control.charge_work(1)?;
                    source_file.set_text(&mut self.db).to(source);
                }
                module_file
            }
            None => {
                let path = request.copy_text(path)?;
                let name = request.copy_text(active.name(&self.db))?;
                control.charge_storage(2 * LOGICAL_NODE_BYTES)?;
                control.charge_work(2)?;
                let source_file = SourceFile::new(&self.db, path, source);
                let module_file = ModuleFile::new(&self.db, source_file, name);
                self.module_files[index].spare = Some(module_file);
                module_file
            }
        };
        let mut files = Vec::new();
        let mut capacity = 0;
        request.reserve_vec(&mut files, &mut capacity, self.module_files.len())?;
        for slots in &self.module_files {
            control.charge_work(1)?;
            files.push(slots.active);
        }
        control.charge_work(1)?;
        files[index] = module_file;
        let program = match self.program.spare {
            Some(program) => {
                if !same_files(request, program.files(&self.db), &files)? {
                    control.charge_work(1)?;
                    program.set_files(&mut self.db).to(files);
                }
                program
            }
            None => {
                control.charge_storage(LOGICAL_NODE_BYTES)?;
                control.charge_work(1)?;
                let program = Program::new(&self.db, files, self.program.active.entry(&self.db));
                self.program.spare = Some(program);
                program
            }
        };
        let pair = request.checked_program_in(&self.db, program, &self.role)?;
        let modules = project::copy_modules(control, &pair.modules)?;
        control.charge_work(1)?;
        control.charge_storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
        let checked = Arc::clone(&pair.checked);
        let revision = self.revisions[index].saturating_add(1);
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
        request.check_program_in(&next.db, next.program.active, &next.role)?;
        next.revisions = next
            .modules
            .iter()
            .map(|module| {
                self.modules
                    .iter()
                    .position(|old| project::same_file(&old.path, &module.path))
                    .map(|index| {
                        self.revisions[index]
                            .saturating_add(u64::from(self.modules[index].source != module.source))
                    })
                    .unwrap_or(0)
            })
            .collect();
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
    Ok(true)
}

#[cfg(test)]
mod tests;
