use std::collections::{HashMap, hash_map::RandomState};
use std::hash::BuildHasher;
use std::sync::Arc;

use crate::compiler_control::materialize::{Budget, reserve_map, reserve_vec, text_eq};
use crate::compiler_control::{CompilerError, CompilerUsage, LOGICAL_SLOT_BYTES};
use crate::db::accounting::{ModuleKey, ProgramKey};

use super::super::source::{add, next_len, record};
use super::key;

const FINGERPRINT_BYTES: u64 = 8;

pub(in crate::db::operation) struct TargetRegistry<S = RandomState> {
    values: HashMap<u64, Bucket>,
    capacity: u64,
    hash_work: u64,
    len: usize,
    fingerprinter: S,
}

#[derive(Default)]
struct Bucket {
    values: Vec<ProgramKey>,
    capacity: u64,
}

impl<S: BuildHasher + Default> Default for TargetRegistry<S> {
    fn default() -> Self {
        Self {
            values: HashMap::default(),
            capacity: 0,
            hash_work: 0,
            len: 0,
            fingerprinter: S::default(),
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
        let fingerprint = self.fingerprinter.hash_one(&key);
        budget.lookup(FINGERPRINT_BYTES)?;
        let bucket_exists = if let Some(bucket) = self.values.get(&fingerprint) {
            for index in 0..bucket.values.len() {
                budget.work(1)?;
                if program_eq(budget, &bucket.values[index], &key)? {
                    let retained = key::copy_program(budget, &bucket.values[index])?;
                    key::prepare_discard(budget, &key)?;
                    budget.poll()?;
                    drop(key);
                    return Ok(retained);
                }
            }
            true
        } else {
            false
        };
        let next_target_len = next_len(budget, self.len)?;
        budget.charge(CompilerUsage {
            program_targets: 1,
            ..CompilerUsage::default()
        })?;
        record(budget, 0)?;
        let retained = key::copy_program(budget, &key)?;
        if bucket_exists {
            budget.lookup(FINGERPRINT_BYTES)?;
            let bucket = self
                .values
                .get_mut(&fingerprint)
                .expect("observed target bucket");
            let required = next_len(budget, bucket.values.len())?;
            let mut next_capacity = bucket.capacity;
            reserve_vec(budget, &mut bucket.values, &mut next_capacity, required)?;
            budget.work(1)?;
            budget.poll()?;
            bucket.values.push(retained);
            bucket.capacity = next_capacity;
            self.len = next_target_len;
            return Ok(key);
        }

        let mut bucket = Bucket::default();
        let mut bucket_capacity = 0;
        reserve_vec(budget, &mut bucket.values, &mut bucket_capacity, 1)?;
        let required = next_len(budget, self.values.len())?;
        let required_u64 = u64::try_from(required).map_err(|_| budget.overflow_error())?;
        if required_u64 > self.capacity {
            budget.work(self.hash_work)?;
        }
        let mut next_capacity = self.capacity;
        reserve_map(budget, &mut self.values, &mut next_capacity, required)?;
        let next_hash_work = add(budget, self.hash_work, add(budget, FINGERPRINT_BYTES, 1)?)?;
        budget.lookup(FINGERPRINT_BYTES)?;
        budget.poll()?;
        bucket.values.push(retained);
        bucket.capacity = bucket_capacity;
        self.values.insert(fingerprint, bucket);
        self.capacity = next_capacity;
        self.hash_work = next_hash_work;
        self.len = next_target_len;
        Ok(key)
    }
}

fn program_eq(
    budget: &dyn Budget,
    left: &ProgramKey,
    right: &ProgramKey,
) -> Result<bool, CompilerError> {
    budget.work(1)?;
    if left.entry != right.entry {
        return Ok(false);
    }
    budget.work(1)?;
    if left.modules.len() != right.modules.len() {
        return Ok(false);
    }
    for index in 0..left.modules.len() {
        budget.work(1)?;
        if !module_eq(budget, &left.modules[index], &right.modules[index])? {
            return Ok(false);
        }
    }
    budget.work(1)?;
    match (&left.implicit_prelude, &right.implicit_prelude) {
        (Some(left), Some(right)) => module_eq(budget, left, right),
        (None, None) => Ok(true),
        (Some(_), None) | (None, Some(_)) => Ok(false),
    }
}

fn module_eq(
    budget: &dyn Budget,
    left: &ModuleKey,
    right: &ModuleKey,
) -> Result<bool, CompilerError> {
    for (left, right) in [
        (&left.name, &right.name),
        (&left.original_path, &right.original_path),
        (&left.source.file, &right.source.file),
        (&left.source.text, &right.source.text),
    ] {
        if !text_eq(budget, left, right)? {
            return Ok(false);
        }
    }
    budget.work(1)?;
    Ok(left.is_prelude == right.is_prelude)
}

#[cfg(test)]
mod tests;
