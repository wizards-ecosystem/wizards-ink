//! The language server, driven the way an editor drives it.
//!
//! `wzi lsp`, `wzi serve` and `wzi mcp` are three of the five frontends the
//! architecture promises ([docs/design/compiler-architecture.md]), and until
//! this file existed none of them had a test. An editor sends a position for
//! every keystroke and a cursor can sit anywhere, including places no program
//! has: past the end of a line, inside a character, on a file the server has
//! never seen. Each of those has crashed the server at least once.

use std::io::Write;
use std::process::{Command, Output, Stdio};

/// One conversation with the server, framed the way LSP frames it.
fn talk(messages: &[serde_json::Value]) -> Output {
    let mut framed = Vec::new();
    for message in messages {
        let body = serde_json::to_vec(message).expect("serializes");
        write!(framed, "Content-Length: {}\r\n\r\n", body.len()).expect("header");
        framed.extend_from_slice(&body);
    }
    send(&framed)
}

/// The same, for input that is not well-framed.
///
/// Through a file rather than a pipe: a long conversation fills the server's
/// stdout pipe, and a test that is busy writing is not reading, so both ends
/// block on each other and nothing ever finishes.
fn send(input: &[u8]) -> Output {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let path = std::env::temp_dir().join(format!(
        "wizzy-lsp-{}-{}.jsonrpc",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::write(&path, input).expect("a script for the server to read");
    let stdin = std::fs::File::open(&path).expect("reopen");
    let output = Command::new(env!("CARGO_BIN_EXE_wzi"))
        .arg("lsp")
        .stdin(Stdio::from(stdin))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("the server runs");
    let _ = std::fs::remove_file(&path);
    output
}

/// The bodies of the replies, in order.
fn replies(output: &Output) -> Vec<serde_json::Value> {
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    let mut out = Vec::new();
    let mut rest = text.as_str();
    while let Some(at) = rest.find("\r\n\r\n") {
        let header = &rest[..at];
        let len: usize = header
            .rsplit(' ')
            .next()
            .and_then(|n| n.trim().parse().ok())
            .expect("a Content-Length");
        let body = &rest[at + 4..at + 4 + len];
        out.push(serde_json::from_str(body).expect("a JSON body"));
        rest = &rest[at + 4 + len..];
    }
    out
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

fn request(id: u32, method: &str, params: serde_json::Value) -> serde_json::Value {
    serde_json::json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

fn at(uri: &str, line: u32, character: u32) -> serde_json::Value {
    serde_json::json!({
        "textDocument": { "uri": uri },
        "position": { "line": line, "character": character },
    })
}

const URI: &str = "file:///main.wzi";
const PROGRAM: &str = "fn greet(name: String) uses io {\n    print(\"hello, {name}\")\n}\n\nfn main() uses io {\n    greet(\"world\")\n}\n";

#[test]
fn the_server_answers_every_request_it_is_given() {
    let output = talk(&[
        request(
            1,
            "initialize",
            serde_json::json!({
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
        request(2, "textDocument/hover", at(URI, 5, 4)),
        request(3, "textDocument/definition", at(URI, 5, 4)),
        request(4, "textDocument/completion", at(URI, 5, 4)),
        request(
            5,
            "textDocument/codeAction",
            serde_json::json!({
                "textDocument": { "uri": URI },
                "range": { "start": { "line": 0, "character": 0 },
                           "end": { "line": 0, "character": 0 } },
                "context": { "diagnostics": [] },
            }),
        ),
        request(
            6,
            "textDocument/formatting",
            serde_json::json!({ "textDocument": { "uri": URI } }),
        ),
        request(7, "shutdown", serde_json::json!({})),
        serde_json::json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
    ]);
    assert!(output.status.success(), "{output:?}");
    let answered: Vec<u64> = replies(&output)
        .iter()
        .filter_map(|reply| reply.get("id").and_then(serde_json::Value::as_u64))
        .collect();
    assert_eq!(answered, vec![1, 2, 3, 4, 5, 6, 7], "{answered:?}");

    // And it published diagnostics for the document, which is the one thing an
    // editor does not have to ask for.
    let published = replies(&output)
        .iter()
        .filter(|reply| reply["method"] == "textDocument/publishDiagnostics")
        .count();
    assert!(published > 0, "nothing was published");
}

#[test]
fn initialize_accepts_vendor_completion_kinds() {
    let output = talk(&[
        request(
            1,
            "initialize",
            serde_json::json!({
                "capabilities": {
                    "textDocument": {
                        "completion": {
                            "completionItemKind": { "valueSet": [0, 1, 22, 118115] },
                        },
                    },
                },
            }),
        ),
        request(2, "shutdown", serde_json::json!({})),
        serde_json::json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
    ]);
    assert!(output.status.success(), "{output:?}");
    let all = replies(&output);
    assert!(
        all.iter()
            .any(|reply| reply["id"] == 1 && reply["result"].is_object()),
        "{all:?}"
    );
}

/// A cursor can sit anywhere, and an editor moves it on every keystroke.
///
/// Past the end of a line, past the end of the file, inside a character, on a
/// file the server has never opened: each of these has crashed the server at
/// least once, and none of them is a mistake the user made.
#[test]
fn no_position_crashes_the_server() {
    // Astral characters, so a UTF-16 column and a character column disagree.
    let text = "fn main() uses io {\n    let s = \"\u{1f600}\u{1f600}\u{4e2d}\"\n    print(s)\n}\n";
    let mut messages = vec![
        request(1, "initialize", serde_json::json!({})),
        initialized(),
        open(URI, text),
    ];
    let mut id = 100;
    // Every column of the line with the astral characters in it, and the
    // corners of everything else. Each request re-checks the whole program —
    // nothing is routed through the query spine yet — so this is deliberately
    // a sweep of one line rather than of the file.
    for character in 0..44u32 {
        messages.push(request(id, "textDocument/hover", at(URI, 1, character)));
        id += 1;
    }
    for (line, character) in [(0, 0), (0, 99), (3, 1), (5, 0), (99, 99), (1, 0)] {
        for method in [
            "textDocument/hover",
            "textDocument/definition",
            "textDocument/completion",
        ] {
            messages.push(request(id, method, at(URI, line, character)));
            id += 1;
        }
    }
    // A file nobody opened.
    messages.push(request(
        id,
        "textDocument/hover",
        at("file:///never-opened.wzi", 0, 0),
    ));
    let expected = id;
    messages.push(request(id + 1, "shutdown", serde_json::json!({})));
    messages.push(serde_json::json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }));

    let output = talk(&messages);
    assert!(
        output.status.success(),
        "the server died: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let answered: Vec<u64> = replies(&output)
        .iter()
        .filter_map(|reply| reply.get("id").and_then(serde_json::Value::as_u64))
        .collect();
    assert!(
        answered.contains(&(expected as u64)),
        "it stopped answering before the end"
    );
}

/// LSP counts columns in UTF-16 code units, and the server says so in its
/// `initialize` reply. An astral character is two of them and one of
/// everything else, so a file with one is where the three counts diverge.
#[test]
fn a_column_is_a_utf16_code_unit() {
    // `wrong` starts after two astral emoji: 8 characters, 10 UTF-16 units,
    // 16 bytes.
    let text = "fn main() {\n    let x = \"\u{1f600}\u{1f600}\" + wrong\n}\n";
    let output = talk(&[
        request(1, "initialize", serde_json::json!({})),
        initialized(),
        open(URI, text),
        request(2, "shutdown", serde_json::json!({})),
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
    // By code rather than by position in the list: which diagnostics a program
    // draws is not this test's subject, and indexing made it one.
    let first = published["params"]["diagnostics"]
        .as_array()
        .expect("a list")
        .iter()
        .find(|d| d["code"] == "no-string-plus")
        .unwrap_or_else(|| panic!("no `no-string-plus`: {published}"));
    // Everything before the `"` is ASCII, so the start is 12 in all three
    // counts and says nothing. The end is where they diverge: the diagnostic
    // covers `"😀😀" + wrong`, which ends 24 characters, 26
    // UTF-16 units and 32 bytes into the line.
    assert_eq!(first["range"]["start"]["line"], 1, "{first}");
    assert_eq!(first["range"]["start"]["character"], 12, "{first}");
    assert_eq!(
        first["range"]["end"]["character"], 26,
        "an end counted in characters (24) or bytes (32) rather than UTF-16: {first}"
    );
}

/// Editing replaces the buffer, and the diagnostics follow it.
#[test]
fn an_edit_is_rechecked() {
    let broken = "fn main() {\n    let x: Int = \"s\"\n}\n";
    let output = talk(&[
        request(1, "initialize", serde_json::json!({})),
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
        request(2, "shutdown", serde_json::json!({})),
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

/// Framing a client got wrong is the client's mistake to hear about, not the
/// server's to die of.
#[test]
fn malformed_framing_is_answered_rather_than_fatal() {
    for (what, input) in [
        ("no header at all", &b"{\"jsonrpc\":\"2.0\",\"id\":1}"[..]),
        (
            "a length longer than the body",
            b"Content-Length: 999999\r\n\r\n{}",
        ),
        (
            "a length that is not a number",
            b"Content-Length: banana\r\n\r\n{}",
        ),
        (
            "a body that is not JSON",
            b"Content-Length: 6\r\n\r\n{[[[[[",
        ),
        ("nothing at all", b""),
    ] {
        let output = send(input);
        assert!(output.status.success(), "{what}: {output:?}");
        assert!(
            output.stderr.is_empty(),
            "{what} wrote to stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

/// A method the server does not implement is a reply, not a silence: a client
/// waiting on an id it never gets back hangs.
#[test]
fn an_unknown_request_still_gets_a_reply() {
    let output = talk(&[
        request(1, "initialize", serde_json::json!({})),
        initialized(),
        request(2, "textDocument/inlayHint", serde_json::json!({})),
        request(3, "shutdown", serde_json::json!({})),
        serde_json::json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
    ]);
    let answered: Vec<u64> = replies(&output)
        .iter()
        .filter_map(|reply| reply.get("id").and_then(serde_json::Value::as_u64))
        .collect();
    assert!(answered.contains(&2), "no reply to an unknown method");
}
