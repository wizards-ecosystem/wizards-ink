use std::collections::HashMap;

use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{
    Budget, COLLECTION_ELEMENT_RETIREMENT_WORK, admit_collection_growth, next_len, reserve_vec,
    retire_aggregate_owner, retire_collection, retire_text,
};
use crate::diagnostics::TextEdit;

use super::{Bucket, FileRename, Identity, Occurrence, Occurrences, Role, WorkspaceChange};

pub(super) fn retire_selected_bucket(
    budget: &dyn Budget,
    bucket: &Bucket<&Occurrence>,
) -> Result<(), CompilerError> {
    retire_collection(
        budget,
        bucket.values.iter(),
        bucket.capacity != 0,
        |_, _| Ok(()),
    )
}

pub(super) fn push_node<T>(
    budget: &dyn Budget,
    values: &mut Vec<T>,
    capacity: &mut u64,
    value: T,
) -> Result<(), CompilerError> {
    budget.nodes(1)?;
    push_slot(budget, values, capacity, value)
}

pub(super) fn push_slot<T>(
    budget: &dyn Budget,
    values: &mut Vec<T>,
    capacity: &mut u64,
    value: T,
) -> Result<(), CompilerError> {
    let required = next_len(budget, values.len())?;
    admit_collection_growth(budget, *capacity, required)?;
    budget.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
    budget.work(1)?;
    reserve_vec(budget, values, capacity, required)?;
    values.push(value);
    budget.poll()
}

#[cfg(test)]
pub(super) fn charge_bucket_map_retirement_walk<K, V>(
    budget: &dyn Budget,
    values: &HashMap<K, Bucket<V>>,
    capacity: u64,
) -> Result<(), CompilerError> {
    retire_collection(budget, values.values(), capacity != 0, |budget, bucket| {
        charge_collection_retirement_walk(budget, bucket.capacity, bucket.values.len())
    })
}

pub(super) fn charge_collection_retirement_walk(
    budget: &dyn Budget,
    capacity: u64,
    length: usize,
) -> Result<(), CompilerError> {
    retire_collection(budget, 0..length, capacity != 0, |_, _| Ok(()))
}

pub(super) fn retire_occurrences(
    budget: &dyn Budget,
    occurrences: &Occurrences,
) -> Result<(), CompilerError> {
    retire_collection(
        budget,
        occurrences.values.iter(),
        occurrences.capacity != 0,
        |budget, occurrence| retire_role(budget, &occurrence.role),
    )
}

pub(super) fn retire_role(budget: &dyn Budget, role: &Role) -> Result<(), CompilerError> {
    match role {
        Role::Token => Ok(()),
        Role::ShorthandExplicit { field } => retire_text(budget, field),
        Role::ShorthandField { explicit } => retire_text(budget, explicit),
        Role::ImplicitImport { segment } | Role::Alias { segment, .. } => {
            retire_text(budget, segment)
        }
    }
}

pub(super) fn retire_change_map(
    budget: &dyn Budget,
    changes: &HashMap<Identity, String>,
    capacity: u64,
) -> Result<(), CompilerError> {
    retire_collection(budget, changes.values(), capacity != 0, |budget, name| {
        retire_text(budget, name)
    })
}

pub(super) fn retire_edit_bucket_map(
    budget: &dyn Budget,
    by_module: &HashMap<usize, Bucket<TextEdit>>,
    capacity: u64,
) -> Result<(), CompilerError> {
    retire_collection(
        budget,
        by_module.values(),
        capacity != 0,
        |budget, bucket| {
            retire_collection(
                budget,
                bucket.values.iter(),
                bucket.capacity != 0,
                |budget, edit| retire_text(budget, &edit.replacement),
            )
        },
    )
}

pub(super) fn retire_file_renames(
    budget: &dyn Budget,
    renames: &[FileRename],
    capacity: u64,
) -> Result<(), CompilerError> {
    retire_collection(budget, renames.iter(), capacity != 0, |budget, rename| {
        retire_text(budget, &rename.old_file)?;
        retire_text(budget, &rename.new_file)
    })
}

pub(crate) fn retire_workspace_change(
    budget: &dyn Budget,
    change: &WorkspaceChange,
) -> Result<(), CompilerError> {
    retire_aggregate_owner(budget)?;
    retire_collection(
        budget,
        change.edits.iter(),
        !change.edits.is_empty(),
        |budget, file| {
            retire_text(budget, &file.file)?;
            retire_collection(
                budget,
                file.edits.iter(),
                !file.edits.is_empty(),
                |budget, edit| retire_text(budget, &edit.replacement),
            )
        },
    )?;
    retire_collection(
        budget,
        change.renames.iter(),
        !change.renames.is_empty(),
        |budget, rename| {
            retire_text(budget, &rename.old_file)?;
            retire_text(budget, &rename.new_file)
        },
    )
}
