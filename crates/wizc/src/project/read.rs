use std::io::{self, Read};
use std::path::Path;

use crate::compiler_control::budget::Budget;
use crate::compiler_control::{
    CompilerControl, CompilerError, CompilerRequest, CompilerUsage, logical_capacity_growth,
};

use super::LoadError;
use super::loading::LoadFailureMode;

const CHUNK_BYTES: usize = 4_096;

pub fn read_source_with_request(
    request: &CompilerRequest,
    path: &Path,
) -> Result<String, CompilerError> {
    read_source(request, path, LoadFailureMode::Stop)
}

/// One source in a batch, leaving ordinary load errors recoverable.
pub fn read_source_in_batch_with_request(
    request: &CompilerRequest,
    path: &Path,
) -> Result<String, CompilerError> {
    read_source(request, path, LoadFailureMode::Recover)
}

pub(super) fn read_source(
    request: &CompilerRequest,
    path: &Path,
    failure: LoadFailureMode,
) -> Result<String, CompilerError> {
    let meter = request.control();
    meter.poll()?;
    precharge_file_open_and_retirement(request)?;
    let file =
        std::fs::File::open(path).map_err(|error| unreadable(meter, path, &error, failure))?;
    meter.poll()?;
    read_stream(meter, file, path, failure)
}

/// A source a program names, not one its caller pipes in: the open cannot wait on a FIFO writer,
/// and what is neither a file nor a directory is refused.
pub(super) fn read_named_source(
    request: &CompilerRequest,
    path: &Path,
    failure: LoadFailureMode,
) -> Result<String, CompilerError> {
    let meter = request.control();
    meter.poll()?;
    precharge_file_open_and_retirement(request)?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NONBLOCK);
    let file = options
        .open(path)
        .map_err(|error| unreadable(meter, path, &error, failure))?;
    let metadata = file
        .metadata()
        .map_err(|error| unreadable(meter, path, &error, failure))?;
    if !metadata.is_file() && !metadata.is_dir() {
        return Err(failure.resolve(meter, LoadError::not_regular(request, path)));
    }
    meter.poll()?;
    read_stream(meter, file, path, failure)
}

pub(super) fn precharge_file_open_and_retirement(
    request: &CompilerRequest,
) -> Result<(), CompilerError> {
    request.control().charge_work(2)
}

pub(super) fn read_stream(
    meter: &CompilerControl,
    mut input: impl Read,
    path: &Path,
    failure: LoadFailureMode,
) -> Result<String, CompilerError> {
    let mut bytes = Vec::new();
    let mut capacity = 0_u64;
    let mut chunk = [0_u8; CHUNK_BYTES];
    loop {
        let remaining = meter.limits().source_bytes - bytes.len() as u64;
        let requested = (remaining.min(CHUNK_BYTES as u64 - 1) + 1) as usize;
        let count = fill(meter, &mut input, &mut chunk[..requested], path, failure)?;
        if count == 0 {
            break;
        }
        let length = bytes.len() as u64 + count as u64;
        meter.check_source_bytes(length)?;
        let next_capacity =
            logical_capacity_growth(capacity, length).ok_or_else(|| meter.overflow_error())?;
        let moved = if next_capacity > capacity {
            bytes.len() as u64
        } else {
            0
        };
        let work = moved
            .checked_add(count as u64)
            .and_then(|work| work.checked_add(u64::from(capacity == 0)))
            .ok_or_else(|| meter.overflow_error())?;
        meter.charge(CompilerUsage {
            work,
            storage: next_capacity - capacity,
            ..CompilerUsage::default()
        })?;
        let requested_capacity = usize::try_from(next_capacity)
            .map_err(|_| meter.stop_error(CompilerError::AllocationFailed))?;
        bytes
            .try_reserve_exact(requested_capacity - bytes.len())
            .map_err(|_| meter.stop_error(CompilerError::AllocationFailed))?;
        capacity = next_capacity;
        bytes.extend_from_slice(&chunk[..count]);
    }
    meter.charge_work(bytes.len() as u64)?;
    String::from_utf8(bytes).map_err(|_| {
        unreadable(
            meter,
            path,
            &io::Error::new(
                io::ErrorKind::InvalidData,
                "stream did not contain valid UTF-8",
            ),
            failure,
        )
    })
}

fn unreadable(
    meter: &CompilerControl,
    path: &Path,
    error: &io::Error,
    failure: LoadFailureMode,
) -> CompilerError {
    failure.resolve(meter, LoadError::unreadable_in(meter, path, error))
}

fn fill(
    meter: &CompilerControl,
    input: &mut impl Read,
    chunk: &mut [u8],
    path: &Path,
    failure: LoadFailureMode,
) -> Result<usize, CompilerError> {
    let mut filled = 0;
    while filled < chunk.len() {
        meter.poll()?;
        match input.read(&mut chunk[filled..]) {
            Ok(0) => break,
            Ok(count) => filled += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => meter.charge_work(1)?,
            Err(error) => return Err(unreadable(meter, path, &error, failure)),
        }
    }
    Ok(filled)
}

#[cfg(test)]
mod tests;
