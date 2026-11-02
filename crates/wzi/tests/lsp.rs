//! The language server, driven the way an editor drives it.

use std::io::Write;
use std::process::{Command, Output, Stdio};

const URI: &str = "file:///main.wzi";
const TYPES_URI: &str = "file:///types.wzi";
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

fn change(uri: &str, version: u32, text: &str) -> serde_json::Value {
    serde_json::json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didChange",
        "params": {
            "textDocument": { "uri": uri, "version": version },
            "contentChanges": [{ "text": text }],
        },
    })
}

fn after_n(text: &str, needle: &str, occurrence: usize) -> (u32, u32) {
    let offset = text
        .match_indices(needle)
        .nth(occurrence)
        .unwrap_or_else(|| panic!("no `{needle}` #{occurrence}"))
        .0
        + needle.len();
    let before = &text[..offset];
    (
        before.bytes().filter(|byte| *byte == b'\n').count() as u32,
        before.rsplit('\n').next().expect("a line").chars().count() as u32,
    )
}

fn eof(text: &str) -> (u32, u32) {
    let line = text.bytes().filter(|byte| *byte == b'\n').count() as u32;
    let character = text
        .rsplit('\n')
        .next()
        .expect("a final line")
        .chars()
        .count() as u32;
    (line, character)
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

fn assert_map_duality_details(all: &[serde_json::Value]) {
    let map_items = all
        .iter()
        .find(|reply| reply["id"] == 8)
        .expect("map completion")["result"]["items"]
        .as_array()
        .expect("completion items");
    let touch_details: Vec<_> = map_items
        .iter()
        .filter(|item| item["label"] == "touch")
        .filter_map(|item| item["detail"].as_str())
        .collect();
    assert_eq!(touch_details.len(), 2, "{touch_details:?}");
    assert!(
        touch_details.contains(&"fn(Option<List<Int>>) -> Int"),
        "{touch_details:?}"
    );
    assert!(
        touch_details.contains(&"fn(List<Int>, Int) -> Int"),
        "{touch_details:?}"
    );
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

#[test]
fn initialize_accepts_vendor_completion_kinds() {
    let output = talk(&[
        request(
            1,
            "initialize",
            &serde_json::json!({
                "capabilities": {
                    "textDocument": {
                        "completion": {
                            "completionItemKind": { "valueSet": [0, 1, 22, 118_115] },
                        },
                    },
                },
            }),
        ),
        request(2, "shutdown", &serde_json::json!({})),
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

#[test]
fn no_position_crashes_the_server() {
    // Astral characters, so a UTF-16 column and a character column disagree.
    let text = "fn main() uses io {\n    let s = \"\u{1f600}\u{1f600}\u{4e2d}\"\n    print(s)\n}\n";
    // Every column of the astral line and the corners of everything else, on one checked query snapshot.
    let mut sweep: Vec<(&str, &str, u32, u32)> = (0..44u32)
        .map(|character| ("textDocument/hover", URI, 1, character))
        .collect();
    for (line, character) in [(0, 0), (0, 99), (3, 1), (5, 0), (99, 99), (1, 0)] {
        for method in [
            "textDocument/hover",
            "textDocument/definition",
            "textDocument/completion",
        ] {
            sweep.push((method, URI, line, character));
        }
    }
    sweep.push(("textDocument/hover", "file:///never-opened.wzi", 0, 0));
    // The server's 64-frame queue refuses a larger burst as overload, so each session stays inside it.
    for batch in sweep.chunks(32) {
        let mut messages = vec![
            request(1, "initialize", &serde_json::json!({})),
            initialized(),
            open(URI, text),
        ];
        for (index, (method, uri, line, character)) in batch.iter().enumerate() {
            messages.push(request(
                100 + index as u32,
                method,
                &at(uri, *line, *character),
            ));
        }
        let expected = 100 + batch.len() as u32 - 1;
        messages.push(request(expected + 1, "shutdown", &serde_json::json!({})));
        messages.push(serde_json::json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }));
        assert!(messages.len() < 64);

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
            answered.contains(&u64::from(expected)),
            "it stopped answering before the end"
        );
    }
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

#[test]
fn malformed_framing_is_answered_and_a_lost_boundary_fails_the_exit() {
    for (what, input) in [
        ("no header at all", &b"{\"jsonrpc\":\"2.0\",\"id\":1}"[..]),
        (
            "a length longer than the body",
            b"Content-Length: 999999\r\n\r\n{}",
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
    let fatal = send(b"Content-Length: banana\r\n\r\n{}");
    assert!(!fatal.status.success(), "{fatal:?}");
    assert!(String::from_utf8_lossy(&fatal.stdout).contains("-32700"));
    assert!(String::from_utf8_lossy(&fatal.stderr).contains("Content-Length"));
}

/// A client waiting on an id it never gets back hangs.
#[test]
fn an_unknown_request_still_gets_a_reply() {
    let output = talk(&[
        request(1, "initialize", &serde_json::json!({})),
        initialized(),
        request(2, "textDocument/inlayHint", &serde_json::json!({})),
        request(3, "shutdown", &serde_json::json!({})),
        serde_json::json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
    ]);
    let answered: Vec<u64> = replies(&output)
        .iter()
        .filter_map(|reply| reply.get("id").and_then(serde_json::Value::as_u64))
        .collect();
    assert!(answered.contains(&2), "no reply to an unknown method");
}

#[test]
fn completion_preserves_leading_dot_and_optional_receiver_laws() {
    let text = include_str!(
        "../../wizc/tests/fixtures/embedded/layout-inputs/lsp/completion_preserves_leading_dot_and_optional_receiver_laws-01.wzi"
    );
    let types = include_str!(
        "../../wizc/tests/fixtures/embedded/programs/lsp/completion_preserves_leading_dot_and_optional_receiver_laws-02.wzi"
    );
    let after = |needle: &str| {
        let offset = text.find(needle).expect("cursor marker") + needle.len();
        let before = &text[..offset];
        let line = before.bytes().filter(|byte| *byte == b'\n').count() as u32;
        let character = before.rsplit('\n').next().expect("a line").chars().count() as u32;
        (line, character)
    };
    let leading = after("\n        .");
    let optional_prefix = after("maybe?.\n        na");
    let prelude_enum = after("Option.So");
    let self_named_enum = after("Desc.De");
    let empty_members = after("hetero.");
    let marker_union = after("= Marker.");
    let map_duality = after("groups[\"k\"].to");
    let nested_field = after("buckets[\"k\"].items.");
    let nested_index = after("outer[\"a\"][\"b\"].");
    let local_constructor = after("User.");
    let imported_constructor = after("ImportedUser.");
    let qualified_constructor = after("types.RemoteUser.");
    let completion = |id, cursor: (u32, u32)| {
        request(id, "textDocument/completion", &at(URI, cursor.0, cursor.1))
    };
    let output = talk(&[
        request(1, "initialize", &serde_json::json!({})),
        initialized(),
        open(TYPES_URI, types),
        open(URI, text),
        completion(2, leading),
        completion(3, optional_prefix),
        completion(4, prelude_enum),
        completion(5, self_named_enum),
        completion(6, empty_members),
        completion(7, marker_union),
        completion(8, map_duality),
        completion(9, nested_field),
        completion(10, nested_index),
        completion(11, local_constructor),
        completion(12, imported_constructor),
        completion(13, qualified_constructor),
        request(14, "shutdown", &serde_json::json!({})),
        serde_json::json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
    ]);
    assert!(output.status.success(), "{output:?}");
    let all = replies(&output);
    let labels = |id: u64| -> Vec<&str> {
        all.iter()
            .find(|reply| reply["id"] == id)
            .unwrap_or_else(|| panic!("no reply {id}: {all:?}"))["result"]["items"]
            .as_array()
            .expect("completion items")
            .iter()
            .map(|item| item["label"].as_str().expect("a label"))
            .collect()
    };

    for (id, present, absent) in [
        (2, &["describe"][..], &[][..]),
        (3, &["name", "describe"], &["rename"]),
        (4, &["None", "Some"], &[]),
        (5, &["Desc"], &[]),
        (7, &["Marker", "Other", "label"], &[]),
        (9, &["push"], &["len"]),
        (10, &["push"], &["len"]),
        (11, &["constructor_kind"], &["name"]),
        (12, &["remote_kind"], &["name"]),
        (13, &["remote_kind"], &["name"]),
    ] {
        let found = labels(id);
        for label in present {
            assert!(found.contains(label), "{id} lacks {label}: {found:?}");
        }
        for label in absent {
            assert!(!found.contains(label), "{id} has {label}: {found:?}");
        }
    }
    let empty_members = labels(6);
    assert!(empty_members.is_empty(), "{empty_members:?}");
    assert_map_duality_details(&all);
}

#[test]
fn completion_rechecks_true_trailing_member_buffers_after_each_edit() {
    let template = include_str!(
        "../../wizc/tests/fixtures/embedded/templates/queries/incomplete_member_receivers-01.wzi"
    );
    let prefix = template
        .split_once("__ACCESS__")
        .expect("the classified incomplete-buffer marker")
        .0;
    let cases = [
        ("xs.", "len", false),
        ("(xs).", "len", false),
        ("make().", "len", false),
        ("xss[0].", "len", false),
        ("[1].", "len", false),
        ("\"a\".", "len", false),
        ("(1, 2).", "describe", false),
        ("Box(items: [1]).", "describe_box", false),
        ("box.items.", "len", false),
        ("maybe?.", "len", false),
        ("Packet.", "packet_kind", false),
        ("box. // continuation\n    ", "items", false),
        ("box.items\n    ", "make", true),
        ("box. // comment", "make", true),
    ];
    let sources: Vec<_> = cases
        .iter()
        .map(|(access, _, _)| format!("{prefix}{access}"))
        .collect();
    let mut messages = vec![
        request(1, "initialize", &serde_json::json!({})),
        initialized(),
        open(URI, &sources[0]),
    ];
    let mut requests = Vec::new();
    for (index, source) in sources.iter().enumerate() {
        if index > 0 {
            messages.push(change(URI, index as u32 + 1, source));
        }
        let id = index as u32 + 2;
        let position = eof(source);
        messages.push(request(
            id,
            "textDocument/completion",
            &at(URI, position.0, position.1),
        ));
        requests.push(id);
    }
    let shutdown = cases.len() as u32 + 2;
    messages.push(request(shutdown, "shutdown", &serde_json::json!({})));
    messages.push(serde_json::json!({
        "jsonrpc": "2.0",
        "method": "exit",
        "params": {},
    }));

    let output = talk(&messages);
    assert!(output.status.success(), "{output:?}");
    let all = replies(&output);
    for (((access, expected, global), id), source) in cases.iter().zip(requests).zip(&sources) {
        let labels: Vec<_> = all
            .iter()
            .find(|reply| reply["id"] == id)
            .unwrap_or_else(|| panic!("no completion reply {id}: {all:?}"))["result"]["items"]
            .as_array()
            .expect("completion items")
            .iter()
            .map(|item| item["label"].as_str().expect("a label"))
            .collect();
        assert!(
            labels.contains(expected),
            "{access:?} in {source:?}: {labels:?}"
        );
        if *global {
            assert!(!labels.contains(&"items"), "{access:?}: {labels:?}");
        }
        if *access == "Packet." {
            assert!(labels.contains(&"Packet"), "{labels:?}");
            assert!(labels.contains(&"Other"), "{labels:?}");
        }
    }
}

#[test]
fn completion_filters_bounds_and_receiver_mutability() {
    const BOUNDS_URI: &str = "file:///bounds.wzi";
    const MUTABILITY_URI: &str = "file:///mutability.wzi";
    const CONSTRUCTORS_URI: &str = "file:///constructors.wzi";
    let bounds = include_str!(
        "../../wizc/tests/fixtures/embedded/programs/queries/receiver_bounds_filter_member_candidates_without_changing_diagnostics_or_shadowing-01.wzi"
    );
    let mutability = include_str!(
        "../../wizc/tests/fixtures/embedded/programs/queries/ordinary_members_follow_place_and_capture_mutability-01.wzi"
    );
    let constructors = include_str!(
        "../../wizc/tests/fixtures/embedded/programs/queries/unresolved_receivers_use_the_same_full_call_inputs_as_prefix_form-01.wzi"
    );
    let positions = [
        (BOUNDS_URI, after_n(bounds, "funcs.", 0)),
        (BOUNDS_URI, after_n(bounds, "ints.", 0)),
        (BOUNDS_URI, after_n(bounds, "values.", 0)),
        (BOUNDS_URI, after_n(bounds, "values.", 1)),
        (MUTABILITY_URI, after_n(mutability, "fixed.", 0)),
        (MUTABILITY_URI, after_n(mutability, "mutable.", 0)),
        (MUTABILITY_URI, after_n(mutability, "mutable.", 1)),
        (MUTABILITY_URI, after_n(mutability, "mutable.", 2)),
        (MUTABILITY_URI, after_n(mutability, "[1].", 0)),
        (CONSTRUCTORS_URI, after_n(constructors, "Box.", 0)),
        (CONSTRUCTORS_URI, after_n(constructors, "Box.", 1)),
        (CONSTRUCTORS_URI, after_n(constructors, "CallbackBox.", 0)),
    ];
    let mut messages = vec![
        request(1, "initialize", &serde_json::json!({})),
        initialized(),
        open(BOUNDS_URI, bounds),
        open(MUTABILITY_URI, mutability),
        open(CONSTRUCTORS_URI, constructors),
    ];
    for (index, (uri, position)) in positions.iter().enumerate() {
        messages.push(request(
            index as u32 + 2,
            "textDocument/completion",
            &at(uri, position.0, position.1),
        ));
    }
    messages.push(request(14, "shutdown", &serde_json::json!({})));
    messages.push(serde_json::json!({
        "jsonrpc": "2.0",
        "method": "exit",
        "params": {},
    }));
    let output = talk(&messages);
    assert!(output.status.success(), "{output:?}");
    let all = replies(&output);
    let labels = |id: u64| -> Vec<&str> {
        all.iter()
            .find(|reply| reply["id"] == id)
            .unwrap_or_else(|| panic!("no reply {id}: {all:?}"))["result"]["items"]
            .as_array()
            .expect("completion items")
            .iter()
            .map(|item| item["label"].as_str().expect("a label"))
            .collect()
    };

    for id in [2, 4] {
        let found = labels(id);
        for member in ["contains", "index_of", "sort", "sorted"] {
            assert!(!found.contains(&member), "{id}: {found:?}");
        }
    }
    for id in [3, 5] {
        let found = labels(id);
        for member in ["contains", "index_of", "sort", "sorted"] {
            assert!(found.contains(&member), "{id}: {found:?}");
        }
    }
    for id in [6, 9, 10] {
        let found = labels(id);
        assert!(found.contains(&"len"), "{id}: {found:?}");
        assert!(!found.contains(&"push"), "{id}: {found:?}");
        assert!(!found.contains(&"sort"), "{id}: {found:?}");
    }
    for id in [7, 8] {
        let found = labels(id);
        assert!(found.contains(&"push"), "{id}: {found:?}");
        assert!(found.contains(&"sort"), "{id}: {found:?}");
    }
    for id in [11, 12] {
        let found = labels(id);
        assert!(found.contains(&"ordered"), "{id}: {found:?}");
    }
    let structural = labels(13);
    assert!(structural.contains(&"callback_kind"), "{structural:?}");
    assert!(!structural.contains(&"impossible_bound"), "{structural:?}");
}

#[test]
fn completion_does_not_reexport_a_modules_private_type_import() {
    const BRIDGE_URI: &str = "file:///bridge.wzi";
    const ORIGIN_URI: &str = "file:///origin.wzi";
    let main = include_str!(
        "../../wizc/tests/fixtures/embedded/projects/queries/module_type_exports/main.wzi"
    );
    let bridge = include_str!(
        "../../wizc/tests/fixtures/embedded/projects/queries/module_type_exports/bridge.wzi"
    );
    let origin = include_str!(
        "../../wizc/tests/fixtures/embedded/projects/queries/module_type_exports/origin.wzi"
    );
    let type_position = after_n(main, "bridge.", 1);
    let value_position = after_n(main, "bridge.", 4);
    let shadow_position = after_n(main, "bridge.", 0);
    let output = talk(&[
        request(1, "initialize", &serde_json::json!({})),
        initialized(),
        open(ORIGIN_URI, origin),
        open(BRIDGE_URI, bridge),
        open(URI, main),
        request(
            2,
            "textDocument/completion",
            &at(URI, type_position.0, type_position.1),
        ),
        request(
            3,
            "textDocument/completion",
            &at(URI, value_position.0, value_position.1),
        ),
        request(
            4,
            "textDocument/completion",
            &at(URI, shadow_position.0, shadow_position.1),
        ),
        request(5, "shutdown", &serde_json::json!({})),
        serde_json::json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
    ]);
    assert!(output.status.success(), "{output:?}");
    let all = replies(&output);
    let labels = |id: u64| -> Vec<&str> {
        all.iter()
            .find(|reply| reply["id"] == id)
            .unwrap_or_else(|| panic!("no reply {id}: {all:?}"))["result"]["items"]
            .as_array()
            .expect("completion items")
            .iter()
            .map(|item| item["label"].as_str().expect("a label"))
            .collect()
    };
    let types = labels(2);
    assert_eq!(types, vec!["PublicType"]);
    let values = labels(3);
    for visible in ["PublicType", "consume", "exported"] {
        assert!(values.contains(&visible), "{values:?}");
    }
    for hidden in ["Alias", "PrivateType", "hidden"] {
        assert!(!values.contains(&hidden), "{values:?}");
    }
    let shadow = labels(4);
    assert!(shadow.contains(&"value"), "{shadow:?}");
    for module_item in ["Alias", "PublicType", "consume", "exported"] {
        assert!(!shadow.contains(&module_item), "{shadow:?}");
    }
}

#[test]
fn home_module_functions_are_dot_members_but_not_bare_overloads() {
    const SHAPES_URI: &str = "file:///shapes.wzi";
    let main = include_str!(
        "../../wizc/tests/fixtures/embedded/programs/queries/receiver_home_functions_stay_out_of_bare_prelude_overloads-01.wzi"
    );
    let shapes = include_str!(
        "../../wizc/tests/fixtures/embedded/programs/queries/receiver_home_functions_stay_out_of_bare_prelude_overloads-02.wzi"
    );
    let member = after_n(main, "box.", 0);
    let dot_name = after_n(main, "box.ma", 0);
    let bare_name = after_n(main, "let _ = ma", 0);
    let output = talk(&[
        request(1, "initialize", &serde_json::json!({})),
        initialized(),
        open(SHAPES_URI, shapes),
        open(URI, main),
        request(2, "textDocument/completion", &at(URI, member.0, member.1)),
        request(
            3,
            "textDocument/definition",
            &at(URI, dot_name.0, dot_name.1),
        ),
        request(
            4,
            "textDocument/definition",
            &at(URI, bare_name.0, bare_name.1),
        ),
        request(5, "shutdown", &serde_json::json!({})),
        serde_json::json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
    ]);
    assert!(output.status.success(), "{output:?}");
    let all = replies(&output);
    let completion = all
        .iter()
        .find(|reply| reply["id"] == 2)
        .expect("completion reply")["result"]["items"]
        .as_array()
        .expect("completion items");
    assert!(completion.iter().any(|item| item["label"] == "map"));
    let dot = all
        .iter()
        .find(|reply| reply["id"] == 3)
        .expect("dot definition");
    assert_eq!(dot["result"]["uri"], SHAPES_URI, "{dot}");
    let bare = all
        .iter()
        .find(|reply| reply["id"] == 4)
        .expect("bare definition");
    assert!(bare["result"].is_null(), "{bare}");
}

/// The prefix answer is at the revision the completion was computed against.
#[test]
fn completion_carries_the_prefix_typability_of_the_text_before_the_cursor() {
    let output = talk(&[
        request(
            1,
            "initialize",
            &serde_json::json!({
                "capabilities": { "experimental": { "wizzyPrefixTypability": true } },
            }),
        ),
        initialized(),
        open(URI, PROGRAM),
        request(2, "textDocument/completion", &at(URI, 6, 0)),
        request(3, "textDocument/completion", &at(URI, 5, 4)),
        request(4, "shutdown", &serde_json::json!({})),
        serde_json::json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
    ]);
    assert!(output.status.success(), "{output:?}");
    let all = replies(&output);
    let result = |id: u64| {
        all.iter()
            .find(|reply| reply["id"] == id)
            .unwrap_or_else(|| panic!("no reply {id}: {all:?}"))["result"]
            .clone()
    };
    let complete = result(2);
    assert!(complete["items"].is_array(), "{complete}");
    let prefix = &complete["prefixTypability"];
    assert_eq!(prefix["verdict"], "possible", "{prefix}");
    assert_eq!(prefix["witness"], "\n\n}");
    assert_eq!(prefix["scope"]["revision"], 0);
    let before_call = result(3);
    assert_eq!(before_call["prefixTypability"]["verdict"], "unknown");
    assert!(before_call["prefixTypability"]["reason"].is_string());

    let plain = talk(&[
        request(1, "initialize", &serde_json::json!({})),
        initialized(),
        open(URI, PROGRAM),
        request(2, "textDocument/completion", &at(URI, 6, 0)),
        request(3, "shutdown", &serde_json::json!({})),
        serde_json::json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
    ]);
    let completion = replies(&plain)
        .into_iter()
        .find(|reply| reply["id"] == 2)
        .expect("a completion reply");
    assert!(completion["result"]["items"].is_array());
    assert!(
        completion["result"].get("prefixTypability").is_none(),
        "a client that did not ask pays nothing: {completion}"
    );

    let refused = talk(&[
        request(
            1,
            "initialize",
            &serde_json::json!({
                "capabilities": { "experimental": { "wizzyPrefixTypability": "yes" } },
            }),
        ),
        serde_json::json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
    ]);
    let initialize = replies(&refused)
        .into_iter()
        .find(|reply| reply["id"] == 1)
        .expect("an initialize reply");
    assert!(initialize.get("error").is_some(), "{initialize}");
}
