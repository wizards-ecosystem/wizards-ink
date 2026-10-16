use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

struct Fixture(PathBuf);

impl Fixture {
    fn new(source: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "wizzy-coverage-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("main.wzi"), source).unwrap();
        Self(root)
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_wzi"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn json(output: &Output) -> serde_json::Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "{error}: {} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

#[test]
fn coverage_preserves_plain_results_filters_permissions_and_typed_failures() {
    let fixture = Fixture::new(include_str!(
        "../../wizc/tests/fixtures/embedded/programs/coverage/panic_and_assertion.wzi"
    ));
    for filter in ["assertion succeeds", "assertion signals"] {
        let plain = fixture.run(&[
            "test", "main.wzi", "--seed", "47", "--filter", filter, "--json",
        ]);
        let covered = fixture.run(&[
            "test",
            "main.wzi",
            "--seed",
            "47",
            "--filter",
            filter,
            "--json",
            "--coverage",
        ]);
        assert_eq!(plain.status.code(), covered.status.code());
        let report = json(&covered);
        assert_eq!(report["schemaVersion"], 2);
        assert_eq!(report["backend"], "vm");
        assert_eq!(report["seed"], 47);
        assert_eq!(report["results"], json(&plain));
        assert_eq!(
            report["coverage"]["failureKinds"].as_array().unwrap().len(),
            8
        );
        assert_eq!(report["coverage"]["originErrors"], serde_json::json!([]));
        assert!(report["coverage"]["cleanupComplete"].as_bool().unwrap());
    }
    let depth = fixture.run(&[
        "test",
        "main.wzi",
        "--coverage",
        "--json",
        "--max-call-depth",
        "0",
        "--filter",
        "assertion succeeds",
    ]);
    assert!(!depth.status.success());
    let report = json(&depth);
    assert_eq!(report["coverage"]["executedInstructions"], 0);
    assert_eq!(
        report["results"][0]["failure_detail"]["kind"],
        "resource-limit"
    );
    assert!(
        report["coverage"]["observations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["anchor"]["pc"].is_null() && event["outcome"] == "failed")
    );
    let host = Fixture::new(include_str!(
        "../../wizc/tests/fixtures/embedded/programs/coverage/fault_occurrences.wzi"
    ));
    let refused = host.run(&[
        "test",
        "main.wzi",
        "--coverage",
        "--fault-matrix",
        "--deny-all",
        "--json",
    ]);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stdout).contains("authority-withheld"));
    assert!(!host.0.join("a").exists());
}

#[test]
fn matrix_cli_replays_fresh_cases_and_marks_publication_unassessed() {
    let fixture = Fixture::new(include_str!(
        "../../wizc/tests/fixtures/embedded/programs/coverage/fault_occurrences.wzi"
    ));
    let args = [
        "test",
        "main.wzi",
        "--fault-matrix",
        "--filter",
        "each occurrence",
        "--seed",
        "47",
        "--json",
    ];
    let first = fixture.run(&args);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stdout)
    );
    let second = fixture.run(&args);
    assert_eq!(first.stdout, second.stdout);
    let report = json(&first);
    let matrix = &report["matrices"][0]["matrix"];
    assert!(matrix["complete"].as_bool().unwrap());
    assert_eq!(matrix["cases"].as_array().unwrap().len(), 2);
    for case in matrix["cases"].as_array().unwrap() {
        assert_eq!(case["facts"], case["replay"]);
        assert_eq!(case["publicationAssessment"]["assessed"], false);
        assert_eq!(case["facts"]["appliedFaults"], 1);
    }
    let text = fixture.run(&[
        "test",
        "main.wzi",
        "--fault-matrix",
        "--filter",
        "each occurrence",
        "--seed",
        "47",
    ]);
    assert!(String::from_utf8_lossy(&text.stdout).contains("publication: unassessed"));
    assert!(String::from_utf8_lossy(&text.stdout).contains("post-fault file"));
}

