use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::sync::Arc;

use crate::compiler_control::materialize::{Budget, next_len, reserve_map, reserve_vec, text_eq};
use crate::compiler_control::{CompilerError, CompilerUsage, LOGICAL_SLOT_BYTES};
use crate::db::accounting::SourceHandle;
use crate::db::intern::{BucketSlot, Buckets, fingerprint};
use crate::db::root::Owned;
use crate::db::{Db, SourceFile};

use super::{Request, RequestLease};

/// One admitted source: the canonical file it belongs to and its exact text.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(in crate::db) struct AdmittedSource {
    pub(in crate::db) file: Arc<str>,
    pub(in crate::db) text: Arc<str>,
}

#[derive(Default)]
pub(super) struct SourceRegistry<S = RandomState> {
    files: Vec<FileEntry>,
    files_capacity: u64,
    file_buckets: Buckets<u32>,
    hasher: S,
    immutable: HashMap<(usize, usize, bool), ImmutableSource>,
    immutable_capacity: u64,
}

impl<S: BuildHasher> SourceRegistry<S> {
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

    fn admit_immutable(
        &mut self,
        budget: &dyn Budget,
        path: Arc<str>,
        text: Arc<str>,
        canonical: bool,
    ) -> Result<AdmittedSource, CompilerError> {
        let key = (
            Arc::as_ptr(&path).cast::<()>() as usize,
            Arc::as_ptr(&text).cast::<()>() as usize,
            canonical,
        );
        budget.lookup(17)?;
        if let Some(existing) = self.immutable.get(&key) {
            if !Arc::ptr_eq(&existing.path, &path) || !Arc::ptr_eq(&existing.text, &text) {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
            record(budget, 2)?;
            budget.poll()?;
            return Ok(existing.admitted.clone());
        }
        let admitted = if canonical {
            self.admit_key(budget, &path, &text, Some(&text))?
        } else {
            let key = crate::project::file_key_with_budget(budget, &path)?;
            self.admit_key(budget, &key, &text, Some(&text))?
        };
        let required = next_len(budget, self.immutable.len())?;
        reserve_map(
            budget,
            &mut self.immutable,
            &mut self.immutable_capacity,
            required,
        )?;
        record(budget, 4)?;
        record(budget, 2)?;
        budget.poll()?;
        self.immutable.insert(
            key,
            ImmutableSource {
                path,
                text,
                admitted: admitted.clone(),
            },
        );
        Ok(admitted)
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
        budget: &dyn Budget,
        path: &str,
        text: &str,
    ) -> Result<AdmittedSource, CompilerError> {
        let key = crate::project::file_key_with_budget(budget, path)?;
        self.admit_key(budget, &key, text, None)
    }

    /// Admits `text` as a version of the file whose key is `key`.
    fn admit_key(
        &mut self,
        budget: &dyn Budget,
        key: &str,
        text: &str,
        owned: Option<&Arc<str>>,
    ) -> Result<AdmittedSource, CompilerError> {
        budget.work(1)?;
        let file_fingerprint = fingerprint(budget, &self.hasher, key)?;
        let existing_file =
            find_file(budget, &self.file_buckets, file_fingerprint, key, |index| {
                &self.files[index as usize].file
            })?;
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
            Some(file) => Arc::clone(&self.files[file as usize].file),
            None => {
                record(budget, 2)?;
                retain_text(budget, key)?
            }
        };
        let version_text = match (existing_file, existing_version) {
            (Some(file), Some(version)) => Arc::clone(&self.files[file as usize].versions[version]),
            _ => match owned {
                Some(text) => Arc::clone(text),
                None => retain_text(budget, text)?,
            },
        };
        let new_version = existing_version.is_none();
        let file_plan = self.reserve_file(budget, existing_file, new_version, file_fingerprint)?;
        budget.work(1)?;
        budget.poll()?;
        self.commit(file_plan, new_version, &file_text, &version_text);
        Ok(AdmittedSource {
            file: file_text,
            text: version_text,
        })
    }

    fn reserve_file(
        &mut self,
        budget: &dyn Budget,
        existing_file: Option<u32>,
        new_version: bool,
        file_fingerprint: u64,
    ) -> Result<FilePlan, CompilerError> {
        let Some(file) = existing_file else {
            let required = next_len(budget, self.files.len())?;
            u32::try_from(required).map_err(|_| budget.overflow_error())?;
            reserve_vec(budget, &mut self.files, &mut self.files_capacity, required)?;
            let slot = self.file_buckets.reserve(budget, file_fingerprint)?;
            let mut versions = Vec::new();
            let mut versions_capacity = 0;
            reserve_vec(budget, &mut versions, &mut versions_capacity, 1)?;
            return Ok(FilePlan::Fresh {
                slot,
                versions,
                versions_capacity,
            });
        };
        if new_version {
            let entry = &mut self.files[file as usize];
            let required = next_len(budget, entry.versions.len())?;
            reserve_vec(
                budget,
                &mut entry.versions,
                &mut entry.versions_capacity,
                required,
            )?;
        }
        Ok(FilePlan::Existing(file))
    }

