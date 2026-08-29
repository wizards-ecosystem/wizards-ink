//! `wzi lsp` — the Language Server Protocol over the same queries.
//!
//! LSP is a shape, not a source of truth: every answer below is one call into
//! [`crate::queries`], translated into what an editor expects. Nothing here
//! knows anything the CLI does not.
//!
//! Two translations are the server's own work and nobody else's. Positions
//! cross the wire in **UTF-16** code units, which is what LSP counts by
//! default and what the compiler does not, so every position converts in and
//! every range converts out. And a URI is not a path: it arrives
//! percent-encoded and has to leave that way, or a client matching documents
//! by string drops the diagnostics on the floor.

use std::collections::HashMap;
use std::io::{BufRead, Write};

use serde_json::{Value, json};

use crate::queries::Service;

pub fn run(input: &mut dyn BufRead, out: &mut dyn Write) -> std::io::Result<()> {
    let mut service = Service::new();
    let mut versions = HashMap::new();
    let mut shutting_down = false;
    loop {
        let message = match read_message(input) {
            Frame::Message(message) => message,
            Frame::Eof => return Ok(()),
            // A bad frame is not a reason to vanish: an editor cannot tell a
            // crashed server from a quiet one.
            Frame::Malformed(why) => {
                error(out, Value::Null, -32700, why)?;
                continue;
            }
        };
        let id = message.get("id").cloned();
        let method = message
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let params = message.get("params").cloned().unwrap_or_else(|| json!({}));

        if shutting_down && method != "exit" {
            if let Some(id) = id {
                error(out, id, -32600, "the server is shutting down")?;
            }
            continue;
        }

        match method.as_str() {
            "initialize" => {
                if let Some(root) = root_path(&params) {
                    let _ = service.call("open", &json!({ "root": root }));
                }
                reply(
                    out,
                    id,
                    json!({
                        "capabilities": {
                            "textDocumentSync": { "openClose": true, "change": 1 },
                            "positionEncoding": "utf-16",
                            "hoverProvider": true,
                            "definitionProvider": true,
                            "renameProvider": true,
                            "completionProvider": { "triggerCharacters": ["."] },
                            "documentFormattingProvider": true,
                            "codeActionProvider": true,
                        },
                        "serverInfo": { "name": "wzi", "version": env!("CARGO_PKG_VERSION") },
                    }),
                )?;
            }
            "initialized" => {}
            "shutdown" => {
                shutting_down = true;
                reply(out, id, Value::Null)?;
            }
            // LSP: exiting without a `shutdown` first is a failure.
            "exit" => {
                return if shutting_down {
                    Ok(())
                } else {
                    Err(std::io::Error::other("exit without shutdown"))
                };
            }
            "textDocument/didOpen" => {
                if let (Some(path), Some(text)) = (
                    document_uri(&params).as_deref().map(from_uri),
                    params.pointer("/textDocument/text").and_then(Value::as_str),
                ) {
                    service.open_buffer(&path, text.to_string());
                    if let Some(version) = document_version(&params) {
                        versions.insert(version_key(&path), version);
                    }
                    publish(&mut service, out)?;
                }
            }
            "textDocument/didChange" => {
                let Some(path) = document_uri(&params).as_deref().map(from_uri) else {
                    continue;
                };
                // The server syncs whole documents. A notification with no
                // change is a no-op, and one carrying a *range* is a client
                // doing something the server did not advertise — neither is a
                // reason to replace the buffer with nothing.
                let change = params.pointer("/contentChanges/0");
                if let Some(change) = change
                    && change.get("range").is_none()
                    && let Some(text) = change.get("text").and_then(Value::as_str)
                {
                    service.open_buffer(&path, text.to_string());
                    if let Some(version) = document_version(&params) {
                        versions.insert(version_key(&path), version);
                    }
                    publish(&mut service, out)?;
                }
            }
            "textDocument/didSave" => publish(&mut service, out)?,
            "textDocument/didClose" => {
                if let Some(path) = document_uri(&params).as_deref().map(from_uri) {
                    // Clear the squiggles before forgetting the document, or
                    // they stay on screen forever.
                    notify(
                        out,
                        "textDocument/publishDiagnostics",
                        json!({ "uri": to_uri(&path), "diagnostics": [] }),
                    )?;
                    service.close(&path);
                    versions.remove(&version_key(&path));
                }
            }
            "textDocument/hover" => {
                let contents = at(&mut service, &params, "hover")
                    .ok()
                    .filter(|value| !value.is_null())
                    .map(|value| json!({ "kind": "markdown", "value": hover_text(&value) }));
                match contents {
                    Some(contents) => reply(out, id, json!({ "contents": contents }))?,
                    None => reply(out, id, Value::Null)?,
                }
            }
            "textDocument/definition" => match at(&mut service, &params, "definition") {
                Ok(value) if !value.is_null() => {
                    let file = value["file"].as_str().unwrap_or_default();
                    reply(
                        out,
                        id,
                        json!({
                            "uri": to_uri(file),
                            "range": wide_range(&service, file, &value),
                        }),
                    )?;
                }
                _ => reply(out, id, Value::Null)?,
            },
            "textDocument/rename" => match rename_at(&mut service, &params) {
                Ok(change) => reply(out, id, workspace_edit(&service, &versions, &change))?,
                Err(message) => {
                    if let Some(id) = id {
                        error(out, id, -32602, &message)?;
                    }
                }
            },
            "textDocument/completion" => {
                // After a `.`, offer what can follow it; everywhere else, offer
                // everything nameable. `members` answers with nothing when the
                // cursor is not after a dot, which is the same test.
                let members = at(&mut service, &params, "members")
                    .ok()
                    .and_then(|value| value.as_array().cloned())
                    .unwrap_or_default();
                // Away from a dot, the compiler already knows what belongs
                // here — a cursor is a hole — so what would fit sorts first.
                let ranked = if members.is_empty() {
                    fitting(&mut service, &params)
                } else {
                    Vec::new()
                };
                let items: Vec<Value> = if members.is_empty() {
                    at(&mut service, &params, "symbols")
                        .ok()
                        .and_then(|value| value.as_array().cloned())
                        .unwrap_or_default()
                } else {
                    members
                }
                .into_iter()
                .map(|symbol| {
                    let name = symbol["name"].as_str().unwrap_or("");
                    let rank = ranked.iter().position(|fit| fit == name);
                    let mut item = json!({
                        "label": symbol["name"],
                        "detail": symbol["ty"],
                        "kind": completion_kind(symbol["kind"].as_str().unwrap_or("")),
                        "sortText": format!("{:03}{name}", rank.unwrap_or(500)),
                    });
                    if rank == Some(0) {
                        item["preselect"] = json!(true);
                    }
                    item
                })
                .collect();
                reply(out, id, json!({ "isIncomplete": false, "items": items }))?;
            }
            "textDocument/codeAction" => {
                // A `MachineApplicable` fix-it is a code action: this is how
                // `wzi fix`'s repairs reach the editor.
                let actions = code_actions(&service, &params);
                reply(out, id, json!(actions))?;
            }
            "textDocument/formatting" => {
                let path = document_uri(&params).as_deref().map(from_uri);
                let formatted = path
                    .as_ref()
                    .and_then(|path| service.call("format", &json!({ "file": path })).ok())
                    .and_then(|value| value["text"].as_str().map(str::to_string));
                match (formatted, path.and_then(|p| whole_file(&service, &p))) {
                    (Some(text), Some(end)) => {
                        reply(out, id, json!([{ "range": end, "newText": text }]))?;
                    }
                    _ => reply(out, id, Value::Null)?,
                }
            }
            _ => {
                if let Some(id) = id {
                    error(out, id, -32601, &format!("no method `{method}`"))?;
                }
            }
        }
    }
}

