use std::hash::{BuildHasher, RandomState};
use std::sync::Arc;

use crate::compiler_control::materialize::{Budget, next_len, reserve_vec, text_eq};
use crate::compiler_control::{CompilerError, CompilerUsage};
use crate::db::intern::{BucketSlot, Buckets, fingerprint};

use super::super::source::{AdmittedSource, record, retain_text};

/// One admitted module: its name, the spelling it was named by, and its source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::db) struct AdmittedModule {
    pub(in crate::db) name: Arc<str>,
    pub(in crate::db) original_path: Arc<str>,
    pub(in crate::db) source: AdmittedSource,
    pub(in crate::db) is_prelude: bool,
}

pub(in crate::db::operation) struct ModuleRegistry<S = RandomState> {
    files: Vec<FileEntry>,
    files_capacity: u64,
    buckets: Buckets<u32>,
    hasher: S,
}

struct FileEntry {
    file: Arc<str>,
    identities: Vec<Identity>,
    identities_capacity: u64,
}

struct Identity {
    name: Arc<str>,
    is_prelude: bool,
    versions: Vec<Version>,
    versions_capacity: u64,
}

struct Version {
    original_path: Arc<str>,
    text: Arc<str>,
}

impl<S: Default> Default for ModuleRegistry<S> {
    fn default() -> Self {
        Self {
            files: Vec::new(),
            files_capacity: 0,
            buckets: Buckets::default(),
            hasher: S::default(),
        }
    }
}

struct Found {
    file: Option<u32>,
    identity: Option<usize>,
    original_path: Option<usize>,
    matched: bool,
}

enum FilePlan {
    Existing,
    Fresh {
        slot: BucketSlot<u32>,
        identities: Vec<Identity>,
        identities_capacity: u64,
    },
}

impl<S: BuildHasher> ModuleRegistry<S> {
    fn find_file(
        &self,
        budget: &dyn Budget,
        fingerprint: u64,
        file: &str,
    ) -> Result<Option<u32>, CompilerError> {
        for &index in self.buckets.candidates(budget, fingerprint)? {
            budget.work(1)?;
            if text_eq(budget, &self.files[index as usize].file, file)? {
                return Ok(Some(index));
            }
        }
        Ok(None)
    }

    fn find_identity(
        &self,
        budget: &dyn Budget,
        file: u32,
        name: &str,
        is_prelude: bool,
    ) -> Result<Option<usize>, CompilerError> {
        for (index, identity) in self.files[file as usize].identities.iter().enumerate() {
            budget.work(1)?;
            if !text_eq(budget, &identity.name, name)? {
                continue;
            }
            budget.work(1)?;
            if identity.is_prelude == is_prelude {
                return Ok(Some(index));
            }
        }
        Ok(None)
    }

    fn find(
        &self,
        budget: &dyn Budget,
        source: &AdmittedSource,
        path: &str,
        name: &str,
        is_prelude: bool,
    ) -> Result<Found, CompilerError> {
        let fingerprint = fingerprint(budget, &self.hasher, &source.file)?;
        let file = self.find_file(budget, fingerprint, &source.file)?;
        let identity = match file {
            Some(file) => self.find_identity(budget, file, name, is_prelude)?,
            None => None,
        };
        let mut original_path = None;
        let mut matched = false;
        if let (Some(file), Some(identity)) = (file, identity) {
            let identity = &self.files[file as usize].identities[identity];
            for (index, version) in identity.versions.iter().enumerate() {
                budget.work(1)?;
                if text_eq(budget, &version.original_path, path)? {
                    original_path = Some(index);
                    budget.work(1)?;
                    if Arc::ptr_eq(&version.text, &source.text) {
                        matched = true;
                        break;
                    }
                }
            }
        }
        Ok(Found {
            file,
            identity,
            original_path,
            matched,
        })
    }

