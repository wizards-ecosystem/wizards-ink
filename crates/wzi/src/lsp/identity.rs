use std::collections::HashMap;

use serde_json::Value;
use wizc::api::RetireWithRequest;
use wizc::compiler_control::CompilerRequest;

use crate::compiler::{
    admit_scalar_collection_owner, admit_scalar_owner, charge_collection_retirement_walk,
    charge_lookup, charge_owned_text_retirement_walk, checked_sum, request_capacity, request_size,
};
use crate::queries::{QueryError, request_error};

use super::metering::json_field_with_request;

pub(super) fn document_with_request(
    request: &CompilerRequest,
    params: &Value,
) -> Result<(String, String), QueryError> {
    request.work(1)?;
    let uri = params
        .pointer("/textDocument/uri")
        .and_then(Value::as_str)
        .ok_or_else(|| request_error(request, format_args!("request needs textDocument.uri")))?;
    let uri = request.copy_temporary_text(uri)?;
    charge_owned_text_retirement_walk(request, &uri)?;
    let path = from_uri_with_request(request, &uri)?;
    charge_owned_text_retirement_walk(request, &path)?;
    request.nodes(1)?;
    Ok((uri, path))
}

pub(super) fn document_version_with_request(
    request: &CompilerRequest,
    params: &Value,
) -> Result<i64, QueryError> {
    request.work(1)?;
    let version = params
        .pointer("/textDocument/version")
        .and_then(Value::as_i64)
        .ok_or_else(|| {
            request_error(
                request,
                format_args!("textDocument.version must be a signed 32-bit integer"),
            )
        })?;
    i32::try_from(version).map(i64::from).map_err(|_| {
        request_error(
            request,
            format_args!("textDocument.version must be a signed 32-bit integer"),
        )
    })
}

#[cfg(test)]
pub(super) fn version_key(path: &str) -> String {
    wizc::project::file_key(path)
}

pub(super) fn uri_for_with_request(
    request: &CompilerRequest,
    path: &str,
    document_uris: &HashMap<String, String>,
) -> Result<String, QueryError> {
    let key = version_key_with_request(request, path)?;
    charge_lookup(request, key.len())?;
    match document_uris.get(&key) {
        Some(uri) => request.copy_temporary_text(uri).map_err(QueryError::from),
        None => to_uri_with_request(request, path),
    }
}

pub(super) fn version_key_with_request(
    request: &CompilerRequest,
    path: &str,
) -> Result<String, QueryError> {
    admit_scalar_owner(request)?;
    let key = wizc::project::file_key_with_request(request, path)?;
    charge_owned_text_retirement_walk(request, &key)?;
    Ok(key)
}

#[cfg(test)]
pub(super) fn root_path(params: &Value) -> Result<Option<String>, QueryError> {
    let request = CompilerRequest::new(wizc::compiler_control::CompilerProfile::default());
    let root = root_path_with_request(&request, params);
    request.try_publish()?;
    root
}

pub(super) fn root_path_with_request(
    request: &CompilerRequest,
    params: &Value,
) -> Result<Option<String>, QueryError> {
    request.work(1)?;
    if let Some(value) = json_field_with_request(request, params, "rootUri")?
        && !value.is_null()
    {
        let uri = value
            .as_str()
            .ok_or_else(|| request_error(request, format_args!("rootUri must be a URI or null")))?;
        return from_uri_with_request(request, uri).map(Some);
    }
    if let Some(folders) = json_field_with_request(request, params, "workspaceFolders")?
        && let Some(first) = folders.as_array().and_then(|folders| folders.first())
        && let Some(value) = json_field_with_request(request, first, "uri")?
    {
        let uri = value.as_str().ok_or_else(|| {
            request_error(
                request,
                format_args!("workspace folder URI must be a string"),
            )
        })?;
        return from_uri_with_request(request, uri).map(Some);
    }
    match json_field_with_request(request, params, "rootPath")? {
        Some(value) if !value.is_null() => {
            let path = value.as_str().ok_or_else(|| {
                request_error(request, format_args!("rootPath must be a path or null"))
            })?;
            if windows_network_path(path) {
                return Err(request_error(
                    request,
                    format_args!("rootPath must not name a Windows network or device path"),
                ));
            }
            Ok(Some(request.copy_temporary_text(path)?))
        }
        _ => Ok(None),
    }
}

