use std::sync::Arc;

use salsa::Setter;

use super::Session;
use crate::check::Checked;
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

    fn publish(&mut self, next: T) {
        self.spare = Some(std::mem::replace(&mut self.active, next));
    }
}

enum Change {
    Unchanged,
    Edited {
        index: usize,
        module_file: ModuleFile,
        program: Program,
        module: ModuleData,
        checked: Arc<Checked>,
        revision: u64,
    },
    Refreshed(Session),
}

/// A checked edit that publishes only when committed. Dropping it preserves the
/// published session; its spare inputs and query work remain available for reuse.
#[must_use]
pub struct PreparedSessionEdit<'session> {
    session: &'session mut Session,
    change: Change,
}

impl PreparedSessionEdit<'_> {
    pub fn commit(self) {
        match self.change {
            Change::Unchanged => {}
            Change::Edited {
                index,
                module_file,
                program,
                module,
                checked,
                revision,
            } => {
                self.session.module_files[index].publish(module_file);
                self.session.program.publish(program);
                self.session.modules[index] = module;
                self.session.checked = checked;
                self.session.revisions[index] = revision;
            }
            Change::Refreshed(next) => *self.session = next,
        }
    }
}

impl Session {
    /// Checks a candidate without publishing its source, tables, or revision.
    pub fn prepare_edit(&mut self, file: &str, source: String) -> Option<PreparedSessionEdit<'_>> {
        #[cfg(feature = "stack-profile")]
        crate::stack_profile::sample("query.edit");
        let index = self.index_of(file)?;
        if self.modules[index].source == source {
            return Some(PreparedSessionEdit {
                session: self,
                change: Change::Unchanged,
            });
        }
        let module_file = match self.module_files[index].spare {
            Some(module_file) => {
                let source_file = module_file.source(&self.db);
                if source_file.text(&self.db) != &source {
                    source_file.set_text(&mut self.db).to(source);
                }
                module_file
            }
            None => {
                let active = self.module_files[index].active;
                let source_file = SourceFile::new(
                    &self.db,
                    active.source(&self.db).path(&self.db).clone(),
                    source,
                );
                let module_file = ModuleFile::new(
                    &self.db,
                    source_file,
                    active.name(&self.db).clone(),
                    active.is_prelude(&self.db),
                );
                self.module_files[index].spare = Some(module_file);
                module_file
            }
        };
        let module = (*crate::analyze(&self.db, module_file)).clone();
        let mut files: Vec<_> = self.module_files.iter().map(|slots| slots.active).collect();
        files[index] = module_file;
        let program = match self.program.spare {
            Some(program) => {
                if program.files(&self.db) != &files {
                    program.set_files(&mut self.db).to(files);
                }
                program
            }
            None => {
                let program = Program::new(&self.db, files, self.program.active.entry(&self.db));
                self.program.spare = Some(program);
                program
            }
        };
        let checked = crate::check_program(&self.db, program);
        let revision = self.revisions[index].saturating_add(1);
        Some(PreparedSessionEdit {
            session: self,
            change: Change::Edited {
                index,
                module_file,
                program,
                module,
                checked,
                revision,
            },
        })
    }

    /// Prepares a rebuilt graph while retaining the published revision history.
    pub fn prepare_refresh(&mut self, mut next: Session) -> PreparedSessionEdit<'_> {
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
        PreparedSessionEdit {
            session: self,
            change: Change::Refreshed(next),
        }
    }
}

#[cfg(test)]
mod tests;
