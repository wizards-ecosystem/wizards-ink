//! `wzi mcp`: the query service in the shape an agent's client expects.
//!
//! The tool list is generated from the same table `wzi serve` advertises, so
//! the two cannot disagree about what exists. What they can disagree about is
//! whether calling one works, which is what this checks: every advertised tool,
//! called for real, on the real binary.

use std::io::{BufRead, BufReader, BufWriter, Write};
use std::process::{ChildStdin, ChildStdout, Command, Output, Stdio};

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
        .arg("--root")
        .arg(std::env::temp_dir())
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

fn initialize(id: u32) -> serde_json::Value {
    rpc(
        id,
        "initialize",
        serde_json::json!({
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": { "name": "wzi-integration-test", "version": "1" },
        }),
    )
}

fn initialized() -> serde_json::Value {
    serde_json::json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })
}

fn call(id: u32, tool: &str, arguments: serde_json::Value) -> serde_json::Value {
    rpc(
        id,
        "tools/call",
        serde_json::json!({ "name": tool, "arguments": arguments }),
    )
}

fn modern(id: u32, method: &str, mut params: serde_json::Value) -> serde_json::Value {
    params
        .as_object_mut()
        .expect("modern request parameters")
        .insert(
            "_meta".to_string(),
            serde_json::json!({
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": {},
                "io.modelcontextprotocol/clientInfo": {
                    "name": "wzi-integration-test",
                    "version": "1",
                },
            }),
        );
    rpc(id, method, params)
}

fn exchange(
    input: &mut BufWriter<ChildStdin>,
    output: &mut BufReader<ChildStdout>,
    request: &serde_json::Value,
) -> serde_json::Value {
    writeln!(input, "{request}").expect("write request");
    input.flush().expect("flush request");
    let mut line = String::new();
    assert_ne!(output.read_line(&mut line).expect("read response"), 0);
    serde_json::from_str(&line).unwrap_or_else(|error| panic!("{error}: {line}"))
}

