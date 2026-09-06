use std::convert::Infallible;

use crate::compiler_control::materialize::{Budget, append_text};
use crate::compiler_control::{CompilerError, CompilerRequest};

/// A stable identity key for a file name supplied by a frontend.
pub fn file_key(file: &str) -> String {
    file_key_for(file, cfg!(windows))
}

pub fn file_key_with_request(
    request: &CompilerRequest,
    file: &str,
) -> Result<String, CompilerError> {
    file_key_with_budget(request.control(), file)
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

pub(crate) fn file_key_with_budget(
    meter: &dyn Budget,
    file: &str,
) -> Result<String, CompilerError> {
    file_key_for_with_budget(meter, file, cfg!(windows))
}

fn file_key_for_with_budget(
    meter: &dyn Budget,
    file: &str,
    windows: bool,
) -> Result<String, CompilerError> {
    meter.poll()?;
    let key = normalize(
        file,
        windows,
        |work| meter.work(work),
        |output, capacity, text| append_text(meter, output, capacity, text),
    )?;
    meter.poll()?;
    Ok(key)
}

pub fn same_file(left: &str, right: &str) -> bool {
    file_key(left) == file_key(right)
}

/// Non-file document URIs are document identities, not filesystem paths.
pub fn is_virtual_uri(text: &str) -> bool {
    let result: Result<_, Infallible> = virtual_uri(text, &mut |_| Ok(()));
    result.unwrap_or_else(|never| match never {})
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

#[cfg(test)]
mod tests;