#[cfg(test)]
pub(super) fn to_uri(path: &str) -> String {
    if path
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file://"))
    {
        from_uri(path).expect("a file URI path must be local");
        return path.to_string();
    }
    if wizc::project::is_virtual_uri(path) {
        return path.to_string();
    }
    let path = if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.to_string()
    };
    let slashed = percent_encode(&path);
    assert!(
        !cfg!(windows) || !slashed.starts_with("//"),
        "a document path must not name a Windows network or device path"
    );
    if slashed.starts_with('/') {
        format!("file://{slashed}")
    } else {
        format!("file:///{slashed}")
    }
}

/// `file:///C:/a/b.wzi` is a Windows path; `file:///home/u/b.wzi` is not.
#[cfg(test)]
pub(super) fn from_uri(uri: &str) -> Result<String, String> {
    if wizc::project::is_virtual_uri(uri) {
        return Ok(uri.to_string());
    }
    let (scheme, hierarchy) = uri.split_once(':').ok_or("document URI needs a scheme")?;
    if !scheme.eq_ignore_ascii_case("file") {
        return Err("document URI has an invalid scheme".to_string());
    }
    if hierarchy.contains(['?', '#']) {
        return Err("file URI must not have a query or fragment".to_string());
    }
    if hierarchy.contains('\\') {
        return Err("file URI path must use forward slashes".to_string());
    }

    let decoded = if let Some(authority_and_path) = hierarchy.strip_prefix("//") {
        let Some(slash) = authority_and_path.find('/') else {
            return Err("file URI needs an absolute path".to_string());
        };
        let authority = percent_decode(&authority_and_path[..slash])?;
        let path = &authority_and_path[slash..];
        let path = percent_decode_path(path)?;
        if !authority.is_empty() && !authority.eq_ignore_ascii_case("localhost") {
            return Err("file URI authority must be empty or localhost".to_string());
        }
        path
    } else if hierarchy.starts_with('/') {
        percent_decode_path(hierarchy)?
    } else {
        return Err("file URI needs an absolute path".to_string());
    };
    if decoded.contains('\0') {
        return Err("file URI path contains a null byte".to_string());
    }
    if cfg!(windows) && decoded.starts_with("//") {
        return Err("file URI path must not name a Windows network share".to_string());
    }
    // A drive letter means the leading slash is part of the URI, not the path.
    Ok(match decoded.strip_prefix('/') {
        Some(rest)
            if cfg!(windows)
                && rest.len() > 1
                && rest.as_bytes()[0].is_ascii_alphabetic()
                && rest.as_bytes()[1] == b':' =>
        {
            rest.to_string()
        }
        _ => decoded,
    })
}

pub(super) fn to_uri_with_request(
    request: &CompilerRequest,
    path: &str,
) -> Result<String, QueryError> {
    request.work(1)?;
    if path
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file://"))
    {
        let decoded = from_uri_with_request(request, path)?;
        decoded.retire_with_request(request)?;
        return request.copy_temporary_text(path).map_err(QueryError::from);
    }
    if wizc::project::is_virtual_uri_with_request(request, path)? {
        return request.copy_temporary_text(path).map_err(QueryError::from);
    }
    let normalized = if cfg!(windows) {
        admit_scalar_collection_owner(request)?;
        let mut bytes = Vec::new();
        let mut capacity = 0;
        request.reserve_vec(&mut bytes, &mut capacity, path.len())?;
        for byte in path.bytes() {
            request.work(1)?;
            admit_scalar_owner(request)?;
            request.push_vec(
                &mut bytes,
                &mut capacity,
                if byte == b'\\' { b'/' } else { byte },
            )?;
        }
        String::from_utf8(bytes).map_err(|_| {
            request_error(
                request,
                format_args!("document path contains invalid UTF-8"),
            )
        })?
    } else {
        request.copy_temporary_text(path)?
    };
    charge_owned_text_retirement_walk(request, &normalized)?;
    if cfg!(windows) && normalized.starts_with("//") {
        return Err(request_error(
            request,
            format_args!("document path must not name a Windows network or device path"),
        ));
    }
    let slashed = percent_encode_with_request(request, &normalized)?;
    charge_owned_text_retirement_walk(request, &slashed)?;
    if slashed.starts_with('/') {
        request
            .format_temporary_text(format_args!("file://{slashed}"))
            .map_err(QueryError::from)
    } else {
        request
            .format_temporary_text(format_args!("file:///{slashed}"))
            .map_err(QueryError::from)
    }
}

