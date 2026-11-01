use std::convert::Infallible;
use std::path::Path;
use std::sync::Arc;

use crate::compiler_control::materialize::{Budget, append_owned_text, retire_owned_text, text_eq};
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
    file_key_with_budget(request.control(), file)
}

pub(crate) fn path_text_with_request(
    request: &CompilerRequest,
    path: &Path,
) -> Result<String, CompilerError> {
    path_text_with_control(request.control(), path)
}

pub(super) fn path_text_with_control(
    control: &CompilerControl,
    path: &Path,
) -> Result<String, CompilerError> {
    path_text_platform(control, path)
}

pub fn same_file(left: &str, right: &str) -> bool {
    file_key(left) == file_key(right)
}

/// A stable identity key for a file name supplied by a frontend.
pub fn file_key(file: &str) -> String {
    file_key_for(file, cfg!(windows))
}

pub(super) fn file_key_for(file: &str, windows: bool) -> String {
    let result: Result<_, Infallible> = normalize(
        file,
        windows,
        |_| Ok(()),
        |output, _, text| {
            output.push_str(text);
            Ok(())
        },
    );
    result.unwrap_or_else(|never| match never {})
}

pub fn same_file_with_request(
    request: &CompilerRequest,
    left: &str,
    right: &str,
) -> Result<bool, CompilerError> {
    let meter = request.control();
    let left = file_key_with_budget(meter, left)?;
    let right = file_key_with_budget(meter, right)?;
    let same = text_eq(meter, &left, &right)?;
    retire_owned_text(meter, left)?;
    retire_owned_text(meter, right)?;
    Ok(same)
}

pub(crate) fn file_key_with_budget(
    budget: &dyn Budget,
    file: &str,
) -> Result<String, CompilerError> {
    file_key_for_with_budget(budget, file, cfg!(windows))
}

/// Non-file document URIs are document identities, not filesystem paths.
pub fn is_virtual_uri(text: &str) -> bool {
    let result: Result<_, Infallible> = virtual_uri(text, &mut |_| Ok(()));
    result.unwrap_or_else(|never| match never {})
}

pub fn is_virtual_uri_with_request(
    request: &CompilerRequest,
    text: &str,
) -> Result<bool, CompilerError> {
    is_virtual_uri_with_budget(request.control(), text)
}

pub(super) fn is_virtual_uri_with_budget(
    budget: &dyn Budget,
    text: &str,
) -> Result<bool, CompilerError> {
    budget.poll()?;
    let result = virtual_uri(text, &mut |work| budget.work(work))?;
    budget.poll()?;
    Ok(result)
}

#[cfg(unix)]
fn path_text_platform(control: &CompilerControl, path: &Path) -> Result<String, CompilerError> {
    use std::os::unix::ffi::OsStrExt;

    path_text_from_bytes(control, path.as_os_str().as_bytes())
}

#[cfg(all(not(unix), not(windows)))]
fn path_text_platform(control: &CompilerControl, path: &Path) -> Result<String, CompilerError> {
    path_text_from_bytes(control, path.as_os_str().as_encoded_bytes())
}

#[cfg(windows)]
fn path_text_platform(control: &CompilerControl, path: &Path) -> Result<String, CompilerError> {
    use std::os::windows::ffi::OsStrExt;

    super::paths::scan_bytes(control, path.as_os_str().len())?;
    let mut output = String::new();
    let mut capacity = 0;
    if let Some(text) = path.to_str() {
        append_owned_text(control, &mut output, &mut capacity, text)?;
        control.poll()?;
        return Ok(output);
    }
    for decoded in char::decode_utf16(path.as_os_str().encode_wide()) {
        let character = decoded.unwrap_or(char::REPLACEMENT_CHARACTER);
        let mut encoded = [0; 4];
        append_owned_text(
            control,
            &mut output,
            &mut capacity,
            character.encode_utf8(&mut encoded),
        )?;
    }
    control.poll()?;
    Ok(output)
}

