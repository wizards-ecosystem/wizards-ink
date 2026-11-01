//! Roots own records; releasing a root releases what only it kept alive.

use std::collections::HashSet;
use std::sync::Arc;

use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{RetirementPermit, next_len, reserve_set};

use super::accounting::{ArenaStore, ModuleHandle, ProgramHandle, RoleHandle, SourceHandle};
use super::arena::{Arena, Handle};
use super::intern::FINGERPRINT_BYTES;

pub(super) type RootHandle = Handle<RootRecord>;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Owned {
    Source(SourceHandle),
    Module(ModuleHandle),
    Program(ProgramHandle),
    Role(RoleHandle),
}

pub(super) struct RootRecord {
    members: HashSet<Owned>,
    capacity: u64,
}

impl RootRecord {
    pub(super) fn into_members(self) -> HashSet<Owned> {
        self.members
    }
}

#[derive(Default)]
pub(super) struct RootSet {
    roots: Arena<RootRecord>,
    members_capacity: u64,
}

impl RootSet {
    pub(super) fn program(
        &self,
        budget: &dyn Budget,
        root: RootHandle,
    ) -> Result<Option<ProgramHandle>, CompilerError> {
        let record = self.roots.resolve(budget, root)?;
        let mut program = None;
        for member in &record.members {
            budget.work(1)?;
            if let Owned::Program(handle) = member {
                if program.is_some() {
                    return Err(budget.stop_error(CompilerError::Invalidated));
                }
                program = Some(*handle);
            }
        }
        budget.poll()?;
        Ok(program)
    }

    pub(super) fn create(&mut self, budget: &dyn Budget) -> Result<RootHandle, CompilerError> {
        let reserved = self.roots.reserve(budget)?;
        let record = RetirementPermit::new(budget, 1)?.create(|| RootRecord {
            members: HashSet::new(),
            capacity: 0,
        });
        budget.poll()?;
        Ok(self.roots.insert(reserved, record.into_inner()))
    }

    /// Makes the root an owner of `owned`; `false` when it already was one.
    pub(super) fn adopt(
        &mut self,
        budget: &dyn Budget,
        root: RootHandle,
        owned: Owned,
    ) -> Result<bool, CompilerError> {
        budget.work(1)?;
        let record = self
            .roots
            .get_mut(root)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        budget.lookup(FINGERPRINT_BYTES)?;
        if record.members.contains(&owned) {
            return Ok(false);
        }
        let required = next_len(budget, record.members.len())?;
        let before = record.capacity;
        let reserved = reserve_set(budget, &mut record.members, &mut record.capacity, required);
        self.members_capacity += record.capacity - before;
        reserved?;
        RetirementPermit::new(budget, 1)?
            .create(|| record.members.insert(owned))
            .into_inner();
        Ok(true)
    }

    pub(super) fn release(&mut self, root: RootHandle) -> Option<RootRecord> {
        let record = self.roots.release(root)?;
        self.members_capacity -= record.capacity;
        Some(record)
    }

    pub(super) fn live(&self) -> usize {
        self.roots.live()
    }

    pub(super) fn free_slots(&self) -> usize {
        self.roots.free_slots()
    }

    /// The root arena's slots and every root's member slots.
    pub(super) fn logical_capacity(&self) -> u64 {
        self.roots.logical_capacity() + self.members_capacity
    }
}

/// A root released when the scope ends, however the scope ends.
#[derive(Debug)]
pub(super) struct ScopedRoot {
    store: Arc<ArenaStore>,
    root: RootHandle,
}

impl ScopedRoot {
    pub(super) fn new(store: Arc<ArenaStore>, budget: &dyn Budget) -> Result<Self, CompilerError> {
        let root = store.open_root(budget)?;
        Ok(Self { store, root })
    }

    pub(super) fn store(&self) -> &Arc<ArenaStore> {
        &self.store
    }

    pub(super) fn root(&self) -> RootHandle {
        self.root
    }
}

impl Drop for ScopedRoot {
    fn drop(&mut self) {
        self.store.release_root(self.root);
    }
}

#[cfg(test)]
mod tests;