pub(super) fn from_uri_with_request(
    request: &CompilerRequest,
    uri: &str,
) -> Result<String, QueryError> {
    request.work(1)?;
    if wizc::project::is_virtual_uri_with_request(request, uri)? {
        return request.copy_temporary_text(uri).map_err(QueryError::from);
    }
    let (scheme, hierarchy) = uri
        .split_once(':')
        .ok_or_else(|| request_error(request, format_args!("document URI needs a scheme")))?;
    request.work(checked_sum(
        request,
        request_size(request, scheme.len())?,
        request_size(request, hierarchy.len())?,
    )?)?;
    if !scheme.eq_ignore_ascii_case("file") {
        return Err(request_error(
            request,
            format_args!("document URI has an invalid scheme"),
        ));
    }
    if hierarchy.contains(['?', '#']) {
        return Err(request_error(
            request,
            format_args!("file URI must not have a query or fragment"),
        ));
    }
    if hierarchy.contains('\\') {
        return Err(request_error(
            request,
            format_args!("file URI path must use forward slashes"),
        ));
    }

    let (decoded, decoded_retirement_admitted) =
        if let Some(authority_and_path) = hierarchy.strip_prefix("//") {
            request.work(1)?;
            let Some(slash) = authority_and_path.find('/') else {
                return Err(request_error(
                    request,
                    format_args!("file URI needs an absolute path"),
                ));
            };
            request.work(request_size(request, request_capacity(request, slash, 1)?)?)?;
            let authority = percent_decode_with_request(request, &authority_and_path[..slash])?;
            charge_owned_text_retirement_walk(request, &authority)?;
            let path = percent_decode_path_with_request(request, &authority_and_path[slash..])?;
            charge_owned_text_retirement_walk(request, &path)?;
            if !authority.is_empty() && !authority.eq_ignore_ascii_case("localhost") {
                return Err(request_error(
                    request,
                    format_args!("file URI authority must be empty or localhost"),
                ));
            }
            (path, true)
        } else if hierarchy.starts_with('/') {
            (percent_decode_path_with_request(request, hierarchy)?, false)
        } else {
            return Err(request_error(
                request,
                format_args!("file URI needs an absolute path"),
            ));
        };
    if !decoded_retirement_admitted {
        charge_owned_text_retirement_walk(request, &decoded)?;
    }
    for byte in decoded.bytes() {
        request.work(1)?;
        if byte == 0 {
            return Err(request_error(
                request,
                format_args!("file URI path contains a null byte"),
            ));
        }
    }
    if cfg!(windows) && decoded.starts_with("//") {
        return Err(request_error(
            request,
            format_args!("file URI path must not name a Windows network share"),
        ));
    }
    if let Some(rest) = decoded.strip_prefix('/')
        && cfg!(windows)
        && rest.len() > 1
        && rest.as_bytes()[0].is_ascii_alphabetic()
        && rest.as_bytes()[1] == b':'
    {
        request.copy_temporary_text(rest).map_err(QueryError::from)
    } else {
        Ok(decoded)
    }
}

pub(super) fn percent_decode_path_with_request(
    request: &CompilerRequest,
    path: &str,
) -> Result<String, QueryError> {
    admit_scalar_collection_owner(request)?;
    let mut bytes = Vec::new();
    let mut capacity = 0;
    request.reserve_vec(&mut bytes, &mut capacity, path.len())?;
    for (index, segment) in path.split('/').enumerate() {
        request.work(1)?;
        if index > 0 {
            admit_scalar_owner(request)?;
            request.push_vec(&mut bytes, &mut capacity, b'/')?;
        }
        let segment = match percent_decode_with_request(request, segment) {
            Ok(segment) => segment,
            Err(error) => {
                if request.poll().is_ok() {
                    charge_collection_retirement_walk(request, bytes.len())?;
                }
                return Err(error);
            }
        };
        charge_owned_text_retirement_walk(request, &segment)?;
        for byte in segment.bytes() {
            request.work(1)?;
            if byte == b'/' || cfg!(windows) && byte == b'\\' {
                charge_collection_retirement_walk(request, bytes.len())?;
                return Err(request_error(
                    request,
                    format_args!("file URI has an encoded path separator"),
                ));
            }
            admit_scalar_owner(request)?;
            request.push_vec(&mut bytes, &mut capacity, byte)?;
        }
    }
    match String::from_utf8(bytes) {
        Ok(text) => Ok(text),
        Err(error) => {
            let bytes = error.into_bytes();
            charge_collection_retirement_walk(request, bytes.len())?;
            Err(request_error(
                request,
                format_args!("file URI contains invalid UTF-8"),
            ))
        }
    }
}

