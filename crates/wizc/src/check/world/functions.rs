use std::fmt;
use std::ops::Deref;

use super::super::types::materialize::{Controlled, Materializer, Ordinary, Producer, ordinary};
use super::FnId;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

#[cfg(test)]
mod tests;

pub struct FunctionSet {
    ids: Vec<FnId>,
    capacity: u64,
}

impl FunctionSet {
    pub fn new() -> Self {
        ordinary(Self::new_for(&Ordinary))
    }

    pub(in crate::check) fn new_for<M: Producer>(meter: &M) -> Result<Self, M::Error> {
        meter.work(1)?;
        meter.nodes(1)?;
        meter.prepay_retirement(2)?;
        Ok(Self {
            ids: Vec::new(),
            capacity: 0,
        })
    }

    pub(in crate::check) fn push_for<M: Producer>(
        &mut self,
        meter: &M,
        make: impl FnOnce() -> FnId,
    ) -> Result<(), M::Error> {
        meter.work(1)?;
        meter.nodes(1)?;
        meter.grow(&mut self.ids, &mut self.capacity, 1)?;
        meter.prepay_retirement(1)?;
        let id = make();
        meter.poll()?;
        self.ids.push(id);
        Ok(())
    }

    pub fn push(&mut self, id: FnId) {
        ordinary(self.push_for(&Ordinary, || id));
    }

    pub(crate) fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        self.copy_for(&Controlled(budget))
    }

    pub(in crate::check) fn copy_for<M: Producer>(&self, meter: &M) -> Result<Self, M::Error> {
        let mut result = Self::new_for(meter)?;
        for id in &self.ids {
            meter.work(1)?;
            result.push_for(meter, || *id)?;
        }
        meter.poll()?;
        Ok(result)
    }

    pub(in crate::check) fn prepare_drop<M: Materializer>(
        &self,
        meter: &M,
    ) -> Result<(), M::Error> {
        meter.work(2)?;
        meter.work(self.ids.len())?;
        meter.poll()
    }
}

impl Default for FunctionSet {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for FunctionSet {
    fn clone(&self) -> Self {
        ordinary(self.copy_for(&Ordinary))
    }
}

impl PartialEq for FunctionSet {
    fn eq(&self, other: &Self) -> bool {
        self.ids == other.ids
    }
}

impl Eq for FunctionSet {}

impl fmt::Debug for FunctionSet {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.ids.fmt(formatter)
    }
}

impl Deref for FunctionSet {
    type Target = [FnId];

    fn deref(&self) -> &Self::Target {
        &self.ids
    }
}

impl IntoIterator for FunctionSet {
    type Item = FnId;
    type IntoIter = std::vec::IntoIter<FnId>;

    fn into_iter(self) -> Self::IntoIter {
        self.ids.into_iter()
    }
}

impl<'function_set> IntoIterator for &'function_set FunctionSet {
    type Item = &'function_set FnId;
    type IntoIter = std::slice::Iter<'function_set, FnId>;

    fn into_iter(self) -> Self::IntoIter {
        self.ids.iter()
    }
}

impl FromIterator<FnId> for FunctionSet {
    fn from_iter<T: IntoIterator<Item = FnId>>(iter: T) -> Self {
        let mut result = Self::new();
        for id in iter {
            result.push(id);
        }
        result
    }
}
