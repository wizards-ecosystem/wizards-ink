use std::collections::HashMap;

use crate::ast::ExprId;
use crate::check::transaction::retire::add;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{Budget, reserve_map};

use super::FnEffects;

/// A bound function slot: the scope body that owns it and its local index.
pub type SlotKey = (Option<ExprId>, u32);

const KEY_BYTES: u64 = 8;

/// What every bound function slot is known to do, owned by one walk.
pub struct SlotEffects {
    entries: HashMap<SlotKey, FnEffects>,
    capacity: u64,
}

impl SlotEffects {
    pub(crate) fn new_in(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.work(1)?;
        budget.nodes(1)?;
        budget.poll()?;
        Ok(Self {
            entries: HashMap::new(),
            capacity: 0,
        })
    }

    pub(crate) fn get_in(
        &self,
        budget: &dyn Budget,
        key: &SlotKey,
    ) -> Result<Option<&FnEffects>, CompilerError> {
        budget.lookup(KEY_BYTES)?;
        budget.poll()?;
        Ok(self.entries.get(key))
    }

    /// Folds `found` into the slot's summary, creating the slot empty first.
    /// Reports whether the summary grew.
    pub(crate) fn absorb_in(
        &mut self,
        budget: &dyn Budget,
        key: SlotKey,
        found: &FnEffects,
    ) -> Result<bool, CompilerError> {
        budget.lookup(KEY_BYTES)?;
        if let Some(existing) = self.entries.get_mut(&key) {
            return existing.absorb_in(budget, found);
        }
        let required = self
            .entries
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_map(budget, &mut self.entries, &mut self.capacity, required)?;
        let mut fresh = FnEffects::new_in(budget)?;
        let grew = fresh.absorb_in(budget, found)?;
        budget.work(1)?;
        self.entries.insert(key, fresh);
        Ok(grew)
    }

    pub(crate) fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        let mut work = 1;
        for effects in self.entries.values() {
            work = add(budget, work, 1)?;
            work = add(budget, work, effects.retirement_work_in(budget)?)?;
        }
        Ok(work)
    }
}
