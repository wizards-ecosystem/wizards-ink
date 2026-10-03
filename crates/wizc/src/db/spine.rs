//! Program versions: the check cell each one carries, and the roots under
//! which a long-lived session keeps one active and at most one spare version.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::check::ReadyChecked;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;
use crate::project::ModuleData;

use super::Db;
use super::accounting::{ArenaStore, ProgramHandle};
use super::check_output::{CheckedProgramProducer, ResultHandleProducer};
use super::operation;
use super::queries::CheckedProgram;
use super::root::{Owned, ScopedRoot};

/// Admitted before a check's work: the scalar revalidation of its program
/// record at publication. The producer prepays the shells the cell keeps.
const CHECK_PUBLICATION_WORK: u64 = 1;

/// A checked program version, named only within the database that checked it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ProgramVersion(pub(super) ProgramHandle);

/// `version`'s check: the one its cell holds, or the one `work` computes and
/// publishes there. Either way the caller gets the handle it prepaid. A miss
/// admits the cell's owners and their revalidation before `work` runs.
pub(super) fn checked(
    db: &dyn Db,
    version: ProgramHandle,
    work: impl FnOnce() -> Result<(Vec<ModuleData>, ReadyChecked), CompilerError>,
) -> Result<Arc<CheckedProgram>, CompilerError> {
    let active = operation::context(db);
    let control = active.request.control();
    let store = active.bound.store();
    let output = ResultHandleProducer::prepare(control)?;
    if let Some(published) = store.published_check(control, version)? {
        return Ok(output.create(&published));
    }
    db.query_counters().check.fetch_add(1, Ordering::Relaxed);
    let producer = CheckedProgramProducer::prepare(control)?;
    control.charge_work(CHECK_PUBLICATION_WORK)?;
    let (modules, ready) = work()?;
    let checked = producer.publish(modules, ready);
    let result = output.create(&checked);
    store.prepare_check(control, version)?.publish(checked);
    Ok(result)
}

/// A session's roots in its database. The active one owns the published
/// version; the spare one owns the version an edit prepared or the one a
/// commit displaced.
pub(crate) struct Versions {
    active: ScopedRoot,
    spare: Option<ScopedRoot>,
}

impl Versions {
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

    /// Replaces the unpublished spare with `candidate`. The old spare goes only
    /// once the candidate is owned, so a refusal leaves both versions in place.
    pub(crate) fn stage(
        &mut self,
        budget: &dyn Budget,
        db: &dyn Db,
        candidate: ProgramVersion,
    ) -> Result<(), CompilerError> {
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

    pub(crate) fn has_spare(&self) -> bool {
        self.spare.is_some()
    }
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

#[cfg(test)]
mod tests;
