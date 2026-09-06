use std::cell::{Cell, OnceCell};
use std::collections::HashMap;
use std::hash::Hash;
use std::rc::Rc;

use crate::compiler_control::materialize::{Budget, reserve_map};
use crate::compiler_control::{CompilerError, LOGICAL_SLOT_BYTES};

#[derive(Default)]
pub(in crate::check) struct MapStorage {
    capacity: Cell<u64>,
    credits: OnceCell<Rc<Cell<usize>>>,
}

pub(super) struct RestoreCredit(Rc<Cell<usize>>);

impl Drop for RestoreCredit {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

impl MapStorage {
    fn issued(&self) -> usize {
        self.credits.get().map_or(0, |credits| credits.get())
    }

    fn reserve<K: Eq + Hash, V>(
        &self,
        budget: &dyn Budget,
        values: &mut HashMap<K, V>,
        additional: usize,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        let required = values
            .len()
            .checked_add(self.issued())
            .and_then(|count| count.checked_add(additional))
            .ok_or_else(|| budget.overflow_error())?;
        let mut capacity = self.capacity.get();
        let result = reserve_map(budget, values, &mut capacity, required);
        self.capacity.set(capacity);
        result
    }

    pub(in crate::check) fn reserve_insert<K: Eq + Hash, V>(
        &self,
        budget: &dyn Budget,
        values: &mut HashMap<K, V>,
        new_entry: bool,
    ) -> Result<(), CompilerError> {
        self.reserve(budget, values, usize::from(new_entry))
    }

    pub(in crate::check) fn reserve_existing<K: Eq + Hash, V>(
        &self,
        budget: &dyn Budget,
        values: &mut HashMap<K, V>,
    ) -> Result<(), CompilerError> {
        self.reserve(budget, values, 0)
    }

    pub(super) fn prepare_remove<K: Eq + Hash, V>(
        &self,
        budget: &dyn Budget,
        values: &mut HashMap<K, V>,
    ) -> Result<RestoreCredit, CompilerError> {
        self.reserve(budget, values, 1)?;
        if self.credits.get().is_none() {
            budget.nodes(1)?;
            budget.storage(LOGICAL_SLOT_BYTES)?;
            budget.poll()?;
            self.credits
                .set(Rc::new(Cell::new(0)))
                .expect("empty map credit owner");
            budget.poll()?;
        }
        budget.storage(LOGICAL_SLOT_BYTES)?;
        budget.poll()?;
        let credits = self.credits.get().expect("prepared map credit owner");
        let next = credits
            .get()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let credit = RestoreCredit(Rc::clone(credits));
        credits.set(next);
        Ok(credit)
    }
}

#[cfg(test)]
mod tests;
