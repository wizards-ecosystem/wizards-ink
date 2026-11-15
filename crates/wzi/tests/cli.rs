//! The CLI, driven the way a person drives it.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn wzi(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wzi"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("the toolchain runs")
}

fn combined_output(output: &Output) -> String {
    let mut text = String::from_utf8_lossy(&output.stdout).to_string();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    text
}

fn project(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("wizzy-cli-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("temp");
    let made = wzi(&root, &["new", "app"]);
    assert!(made.status.success(), "{}", combined_output(&made));
    root.join("app")
}

#[test]
fn a_scaffolded_project_says_hello_and_passes_its_test() {
    let root = project("hello");
    let agents = std::fs::read_to_string(root.join("AGENTS.md")).expect("agent instructions");
    assert!(agents.contains("wzi check --deny-warnings"), "{agents}");
    assert!(agents.contains("wzi capabilities"), "{agents}");
    assert_eq!(
        std::fs::read_to_string(root.join("CLAUDE.md")).expect("Claude import"),
        "@AGENTS.md\n"
    );
    let ran = wzi(&root, &["run"]);
    assert!(ran.status.success(), "{}", combined_output(&ran));
    assert_eq!(combined_output(&ran), "Hello, Wizzy!\n");

    let tested = wzi(&root, &["test"]);
    assert!(tested.status.success(), "{}", combined_output(&tested));
    assert!(
        combined_output(&tested).contains("1 passed"),
        "{}",
        combined_output(&tested)
    );
    for args in [&["check"][..], &["fmt", "--check"][..]] {
        let output = wzi(&root, args);
        assert!(output.status.success(), "{}", combined_output(&output));
    }
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn a_test_block_cannot_do_what_it_was_not_allowed() {
    let root = project("test-authority");
    std::fs::write(
        root.join("src/main.wzi"),
        "fn main() {\n}\n\ntest \"touches the terminal\" {\n    print(\"touched\")\n}\n\ntest \"pure\" {\n    assert 1 + 1 == 2\n}\n",
    )
    .expect("write");

    for grant in [vec!["--allow", "io"], vec![]] {
        let mut args = vec!["test"];
        args.extend(grant.iter().copied());
        let output = wzi(&root, &args);
        assert!(
            output.status.success(),
            "{:?}: {}",
            args,
            combined_output(&output)
        );
        assert!(
            combined_output(&output).contains("test touches the terminal ... ok"),
            "{}",
            combined_output(&output)
        );
    }

    for deny in [vec!["--deny-all"], vec!["--allow", "fs"]] {
        let mut args = vec!["test"];
        args.extend(deny.iter().copied());
        let output = wzi(&root, &args);
        assert_eq!(output.status.code(), Some(1), "{args:?} was allowed");
        assert!(
            !combined_output(&output).contains("touched"),
            "{}",
            combined_output(&output)
        );
        assert!(
            !combined_output(&output).contains("passed"),
            "{}",
            combined_output(&output)
        );
        assert!(
            combined_output(&output).contains("these tests use io, which you did not allow"),
            "{}",
            combined_output(&output)
        );
    }

    // Only the tests about to run count: the pure one runs under nothing.
    let output = wzi(&root, &["test", "--deny-all", "--filter", "pure"]);
    assert!(output.status.success(), "{}", combined_output(&output));
    assert!(
        combined_output(&output).contains("1 passed"),
        "{}",
        combined_output(&output)
    );

    let output = wzi(&root, &["test", "--deny-all", "--json"]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        combined_output(&output)
    );
    let answer: serde_json::Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("{error}: {}", combined_output(&output)));
    assert_eq!(answer["error"]["code"], "authority-withheld", "{answer}");

    let output = wzi(&root, &["test", "--allow", "nonsense"]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        combined_output(&output)
    );
    assert!(
        combined_output(&output).contains("nonsense"),
        "{}",
        combined_output(&output)
    );
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn a_session_cannot_do_what_it_was_not_allowed() {
    use std::io::Write;
    use std::process::Stdio;
    let session = |args: &[&str]| {
        let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_wzi"))
            .arg("repl")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the repl starts");
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(b"let x = 1 + 1\nprint(\"{x}\")\n")
            .expect("write");
        let output = child.wait_with_output().expect("the repl ends");
        (output.status, combined_output(&output))
    };
    let (status, text) = session(&["--deny-all"]);
    assert!(status.success(), "{text}");
    assert!(text.contains("uses io"), "{text}");
    assert!(text.contains("--allow io"), "{text}");
    assert!(!text.contains("> 2\n"), "{text}");

    let (status, text) = session(&["--allow", "io"]);
    assert!(status.success(), "{text}");
    assert!(text.contains("> 2\n"), "{text}");

    let (status, text) = session(&["--allow", "nonsense"]);
    assert!(!status.success(), "{text}");
    assert!(text.contains("nonsense"), "{text}");
}

fn write_main(root: &Path, source: &str) {
    std::fs::write(root.join("src/main.wzi"), source).unwrap();
}

const MINTS: &str = "import std.secrets\n\nfn main() uses io, secrets {\n    let token = secrets.token(32)\n    print(\"minted {token}\")\n    print(secrets.expose(token).unwrap())\n}\n";

#[test]
fn the_manifest_lists_secrets_apart_from_random() {
    let root = project("secret-manifest");
    write_main(
        &root,
        "import std.random\nimport std.secrets\n\npub fn roll() -> Int uses random {\n    random.int(1, 6)\n}\n\npub fn mint() -> Secret uses secrets {\n    secrets.token(8)\n}\n\nfn main() uses io, random, secrets {\n    let _ = mint()\n    print(\"{roll()}\")\n}\n",
    );
    let output = wzi(&root, &["capabilities", "--json"]);
    assert!(output.status.success(), "{}", combined_output(&output));
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let rows = value["package"]["declarations"].as_array().unwrap();
    let effects = |name: &str| {
        let row = rows.iter().find(|row| row["name"] == name).unwrap();
        row["callable"]["inferred"].clone()
    };
    assert_eq!(effects("roll"), serde_json::json!(["random"]));
    assert_eq!(effects("mint"), serde_json::json!(["secrets"]));
    let inferred: Vec<_> = value["package"]["inferred"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["effect"].as_str().unwrap().to_owned())
        .collect();
    assert!(inferred.contains(&"secrets".to_owned()) && inferred.contains(&"random".to_owned()));
}

#[test]
fn observations_of_a_run_that_drew_secrets_are_readable_by_their_owner_only() {
    let root = project("secret-observations");
    write_main(&root, MINTS);
    let output = wzi(&root, &["run", "--observations", "obs"]);
    assert!(output.status.success(), "{}", combined_output(&output));
    let token = String::from_utf8_lossy(&output.stdout)
        .lines()
        .nth(1)
        .unwrap()
        .to_owned();
    for name in ["observations.json", "summary.txt"] {
        let path = root.join("obs").join(name);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains(&token), "{name} holds the token");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "{name} is {mode:o}");
        }
    }
    assert!(
        std::fs::read_to_string(root.join("obs/observations.json"))
            .unwrap()
            .contains("secretBytes")
    );
}

