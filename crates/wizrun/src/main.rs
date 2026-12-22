#![warn(clippy::unwrap_used)]
#![deny(clippy::print_stdout, clippy::print_stderr)]
#![cfg_attr(not(test), warn(clippy::too_many_lines))]

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use wizrt::closed::Guest;

struct Host {
    stdout: Guest<std::io::Stdout>,
    stderr: Guest<std::io::Stderr>,
}

impl wizrt::TargetDriver for Host {
    wizrt::refuse_all_but_console!();

    fn stdout(&mut self, text: &str) -> Result<(), wizrt::WriteFailed> {
        self.stdout
            .write_all(text.as_bytes())
            .map_err(|_| wizrt::WriteFailed)
    }

    fn stderr(&mut self, text: &str) -> Result<(), wizrt::WriteFailed> {
        self.stderr
            .write_all(text.as_bytes())
            .map_err(|_| wizrt::WriteFailed)
    }
}

fn main() -> ExitCode {
    let mut arguments = std::env::args_os();
    let _program = arguments.next();
    let (Some(path), None) = (arguments.next().map(PathBuf::from), arguments.next()) else {
        return report(format_args!("usage: wizrun <artifact>"), ExitCode::from(2));
    };
    let bytes = match read_artifact(&path) {
        Ok(bytes) => bytes,
        Err(error) => {
            return report(
                format_args!("error: cannot read {}: {error}", path.display()),
                ExitCode::FAILURE,
            );
        }
    };
    let mut host = Host {
        stdout: Guest::new(std::io::stdout()),
        stderr: Guest::new(std::io::stderr()),
    };
    match wizrt::run(&bytes, &mut host) {
        Ok(_) => ExitCode::SUCCESS,
        Err(wizrt::ExecutionError::Decode(wizrt::DecodeError::UnknownVersion)) => report(
            format_args!("error: artifact version is unsupported"),
            ExitCode::FAILURE,
        ),
        Err(error) => host.stdout.closed().or(host.stderr.closed()).map_or_else(
            || report(format_args!("error: {error}"), ExitCode::FAILURE),
            ExitCode::from,
        ),
    }
}

/// The one path to stderr, which ends quietly when its reader has gone.
fn report(message: std::fmt::Arguments<'_>, code: ExitCode) -> ExitCode {
    match writeln!(std::io::stderr().lock(), "{message}") {
        Ok(()) => code,
        Err(error) => wizrt::closed::exit_for(&error).map_or(ExitCode::FAILURE, ExitCode::from),
    }
}

fn read_artifact(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    let mut file = std::fs::File::open(path)?;
    let declared_length = file.metadata()?.len();
    if declared_length > wizrt::MAX_ARTIFACT_BYTES as u64 {
        return Err(artifact_too_large());
    }

    read_bounded(
        &mut file,
        declared_length as usize,
        wizrt::MAX_ARTIFACT_BYTES,
    )
}

fn artifact_too_large() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        format!(
            "artifact exceeds the {}-byte limit",
            wizrt::MAX_ARTIFACT_BYTES
        ),
    )
}

fn read_bounded(
    reader: &mut impl Read,
    declared_length: usize,
    max_bytes: usize,
) -> std::io::Result<Vec<u8>> {
    if declared_length > max_bytes {
        return Err(artifact_too_large());
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(declared_length)
        .map_err(|_| allocation_failed())?;
    let mut chunk = [0_u8; 8192];
    loop {
        if bytes.len() == max_bytes {
            return match read_retry(reader, &mut chunk[..1])? {
                0 => Ok(bytes),
                _ => Err(artifact_too_large()),
            };
        }
        let read_length = chunk.len().min(max_bytes - bytes.len());
        let read = read_retry(reader, &mut chunk[..read_length])?;
        if read == 0 {
            return Ok(bytes);
        }
        reserve_growth(&mut bytes, read, max_bytes)?;
        bytes.extend_from_slice(&chunk[..read]);
    }
}

fn allocation_failed() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::OutOfMemory,
        "cannot allocate the artifact buffer",
    )
}

fn read_retry(reader: &mut impl Read, buffer: &mut [u8]) -> std::io::Result<usize> {
    loop {
        match reader.read(buffer) {
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            result => return result,
        }
    }
}

fn reserve_growth(bytes: &mut Vec<u8>, additional: usize, max_bytes: usize) -> std::io::Result<()> {
    let Some(target) = planned_capacity(bytes.len(), bytes.capacity(), additional, max_bytes)?
    else {
        return Ok(());
    };
    bytes
        .try_reserve_exact(target - bytes.len())
        .map_err(|_| allocation_failed())
}

fn planned_capacity(
    length: usize,
    capacity: usize,
    additional: usize,
    max_bytes: usize,
) -> std::io::Result<Option<usize>> {
    let required = length
        .checked_add(additional)
        .filter(|required| *required <= max_bytes)
        .ok_or_else(artifact_too_large)?;
    if required <= capacity {
        return Ok(None);
    }
    Ok(Some(
        capacity
            .checked_mul(2)
            .unwrap_or(max_bytes)
            .max(required)
            .min(max_bytes),
    ))
}

#[cfg(test)]
mod tests;
