//! Metered interning of shared text: fingerprints select buckets, byte equality decides.

use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::sync::Arc;

use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{
    Budget, Prepaid, RetirementPermit, next_len, reserve_map, reserve_vec, text_eq, u64_len,
};

use super::arena::{Arena, Handle};

pub(super) const FINGERPRINT_BYTES: u64 = 8;
const FINGERPRINT_CHUNK: usize = 64;

pub(super) fn hash_text(
    budget: &dyn Budget,
    state: &mut impl Hasher,
    text: &str,
) -> Result<(), CompilerError> {
    budget.work(1)?;
    state.write_u64(u64_len(budget, text.len())?);
    for chunk in text.as_bytes().chunks(FINGERPRINT_CHUNK) {
        budget.work(u64_len(budget, chunk.len())?)?;
        state.write(chunk);
    }
    Ok(())
}

pub(super) fn fingerprint(
    budget: &dyn Budget,
    hasher: &impl BuildHasher,
    text: &str,
) -> Result<u64, CompilerError> {
    let mut state = hasher.build_hasher();
    hash_text(budget, &mut state, text)?;
    budget.work(1)?;
    Ok(state.finish())
}

struct Bucket<H> {
    values: Vec<H>,
    capacity: u64,
}

/// Admitted room for one more value under one fingerprint.
#[must_use]
pub(super) struct BucketSlot<H> {
    fingerprint: u64,
    fresh: Option<Prepaid<Bucket<H>>>,
}

pub(super) struct Buckets<H> {
    map: HashMap<u64, Bucket<H>>,
    map_capacity: u64,
    values_capacity: u64,
}

impl<H> Default for Buckets<H> {
    fn default() -> Self {
        Self {
            map: HashMap::new(),
            map_capacity: 0,
            values_capacity: 0,
        }
    }
}

impl<H: Copy> Buckets<H> {
    pub(super) fn candidates(
        &self,
        budget: &dyn Budget,
        fingerprint: u64,
    ) -> Result<&[H], CompilerError> {
        budget.lookup(FINGERPRINT_BYTES)?;
        Ok(self
            .map
            .get(&fingerprint)
            .map_or(&[], |bucket| bucket.values.as_slice()))
    }

    pub(super) fn reserve(
        &mut self,
        budget: &dyn Budget,
        fingerprint: u64,
    ) -> Result<BucketSlot<H>, CompilerError> {
        budget.lookup(FINGERPRINT_BYTES)?;
        if let Some(bucket) = self.map.get_mut(&fingerprint) {
            let required = next_len(budget, bucket.values.len())?;
            u32::try_from(required).map_err(|_| budget.overflow_error())?;
            let before = bucket.capacity;
            let reserved = reserve_vec(budget, &mut bucket.values, &mut bucket.capacity, required);
            self.values_capacity += bucket.capacity - before;
            reserved?;
            return Ok(BucketSlot {
                fingerprint,
                fresh: None,
            });
        }
        let required = next_len(budget, self.map.len())?;
        reserve_map(budget, &mut self.map, &mut self.map_capacity, required)?;
        let mut bucket = RetirementPermit::new(budget, 1)?.create(|| Bucket {
            values: Vec::new(),
            capacity: 0,
        });
        let mut capacity = 0;
        reserve_vec(budget, &mut bucket.as_mut().values, &mut capacity, 1)?;
        bucket.as_mut().capacity = capacity;
        Ok(BucketSlot {
            fingerprint,
            fresh: Some(bucket),
        })
    }

    /// Infallible after `reserve`; returns the value's position in its bucket.
    pub(super) fn insert(&mut self, slot: BucketSlot<H>, value: H) -> u32 {
        if let Some(fresh) = slot.fresh {
            let fresh = fresh.into_inner();
            self.values_capacity += fresh.capacity;
            self.map.insert(slot.fingerprint, fresh);
        }
        let bucket = self
            .map
            .get_mut(&slot.fingerprint)
            .expect("reserved bucket is present");
        let position = u32::try_from(bucket.values.len()).expect("reserved positions fit");
        bucket.values.push(value);
        position
    }

