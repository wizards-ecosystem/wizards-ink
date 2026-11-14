use std::io::Cursor;

use serde_json::{Value, json};

use crate::lsp::identity::to_uri;
use crate::serve::test_support::{PROGRAM, scratch};

const BROKEN: &str = "fn main() {\n    print(\"hi\")\n}\n";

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
    let mut output = Vec::new();
    let ok = super::run(Cursor::new(input.to_vec()), &mut output).is_ok();
    (unframe(&output), ok)
}

fn unframe(bytes: &[u8]) -> Vec<Value> {
    let mut messages = Vec::new();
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
        messages.push(serde_json::from_slice(body).expect("a message"));
        rest = &rest[start + length..];
    }
    messages
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn code_action_initialize_params() -> Value {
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

fn opened(path: &str, text: &str) -> Vec<Value> {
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

fn publishes<'out>(out: &'out [Value], path: &str) -> Option<&'out Value> {
    out.iter().rfind(|message| {
        message["method"] == json!("textDocument/publishDiagnostics")
            && message["params"]["uri"]
                .as_str()
                .is_some_and(|uri| uri.contains(path))
    })
}

fn reply(out: &[Value], id: i64) -> Value {
    out.iter()
        .find(|message| message["id"] == json!(id))
        .unwrap_or_else(|| panic!("a reply to {id}"))
        .clone()
}

#[test]
fn hover_completion_and_definition_answer() {
    let path = scratch("lsp_queries.wzi", PROGRAM);
    let document = json!({ "uri": to_uri(&path) });
    let replies = talk(&script(&[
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
    let hover = reply(&replies, 2)["result"]["contents"]["value"]
        .as_str()
        .expect("hover text")
        .to_string();
    assert!(hover.contains("fn double"), "{hover}");
    assert!(hover.contains("fn(Int) -> Int"), "{hover}");
    assert_eq!(
        reply(&replies, 3)["result"]["range"]["start"]["line"],
        json!(0)
    );
    let items = reply(&replies, 4)["result"]["items"]
        .as_array()
        .expect("items")
        .clone();
    assert!(items.iter().any(|item| item["label"] == json!("total")));
    assert!(items.iter().any(|item| item["label"] == json!("double")));
}

#[test]
fn a_fix_it_reaches_the_editor_as_a_code_action() {
    let path = scratch("lsp_fix.wzi", BROKEN);
    let document = json!({ "uri": to_uri(&path) });
    let replies = talk(&script(&[
        &opened(&path, BROKEN),
        &[
            json!({
                "jsonrpc": "2.0", "id": 2, "method": "textDocument/codeAction",
                "params": {
                    "textDocument": document,
                    "range": {
                        "start": { "line": 0, "character": 0 },
                        "end": { "line": 0, "character": 0 },
                    },
                    "context": { "diagnostics": [] },
                },
            }),
            json!({
                "jsonrpc": "2.0", "id": 3, "method": "textDocument/codeAction",
                "params": {
                    "textDocument": document,
                    "range": {
                        "start": { "line": 0, "character": 0 },
                        "end": { "line": 0, "character": 0 },
                    },
                    "context": { "diagnostics": [], "only": ["refactor"] },
                },
            }),
            json!({
                "jsonrpc": "2.0", "id": 4, "method": "textDocument/codeAction",
                "params": {
                    "textDocument": document,
                    "range": {
                        "start": { "line": 0, "character": 0 },
                        "end": { "line": 0, "character": 0 },
                    },
                    "context": { "diagnostics": "not an array" },
                },
            }),
        ],
        &bye(),
    ]));
    let actions = reply(&replies, 2)["result"]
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
    assert_eq!(reply(&replies, 3)["result"], json!([]));
    assert_eq!(reply(&replies, 4)["error"]["code"], -32602);
}

#[test]
fn opening_a_document_publishes_its_diagnostics() {
    let path = scratch("lsp_open.wzi", PROGRAM);
    let replies = talk(&script(&[&opened(&path, BROKEN), &bye()]));
    let found = publishes(&replies, "lsp_open.wzi").expect("a publish")["params"]["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .clone();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["code"], json!("missing-effect"));
    assert_eq!(found[0]["severity"], json!(1));
}

#[test]
fn initialize_announces_what_the_server_can_do() {
    let replies = talk(&script(&[
        &[json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} })],
        &bye(),
    ]));
    let capabilities = &replies[0]["result"]["capabilities"];
    assert_eq!(capabilities["hoverProvider"], json!(true));
    assert_eq!(capabilities["definitionProvider"], json!(true));
    assert_eq!(capabilities["renameProvider"], json!(true));
    assert_eq!(capabilities["documentFormattingProvider"], json!(true));
    assert_eq!(capabilities["codeActionProvider"], json!(false));
    assert_eq!(capabilities["positionEncoding"], json!("utf-16"));

    let supported = talk(&script(&[
        &[json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": code_action_initialize_params(),
        })],
        &bye(),
    ]));
    assert_eq!(
        supported[0]["result"]["capabilities"]["codeActionProvider"]["codeActionKinds"],
        json!(["quickfix"])
    );
}
