use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::append_prepaid_text;
use crate::compiler_control::{CompilerError, CompilerRequest, CompilerUsage, LOGICAL_NODE_BYTES};

use super::{LoadError, stop_load_error};

pub fn module_stem_text_with_request<'path>(
    request: &CompilerRequest,
    path: &'path Path,
) -> Result<Option<&'path str>, CompilerError> {
    let budget = request.control();
    let Some(stem) = path_file_stem_in(budget, path)? else {
        return Ok(None);
    };
    os_str_text_in(budget, stem)
}

pub fn module_path_text_with_request<'path>(
    request: &CompilerRequest,
    path: &'path Path,
) -> Result<&'path str, CompilerError> {
    scan_bytes(request.control(), path.as_os_str().len())?;
    path.to_str().ok_or_else(|| {
        stop_load_error(
            request,
            LoadError::invalid_module_path_in(request.control(), path),
        )
    })
}

pub fn path_display_with_request(
    request: &CompilerRequest,
    path: &Path,
) -> Result<String, CompilerError> {
    let meter = request.control();
    let mut remaining = path.as_os_str().as_encoded_bytes();
    let mut output = String::new();
    let mut capacity = 0;
    while !remaining.is_empty() {
        match std::str::from_utf8(remaining) {
            Ok(text) => {
                scan_bytes(meter, remaining.len())?;
                append_prepaid_text(meter, &mut output, &mut capacity, text)?;
                remaining = &[];
            }
            Err(error) => {
                let valid = error.valid_up_to();
                let invalid = error.error_len().unwrap_or(remaining.len() - valid);
                scan_bytes(
                    meter,
                    valid
                        .checked_add(invalid)
                        .ok_or_else(|| meter.overflow_error())?,
                )?;
                let text = std::str::from_utf8(&remaining[..valid])
                    .map_err(|_| meter.stop_error(CompilerError::Invalidated))?;
                append_prepaid_text(meter, &mut output, &mut capacity, text)?;
                append_prepaid_text(meter, &mut output, &mut capacity, "\u{fffd}")?;
                remaining = &remaining[valid + invalid..];
            }
        }
    }
    meter.poll()?;
    Ok(output)
}

pub(crate) fn path_extension_is_with_request(
    request: &CompilerRequest,
    path: &Path,
    expected: &str,
) -> Result<bool, CompilerError> {
    path_part_is(request, path, Path::extension, expected)
}

pub(crate) fn path_file_stem_is_with_request(
    request: &CompilerRequest,
    path: &Path,
    expected: &str,
) -> Result<bool, CompilerError> {
    path_part_is(request, path, Path::file_stem, expected)
}

pub(crate) fn path_file_name_is_with_request(
    request: &CompilerRequest,
    path: &Path,
    expected: &str,
) -> Result<bool, CompilerError> {
    path_part_is(request, path, Path::file_name, expected)
}

#[doc(hidden)]
pub fn copy_path_with_request(
    request: &CompilerRequest,
    path: &Path,
) -> Result<PathBuf, CompilerError> {
    new_path(request, path.as_os_str().len(), |output| output.push(path))
}

pub(crate) fn join_path_with_request(
    request: &CompilerRequest,
    base: &Path,
    path: &Path,
) -> Result<PathBuf, CompilerError> {
    let bytes = joined_bytes(request, base.as_os_str(), path.as_os_str())?;
    new_path(request, bytes, |output| {
        output.push(base);
        output.push(path);
    })
}

