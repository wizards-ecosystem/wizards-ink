use std::collections::HashMap;

use super::{Ty, Unifier, UnifierCheckpoint};
use crate::check::transaction::retire::{Retirement, add};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{Budget, reserve_map};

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
    {
        return Err(budget.stop_error(CompilerError::Invalidated));
    }
    // The selected dispatch consumes one checkpoint record.
    let mut future = 2;
    if rollback {
        let mut restored = HashMap::<u32, &Option<Ty>>::new();
        let mut capacity = 0;
        for index in (checkpoint.trail..unifier.trail.len()).rev() {
            budget.work(1)?;
            let (var, old) = &unifier.trail[index];
            budget.lookup(4)?;
            let (current, seen) = match restored.get(var) {
                Some(current) => (*current, true),
                None => (
                    unifier
                        .bindings
                        .get(*var as usize)
                        .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?,
                    false,
                ),
            };
            // Pop the trail record, assign its old value, and dispose the overwritten Option.
            future = add(budget, future, 2)?;
            future = add(budget, future, current.retirement_work_in(budget)?)?;
            if !seen {
                let required = restored
                    .len()
                    .checked_add(1)
                    .ok_or_else(|| budget.overflow_error())?;
                reserve_map(budget, &mut restored, &mut capacity, required)?;
                budget.nodes(1)?;
            }
            budget.lookup(4)?;
            budget.work(1)?;
            restored.insert(*var, old);
        }
        for index in checkpoint.bindings..unifier.bindings.len() {
            budget.work(1)?;
            let var = u32::try_from(index).map_err(|_| budget.overflow_error())?;
            budget.lookup(4)?;
            let binding = match restored.get(&var) {
                Some(binding) => *binding,
                None => &unifier.bindings[index],
            };
            future = add(budget, future, binding.retirement_work_in(budget)?)?;
        }
    } else if checkpoint.depth == 1 {
        for index in 0..unifier.trail.len() {
            budget.work(1)?;
            let (_, binding) = &unifier.trail[index];
            future = add(budget, future, 1)?;
            future = add(budget, future, binding.retirement_work_in(budget)?)?;
        }
    }
    budget.poll()?;
    Ok(future)
}

#[cfg(test)]
mod tests;
