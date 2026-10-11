use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

struct Fixture(PathBuf);

impl Fixture {
    fn new(source: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "wizzy-observations-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("main.wzi"), source).unwrap();
        std::fs::write(path.join("input"), "private host contents").unwrap();
        Self(path)
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_wzi"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap()
    }

    fn report(&self, name: &str) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(self.0.join(name).join("observations.json")).unwrap())
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn run_option_writes_reports_without_changing_guest_streams_or_overwriting_artifacts() {
    let f = Fixture::new(include_str!(
        "../../wizc/tests/fixtures/embedded/programs/runtime_observations/observation_streams.wzi"
    ));
    let plain = f.run(&["run", "main.wzi", "--seed", "47"]);
    let observed = f.run(&[
        "run",
        "main.wzi",
        "--seed",
        "47",
        "--observations",
        "report",
    ]);
    assert!(
        observed.status.success(),
        "{}",
        String::from_utf8_lossy(&observed.stderr)
    );
    assert_eq!(plain.status.code(), observed.status.code());
    assert_eq!(plain.stdout, observed.stdout);
    assert_eq!(plain.stderr, observed.stderr);
    assert!(String::from_utf8_lossy(&observed.stdout).contains("guest stdout"));
    assert!(String::from_utf8_lossy(&observed.stderr).contains("guest stderr"));
    let report = f.report("report");
    assert_eq!(report["backend"], "vm");
    assert_eq!(report["seed"], 47);
    assert_eq!(report["guest"]["code"], 0);
    assert_eq!(report["refusal"], serde_json::Value::Null);
    assert!(
        !serde_json::to_string(&report["events"])
            .unwrap()
            .contains("private host contents")
    );
    let summary = std::fs::read(f.0.join("report/summary.txt")).unwrap();
    assert!(String::from_utf8_lossy(&summary).contains("complete collection"));
    assert!(String::from_utf8_lossy(&summary).contains("main.wzi:"));
    let original = std::fs::read(f.0.join("report/observations.json")).unwrap();
    let refused = f.run(&["run", "main.wzi", "--observations", "report"]);
    assert!(!refused.status.success());
    assert!(refused.stdout.is_empty());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("observation destination"));
    assert_eq!(
        std::fs::read(f.0.join("report/observations.json")).unwrap(),
        original
    );
    assert_eq!(
        std::fs::read(f.0.join("report/summary.txt")).unwrap(),
        summary
    );
}

#[test]
fn tree_walker_writes_host_only_report_and_keeps_vm_only_refusal() {
    let f = Fixture::new("fn main() uses io { print(\"tree guest\") }");
    let plain = f.run(&["run", "main.wzi", "--tree-walk"]);
    let observed = f.run(&["run", "main.wzi", "--tree-walk", "--observations", "report"]);
    assert!(observed.status.success());
    assert_eq!(observed.stdout, plain.stdout);
    assert_eq!(observed.stderr, plain.stderr);
    let report = f.report("report");
    assert_eq!(report["backend"], "treeWalk");
    assert_eq!(report["supported"], serde_json::json!(["hostCallbacks"]));
    assert!(
        report["unsupported"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("parking"))
    );
    let concurrency = Fixture::new(include_str!(
        "../../wizc/tests/fixtures/embedded/programs/runtime_observations/join_ready_and_pending.wzi"
    ));
    let refused = concurrency.run(&["run", "main.wzi", "--tree-walk", "--observations", "report"]);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains(wizc::interp::VM_ONLY));
    assert_eq!(concurrency.report("report")["guest"]["code"], 1);
}

#[test]
fn guest_panic_cancellation_and_resource_refusal_still_publish_typed_outcomes() {
    for (source, kind, options) in [
        ("fn main() { panic(\"guest failure\") }", "panic", vec![]),
        (
            include_str!(
                "../../wizc/tests/fixtures/embedded/programs/concurrency/cancellation_reaches_a_thread_that_never_blocks-01.wzi"
            ),
            "cancellation",
            vec![],
        ),
        (
            "fn main() {}",
            "resource-limit",
            vec!["--max-call-depth", "0"],
        ),
    ] {
        let f = Fixture::new(source);
        let mut args = vec!["run", "main.wzi", "--observations", "report"];
        args.extend(options);
        let output = f.run(&args);
        let report = f.report("report");
        assert_eq!(report["guest"]["code"], output.status.code().unwrap());
        if kind != "cancellation" {
            assert!(!output.status.success());
            assert_eq!(report["guest"]["failureKind"], kind);
        } else {
            assert!(
                report["events"].as_array().unwrap().iter().any(
                    |event| event["observation"]["kind"]["kind"] == "cancellationCheckpoint"
                        && event["observation"]["kind"]["outcome"] == "delivered"
                )
            );
        }
    }
}

#[test]
fn summary_race_keeps_guest_outcome_and_existing_summary_separate() {
    let f = Fixture::new(
        "import std.fs as fs\nfn main() uses fs.write { let _ = fs.write_text(\"report/summary.txt\", \"guest owns this file\") }",
    );
    let output = f.run(&["run", "main.wzi", "--observations", "report"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("observation publication (guest exit 0)")
    );
    assert_eq!(f.report("report")["guest"]["code"], 0);
    assert_eq!(
        std::fs::read(f.0.join("report/summary.txt")).unwrap(),
        b"guest owns this file"
    );
    assert_eq!(std::fs::read_dir(f.0.join("report")).unwrap().count(), 2);
}