#[test]
fn matrix_names_uncovered_failures_unexercised_sites_and_a_reproducible_seed() {
    let fixture = Fixture::new(include_str!(
        "../../wizc/tests/fixtures/embedded/programs/coverage/uncovered_host_failures.wzi"
    ));
    let report = json(&fixture.run(&[
        "test",
        "main.wzi",
        "--fault-matrix",
        "--seed",
        "5",
        "--json",
    ]));
    let uncovered: Vec<_> = report["matrices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["matrix"]["cases"][0]["uncovered"].clone())
        .collect();
    assert_eq!(uncovered, [true, false, false]);
    let unexercised = report["coverage"]["failures"]
        .as_array()
        .unwrap()
        .iter()
        .find(|site| {
            site["kind"] == "hostError"
                && site["module"].is_u64()
                && site["counts"]["failedBoundaries"] == 0
        })
        .expect("a host error site the ordinary run never failed");
    assert!(unexercised["span"]["start"].is_u64());

    let first = fixture.run(&["test", "main.wzi", "--fault-matrix"]);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stdout)
    );
    let text = String::from_utf8_lossy(&first.stdout).into_owned();
    assert!(
        text.contains("fault matrix a swallowed write failure is uncovered: 1 cases; 1 uncovered;")
    );
    assert!(
        text.contains("fault matrix a reported write failure is covered: 1 cases; 0 uncovered;")
    );
    assert_eq!(
        text.matches("uncovered: the test passed with the baseline output and exits")
            .count(),
        1
    );
    assert!(
        text.contains("unexercised hostError: main.wzi lines "),
        "{text}"
    );
    assert!(text.contains("unexercised cancellation: main.wzi lines 3-6, 10-13, 17-20;"));
    let seed = text
        .lines()
        .find_map(|line| line.strip_prefix("seed: "))
        .expect("the reported seed");
    let again = fixture.run(&["test", "main.wzi", "--fault-matrix", "--seed", seed]);
    assert_eq!(first.stdout, again.stdout);

    for flag in ["--coverage", "--fault-matrix"] {
        let refused = fixture.run(&["test", "main.wzi", "--tree-walk", flag, "--json"]);
        assert!(!refused.status.success());
        assert!(refused.stdout.is_empty());
        let message = String::from_utf8_lossy(&refused.stderr);
        assert!(
            message.contains("--tree-walk") && message.contains(flag),
            "{message}"
        );
    }
}

