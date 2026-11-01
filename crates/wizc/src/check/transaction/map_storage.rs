use std::cell::{Cell, OnceCell};
use std::collections::HashMap;
use std::hash::Hash;
use std::rc::Rc;

use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{RetirementPermit, reserve_map};
use crate::compiler_control::{CompilerError, LOGICAL_SLOT_BYTES};

#[derive(Default)]
pub(in crate::check) struct MapStorage {
    capacity: Cell<u64>,
    credits: OnceCell<Rc<Cell<usize>>>,
}

impl MapStorage {
    pub(in crate::check) fn settled(&self) -> bool {
        self.issued() == 0
    }

    pub(in crate::check) fn retirement_work_in(
        &self,
        budget: &dyn Budget,
    ) -> Result<u64, CompilerError> {
        budget.work(1)?;
        if !self.settled() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        Ok(u64::from(self.credits.get().is_some()))
    }

    pub(in crate::check) fn prepare_reserve_insertions<K: Eq + Hash, V>(
        &self,
        budget: &dyn Budget,
        values: &mut HashMap<K, V>,
        additional: usize,
    ) -> Result<PreparedMapCapacity<'_>, CompilerError> {
        budget.work(1)?;
        let required = values
            .len()
            .checked_add(self.issued())
            .and_then(|count| count.checked_add(additional))
            .ok_or_else(|| budget.overflow_error())?;
        let initial = self.capacity.get();
        let mut next = initial;
        reserve_map(budget, values, &mut next, required)?;
        Ok(PreparedMapCapacity {
            storage: self,
            initial,
            next,
        })
    }

    pub(in crate::check) fn reserve_insert<K: Eq + Hash, V>(
        &self,
        budget: &dyn Budget,
        values: &mut HashMap<K, V>,
        new_entry: bool,
    ) -> Result<(), CompilerError> {
        self.reserve(budget, values, usize::from(new_entry))
    }

    pub(super) fn reserve_existing<K: Eq + Hash, V>(
        &self,
        budget: &dyn Budget,
        values: &mut HashMap<K, V>,
    ) -> Result<(), CompilerError> {
        self.reserve(budget, values, 0)
    }

    pub(in crate::check) fn prepare_remove<K: Eq + Hash, V>(
        &self,
        budget: &dyn Budget,
        values: &mut HashMap<K, V>,
    ) -> Result<RestoreCredit, CompilerError> {
        self.reserve(budget, values, 1)?;
        if self.credits.get().is_none() {
            budget.nodes(1)?;
            budget.storage(LOGICAL_SLOT_BYTES)?;
            let owner = RetirementPermit::new(budget, 1)?;
            self.credits
                .set(owner.create(|| Rc::new(Cell::new(0))).into_inner())
                .expect("empty map credit owner");
            budget.poll()?;
        }
        budget.storage(LOGICAL_SLOT_BYTES)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let credits = self.credits.get().expect("prepared map credit owner");
        let next = credits
            .get()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let credit = owner
            .create(|| RestoreCredit(Rc::clone(credits)))
            .into_inner();
        credits.set(next);
        budget.poll()?;
        Ok(credit)
    }

    fn issued(&self) -> usize {
        self.credits.get().map_or(0, |credits| credits.get())
    }

    fn reserve<K: Eq + Hash, V>(
        &self,
        budget: &dyn Budget,
        values: &mut HashMap<K, V>,
        additional: usize,
    ) -> Result<(), CompilerError> {
        self.prepare_reserve_insertions(budget, values, additional)
            .map(PreparedMapCapacity::commit)
    }
}

#[must_use]
pub(in crate::check) struct PreparedMapCapacity<'storage> {
    storage: &'storage MapStorage,
    initial: u64,
    next: u64,
}

impl PreparedMapCapacity<'_> {
    pub(in crate::check) fn commit(self) {
        assert_eq!(
            self.storage.capacity.get(),
            self.initial,
            "changed prepared map capacity"
        );
        self.storage.capacity.set(self.next);
    }
}

pub(in crate::check) struct RestoreCredit(Rc<Cell<usize>>);

impl Drop for RestoreCredit {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

#[cfg(test)]
mod tests;