fn hover_text(value: &Value) -> String {
    let what = value["what"].as_str().unwrap_or("expression").to_string();
    let ty = value["ty"].as_str().unwrap_or("");
    let mut text = if ty.is_empty() {
        what
    } else {
        format!("{what}: {ty}")
    };
    let effects: Vec<&str> = value["effects"]
        .as_array()
        .map(|list| list.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if !effects.is_empty() {
        text.push_str(&format!("\n\nuses {}", effects.join(", ")));
    }
    if let Some(docs) = value["docs"].as_str()
        && !docs.is_empty()
    {
        text.push_str(&format!("\n\n---\n\n{docs}"));
    }
    text
}

/// Every machine-applicable fix on a diagnostic overlapping the request's
/// range, as a workspace edit the editor can apply.
fn code_actions(service: &Service, params: &Value) -> Vec<Value> {
    let Some(path) = document_uri(params).as_deref().map(from_uri) else {
        return Vec::new();
    };
    let Some(session) = service.session_of(&path) else {
        return Vec::new();
    };
    let start = params
        .pointer("/range/start/line")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let end = params
        .pointer("/range/end/line")
        .and_then(Value::as_u64)
        .unwrap_or(u32::MAX as u64) as u32;

    let mut actions = Vec::new();
    for entry in session.diagnostics() {
        if entry.file != path || entry.end.line < start || entry.start.line > end {
            continue;
        }
        for fix in &entry.diagnostic.fixits {
            if fix.edits.is_empty()
                || fix.applicability != wizc::diagnostics::Applicability::MachineApplicable
            {
                continue;
            }
            let edits: Vec<Value> = fix
                .edits
                .iter()
                .filter_map(|edit| {
                    let start = session.at_utf16(&path, edit.span.start)?;
                    let end = session.at_utf16(&path, edit.span.end)?;
                    Some(json!({
                        "range": {
                            "start": { "line": start.line, "character": start.column },
                            "end": { "line": end.line, "character": end.column },
                        },
                        "newText": edit.replacement,
                    }))
                })
                .collect();
            actions.push(json!({
                "title": fix.message,
                "kind": "quickfix",
                "diagnostics": [{
                    "range": wide_span(session, &path, entry.diagnostic.span),
                    "code": entry.diagnostic.code,
                    "message": entry.diagnostic.message,
                }],
                "edit": { "changes": { to_uri(&path): edits } },
            }));
        }
    }
    actions
}

/// The whole document, as the range a full-file edit replaces.
fn whole_file(service: &Service, path: &str) -> Option<Value> {
    let session = service.session_of(path)?;
    let source = session.source(path)?;
    let end = session.at_utf16(path, source.len() as u32)?;
    Some(json!({
        "start": { "line": 0, "character": 0 },
        "end": { "line": end.line, "character": end.column },
    }))
}

/// Runs a positional query, converting the editor's UTF-16 column first.
/// The names that would fit at a position, best first.
///
/// `fits` ranks by what already has the type and then by what would have it
/// after a call, and drops anything the enclosing `uses` clause would not
/// allow — so completion inherits all three for nothing.
fn fitting(service: &mut Service, params: &Value) -> Vec<String> {
    let Ok(hole) = at(service, params, "fits") else {
        return Vec::new();
    };
    hole["fits"]
        .as_array()
        .map(|fits| {
            fits.iter()
                .filter_map(|fit| fit["text"].as_str())
                .map(|text| text.split('(').next().unwrap_or(text).to_string())
                .collect()
        })
        .unwrap_or_default()
}

fn at(service: &mut Service, params: &Value, method: &str) -> Result<Value, String> {
    let uri = document_uri(params).ok_or("no textDocument.uri")?;
    let path = from_uri(&uri);
    let line = params
        .pointer("/position/line")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let character = params
        .pointer("/position/character")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    // An editor counts a column in UTF-16 code units and the query service
    // counts it in characters, so the offset is what the two agree on.
    let column = service
        .session_of(&path)
        .and_then(|session| {
            let offset = session.offset_of_utf16(&path, line, character)?;
            session.at(&path, offset).map(|at| at.column)
        })
        .unwrap_or(character);
    service.call(
        method,
        &json!({ "file": path, "line": line, "column": column }),
    )
}

fn rename_at(service: &mut Service, params: &Value) -> Result<Value, String> {
    let uri = document_uri(params).ok_or("no textDocument.uri")?;
    let path = from_uri(&uri);
    let line = params
        .pointer("/position/line")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let character = params
        .pointer("/position/character")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let new_name = params
        .get("newName")
        .and_then(Value::as_str)
        .ok_or("rename needs `newName`")?;
    let column = service
        .session_of(&path)
        .and_then(|session| {
            let offset = session.offset_of_utf16(&path, line, character)?;
            session.at(&path, offset).map(|at| at.column)
        })
        .unwrap_or(character);
    service.call(
        "rename",
        &json!({
            "file": path,
            "line": line,
            "column": column,
            "new_name": new_name,
        }),
    )
}

fn workspace_edit(service: &Service, versions: &HashMap<String, i64>, change: &Value) -> Value {
    let mut document_changes = Vec::new();
    for file_edits in change["edits"].as_array().into_iter().flatten() {
        let Some(file) = file_edits["file"].as_str() else {
            continue;
        };
        let Some(session) = service.session_of(file) else {
            continue;
        };
        let edits: Vec<Value> = file_edits["edits"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|edit| {
                let span = crate::span_of(edit);
                let start = session.at_utf16(file, span.start)?;
                let end = session.at_utf16(file, span.end)?;
                Some(json!({
                    "range": {
                        "start": { "line": start.line, "character": start.column },
                        "end": { "line": end.line, "character": end.column },
                    },
                    "newText": edit["replacement"],
                }))
            })
            .collect();
        document_changes.push(json!({
            "textDocument": {
                "uri": to_uri(file),
                "version": versions.get(&version_key(file)),
            },
            "edits": edits,
        }));
    }
    for rename in change["renames"].as_array().into_iter().flatten() {
        let (Some(old_file), Some(new_file)) =
            (rename["old_file"].as_str(), rename["new_file"].as_str())
        else {
            continue;
        };
        document_changes.push(json!({
            "kind": "rename",
            "oldUri": to_uri(old_file),
            "newUri": to_uri(new_file),
        }));
    }
    json!({ "documentChanges": document_changes })
}

fn publish(service: &mut Service, out: &mut dyn Write) -> std::io::Result<()> {
    let Ok(found) = service.call("diagnostics", &json!({})) else {
        return Ok(());
    };
    let all = found.as_array().cloned().unwrap_or_default();
    // One notification per file, including the clean ones: an editor clears a
    // file's squiggles only when it is told the file has none.
    let mut files: Vec<String> = Vec::new();
    for session in service.sessions() {
        for path in session.files() {
            if !files.contains(&path) {
                files.push(path);
            }
        }
    }
    for file in files {
        let session = service.session_of(&file);
        let mine: Vec<Value> = all
            .iter()
            .filter(|d| d["file"].as_str() == Some(file.as_str()))
            .map(|d| {
                json!({
                    "range": if session.is_some() {
                        wide_range(service, &file, d)
                    } else {
                        byte_range(&d["start"], &d["end"])
                    },
                    "severity": if d["severity"] == "error" { 1 } else { 2 },
                    "code": d["code"],
                    "source": "wzi",
                    "message": d["message"],
                })
            })
            .collect();
        notify(
            out,
            "textDocument/publishDiagnostics",
            json!({ "uri": to_uri(&file), "diagnostics": mine }),
        )?;
    }
    Ok(())
}

fn completion_kind(kind: &str) -> u32 {
    match kind {
        "function" | "builtin" => 3,
        "constant" => 21,
        "struct" => 22,
        "enum" => 13,
        "variant" => 20,
        "module" => 9,
        _ => 6,
    }
}

/// A range whose columns are UTF-16 code units, as LSP counts them.
fn wide_range(service: &Service, file: &str, value: &Value) -> Value {
    let span = crate::span_of(value);
    match service.session_of(file) {
        Some(session) => wide_span(session, file, span),
        None => byte_range(&value["start"], &value["end"]),
    }
}

fn wide_span(session: &wizc::api::Session, file: &str, span: wizc::span::Span) -> Value {
    let start = session.at_utf16(file, span.start);
    let end = session.at_utf16(file, span.end);
    match (start, end) {
        (Some(start), Some(end)) => json!({
            "start": { "line": start.line, "character": start.column },
            "end": { "line": end.line, "character": end.column },
        }),
        _ => json!({
            "start": { "line": 0, "character": 0 },
            "end": { "line": 0, "character": 0 },
        }),
    }
}

fn byte_range(start: &Value, end: &Value) -> Value {
    json!({
        "start": { "line": start["line"], "character": start["column"] },
        "end": { "line": end["line"], "character": end["column"] },
    })
}

fn document_uri(params: &Value) -> Option<String> {
    params
        .pointer("/textDocument/uri")
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn document_version(params: &Value) -> Option<i64> {
    params
        .pointer("/textDocument/version")
        .and_then(Value::as_i64)
}

fn version_key(path: &str) -> String {
    let path = path.replace('\\', "/");
    if cfg!(windows) {
        path.to_ascii_lowercase()
    } else {
        path
    }
}

fn root_path(params: &Value) -> Option<String> {
    params
        .get("rootUri")
        .and_then(Value::as_str)
        .map(from_uri)
        .or_else(|| {
            params
                .pointer("/workspaceFolders/0/uri")
                .and_then(Value::as_str)
                .map(from_uri)
        })
        .or_else(|| {
            params
                .get("rootPath")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
}

/// `file:///C:/a/b.wzi` is a Windows path; `file:///home/u/b.wzi` is not.
fn from_uri(uri: &str) -> String {
    let Some(path) = uri.strip_prefix("file://") else {
        return percent_decode(uri);
    };
    let decoded = if path.starts_with('/') {
        percent_decode(path)
    } else if let Some(path) = path.strip_prefix("localhost/") {
        format!("/{}", percent_decode(path))
    } else {
        format!("//{}", percent_decode(path))
    };
    // A drive letter means the leading slash is part of the URI, not the path.
    match decoded.strip_prefix('/') {
        Some(rest) if rest.len() > 1 && rest.as_bytes()[1] == b':' => rest.to_string(),
        _ => decoded,
    }
}

fn to_uri(path: &str) -> String {
    if path.starts_with("file://") {
        return path.to_string();
    }
    let slashed = percent_encode(&path.replace('\\', "/"));
    if let Some(unc) = slashed.strip_prefix("//") {
        return format!("file://{unc}");
    }
    if slashed.starts_with('/') {
        format!("file://{slashed}")
    } else {
        format!("file:///{slashed}")
    }
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(byte) = u8::from_str_radix(hex, 16) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

// ---- the wire ----

enum Frame {
    Message(Value),
    Eof,
    Malformed(&'static str),
}

fn read_message(input: &mut dyn BufRead) -> Frame {
    let mut length = None;
    let mut header = String::new();
    loop {
        header.clear();
        match input.read_line(&mut header) {
            Ok(0) => return Frame::Eof,
            Ok(_) => {}
            Err(_) => return Frame::Eof,
        }
        let line = header.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some(value) = line.strip_prefix("Content-Length:") {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let Some(length) = length else {
        return Frame::Malformed("a message needs a Content-Length header");
    };
    let mut body = vec![0u8; length];
    if input.read_exact(&mut body).is_err() {
        return Frame::Malformed("the message is shorter than its Content-Length");
    }
    match serde_json::from_slice(&body) {
        Ok(value) => Frame::Message(value),
        Err(_) => Frame::Malformed("the message body is not JSON"),
    }
}

fn write_message(out: &mut dyn Write, payload: &Value) -> std::io::Result<()> {
    let body = payload.to_string();
    write!(out, "Content-Length: {}\r\n\r\n{}", body.len(), body)?;
    out.flush()
}

fn reply(out: &mut dyn Write, id: Option<Value>, result: Value) -> std::io::Result<()> {
    let Some(id) = id else {
        return Ok(());
    };
    write_message(
        out,
        &json!({ "jsonrpc": "2.0", "id": id, "result": result }),
    )
}

fn error(out: &mut dyn Write, id: Value, code: i32, message: &str) -> std::io::Result<()> {
    write_message(
        out,
        &json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message },
        }),
    )
}

fn notify(out: &mut dyn Write, method: &str, params: Value) -> std::io::Result<()> {
    write_message(
        out,
        &json!({ "jsonrpc": "2.0", "method": method, "params": params }),
    )
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use serde_json::{Value, json};

    use crate::serve::tests::{PROGRAM, scratch};

    /// Frames a script the way an editor does, runs the server, and unframes
    /// what came back.
    fn talk(messages: &[Value]) -> Vec<Value> {
        talk_raw(&frame(messages)).0
    }

    fn frame(messages: &[Value]) -> Vec<u8> {
        let mut input = Vec::new();
        for message in messages {
            let body = message.to_string();
            input.extend_from_slice(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes());
            input.extend_from_slice(body.as_bytes());
        }
        input
    }

    fn talk_raw(input: &[u8]) -> (Vec<Value>, bool) {
        let mut out = Vec::new();
        let ok = super::run(&mut Cursor::new(input.to_vec()), &mut out).is_ok();
        (unframe(&out), ok)
    }

    fn unframe(bytes: &[u8]) -> Vec<Value> {
        let mut out = Vec::new();
        let mut rest = bytes;
        while let Some(at) = find(rest, b"\r\n\r\n") {
            let header = std::str::from_utf8(&rest[..at]).expect("utf-8 header");
            let length: usize = header
                .lines()
                .find_map(|line| line.strip_prefix("Content-Length:"))
                .and_then(|value| value.trim().parse().ok())
                .expect("a length");
            let start = at + 4;
            let body = &rest[start..start + length];
            out.push(serde_json::from_slice(body).expect("a message"));
            rest = &rest[start + length..];
        }
        out
    }

    fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack
            .windows(needle.len())
            .position(|window| window == needle)
    }

    fn uri(path: &str) -> String {
        format!("file:///{path}")
    }

    fn opened(path: &str, text: &str) -> Vec<Value> {
        vec![
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": { "textDocument": { "uri": uri(path), "text": text } },
            }),
        ]
    }

    fn bye() -> Vec<Value> {
        vec![
            json!({ "jsonrpc": "2.0", "id": 99, "method": "shutdown", "params": {} }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
        ]
    }

    fn script(parts: &[&[Value]]) -> Vec<Value> {
        let mut all = Vec::new();
        for part in parts {
            all.extend(part.iter().cloned());
        }
        all
    }

    fn publishes<'a>(out: &'a [Value], path: &str) -> Option<&'a Value> {
        out.iter().rfind(|m| {
            m["method"] == json!("textDocument/publishDiagnostics")
                && m["params"]["uri"]
                    .as_str()
                    .is_some_and(|u| u.contains(path))
        })
    }

    fn reply(out: &[Value], id: i64) -> Value {
        out.iter()
            .find(|m| m["id"] == json!(id))
            .unwrap_or_else(|| panic!("a reply to {id}"))
            .clone()
    }

    const BROKEN: &str = "fn main() {\n    print(\"hi\")\n}\n";

    #[test]
    fn initialize_announces_what_the_server_can_do() {
        let out = talk(&script(&[
            &[json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} })],
            &bye(),
        ]));
        let capabilities = &out[0]["result"]["capabilities"];
        assert_eq!(capabilities["hoverProvider"], json!(true));
        assert_eq!(capabilities["definitionProvider"], json!(true));
        assert_eq!(capabilities["renameProvider"], json!(true));
        assert_eq!(capabilities["documentFormattingProvider"], json!(true));
        assert_eq!(capabilities["codeActionProvider"], json!(true));
        // Positions cross the wire in UTF-16, and the server says so.
        assert_eq!(capabilities["positionEncoding"], json!("utf-16"));
    }

    #[test]
    fn semantic_rename_uses_client_versions_for_open_documents() {
        let root = std::env::temp_dir().join(format!(
            "wzi-lsp-rename-{}-{}",
            std::process::id(),
            std::thread::current()
                .name()
                .unwrap_or("test")
                .replace("::", "_")
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).expect("project directory");
        let models = root.join("src/models.wzi");
        let main = root.join("src/main.wzi");
        let models_source =
            include_str!("../../wizc/tests/fixtures/embedded/projects/rename/semantic/models.wzi");
        std::fs::write(&models, models_source).expect("models source");
        std::fs::write(
            &main,
            include_str!("../../wizc/tests/fixtures/embedded/projects/rename/semantic/main.wzi"),
        )
        .expect("main source");
        let document = json!({ "uri": uri(&models.display().to_string()) });
        let out = talk(&script(&[
            &[json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootPath": root.display().to_string() },
            })],
            &[json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": uri(&models.display().to_string()),
                        "version": 7,
                        "text": models_source,
                    },
                },
            })],
            &[json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": document,
                    "position": { "line": 18, "character": 8 },
                    "newName": "describe_user",
                },
            })],
            &bye(),
        ]));
        let changes = reply(&out, 2)["result"]["documentChanges"]
            .as_array()
            .expect("document changes")
            .clone();
        assert_eq!(changes.len(), 2, "{changes:?}");
        assert!(
            changes.iter().any(|change| {
                change["textDocument"]["uri"]
                    .as_str()
                    .is_some_and(|uri| uri.ends_with("models.wzi"))
                    && change["textDocument"]["version"] == 7
            }),
            "{changes:?}"
        );
        assert!(
            changes.iter().any(|change| {
                change["textDocument"]["uri"]
                    .as_str()
                    .is_some_and(|uri| uri.ends_with("main.wzi"))
                    && change["textDocument"]["version"].is_null()
            }),
            "{changes:?}"
        );
        assert!(changes.iter().any(|change| {
            change["edits"]
                .as_array()
                .is_some_and(|edits| edits.iter().any(|edit| edit["newText"] == "describe_user"))
        }));
    }

    #[test]
    fn module_rename_includes_lsp_rename_file() {
        let root = std::env::temp_dir().join(format!(
            "wzi-lsp-module-rename-{}-{}",
            std::process::id(),
            std::thread::current()
                .name()
                .unwrap_or("test")
                .replace("::", "_")
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).expect("project directory");
        let models = root.join("src/models.wzi");
        std::fs::write(
            &models,
            include_str!("../../wizc/tests/fixtures/embedded/projects/rename/semantic/models.wzi"),
        )
        .expect("models source");
        std::fs::write(
            root.join("src/main.wzi"),
            include_str!("../../wizc/tests/fixtures/embedded/projects/rename/semantic/main.wzi"),
        )
        .expect("main source");
        let out = talk(&script(&[
            &[json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootPath": root.display().to_string() },
            })],
            &[json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": { "uri": uri(&models.display().to_string()) },
                    "position": { "line": 0, "character": 0 },
                    "newName": "entities",
                },
            })],
            &bye(),
        ]));
        let changes = reply(&out, 2)["result"]["documentChanges"]
            .as_array()
            .expect("document changes")
            .clone();
        let rename = changes
            .iter()
            .find(|change| change["kind"] == "rename")
            .expect("RenameFile");
        assert!(rename["oldUri"].as_str().unwrap().ends_with("models.wzi"));
        assert!(rename["newUri"].as_str().unwrap().ends_with("entities.wzi"));
    }

    #[test]
    fn opening_a_document_publishes_its_diagnostics() {
        let path = scratch("lsp_open.wzi", PROGRAM);
        let out = talk(&script(&[&opened(&path, BROKEN), &bye()]));
        let found = publishes(&out, "lsp_open.wzi").expect("a publish")["params"]["diagnostics"]
            .as_array()
            .expect("diagnostics")
            .clone();
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0]["code"], json!("missing-effect"));
        assert_eq!(found[0]["severity"], json!(1));
    }

    #[test]
    fn a_clean_file_publishes_an_empty_list_so_squiggles_clear() {
        let path = scratch("lsp_clean.wzi", PROGRAM);
        let out = talk(&script(&[&opened(&path, PROGRAM), &bye()]));
        assert_eq!(
            publishes(&out, "lsp_clean.wzi").expect("a publish")["params"]["diagnostics"],
            json!([])
        );
    }

    #[test]
    fn a_second_document_does_not_evict_the_first() {
        let first = scratch("lsp_first.wzi", BROKEN);
        let second = scratch("lsp_second.wzi", PROGRAM);
        let document = json!({ "uri": uri(&first) });
        let out = talk(&script(&[
            &opened(&first, BROKEN),
            &opened(&second, PROGRAM),
            &[
                json!({
                    "jsonrpc": "2.0", "method": "textDocument/didSave",
                    "params": { "textDocument": document },
                }),
                json!({
                    "jsonrpc": "2.0", "id": 2, "method": "textDocument/formatting",
                    "params": { "textDocument": document, "options": {} },
                }),
            ],
            &bye(),
        ]));
        // The first file's diagnostics are still refreshed...
        let found = publishes(&out, "lsp_first.wzi").expect("a publish")["params"]["diagnostics"]
            .as_array()
            .expect("diagnostics")
            .clone();
        assert_eq!(found.len(), 1, "{found:?}");
        // ...and formatting it still works.
        assert!(reply(&out, 2)["result"].is_array(), "{:?}", reply(&out, 2));
    }

    #[test]
    fn a_buffer_with_no_file_on_disk_is_still_a_program() {
        let out = talk(&script(&[&opened("untitled1.wzi", BROKEN), &bye()]));
        let found = publishes(&out, "untitled1.wzi").expect("a publish")["params"]["diagnostics"]
            .as_array()
            .expect("diagnostics")
            .clone();
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0]["code"], json!("missing-effect"));
    }

    #[test]
    fn a_change_with_nothing_in_it_changes_nothing() {
        let path = scratch("lsp_nochange.wzi", PROGRAM);
        let document = json!({ "uri": uri(&path) });
        let out = talk(&script(&[
            &opened(&path, PROGRAM),
            &[
                json!({
                    "jsonrpc": "2.0", "method": "textDocument/didChange",
                    "params": { "textDocument": document, "contentChanges": [] },
                }),
                json!({
                    "jsonrpc": "2.0", "id": 2, "method": "textDocument/formatting",
                    "params": { "textDocument": document, "options": {} },
                }),
            ],
            &bye(),
        ]));
        let edits = reply(&out, 2)["result"].as_array().expect("edits").clone();
        assert_eq!(edits[0]["newText"], json!(PROGRAM), "the document survived");
    }

    #[test]
    fn a_range_change_is_ignored_rather_than_obeyed() {
        // The server advertises whole-document sync; a client sending ranges
        // must not have its buffer replaced by the fragment.
        let path = scratch("lsp_range.wzi", PROGRAM);
        let document = json!({ "uri": uri(&path) });
        let out = talk(&script(&[
            &opened(&path, PROGRAM),
            &[
                json!({
                    "jsonrpc": "2.0", "method": "textDocument/didChange",
                    "params": {
                        "textDocument": document,
                        "contentChanges": [{
                            "range": {
                                "start": { "line": 0, "character": 0 },
                                "end": { "line": 0, "character": 1 },
                            },
                            "text": "x",
                        }],
                    },
                }),
                json!({
                    "jsonrpc": "2.0", "id": 2, "method": "textDocument/formatting",
                    "params": { "textDocument": document, "options": {} },
                }),
            ],
            &bye(),
        ]));
        let edits = reply(&out, 2)["result"].as_array().expect("edits").clone();
        assert_eq!(edits[0]["newText"], json!(PROGRAM));
    }

    #[test]
    fn positions_and_ranges_are_utf16() {
        // `tag` sits at UTF-16 character 26 and byte column 32: three astral
        // emoji ahead of it count two units each and four bytes each.
        let source = "fn main() uses io {\n    let tag = 1\n    let xs = [\"🎉🎉🎉\", \"{tag}\"]\n    print(\"{xs}\")\n}\n";
        let path = scratch("lsp_wide.wzi", source);
        let document = json!({ "uri": uri(&path) });
        let out = talk(&script(&[
            &opened(&path, source),
            &[json!({
                "jsonrpc": "2.0", "id": 2, "method": "textDocument/definition",
                "params": { "textDocument": document, "position": { "line": 2, "character": 26 } },
            })],
            &bye(),
        ]));
        let found = reply(&out, 2);
        assert_eq!(
            found["result"]["range"]["start"]["line"],
            json!(1),
            "{found}"
        );
    }

    #[test]
    fn a_fix_it_reaches_the_editor_as_a_code_action() {
        let path = scratch("lsp_fix.wzi", BROKEN);
        let document = json!({ "uri": uri(&path) });
        let out = talk(&script(&[
            &opened(&path, BROKEN),
            &[json!({
                "jsonrpc": "2.0", "id": 2, "method": "textDocument/codeAction",
                "params": {
                    "textDocument": document,
                    "range": {
                        "start": { "line": 0, "character": 0 },
                        "end": { "line": 0, "character": 0 },
                    },
                    "context": { "diagnostics": [] },
                },
            })],
            &bye(),
        ]));
        let actions = reply(&out, 2)["result"]
            .as_array()
            .expect("actions")
            .clone();
        assert_eq!(actions.len(), 1, "{actions:?}");
        assert_eq!(actions[0]["kind"], json!("quickfix"));
        let edits = actions[0]["edit"]["changes"]
            .as_object()
            .expect("changes")
            .values()
            .next()
            .expect("edits")
            .as_array()
            .expect("a list")
            .clone();
        assert_eq!(edits[0]["newText"], json!(" uses io"));
    }

    #[test]
    fn closing_a_document_clears_its_squiggles() {
        let path = scratch("lsp_close.wzi", BROKEN);
        let document = json!({ "uri": uri(&path) });
        let out = talk(&script(&[
            &opened(&path, BROKEN),
            &[json!({
                "jsonrpc": "2.0", "method": "textDocument/didClose",
                "params": { "textDocument": document },
            })],
            &bye(),
        ]));
        assert_eq!(
            publishes(&out, "lsp_close.wzi").expect("a publish")["params"]["diagnostics"],
            json!([])
        );
    }

    #[test]
    fn a_bad_frame_is_an_error_not_a_disappearance() {
        let mut input = b"Content-Length: 3\r\n\r\nnot".to_vec();
        input.extend_from_slice(&frame(&script(&[
            &[json!({ "jsonrpc": "2.0", "id": 7, "method": "initialize", "params": {} })],
            &bye(),
        ])));
        let (out, ok) = talk_raw(&input);
        assert!(ok, "the server survived");
        assert_eq!(out[0]["error"]["code"], json!(-32700));
        // ...and the session kept going.
        assert!(out.iter().any(|m| m["id"] == json!(7)));
    }

    #[test]
    fn a_header_with_no_length_is_an_error_not_a_disappearance() {
        let mut input = b"X-Nonsense: 1\r\n\r\n".to_vec();
        input.extend_from_slice(&frame(&bye()));
        let (out, ok) = talk_raw(&input);
        assert!(ok);
        assert_eq!(out[0]["error"]["code"], json!(-32700));
    }

    #[test]
    fn shutdown_closes_the_door_and_exit_needs_it() {
        let out = talk(&script(&[
            &[json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} })],
            &[json!({ "jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": {} })],
            &[json!({ "jsonrpc": "2.0", "id": 3, "method": "textDocument/hover", "params": {} })],
            &[json!({ "jsonrpc": "2.0", "method": "exit", "params": {} })],
        ]));
        assert_eq!(reply(&out, 3)["error"]["code"], json!(-32600));

        // Exiting without a shutdown is a failure, as LSP requires.
        let (_, ok) = talk_raw(&frame(&[
            json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
        ]));
        assert!(!ok);
    }

    #[test]
    fn a_uri_leaves_the_way_it_arrived() {
        assert_eq!(super::from_uri("file:///C:/a%20b/c.wzi"), "C:/a b/c.wzi");
        assert_eq!(super::from_uri("file:///home/u/c.wzi"), "/home/u/c.wzi");
        assert_eq!(super::to_uri("C:/a b/c.wzi"), "file:///C:/a%20b/c.wzi");
        assert_eq!(super::to_uri("/home/u/c.wzi"), "file:///home/u/c.wzi");
        assert_eq!(
            super::from_uri("file://server/share/a%20b.wzi"),
            "//server/share/a b.wzi"
        );
        assert_eq!(
            super::to_uri(r"\\server\share\a b.wzi"),
            "file://server/share/a%20b.wzi"
        );
        assert_eq!(
            super::to_uri(&super::from_uri("file://server/share/a%20b.wzi")),
            "file://server/share/a%20b.wzi"
        );
        assert_eq!(
            super::from_uri("file://localhost/C:/a%20b.wzi"),
            "C:/a b.wzi"
        );
        assert_eq!(
            super::to_uri(&super::from_uri("file:///C:/a%20b/c.wzi")),
            "file:///C:/a%20b/c.wzi"
        );
    }

    #[test]
    fn initialize_accepts_a_workspace_folder_when_legacy_roots_are_absent() {
        assert_eq!(
            super::root_path(&json!({
                "rootUri": null,
                "rootPath": null,
                "workspaceFolders": [{ "uri": "file:///C:/a%20b", "name": "a b" }],
            })),
            Some("C:/a b".to_string())
        );
    }

    #[test]
    fn hover_completion_and_definition_answer() {
        let path = scratch("lsp_queries.wzi", PROGRAM);
        let document = json!({ "uri": uri(&path) });
        let out = talk(&script(&[
            &opened(&path, PROGRAM),
            &[
                json!({
                    "jsonrpc": "2.0", "id": 2, "method": "textDocument/hover",
                    "params": { "textDocument": document, "position": { "line": 5, "character": 17 } },
                }),
                json!({
                    "jsonrpc": "2.0", "id": 3, "method": "textDocument/definition",
                    "params": { "textDocument": document, "position": { "line": 5, "character": 17 } },
                }),
                json!({
                    "jsonrpc": "2.0", "id": 4, "method": "textDocument/completion",
                    "params": { "textDocument": document, "position": { "line": 6, "character": 10 } },
                }),
            ],
            &bye(),
        ]));
        let hover = reply(&out, 2)["result"]["contents"]["value"]
            .as_str()
            .expect("hover text")
            .to_string();
        assert!(hover.contains("fn double"), "{hover}");
        assert!(hover.contains("fn(Int) -> Int"), "{hover}");
        assert_eq!(reply(&out, 3)["result"]["range"]["start"]["line"], json!(0));
        let items = reply(&out, 4)["result"]["items"]
            .as_array()
            .expect("items")
            .clone();
        assert!(items.iter().any(|item| item["label"] == json!("total")));
        assert!(items.iter().any(|item| item["label"] == json!("double")));
    }

    #[test]
    fn completion_puts_what_would_fit_first() {
        // A cursor is a hole, so completion knows the type that belongs here
        // and offers what already has it before anything else — and the file
        // does not have to parse for that to work.
        const HALF: &str = "fn double(n: Int) -> Int {\n    n * 2\n}\n\nfn label() -> String {\n    \"x\"\n}\n\nfn main() uses io {\n    let n = 3\n    let s = \"y\"\n    let total: Int = \n    print(\"{total}{s}{label()}\")\n}\n";
        let path = scratch("lsp_fits.wzi", HALF);
        let out = talk(&script(&[
            &opened(&path, HALF),
            &[json!({
                "jsonrpc": "2.0", "id": 2, "method": "textDocument/completion",
                "params": {
                    "textDocument": { "uri": uri(&path) },
                    "position": { "line": 11, "character": 21 },
                },
            })],
            &bye(),
        ]));
        let items = reply(&out, 2)["result"]["items"]
            .as_array()
            .expect("items")
            .clone();
        let mut ranked: Vec<(&str, &str)> = items
            .iter()
            .map(|item| {
                (
                    item["sortText"].as_str().unwrap_or(""),
                    item["label"].as_str().unwrap_or(""),
                )
            })
            .collect();
        ranked.sort();
        let best: Vec<&str> = ranked.iter().take(2).map(|(_, name)| *name).collect();
        assert!(best.contains(&"n"), "{ranked:?}");
        assert!(
            !best.contains(&"s") && !best.contains(&"label"),
            "a String does not fit an Int: {ranked:?}"
        );
        assert!(
            items
                .iter()
                .any(|item| item["label"] == json!("n") && item["preselect"] == json!(true)),
            "{items:?}"
        );
    }

    #[test]
    fn an_unknown_method_is_an_error_not_a_hang() {
        let out = talk(&script(&[
            &[json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} })],
            &[
                json!({ "jsonrpc": "2.0", "id": 2, "method": "textDocument/nonsense", "params": {} }),
            ],
            &bye(),
        ]));
        assert_eq!(reply(&out, 2)["error"]["code"], json!(-32601));
    }
}
