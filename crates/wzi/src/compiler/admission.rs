use wizc::compiler_control::{CompilerError, CompilerRequest};

pub(crate) fn admit_scalar_collection_owner(
    request: &CompilerRequest,
) -> Result<(), CompilerError> {
    request.work(1)
}

pub(crate) fn admit_scalar_owner(request: &CompilerRequest) -> Result<(), CompilerError> {
    request.work(1)
}

pub(crate) fn retire_scalar_owner(request: &CompilerRequest) -> Result<(), CompilerError> {
    request.work(1)
}

pub(crate) fn scalar_retirement_work(request: &CompilerRequest) -> Result<u64, CompilerError> {
    request.work(1)?;
    Ok(1)
}

pub(crate) fn charge_collection_retirement_walk(
    request: &CompilerRequest,
    length: usize,
) -> Result<(), CompilerError> {
    request.work(1)?;
    for _ in 0..length {
        request.work(1)?;
    }
    Ok(())
}

pub(crate) fn charge_owned_text_retirement_walk(
    request: &CompilerRequest,
    text: &str,
) -> Result<(), CompilerError> {
    if text.is_empty() {
        Ok(())
    } else {
        request.work(1)
    }
}

pub(crate) fn checked_sum(
    request: &CompilerRequest,
    left: u64,
    right: u64,
) -> Result<u64, CompilerError> {
    left.checked_add(right)
        .ok_or_else(|| request.fail(CompilerError::AllocationFailed))
}

pub(crate) fn request_capacity(
    request: &CompilerRequest,
    current: usize,
    additional: usize,
) -> Result<usize, CompilerError> {
    current
        .checked_add(additional)
        .ok_or_else(|| request.fail(CompilerError::AllocationFailed))
}

pub(crate) fn request_size(request: &CompilerRequest, value: usize) -> Result<u64, CompilerError> {
    u64::try_from(value).map_err(|_| request.fail(CompilerError::AllocationFailed))
}

pub(crate) fn charge_lookup(
    request: &CompilerRequest,
    key_bytes: usize,
) -> Result<(), CompilerError> {
    request.lookup(request_size(request, key_bytes)?)
}