    fn commit(
        &mut self,
        file_plan: FilePlan,
        new_version: bool,
        file_text: &Arc<str>,
        version_text: &Arc<str>,
    ) {
        match file_plan {
            FilePlan::Existing(file) => {
                if new_version {
                    self.files[file as usize]
                        .versions
                        .push(Arc::clone(version_text));
                }
            }
            FilePlan::Fresh {
                slot,
                mut versions,
                versions_capacity,
            } => {
                versions.push(Arc::clone(version_text));
                let file = u32::try_from(self.files.len()).expect("reserved file indexes fit");
                self.files.push(FileEntry {
                    file: Arc::clone(file_text),
                    versions,
                    versions_capacity,
                });
                self.file_buckets.insert(slot, file);
            }
        }
    }
}

struct ImmutableSource {
    path: Arc<str>,
    text: Arc<str>,
    admitted: AdmittedSource,
}

struct FileEntry {
    file: Arc<str>,
    versions: Vec<Arc<str>>,
    versions_capacity: u64,
}

enum FilePlan {
    Existing(u32),
    Fresh {
        slot: BucketSlot<u32>,
        versions: Vec<Arc<str>>,
        versions_capacity: u64,
    },
}

impl Request {
    pub(in crate::db) fn source_admission(
        &self,
        path: &str,
        text: &str,
    ) -> Result<AdmittedSource, CompilerError> {
        self.admitting(text)?.admit(&self.control, path, text)
    }

    pub(in crate::db::operation) fn immutable_source_admission(
        &self,
        path: Arc<str>,
        text: Arc<str>,
    ) -> Result<AdmittedSource, CompilerError> {
        self.admitting(&text)?
            .admit_immutable(&self.control, path, text, false)
    }

    /// Admits `file`, makes the request's root in `db` an owner, and returns its canonical file.
    pub(in crate::db) fn admit_source_input(
        &self,
        db: &dyn Db,
        file: SourceFile,
    ) -> Result<Arc<str>, CompilerError> {
        let (key, text) = db.arena_store().resolve_source(&self.control, file.0)?;
        let admitted = self
            .admitting(&text)?
            .admit_immutable(&self.control, key, text, true)?;
        let bound = self.bind(db)?;
        bound
            .store()
            .adopt(&self.control, bound.root(), Owned::Source(file.0))?;
        Ok(admitted.file)
    }

    /// Admits `path` and `text` and interns their source version under the request's root.
    pub(in crate::db) fn retain_source_input(
        &self,
        db: &dyn Db,
        path: &str,
        text: &str,
    ) -> Result<SourceHandle, CompilerError> {
        let admitted = self.source_admission(path, text)?;
        let bound = self.bind(db)?;
        bound
            .store()
            .retain_source(&self.control, bound.root(), &admitted.file, &admitted.text)
    }

    /// The source registry, leased to admit `text`.
    fn admitting(&self, text: &str) -> Result<RequestLease<'_, SourceRegistry>, CompilerError> {
        self.poll()?;
        self.control
            .check_source_bytes(bytes(&self.control, text)?)?;
        self.source_registry()
    }

    fn source_registry(&self) -> Result<RequestLease<'_, SourceRegistry>, CompilerError> {
        RequestLease::take(&self.control, &self.sources)
    }
}

pub(super) fn find_file<'files>(
    budget: &dyn Budget,
    buckets: &Buckets<u32>,
    fingerprint: u64,
    file: &str,
    file_text: impl Fn(u32) -> &'files Arc<str>,
) -> Result<Option<u32>, CompilerError> {
    for &index in buckets.candidates(budget, fingerprint)? {
        budget.work(1)?;
        if text_eq(budget, file_text(index), file)? {
            return Ok(Some(index));
        }
    }
    Ok(None)
}

pub(super) fn record(budget: &dyn Budget, references: u64) -> Result<(), CompilerError> {
    budget.work(1)?;
    budget.nodes(1)?;
    budget.storage(
        references
            .checked_mul(LOGICAL_SLOT_BYTES)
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

pub(super) fn bytes(budget: &dyn Budget, text: &str) -> Result<u64, CompilerError> {
    u64::try_from(text.len()).map_err(|_| budget.overflow_error())
}

#[cfg(test)]
pub(super) mod tests;
