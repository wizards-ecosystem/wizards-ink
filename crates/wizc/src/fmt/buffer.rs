use std::ops::{Deref, DerefMut};

use super::{Budget, FResult};
use crate::compiler_control::materialize::reserve_vec;

#[derive(Debug)]
pub(super) struct Buffer<T> {
    values: Vec<T>,
    capacity: u64,
}

impl<T> Buffer<T> {
    pub(super) fn new() -> Self {
        Self {
            values: Vec::new(),
            capacity: 0,
        }
    }

    pub(super) fn from_iter(
        meter: &dyn Budget,
        items: impl IntoIterator<Item = T>,
    ) -> FResult<Self> {
        let mut values = Self::new();
        values.extend(meter, items)?;
        Ok(values)
    }

    pub(super) fn from_records(
        meter: &dyn Budget,
        items: impl IntoIterator<Item = T>,
    ) -> FResult<Self> {
        let mut values = Self::new();
        values.extend_records(meter, items)?;
        Ok(values)
    }

    pub(super) fn push(&mut self, meter: &dyn Budget, value: T) -> FResult<()> {
        meter.work(1)?;
        let required = self
            .values
            .len()
            .checked_add(1)
            .ok_or_else(|| meter.overflow_error())?;
        self.reserve(meter, required)?;
        self.values.push(value);
        Ok(())
    }

    pub(super) fn push_record(&mut self, meter: &dyn Budget, value: T) -> FResult<()> {
        meter.nodes(1)?;
        self.push(meter, value)
    }

    pub(super) fn reserve(&mut self, meter: &dyn Budget, required: usize) -> FResult<()> {
        reserve_vec(meter, &mut self.values, &mut self.capacity, required)
    }

    pub(super) fn extend(
        &mut self,
        meter: &dyn Budget,
        items: impl IntoIterator<Item = T>,
    ) -> FResult<()> {
        self.extend_kind(meter, items, false)
    }

    pub(super) fn extend_records(
        &mut self,
        meter: &dyn Budget,
        items: impl IntoIterator<Item = T>,
    ) -> FResult<()> {
        self.extend_kind(meter, items, true)
    }

    fn extend_kind(
        &mut self,
        meter: &dyn Budget,
        items: impl IntoIterator<Item = T>,
        records: bool,
    ) -> FResult<()> {
        let mut items = items.into_iter();
        loop {
            meter.work(1)?;
            let Some(value) = items.next() else { break };
            if records {
                meter.nodes(1)?;
            }
            self.push(meter, value)?;
        }
        Ok(())
    }

    pub(super) fn pop(&mut self) -> Option<T> {
        self.values.pop()
    }
    pub(super) fn into_vec(self) -> Vec<T> {
        self.values
    }

    pub(super) fn truncate(&mut self, length: usize) {
        self.values.truncate(length);
    }

    pub(super) fn remove(&mut self, meter: &dyn Budget, index: usize) -> FResult<T> {
        meter.work((self.values.len() - index) as u64)?;
        Ok(self.values.remove(index))
    }

    pub(super) fn reverse(&mut self, meter: &dyn Budget) -> FResult<()> {
        meter.work(self.values.len() as u64)?;
        self.values.reverse();
        Ok(())
    }

    pub(super) fn find_map<U>(
        &self,
        meter: &dyn Budget,
        mut map: impl FnMut(&T) -> Option<U>,
    ) -> FResult<Option<U>> {
        for value in &self.values {
            meter.work(1)?;
            if let Some(found) = map(value) {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }
}

impl<T> Deref for Buffer<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.values
    }
}

impl<T> DerefMut for Buffer<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        &mut self.values
    }
}

impl<T> IntoIterator for Buffer<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;
    fn into_iter(self) -> Self::IntoIter {
        self.values.into_iter()
    }
}
