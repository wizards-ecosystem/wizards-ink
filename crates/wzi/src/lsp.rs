//! `wzi lsp` — the Language Server Protocol over the same queries.
//!
//! LSP is a shape, not a source of truth: every answer below is one call into
//! [`crate::queries`], translated into what an editor expects. Nothing here
//! knows anything the CLI does not.

use std::io::{BufRead, Write};

use serde_json::{Value, json};
use wizc::api::Session;

use crate::queries::Service;

pub fn run(input: &mut dyn BufRead, out: &mut dyn Write) -> std::io::Result<()> {
    let mut service = Service::new();
    let mut shutting_down = false;
    while let Some(message) = read_message(input)? {
        let id = message.get("id").cloned();
        let method = message
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let params = message.get("params").cloned().unwrap_or_else(|| json!({}));

        match method.as_str() {
            "initialize" => {
                if let Some(root) = root_path(&params) {
                    open_root(&mut service, &root);
                }
                reply(
                    out,
                    id,
                    json!({
                        "capabilities": {
                            "textDocumentSync": 1,
                            "hoverProvider": true,
                            "definitionProvider": true,
                            "completionProvider": { "triggerCharacters": ["."] },
                            "documentFormattingProvider": true,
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
            "exit" => return Ok(()),
            "textDocument/didOpen" => {
                let uri = document_uri(&params);
                let text = params
                    .pointer("/textDocument/text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                if let Some(path) = uri.as_ref().map(|u| from_uri(u)) {
                    ensure_open(&mut service, &path);
                    let _ = service.call("edit", &json!({ "file": path, "source": text }));
                    publish(&mut service, out)?;
                }
            }
            "textDocument/didChange" => {
                let uri = document_uri(&params);
                let text = params
                    .pointer("/contentChanges/0/text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                if let Some(path) = uri.as_ref().map(|u| from_uri(u)) {
                    ensure_open(&mut service, &path);
                    let _ = service.call("edit", &json!({ "file": path, "source": text }));
                    publish(&mut service, out)?;
                }
            }
            "textDocument/didSave" => publish(&mut service, out)?,
            "textDocument/hover" => {
                let answer = at(&mut service, &params, "hover");
                let contents = answer.ok().filter(|value| !value.is_null()).map(|value| {
                    let what = value["what"].as_str().unwrap_or("expression").to_string();
                    let ty = value["ty"].as_str().unwrap_or("").to_string();
                    let effects = value["effects"]
                        .as_array()
                        .map(|list| {
                            list.iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(", ")
                        })
                        .unwrap_or_default();
                    let mut text = if ty.is_empty() {
                        what
                    } else {
                        format!("{what}: {ty}")
                    };
                    if !effects.is_empty() {
                        text.push_str(&format!("\n\nuses {effects}"));
                    }
                    if let Some(docs) = value["docs"].as_str()
                        && !docs.is_empty()
                    {
                        text.push_str(&format!("\n\n---\n\n{docs}"));
                    }
                    json!({ "kind": "markdown", "value": text })
                });
                match contents {
                    Some(contents) => reply(out, id, json!({ "contents": contents }))?,
                    None => reply(out, id, Value::Null)?,
                }
            }
            "textDocument/definition" => {
                let answer = at(&mut service, &params, "definition");
                match answer {
                    Ok(value) if !value.is_null() => {
                        reply(
                            out,
                            id,
                            json!({
                                "uri": to_uri(value["file"].as_str().unwrap_or_default()),
                                "range": range(&value["start"], &value["end"]),
                            }),
                        )?;
                    }
                    _ => reply(out, id, Value::Null)?,
                }
            }
            "textDocument/completion" => {
                let answer = at(&mut service, &params, "symbols");
                let items: Vec<Value> = answer
                    .ok()
                    .and_then(|value| value.as_array().cloned())
                    .unwrap_or_default()
                    .into_iter()
                    .map(|symbol| {
                        json!({
                            "label": symbol["name"],
                            "detail": symbol["ty"],
                            "kind": completion_kind(symbol["kind"].as_str().unwrap_or("")),
                        })
                    })
                    .collect();
                reply(out, id, json!({ "isIncomplete": false, "items": items }))?;
            }
            "textDocument/formatting" => {
                let path = document_uri(&params).map(|u| from_uri(&u));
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
        if shutting_down && method == "exit" {
            return Ok(());
        }
    }
    Ok(())
}

/// The whole document, as the range a full-file edit replaces.
fn whole_file(service: &Service, path: &str) -> Option<Value> {
    let session: &Session = service.session()?;
    let source = session.source(path)?;
    let lines = source.lines().count().max(1) as u32;
    Some(json!({
        "start": { "line": 0, "character": 0 },
        "end": { "line": lines, "character": 0 },
    }))
}

fn ensure_open(service: &mut Service, path: &str) {
    if service
        .session()
        .is_some_and(|session| session.index_of(path).is_some())
    {
        return;
    }
    let _ = service.call("open", &json!({ "file": path }));
}

fn open_root(service: &mut Service, root: &str) {
    let _ = service.call("open", &json!({ "root": root }));
}

/// Runs a positional query for the position in an LSP request.
fn at(service: &mut Service, params: &Value, method: &str) -> Result<Value, String> {
    let uri = document_uri(params).ok_or("no textDocument.uri")?;
    let path = from_uri(&uri);
    ensure_open(service, &path);
    let line = params
        .pointer("/position/line")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let column = params
        .pointer("/position/character")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    service.call(
        method,
        &json!({ "file": path, "line": line, "column": column }),
    )
}

fn publish(service: &mut Service, out: &mut dyn Write) -> std::io::Result<()> {
    let Ok(found) = service.call("diagnostics", &json!({})) else {
        return Ok(());
    };
    let Some(session) = service.session() else {
        return Ok(());
    };
    // One notification per file, including the clean ones: an editor clears a
    // file's squiggles only when it is told the file has none.
    let files: Vec<String> = session.modules.iter().map(|m| m.path.clone()).collect();
    let all = found.as_array().cloned().unwrap_or_default();
    for file in files {
        let mine: Vec<Value> = all
            .iter()
            .filter(|d| d["file"].as_str() == Some(file.as_str()))
            .map(|d| {
                json!({
                    "range": range(&d["start"], &d["end"]),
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
        "parameter" => 6,
        _ => 6,
    }
}

fn range(start: &Value, end: &Value) -> Value {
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

fn root_path(params: &Value) -> Option<String> {
    params
        .get("rootUri")
        .and_then(Value::as_str)
        .map(from_uri)
        .or_else(|| {
            params
                .get("rootPath")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
}

fn from_uri(uri: &str) -> String {
    let path = uri.strip_prefix("file://").unwrap_or(uri);
    let path = path.strip_prefix('/').unwrap_or(path);
    percent_decode(path)
}

fn to_uri(path: &str) -> String {
    if path.starts_with("file://") {
        return path.to_string();
    }
    let slashed = path.replace('\\', "/");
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

// ---- the wire ----

fn read_message(input: &mut dyn BufRead) -> std::io::Result<Option<Value>> {
    let mut length = None;
    let mut header = String::new();
    loop {
        header.clear();
        if input.read_line(&mut header)? == 0 {
            return Ok(None);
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
        return Ok(None);
    };
    let mut body = vec![0u8; length];
    input.read_exact(&mut body)?;
    Ok(serde_json::from_slice(&body).ok())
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
        let mut input = Vec::new();
        for message in messages {
            let body = message.to_string();
            input.extend_from_slice(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes());
            input.extend_from_slice(body.as_bytes());
        }
        let mut out = Vec::new();
        super::run(&mut Cursor::new(input), &mut out).expect("the server runs");
        unframe(&out)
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

    #[test]
    fn initialize_announces_what_the_server_can_do() {
        let out = talk(&[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
        ]);
        let capabilities = &out[0]["result"]["capabilities"];
        assert_eq!(capabilities["hoverProvider"], json!(true));
        assert_eq!(capabilities["definitionProvider"], json!(true));
        assert_eq!(capabilities["documentFormattingProvider"], json!(true));
    }

    #[test]
    fn opening_a_document_publishes_its_diagnostics() {
        let path = scratch("lsp-open.wzi", PROGRAM);
        let broken = "fn main() {\n    print(\"hi\")\n}\n";
        let out = talk(&[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": { "textDocument": { "uri": uri(&path), "text": broken } },
            }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
        ]);
        let published = out
            .iter()
            .find(|m| m["method"] == json!("textDocument/publishDiagnostics"))
            .expect("a publish");
        let found = published["params"]["diagnostics"]
            .as_array()
            .expect("diagnostics");
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0]["code"], json!("missing-effect"));
        assert_eq!(found[0]["severity"], json!(1));
        assert_eq!(found[0]["range"]["start"]["line"], json!(0));
    }

    #[test]
    fn a_clean_file_publishes_an_empty_list_so_squiggles_clear() {
        let path = scratch("lsp-clean.wzi", PROGRAM);
        let out = talk(&[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": { "textDocument": { "uri": uri(&path), "text": PROGRAM } },
            }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
        ]);
        let published = out
            .iter()
            .find(|m| m["method"] == json!("textDocument/publishDiagnostics"))
            .expect("a publish");
        assert_eq!(published["params"]["diagnostics"], json!([]));
    }

    #[test]
    fn hover_completion_and_definition_answer() {
        let path = scratch("lsp-queries.wzi", PROGRAM);
        let document = json!({ "uri": uri(&path) });
        let out = talk(&[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": { "textDocument": { "uri": uri(&path), "text": PROGRAM } },
            }),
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
            json!({
                "jsonrpc": "2.0", "id": 5, "method": "textDocument/formatting",
                "params": { "textDocument": document, "options": {} },
            }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
        ]);
        let reply = |id: i64| {
            out.iter()
                .find(|m| m["id"] == json!(id))
                .unwrap_or_else(|| panic!("a reply to {id}"))
                .clone()
        };
        let hover = reply(2)["result"]["contents"]["value"]
            .as_str()
            .expect("hover text")
            .to_string();
        assert!(hover.contains("fn double"), "{hover}");
        assert!(hover.contains("fn(Int) -> Int"), "{hover}");
        assert_eq!(reply(3)["result"]["range"]["start"]["line"], json!(0));
        let items = reply(4)["result"]["items"]
            .as_array()
            .expect("items")
            .clone();
        assert!(items.iter().any(|item| item["label"] == json!("total")));
        assert!(items.iter().any(|item| item["label"] == json!("double")));
        let edits = reply(5)["result"].as_array().expect("edits").clone();
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0]["newText"], json!(PROGRAM), "already canonical");
    }

    #[test]
    fn an_unknown_method_is_an_error_not_a_hang() {
        let out = talk(&[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "textDocument/nonsense", "params": {} }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
        ]);
        let reply = out.iter().find(|m| m["id"] == json!(2)).expect("a reply");
        assert_eq!(reply["error"]["code"], json!(-32601));
    }
}