#[test]
fn matrix_human_report_renders_publication_assertion_origin_without_claiming_assessment() {
    let source = include_str!(
        "../../wizc/tests/fixtures/embedded/programs/coverage/fault_publication_assertions.wzi"
    );
    for filter in ["respects its prerequisite", "ignores its prerequisite"] {
        let fixture = Fixture::new(source);
        std::fs::write(fixture.0.join("input"), "production").unwrap();
        std::fs::write(
            fixture.0.join("world.json"),
            r#"{"files":{"input":"data"}}"#,
        )
        .unwrap();
        let args = [
            "test",
            "main.wzi",
            "--fault-matrix",
            "--filter",
            filter,
            "--simulation",
            "world.json",
            "--seed",
            "47",
        ];
        let text = fixture.run(&args);
        assert!(
            text.status.success(),
            "{}",
            String::from_utf8_lossy(&text.stdout)
        );
        let human = String::from_utf8(text.stdout).unwrap();
        assert!(human.contains("execution and replay complete"));
        assert!(human.contains("publication: unassessed (no program contract supplied)"));
        assert!(!human.contains("publication: assessed"));
        let json_args = args.into_iter().chain(["--json"]).collect::<Vec<_>>();
        let output = fixture.run(&json_args);
        assert!(output.status.success());
        let report = json(&output);
        let matrix = &report["matrices"][0]["matrix"];
        assert_eq!(matrix["complete"], true);
        assert_eq!(matrix["executionReplayComplete"], true);
        let case = matrix["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["target"]["index"] == 0)
            .unwrap();
        assert_eq!(case["facts"], case["replay"]);
        assert_eq!(case["publicationAssessment"]["assessed"], false);
        if filter == "ignores its prerequisite" {
            let failure = &case["facts"]["failure"];
            assert_eq!(failure["kind"], "panic");
            assert!(
                failure["message"]
                    .as_str()
                    .unwrap()
                    .contains("assertion failed")
            );
            let start = failure["span"]["start"].as_u64().unwrap() as usize;
            let line = source[..start].lines().count();
            assert!(human.contains("guest failure:"));
            assert!(human.contains("assertion failed"));
            assert!(human.contains(&format!("main.wzi:{line}:")), "{human}");
            assert!(human.contains("post-fault file published"));
            assert_eq!(case["facts"]["files"]["published"], "data");
        } else {
            assert!(case["facts"]["failure"].is_null());
            assert!(!human.contains("guest failure:"));
            assert!(case["facts"]["files"]["published"].is_null());
        }
    }
}

#[test]
fn simulation_flags_and_unknown_or_duplicate_world_fields_are_refused_before_guest() {
    let fixture = Fixture::new(include_str!(
        "../../wizc/tests/fixtures/embedded/programs/coverage/fault_occurrences.wzi"
    ));
    for args in [
        vec!["test", "main.wzi", "--tree-walk", "--coverage"],
        vec!["test", "main.wzi", "--simulation", "world.json"],
        vec!["test", "main.wzi", "--matrix-steps-per-phase", "1"],
    ] {
        assert!(!fixture.run(&args).status.success());
    }
    for input in [
        r#"{"unknown":true}"#,
        r#"{"files":{"/a":"one","/a":"two"}}"#,
        r#"{"directories":["/a","/a"]}"#,
        r#"{"env":{"A":"one","A":"two"}}"#,
        r#"{"files":{"/":"bad"}}"#,
    ] {
        std::fs::write(fixture.0.join("world.json"), input).unwrap();
        let refused = fixture.run(&[
            "test",
            "main.wzi",
            "--fault-matrix",
            "--simulation",
            "world.json",
            "--json",
        ]);
        assert!(!refused.status.success());
        assert!(String::from_utf8_lossy(&refused.stdout).contains("simulation-configuration"));
    }
    for quota in ["0", "100000001"] {
        let refused = fixture.run(&[
            "test",
            "main.wzi",
            "--fault-matrix",
            "--matrix-steps-per-phase",
            quota,
            "--json",
        ]);
        assert!(!refused.status.success());
        assert!(String::from_utf8_lossy(&refused.stdout).contains("matrix-configuration"));
    }
}

#[test]
fn bounded_cli_returns_typed_incomplete_cleanup_and_consumes_phase_quota() {
    let fixture = Fixture::new(include_str!(
        "../../wizc/tests/fixtures/embedded/programs/coverage/fault_occurrences.wzi"
    ));
    std::fs::write(fixture.0.join("missing"), "production prerequisite").unwrap();
    let output = fixture.run(&[
        "test",
        "main.wzi",
        "--fault-matrix",
        "--filter",
        "retry",
        "--matrix-steps-per-phase",
        "100",
        "--seed",
        "47",
        "--json",
    ]);
    assert!(!output.status.success());
    let report = json(&output);
    let matrix = &report["matrices"][0]["matrix"];
    assert_eq!(matrix["options"]["stepsPerPhase"], 100);
    assert_eq!(matrix["complete"], false);
    assert_eq!(
        matrix["baseline"]["facts"]["refusal"]["code"],
        "matrix-execution-limit"
    );
    assert_eq!(
        matrix["baseline"]["facts"]["quota"]["maximumTotalSteps"],
        200
    );
    let text = fixture.run(&[
        "test",
        "main.wzi",
        "--fault-matrix",
        "--filter",
        "retry",
        "--matrix-steps-per-phase",
        "100",
        "--seed",
        "47",
    ]);
    assert!(!text.status.success());
    assert!(
        String::from_utf8_lossy(&text.stdout)
            .contains("  incomplete: baseline-guest-failure, matrix-execution-limit\n")
    );
}

#[test]
fn simulation_cli_consumes_every_world_field_and_replays_actual_guest_facts() {
    let fixture = Fixture::new(include_str!(
        "../../wizc/tests/fixtures/embedded/programs/coverage/simulation_inputs.wzi"
    ));
    std::fs::create_dir(fixture.0.join("work")).unwrap();
    std::fs::create_dir(fixture.0.join("empty")).unwrap();
    std::fs::write(fixture.0.join("work/input"), "production").unwrap();
    std::fs::write(
        fixture.0.join("world.json"),
        r#"{
        "files":{"work/input":"configured"},"directories":["empty"],
        "stdin":["line","remaining"],"env":{"MODE":"matrix"},
        "args":["matrix-arg"],"nowMs":17
    }"#,
    )
    .unwrap();
    let output = fixture.run(&[
        "test",
        "main.wzi",
        "--fault-matrix",
        "--filter",
        "configured world",
        "--simulation",
        "world.json",
        "--seed",
        "47",
        "--json",
    ]);
    assert!(
        output.status.success(),
        "{} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report = json(&output);
    let matrix = &report["matrices"][0]["matrix"];
    assert_eq!(matrix["complete"], true);
    assert_eq!(matrix["world"]["args"], serde_json::json!(["matrix-arg"]));
    assert_eq!(matrix["world"]["env"]["MODE"], "matrix");
    let facts = &matrix["baseline"]["facts"];
    assert_eq!(facts["files"]["work/input"], "configured");
    assert_eq!(facts["files"]["work/output"], "saved");
    assert_eq!(facts["stdin"], serde_json::json!(["remaining"]));
    assert_eq!(facts["nowMs"], 22);
    let stdout = facts["stdout"].as_str().unwrap();
    for observed in ["matrix-arg", "matrix", "configured", "line", "17"] {
        assert!(stdout.contains(observed), "{stdout}");
    }
    assert_eq!(facts, &matrix["baseline"]["replay"]);
    for case in matrix["cases"].as_array().unwrap() {
        assert_eq!(case["facts"], case["replay"]);
        assert_eq!(case["publicationAssessment"]["assessed"], false);
    }
}

#[test]
fn aggregate_cli_consumes_case_and_report_limits_and_preserves_ordinary_results() {
    let fixture = Fixture::new(include_str!(
        "../../wizc/tests/fixtures/embedded/programs/coverage/fault_matrix_aggregate.wzi"
    ));
    let plain = fixture.run(&["test", "main.wzi", "--seed", "41", "--json"]);
    assert!(plain.status.success());
    for (flag, limit, reason, retained) in [
        ("--matrix-max-cases", "4", "caseLimit", 2),
        ("--matrix-report-bytes", "1", "reportBytes", 0),
    ] {
        let refused = fixture.run(&[
            "test",
            "main.wzi",
            "--fault-matrix",
            flag,
            limit,
            "--seed",
            "41",
            "--json",
        ]);
        assert!(!refused.status.success());
        assert!(refused.stderr.is_empty());
        let report = json(&refused);
        assert_eq!(report["schemaVersion"], 2);
        assert_eq!(report["results"], json(&plain));
        assert_eq!(report["matrices"].as_array().unwrap().len(), retained);
        assert_eq!(report["matrixRefusal"]["reason"], reason);
        assert!(report["matrixInterrupted"].is_null());
        if retained == 0 {
            assert_eq!(
                report["matrixRefusal"]["knownTargets"],
                serde_json::Value::Null
            );
            assert_eq!(report["matrixRefusal"]["pendingTests"], 2);
            assert_eq!(report["matrixUsage"]["reportBytes"], 0);
            assert_eq!(report["matrixUsage"]["ordinarySteps"], 0);
            assert_eq!(report["matrixUsage"]["admittedCases"], 0);
        } else {
            assert_eq!(report["matrices"][0]["matrix"]["complete"], true);
            assert_eq!(report["matrices"][1]["matrix"]["complete"], false);
            assert_eq!(report["matrixRefusal"]["knownTargets"], 8);
            assert_eq!(report["matrixRefusal"]["completedPairs"], 0);
            assert_eq!(report["matrixUsage"]["completedCases"], 4);
        }
        let human = fixture.run(&[
            "test",
            "main.wzi",
            "--fault-matrix",
            flag,
            limit,
            "--seed",
            "41",
        ]);
        assert!(!human.status.success());
        assert!(human.stderr.is_empty());
        let text = String::from_utf8(human.stdout).unwrap();
        assert!(text.contains("3 passed; 0 failed"));
        assert!(text.contains("fault matrix refused: matrix-aggregate-"));
        if retained == 0 {
            assert!(text.contains("remaining target coverage: unknown"));
        } else {
            assert!(text.contains("reachable targets: 8; completed pairs: 0; remaining: 8"));
        }
    }
}

#[test]
fn aggregate_cli_limits_are_required_and_validated_before_ordinary_publication() {
    let fixture = Fixture::new(include_str!(
        "../../wizc/tests/fixtures/embedded/programs/coverage/fault_occurrences.wzi"
    ));
    for (flag, limit) in [
        ("--matrix-max-cases", "4097"),
        ("--matrix-total-steps-per-phase", "0"),
        ("--matrix-total-steps-per-phase", "1000000001"),
        ("--matrix-report-bytes", "0"),
        ("--matrix-report-bytes", "268435457"),
    ] {
        let refused = fixture.run(&["test", "main.wzi", "--fault-matrix", flag, limit, "--json"]);
        assert!(!refused.status.success());
        assert!(String::from_utf8_lossy(&refused.stdout).contains("matrix-configuration"));
        assert!(!fixture.0.join("a").exists());
    }
    for flag in [
        "--matrix-max-cases",
        "--matrix-total-steps-per-phase",
        "--matrix-report-bytes",
    ] {
        let refused = fixture.run(&["test", "main.wzi", flag, "1"]);
        assert!(!refused.status.success());
        assert!(!fixture.0.join("a").exists());
    }
}

#[test]
fn aggregate_cli_work_refusal_preserves_ordinary_success_and_real_source_bound_failure() {
    let fixture = Fixture::new(include_str!(
        "../../wizc/tests/fixtures/embedded/programs/coverage/fault_matrix_aggregate.wzi"
    ));
    let output = fixture.run(&[
        "test",
        "main.wzi",
        "--filter",
        "pure success",
        "--fault-matrix",
        "--matrix-total-steps-per-phase",
        "1",
        "--seed",
        "41",
        "--json",
    ]);
    assert!(!output.status.success());
    assert!(output.stderr.is_empty());
    let report = json(&output);
    assert_eq!(report["schemaVersion"], 2);
    assert_eq!(report["results"].as_array().unwrap().len(), 1);
    assert_eq!(report["results"][0]["passed"], true);
    assert_eq!(report["results"][0]["output"], "");
    assert!(report["results"][0]["failure_detail"].is_null());
    assert!(report["matrices"].as_array().unwrap().is_empty());
    assert_eq!(report["matrixRefusal"]["reason"], "ordinarySteps");
    assert_eq!(report["matrixRefusal"]["phase"], "baseline");
    assert_eq!(
        report["matrixRefusal"]["options"]["aggregateStepsPerPhase"],
        1
    );
    assert!(report["matrixRefusal"]["knownTargets"].is_null());
    assert_eq!(report["matrixUsage"]["ordinarySteps"], 1);
    assert_eq!(report["matrixUsage"]["cleanupSteps"], 0);
    assert_eq!(
        report["matrixInterrupted"]["refusal"]["code"],
        "matrix-aggregate-ordinary-limit"
    );
    assert_eq!(
        report["matrixInterrupted"]["coverage"]["cleanupComplete"],
        true
    );
    assert_eq!(report["matrixInterrupted"]["failure"]["kind"], "panic");
    assert_eq!(
        report["matrixInterrupted"]["coverage"]["sources"][0]["path"],
        "main.wzi"
    );
    assert_eq!(report["matrixInterrupted"]["stdout"], "");
    assert_eq!(report["matrixInterrupted"]["stderr"], "");
    let human = fixture.run(&[
        "test",
        "main.wzi",
        "--filter",
        "pure success",
        "--fault-matrix",
        "--matrix-total-steps-per-phase",
        "1",
        "--seed",
        "41",
    ]);
    assert!(!human.status.success());
    assert!(human.stderr.is_empty());
    let text = String::from_utf8(human.stdout).unwrap();
    for expected in [
        "1 passed; 0 failed",
        "matrix-aggregate-ordinary-limit",
        "phase baseline",
        "remaining target coverage: unknown",
        "interrupted guest failure:",
        "main.wzi:",
        "publication: unassessed (incomplete facts)",
    ] {
        assert!(text.contains(expected), "{text}");
    }
}
