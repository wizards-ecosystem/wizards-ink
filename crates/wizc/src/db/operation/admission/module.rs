use std::collections::HashMap;
use std::sync::Arc;

use crate::compiler_control::materialize::{Budget, reserve_vec, text_eq};
use crate::compiler_control::{CompilerError, CompilerUsage};
use crate::db::accounting::{ModuleKey, SourceKey};

use super::super::source::{add, bytes, hash_work, next_len, record, reserve_keys, retain_text};
use super::key;

#[derive(Default)]
pub(in crate::db::operation) struct ModuleRegistry {
    files: HashMap<Arc<str>, Identities>,
    capacity: u64,
    hash_work: u64,
}

#[derive(Default)]
struct Identities {
    values: Vec<Identity>,
    capacity: u64,
}

struct Identity {
    name: Arc<str>,
    is_prelude: bool,
    versions: Vec<ModuleKey>,
    capacity: u64,
}

impl ModuleRegistry {
    pub(super) fn admit(
        &mut self,
        budget: &dyn Budget,
        source: SourceKey,
        path: &str,
        name: &str,
        is_prelude: bool,
    ) -> Result<ModuleKey, CompilerError> {
        budget.work(1)?;
        budget.lookup(bytes(budget, &source.file)?)?;
        let previous = self.files.get(source.file.as_ref());
        let mut found = None;
        if let Some(identities) = previous {
            for index in 0..identities.values.len() {
                budget.work(1)?;
                let identity = &identities.values[index];
                if text_eq(budget, &identity.name, name)? {
                    budget.work(1)?;
                    if identity.is_prelude == is_prelude {
                        found = Some(index);
                        break;
                    }
                }
            }
        }
        let identity = found.map(|index| &previous.expect("existing module file").values[index]);
        let mut original_path = None;
        let mut matched = false;
        if let Some(identity) = identity {
            for index in 0..identity.versions.len() {
                budget.work(1)?;
                let version = &identity.versions[index];
                if text_eq(budget, &version.original_path, path)? {
                    original_path = Some(index);
                    budget.work(1)?;
                    if Arc::ptr_eq(&version.source.text, &source.text) {
                        matched = true;
                        break;
                    }
                }
            }
        }
        if found.is_none() {
            budget.charge(CompilerUsage {
                modules: 1,
                ..CompilerUsage::default()
            })?;
        }
        record(budget, 2)?;
        let key = ModuleKey {
            name: match identity {
                Some(identity) => identity.name.clone(),
                None => retain_text(budget, name)?,
            },
            original_path: match original_path {
                Some(index) => identity.expect("existing identity").versions[index]
                    .original_path
                    .clone(),
                None => retain_text(budget, path)?,
            },
            source,
            is_prelude,
        };
        if matched {
            budget.poll()?;
            return Ok(key);
        }
        let new_file = previous.is_none();
        let retained = key::copy_module(budget, &key)?;
        let mut fresh_identity = if found.is_none() {
            record(budget, 1)?;
            let mut identity = Identity {
                name: key.name.clone(),
                is_prelude,
                versions: Vec::new(),
                capacity: 0,
            };
            reserve_vec(budget, &mut identity.versions, &mut identity.capacity, 1)?;
            Some(identity)
        } else {
            None
        };
        let mut fresh_file = if new_file {
            record(budget, 1)?;
            record(budget, 0)?;
            let mut identities = Identities::default();
            reserve_vec(budget, &mut identities.values, &mut identities.capacity, 1)?;
            let required = next_len(budget, self.files.len())?;
            reserve_keys(
                budget,
                &mut self.files,
                &mut self.capacity,
                required,
                self.hash_work,
            )?;
            Some(identities)
        } else {
            budget.lookup(bytes(budget, &key.source.file)?)?;
            let identities = self
                .files
                .get_mut(key.source.file.as_ref())
                .expect("existing module file");
            match found {
                Some(index) => {
                    let identity = &mut identities.values[index];
                    let required = next_len(budget, identity.versions.len())?;
                    reserve_vec(
                        budget,
                        &mut identity.versions,
                        &mut identity.capacity,
                        required,
                    )?;
                }
                None => {
                    let required = next_len(budget, identities.values.len())?;
                    reserve_vec(
                        budget,
                        &mut identities.values,
                        &mut identities.capacity,
                        required,
                    )?;
                }
            }
            None
        };
        let next_hash_work = if new_file {
            add(budget, self.hash_work, hash_work(budget, &key.source.file)?)?
        } else {
            self.hash_work
        };
        budget.work(if found.is_none() { 2 } else { 1 })?;
        budget.lookup(bytes(budget, &key.source.file)?)?;
        budget.poll()?;
        if let Some(mut identity) = fresh_identity.take() {
            identity.versions.push(retained);
            if let Some(mut identities) = fresh_file.take() {
                identities.values.push(identity);
                self.files.insert(key.source.file.clone(), identities);
            } else {
                self.files
                    .get_mut(key.source.file.as_ref())
                    .expect("existing module file")
                    .values
                    .push(identity);
            }
        } else {
            self.files
                .get_mut(key.source.file.as_ref())
                .expect("existing module file")
                .values[found.expect("existing identity")]
            .versions
            .push(retained);
        }
        self.hash_work = next_hash_work;
        Ok(key)
    }

    pub(super) fn guard(
        &self,
        budget: &dyn Budget,
        source: SourceKey,
        path: &str,
        name: &str,
        is_prelude: bool,
    ) -> Result<ModuleKey, CompilerError> {
        budget.lookup(bytes(budget, &source.file)?)?;
        if let Some(identities) = self.files.get(source.file.as_ref()) {
            for identity in &identities.values {
                budget.work(1)?;
                if !text_eq(budget, &identity.name, name)? {
                    continue;
                }
                budget.work(1)?;
                if identity.is_prelude != is_prelude {
                    continue;
                }
                for previous in &identity.versions {
                    budget.work(1)?;
                    if !text_eq(budget, &previous.original_path, path)? {
                        continue;
                    }
                    if text_eq(budget, &previous.source.text, &source.text)? {
                        return Ok(previous.clone());
                    }
                }
            }
        }
        Err(budget.stop_error(CompilerError::Invalidated))
    }
}

#[cfg(test)]
mod tests;
