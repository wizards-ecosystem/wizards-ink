use std::collections::HashMap;

use serde_json::Value;
use wizc::api::SourcePositions;
use wizc::compiler_control::{CompilerError, CompilerRequest};

use crate::compiler::{admit_scalar_collection_owner, admit_scalar_owner};

const LSP_COLLECTION_RETIREMENT_WALK_WORK: u64 = 1;
const LSP_SCALAR_RETIREMENT_WALK_WORK: u64 = 1;

pub(super) fn retire_source_positions(
    request: &CompilerRequest,
    positions: HashMap<&str, SourcePositions<'_>>,
) -> Result<(), CompilerError> {
    charge_lsp_collection_retirement_walk(request, positions.len())?;
    for positions in positions.into_values() {
        positions.retire_with_request(request)?;
    }
    Ok(())
}

pub(super) fn request_capacity(
    request: &CompilerRequest,
    current: usize,
    additional: usize,
) -> Result<usize, CompilerError> {
    current
        .checked_add(additional)
        .ok_or_else(|| request.fail(CompilerError::AllocationFailed))
}

pub(super) fn request_work_sum(
    request: &CompilerRequest,
    left: u64,
    right: u64,
) -> Result<u64, CompilerError> {
    left.checked_add(right)
        .ok_or_else(|| request.fail(CompilerError::AllocationFailed))
}

pub(super) fn request_work_product(
    request: &CompilerRequest,
    left: u64,
    right: u64,
) -> Result<u64, CompilerError> {
    left.checked_mul(right)
        .ok_or_else(|| request.fail(CompilerError::AllocationFailed))
}

pub(super) fn admit_temporary_lsp_collection(
    request: &CompilerRequest,
) -> Result<(), CompilerError> {
    admit_scalar_collection_owner(request)?;
    request.work(LSP_COLLECTION_RETIREMENT_WALK_WORK)
}

pub(super) fn admit_temporary_lsp_scalar(request: &CompilerRequest) -> Result<(), CompilerError> {
    admit_scalar_owner(request)?;
    request.work(LSP_SCALAR_RETIREMENT_WALK_WORK)
}

pub(super) fn charge_lsp_collection_retirement_walk(
    request: &CompilerRequest,
    element_count: usize,
) -> Result<(), CompilerError> {
    request.work(LSP_COLLECTION_RETIREMENT_WALK_WORK)?;
    for _ in 0..element_count {
        request.work(LSP_SCALAR_RETIREMENT_WALK_WORK)?;
    }
    Ok(())
}

pub(super) fn charge_owned_text_retirement_walk(
    request: &CompilerRequest,
    text: &str,
) -> Result<(), CompilerError> {
    if text.is_empty() {
        Ok(())
    } else {
        request.work(LSP_SCALAR_RETIREMENT_WALK_WORK)
    }
}

pub(super) fn json_path_with_request<'value>(
    request: &CompilerRequest,
    value: &'value Value,
    path: &[&str],
) -> Result<Option<&'value Value>, CompilerError> {
    let mut value = Some(value);
    for name in path {
        let Some(current) = value else {
            return Ok(None);
        };
        value = json_field_with_request(request, current, name)?;
    }
    request.poll()?;
    Ok(value)
}

pub(super) fn json_field_with_request<'value>(
    request: &CompilerRequest,
    value: &'value Value,
    name: &str,
) -> Result<Option<&'value Value>, CompilerError> {
    request.work(1)?;
    request.lookup(request_size(request, name.len())?)?;
    Ok(value.as_object().and_then(|object| object.get(name)))
}

pub(super) fn request_size(request: &CompilerRequest, value: usize) -> Result<u64, CompilerError> {
    u64::try_from(value).map_err(|_| request.fail(CompilerError::AllocationFailed))
}
