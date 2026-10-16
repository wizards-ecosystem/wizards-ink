//! `wzi serve`: every query, over the wire, on the real binary.
//!
//! `queries.rs` is the layer the CLI, the LSP, the JSON-RPC service and the MCP
//! server all sit on ([docs/design/tooling.md] rule 2: anything the compiler
//! knows, a tool can query). It had no test of its own, so a query that
//! panicked or answered with nonsense would have been found by whichever
//! frontend happened to call it first.
//!
//! One JSON object per line in, one per line out: the shape a shell pipeline
//! or an agent speaks, so this test speaks it too.

use std::process::{Command, Output, Stdio};

/// One session, line-delimited. Through a file rather than a pipe: a test busy
/// writing is not reading, and a long enough conversation deadlocks on the
/// service's stdout.
fn serve(lines: &[serde_json::Value]) -> Vec<serde_json::Value> {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let path = std::env::temp_dir().join(format!(
        "wizzy-serve-{}-{}.jsonl",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let mut script = String::new();
    for line in lines {
        script.push_str(&serde_json::to_string(line).expect("serializes"));
        script.push('\n');
    }
    std::fs::write(&path, &script).expect("a script for the service");
    let stdin = std::fs::File::open(&path).expect("reopen");
    let output: Output = Command::new(env!("CARGO_BIN_EXE_wzi"))
        .arg("serve")
        .stdin(Stdio::from(stdin))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("the service runs");
    let _ = std::fs::remove_file(&path);
    assert!(
        output.status.success(),
        "the service died: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "it wrote to stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).unwrap_or_else(|e| panic!("{e}: {line}")))
        .collect()
}

fn ask(method: &str, params: serde_json::Value) -> serde_json::Value {
    serde_json::json!({ "id": method, "method": method, "params": params })
}

/// A program written on disk, so the queries have something real to answer
/// about.
fn program() -> std::path::PathBuf {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let root = std::env::temp_dir().join(format!(
        "wizzy-serve-program-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("temp");
    let file = root.join("main.wzi");
    std::fs::write(
        &file,
        "struct User {\n    name: String\n    age: Int\n}\n\n\
         fn greet(u: User) uses io {\n    print(\"hello, {u.name}\")\n}\n\n\
         fn main() uses io {\n    let u = User(name: \"ada\", age: 36)\n    greet(u)\n}\n",
    )
    .expect("write");
    file
}

#[test]
fn every_query_answers() {
    let file = program();
    let path = file.display().to_string();
    let mut session = vec![ask("open", serde_json::json!({ "file": path }))];
    // A position inside `u.name`, which is something every position query has
    // an answer about.
    let at = serde_json::json!({ "file": path, "line": 6, "column": 22 });
    for (query, args) in [
        ("diagnostics", serde_json::json!({})),
        ("typeAt", at.clone()),
        ("expectedType", at.clone()),
        ("allowedEffects", at.clone()),
        ("symbols", at.clone()),
        ("members", at.clone()),
        ("hover", at.clone()),
        ("definition", at.clone()),
        ("holes", serde_json::json!({})),
        ("fits", at.clone()),
        ("contextFor", at.clone()),
        (
            "prefixTypability",
            serde_json::json!({ "file": path, "line": 6, "column": 22, "expectedRevision": 0 }),
        ),
        ("effects", serde_json::json!({})),
        ("capabilities", serde_json::json!({ "file": path })),
        ("format", serde_json::json!({ "file": path })),
        ("explain", serde_json::json!({ "code": "missing-effect" })),
        ("explained", serde_json::json!({})),
        ("sarif", serde_json::json!({})),
        (
            "edit",
            serde_json::json!({
                "file": path,
                "source": "fn main() uses io {\n    print(\"edited\")\n}\n",
            }),
        ),
    ] {
        session.push(ask(query, args));
    }

    let replies = serve(&session);
    // A banner, then one reply per call.
    assert_eq!(
        replies.len(),
        session.len() + 1,
        "expected a banner and {} replies, got {}",
        session.len(),
        replies.len()
    );
    assert_eq!(replies[0]["service"], "wzi", "no banner: {}", replies[0]);
    for (call, reply) in session.iter().zip(&replies[1..]) {
        assert_eq!(
            reply["ok"],
            true,
            "`{}` failed: {reply}",
            call["method"].as_str().unwrap_or("?")
        );
    }

    // And the banner advertises exactly the queries that answered.
    let advertised: Vec<&str> = replies[0]["queries"]
        .as_array()
        .expect("a query list")
        .iter()
        .map(|q| q["name"].as_str().expect("a name"))
        .collect();
    for call in &session {
        let name = call["method"].as_str().expect("a name");
        assert!(advertised.contains(&name), "`{name}` is not advertised");
    }
    let _ = std::fs::remove_dir_all(file.parent().expect("parent"));
}

/// Every query, asked with nothing, with the wrong types, and about a position
/// that is not in the file.
///
/// An agent driving this does not know the shapes in advance (finding them out
/// is what the banner is for) so being asked wrongly is the normal case, and
/// every one of them has to be an answer rather than a crash.
#[test]
fn a_query_asked_wrongly_is_answered_wrongly_and_not_fatally() {
    let file = program();
    let path = file.display().to_string();
    let names = [
        "open",
        "edit",
        "diagnostics",
        "typeAt",
        "expectedType",
        "allowedEffects",
        "symbols",
        "members",
        "hover",
        "definition",
        "holes",
        "fits",
        "contextFor",
        "prefixTypability",
        "effects",
        "capabilities",
        "format",
        "explain",
        "explained",
        "sarif",
    ];
    let mut session = vec![ask("open", serde_json::json!({ "file": path }))];
    for name in names {
        // No arguments at all.
        session.push(ask(name, serde_json::json!({})));
        // Arguments of the wrong type.
        session.push(ask(
            name,
            serde_json::json!({
                "file": 7, "line": "x", "column": [], "code": {}, "source": false,
            }),
        ));
        // A position past the end of everything.
        session.push(ask(
            name,
            serde_json::json!({ "file": path, "line": 99999, "column": 99999 }),
        ));
        // A file the service has never seen.
        session.push(ask(
            name,
            serde_json::json!({ "file": "nowhere.wzi", "line": 0, "column": 0 }),
        ));
    }
    // And a query that does not exist, and a call that is not an object.
    session.push(ask("nonsense", serde_json::json!({})));
    session.push(serde_json::json!({ "nothing": true }));

    let replies = serve(&session);
    assert_eq!(replies.len(), session.len() + 1, "it stopped answering");
    for reply in &replies[1..] {
        assert!(
            reply.get("ok").is_some(),
            "a reply with no verdict: {reply}"
        );
        if reply["ok"] == false {
            assert!(
                reply["error"].is_string(),
                "a refusal with no reason: {reply}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(file.parent().expect("parent"));
}

/// A line that is not JSON, and one that is JSON but not a call.
#[test]
fn a_malformed_line_does_not_end_the_session() {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let path = std::env::temp_dir().join(format!(
        "wizzy-serve-bad-{}-{}.jsonl",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    // A broken line in the middle: the call after it still has to be answered.
    std::fs::write(
        &path,
        "{[[[[\n\n[1, 2, 3]\n\"a string\"\n{\"id\": 1, \"method\": \"explained\"}\n",
    )
    .expect("write");
    let stdin = std::fs::File::open(&path).expect("reopen");
    let output = Command::new(env!("CARGO_BIN_EXE_wzi"))
        .arg("serve")
        .stdin(Stdio::from(stdin))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("the service runs");
    let _ = std::fs::remove_file(&path);
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8_lossy(&output.stdout);
    let last = text
        .lines()
        .rfind(|line| !line.trim().is_empty())
        .expect("a last reply");
    let reply: serde_json::Value = serde_json::from_str(last).expect("JSON");
    assert_eq!(reply["ok"], true, "the session ended early: {reply}");
}

/// The answer names the revision it holds for, and a request prepared against
/// a revision the service has moved past is refused rather than answered.
#[test]
fn prefix_typability_names_its_revision_and_refuses_a_stale_one() {
    let file = program();
    let path = file.display().to_string();
    let after_print =
        serde_json::json!({ "file": path, "line": 7, "column": 0, "expectedRevision": 0 });
    let mut stale = after_print.clone();
    stale["expectedRevision"] = serde_json::json!(1);
    let edited = std::fs::read_to_string(&file)
        .expect("source")
        .replace("hello", "hi");
    let mut current = after_print.clone();
    current["expectedRevision"] = serde_json::json!(1);
    let replies = serve(&[
        ask("open", serde_json::json!({ "file": path })),
        ask("prefixTypability", after_print.clone()),
        ask("prefixTypability", stale),
        ask(
            "edit",
            serde_json::json!({ "file": path, "source": edited }),
        ),
        ask("prefixTypability", after_print),
        ask("prefixTypability", current),
    ]);
    let answer = &replies[2]["result"];
    assert_eq!(answer["verdict"], "possible", "{answer}");
    assert_eq!(answer["witness"], "\n\n}");
    assert_eq!(answer["scope"]["revision"], 0);
    assert_eq!(answer["scope"]["file"], path);
    assert!(answer["profile"]["limits"].is_object());
    assert_eq!(replies[3]["ok"], false);
    assert_eq!(replies[3]["error"]["code"], "compiler-invalidated");
    assert_eq!(replies[4]["ok"], true);
    assert_eq!(replies[5]["error"]["code"], "compiler-invalidated");
    assert_eq!(replies[6]["result"]["scope"]["revision"], 1);
    assert_eq!(replies[6]["result"]["verdict"], "possible");
    let _ = std::fs::remove_dir_all(file.parent().expect("parent"));
}

/// The manifest a service client reads keeps a declaration's inferred
/// authority beside its declared ceiling, so reserved headroom stays visible.
#[test]
fn capabilities_keep_inferred_authority_beside_the_declared_ceiling() {
    let root =
        std::env::temp_dir().join(format!("wizzy-serve-capabilities-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("temp");
    let file = root.join("main.wzi");
    std::fs::write(
        &file,
        "pub fn later(n: Int) -> Int uses io {\n    n\n}\n\nfn main() uses io {\n    print(\"{later(1)}\")\n}\n",
    )
    .expect("write");
    let path = file.display().to_string();
    let replies = serve(&[
        ask("open", serde_json::json!({ "file": path })),
        ask("capabilities", serde_json::json!({ "file": path })),
    ]);
    let manifest = &replies[2]["result"];
    let later = manifest["package"]["declarations"]
        .as_array()
        .expect("package declarations")
        .iter()
        .find(|declaration| declaration["name"] == "later")
        .unwrap_or_else(|| panic!("{manifest}"));
    assert_eq!(later["callable"]["inferred"], serde_json::json!([]));
    assert_eq!(later["callable"]["declared"], serde_json::json!(["io"]));
    assert_eq!(later["callable"]["reserved"], serde_json::json!(["io"]));
    let program: Vec<_> = manifest["program"]["inferred"]
        .as_array()
        .expect("program requirements")
        .iter()
        .map(|requirement| requirement["effect"].clone())
        .collect();
    assert_eq!(program, [serde_json::json!("io")]);
    let _ = std::fs::remove_dir_all(root);
}
