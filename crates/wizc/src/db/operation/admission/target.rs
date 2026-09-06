use std::collections::{HashSet, hash_map::RandomState};
use std::hash::BuildHasher;
use std::sync::Arc;

use crate::compiler_control::materialize::{Budget, reserve_set, reserve_vec};
use crate::compiler_control::{CompilerError, CompilerUsage, LOGICAL_SLOT_BYTES};
use crate::db::accounting::{ModuleKey, ProgramKey};

use super::super::source::{add, next_len, record};
use super::key;

pub(super) struct TargetRegistry<S = RandomState> {
    values: HashSet<ProgramKey, S>,
    capacity: u64,
    hash_work: u64,
}

impl<S: BuildHasher + Default> Default for TargetRegistry<S> {
    fn default() -> Self {
        Self {
            values: HashSet::default(),
            capacity: 0,
            hash_work: 0,
        }
    }
}

pub(super) fn prepare(
    budget: &dyn Budget,
    modules: impl IntoIterator<Item = Result<ModuleKey, CompilerError>>,
    entry: usize,
    implicit_prelude: Option<ModuleKey>,
) -> Result<ProgramKey, CompilerError> {
    record(budget, 0)?;
    let mut ordered = Vec::new();
    let mut capacity = 0;
    let mut modules = modules.into_iter();
    loop {
        budget.work(1)?;
        let Some(module) = modules.next() else { break };
        let module = module?;
        let required = next_len(budget, ordered.len())?;
        reserve_vec(budget, &mut ordered, &mut capacity, required)?;
        budget.work(1)?;
        ordered.push(module);
    }
    record(budget, 1)?;
    let count = u64::try_from(ordered.len()).map_err(|_| budget.overflow_error())?;
    budget.charge(CompilerUsage {
        work: add(budget, count, 1)?,
        storage: count
            .checked_mul(LOGICAL_SLOT_BYTES)
            .ok_or_else(|| budget.overflow_error())?,
        ..CompilerUsage::default()
    })?;
    budget.poll()?;
    Ok(ProgramKey {
        modules: Arc::from(ordered),
        entry,
        implicit_prelude,
    })
}

impl<S: BuildHasher> TargetRegistry<S> {
    pub(super) fn admit(
        &mut self,
        budget: &dyn Budget,
        key: ProgramKey,
    ) -> Result<ProgramKey, CompilerError> {
        let hash_work = key::hash_work(budget, &key)?;
        budget.work(hash_work)?;
        if let Some(previous) = self.values.get(&key) {
            let retained = key::copy_program(budget, previous)?;
            key::prepare_discard(budget, &key)?;
            budget.poll()?;
            drop(key);
            return Ok(retained);
        }
        budget.charge(CompilerUsage {
            program_targets: 1,
            ..CompilerUsage::default()
        })?;
        record(budget, 0)?;
        let retained = key::copy_program(budget, &key)?;
        let required = next_len(budget, self.values.len())?;
        let required_u64 = u64::try_from(required).map_err(|_| budget.overflow_error())?;
        if required_u64 > self.capacity {
            budget.work(self.hash_work)?;
        }
        reserve_set(budget, &mut self.values, &mut self.capacity, required)?;
        let next_hash_work = add(budget, self.hash_work, hash_work)?;
        budget.work(hash_work)?;
        budget.poll()?;
        self.values.insert(retained);
        self.hash_work = next_hash_work;
        Ok(key)
    }
}

#[cfg(test)]
mod tests;
