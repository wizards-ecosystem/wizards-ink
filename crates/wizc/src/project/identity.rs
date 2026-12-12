use std::path::Path;
use std::sync::Arc;

pub use wizexec::io::identity::{file_key, is_virtual_uri, same_file};
use wizexec::io::identity::{normalize, virtual_uri};

use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{append_prepaid_text, retire_owned_text, text_eq};
use crate::compiler_control::{CompilerControl, CompilerError, CompilerRequest};

pub(crate) fn file_key_arc_with_request(
    request: &CompilerRequest,
    file: &str,
) -> Result<Arc<str>, CompilerError> {
    let key = file_key_with_request(request, file)?;
    let shared = request.copy_shared_text(&key)?;
    retire_owned_text(request.control(), key)?;
    Ok(shared)
}

pub fn file_key_with_request(
    request: &CompilerRequest,
    file: &str,
) -> Result<String, CompilerError> {
    file_key_in(request.control(), file)
}

pub(crate) fn path_text_with_request(
    request: &CompilerRequest,
    path: &Path,
) -> Result<String, CompilerError> {
    path_text_in(request.control(), path)
}

pub(super) fn path_text_in(meter: &CompilerControl, path: &Path) -> Result<String, CompilerError> {
    path_text_platform(meter, path)
}

pub fn same_file_with_request(
    request: &CompilerRequest,
    left: &str,
    right: &str,
) -> Result<bool, CompilerError> {
    let meter = request.control();
    let left = file_key_in(meter, left)?;
    let right = file_key_in(meter, right)?;
    let same = text_eq(meter, &left, &right)?;
    retire_owned_text(meter, left)?;
    retire_owned_text(meter, right)?;
    Ok(same)
}

pub(crate) fn file_key_in(budget: &dyn Budget, file: &str) -> Result<String, CompilerError> {
    file_key_for_in(budget, file, cfg!(windows))
}

pub fn is_virtual_uri_with_request(
    request: &CompilerRequest,
    text: &str,
) -> Result<bool, CompilerError> {
    is_virtual_uri_in(request.control(), text)
}

pub(super) fn is_virtual_uri_in(budget: &dyn Budget, text: &str) -> Result<bool, CompilerError> {
    budget.poll()?;
    let result = virtual_uri(text, &mut |work| budget.work(work))?;
    budget.poll()?;
    Ok(result)
}

#[cfg(unix)]
fn path_text_platform(meter: &CompilerControl, path: &Path) -> Result<String, CompilerError> {
    use std::os::unix::ffi::OsStrExt;

    path_text_from_bytes(meter, path.as_os_str().as_bytes())
}

#[cfg(all(not(unix), not(windows)))]
fn path_text_platform(meter: &CompilerControl, path: &Path) -> Result<String, CompilerError> {
    path_text_from_bytes(meter, path.as_os_str().as_encoded_bytes())
}

#[cfg(windows)]
fn path_text_platform(meter: &CompilerControl, path: &Path) -> Result<String, CompilerError> {
    use std::os::windows::ffi::OsStrExt;

    super::paths::scan_bytes(meter, path.as_os_str().len())?;
    let mut output = String::new();
    let mut capacity = 0;
    if let Some(text) = path.to_str() {
        append_prepaid_text(meter, &mut output, &mut capacity, text)?;
        meter.poll()?;
        return Ok(output);
    }
    for decoded in char::decode_utf16(path.as_os_str().encode_wide()) {
        let character = decoded.unwrap_or(char::REPLACEMENT_CHARACTER);
        let mut encoded = [0; 4];
        append_prepaid_text(
            meter,
            &mut output,
            &mut capacity,
            character.encode_utf8(&mut encoded),
        )?;
    }
    meter.poll()?;
    Ok(output)
}

fn file_key_for_in(
    budget: &dyn Budget,
    file: &str,
    windows: bool,
) -> Result<String, CompilerError> {
    budget.poll()?;
    let key = normalize(
        file,
        windows,
        |work| budget.work(work),
        |output, capacity, text| append_prepaid_text(budget, output, capacity, text),
    )?;
    budget.poll()?;
    Ok(key)
}

#[cfg(not(windows))]
fn path_text_from_bytes(meter: &CompilerControl, bytes: &[u8]) -> Result<String, CompilerError> {
    super::paths::scan_bytes(meter, bytes.len())?;
    let mut output = String::new();
    let mut capacity = 0;
    for chunk in bytes.utf8_chunks() {
        if !chunk.valid().is_empty() {
            append_prepaid_text(meter, &mut output, &mut capacity, chunk.valid())?;
        }
        if !chunk.invalid().is_empty() {
            append_prepaid_text(meter, &mut output, &mut capacity, "\u{fffd}")?;
        }
    }
    meter.poll()?;
    Ok(output)
}
