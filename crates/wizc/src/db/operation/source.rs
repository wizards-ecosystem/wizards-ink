use std::hash::{BuildHasher, RandomState};
use std::sync::Arc;

use crate::compiler_control::materialize::{Budget, next_len, reserve_vec, text_eq};
use crate::compiler_control::{CompilerControl, CompilerError, CompilerUsage};
use crate::db::accounting::SourceHandle;
use crate::db::intern::{Buckets, fingerprint};
use crate::db::{Db, SourceFile};

use super::{Request, RequestLease};

/// One admitted source: the canonical file it belongs to and its exact text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::db) struct AdmittedSource {
    pub(in crate::db) file: Arc<str>,
    pub(in crate::db) text: Arc<str>,
}

pub(super) struct SourceRegistry<S = RandomState> {
    files: Vec<FileEntry>,
    files_capacity: u64,
    file_buckets: Buckets<u32>,
    hasher: S,
}

struct FileEntry {
    file: Arc<str>,
    versions: Vec<Arc<str>>,
    versions_capacity: u64,
}

enum FilePlan {
    Existing(u32),
    Fresh {
        slot: crate::db::intern::BucketSlot<u32>,
        versions: Vec<Arc<str>>,
        versions_capacity: u64,
    },
}

impl<S: Default> Default for SourceRegistry<S> {
    fn default() -> Self {
        Self {
            files: Vec::new(),
            files_capacity: 0,
            file_buckets: Buckets::default(),
            hasher: S::default(),
        }
    }
}

impl Request {
    fn source_registry(&self) -> Result<RequestLease<SourceRegistry>, CompilerError> {
        RequestLease::take(&self.control, &self.sources)
    }

    pub(in crate::db) fn source_admission(
        &self,
        path: &str,
        text: &str,
    ) -> Result<AdmittedSource, CompilerError> {
        self.poll()?;
        self.control
            .check_source_bytes(bytes(&self.control, text)?)?;
        let mut sources = self.source_registry()?;
        sources.admit(&self.control, path, text)
    }

    /// Admits `file` to this request and interns it under the request's root
    /// in `db`, returning its canonical file and its source handle.
    pub(in crate::db) fn admit_source_input(
        &self,
        db: &dyn Db,
        file: SourceFile,
    ) -> Result<(Arc<str>, SourceHandle), CompilerError> {
        let admitted = self.source_admission(file.path(db), file.text(db))?;
        let bound = self.bind(db)?;
        let source = bound.store().retain_source(
            &self.control,
            bound.root(),
            &admitted.file,
            &admitted.text,
        )?;
        Ok((admitted.file, source))
    }
}

impl<S: BuildHasher> SourceRegistry<S> {
    fn find_file(
        &self,
        budget: &dyn Budget,
        fingerprint: u64,
        file: &str,
    ) -> Result<Option<u32>, CompilerError> {
        for &index in self.file_buckets.candidates(budget, fingerprint)? {
            budget.work(1)?;
            if text_eq(budget, &self.files[index as usize].file, file)? {
                return Ok(Some(index));
            }
        }
        Ok(None)
    }

    fn find_version(
        &self,
        budget: &dyn Budget,
        file: u32,
        text: &str,
    ) -> Result<Option<usize>, CompilerError> {
        for (index, version) in self.files[file as usize].versions.iter().enumerate() {
            budget.work(1)?;
            if text_eq(budget, version, text)? {
                return Ok(Some(index));
            }
        }
        Ok(None)
    }

    fn admit(
        &mut self,
        budget: &CompilerControl,
        path: &str,
        text: &str,
    ) -> Result<AdmittedSource, CompilerError> {
        budget.work(1)?;
        let canonical = crate::project::file_key_with_budget(budget, path)?;
        let file_fingerprint = fingerprint(budget, &self.hasher, &canonical)?;
        let existing_file = self.find_file(budget, file_fingerprint, &canonical)?;
        let existing_version = match existing_file {
            Some(file) => self.find_version(budget, file, text)?,
            None => None,
        };
        if existing_version.is_none() {
            budget.charge(CompilerUsage {
                operation_source_bytes: bytes(budget, text)?,
                ..CompilerUsage::default()
            })?;
        }
        record(budget, 2)?;
        let file_text = match existing_file {
            Some(file) => self.files[file as usize].file.clone(),
            None => {
                record(budget, 2)?;
                retain_text(budget, &canonical)?
            }
        };
        let version_text = match (existing_file, existing_version) {
            (Some(file), Some(version)) => self.files[file as usize].versions[version].clone(),
            _ => retain_text(budget, text)?,
        };
        let file_plan = match existing_file {
            Some(file) => {
                if existing_version.is_none() {
                    let entry = &mut self.files[file as usize];
                    let required = next_len(budget, entry.versions.len())?;
                    reserve_vec(
                        budget,
                        &mut entry.versions,
                        &mut entry.versions_capacity,
                        required,
                    )?;
                }
                FilePlan::Existing(file)
            }
            None => {
                let required = next_len(budget, self.files.len())?;
                u32::try_from(required).map_err(|_| budget.overflow_error())?;
                reserve_vec(budget, &mut self.files, &mut self.files_capacity, required)?;
                let slot = self.file_buckets.reserve(budget, file_fingerprint)?;
                let mut versions = Vec::new();
                let mut versions_capacity = 0;
                reserve_vec(budget, &mut versions, &mut versions_capacity, 1)?;
                FilePlan::Fresh {
                    slot,
                    versions,
                    versions_capacity,
                }
            }
        };
        budget.work(1)?;
        budget.poll()?;
        drop(canonical);
        match file_plan {
            FilePlan::Existing(file) => {
                if existing_version.is_none() {
                    self.files[file as usize]
                        .versions
                        .push(version_text.clone());
                }
            }
            FilePlan::Fresh {
                slot,
                mut versions,
                versions_capacity,
            } => {
                versions.push(version_text.clone());
                let file = u32::try_from(self.files.len()).expect("reserved file indexes fit");
                self.files.push(FileEntry {
                    file: file_text.clone(),
                    versions,
                    versions_capacity,
                });
                self.file_buckets.insert(slot, file);
            }
        }
        Ok(AdmittedSource {
            file: file_text,
            text: version_text,
        })
    }

    #[cfg(test)]
    pub(super) fn counts(&self) -> (usize, u64) {
        (self.files.len(), self.files_capacity)
    }

    #[cfg(test)]
    pub(super) fn version_capacity(&self, file: usize) -> u64 {
        self.files[file].versions_capacity
    }

    #[cfg(test)]
    pub(super) fn admitted_versions(&self, file: usize) -> usize {
        self.files[file].versions.len()
    }
}

pub(super) fn bytes(budget: &dyn Budget, text: &str) -> Result<u64, CompilerError> {
    u64::try_from(text.len()).map_err(|_| budget.overflow_error())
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

#[cfg(test)]
pub(super) mod tests;
