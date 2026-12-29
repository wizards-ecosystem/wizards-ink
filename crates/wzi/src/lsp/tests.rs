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
fn references_follow_resolved_names_across_a_project() {
    let root = std::env::temp_dir().join(format!("wzi-lsp-references-{}", std::process::id()));
    let src = root.join("src");
    std::fs::create_dir_all(&src).expect("project directory");
    std::fs::write(
        root.join("wzi.toml"),
        "[package]\nname = \"references\"\nversion = \"0.1.0\"\n",
    )
    .expect("manifest");
    let source = "import math\nimport math.Shape as Figure\nfn main() uses io {\n    let double = 1\n    let value = math.double(21)\n    let figure = Figure(value: 7)\n    print(\"{value} {double} {figure.value}\")\n}\n";
    let main = src.join("main.wzi");
    let math = src.join("math.wzi");
    std::fs::write(&main, source).expect("main module");
    std::fs::write(
        &math,
        "pub struct Shape {\n    value: Int\n}\n\npub fn double(n: Int) -> Int {\n    n * 2\n}\n",
    )
    .expect("math module");
    let main = main.to_string_lossy().replace('\\', "/");
    let math = math.to_string_lossy().replace('\\', "/");
    let document = json!({ "uri": to_uri(&main) });
    let at = json!({ "line": 4, "character": 23 });
    let replies = talk(&script(&[
        &[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "rootPath": root } }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({
                "jsonrpc": "2.0", "method": "textDocument/didOpen",
                "params": { "textDocument": { "uri": to_uri(&main), "languageId": "wizzy", "version": 1, "text": source } },
            }),
            json!({
                "jsonrpc": "2.0", "id": 2, "method": "textDocument/references",
                "params": { "textDocument": document, "position": at, "context": { "includeDeclaration": false } },
            }),
            json!({
                "jsonrpc": "2.0", "id": 3, "method": "textDocument/references",
                "params": { "textDocument": document, "position": at, "context": { "includeDeclaration": true } },
            }),
            json!({
                "jsonrpc": "2.0", "id": 4, "method": "textDocument/references",
                "params": { "textDocument": document, "position": { "line": 3, "character": 9 }, "context": { "includeDeclaration": false } },
            }),
            json!({
                "jsonrpc": "2.0", "id": 5, "method": "textDocument/references",
                "params": { "textDocument": { "uri": to_uri(&math) }, "position": { "line": 0, "character": 13 }, "context": { "includeDeclaration": false } },
            }),
        ],
        &bye(),
    ]));
    assert_eq!(
        reply(&replies, 1)["result"]["capabilities"]["referencesProvider"],
        json!(true)
    );
    let uses = reply(&replies, 2)["result"]
        .as_array()
        .expect("references")
        .clone();
    assert_eq!(uses.len(), 1, "{uses:?}");
    assert_eq!(uses[0]["uri"], json!(to_uri(&main)));
    assert_eq!(
        uses[0]["range"]["start"],
        json!({ "line": 4, "character": 21 })
    );
    let all = reply(&replies, 3)["result"]
        .as_array()
        .expect("all references")
        .clone();
    assert_eq!(all.len(), 2, "{all:?}");
    assert!(
        all.iter()
            .any(|location| location["uri"] == json!(to_uri(&math)))
    );
    let local_uses = reply(&replies, 4)["result"]
        .as_array()
        .expect("local uses")
        .clone();
    assert_eq!(local_uses.len(), 1, "{local_uses:?}");
    assert_eq!(
        local_uses[0]["range"]["start"],
        json!({ "line": 6, "character": 20 })
    );
    let imported_uses = reply(&replies, 5)["result"]
        .as_array()
        .expect("imported uses")
        .clone();
    assert_eq!(imported_uses.len(), 3, "{imported_uses:?}");
    assert!(
        imported_uses
            .iter()
            .all(|location| location["uri"] == json!(to_uri(&main)))
    );
    assert!(
        imported_uses
            .iter()
            .any(|location| location["range"]["start"] == json!({ "line": 5, "character": 17 }))
    );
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
fn code_actions_are_announced_only_to_a_client_that_asks_for_them() {
    let replies = talk(&script(&[
        &[json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} })],
        &bye(),
    ]));
    let capabilities = &replies[0]["result"]["capabilities"];
    assert_eq!(capabilities["codeActionProvider"], json!(false));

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
