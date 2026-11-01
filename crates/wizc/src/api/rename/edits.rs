use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    COLLECTION_ELEMENT_RETIREMENT_WORK, admit_collection_growth, append_prepaid_text,
    copy_prepaid_text, finish_owned, format_prepaid_text, next_len, reserve_map, reserve_set,
    retire_collection, retire_owned_text, retire_text, text_eq, u64_len,
};
use crate::diagnostics::TextEdit;
use crate::span::Span;

use super::{Bucket, IDENTITY_KEY_BYTES, Identity, Occurrence, RenameError, Role, failure};

pub(super) fn apply_edits(
    budget: &dyn Budget,
    source: &str,
    edits: &[TextEdit],
) -> Result<Option<String>, CompilerError> {
    let mut output = String::new();
    let mut capacity = 0;
    let mut copied = 0usize;
    for edit in edits {
        budget.work(1)?;
        let start = edit.span.start as usize;
        let end = edit.span.end as usize;
        if start < copied
            || end > source.len()
            || start > end
            || !source.is_char_boundary(start)
            || !source.is_char_boundary(end)
        {
            retire_owned_text(budget, output)?;
            return Ok(None);
        }
        append_prepaid_text(budget, &mut output, &mut capacity, &source[copied..start])?;
        append_prepaid_text(budget, &mut output, &mut capacity, &edit.replacement)?;
        copied = end;
    }
    append_prepaid_text(budget, &mut output, &mut capacity, &source[copied..])?;
    budget.poll()?;
    Ok(Some(output))
}

/// A bare import gains `as` when its binding and path part ways; an alias renamed to its segment goes.
pub(super) fn import_replacement(
    budget: &dyn Budget,
    bucket: &[&Occurrence],
    all: &[Occurrence],
    changes: &HashMap<Identity, String>,
    span: Span,
) -> Result<Option<(Span, String)>, CompilerError> {
    for occurrence in bucket {
        budget.work(1)?;
        match &occurrence.role {
            Role::ImplicitImport { segment } => {
                return implicit_import_replacement(
                    budget, bucket, occurrence, segment, changes, span,
                );
            }
            Role::Alias { segment, path } => {
                return alias_removal(budget, all, occurrence, segment, *path, changes, span);
            }
            _ => {}
        }
    }
    budget.poll()?;
    Ok(None)
}

pub(super) fn insert_change(
    budget: &dyn Budget,
    values: &mut HashMap<Identity, String>,
    capacity: &mut u64,
    key: Identity,
    value: String,
) -> Result<(), CompilerError> {
    budget.lookup(IDENTITY_KEY_BYTES)?;
    if values.contains_key(&key) {
        return retire_owned_text(budget, value);
    }
    let required = next_len(budget, values.len())?;
    admit_collection_growth(budget, *capacity, required)?;
    budget.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
    reserve_map(budget, values, capacity, required)?;
    budget.nodes(1)?;
    budget.work(1)?;
    match values.entry(key) {
        std::collections::hash_map::Entry::Vacant(entry) => {
            entry.insert(value);
        }
        std::collections::hash_map::Entry::Occupied(_) => {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
    }
    budget.poll()
}

pub(super) fn ensure_bucket<K: Copy + Eq + Hash, V>(
    budget: &dyn Budget,
    values: &mut HashMap<K, Bucket<V>>,
    capacity: &mut u64,
    key: K,
    key_bytes: u64,
) -> Result<(), CompilerError> {
    budget.lookup(key_bytes)?;
    if values.contains_key(&key) {
        return Ok(());
    }
    let required = next_len(budget, values.len())?;
    admit_collection_growth(budget, *capacity, required)?;
    budget.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
    reserve_map(budget, values, capacity, required)?;
    budget.nodes(1)?;
    budget.work(1)?;
    match values.entry(key) {
        std::collections::hash_map::Entry::Vacant(entry) => {
            entry.insert(Bucket::default());
        }
        std::collections::hash_map::Entry::Occupied(_) => {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
    }
    budget.poll()
}

pub(super) fn insert_replacement(
    budget: &dyn Budget,
    values: &mut HashSet<String>,
    capacity: &mut u64,
    value: String,
) -> Result<(), CompilerError> {
    budget.lookup(u64_len(budget, value.len())?)?;
    if values.contains(&value) {
        return retire_owned_text(budget, value);
    }
    let required = next_len(budget, values.len())?;
    admit_collection_growth(budget, *capacity, required)?;
    budget.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
    reserve_set(budget, values, capacity, required)?;
    budget.nodes(1)?;
    budget.work(1)?;
    if !values.insert(value) {
        return Err(budget.stop_error(CompilerError::Invalidated));
    }
    budget.poll()
}

pub(super) fn take_replacement(
    budget: &dyn Budget,
    values: HashSet<String>,
    capacity: u64,
) -> Result<String, RenameError> {
    if values.len() != 1 {
        let result = Err(failure(
            budget,
            "overlapping-renames",
            "two semantic renames require different text at the same token",
        ));
        return finish_owned(budget, values, result, |budget, values| {
            retire_collection(budget, values.iter(), capacity != 0, |budget, value| {
                retire_text(budget, value)
            })
        });
    }
    retire_collection(budget, values.iter(), capacity != 0, |_, _| Ok(()))?;
    values
        .into_iter()
        .next()
        .ok_or_else(|| budget.stop_error(CompilerError::Invalidated).into())
}

fn implicit_import_replacement(
    budget: &dyn Budget,
    bucket: &[&Occurrence],
    occurrence: &Occurrence,
    segment: &str,
    changes: &HashMap<Identity, String>,
    span: Span,
) -> Result<Option<(Span, String)>, CompilerError> {
    let mut path = segment;
    for other in bucket {
        budget.work(1)?;
        if other.role == Role::Token {
            budget.lookup(IDENTITY_KEY_BYTES)?;
            if let Some(name) = changes.get(&other.identity) {
                path = name;
            }
        }
    }
    budget.lookup(IDENTITY_KEY_BYTES)?;
    let bound = changes
        .get(&occurrence.identity)
        .map_or(segment, String::as_str);
    let replacement = if text_eq(budget, path, bound)? {
        copy_prepaid_text(budget, path)?
    } else {
        format_prepaid_text(budget, format_args!("{path} as {bound}"))?
    };
    Ok(Some((span, replacement)))
}

fn alias_removal(
    budget: &dyn Budget,
    all: &[Occurrence],
    occurrence: &Occurrence,
    segment: &str,
    path: (u32, u32),
    changes: &HashMap<Identity, String>,
    span: Span,
) -> Result<Option<(Span, String)>, CompilerError> {
    budget.lookup(IDENTITY_KEY_BYTES)?;
    let Some(bound) = changes.get(&occurrence.identity) else {
        return Ok(None);
    };
    if !text_eq(budget, bound, segment)? {
        return Ok(None);
    }
    for other in all {
        budget.work(1)?;
        if other.module == occurrence.module
            && other.span == Span::new(path.0, path.1)
            && other.role == Role::Token
        {
            budget.lookup(IDENTITY_KEY_BYTES)?;
            if changes.contains_key(&other.identity) {
                return Ok(None);
            }
        }
    }
    let removed = copy_prepaid_text(budget, "")?;
    Ok(Some((Span::new(path.1, span.end), removed)))
}
