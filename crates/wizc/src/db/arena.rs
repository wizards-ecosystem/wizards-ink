//! Generational record slots with explicit owner counts.

use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;

use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{Budget, RetirementPermit, next_len, reserve_vec};

const RELEASE_WORK: u64 = 1;

/// A slot and the generation it was issued for; only that scalar pair is identity.
pub(super) struct Handle<T> {
    slot: u32,
    generation: u32,
    record: PhantomData<fn() -> T>,
}

impl<T> Handle<T> {
    fn new(slot: u32, generation: u32) -> Self {
        Self {
            slot,
            generation,
            record: PhantomData,
        }
    }
}

impl<T> Clone for Handle<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Handle<T> {}

impl<T> PartialEq for Handle<T> {
    fn eq(&self, other: &Self) -> bool {
        self.slot == other.slot && self.generation == other.generation
    }
}

impl<T> Eq for Handle<T> {}

impl<T> Hash for Handle<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.slot.hash(state);
        self.generation.hash(state);
    }
}

impl<T> fmt::Debug for Handle<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Handle({}@{})", self.slot, self.generation)
    }
}

struct Record<T> {
    generation: u32,
    owners: u32,
    value: Option<T>,
}

/// Admitted capacity for one more record, consumed by the insertion it paid for.
#[must_use]
pub(super) struct Reserved(RetirementPermit);

pub(super) struct Arena<T> {
    records: Vec<Record<T>>,
    capacity: u64,
    free: Vec<u32>,
    free_capacity: u64,
    live: usize,
}

impl<T> Arena<T> {
    pub(super) fn live(&self) -> usize {
        self.live
    }

    pub(super) fn free_slots(&self) -> usize {
        self.free.len()
    }

    /// The record slots and the free list's slots reserved.
    pub(super) fn logical_capacity(&self) -> u64 {
        self.capacity + self.free_capacity
    }

    /// Admits one insertion: record growth, the free list that must later take
    /// the slot back without allocating, and the release itself.
    pub(super) fn reserve(&mut self, budget: &dyn Budget) -> Result<Reserved, CompilerError> {
        let required = if self.free.is_empty() {
            next_len(budget, self.records.len())?
        } else {
            self.records.len()
        };
        u32::try_from(required).map_err(|_| budget.overflow_error())?;
        reserve_vec(budget, &mut self.records, &mut self.capacity, required)?;
        reserve_vec(budget, &mut self.free, &mut self.free_capacity, required)?;
        Ok(Reserved(RetirementPermit::new(budget, RELEASE_WORK)?))
    }

    pub(super) fn insert(&mut self, reserved: Reserved, value: T) -> Handle<T> {
        let value = reserved.0.create(|| value).into_inner();
        self.live += 1;
        if let Some(slot) = self.free.pop() {
            let record = &mut self.records[slot as usize];
            record.owners = 1;
            record.value = Some(value);
            return Handle::new(slot, record.generation);
        }
        let slot = u32::try_from(self.records.len()).expect("reserved slots fit the handle width");
        self.records.push(Record {
            generation: 1,
            owners: 1,
            value: Some(value),
        });
        Handle::new(slot, 1)
    }

    pub(super) fn resolve(
        &self,
        budget: &dyn Budget,
        handle: Handle<T>,
    ) -> Result<&T, CompilerError> {
        budget.work(1)?;
        self.get(handle)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))
    }

    pub(super) fn retain(
        &mut self,
        budget: &dyn Budget,
        handle: Handle<T>,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        let Some(record) = self.record_mut(handle) else {
            return Err(budget.stop_error(CompilerError::Invalidated));
        };
        let owners = record
            .owners
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        RetirementPermit::new(budget, RELEASE_WORK)?
            .create(|| record.owners = owners)
            .into_inner();
        Ok(())
    }

    /// Unmetered access for bookkeeping the budget already admitted: bucket
    /// positions, root membership and published cells.
    pub(super) fn update(&mut self, handle: Handle<T>) -> Option<&mut T> {
        self.record_mut(handle)
            .and_then(|record| record.value.as_mut())
    }

    pub(super) fn get(&self, handle: Handle<T>) -> Option<&T> {
        self.records
            .get(handle.slot as usize)
            .filter(|record| record.generation == handle.generation)
            .and_then(|record| record.value.as_ref())
    }

    /// Drops one owner; the freed value comes back so its own handles can be released.
    pub(super) fn release(&mut self, handle: Handle<T>) -> Option<T> {
        let record = self.record_mut(handle)?;
        record.owners = record.owners.saturating_sub(1);
        if record.owners != 0 {
            return None;
        }
        let value = record.value.take();
        let reusable = match record.generation.checked_add(1) {
            Some(next) => {
                record.generation = next;
                true
            }
            None => {
                record.generation = 0;
                false
            }
        };
        self.live -= 1;
        if reusable {
            self.free.push(handle.slot);
        }
        value
    }

    fn record_mut(&mut self, handle: Handle<T>) -> Option<&mut Record<T>> {
        self.records
            .get_mut(handle.slot as usize)
            .filter(|record| record.generation == handle.generation && record.value.is_some())
    }
}

impl<T> Default for Arena<T> {
    fn default() -> Self {
        Self {
            records: Vec::new(),
            capacity: 0,
            free: Vec::new(),
            free_capacity: 0,
            live: 0,
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