pub(crate) fn replace_file_name_with_request(
    request: &CompilerRequest,
    path: &Path,
    file_name: &OsStr,
) -> Result<PathBuf, CompilerError> {
    let bytes = joined_bytes(request, path.as_os_str(), file_name)?;
    new_path(request, bytes, |output| {
        output.push(path);
        output.set_file_name(file_name);
    })
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn lexically_normal(path: &Path) -> PathBuf {
    let mut output = PathBuf::new();
    push_lexically_normal(&mut output, path);
    output
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn lexically_normal_with_request(
    request: &CompilerRequest,
    path: &Path,
) -> Result<PathBuf, CompilerError> {
    new_path(request, path.as_os_str().len(), |output| {
        push_lexically_normal(output, path);
    })
}

pub(crate) fn charge_path_retirement_walk(request: &CompilerRequest) -> Result<(), CompilerError> {
    request.work(1)
}

pub(super) fn path_file_stem_in<'path>(
    budget: &dyn Budget,
    path: &'path Path,
) -> Result<Option<&'path OsStr>, CompilerError> {
    scan_bytes(budget, path.as_os_str().len())?;
    Ok(path.file_stem())
}

pub(super) fn os_str_text_in<'text>(
    budget: &dyn Budget,
    text: &'text OsStr,
) -> Result<Option<&'text str>, CompilerError> {
    scan_bytes(budget, text.len())?;
    Ok(text.to_str())
}

pub(super) fn scan_pair(
    budget: &dyn Budget,
    left: usize,
    right: usize,
) -> Result<(), CompilerError> {
    let bytes = left
        .checked_add(right)
        .ok_or_else(|| budget.overflow_error())?;
    scan_bytes(budget, bytes)
}

pub(super) fn scan_bytes(budget: &dyn Budget, bytes: usize) -> Result<(), CompilerError> {
    let bytes = u64::try_from(bytes).map_err(|_| budget.overflow_error())?;
    budget.work(
        bytes
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?,
    )
}

pub(super) fn charge_path_allocation(
    request: &CompilerRequest,
    bytes: usize,
) -> Result<usize, CompilerError> {
    let capacity = bytes.max(4);
    let work = u64::try_from(bytes).map_err(|_| overflow(request))?;
    let work = work.checked_add(1).ok_or_else(|| overflow(request))?;
    let storage = u64::try_from(capacity).map_err(|_| overflow(request))?;
    let storage = storage
        .checked_add(LOGICAL_NODE_BYTES)
        .ok_or_else(|| overflow(request))?;
    request.control().charge(CompilerUsage {
        work,
        storage,
        ..CompilerUsage::default()
    })?;
    Ok(capacity)
}

pub(in crate::project) fn overflow(request: &CompilerRequest) -> CompilerError {
    request.control().overflow_error()
}

fn path_part_is(
    request: &CompilerRequest,
    path: &Path,
    part: fn(&Path) -> Option<&OsStr>,
    expected: &str,
) -> Result<bool, CompilerError> {
    let budget = request.control();
    scan_bytes(budget, path.as_os_str().len())?;
    let Some(part) = part(path) else {
        return Ok(false);
    };
    scan_pair(budget, part.len(), expected.len())?;
    Ok(part == expected)
}

#[cfg(not(target_family = "wasm"))]
fn push_lexically_normal(output: &mut PathBuf, path: &Path) {
    for component in path.components() {
        if component == std::path::Component::ParentDir {
            output.pop();
        } else {
            output.push(component);
        }
    }
}

fn new_path(
    request: &CompilerRequest,
    bytes: usize,
    fill: impl FnOnce(&mut PathBuf),
) -> Result<PathBuf, CompilerError> {
    let capacity = charge_path_allocation(request, bytes)?;
    let mut output = prepare_path(request, capacity)?;
    fill(&mut output);
    request.poll()?;
    Ok(output)
}

fn joined_bytes(
    request: &CompilerRequest,
    left: &OsStr,
    right: &OsStr,
) -> Result<usize, CompilerError> {
    left.len()
        .checked_add(right.len())
        .and_then(|bytes| bytes.checked_add(1))
        .ok_or_else(|| overflow(request))
}

fn prepare_path(request: &CompilerRequest, capacity: usize) -> Result<PathBuf, CompilerError> {
    request.poll()?;
    let mut output = PathBuf::new();
    output
        .try_reserve_exact(capacity)
        .map_err(|_| request.fail(CompilerError::AllocationFailed))?;
    request.poll()?;
    Ok(output)
}

#[cfg(test)]
mod tests;