fn normalize<E>(
    file: &str,
    windows: bool,
    mut work: impl FnMut(u64) -> Result<(), E>,
    mut append: impl FnMut(&mut String, &mut u64, &str) -> Result<(), E>,
) -> Result<String, E> {
    let mut output = String::new();
    let mut capacity = 0;
    if virtual_uri(file, &mut work)? {
        append(&mut output, &mut capacity, "u\0")?;
        append(&mut output, &mut capacity, file)?;
        return Ok(output);
    }
    let separator = |byte| byte == b'/' || (windows && byte == b'\\');
    work(1)?;
    let rooted = file.as_bytes().first().copied().is_some_and(separator);
    work(1)?;
    let second = file.as_bytes().get(1).copied();
    let unc = rooted && second.is_some_and(separator);
    let drive_rooted = if windows && second == Some(b':') {
        work(1)?;
        file.as_bytes().get(2).copied().is_some_and(separator)
    } else {
        false
    };
    append(&mut output, &mut capacity, "p\0")?;
    if unc {
        append(&mut output, &mut capacity, "//")?;
    } else if rooted {
        append(&mut output, &mut capacity, "/")?;
    }
    let mut from = 0;
    let mut emitted = false;
    let mut ends_in_colon = false;
    for offset in 0..=file.len() {
        work(1)?;
        if offset != file.len() && !separator(file.as_bytes()[offset]) {
            continue;
        }
        let component = &file[from..offset];
        from = offset + 1;
        work(1)?;
        if component.is_empty() {
            continue;
        }
        if component.len() == 1 {
            work(1)?;
            if component.as_bytes()[0] == b'.' {
                continue;
            }
        }
        if emitted {
            append(&mut output, &mut capacity, "/")?;
        }
        let mut copied = 0;
        if windows {
            for index in 0..component.len() {
                work(1)?;
                let byte = component.as_bytes()[index];
                if byte.is_ascii_uppercase() {
                    append(&mut output, &mut capacity, &component[copied..index])?;
                    let mut encoded = [0; 4];
                    let lower = char::from(byte.to_ascii_lowercase()).encode_utf8(&mut encoded);
                    append(&mut output, &mut capacity, lower)?;
                    copied = index + 1;
                }
            }
        }
        append(&mut output, &mut capacity, &component[copied..])?;
        emitted = true;
        if drive_rooted {
            work(1)?;
            ends_in_colon = component.as_bytes().last() == Some(&b':');
        }
    }
    if drive_rooted && ends_in_colon {
        append(&mut output, &mut capacity, "/")?;
    }
    Ok(output)
}

fn file_key_for_with_budget(
    budget: &dyn Budget,
    file: &str,
    windows: bool,
) -> Result<String, CompilerError> {
    budget.poll()?;
    let key = normalize(
        file,
        windows,
        |work| budget.work(work),
        |output, capacity, text| append_owned_text(budget, output, capacity, text),
    )?;
    budget.poll()?;
    Ok(key)
}

fn virtual_uri<E>(text: &str, work: &mut impl FnMut(u64) -> Result<(), E>) -> Result<bool, E> {
    let mut colon = None;
    for index in 0..text.len() {
        work(1)?;
        let byte = text.as_bytes()[index];
        if byte == b':' {
            colon = Some(index);
            break;
        }
    }
    let Some(colon) = colon else { return Ok(false) };
    work(1)?;
    if colon == 0 {
        return Ok(false);
    }
    work(1)?;
    let first_is_letter = text.as_bytes()[0].is_ascii_alphabetic();
    if colon == 1 && first_is_letter {
        return Ok(false);
    }
    work(1)?;
    if colon == 4 {
        let mut file_scheme = true;
        for index in 0..4 {
            work(2)?;
            let left = text.as_bytes()[index];
            let right = b"file"[index];
            if left.to_ascii_lowercase() != right {
                file_scheme = false;
                break;
            }
        }
        if file_scheme {
            return Ok(false);
        }
    }
    if !first_is_letter {
        return Ok(false);
    }
    for index in 0..colon {
        work(1)?;
        let byte = text.as_bytes()[index];
        if !byte.is_ascii_alphanumeric() && !matches!(byte, b'+' | b'-' | b'.') {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(not(windows))]
fn path_text_from_bytes(control: &CompilerControl, bytes: &[u8]) -> Result<String, CompilerError> {
    super::paths::scan_bytes(control, bytes.len())?;
    let mut output = String::new();
    let mut capacity = 0;
    for chunk in bytes.utf8_chunks() {
        if !chunk.valid().is_empty() {
            append_owned_text(control, &mut output, &mut capacity, chunk.valid())?;
        }
        if !chunk.invalid().is_empty() {
            append_owned_text(control, &mut output, &mut capacity, "\u{fffd}")?;
        }
    }
    control.poll()?;
    Ok(output)
}

#[cfg(test)]
mod tests;
