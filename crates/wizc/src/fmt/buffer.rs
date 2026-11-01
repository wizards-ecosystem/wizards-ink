use std::ops::{Deref, DerefMut};

use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::reserve_vec;

use super::Budget;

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
        budget: &dyn Budget,
        items: impl IntoIterator<Item = T>,
    ) -> Result<Self, CompilerError> {
        let mut values = Self::new();
        values.extend(budget, items)?;
        Ok(values)
    }

    pub(super) fn from_records(
        budget: &dyn Budget,
        items: impl IntoIterator<Item = T>,
    ) -> Result<Self, CompilerError> {
        let mut values = Self::new();
        values.extend_records(budget, items)?;
        Ok(values)
    }

    pub(super) fn push(&mut self, budget: &dyn Budget, value: T) -> Result<(), CompilerError> {
        budget.work(1)?;
        let required = self
            .values
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        self.reserve(budget, required)?;
        self.values.push(value);
        Ok(())
    }

    pub(super) fn push_record(
        &mut self,
        budget: &dyn Budget,
        value: T,
    ) -> Result<(), CompilerError> {
        budget.nodes(1)?;
        self.push(budget, value)
    }

    pub(super) fn reserve(
        &mut self,
        budget: &dyn Budget,
        required: usize,
    ) -> Result<(), CompilerError> {
        reserve_vec(budget, &mut self.values, &mut self.capacity, required)
    }

    pub(super) fn extend(
        &mut self,
        budget: &dyn Budget,
        items: impl IntoIterator<Item = T>,
    ) -> Result<(), CompilerError> {
        self.extend_kind(budget, items, false)
    }

    pub(super) fn extend_records(
        &mut self,
        budget: &dyn Budget,
        items: impl IntoIterator<Item = T>,
    ) -> Result<(), CompilerError> {
        self.extend_kind(budget, items, true)
    }

    pub(super) fn pop(&mut self) -> Option<T> {
        self.values.pop()
    }

    pub(super) fn truncate(&mut self, length: usize) {
        self.values.truncate(length);
    }

    pub(super) fn remove(&mut self, budget: &dyn Budget, index: usize) -> Result<T, CompilerError> {
        budget.work((self.values.len() - index) as u64)?;
        Ok(self.values.remove(index))
    }

    pub(super) fn reverse(&mut self, budget: &dyn Budget) -> Result<(), CompilerError> {
        budget.work(self.values.len() as u64)?;
        self.values.reverse();
        Ok(())
    }

    pub(super) fn find_map<U>(
        &self,
        budget: &dyn Budget,
        mut map: impl FnMut(&T) -> Option<U>,
    ) -> Result<Option<U>, CompilerError> {
        for value in &self.values {
            budget.work(1)?;
            if let Some(found) = map(value) {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    fn extend_kind(
        &mut self,
        budget: &dyn Budget,
        items: impl IntoIterator<Item = T>,
        records: bool,
    ) -> Result<(), CompilerError> {
        let mut items = items.into_iter();
        loop {
            budget.work(1)?;
            let Some(value) = items.next() else { break };
            if records {
                budget.nodes(1)?;
            }
            self.push(budget, value)?;
        }
        Ok(())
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
