use std::collections::HashMap;
use std::sync::Arc;

use crate::compiler_control::materialize::{Budget, reserve_map, reserve_vec, text_eq};
use crate::compiler_control::{CompilerControl, CompilerError, CompilerUsage};
use crate::db::accounting::SourceKey;

use super::{Request, RequestLease};

#[derive(Default)]
pub(super) struct SourceRegistry {
    files: HashMap<Arc<str>, Versions>,
    aliases: HashMap<Arc<str>, Arc<str>>,
    file_capacity: u64,
    alias_capacity: u64,
    file_hash_work: u64,
    alias_hash_work: u64,
}

#[derive(Default)]
struct Versions {
    values: Vec<Arc<str>>,
    capacity: u64,
}

impl Request {
    fn source_registry(&self) -> Result<RequestLease<SourceRegistry>, CompilerError> {
        RequestLease::take(&self.control, &self.sources)
    }

    pub(in crate::db) fn source_key(
        &self,
        path: &str,
        text: &str,
    ) -> Result<SourceKey, CompilerError> {
        self.poll()?;
        self.control
            .check_source_bytes(bytes(&self.control, text)?)?;
        let mut sources = self.source_registry()?;
        sources.admit(&self.control, path, text)
    }

    pub(in crate::db) fn source_key_guard(
        &self,
        path: &str,
        text: &str,
    ) -> Result<SourceKey, CompilerError> {
        self.poll()?;
        let sources = self.source_registry()?;
        sources.guard(&self.control, path, text)
    }
}

impl SourceRegistry {
    fn guard(
        &self,
        budget: &dyn Budget,
        path: &str,
        text: &str,
    ) -> Result<SourceKey, CompilerError> {
        budget.lookup(bytes(budget, path)?)?;
        let file = self
            .aliases
            .get(path)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        budget.lookup(bytes(budget, file)?)?;
        let versions = self
            .files
            .get(file)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        for previous in &versions.values {
            budget.work(1)?;
            if text_eq(budget, previous, text)? {
                return Ok(SourceKey {
                    file: file.clone(),
                    text: previous.clone(),
                });
            }
        }
        Err(budget.stop_error(CompilerError::Invalidated))
    }

