use std::collections::HashMap;

use crate::ast;
use crate::check::types::ModuleId;
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{copy_text, reserve_map};

use super::transaction::retire::{admit, prepare_transfer};

pub(super) fn index(
    budget: &dyn Budget,
    modules: &[(String, &ast::Module)],
    ids: &[ModuleId],
) -> Result<HashMap<String, ModuleId>, CompilerError> {
    budget.work(2)?;
    if modules.len() != ids.len() {
        return Err(budget.stop_error(CompilerError::Invalidated));
    }
    budget.nodes(1)?;
    let mut names = admit(budget, 1, HashMap::new)?;
    let mut capacity = 0;
    let mut stored_key_bytes = 0_u64;
    for ((name, _), id) in modules.iter().zip(ids) {
        budget.work(1)?;
        let key_bytes = u64::try_from(name.len()).map_err(|_| budget.overflow_error())?;
        budget.lookup(key_bytes)?;
        if let Some(previous) = names.get_mut(name) {
            budget.work(2)?;
            *previous = *id;
            continue;
        }
        let required = names
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let next_key_bytes = stored_key_bytes
            .checked_add(key_bytes)
            .ok_or_else(|| budget.overflow_error())?;
        budget.nodes(1)?;
        let entry = prepare_transfer::<(String, ModuleId)>(budget)?.try_create(|| {
            let key = copy_text(budget, name)?;
            if u64::try_from(required).map_err(|_| budget.overflow_error())? > capacity {
                budget.work(stored_key_bytes)?;
            }
            reserve_map(budget, &mut names, &mut capacity, required)?;
            budget.lookup(key_bytes)?;
            budget.work(1)?;
            Ok((key, *id))
        })?;
        let (key, value) = entry.into_inner();
        names.insert(key, value);
        stored_key_bytes = next_key_bytes;
    }
    budget.poll()?;
    Ok(names)
}

#[cfg(test)]
mod tests;
