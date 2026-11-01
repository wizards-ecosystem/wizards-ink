use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{append_text, text_eq};
use crate::db::phase::scan;

use super::buffer::Buffer;

pub(super) fn normalize_line_endings(
    budget: &dyn Budget,
    text: &str,
) -> Result<String, CompilerError> {
    let mut normalized = String::new();
    let mut capacity = 0;
    let mut offset = 0;
    while let Some(character) = scan::character(budget, text, offset)? {
        let start = offset;
        offset += character.len_utf8();
        if character == '\r' {
            if scan::starts_with(budget, &text[offset..], "\n")? {
                offset += 1;
            }
            append_text(budget, &mut normalized, &mut capacity, "\n")?;
        } else {
            append_text(budget, &mut normalized, &mut capacity, &text[start..offset])?;
        }
    }
    Ok(normalized)
}

pub(super) fn flatten(budget: &dyn Budget, rendered: &str) -> Result<String, CompilerError> {
    let mut flat = String::new();
    let mut capacity = 0;
    let mut offset = 0;
    while let Some(character) = scan::character(budget, rendered, offset)? {
        let start = offset;
        offset += character.len_utf8();
        if character == '\n' {
            while scan::starts_with(budget, &rendered[offset..], " ")? {
                offset += 1;
            }
            append_text(budget, &mut flat, &mut capacity, " ")?;
        } else {
            append_text(budget, &mut flat, &mut capacity, &rendered[start..offset])?;
        }
    }
    Ok(flat)
}

pub(super) fn sort_paths(
    budget: &dyn Budget,
    paths: &mut Buffer<String>,
) -> Result<(), CompilerError> {
    let mut bytes = 0u64;
    for path in paths.iter() {
        budget.work(1)?;
        bytes = bytes
            .checked_add(path.len() as u64)
            .ok_or_else(|| budget.overflow_error())?;
    }
    budget.sort(paths.len() as u64, bytes)?;
    paths.sort_unstable();
    let mut write = 0;
    for read in 0..paths.len() {
        budget.work(1)?;
        if write == 0 || !text_eq(budget, &paths[write - 1], &paths[read])? {
            paths.swap(write, read);
            write += 1;
        }
    }
    budget.work((paths.len() - write) as u64)?;
    paths.truncate(write);
    budget.poll()
}