    /// Removes one entry; the value moved into its position comes back so its
    /// own record can learn where it now lives.
    pub(super) fn remove(&mut self, fingerprint: u64, position: u32) -> Option<H> {
        let bucket = self.map.get_mut(&fingerprint)?;
        let position = position as usize;
        if position >= bucket.values.len() {
            return None;
        }
        bucket.values.swap_remove(position);
        let moved = bucket.values.get(position).copied();
        if bucket.values.is_empty() {
            self.values_capacity -= bucket.capacity;
            self.map.remove(&fingerprint);
        }
        moved
    }

    pub(super) fn len(&self) -> usize {
        self.map.len()
    }

    /// The map's slots and every bucket's.
    pub(super) fn logical_capacity(&self) -> u64 {
        self.map_capacity + self.values_capacity
    }
}

pub(super) struct Text {
    value: Arc<str>,
    fingerprint: u64,
    position: u32,
}

pub(super) type TextHandle = Handle<Text>;

pub(super) struct Interner<S = RandomState> {
    texts: Arena<Text>,
    buckets: Buckets<TextHandle>,
    hasher: S,
}

impl<S: Default> Default for Interner<S> {
    fn default() -> Self {
        Self {
            texts: Arena::default(),
            buckets: Buckets::default(),
            hasher: S::default(),
        }
    }
}

impl<S: BuildHasher> Interner<S> {
    pub(super) fn fingerprint(
        &self,
        budget: &dyn Budget,
        text: &str,
    ) -> Result<u64, CompilerError> {
        fingerprint(budget, &self.hasher, text)
    }

    pub(super) fn find(
        &self,
        budget: &dyn Budget,
        fingerprint: u64,
        text: &str,
    ) -> Result<Option<TextHandle>, CompilerError> {
        for &handle in self.buckets.candidates(budget, fingerprint)? {
            budget.work(1)?;
            let candidate = self.texts.resolve(budget, handle)?;
            if text_eq(budget, &candidate.value, text)? {
                return Ok(Some(handle));
            }
        }
        Ok(None)
    }

    /// Retains the found handle or inserts the text; the caller owns the result.
    pub(super) fn claim(
        &mut self,
        budget: &dyn Budget,
        fingerprint: u64,
        text: &Arc<str>,
        found: Option<TextHandle>,
    ) -> Result<TextHandle, CompilerError> {
        match found {
            Some(handle) => {
                self.texts.retain(budget, handle)?;
                Ok(handle)
            }
            None => self.insert(budget, fingerprint, text),
        }
    }

    fn insert(
        &mut self,
        budget: &dyn Budget,
        fingerprint: u64,
        text: &Arc<str>,
    ) -> Result<TextHandle, CompilerError> {
        let reserved = self.texts.reserve(budget)?;
        let slot = self.buckets.reserve(budget, fingerprint)?;
        budget.poll()?;
        let handle = self.texts.insert(
            reserved,
            Text {
                value: Arc::clone(text),
                fingerprint,
                position: 0,
            },
        );
        let position = self.buckets.insert(slot, handle);
        self.texts
            .update(handle)
            .expect("inserted text is live")
            .position = position;
        Ok(handle)
    }

    pub(super) fn resolve(
        &self,
        budget: &dyn Budget,
        handle: TextHandle,
    ) -> Result<&Arc<str>, CompilerError> {
        Ok(&self.texts.resolve(budget, handle)?.value)
    }

    pub(super) fn release(&mut self, handle: TextHandle) {
        let Some(freed) = self.texts.release(handle) else {
            return;
        };
        if let Some(moved) = self.buckets.remove(freed.fingerprint, freed.position)
            && let Some(text) = self.texts.update(moved)
        {
            text.position = freed.position;
        }
    }

    pub(super) fn live(&self) -> usize {
        self.texts.live()
    }

    pub(super) fn free_slots(&self) -> usize {
        self.texts.free_slots()
    }

    pub(super) fn buckets(&self) -> usize {
        self.buckets.len()
    }

    pub(super) fn logical_capacity(&self) -> u64 {
        self.texts.logical_capacity() + self.buckets.logical_capacity()
    }
}

#[cfg(test)]
pub(super) mod tests;