fn program(name: &str) -> String {
    // One directory per test: they run in parallel, and a shared one meant the
    // first to finish deleted the file the other was still asking about.
    let root = std::env::temp_dir().join(format!("wizzy-mcp-{}-{name}", std::process::id()));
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
    let root = std::env::temp_dir().join(format!("wizzy-mcp-{}-{name}", std::process::id()));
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

#[test]
fn modern_stdio_uses_explicit_workspace_state_end_to_end() {
    let file = program("modern-roundtrip");
    let mut child = Command::new(env!("CARGO_BIN_EXE_wzi"))
        .arg("mcp")
        .arg("--root")
        .arg(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start MCP server");
    let mut input = BufWriter::new(child.stdin.take().expect("stdin"));
    let mut output = BufReader::new(child.stdout.take().expect("stdout"));

    let discovered = exchange(
        &mut input,
        &mut output,
        &modern(1, "server/discover", serde_json::json!({})),
    );
    assert_eq!(
        discovered["result"]["supportedVersions"],
        serde_json::json!(["2026-07-28"])
    );
    let opened = exchange(
        &mut input,
        &mut output,
        &modern(
            2,
            "tools/call",
            serde_json::json!({ "name": "open", "arguments": { "file": file } }),
        ),
    );
    let workspace = opened["result"]["structuredContent"]["workspace"]
        .as_str()
        .expect("workspace")
        .to_string();
    let diagnostics = exchange(
        &mut input,
        &mut output,
        &modern(
            3,
            "tools/call",
            serde_json::json!({
                "name": "diagnostics",
                "arguments": { "workspace": workspace },
            }),
        ),
    );
    assert_eq!(diagnostics["result"]["isError"], false);
    assert!(diagnostics["result"]["structuredContent"].is_array());
    let prefix = exchange(
        &mut input,
        &mut output,
        &modern(
            30,
            "tools/call",
            serde_json::json!({
                "name": "prefixTypability",
                "arguments": {
                    "workspace": workspace,
                    "file": file,
                    "line": 3,
                    "column": 0,
                    "expectedRevision": 0,
                },
            }),
        ),
    );
    assert_eq!(prefix["result"]["isError"], false, "{prefix}");
    let answer = &prefix["result"]["structuredContent"];
    assert_eq!(answer["verdict"], "possible", "{answer}");
    assert_eq!(answer["scope"]["revision"], 0);
    let refused = exchange(
        &mut input,
        &mut output,
        &modern(
            31,
            "tools/call",
            serde_json::json!({
                "name": "prefixTypability",
                "arguments": {
                    "workspace": workspace,
                    "file": file,
                    "line": 3,
                    "column": 0,
                    "expectedRevision": 7,
                },
            }),
        ),
    );
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert!(
        refused.to_string().contains("compiler-invalidated"),
        "{refused}"
    );
    let closed = exchange(
        &mut input,
        &mut output,
        &modern(
            4,
            "tools/call",
            serde_json::json!({
                "name": "closeWorkspace",
                "arguments": { "workspace": workspace },
            }),
        ),
    );
    assert_eq!(
        closed["result"]["structuredContent"],
        serde_json::json!({ "closed": true })
    );
    let stale = exchange(
        &mut input,
        &mut output,
        &modern(
            5,
            "tools/call",
            serde_json::json!({
                "name": "diagnostics",
                "arguments": { "workspace": workspace },
            }),
        ),
    );
    assert_eq!(stale["result"]["isError"], true);
    assert!(
        stale["result"]["structuredContent"]["error"]
            .as_str()
            .expect("error")
            .contains("closed workspace")
    );

    drop(input);
    drop(output);
    let finished = child.wait_with_output().expect("server exits at EOF");
    assert!(
        finished.status.success(),
        "{}",
        String::from_utf8_lossy(&finished.stderr)
    );
    let _ = std::fs::remove_dir_all(std::path::Path::new(&file).parent().expect("parent"));
}

/// Every tool the server advertises can be called.
///
/// A list and an implementation that disagree is the failure mode a generated
/// list is supposed to prevent, and generating it only guarantees the *names*
/// match.
#[test]
fn every_advertised_tool_can_be_called() {
    let listing = speak(&[
        initialize(1),
        initialized(),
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
    assert!(
        tools
            .iter()
            .any(|tool| tool["name"] == "authorityTransition")
    );

    let (root, file) = project_program("every-tool");
    let file = file.replace('/', std::path::MAIN_SEPARATOR_STR);
    let before = format!(
        "{}fn greeting() uses io {{\n    print(\"sample\")\n}}\n",
        std::fs::read_to_string(&file).expect("fixture source")
    );
    std::fs::write(&file, &before).expect("ordinary declaration fixture");
    let declaration_offset = before.find("fn greeting").expect("ordinary declaration") + 3;
    let after = before.replace("sample", "simple");
    assert_ne!(before, after);
    let mut session = vec![
        initialize(1),
        initialized(),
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
                "source" => serde_json::json!(after),
                "expectedRevision" => serde_json::json!(0),
                "beforeLine" | "afterLine" => serde_json::json!(4),
                "beforeColumn" | "afterColumn" => serde_json::json!(3),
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
        if name == "prefixTypability" {
            let answer = &reply["result"]["structuredContent"];
            assert!(answer["verdict"].is_string(), "{answer}");
            assert_eq!(answer["scope"]["revision"], 0);
        }
        if name == "authorityTransition" {
            let transition = &reply["result"]["structuredContent"];
            assert_eq!(transition["assessed"], true);
            assert_eq!(transition["overall"], "noChange");
            assert_eq!(transition["source_pair"]["file"], file);
            assert_eq!(transition["source_pair"]["replacement"], after);
            assert_eq!(transition["source_pair"]["base_revision"], 0);
            assert_eq!(
                transition["source_pair"]["before_offset"],
                declaration_offset
            );
            assert_eq!(
                transition["source_pair"]["after_offset"],
                declaration_offset
            );
            let context = transition["source_pair"]["context"]
                .as_array()
                .expect("retained source context");
            let original = context
                .iter()
                .find(|source| source["file"] == file)
                .expect("original fixture in context");
            assert_eq!(original["source"], before);
            for side in ["before", "after"] {
                assert_eq!(transition[side]["outcome"], "checked");
                assert_eq!(transition[side]["inference_complete"], true);
                assert_eq!(transition[side]["declaration"]["name"], "greeting");
                assert_eq!(
                    transition[side]["declaration"]["callable"]["inferred"],
                    serde_json::json!(["io"])
                );
            }
            let ground = transition["before"]["declaration"]["ground"]
                .as_array()
                .expect("inferred ground authority");
            assert_eq!(ground.len(), 1);
            assert_eq!(ground[0]["effect"], "io");
            assert_eq!(
                transition["before"]["declaration"]["ground"],
                transition["after"]["declaration"]["ground"]
            );
            for axis in ["exercise", "ceiling", "behavior"] {
                assert_eq!(transition[axis]["complete"], true);
                assert_eq!(transition[axis]["added"], serde_json::json!([]));
                assert_eq!(transition[axis]["removed"], serde_json::json!([]));
            }
        }
    }
    assert_eq!(
        std::fs::read_to_string(&file).expect("published source"),
        before
    );
    let _ = std::fs::remove_dir_all(root);
}

/// An agent gets the shapes wrong, because it is guessing from a schema it has
/// only just read. Every wrong guess has to be an answer.
#[test]
fn a_tool_called_wrongly_answers_rather_than_dying() {
    let file = program("called-wrongly");
    let session = vec![
        initialize(1),
        initialized(),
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
    let reply = |id| {
        replies
            .iter()
            .find(|reply| reply["id"] == id)
            .expect("reply by ID")
    };
    assert_eq!(reply(3)["error"]["code"], -32602);
    assert_eq!(reply(4)["result"]["isError"], true);
    assert_eq!(reply(5)["result"]["isError"], true);
    assert_eq!(reply(6)["result"]["isError"], true);
    assert_eq!(reply(7)["error"]["code"], -32602);
    assert_eq!(reply(8)["error"]["code"], -32601);
    assert_eq!(reply(9)["result"]["isError"], true);
    let _ = std::fs::remove_dir_all(std::path::Path::new(&file).parent().expect("parent"));
}

/// A model can be steered by what it reads, so a path outside the root is
/// refused, and `format` never sees it.
#[test]
fn a_path_outside_the_root_is_refused_not_read() {
    let file = program("outside");
    let inside = std::path::Path::new(&file)
        .parent()
        .expect("parent")
        .to_path_buf();
    // A sibling directory, so the refused path is a real, parseable file.
    let elsewhere =
        std::env::temp_dir().join(format!("wizzy-mcp-{}-elsewhere", std::process::id()));
    let _ = std::fs::remove_dir_all(&elsewhere);
    std::fs::create_dir_all(&elsewhere).expect("temp");
    let secret = elsewhere.join("notes.wzi");
    std::fs::write(
        &secret,
        "let token = \"sk-live-DEADBEEF\"\n\nfn main() {}\n",
    )
    .expect("write");

    let script =
        std::env::temp_dir().join(format!("wizzy-mcp-{}-outside.jsonl", std::process::id()));
    let mut lines = String::new();
    for line in [
        initialize(1),
        initialized(),
        call(2, "open", serde_json::json!({ "file": file })),
        call(
            3,
            "open",
            serde_json::json!({ "file": secret.display().to_string() }),
        ),
        call(
            4,
            "open",
            serde_json::json!({ "root": elsewhere.display().to_string() }),
        ),
    ] {
        lines.push_str(&serde_json::to_string(&line).expect("serializes"));
        lines.push('\n');
    }
    std::fs::write(&script, &lines).expect("a script for the server");
    let stdin = std::fs::File::open(&script).expect("reopen");
    let output = Command::new(env!("CARGO_BIN_EXE_wzi"))
        .arg("mcp")
        .arg("--root")
        .arg(&inside)
        .stdin(Stdio::from(stdin))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("the server runs");
    let _ = std::fs::remove_file(&script);
    let _ = std::fs::remove_dir_all(&elsewhere);
    let _ = std::fs::remove_dir_all(&inside);
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8_lossy(&output.stdout);
    let replies: Vec<serde_json::Value> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("json"))
        .collect();
    let reply = |id: u32| {
        replies
            .iter()
            .find(|reply| reply["id"] == id)
            .unwrap_or_else(|| panic!("no reply {id} in {text}"))
    };
    assert_eq!(reply(2)["result"]["isError"], false, "{text}");
    for id in [3, 4] {
        let refused = reply(id);
        assert_eq!(refused["result"]["isError"], true, "{refused}");
        let said = refused.to_string();
        assert!(said.contains("outside"), "{said}");
        assert!(
            !said.contains("DEADBEEF"),
            "the refusal quoted the file: {said}"
        );
    }
    assert!(!text.contains("DEADBEEF"), "{text}");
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
        .arg("--root")
        .arg(std::env::temp_dir())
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
