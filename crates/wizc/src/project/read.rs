use std::io::{self, Read};
use std::path::Path;

use crate::compiler_control::{
    CompilerControl, CompilerError, CompilerRequest, CompilerUsage, logical_capacity_growth,
};

use super::LoadError;

const CHUNK_BYTES: usize = 4_096;

pub fn read_source_with_request(
    request: &CompilerRequest,
    path: &Path,
) -> Result<String, CompilerError> {
    read_source(request, path, true)
}

/// Reads one source in a batch while leaving ordinary load errors recoverable.
pub fn read_source_in_batch_with_request(
    request: &CompilerRequest,
    path: &Path,
) -> Result<String, CompilerError> {
    read_source(request, path, false)
}

fn read_source(
    request: &CompilerRequest,
    path: &Path,
    stop_on_load_error: bool,
) -> Result<String, CompilerError> {
    let control = request.control();
    control.poll()?;
    precharge_file_open_and_retirement(request)?;
    let file = std::fs::File::open(path)
        .map_err(|error| unreadable(control, path, error, stop_on_load_error))?;
    control.poll()?;
    source_with_policy(control, file, path, stop_on_load_error)
}

pub(in crate::project) fn precharge_file_open_and_retirement(
    request: &CompilerRequest,
) -> Result<(), CompilerError> {
    request.control().charge_work(2)
}

#[cfg(any(test, not(target_family = "wasm")))]
pub(super) fn source(
    control: &CompilerControl,
    input: impl Read,
    path: &Path,
) -> Result<String, CompilerError> {
    source_with_policy(control, input, path, true)
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn source_in_batch(
    control: &CompilerControl,
    input: impl Read,
    path: &Path,
) -> Result<String, CompilerError> {
    source_with_policy(control, input, path, false)
}

fn source_with_policy(
    control: &CompilerControl,
    mut input: impl Read,
    path: &Path,
    stop_on_load_error: bool,
) -> Result<String, CompilerError> {
    let mut bytes = Vec::new();
    let mut capacity = 0_u64;
    let mut chunk = [0_u8; CHUNK_BYTES];
    loop {
        let remaining = control.limits().source_bytes - bytes.len() as u64;
        let requested = (remaining.min(CHUNK_BYTES as u64 - 1) + 1) as usize;
        let count = fill(
            control,
            &mut input,
            &mut chunk[..requested],
            path,
            stop_on_load_error,
        )?;
        if count == 0 {
            break;
        }
        let length = bytes.len() as u64 + count as u64;
        control.check_source_bytes(length)?;
        let next_capacity = logical_capacity_growth(capacity, length)
            .ok_or_else(|| stop(control, control.budget_error()))?;
        let moved = if next_capacity > capacity {
            bytes.len() as u64
        } else {
            0
        };
        let work = moved
            .checked_add(count as u64)
            .and_then(|work| work.checked_add(u64::from(capacity == 0)))
            .ok_or_else(|| stop(control, control.budget_error()))?;
        control.charge(CompilerUsage {
            work,
            storage: next_capacity - capacity,
            ..CompilerUsage::default()
        })?;
        let requested_capacity = usize::try_from(next_capacity)
            .map_err(|_| stop(control, CompilerError::AllocationFailed))?;
        bytes
            .try_reserve_exact(requested_capacity - bytes.len())
            .map_err(|_| stop(control, CompilerError::AllocationFailed))?;
        capacity = next_capacity;
        bytes.extend_from_slice(&chunk[..count]);
    }
    control.charge_work(bytes.len() as u64)?;
    String::from_utf8(bytes).map_err(|_| {
        unreadable(
            control,
            path,
            io::Error::new(
                io::ErrorKind::InvalidData,
                "stream did not contain valid UTF-8",
            ),
            stop_on_load_error,
        )
    })
}

fn fill(
    control: &CompilerControl,
    input: &mut impl Read,
    chunk: &mut [u8],
    path: &Path,
    stop_on_load_error: bool,
) -> Result<usize, CompilerError> {
    let mut filled = 0;
    while filled < chunk.len() {
        control.poll()?;
        match input.read(&mut chunk[filled..]) {
            Ok(0) => break,
            Ok(count) => filled += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                control.charge_work(1)?;
                continue;
            }
            Err(error) => return Err(unreadable(control, path, error, stop_on_load_error)),
        }
    }
    Ok(filled)
}

fn unreadable(
    control: &CompilerControl,
    path: &Path,
    error: io::Error,
    stop_on_load_error: bool,
) -> CompilerError {
    match LoadError::unreadable_with_control(control, path, &error) {
        Ok(error) => {
            let error = CompilerError::Load(error);
            if stop_on_load_error {
                stop(control, error)
            } else {
                error
            }
        }
        Err(error) => stop(control, error),
    }
}

fn stop(control: &CompilerControl, error: CompilerError) -> CompilerError {
    control.stop(error.clone());
    control.stop_reason().unwrap_or(error)
}

#[cfg(test)]
mod tests;
