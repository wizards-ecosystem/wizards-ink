//! The language server, driven the way an editor drives it.

use std::io::Write;
use std::process::{Command, Output, Stdio};

mod support;

const URI: &str = "file:///main.wzi";
const PROGRAM: &str = "fn greet(name: String) uses io {\n    print(\"hello, {name}\")\n}\n\nfn main() uses io {\n    greet(\"world\")\n}\n";

fn talk(messages: &[serde_json::Value]) -> Output {
    let mut framed = Vec::new();
    for message in messages {
        let body = serde_json::to_vec(message).expect("serializes");
        write!(framed, "Content-Length: {}\r\n\r\n", body.len()).expect("header");
        framed.extend_from_slice(&body);
    }
    send(&framed)
}

// Through a file: a long conversation fills the server's stdout pipe while the test is still writing.
fn send(input: &[u8]) -> Output {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let path = std::env::temp_dir().join(format!(
        "wizzy-lsp-{}-{}.jsonrpc",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::write(&path, input).expect("a script for the server to read");
    let stdin = std::fs::File::open(&path).expect("reopen");
    let output = Command::new(support::executable())
        .arg("lsp")
        .stdin(Stdio::from(stdin))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("the server runs");
    let _ = std::fs::remove_file(&path);
    output
}

fn replies(output: &Output) -> Vec<serde_json::Value> {
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    let mut bodies = Vec::new();
    let mut rest = text.as_str();
    while let Some(header_end) = rest.find("\r\n\r\n") {
        let header = &rest[..header_end];
        let len: usize = header
            .rsplit(' ')
            .next()
            .and_then(|length| length.trim().parse().ok())
            .expect("a Content-Length");
        let body = &rest[header_end + 4..header_end + 4 + len];
        bodies.push(serde_json::from_str(body).expect("a JSON body"));
        rest = &rest[header_end + 4 + len..];
    }
    bodies
}

fn open(uri: &str, text: &str) -> serde_json::Value {
    serde_json::json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didOpen",
        "params": {
            "textDocument": {
                "uri": uri,
                "languageId": "wizzy",
                "version": 1,
                "text": text,
            },
        },
    })
}

fn initialized() -> serde_json::Value {
    serde_json::json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} })
}

fn request(id: u32, method: &str, params: &serde_json::Value) -> serde_json::Value {
    serde_json::json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

fn at(uri: &str, line: u32, character: u32) -> serde_json::Value {
    serde_json::json!({
        "textDocument": { "uri": uri },
        "position": { "line": line, "character": character },
    })
}

#[test]
fn the_server_answers_every_request_it_is_given() {
    let output = talk(&[
        request(
            1,
            "initialize",
            &serde_json::json!({
                "capabilities": {
                    "textDocument": {
                        "codeAction": {
                            "codeActionLiteralSupport": {
                                "codeActionKind": { "valueSet": ["", "quickfix"] },
                            },
                        },
                    },
                },
            }),
        ),
        initialized(),
        open(URI, PROGRAM),
        request(2, "textDocument/hover", &at(URI, 5, 4)),
        request(3, "textDocument/definition", &at(URI, 5, 4)),
        request(4, "textDocument/completion", &at(URI, 5, 4)),
        request(
            5,
            "textDocument/codeAction",
            &serde_json::json!({
                "textDocument": { "uri": URI },
                "range": { "start": { "line": 0, "character": 0 },
                           "end": { "line": 0, "character": 0 } },
                "context": { "diagnostics": [] },
            }),
        ),
        request(
            6,
            "textDocument/formatting",
            &serde_json::json!({ "textDocument": { "uri": URI } }),
        ),
        request(7, "shutdown", &serde_json::json!({})),
        serde_json::json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
    ]);
    assert!(output.status.success(), "{output:?}");
    let answered: Vec<u64> = replies(&output)
        .iter()
        .filter_map(|reply| reply.get("id").and_then(serde_json::Value::as_u64))
        .collect();
    assert_eq!(answered, vec![1, 2, 3, 4, 5, 6, 7], "{answered:?}");

    let published = replies(&output)
        .iter()
        .filter(|reply| reply["method"] == "textDocument/publishDiagnostics")
        .count();
    assert!(published > 0, "nothing was published");
}

/// An astral character is two UTF-16 units and one of everything else, so the three counts diverge.
#[test]
fn a_column_is_a_utf16_code_unit() {
    // `wrong` starts after two astral emoji: 8 characters, 10 UTF-16 units, 16 bytes.
    let text = "fn main() {\n    let x = \"\u{1f600}\u{1f600}\" + wrong\n}\n";
    let output = talk(&[
        request(1, "initialize", &serde_json::json!({})),
        initialized(),
        open(URI, text),
        request(2, "shutdown", &serde_json::json!({})),
        serde_json::json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
    ]);
    let all = replies(&output);
    let initialize = all
        .iter()
        .find(|reply| reply["id"] == 1)
        .expect("an initialize reply");
    assert_eq!(
        initialize["result"]["capabilities"]["positionEncoding"], "utf-16",
        "{initialize}"
    );

    let published = all
        .iter()
        .find(|reply| reply["method"] == "textDocument/publishDiagnostics")
        .expect("diagnostics");
    let first = published["params"]["diagnostics"]
        .as_array()
        .expect("a list")
        .iter()
        .find(|diagnostic| diagnostic["code"] == "no-string-plus")
        .unwrap_or_else(|| panic!("no `no-string-plus`: {published}"));
    // The start is 12 in all three counts; the end diverges: the diagnostic
    // covers `"😀😀" + wrong`, which ends 24 characters, 26
    // UTF-16 units and 32 bytes into the line.
    assert_eq!(first["range"]["start"]["line"], 1, "{first}");
    assert_eq!(first["range"]["start"]["character"], 12, "{first}");
    assert_eq!(
        first["range"]["end"]["character"], 26,
        "an end counted in characters (24) or bytes (32) rather than UTF-16: {first}"
    );
}

#[test]
fn an_edit_is_rechecked() {
    let broken = "fn main() {\n    let x: Int = \"s\"\n}\n";
    let output = talk(&[
        request(1, "initialize", &serde_json::json!({})),
        initialized(),
        open(URI, broken),
        serde_json::json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": { "uri": URI, "version": 2 },
                "contentChanges": [{
                    "text": "fn main() uses io {\n    let x: Int = 1\n    print(\"{x}\")\n}\n",
                }],
            },
        }),
        request(2, "shutdown", &serde_json::json!({})),
        serde_json::json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
    ]);
    let published: Vec<&serde_json::Value> = replies(&output)
        .iter()
        .filter(|reply| reply["method"] == "textDocument/publishDiagnostics")
        .map(|reply| &reply["params"]["diagnostics"])
        .cloned()
        .collect::<Vec<_>>()
        .leak()
        .iter()
        .collect();
    assert!(published.len() >= 2, "{published:?}");
    assert!(
        !published[0].as_array().expect("an array").is_empty(),
        "the broken version reported nothing"
    );
    assert!(
        published
            .last()
            .expect("a last")
            .as_array()
            .expect("an array")
            .is_empty(),
        "the fixed version still reports: {:?}",
        published.last()
    );
}