    pub(super) fn admit(
        &mut self,
        budget: &dyn Budget,
        source: AdmittedSource,
        path: &str,
        name: &str,
        is_prelude: bool,
    ) -> Result<AdmittedModule, CompilerError> {
        budget.work(1)?;
        let found = self.find(budget, &source, path, name, is_prelude)?;
        if found.identity.is_none() {
            budget.charge(CompilerUsage {
                modules: 1,
                ..CompilerUsage::default()
            })?;
        }
        record(budget, 2)?;
        let identity_entry = match (found.file, found.identity) {
            (Some(file), Some(identity)) => Some(&self.files[file as usize].identities[identity]),
            _ => None,
        };
        let name_text = match identity_entry {
            Some(identity) => identity.name.clone(),
            None => retain_text(budget, name)?,
        };
        let path_text = match (identity_entry, found.original_path) {
            (Some(identity), Some(version)) => identity.versions[version].original_path.clone(),
            _ => retain_text(budget, path)?,
        };
        let admitted = AdmittedModule {
            name: name_text,
            original_path: path_text,
            source,
            is_prelude,
        };
        if found.matched {
            budget.poll()?;
            return Ok(admitted);
        }
        record(budget, 2)?;
        let version = Version {
            original_path: admitted.original_path.clone(),
            text: admitted.source.text.clone(),
        };
        let mut fresh_identity = if found.identity.is_none() {
            record(budget, 2)?;
            let mut identity = Identity {
                name: admitted.name.clone(),
                is_prelude,
                versions: Vec::new(),
                versions_capacity: 0,
            };
            reserve_vec(
                budget,
                &mut identity.versions,
                &mut identity.versions_capacity,
                1,
            )?;
            Some(identity)
        } else {
            None
        };
        let file_plan = match found.file {
            Some(file) => {
                let entry = &mut self.files[file as usize];
                match found.identity {
                    Some(identity) => {
                        let identity = &mut entry.identities[identity];
                        let required = next_len(budget, identity.versions.len())?;
                        reserve_vec(
                            budget,
                            &mut identity.versions,
                            &mut identity.versions_capacity,
                            required,
                        )?;
                    }
                    None => {
                        let required = next_len(budget, entry.identities.len())?;
                        reserve_vec(
                            budget,
                            &mut entry.identities,
                            &mut entry.identities_capacity,
                            required,
                        )?;
                    }
                }
                FilePlan::Existing
            }
            None => {
                record(budget, 2)?;
                let required = next_len(budget, self.files.len())?;
                u32::try_from(required).map_err(|_| budget.overflow_error())?;
                reserve_vec(budget, &mut self.files, &mut self.files_capacity, required)?;
                let fingerprint = fingerprint(budget, &self.hasher, &admitted.source.file)?;
                let slot = self.buckets.reserve(budget, fingerprint)?;
                let mut identities = Vec::new();
                let mut identities_capacity = 0;
                reserve_vec(budget, &mut identities, &mut identities_capacity, 1)?;
                FilePlan::Fresh {
                    slot,
                    identities,
                    identities_capacity,
                }
            }
        };
        budget.work(1)?;
        budget.poll()?;
        match file_plan {
            FilePlan::Existing => {
                let entry = &mut self.files[found.file.expect("existing file") as usize];
                match fresh_identity.take() {
                    Some(mut identity) => {
                        identity.versions.push(version);
                        entry.identities.push(identity);
                    }
                    None => entry.identities[found.identity.expect("existing identity")]
                        .versions
                        .push(version),
                }
            }
            FilePlan::Fresh {
                slot,
                mut identities,
                identities_capacity,
            } => {
                let mut identity = fresh_identity
                    .take()
                    .expect("a new file has a new identity");
                identity.versions.push(version);
                identities.push(identity);
                let file = u32::try_from(self.files.len()).expect("reserved file indexes fit");
                self.files.push(FileEntry {
                    file: admitted.source.file.clone(),
                    identities,
                    identities_capacity,
                });
                self.buckets.insert(slot, file);
            }
        }
        Ok(admitted)
    }

    pub(super) fn guard(
        &self,
        budget: &dyn Budget,
        source: AdmittedSource,
        path: &str,
        name: &str,
        is_prelude: bool,
    ) -> Result<AdmittedModule, CompilerError> {
        let fingerprint = fingerprint(budget, &self.hasher, &source.file)?;
        if let Some(file) = self.find_file(budget, fingerprint, &source.file)? {
            let entry = &self.files[file as usize];
            for identity in &entry.identities {
                budget.work(1)?;
                if !text_eq(budget, &identity.name, name)? {
                    continue;
                }
                budget.work(1)?;
                if identity.is_prelude != is_prelude {
                    continue;
                }
                for version in &identity.versions {
                    budget.work(1)?;
                    if !text_eq(budget, &version.original_path, path)? {
                        continue;
                    }
                    if text_eq(budget, &version.text, &source.text)? {
                        return Ok(AdmittedModule {
                            name: identity.name.clone(),
                            original_path: version.original_path.clone(),
                            source: AdmittedSource {
                                file: entry.file.clone(),
                                text: version.text.clone(),
                            },
                            is_prelude,
                        });
                    }
                }
            }
        }
        Err(budget.stop_error(CompilerError::Invalidated))
    }

    #[cfg(test)]
    pub(super) fn files(&self) -> usize {
        self.files.len()
    }

    #[cfg(test)]
    pub(super) fn capacities(&self, file: usize) -> (u64, u64, Vec<(usize, u64)>) {
        let entry = &self.files[file];
        (
            self.files_capacity,
            entry.identities_capacity,
            entry
                .identities
                .iter()
                .map(|identity| (identity.versions.len(), identity.versions_capacity))
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests;
