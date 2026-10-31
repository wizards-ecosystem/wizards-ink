use std::collections::HashMap;

use super::{Ty, Unifier, UnifierCheckpoint};
use crate::check::transaction::retire::add;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{Budget, RetirementPermit, reserve_map};

struct Restored<'a> {
    values: HashMap<u32, Option<&'a Ty>>,
    capacity: u64,
}

impl<'a> Restored<'a> {
    fn new_in(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.nodes(1)?;
        Ok(RetirementPermit::new(budget, 1)?
            .create(|| Self {
                values: HashMap::new(),
                capacity: 0,
            })
            .into_inner())
    }

    fn get(&self, var: &u32, budget: &dyn Budget) -> Result<Option<Option<&'a Ty>>, CompilerError> {
        budget.lookup(4)?;
        Ok(self.values.get(var).copied())
    }

    fn remember(
        &mut self,
        var: u32,
        old: Option<&'a Ty>,
        seen: bool,
        budget: &dyn Budget,
    ) -> Result<(), CompilerError> {
        if seen {
            budget.lookup(4)?;
            budget.work(1)?;
            budget.poll()?;
            *self
                .values
                .get_mut(&var)
                .expect("a previously restored binding") = old;
            return Ok(());
        }

        budget.nodes(1)?;
        let required = self
            .values
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_map(budget, &mut self.values, &mut self.capacity, required)?;
        let entry = RetirementPermit::new(budget, 3)?.create(|| (var, old));
        budget.lookup(4)?;
        budget.work(1)?;
        budget.poll()?;
        let (var, old) = entry.into_inner();
        assert!(
            self.values.insert(var, old).is_none(),
            "a fresh restored binding"
        );
        Ok(())
    }

    fn finish<R>(
        self,
        budget: &dyn Budget,
        result: Result<R, CompilerError>,
    ) -> Result<R, CompilerError> {
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                let stopped = budget.poll();
                drop(self);
                stopped?;
                return Err(error);
            }
        };
        let retirement = (|| {
            budget.poll()?;
            budget.work(1)?;
            let entries = u64::try_from(self.values.len())
                .map_err(|_| budget.overflow_error())?
                .checked_mul(3)
                .ok_or_else(|| budget.overflow_error())?;
            budget.work(entries)?;
            budget.poll()
        })();
        drop(self);
        retirement?;
        Ok(result)
    }
}

fn binding_work(binding: Option<&Ty>, budget: &dyn Budget) -> Result<u64, CompilerError> {
    budget.work(1)?;
    match binding {
        Some(ty) => add(budget, 1, ty.retirement_work_in(budget)?),
        None => Ok(1),
    }
}

pub(super) fn work(
    unifier: &Unifier,
    checkpoint: &UnifierCheckpoint,
    rollback: bool,
    budget: &dyn Budget,
) -> Result<u64, CompilerError> {
    budget.work(1)?;
    if checkpoint.depth == 0
        || unifier.transactions != checkpoint.depth
        || checkpoint.bindings > unifier.bindings.len()
        || checkpoint.trail > unifier.trail.len()
        || checkpoint.row_trail > unifier.row_trail.len()
    {
        return Err(budget.stop_error(CompilerError::Invalidated));
    }
    // The selected dispatch consumes one checkpoint record.
    let mut future = 2;
    if rollback {
        let mut restored = Restored::new_in(budget)?;
        let inspected = (|| {
            for index in (checkpoint.trail..unifier.trail.len()).rev() {
                budget.work(1)?;
                let (var, old) = &unifier.trail[index];
                let (current, seen) = match restored.get(var, budget)? {
                    Some(current) => (current, true),
                    None => (
                        unifier
                            .bindings
                            .get(*var as usize)
                            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?
                            .variable(),
                        false,
                    ),
                };
                // Pop the trail record, assign its old value, and dispose the overwritten Option.
                future = add(budget, future, 2)?;
                future = add(budget, future, binding_work(current, budget)?)?;
                restored.remember(*var, old.as_ref(), seen, budget)?;
            }
            for _ in checkpoint.row_trail..unifier.row_trail.len() {
                budget.work(1)?;
                future = add(budget, future, 3)?;
            }
            for index in checkpoint.bindings..unifier.bindings.len() {
                budget.work(1)?;
                if let super::unifier::Slot::Term { ty, previous, .. } = &unifier.bindings[index] {
                    future = add(budget, future, 8 + u64::from(previous.is_none()) * 2)?;
                    future = add(budget, future, ty.retirement_work_in(budget)?)?;
                    continue;
                }
                if let super::unifier::Slot::Row(row) = &unifier.bindings[index] {
                    future = add(
                        budget,
                        future,
                        1 + row.as_ref().map_or(0, |row| row.retirement_work()) as u64,
                    )?;
                    continue;
                }
                let var = u32::try_from(index).map_err(|_| budget.overflow_error())?;
                let binding = match restored.get(&var, budget)? {
                    Some(binding) => binding,
                    None => unifier.bindings[index].variable(),
                };
                future = add(budget, future, binding_work(binding, budget)?)?;
            }
            Ok(())
        })();
        restored.finish(budget, inspected)?;
    } else if checkpoint.depth == 1 {
        for index in 0..unifier.trail.len() {
            budget.work(1)?;
            let (_, binding) = &unifier.trail[index];
            future = add(budget, future, 2)?;
            future = add(budget, future, binding_work(binding.as_ref(), budget)?)?;
        }
        for _ in 0..unifier.row_trail.len() {
            budget.work(1)?;
            future = add(budget, future, 3)?;
        }
    }
    budget.poll()?;
    Ok(future)
}

#[cfg(test)]
mod tests;
