use std::hash::{BuildHasher, Hasher, RandomState};
use std::sync::Arc;

use crate::compiler_control::materialize::{Budget, next_len, reserve_vec, text_eq};
use crate::compiler_control::{CompilerError, CompilerUsage, LOGICAL_SLOT_BYTES};
use crate::db::intern::{Buckets, hash_text};

use super::super::source::{AdmittedSource, record};
use super::module::AdmittedModule;

/// One admitted program: its modules in order, its entry and its fallback prelude.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::db) struct AdmittedProgram {
    pub(in crate::db) modules: Arc<[AdmittedModule]>,
    pub(in crate::db) entry: usize,
    pub(in crate::db) implicit_prelude: Option<AdmittedModule>,
}

pub(in crate::db::operation) struct TargetRegistry<S = RandomState> {
    values: Vec<AdmittedProgram>,
    values_capacity: u64,
    buckets: Buckets<u32>,
    hasher: S,
}

impl<S: Default> Default for TargetRegistry<S> {
    fn default() -> Self {
        Self {
            values: Vec::new(),
            values_capacity: 0,
            buckets: Buckets::default(),
            hasher: S::default(),
        }
    }
}

pub(super) fn prepare(
    budget: &dyn Budget,
    modules: impl IntoIterator<Item = Result<AdmittedModule, CompilerError>>,
    entry: usize,
    implicit_prelude: Option<AdmittedModule>,
) -> Result<AdmittedProgram, CompilerError> {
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
        work: count
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?,
        storage: count
            .checked_mul(LOGICAL_SLOT_BYTES)
            .ok_or_else(|| budget.overflow_error())?,
        ..CompilerUsage::default()
    })?;
    budget.poll()?;
    Ok(AdmittedProgram {
        modules: Arc::from(ordered),
        entry,
        implicit_prelude,
    })
}

fn hash_module(
    budget: &dyn Budget,
    state: &mut impl Hasher,
    module: &AdmittedModule,
) -> Result<(), CompilerError> {
    for text in [
        &module.name,
        &module.original_path,
        &module.source.file,
        &module.source.text,
    ] {
        hash_text(budget, state, text)?;
    }
    budget.work(1)?;
    state.write_u8(u8::from(module.is_prelude));
    Ok(())
}

fn fingerprint_program(
    budget: &dyn Budget,
    hasher: &impl BuildHasher,
    key: &AdmittedProgram,
) -> Result<u64, CompilerError> {
    let mut state = hasher.build_hasher();
    budget.work(2)?;
    state.write_u64(u64::try_from(key.modules.len()).map_err(|_| budget.overflow_error())?);
    state.write_u64(u64::try_from(key.entry).map_err(|_| budget.overflow_error())?);
    for module in key.modules.iter() {
        budget.work(1)?;
        hash_module(budget, &mut state, module)?;
    }
    budget.work(1)?;
    match &key.implicit_prelude {
        Some(module) => {
            state.write_u8(1);
            hash_module(budget, &mut state, module)?;
        }
        None => state.write_u8(0),
    }
    Ok(state.finish())
}

impl<S: BuildHasher> TargetRegistry<S> {
    pub(super) fn admit(
        &mut self,
        budget: &dyn Budget,
        key: AdmittedProgram,
    ) -> Result<AdmittedProgram, CompilerError> {
        let fingerprint = fingerprint_program(budget, &self.hasher, &key)?;
        for &index in self.buckets.candidates(budget, fingerprint)? {
            budget.work(1)?;
            let existing = &self.values[index as usize];
            if program_eq(budget, existing, &key)? {
                let retained = copy_program(budget, existing)?;
                prepare_discard(budget, &key)?;
                budget.poll()?;
                drop(key);
                return Ok(retained);
            }
        }
        budget.charge(CompilerUsage {
            program_targets: 1,
            ..CompilerUsage::default()
        })?;
        record(budget, 0)?;
        let retained = copy_program(budget, &key)?;
        let required = next_len(budget, self.values.len())?;
        u32::try_from(required).map_err(|_| budget.overflow_error())?;
        reserve_vec(
            budget,
            &mut self.values,
            &mut self.values_capacity,
            required,
        )?;
        let slot = self.buckets.reserve(budget, fingerprint)?;
        budget.work(1)?;
        budget.poll()?;
        let index = u32::try_from(self.values.len()).expect("reserved target indexes fit");
        self.values.push(retained);
        self.buckets.insert(slot, index);
        Ok(key)
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.values.len()
    }

    #[cfg(test)]
    pub(super) fn buckets(&self) -> usize {
        self.buckets.len()
    }

    #[cfg(test)]
    pub(super) fn capacity(&self) -> u64 {
        self.values_capacity
    }
}

fn copy_module(budget: &dyn Budget, key: &AdmittedModule) -> Result<AdmittedModule, CompilerError> {
    record(budget, 2)?;
    record(budget, 2)?;
    Ok(AdmittedModule {
        name: key.name.clone(),
        original_path: key.original_path.clone(),
        source: AdmittedSource {
            file: key.source.file.clone(),
            text: key.source.text.clone(),
        },
        is_prelude: key.is_prelude,
    })
}

fn copy_program(
    budget: &dyn Budget,
    key: &AdmittedProgram,
) -> Result<AdmittedProgram, CompilerError> {
    record(budget, 1)?;
    let implicit_prelude = key
        .implicit_prelude
        .as_ref()
        .map(|key| copy_module(budget, key))
        .transpose()?;
    Ok(AdmittedProgram {
        modules: Arc::clone(&key.modules),
        entry: key.entry,
        implicit_prelude,
    })
}

fn prepare_discard(budget: &dyn Budget, key: &AdmittedProgram) -> Result<(), CompilerError> {
    budget.work(1)?;
    let modules = u64::try_from(key.modules.len()).map_err(|_| budget.overflow_error())?;
    let modules = modules
        .checked_mul(6)
        .ok_or_else(|| budget.overflow_error())?;
    let work = modules
        .checked_add(3)
        .ok_or_else(|| budget.overflow_error())?;
    let work = work
        .checked_add(if key.implicit_prelude.is_some() { 6 } else { 0 })
        .ok_or_else(|| budget.overflow_error())?;
    budget.work(work)
}

fn program_eq(
    budget: &dyn Budget,
    left: &AdmittedProgram,
    right: &AdmittedProgram,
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
    left: &AdmittedModule,
    right: &AdmittedModule,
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
