use std::collections::HashMap;

use super::{Bucket, FileRename, Identity, Occurrence, Occurrences, Role, WorkspaceChange};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{
    Budget, COLLECTION_ELEMENT_RETIREMENT_WORK, admit_collection_growth, next_len, reserve_vec,
    retire_aggregate_owner, retire_collection, retire_text,
};
use crate::diagnostics::TextEdit;

pub(super) fn retire_selected_bucket(
    meter: &dyn Budget,
    bucket: &Bucket<&Occurrence>,
) -> Result<(), CompilerError> {
    retire_collection(meter, bucket.values.iter(), bucket.capacity != 0, |_, _| {
        Ok(())
    })
}

pub(super) fn push_slot<T>(
    meter: &dyn Budget,
    values: &mut Vec<T>,
    capacity: &mut u64,
    value: T,
) -> Result<(), CompilerError> {
    let required = next_len(meter, values.len())?;
    admit_collection_growth(meter, *capacity, required)?;
    meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
    meter.work(1)?;
    reserve_vec(meter, values, capacity, required)?;
    values.push(value);
    meter.poll()
}

pub(super) fn push_node<T>(
    meter: &dyn Budget,
    values: &mut Vec<T>,
    capacity: &mut u64,
    value: T,
) -> Result<(), CompilerError> {
    meter.nodes(1)?;
    push_slot(meter, values, capacity, value)
}

pub(super) fn charge_collection_retirement_walk(
    meter: &dyn Budget,
    capacity: u64,
    length: usize,
) -> Result<(), CompilerError> {
    retire_collection(meter, 0..length, capacity != 0, |_, _| Ok(()))
}

#[cfg(test)]
pub(super) fn charge_bucket_map_retirement_walk<K, V>(
    meter: &dyn Budget,
    values: &HashMap<K, Bucket<V>>,
    capacity: u64,
) -> Result<(), CompilerError> {
    retire_collection(meter, values.values(), capacity != 0, |meter, bucket| {
        charge_collection_retirement_walk(meter, bucket.capacity, bucket.values.len())
    })
}

pub(super) fn retire_role(meter: &dyn Budget, role: &Role) -> Result<(), CompilerError> {
    match role {
        Role::Token => Ok(()),
        Role::ShorthandExplicit { field } => retire_text(meter, field),
        Role::ShorthandField { explicit } => retire_text(meter, explicit),
        Role::ImplicitImport { segment } | Role::Alias { segment, .. } => {
            retire_text(meter, segment)
        }
    }
}

pub(super) fn retire_occurrences(
    meter: &dyn Budget,
    occurrences: &Occurrences,
) -> Result<(), CompilerError> {
    retire_collection(
        meter,
        occurrences.values.iter(),
        occurrences.capacity != 0,
        |meter, occurrence| retire_role(meter, &occurrence.role),
    )
}

pub(super) fn retire_change_map(
    meter: &dyn Budget,
    changes: &HashMap<Identity, String>,
    capacity: u64,
) -> Result<(), CompilerError> {
    retire_collection(meter, changes.values(), capacity != 0, |meter, name| {
        retire_text(meter, name)
    })
}

pub(super) fn retire_edit_bucket_map(
    meter: &dyn Budget,
    by_module: &HashMap<usize, Bucket<TextEdit>>,
    capacity: u64,
) -> Result<(), CompilerError> {
    retire_collection(meter, by_module.values(), capacity != 0, |meter, bucket| {
        retire_collection(
            meter,
            bucket.values.iter(),
            bucket.capacity != 0,
            |meter, edit| retire_text(meter, &edit.replacement),
        )
    })
}

pub(super) fn retire_file_renames(
    meter: &dyn Budget,
    renames: &[FileRename],
    capacity: u64,
) -> Result<(), CompilerError> {
    retire_collection(meter, renames.iter(), capacity != 0, |meter, rename| {
        retire_text(meter, &rename.old_file)?;
        retire_text(meter, &rename.new_file)
    })
}

pub(crate) fn retire_workspace_change(
    meter: &dyn Budget,
    change: &WorkspaceChange,
) -> Result<(), CompilerError> {
    retire_aggregate_owner(meter)?;
    retire_collection(
        meter,
        change.edits.iter(),
        !change.edits.is_empty(),
        |meter, file| {
            retire_text(meter, &file.file)?;
            retire_collection(
                meter,
                file.edits.iter(),
                !file.edits.is_empty(),
                |meter, edit| retire_text(meter, &edit.replacement),
            )
        },
    )?;
    retire_collection(
        meter,
        change.renames.iter(),
        !change.renames.is_empty(),
        |meter, rename| {
            retire_text(meter, &rename.old_file)?;
            retire_text(meter, &rename.new_file)
        },
    )
}
