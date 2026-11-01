use std::hash::{BuildHasher, RandomState};
use std::sync::Arc;

use crate::compiler_control::materialize::{Budget, next_len, reserve_vec, text_eq};
use crate::compiler_control::{CompilerError, CompilerUsage};
use crate::db::intern::{BucketSlot, Buckets, fingerprint};
use crate::db::operation::source::{AdmittedSource, find_file, record, retain_text};

/// One admitted module: its name, the spelling it was named by, and its source.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(in crate::db) struct AdmittedModule {
    pub(in crate::db) name: Arc<str>,
    pub(in crate::db) original_path: Arc<str>,
    pub(in crate::db) source: AdmittedSource,
    pub(in crate::db) standard: bool,
}

#[derive(Default)]
pub(in crate::db::operation) struct ModuleRegistry<S = RandomState> {
    files: Vec<FileEntry>,
    files_capacity: u64,
    buckets: Buckets<u32>,
    hasher: S,
}

impl<S: BuildHasher> ModuleRegistry<S> {
    pub(super) fn admit(
        &mut self,
        budget: &dyn Budget,
        source: AdmittedSource,
        path: &str,
        name: &str,
        standard: bool,
    ) -> Result<AdmittedModule, CompilerError> {
        budget.work(1)?;
        let found = self.find(budget, &source, path, name, standard)?;
        if found.identity.is_none() {
            budget.charge(CompilerUsage {
                modules: 1,
                ..CompilerUsage::default()
            })?;
        }
        record(budget, 2)?;
        let (name_text, path_text) = self.retained_texts(budget, &found, path, name)?;
        let admitted = AdmittedModule {
            name: name_text,
            original_path: path_text,
            source,
            standard,
        };
        if found.matched {
            budget.poll()?;
            return Ok(admitted);
        }
        record(budget, 2)?;
        let version = Version {
            original_path: Arc::clone(&admitted.original_path),
            text: Arc::clone(&admitted.source.text),
        };
        let fresh_identity = fresh_identity(budget, &found, &admitted.name, standard)?;
        let file_plan = self.reserve_file(budget, &found, &admitted.source.file)?;
        budget.work(1)?;
        budget.poll()?;
        self.commit(
            &found,
            version,
            fresh_identity,
            file_plan,
            &admitted.source.file,
        );
        Ok(admitted)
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

    fn find(
        &self,
        budget: &dyn Budget,
        source: &AdmittedSource,
        path: &str,
        name: &str,
        standard: bool,
    ) -> Result<Found, CompilerError> {
        let fingerprint = fingerprint(budget, &self.hasher, &source.file)?;
        let file = find_file(budget, &self.buckets, fingerprint, &source.file, |index| {
            &self.files[index as usize].file
        })?;
        let identity = match file {
            Some(file) => self.find_identity(budget, file, name, standard)?,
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

    fn retained_texts(
        &self,
        budget: &dyn Budget,
        found: &Found,
        path: &str,
        name: &str,
    ) -> Result<(Arc<str>, Arc<str>), CompilerError> {
        let identity_entry = match (found.file, found.identity) {
            (Some(file), Some(identity)) => Some(&self.files[file as usize].identities[identity]),
            _ => None,
        };
        let name_text = match identity_entry {
            Some(identity) => Arc::clone(&identity.name),
            None => retain_text(budget, name)?,
        };
        let path_text = match (identity_entry, found.original_path) {
            (Some(identity), Some(version)) => {
                Arc::clone(&identity.versions[version].original_path)
            }
            _ => retain_text(budget, path)?,
        };
        Ok((name_text, path_text))
    }

    fn reserve_file(
        &mut self,
        budget: &dyn Budget,
        found: &Found,
        file: &str,
    ) -> Result<FilePlan, CompilerError> {
        let Some(known_file) = found.file else {
            record(budget, 2)?;
            let required = next_len(budget, self.files.len())?;
            u32::try_from(required).map_err(|_| budget.overflow_error())?;
            reserve_vec(budget, &mut self.files, &mut self.files_capacity, required)?;
            let fingerprint = fingerprint(budget, &self.hasher, file)?;
            let slot = self.buckets.reserve(budget, fingerprint)?;
            let mut identities = Vec::new();
            let mut identities_capacity = 0;
            reserve_vec(budget, &mut identities, &mut identities_capacity, 1)?;
            return Ok(FilePlan::Fresh {
                slot,
                identities,
                identities_capacity,
            });
        };
        let entry = &mut self.files[known_file as usize];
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
        Ok(FilePlan::Existing)
    }

    fn commit(
        &mut self,
        found: &Found,
        version: Version,
        fresh_identity: Option<Identity>,
        file_plan: FilePlan,
        file: &Arc<str>,
    ) {
        match file_plan {
            FilePlan::Existing => {
                let entry = &mut self.files[found.file.expect("existing file") as usize];
                match fresh_identity {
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
                let mut identity = fresh_identity.expect("a new file has a new identity");
                identity.versions.push(version);
                identities.push(identity);
                let index = u32::try_from(self.files.len()).expect("reserved file indexes fit");
                self.files.push(FileEntry {
                    file: Arc::clone(file),
                    identities,
                    identities_capacity,
                });
                self.buckets.insert(slot, index);
            }
        }
    }

    fn find_identity(
        &self,
        budget: &dyn Budget,
        file: u32,
        name: &str,
        standard: bool,
    ) -> Result<Option<usize>, CompilerError> {
        for (index, identity) in self.files[file as usize].identities.iter().enumerate() {
            budget.work(1)?;
            if !text_eq(budget, &identity.name, name)? {
                continue;
            }
            budget.work(1)?;
            if identity.standard == standard {
                return Ok(Some(index));
            }
        }
        Ok(None)
    }
}

struct FileEntry {
    file: Arc<str>,
    identities: Vec<Identity>,
    identities_capacity: u64,
}

struct Identity {
    name: Arc<str>,
    standard: bool,
    versions: Vec<Version>,
    versions_capacity: u64,
}

struct Version {
    original_path: Arc<str>,
    text: Arc<str>,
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

fn fresh_identity(
    budget: &dyn Budget,
    found: &Found,
    name: &Arc<str>,
    standard: bool,
) -> Result<Option<Identity>, CompilerError> {
    if found.identity.is_some() {
        return Ok(None);
    }
    record(budget, 2)?;
    let mut identity = Identity {
        name: Arc::clone(name),
        standard,
        versions: Vec::new(),
        versions_capacity: 0,
    };
    reserve_vec(
        budget,
        &mut identity.versions,
        &mut identity.versions_capacity,
        1,
    )?;
    Ok(Some(identity))
}

#[cfg(test)]
mod tests;
