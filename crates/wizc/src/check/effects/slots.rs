use std::collections::HashMap;

use crate::ast::ExprId;
use crate::check::definitions::rebind::Rebinding;
use crate::check::transaction::retire;
use crate::check::types::materialize::{Controlled, Materializer, Producer};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

use super::FnEffects;

const KEY_BYTES: usize = 8;

/// A bound function slot: the scope body that owns it and its local index.
pub(super) type SlotKey = (Option<ExprId>, u32);

/// What each bound function slot is known to do and what each row variable of the walked body holds.
#[derive(Debug)]
pub struct SlotEffects {
    entries: HashMap<SlotKey, FnEffects>,
    capacity: u64,
    rows: HashMap<u32, FnEffects>,
    rows_capacity: u64,
}

impl SlotEffects {
    pub(super) fn new_in(budget: &dyn Budget) -> Result<Self, CompilerError> {
        Self::new_with(&Controlled(budget))
    }

    pub(super) fn new_with<M: Producer>(meter: &M) -> Result<Self, M::Error> {
        meter.work(1)?;
        meter.nodes(1)?;
        meter.prepay_retirement(2)?;
        let slots = Self {
            entries: HashMap::new(),
            capacity: 0,
            rows: HashMap::new(),
            rows_capacity: 0,
        };
        meter.poll()?;
        Ok(slots)
    }

    pub(super) fn rebound(&self, rebind: &Rebinding<'_>) -> Result<Self, CompilerError> {
        let mut rebound = Self::new_in(rebind.budget)?;
        for ((owner, slot), effects) in &self.entries {
            rebind.budget.work(1)?;
            let owner = owner.map(|owner| rebind.expr(owner)).transpose()?;
            let effects = effects.rebound(rebind)?;
            rebound.absorb_in(rebind.budget, (owner, *slot), &effects)?;
            retire::finish(rebind.budget, effects, Ok(()))?;
        }
        for (row, effects) in &self.rows {
            rebind.budget.work(1)?;
            let effects = effects.rebound(rebind)?;
            rebound.absorb_row_in(rebind.budget, *row, &effects)?;
            retire::finish(rebind.budget, effects, Ok(()))?;
        }
        rebind.budget.poll()?;
        Ok(rebound)
    }

    pub(super) fn effects_in(
        &self,
        budget: &dyn Budget,
        key: &SlotKey,
    ) -> Result<Option<&FnEffects>, CompilerError> {
        self.effects_with(&Controlled(budget), key)
    }

    pub(super) fn effects_with<M: Materializer>(
        &self,
        meter: &M,
        key: &SlotKey,
    ) -> Result<Option<&FnEffects>, M::Error> {
        meter.work(KEY_BYTES + 1)?;
        let found = self.entries.get(key);
        meter.poll()?;
        Ok(found)
    }

    pub(super) fn row_in(
        &self,
        budget: &dyn Budget,
        row: u32,
    ) -> Result<Option<&FnEffects>, CompilerError> {
        budget.work(KEY_BYTES as u64 + 1)?;
        let found = self.rows.get(&row);
        budget.poll()?;
        Ok(found)
    }

    /// Whether folding `found` into the row variable `row` grew it.
    pub(super) fn absorb_row_in(
        &mut self,
        budget: &dyn Budget,
        row: u32,
        found: &FnEffects,
    ) -> Result<bool, CompilerError> {
        let meter = Controlled(budget);
        meter.work(KEY_BYTES + 1)?;
        if let Some(existing) = self.rows.get_mut(&row) {
            return existing.absorb_with(&meter, found, false);
        }
        meter.nodes(1)?;
        meter.grow_map(&mut self.rows, &mut self.rows_capacity, 1)?;
        let mut fresh = FnEffects::new_with(&meter)?;
        let grew = fresh.absorb_with(&meter, found, false)?;
        meter.prepay_retirement(4)?;
        meter.poll()?;
        self.rows.insert(row, fresh);
        Ok(grew)
    }

    /// Whether folding `found` into the slot, created empty if new, grew its summary.
    pub(super) fn absorb_in(
        &mut self,
        budget: &dyn Budget,
        key: SlotKey,
        found: &FnEffects,
    ) -> Result<bool, CompilerError> {
        self.absorb_with(&Controlled(budget), key, found)
    }

    pub(super) fn absorb_with<M: Producer>(
        &mut self,
        meter: &M,
        key: SlotKey,
        found: &FnEffects,
    ) -> Result<bool, M::Error> {
        meter.work(KEY_BYTES + 1)?;
        if let Some(existing) = self.entries.get(&key) {
            let mut next = existing.copy_with(meter)?;
            let grew = next.absorb_with(meter, found, false)?;
            if !grew {
                let retirement = next.retirement_work_with(meter)?;
                meter.work(retirement)?;
                meter.poll()?;
                return Ok(false);
            }
            let retirement = existing.retirement_work_with(meter)?;
            meter.work(retirement)?;
            meter.work(1)?;
            meter.poll()?;
            let existing = self.entries.get_mut(&key).expect("an existing slot");
            *existing = next;
            return Ok(true);
        }

        meter.nodes(1)?;
        meter.grow_map(&mut self.entries, &mut self.capacity, 1)?;
        let mut fresh = FnEffects::new_with(meter)?;
        let grew = fresh.absorb_with(meter, found, false)?;
        meter.work(1)?;
        meter.prepay_retirement(entry_retirement_work(&key))?;
        meter.poll()?;
        assert!(
            self.entries.insert(key, fresh).is_none(),
            "a new bound slot"
        );
        Ok(grew)
    }

    pub(crate) fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        let work = self.retirement_work_with(&Controlled(budget))?;
        u64::try_from(work).map_err(|_| budget.overflow_error())
    }

    pub(super) fn retirement_work_with<M: Materializer>(
        &self,
        meter: &M,
    ) -> Result<usize, M::Error> {
        meter.work(2)?;
        let mut work = 2;
        for (key, effects) in &self.entries {
            let entry = entry_retirement_work(key);
            meter.work(entry)?;
            work = meter.add(work, entry)?;
            work = meter.add(work, effects.retirement_work_with(meter)?)?;
        }
        for effects in self.rows.values() {
            meter.work(4)?;
            work = meter.add(work, 4)?;
            work = meter.add(work, effects.retirement_work_with(meter)?)?;
        }
        meter.poll()?;
        Ok(work)
    }
}

fn entry_retirement_work(key: &SlotKey) -> usize {
    4 + usize::from(key.0.is_some())
}

#[cfg(test)]
mod tests;
