use std::collections::HashSet;

use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{
    Budget, COLLECTION_ELEMENT_RETIREMENT_WORK, admit_collection_growth, append_owned_text,
    copy_owned_text, push_prepaid, reserve_set, retire_collection, retire_text, text_eq, u64_len,
};

use super::push_node;

pub(super) fn add_len(
    budget: &dyn Budget,
    total: &mut u64,
    value: usize,
) -> Result<(), CompilerError> {
    *total = total
        .checked_add(u64_len(budget, value)?)
        .ok_or_else(|| budget.overflow_error())?;
    Ok(())
}

pub(super) fn fit_name<'text>(
    budget: &dyn Budget,
    text: &'text str,
) -> Result<&'text str, CompilerError> {
    let mut index = 0;
    while index < text.len() {
        budget.work(1)?;
        if text.as_bytes()[index] == b'(' {
            return Ok(&text[..index]);
        }
        index += 1;
    }
    budget.poll()?;
    Ok(text)
}

pub(super) fn append_temporary_text(
    budget: &dyn Budget,
    output: &mut String,
    capacity: &mut u64,
    text: String,
) -> Result<(), CompilerError> {
    let appended = append_owned_text(budget, output, capacity, &text);
    if appended.is_ok() || budget.poll().is_ok() {
        retire_text(budget, &text)?;
    }
    drop(text);
    appended
}

pub(super) fn retire_string_set(
    budget: &dyn Budget,
    values: &HashSet<String>,
    capacity: u64,
) -> Result<(), CompilerError> {
    retire_collection(budget, values.iter(), capacity != 0, |budget, value| {
        retire_text(budget, value)
    })
}

pub(super) fn retire_text_collection(
    budget: &dyn Budget,
    values: &[String],
) -> Result<(), CompilerError> {
    retire_collection(budget, values.iter(), !values.is_empty(), |budget, text| {
        retire_text(budget, text)
    })
}

pub(super) fn dedup_sorted_texts(
    budget: &dyn Budget,
    values: Vec<String>,
) -> Result<Vec<String>, CompilerError> {
    let values_owned = !values.is_empty();
    let mut output: Vec<String> = Vec::new();
    let mut capacity = 0;
    retire_collection(budget, values.into_iter(), values_owned, |budget, value| {
        if let Some(previous) = output.last()
            && text_eq(budget, previous, &value)?
        {
            retire_text(budget, &value)?;
            return Ok(());
        }
        push_prepaid(budget, &mut output, &mut capacity, value)
    })?;
    Ok(output)
}

pub(super) fn insert_text(
    budget: &dyn Budget,
    values: &mut HashSet<String>,
    capacity: &mut u64,
    value: &str,
) -> Result<(), CompilerError> {
    budget.lookup(u64_len(budget, value.len())?)?;
    if values.contains(value) {
        return Ok(());
    }
    let required = values
        .len()
        .checked_add(1)
        .ok_or_else(|| budget.overflow_error())?;
    admit_collection_growth(budget, *capacity, required)?;
    budget.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
    reserve_set(budget, values, capacity, required)?;
    budget.nodes(1)?;
    let value = copy_owned_text(budget, value)?;
    budget.work(1)?;
    values.insert(value);
    budget.poll()
}

pub(super) fn copy_sorted_texts<'values>(
    budget: &dyn Budget,
    values: impl IntoIterator<Item = &'values str>,
) -> Result<Vec<String>, CompilerError> {
    let mut output = Vec::new();
    let mut capacity = 0;
    let mut key_bytes = 0u64;
    for value in values {
        budget.work(1)?;
        key_bytes = key_bytes
            .checked_add(u64_len(budget, value.len())?)
            .ok_or_else(|| budget.overflow_error())?;
        let value = copy_owned_text(budget, value)?;
        push_node(budget, &mut output, &mut capacity, value)?;
    }
    budget.sort(u64_len(budget, output.len())?, key_bytes)?;
    output.sort();
    budget.poll()?;
    Ok(output)
}

pub(super) fn copy_selected_texts<'values>(
    budget: &dyn Budget,
    values: impl IntoIterator<Item = &'values str>,
) -> Result<Vec<String>, CompilerError> {
    let mut output = Vec::new();
    let mut capacity = 0;
    for value in values {
        budget.work(1)?;
        let value = copy_owned_text(budget, value)?;
        push_node(budget, &mut output, &mut capacity, value)?;
    }
    budget.poll()?;
    Ok(output)
}
