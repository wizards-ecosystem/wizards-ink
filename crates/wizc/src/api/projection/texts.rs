use std::collections::HashSet;

use super::push_node;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{
    Budget, COLLECTION_ELEMENT_RETIREMENT_WORK, admit_collection_growth, append_owned_text,
    copy_owned_text, push_prepaid, reserve_set, retire_collection, retire_text, text_eq, u64_len,
};

pub(super) fn add_len(
    meter: &dyn Budget,
    total: &mut u64,
    value: usize,
) -> Result<(), CompilerError> {
    *total = total
        .checked_add(u64_len(meter, value)?)
        .ok_or_else(|| meter.overflow_error())?;
    Ok(())
}

pub(super) fn fit_name<'a>(meter: &dyn Budget, text: &'a str) -> Result<&'a str, CompilerError> {
    let mut index = 0;
    while index < text.len() {
        meter.work(1)?;
        if text.as_bytes()[index] == b'(' {
            return Ok(&text[..index]);
        }
        index += 1;
    }
    meter.poll()?;
    Ok(text)
}

pub(super) fn append_temporary_text(
    meter: &dyn Budget,
    output: &mut String,
    capacity: &mut u64,
    text: String,
) -> Result<(), CompilerError> {
    let appended = append_owned_text(meter, output, capacity, &text);
    if appended.is_ok() || meter.poll().is_ok() {
        retire_text(meter, &text)?;
    }
    drop(text);
    appended
}

pub(super) fn retire_string_set(
    meter: &dyn Budget,
    values: &HashSet<String>,
    capacity: u64,
) -> Result<(), CompilerError> {
    retire_collection(meter, values.iter(), capacity != 0, |meter, value| {
        retire_text(meter, value)
    })
}

pub(super) fn retire_text_collection(
    meter: &dyn Budget,
    values: &[String],
) -> Result<(), CompilerError> {
    retire_collection(meter, values.iter(), !values.is_empty(), |meter, text| {
        retire_text(meter, text)
    })
}

pub(super) fn dedup_sorted_texts(
    meter: &dyn Budget,
    values: Vec<String>,
) -> Result<Vec<String>, CompilerError> {
    let values_owned = !values.is_empty();
    let mut output: Vec<String> = Vec::new();
    let mut capacity = 0;
    retire_collection(meter, values.into_iter(), values_owned, |meter, value| {
        if let Some(previous) = output.last()
            && text_eq(meter, previous, &value)?
        {
            retire_text(meter, &value)?;
            return Ok(());
        }
        push_prepaid(meter, &mut output, &mut capacity, value)
    })?;
    Ok(output)
}

pub(super) fn insert_text(
    meter: &dyn Budget,
    values: &mut HashSet<String>,
    capacity: &mut u64,
    value: &str,
) -> Result<(), CompilerError> {
    meter.lookup(u64_len(meter, value.len())?)?;
    if values.contains(value) {
        return Ok(());
    }
    let required = values
        .len()
        .checked_add(1)
        .ok_or_else(|| meter.overflow_error())?;
    admit_collection_growth(meter, *capacity, required)?;
    meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
    reserve_set(meter, values, capacity, required)?;
    meter.nodes(1)?;
    let value = copy_owned_text(meter, value)?;
    meter.work(1)?;
    values.insert(value);
    meter.poll()
}

pub(super) fn copy_sorted_texts<'a>(
    meter: &dyn Budget,
    values: impl IntoIterator<Item = &'a str>,
) -> Result<Vec<String>, CompilerError> {
    let mut output = Vec::new();
    let mut capacity = 0;
    let mut key_bytes = 0u64;
    for value in values {
        meter.work(1)?;
        key_bytes = key_bytes
            .checked_add(u64_len(meter, value.len())?)
            .ok_or_else(|| meter.overflow_error())?;
        let value = copy_owned_text(meter, value)?;
        push_node(meter, &mut output, &mut capacity, value)?;
    }
    meter.sort(u64_len(meter, output.len())?, key_bytes)?;
    output.sort();
    meter.poll()?;
    Ok(output)
}

pub(super) fn copy_selected_texts<'a>(
    meter: &dyn Budget,
    values: impl IntoIterator<Item = &'a str>,
) -> Result<Vec<String>, CompilerError> {
    let mut output = Vec::new();
    let mut capacity = 0;
    for value in values {
        meter.work(1)?;
        let value = copy_owned_text(meter, value)?;
        push_node(meter, &mut output, &mut capacity, value)?;
    }
    meter.poll()?;
    Ok(output)
}