    fn admit(
        &mut self,
        budget: &CompilerControl,
        path: &str,
        text: &str,
    ) -> Result<SourceKey, CompilerError> {
        budget.work(1)?;
        let canonical = crate::project::file_key_with_budget(budget, path)?;
        budget.lookup(bytes(budget, &canonical)?)?;
        let previous = self.files.get_key_value(canonical.as_str());
        let mut matching = None;
        if let Some((_, versions)) = previous {
            for index in 0..versions.values.len() {
                budget.work(1)?;
                if text_eq(budget, &versions.values[index], text)? {
                    matching = Some(index);
                    break;
                }
            }
        }
        budget.lookup(bytes(budget, path)?)?;
        let new_alias = !self.aliases.contains_key(path);
        let new_file = previous.is_none();
        let new_version = matching.is_none();
        if new_version {
            budget.charge(CompilerUsage {
                operation_source_bytes: bytes(budget, text)?,
                ..CompilerUsage::default()
            })?;
        }
        record(budget, 2)?;
        let file = match previous {
            Some((file, _)) => file.clone(),
            None => {
                record(budget, 1)?;
                record(budget, 0)?;
                retain_text(budget, &canonical)?
            }
        };
        let text = match matching {
            Some(index) => previous.expect("matched source file").1.values[index].clone(),
            None => retain_text(budget, text)?,
        };
        let alias = if new_alias {
            record(budget, 2)?;
            Some(retain_text(budget, path)?)
        } else {
            None
        };
        let next_file_hash_work = if new_file {
            add(budget, self.file_hash_work, hash_work(budget, &canonical)?)?
        } else {
            self.file_hash_work
        };
        let next_alias_hash_work = if new_alias {
            add(budget, self.alias_hash_work, hash_work(budget, path)?)?
        } else {
            self.alias_hash_work
        };
        if new_alias {
            let required = next_len(budget, self.aliases.len())?;
            reserve_keys(
                budget,
                &mut self.aliases,
                &mut self.alias_capacity,
                required,
                self.alias_hash_work,
            )?;
        }
        let fresh = if new_file {
            let mut versions = Versions::default();
            let required = next_len(budget, self.files.len())?;
            reserve_keys(
                budget,
                &mut self.files,
                &mut self.file_capacity,
                required,
                self.file_hash_work,
            )?;
            reserve_vec(budget, &mut versions.values, &mut versions.capacity, 1)?;
            Some(versions)
        } else {
            None
        };
        if !new_file && new_version {
            budget.lookup(bytes(budget, &canonical)?)?;
            let versions = self
                .files
                .get_mut(canonical.as_str())
                .expect("admitted file");
            let required = next_len(budget, versions.values.len())?;
            reserve_vec(
                budget,
                &mut versions.values,
                &mut versions.capacity,
                required,
            )?;
        }
        if new_file || new_version {
            budget.work(1)?;
            budget.lookup(bytes(budget, &canonical)?)?;
        }
        if new_alias {
            budget.lookup(bytes(budget, path)?)?;
        }
        budget.work(1)?;
        budget.poll()?;
        drop(canonical);
        if let Some(mut fresh) = fresh {
            fresh.values.push(text.clone());
            self.files.insert(file.clone(), fresh);
        } else if new_version {
            self.files
                .get_mut(file.as_ref())
                .expect("admitted file")
                .values
                .push(text.clone());
        }
        if let Some(alias) = alias {
            self.aliases.insert(alias, file.clone());
        }
        self.file_hash_work = next_file_hash_work;
        self.alias_hash_work = next_alias_hash_work;
        Ok(SourceKey { file, text })
    }
}

pub(super) fn bytes(budget: &dyn Budget, text: &str) -> Result<u64, CompilerError> {
    u64::try_from(text.len()).map_err(|_| budget.overflow_error())
}

pub(super) fn add(budget: &dyn Budget, left: u64, right: u64) -> Result<u64, CompilerError> {
    left.checked_add(right)
        .ok_or_else(|| budget.overflow_error())
}

pub(super) fn next_len(budget: &dyn Budget, length: usize) -> Result<usize, CompilerError> {
    length.checked_add(1).ok_or_else(|| budget.overflow_error())
}

pub(super) fn hash_work(budget: &dyn Budget, text: &str) -> Result<u64, CompilerError> {
    add(budget, 1, bytes(budget, text)?)
}

pub(super) fn record(budget: &dyn Budget, references: u64) -> Result<(), CompilerError> {
    budget.work(1)?;
    budget.nodes(1)?;
    budget.storage(
        references
            .checked_mul(crate::compiler_control::LOGICAL_SLOT_BYTES)
            .ok_or_else(|| budget.overflow_error())?,
    )
}

pub(super) fn retain_text(budget: &dyn Budget, text: &str) -> Result<Arc<str>, CompilerError> {
    let bytes = bytes(budget, text)?;
    budget.charge(CompilerUsage {
        work: bytes,
        storage: bytes,
        ..CompilerUsage::default()
    })?;
    budget.poll()?;
    Ok(Arc::from(text))
}

pub(super) fn reserve_keys<V>(
    budget: &dyn Budget,
    values: &mut HashMap<Arc<str>, V>,
    capacity: &mut u64,
    required: usize,
    hash_work: u64,
) -> Result<(), CompilerError> {
    let required_u64 = u64::try_from(required).map_err(|_| budget.overflow_error())?;
    if required_u64 > *capacity {
        budget.work(hash_work)?;
    }
    reserve_map(budget, values, capacity, required)
}

#[cfg(test)]
mod tests;
