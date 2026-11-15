use crate::compiler_control::{CompilerError, CompilerRequest};

pub fn charge_collection_retirement_walk(
    request: &CompilerRequest,
    length: usize,
) -> Result<(), CompilerError> {
    request.work(1)?;
    for _ in 0..length {
        request.work(1)?;
    }
    Ok(())
}

pub fn charge_owned_text_retirement_walk(
    request: &CompilerRequest,
    text: &str,
) -> Result<(), CompilerError> {
    if text.is_empty() {
        Ok(())
    } else {
        request.work(1)
    }
}

pub fn checked_sum(request: &CompilerRequest, left: u64, right: u64) -> Result<u64, CompilerError> {
    left.checked_add(right)
        .ok_or_else(|| request.fail(CompilerError::AllocationFailed))
}

pub fn checked_capacity(
    request: &CompilerRequest,
    current: usize,
    additional: usize,
) -> Result<usize, CompilerError> {
    current
        .checked_add(additional)
        .ok_or_else(|| request.fail(CompilerError::AllocationFailed))
}

pub fn charge_lookup(request: &CompilerRequest, key_bytes: usize) -> Result<(), CompilerError> {
    request.lookup(request_size(request, key_bytes)?)
}

pub fn request_size(request: &CompilerRequest, value: usize) -> Result<u64, CompilerError> {
    u64::try_from(value).map_err(|_| request.fail(CompilerError::AllocationFailed))
}

#[derive(Debug)]
pub struct MeteredVec<T> {
    pub items: Vec<T>,
    pub capacity: u64,
}

impl<T> MeteredVec<T> {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            capacity: 0,
        }
    }

    pub fn push(&mut self, request: &CompilerRequest, item: T) -> Result<(), CompilerError> {
        if self.capacity == 0 {
            request.work(1)?;
        }
        request.work(1)?;
        request.push_vec(&mut self.items, &mut self.capacity, item)
    }
}

impl<T> Default for MeteredVec<T> {
    fn default() -> Self {
        Self::new()
    }
}

pub fn charge_scalar_collection_retirement_walk(
    request: &CompilerRequest,
    capacity: u64,
    length: usize,
) -> Result<(), CompilerError> {
    if capacity == 0 {
        return Ok(());
    }
    charge_collection_retirement_walk(request, length)?;
    request.poll()
}
