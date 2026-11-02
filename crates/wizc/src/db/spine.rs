//! Program versions: the check cell each one carries, and the roots under
//! which a long-lived session keeps one active and at most one spare version.

use std::sync::Arc;
use std::sync::atomic::Ordering;

#[cfg(test)]
use crate::check::ReadyChecked;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::u64_len;
use crate::compiler_control::{CompilerControl, CompilerError, CompilerUsage};
#[cfg(test)]
use crate::project::ModuleData;

use super::Db;
use super::accounting::{ArenaStore, ProgramHandle};
use super::check_output::{CheckOutput, CheckedProgramProducer, ResultHandleProducer};
use super::operation;
use super::queries::CheckedProgram;
use super::root::{Owned, ScopedRoot};

/// Admitted before a check's work: its record's revalidation; the producer prepays the shells.
const CHECK_PUBLICATION_WORK: u64 = 1;

/// A checked program version, named only within the database that checked it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct ProgramVersion(pub(super) ProgramHandle);

/// A session's roots: active owns the published version, spare a prepared or displaced one.
#[derive(Debug)]
pub(crate) struct Versions {
    active: ScopedRoot,
    spare: Option<ScopedRoot>,
}

impl Versions {
    pub(crate) fn published(
        &self,
        budget: &dyn Budget,
    ) -> Result<Arc<CheckedProgram>, CompilerError> {
        published_by(budget, &self.active)
    }

    pub(crate) fn spare(
        &self,
        budget: &dyn Budget,
    ) -> Result<Option<Arc<CheckedProgram>>, CompilerError> {
        self.spare
            .as_ref()
            .map(|spare| published_by(budget, spare))
            .transpose()
    }

    pub(crate) fn new(
        budget: &dyn Budget,
        db: &dyn Db,
        active: ProgramVersion,
    ) -> Result<Self, CompilerError> {
        Ok(Self {
            active: own(budget, db.arena_store(), active)?,
            spare: None,
        })
    }

    /// Replaces the unpublished spare; the old goes once `candidate` is owned, so a refusal keeps both.
    pub(crate) fn stage(
        &mut self,
        budget: &dyn Budget,
        db: &dyn Db,
        candidate: ProgramVersion,
    ) -> Result<(), CompilerError> {
        if let Some(spare) = &self.spare {
            let handle = ResultHandleProducer::prepare(budget)?;
            if let Some(published) = spare.store().published_root_check(budget, spare.root())? {
                let published = handle.create(&published);
                if let Some(inference) = &published.inference {
                    inference.prepare_retirement(budget)?;
                }
            }
        }
        self.spare = Some(own(budget, db.arena_store(), candidate)?);
        Ok(())
    }

    /// Publishes the staged version; the active one becomes the spare.
    pub(crate) fn publish(&mut self) {
        let spare = self
            .spare
            .as_mut()
            .expect("only a staged version is published");
        std::mem::swap(&mut self.active, spare);
    }

    pub(crate) fn discard_spare(&mut self) {
        self.spare = None;
    }

    pub(crate) fn has_spare(&self) -> bool {
        self.spare.is_some()
    }
}

pub(super) fn checked_recording(
    db: &dyn Db,
    version: ProgramHandle,
    work: impl FnOnce() -> Result<CheckOutput, CompilerError>,
) -> Result<Arc<CheckedProgram>, CompilerError> {
    let active = operation::context(db);
    let meter = active.request.control();
    let store = active.bound.store();
    let handle = ResultHandleProducer::prepare(meter)?;
    if let Some(published) = store.published_check(meter, version)? {
        charge_held_diagnostics(meter, &published)?;
        return Ok(handle.create(&published));
    }
    if !active.speculative {
        db.query_counters().check.fetch_add(1, Ordering::Relaxed);
    }
    let producer = CheckedProgramProducer::prepare(meter)?;
    meter.charge_work(CHECK_PUBLICATION_WORK)?;
    let checked = producer.publish(work()?);
    charge_held_diagnostics(meter, &checked)?;
    let result = handle.create(&checked);
    store.prepare_check(meter, version)?.publish(checked);
    Ok(result)
}

/// Reuse and a hit copy diagnostics without making them, so the request is brought up to what the version holds.
/// It stops there rather than adding, so a request that tries many candidates counts none twice.
fn charge_held_diagnostics(
    control: &CompilerControl,
    program: &CheckedProgram,
) -> Result<(), CompilerError> {
    let (modules, tables) = (&program.modules, &program.checked.module_tables);
    control.charge_work(u64_len(control, modules.len() + tables.len())?)?;
    let in_modules = modules.iter().map(|module| {
        module.lexed.diagnostics.len()
            + module.parsed.diagnostics.len()
            + module.lowered.diagnostics.len()
    });
    let in_tables = tables.iter().map(|table| table.diagnostics.len());
    let held = u64_len(control, in_modules.chain(in_tables).sum())?;
    control.charge(CompilerUsage {
        diagnostics: held.saturating_sub(control.usage().diagnostics),
        ..CompilerUsage::default()
    })
}

fn published_by(
    budget: &dyn Budget,
    root: &ScopedRoot,
) -> Result<Arc<CheckedProgram>, CompilerError> {
    let handle = ResultHandleProducer::prepare(budget)?;
    let published = root
        .store()
        .published_root_check(budget, root.root())?
        .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
    Ok(handle.create(&published))
}

fn own(
    budget: &dyn Budget,
    store: &Arc<ArenaStore>,
    version: ProgramVersion,
) -> Result<ScopedRoot, CompilerError> {
    let root = ScopedRoot::new(Arc::clone(store), budget)?;
    store.adopt(budget, root.root(), Owned::Program(version.0))?;
    Ok(root)
}

/// `version`'s check, from its cell or computed by `work`; a miss admits publication first.
#[cfg(test)]
fn checked(
    db: &dyn Db,
    version: ProgramHandle,
    work: impl FnOnce() -> Result<(Vec<ModuleData>, ReadyChecked), CompilerError>,
) -> Result<Arc<CheckedProgram>, CompilerError> {
    checked_recording(db, version, || {
        work().map(|(modules, ready)| CheckOutput {
            modules,
            ready,
            inference: None,
        })
    })
}

#[cfg(test)]
mod tests;
