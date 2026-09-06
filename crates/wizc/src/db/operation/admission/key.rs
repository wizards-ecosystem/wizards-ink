use std::sync::Arc;

use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;
use crate::db::accounting::{ModuleKey, ProgramKey, SourceKey};

use super::super::source::{add, bytes, record};

pub(super) fn copy_module(
    budget: &dyn Budget,
    key: &ModuleKey,
) -> Result<ModuleKey, CompilerError> {
    record(budget, 2)?;
    record(budget, 2)?;
    Ok(ModuleKey {
        name: key.name.clone(),
        original_path: key.original_path.clone(),
        source: SourceKey {
            file: key.source.file.clone(),
            text: key.source.text.clone(),
        },
        is_prelude: key.is_prelude,
    })
}

pub(super) fn copy_program(
    budget: &dyn Budget,
    key: &ProgramKey,
) -> Result<ProgramKey, CompilerError> {
    record(budget, 1)?;
    let implicit_prelude = key
        .implicit_prelude
        .as_ref()
        .map(|key| copy_module(budget, key))
        .transpose()?;
    Ok(ProgramKey {
        modules: Arc::clone(&key.modules),
        entry: key.entry,
        implicit_prelude,
    })
}

pub(super) fn hash_work(budget: &dyn Budget, key: &ProgramKey) -> Result<u64, CompilerError> {
    budget.work(2)?;
    // Count and entry are eight bytes each; the optional prelude has one tag.
    let mut length = 17;
    for index in 0..key.modules.len() {
        budget.work(1)?;
        length = add(budget, length, module_bytes(budget, &key.modules[index])?)?;
    }
    if let Some(key) = &key.implicit_prelude {
        length = add(budget, length, module_bytes(budget, key)?)?;
    }
    add(budget, 1, length)
}

fn module_bytes(budget: &dyn Budget, key: &ModuleKey) -> Result<u64, CompilerError> {
    budget.work(2)?;
    // Four length-prefixed texts and the origin tag.
    let mut length = 33;
    for text in [
        &key.name,
        &key.original_path,
        &key.source.file,
        &key.source.text,
    ] {
        budget.work(1)?;
        length = add(budget, length, bytes(budget, text)?)?;
    }
    Ok(length)
}

pub(super) fn prepare_discard(budget: &dyn Budget, key: &ProgramKey) -> Result<(), CompilerError> {
    budget.work(1)?;
    let modules = u64::try_from(key.modules.len()).map_err(|_| budget.overflow_error())?;
    let modules = modules
        .checked_mul(6)
        .ok_or_else(|| budget.overflow_error())?;
    let work = add(budget, 3, modules)?;
    let work = add(
        budget,
        work,
        if key.implicit_prelude.is_some() { 6 } else { 0 },
    )?;
    budget.work(work)
}
