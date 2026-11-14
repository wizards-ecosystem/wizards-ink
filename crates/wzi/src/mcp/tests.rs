use super::*;

use std::io::Cursor;

use serde_json::{Value, json};

use crate::serve::test_support::{PROGRAM, scratch};

fn run(root: &Path, input: &mut dyn BufRead, replies: &mut dyn Write) -> std::io::Result<()> {
    run_with_profile(CompilerProfile::default(), root, input, replies)
}

fn talk(messages: &[Value]) -> Vec<Value> {
    let mut input = String::new();
    for message in messages {
        input.push_str(&message.to_string());
        input.push('\n');
    }
    let mut output = Vec::new();
    run(
        &std::env::temp_dir(),
        &mut Cursor::new(input.into_bytes()),
        &mut output,
    )
    .expect("the server runs");
    String::from_utf8(output)
        .expect("utf-8")
        .lines()
        .map(|line| serde_json::from_str(line).expect("one object per line"))
        .collect()
}

fn initialize(id: u32, version: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "initialize",
        "params": {
            "protocolVersion": version,
            "capabilities": {},
            "clientInfo": { "name": "wzi-test", "version": "1" },
        },
    })
}

fn initialized() -> Value {
    json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })
}

#[test]
fn a_tool_call_answers_in_both_shapes() {
    let file = scratch("mcp.wzi", PROGRAM);
    let replies = talk(&[
        initialize(1, LEGACY_PROTOCOL),
        initialized(),
        json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": { "name": "open", "arguments": { "file": file } },
        }),
        json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": {
                "name": "allowedEffects",
                "arguments": { "file": file, "line": 6, "column": 10 },
            },
        }),
    ]);
    let answer = &replies[2]["result"];
    assert_eq!(answer["isError"], json!(false));
    assert_eq!(
        answer["structuredContent"]["allowed_effects"],
        json!(["io"])
    );
    assert!(
        answer["content"][0]["text"]
            .as_str()
            .expect("text")
            .contains("io")
    );
}