const CAPABILITIES: &str = include_str!("../../../examples/v0.3/capabilities.wzi");

fn scratch(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("wizzy-audit-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp");
    for (file, text) in files {
        std::fs::write(dir.join(file), text).expect("write");
    }
    dir
}

fn audit_report(dir: &Path) -> serde_json::Value {
    let text = std::fs::read_to_string(dir.join("audit.json")).expect("the audit was written");
    serde_json::from_str(&text).expect("the audit is JSON")
}

fn kinds(report: &serde_json::Value) -> std::collections::BTreeSet<&str> {
    report["events"]
        .as_array()
        .expect("events")
        .iter()
        .map(|event| event["kind"].as_str().expect("kind"))
        .collect()
}

fn assert_complete(report: &serde_json::Value) {
    let events = report["events"].as_array().expect("events");
    assert!(!events.is_empty(), "{report}");
    for (index, event) in events.iter().enumerate() {
        assert_eq!(event["index"], index, "{event}");
        for field in ["effect", "operation", "module", "boundary", "enforcer"] {
            assert!(event[field].is_string(), "{field} is missing from {event}");
        }
    }
    assert_eq!(report["summary"]["events"], events.len());
    assert!(report["static"]["program"].is_object());
}

#[test]
fn an_audit_records_each_admission_with_its_enforcer_and_matches_the_manifest() {
    let dir = scratch("kinds", &[("capabilities.wzi", CAPABILITIES)]);
    let plain = wzi(&dir, &["run", "capabilities.wzi"]);
    let audited = wzi(&dir, &["run", "capabilities.wzi", "--audit", "audit.json"]);
    assert!(plain.status.success(), "{}", combined_output(&plain));
    assert_eq!(plain.status.code(), audited.status.code());
    assert_eq!(plain.stdout, audited.stdout);

    let report = audit_report(&dir);
    assert_complete(&report);
    assert_eq!(report["mode"], "open");
    assert_eq!(
        kinds(&report),
        [
            "attenuated",
            "delegated",
            "denied",
            "exercised",
            "minted",
            "received",
            "revoked"
        ]
        .into()
    );
    let events = report["events"].as_array().expect("events");
    assert!(events.iter().any(|event| event["boundary"] == "task"));
    assert!(
        events
            .iter()
            .any(|event| event["kind"] == "denied" && event["enforcer"] == "host-enforcement")
    );

    let manifest = wzi(&dir, &["capabilities", "capabilities.wzi", "--json"]);
    let manifest: serde_json::Value = serde_json::from_slice(&manifest.stdout).expect("JSON");
    assert_eq!(report["static"], manifest);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_restricted_audit_names_its_root_and_changes_no_outcome() {
    let dir = scratch("restricted", &[("capabilities.wzi", CAPABILITIES)]);
    let flags = [
        "--allow",
        "io",
        "--allow",
        "fs.read:.",
        "--allow",
        "fs.write:.",
    ];
    let mut plain = vec!["run", "capabilities.wzi"];
    plain.extend(flags);
    let mut audited = plain.clone();
    audited.extend(["--audit", "audit.json"]);
    let plain = wzi(&dir, &plain);
    let audited = wzi(&dir, &audited);
    assert!(plain.status.success(), "{}", combined_output(&plain));
    assert_eq!(plain.status.code(), audited.status.code());
    assert_eq!(plain.stdout, audited.stdout);

    let report = audit_report(&dir);
    assert_complete(&report);
    assert_eq!(report["mode"], "restricted");
    let root = report["root"].as_array().expect("root");
    assert!(root.contains(&serde_json::json!({ "effect": "fs.read", "target": "." })));
    assert!(root.contains(&serde_json::json!({ "effect": "io" })));
    let _ = std::fs::remove_dir_all(&dir);
}

const INTEROP: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../evals/package-interop");

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("directory");
    for entry in std::fs::read_dir(from).expect("read") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy");
        }
    }
}

