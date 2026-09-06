use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "wizzy-call-depth-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        std::fs::create_dir(&root).expect("create unique fixture directory");
        std::fs::write(
            root.join("main.wzi"),
            include_str!("fixtures/call_depth/main.wzi"),
        )
        .expect("write fixture");
        Self(root)
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_wzi"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .expect("run wzi")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    )
}

#[test]
fn run_forwards_finite_profiles_and_preserves_the_explicit_default() {
    let fixture = Fixture::new();
    for tree in [false, true] {
        let mut args = vec!["run", "main.wzi"];
        if tree {
            args.push("--tree-walk");
        }
        for maximum in ["0", "1", "2"] {
            let mut configured = args.clone();
            configured.extend(["--max-call-depth", maximum]);
            let output = fixture.run(&configured);
            if maximum == "2" {
                assert!(output.status.success(), "{}", text(&output));
                assert_eq!(output.stdout, b"leaf\nleaf\n");
            } else {
                assert_eq!(output.status.code(), Some(1), "{}", text(&output));
                assert!(output.stdout.is_empty());
                let attempted = if maximum == "0" { 1 } else { 2 };
                assert!(text(&output).starts_with(&format!(
                    "resource limit reached: guest-call-depth (limit {maximum}, attempted {attempted})"
                )));
            }
        }
        let default = fixture.run(&args);
        args.extend(["--max-call-depth", "65536"]);
        let explicit = fixture.run(&args);
        assert!(default.status.success(), "{}", text(&default));
        assert_eq!(default.status.code(), explicit.status.code());
        assert_eq!(default.stdout, explicit.stdout);
        assert_eq!(default.stderr, explicit.stderr);
    }
}

#[test]
fn each_test_gets_a_fresh_profile_and_json_retains_the_typed_failure() {
    let fixture = Fixture::new();
    for tree in [false, true] {
        for maximum in ["0", "1", "2"] {
            let mut args = vec!["test", "main.wzi", "--json", "--max-call-depth", maximum];
            if tree {
                args.push("--tree-walk");
            }
            let output = fixture.run(&args);
            let value: serde_json::Value = serde_json::from_slice(&output.stdout)
                .unwrap_or_else(|error| panic!("{error}: {}", text(&output)));
            let tests = value.as_array().expect("one results array");
            assert_eq!(tests.len(), 2);
            assert_eq!(tests[0]["test"], "first");
            assert_eq!(tests[1]["test"], "second");
            assert_eq!(output.status.success(), maximum == "2");
            for test in tests {
                assert_eq!(test["passed"], maximum == "2");
                if maximum == "2" {
                    assert_eq!(test["output"], "leaf\nleaf\n");
                    assert!(test["report"].is_null());
                    assert!(test["failure_detail"].is_null());
                } else {
                    let limit: u32 = maximum.parse().unwrap();
                    assert_eq!(test["output"], "");
                    let detail = &test["failure_detail"];
                    assert_eq!(detail["kind"], "resource-limit");
                    assert_eq!(detail["budget"], "guest-call-depth");
                    assert_eq!(detail["limit"], limit);
                    assert_eq!(detail["attempted"], limit + 1);
                    assert_eq!(detail["task"]["slot"], 0);
                    assert_eq!(
                        detail["site"]["kind"],
                        if limit == 0 { "host-entry" } else { "source" }
                    );
                    assert_eq!(detail["suppressed"], serde_json::json!([]));
                    assert!(
                        test["report"]
                            .as_str()
                            .unwrap()
                            .starts_with("resource limit reached: guest-call-depth")
                    );
                }
            }
        }
    }
}

#[test]
fn invalid_configuration_is_refused_before_loading_or_repl_entry() {
    let fixture = Fixture::new();
    for command in ["run", "test", "repl"] {
        for invalid in ["-1", "+1", "1.5", "4294967296", ""] {
            let flag = format!("--max-call-depth={invalid}");
            let output = fixture.run(&[command, &flag]);
            assert!(!output.status.success(), "{}", text(&output));
            assert!(output.stdout.is_empty());
            assert!(text(&output).contains("max-call-depth"));
        }
        let mut args = vec![command, "--max-call-depth", "65537"];
        if command != "repl" {
            args.push("absent.wzi");
        }
        if command == "test" {
            args.push("--json");
        }
        let output = fixture.run(&args);
        assert_eq!(output.status.code(), Some(1), "{}", text(&output));
        assert!(text(&output).contains("unsupported max-call-depth 65537"));
        assert!(!text(&output).contains("cannot read"));
        if command == "test" {
            let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(value["error"]["code"], "execution-configuration");
        }
    }
}

#[test]
fn compiler_only_commands_do_not_accept_an_execution_profile() {
    let fixture = Fixture::new();
    for args in [
        vec!["check", "main.wzi", "--max-call-depth", "1"],
        vec!["fmt", "main.wzi", "--check", "--max-call-depth", "1"],
        vec![
            "build",
            "main.wzi",
            "--output",
            "out.wzb",
            "--max-call-depth",
            "1",
        ],
    ] {
        let output = fixture.run(&args);
        assert!(!output.status.success(), "{}", text(&output));
        assert!(text(&output).contains("unexpected argument '--max-call-depth'"));
    }
    assert!(!fixture.0.join("out.wzb").exists());
    assert_eq!(
        std::fs::read_to_string(fixture.0.join("main.wzi")).unwrap(),
        include_str!("fixtures/call_depth/main.wzi"),
    );
}

#[test]
fn repl_forwards_the_profile_to_each_entry() {
    let fixture = Fixture::new();
    for maximum in ["0", "1", "2"] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_wzi"))
            .current_dir(&fixture.0)
            .args(["repl", "--max-call-depth", maximum])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start repl");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"print(\"repl\")\nprint(\"again\")\n:quit\n")
            .expect("send finite entries");
        let output = child.wait_with_output().expect("finish repl");
        assert!(output.status.success(), "{}", text(&output));
        let report = text(&output);
        if maximum == "0" {
            assert_eq!(
                report
                    .matches("guest-call-depth (limit 0, attempted 1)")
                    .count(),
                2
            );
            assert!(!report.contains("> repl\n"));
            assert!(!report.contains("> again\n"));
        } else {
            assert!(report.contains("> repl\n"), "{report}");
            assert!(report.contains("> again\n"), "{report}");
            assert!(!report.contains("resource limit reached"));
        }
    }
}
