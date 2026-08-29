//! `wzi mcp` — the query service in the shape an agent's client expects.
//!
//! The tool list is generated from the same table `wzi serve` advertises, so
//! the two cannot disagree about what exists. What they can disagree about is
//! whether calling one works, which is what this checks: every advertised tool,
//! called for real, on the real binary.

use std::process::{Command, Output, Stdio};

fn speak(lines: &[serde_json::Value]) -> Vec<serde_json::Value> {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let path = std::env::temp_dir().join(format!(
        "wizzy-mcp-{}-{}.jsonl",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let mut script = String::new();
    for line in lines {
        script.push_str(&serde_json::to_string(line).expect("serializes"));
        script.push('\n');
    }
    std::fs::write(&path, &script).expect("a script for the server");
    let stdin = std::fs::File::open(&path).expect("reopen");
    let output: Output = Command::new(env!("CARGO_BIN_EXE_wzi"))
        .arg("mcp")
        .stdin(Stdio::from(stdin))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("the server runs");
    let _ = std::fs::remove_file(&path);
    assert!(
        output.status.success(),
        "the server died: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).unwrap_or_else(|e| panic!("{e}: {line}")))
        .collect()
}

fn rpc(id: u32, method: &str, params: serde_json::Value) -> serde_json::Value {
    serde_json::json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

fn call(id: u32, tool: &str, arguments: serde_json::Value) -> serde_json::Value {
    rpc(
        id,
        "tools/call",
        serde_json::json!({ "name": tool, "arguments": arguments }),
    )
}

fn program(name: &str) -> String {
    // One directory per test: they run in parallel, and a shared one meant the
    // first to finish deleted the file the other was still asking about.
    let root = std::env::temp_dir().join(format!("wizzy-mcp-{name}"));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("temp");
    let file = root.join("main.wzi");
    std::fs::write(
        &file,
        "fn main() uses io {\n    let name = \"ada\"\n    print(\"hello, {name}\")\n}\n",
    )
    .expect("write");
    file.display().to_string()
}

fn project_program(name: &str) -> (String, String) {
    let root = std::env::temp_dir().join(format!("wizzy-mcp-{name}"));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).expect("temp");
    let file = root.join("src/main.wzi");
    std::fs::write(
        &file,
        "fn main() uses io {\n    let name = \"ada\"\n    print(\"hello, {name}\")\n}\n",
    )
    .expect("write");
    (root.display().to_string(), file.display().to_string())
}

/// Every tool the server advertises can be called.
///
/// A list and an implementation that disagree is the failure mode a generated
/// list is supposed to prevent, and generating it only guarantees the *names*
/// match.
#[test]
fn every_advertised_tool_can_be_called() {
    let listing = speak(&[
        rpc(1, "initialize", serde_json::json!({})),
        rpc(2, "tools/list", serde_json::json!({})),
    ]);
    let tools = listing
        .iter()
        .find(|reply| reply["id"] == 2)
        .expect("a tools/list reply")["result"]["tools"]
        .as_array()
        .expect("a list")
        .clone();
    assert!(tools.len() > 10, "only {} tools", tools.len());

    let (root, file) = project_program("every-tool");
    let mut session = vec![
        rpc(1, "initialize", serde_json::json!({})),
        call(2, "open", serde_json::json!({ "root": root })),
    ];
    let mut id = 100;
    let mut names = Vec::new();
    for tool in &tools {
        let name = tool["name"].as_str().expect("a name").to_string();
        if name == "open" || name == "edit" {
            continue; // already done, and `edit` would replace the program
        }
        // Fill in whatever the schema says is required.
        let required: Vec<&str> = tool["inputSchema"]["required"]
            .as_array()
            .map(|r| r.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        let mut arguments = serde_json::Map::new();
        for key in required {
            let value = match key {
                "file" => serde_json::json!(file),
                "line" => serde_json::json!(if name == "rename" { 1 } else { 2 }),
                "column" => serde_json::json!(if name == "rename" { 8 } else { 10 }),
                "code" => serde_json::json!("missing-effect"),
                "new_name" => serde_json::json!("visitor"),
                other => panic!("a required argument this test does not know: {other}"),
            };
            arguments.insert(key.to_string(), value);
        }
        session.push(call(id, &name, serde_json::Value::Object(arguments)));
        names.push((id, name));
        id += 1;
    }

    let replies = speak(&session);
    for (id, name) in names {
        let reply = replies
            .iter()
            .find(|reply| reply["id"] == id)
            .unwrap_or_else(|| panic!("no reply to `{name}`"));
        assert!(
            reply.get("error").is_none(),
            "`{name}` failed: {}",
            reply["error"]
        );
        assert_ne!(
            reply["result"]["isError"], true,
            "`{name}` reported a tool error: {reply}"
        );
    }
    let _ = std::fs::remove_dir_all(root);
}

/// An agent gets the shapes wrong, because it is guessing from a schema it has
/// only just read. Every wrong guess has to be an answer.
#[test]
fn a_tool_called_wrongly_answers_rather_than_dying() {
    let file = program("called-wrongly");
    let session = vec![
        rpc(1, "initialize", serde_json::json!({})),
        rpc(2, "ping", serde_json::json!({})),
        // A tool that does not exist.
        call(3, "nonsense", serde_json::json!({})),
        // The right tool with no arguments.
        call(4, "typeAt", serde_json::json!({})),
        // Arguments of the wrong type.
        call(
            5,
            "typeAt",
            serde_json::json!({ "file": 3, "line": "x", "column": [] }),
        ),
        // A negative position, which the schema says cannot happen.
        call(
            6,
            "typeAt",
            serde_json::json!({ "file": file, "line": -1, "column": -1 }),
        ),
        // A tool call with no name at all.
        rpc(7, "tools/call", serde_json::json!({ "arguments": {} })),
        // A method the server does not have.
        rpc(8, "resources/list", serde_json::json!({})),
        // Asking about a file nothing opened.
        call(
            9,
            "diagnostics",
            serde_json::json!({ "file": "nowhere.wzi" }),
        ),
    ];
    let replies = speak(&session);
    for id in 2..=9u32 {
        let reply = replies
            .iter()
            .find(|reply| reply["id"] == id)
            .unwrap_or_else(|| panic!("no reply to {id}"));
        assert!(
            reply.get("result").is_some() || reply.get("error").is_some(),
            "a reply that is neither: {reply}"
        );
    }
    let _ = std::fs::remove_dir_all(std::path::Path::new(&file).parent().expect("parent"));
}

/// A line that is not JSON is one client's mistake, not the end of the session.
#[test]
fn a_malformed_line_is_a_parse_error_and_not_the_end() {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let path = std::env::temp_dir().join(format!(
        "wizzy-mcp-bad-{}-{}.jsonl",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::write(
        &path,
        "{[[[[\n\n[1,2,3]\n{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"ping\",\"params\":{}}\n",
    )
    .expect("write");
    let stdin = std::fs::File::open(&path).expect("reopen");
    let output = Command::new(env!("CARGO_BIN_EXE_wzi"))
        .arg("mcp")
        .stdin(Stdio::from(stdin))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("the server runs");
    let _ = std::fs::remove_file(&path);
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8_lossy(&output.stdout);
    let last: serde_json::Value = serde_json::from_str(
        text.lines()
            .rfind(|line| !line.trim().is_empty())
            .expect("a last reply"),
    )
    .expect("JSON");
    assert_eq!(last["id"], 9, "the session ended early: {last}");
}