pub(super) fn percent_decode_with_request(
    request: &CompilerRequest,
    text: &str,
) -> Result<String, QueryError> {
    let bytes = text.as_bytes();
    admit_scalar_collection_owner(request)?;
    let mut decoded = Vec::new();
    let mut capacity = 0;
    request.reserve_vec(&mut decoded, &mut capacity, bytes.len())?;
    let mut index = 0;
    while index < bytes.len() {
        request.work(1)?;
        let byte = if bytes[index] == b'%' {
            let Some(high) = bytes.get(index + 1).copied() else {
                charge_collection_retirement_walk(request, decoded.len())?;
                return Err(request_error(
                    request,
                    format_args!("file URI has an incomplete percent escape"),
                ));
            };
            let Some(low) = bytes.get(index + 2).copied() else {
                charge_collection_retirement_walk(request, decoded.len())?;
                return Err(request_error(
                    request,
                    format_args!("file URI has an incomplete percent escape"),
                ));
            };
            let Some(high) = hex_digit(high) else {
                charge_collection_retirement_walk(request, decoded.len())?;
                return Err(request_error(
                    request,
                    format_args!("file URI has an invalid percent escape"),
                ));
            };
            let Some(low) = hex_digit(low) else {
                charge_collection_retirement_walk(request, decoded.len())?;
                return Err(request_error(
                    request,
                    format_args!("file URI has an invalid percent escape"),
                ));
            };
            index += 3;
            high * 16 + low
        } else {
            let byte = bytes[index];
            index += 1;
            byte
        };
        admit_scalar_owner(request)?;
        request.push_vec(&mut decoded, &mut capacity, byte)?;
    }
    match String::from_utf8(decoded) {
        Ok(text) => Ok(text),
        Err(error) => {
            let bytes = error.into_bytes();
            charge_collection_retirement_walk(request, bytes.len())?;
            Err(request_error(
                request,
                format_args!("file URI contains invalid UTF-8"),
            ))
        }
    }
}

pub(super) fn percent_encode_with_request(
    request: &CompilerRequest,
    text: &str,
) -> Result<String, QueryError> {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    admit_scalar_collection_owner(request)?;
    let mut encoded = Vec::new();
    let mut capacity = 0;
    request.reserve_vec(&mut encoded, &mut capacity, text.len())?;
    for byte in text.bytes() {
        request.work(1)?;
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => {
                admit_scalar_owner(request)?;
                request.push_vec(&mut encoded, &mut capacity, byte)?;
            }
            _ => {
                admit_scalar_owner(request)?;
                request.push_vec(&mut encoded, &mut capacity, b'%')?;
                admit_scalar_owner(request)?;
                request.push_vec(&mut encoded, &mut capacity, HEX[(byte >> 4) as usize])?;
                admit_scalar_owner(request)?;
                request.push_vec(&mut encoded, &mut capacity, HEX[(byte & 0x0f) as usize])?;
            }
        }
    }
    String::from_utf8(encoded).map_err(|_| {
        request_error(
            request,
            format_args!("document path contains invalid UTF-8"),
        )
    })
}

fn windows_network_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    cfg!(windows)
        && bytes.len() >= 2
        && matches!(bytes[0], b'/' | b'\\')
        && matches!(bytes[1], b'/' | b'\\')
}

#[cfg(test)]
fn percent_encode(text: &str) -> String {
    use std::fmt::Write as _;

    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => {
                encoded.push(byte as char);
            }
            _ => {
                let _ = write!(encoded, "%{byte:02X}");
            }
        }
    }
    encoded
}

#[cfg(test)]
fn percent_decode(text: &str) -> Result<String, String> {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let Some(hex) = bytes.get(index + 1..index + 3) else {
                return Err("file URI has an incomplete percent escape".to_string());
            };
            let hex = std::str::from_utf8(hex)
                .map_err(|_| "file URI has an invalid percent escape".to_string())?;
            let byte = u8::from_str_radix(hex, 16)
                .map_err(|_| "file URI has an invalid percent escape".to_string())?;
            decoded.push(byte);
            index += 3;
            continue;
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    String::from_utf8(decoded).map_err(|_| "file URI contains invalid UTF-8".to_string())
}

#[cfg(test)]
fn percent_decode_path(path: &str) -> Result<String, String> {
    let mut decoded = String::with_capacity(path.len());
    for (index, segment) in path.split('/').enumerate() {
        if index > 0 {
            decoded.push('/');
        }
        let segment = percent_decode(segment)?;
        if segment.contains('/') || cfg!(windows) && segment.contains('\\') {
            return Err("file URI has an encoded path separator".to_string());
        }
        decoded.push_str(&segment);
    }
    Ok(decoded)
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}
