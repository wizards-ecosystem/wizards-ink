#[path = "tests/documents.rs"]
mod documents;
#[path = "tests/features.rs"]
mod features;
#[path = "tests/identity.rs"]
mod identity;
#[path = "tests/metering.rs"]
mod metering;
#[path = "tests/protocol.rs"]
mod protocol;
#[path = "tests/transport.rs"]
mod transport;

use std::io::Cursor;

use serde_json::{Value, json};
use wizc::compiler_control::{CompilerLimits, CompilerProfile};

use crate::lsp::identity::to_uri;

pub(super) const BROKEN: &str = "fn main() {\n    print(\"hi\")\n}\n";

pub(super) fn request_profile(work: u64, storage: u64) -> CompilerProfile {
    CompilerLimits {
        work,
        storage,
        ..CompilerLimits::V1
    }
    .validate()
    .unwrap()
}

/// Frames a script the way an editor does, runs the server, and unframes
/// what came back.
pub(super) fn talk(messages: &[Value]) -> Vec<Value> {
    talk_raw(&frame(messages)).0
}

pub(super) fn frame(messages: &[Value]) -> Vec<u8> {
    let mut input = Vec::new();
    for message in messages {
        let body = message.to_string();
        input.extend_from_slice(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes());
        input.extend_from_slice(body.as_bytes());
    }
    input
}

pub(super) fn talk_raw(input: &[u8]) -> (Vec<Value>, bool) {
    let mut out = Vec::new();
    let ok = super::run(Cursor::new(input.to_vec()), &mut out).is_ok();
    (unframe(&out), ok)
}

pub(super) fn unframe(bytes: &[u8]) -> Vec<Value> {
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

pub(super) fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

pub(super) fn code_action_initialize_params() -> Value {
    json!({
        "capabilities": {
            "textDocument": {
                "codeAction": {
                    "codeActionLiteralSupport": {
                        "codeActionKind": { "valueSet": ["", "quickfix"] },
                    },
                },
            },
        },
    })
}

pub(super) fn opened(path: &str, text: &str) -> Vec<Value> {
    vec![
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": code_action_initialize_params(),
        }),
        json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
        json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": to_uri(path),
                    "languageId": "wizzy",
                    "version": 1,
                    "text": text,
                },
            },
        }),
    ]
}

pub(super) fn bye() -> Vec<Value> {
    vec![
        json!({ "jsonrpc": "2.0", "id": 99, "method": "shutdown", "params": {} }),
        json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
    ]
}

pub(super) fn script(parts: &[&[Value]]) -> Vec<Value> {
    let mut all = Vec::new();
    for part in parts {
        all.extend(part.iter().cloned());
    }
    all
}

pub(super) fn publishes<'out>(out: &'out [Value], path: &str) -> Option<&'out Value> {
    out.iter().rfind(|m| {
        m["method"] == json!("textDocument/publishDiagnostics")
            && m["params"]["uri"]
                .as_str()
                .is_some_and(|u| u.contains(path))
    })
}

pub(super) fn reply(out: &[Value], id: i64) -> Value {
    out.iter()
        .find(|m| m["id"] == json!(id))
        .unwrap_or_else(|| panic!("a reply to {id}"))
        .clone()
}