fn expected(name: &str) -> String {
    std::fs::read_to_string(Path::new(INTEROP).join("expected").join(name))
        .expect("an expected output")
}

fn narrowed(mode: &str, restricted: bool) -> (String, Vec<Vec<u8>>) {
    use std::io::Read as _;
    let parent = std::env::temp_dir().join(format!("wizzy-witness-{}-{mode}", std::process::id()));
    let _ = std::fs::remove_dir_all(&parent);
    copy_tree(
        &Path::new(INTEROP).join("registry"),
        &parent.join("registry"),
    );
    let app = parent.join("narrowed");
    copy_tree(&Path::new(INTEROP).join("narrowed"), &app);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
    listener.set_nonblocking(true).expect("nonblocking");
    let port = listener.local_addr().expect("address").port().to_string();
    std::fs::write(app.join("data/port.txt"), &port).expect("port");
    let net = format!("net.connect:127.0.0.1:{port}");
    let mut args = vec!["run"];
    if restricted {
        args.extend([
            "--allow",
            "io",
            "--allow",
            "fs.read:./data",
            "--allow",
            "fs.write:./data",
            "--allow",
            &net,
        ]);
    }
    let output = wzi(&app, &args);
    assert!(output.status.success(), "{}", combined_output(&output));
    let mut received = Vec::new();
    while let Ok((mut stream, _)) = listener.accept() {
        stream.set_nonblocking(false).expect("blocking");
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).expect("the package's bytes");
        received.push(bytes);
    }
    let _ = std::fs::remove_dir_all(&parent);
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        received,
    )
}

#[test]
fn a_package_holds_only_the_narrowed_capabilities_it_was_handed_in_both_modes() {
    for (mode, restricted) in [("open", false), ("restricted", true)] {
        let (stdout, received) = narrowed(mode, restricted);
        assert_eq!(stdout, expected("narrowed.out"), "{mode}");
        assert_eq!(
            received,
            [b"metrics
"
            .to_vec()],
            "{mode}: only the permitted push reached the listener"
        );
    }
}
