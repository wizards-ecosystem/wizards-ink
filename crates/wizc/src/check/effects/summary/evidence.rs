use std::slice;

use crate::check::types::materialize::{Materializer, Ordinary, Producer, ordinary};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::foreign::evidence::EvidenceEntry;

use super::ordered::{OrderedSet, scalar_compare};

/// The foreign reaches of a callable. A callable with none, which is nearly every one, holds nothing and bills nothing.
#[derive(Debug, Default)]
pub struct EvidenceSet {
    entries: Option<OrderedSet<EvidenceEntry>>,
}

impl EvidenceSet {
    pub fn is_empty(&self) -> bool {
        self.entries.is_none()
    }

    pub fn iter(&self) -> slice::Iter<'_, EvidenceEntry> {
        self.entries.as_ref().map_or([].iter(), OrderedSet::iter)
    }

    pub(in crate::check::effects) fn insert_in(
        &mut self,
        budget: &dyn Budget,
        entry: EvidenceEntry,
    ) -> Result<bool, CompilerError> {
        if self.entries.is_none() {
            self.entries = Some(OrderedSet::new_in(budget)?);
        }
        self.entries
            .as_mut()
            .expect("an entry set was just made")
            .insert_in(budget, entry)
    }

    pub(super) fn copy_with<M: Producer>(&self, meter: &M) -> Result<Self, M::Error> {
        let entries = match &self.entries {
            Some(entries) => Some(entries.copy_with(meter)?),
            None => None,
        };
        Ok(Self { entries })
    }

    pub(super) fn extend_with<M: Producer>(
        &mut self,
        meter: &M,
        other: &Self,
    ) -> Result<bool, M::Error> {
        let Some(other) = &other.entries else {
            return Ok(false);
        };
        if self.entries.is_none() {
            self.entries = Some(OrderedSet::new_with(meter)?);
        }
        self.entries
            .as_mut()
            .expect("an entry set was just made")
            .extend_with(meter, other, scalar_compare)
    }

    pub(super) fn equal_with<M: Materializer>(
        &self,
        meter: &M,
        other: &Self,
    ) -> Result<bool, M::Error> {
        match (&self.entries, &other.entries) {
            (None, None) => Ok(true),
            (Some(left), Some(right)) => left.equal_with(meter, right, scalar_compare),
            _ => Ok(false),
        }
    }

    pub(super) fn retirement_work_with<M: Materializer>(
        &self,
        meter: &M,
    ) -> Result<usize, M::Error> {
        match &self.entries {
            Some(entries) => entries.retirement_work_with(meter),
            None => Ok(0),
        }
    }
}

impl PartialEq for EvidenceSet {
    fn eq(&self, other: &Self) -> bool {
        self.iter().eq(other.iter())
    }
}

impl Eq for EvidenceSet {}

impl Clone for EvidenceSet {
    fn clone(&self) -> Self {
        ordinary(self.copy_with(&Ordinary))
    }
}

impl<'set> IntoIterator for &'set EvidenceSet {
    type Item = &'set EvidenceEntry;
    type IntoIter = slice::Iter<'set, EvidenceEntry>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}
