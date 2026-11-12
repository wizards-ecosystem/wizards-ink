use super::*;

use crate::runtime::{RuntimeDriver, ScriptedFault};

fn uncovered_fixture_reports() -> Vec<MatrixReport> {
    let source = include_str!(
        "../../../tests/fixtures/embedded/programs/coverage/uncovered_host_failures.wzi"
    );
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&checked, &units).unwrap();
    let world = SimulationWorld::default();
    (0..3)
        .map(|test| {
            let request = MatrixRequest {
                test,
                seed: 5,
                profile: ExecutionProfile::default(),
                world: &world,
                options: MatrixOptions::default(),
                allowance: &crate::authority::Allowance::default(),
                assess_publication: None,
            };
            run(&program, &checked, &units, request)
                .unwrap()
                .report
                .unwrap()
        })
        .collect()
}

#[test]
fn simulation_consumes_every_field_and_replays_host_results() {
    let world = SimulationWorld::from_json(
        r#"{
        "files":{"/a":"first"},"directories":["/"],"stdin":["line"],
        "env":{"MODE":"test"},"args":["argument"],"nowMs":17
    }"#,
    )
    .unwrap();
    let mut driver = world.driver(29, ExecutionProfile::default());
    assert_eq!(driver.fs_read_text(&"/a".into()).unwrap(), "first");
    assert_eq!(driver.fs_list_dir(&"/".into()).unwrap(), ["a"]);
    assert_eq!(driver.read_line().unwrap().as_deref(), Some("line"));
    assert_eq!(driver.env_var("MODE").as_deref(), Some("test"));
    assert_eq!(driver.args(), ["argument"]);
    assert_eq!(driver.now_ms(), 17);
    let recording = driver.recording();
    let mut replay = world.replay(recording);
    replay.fs_read_text(&"/a".into()).unwrap();
    replay.fs_list_dir(&"/".into()).unwrap();
    replay.read_line().unwrap();
    replay.env_var("MODE");
    replay.args();
    replay.now_ms();
    replay.finish();
    assert_eq!(replay.divergence(), None);
    assert_eq!(driver.host_occurrences(), replay.host_occurrences());
}

#[test]
fn matrix_reports_text_files_and_refuses_a_binary_one() {
    let world = SimulationWorld::from_json(r#"{"files":{"/a":"first"}}"#).unwrap();
    let mut driver = world.driver(29, ExecutionProfile::default());
    assert_eq!(driver.fs_read_bytes(&"/a".into()).unwrap(), b"first");
    driver.fs_write_bytes(&"/b".into(), &[0xff]).unwrap();
    assert_eq!(
        bounds::file_texts(&driver.files),
        Err(AggregateReason::BinaryFile)
    );
    driver
        .fs_write_bytes(&"/b".into(), "caf\u{e9}".as_bytes())
        .unwrap();
    let texts = bounds::file_texts(&driver.files).unwrap();
    assert_eq!(texts["/a"], "first");
    assert_eq!(texts["/b"], "caf\u{e9}");
    assert_eq!(AggregateReason::BinaryFile.code(), "matrix-binary-file");
}

#[test]
fn invalid_worlds_and_unknown_fields_are_refused() {
    for text in [
        r#"{"seed":1}"#,
        r#"{"files":{"/a":"one","/a":"two"}}"#,
        r#"{"directories":["/a","/a"]}"#,
        r#"{"env":{"MODE":"one","MODE":"two"}}"#,
        r#"{"files":{"a\\b":"one","a/b":"two"}}"#,
        r#"{"files":{"/a":"one"},"directories":["/a"]}"#,
        r#"{"files":{"/a":"one","/a/b":"two"}}"#,
        r#"{"files":{"/":"one"}}"#,
        r#"{"files":{"/":"one","/a":"two"}}"#,
        r#"{"directories":["/a","/a/"]}"#,
        r#"{"files":{"../a":"one"}}"#,
        r#"{"env":{"A=B":"bad"}}"#,
    ] {
        assert!(SimulationWorld::from_json(text).is_err(), "{text}");
    }
}

#[test]
fn fault_occurrences_are_structured_and_worlds_are_fresh() {
    let world = SimulationWorld::default();
    let mut baseline = world.driver(1, ExecutionProfile::default());
    baseline.fs_write_text(&"/a".into(), "one").unwrap();
    baseline.fs_write_text(&"/a".into(), "one").unwrap();
    assert_eq!(baseline.host_occurrences()[1].occurrence, 2);
    let target = &baseline.host_occurrences()[1];
    let mut injected = world.driver(1, ExecutionProfile::default());
    injected.script_fault(ScriptedFault::new(
        &target.operation,
        2,
        std::io::ErrorKind::PermissionDenied,
        "injected",
    ));
    injected.fs_write_text(&"/a".into(), "one").unwrap();
    assert!(injected.fs_write_text(&"/a".into(), "one").is_err());
    assert_eq!(injected.applied_faults(), 1);
    assert!(injected.host_occurrences()[1].injected);
    assert_eq!(injected.files["/a"], b"one");
    assert!(
        world
            .driver(1, ExecutionProfile::default())
            .files
            .is_empty()
    );
}

#[test]
fn matrix_step_limits_are_validated() {
    assert!(MatrixOptions::default().validate().is_ok());
    assert!(
        MatrixOptions {
            steps_per_phase: 0,
            ..Default::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        MatrixOptions {
            steps_per_phase: MatrixOptions::MAX_SUPPORTED_STEPS + 1,
            ..Default::default()
        }
        .validate()
        .is_err()
    );
}

#[test]
fn exact_fault_targets_preserve_broad_selectors_and_bind_typed_occurrences() {
    let world = SimulationWorld::default();
    let mut baseline = world.driver(1, ExecutionProfile::default());
    for text in ["one:longer", "one", "one"] {
        baseline.fs_write_text(&"/a".into(), text).unwrap();
    }
    let target = &baseline.host_occurrences()[2];
    assert_eq!(target.occurrence, 2);
    let mut exact = world.driver(1, ExecutionProfile::default());
    exact.script_fault(
        ScriptedFault::at_host_occurrence(target, std::io::ErrorKind::PermissionDenied, "exact")
            .unwrap(),
    );
    exact.fs_write_text(&"/a".into(), "one:longer").unwrap();
    exact.fs_write_text(&"/a".into(), "one").unwrap();
    assert!(exact.fs_write_text(&"/a".into(), "one").is_err());
    assert_eq!(exact.applied_faults(), 1);
    assert_eq!(exact.host_occurrences()[2].request, target.request);
    assert_eq!(exact.files["/a"], b"one");

    let mut broad = world.driver(1, ExecutionProfile::default());
    broad.script_fault(ScriptedFault::new(
        "fs.write:\"/a\"",
        2,
        std::io::ErrorKind::PermissionDenied,
        "broad",
    ));
    broad.fs_write_text(&"/a".into(), "one:longer").unwrap();
    assert!(broad.fs_write_text(&"/a".into(), "one").is_err());
    assert_eq!(broad.applied_faults(), 1);

    let mut invalid = target.clone();
    invalid.occurrence = 0;
    assert!(ScriptedFault::at_host_occurrence(&invalid, std::io::ErrorKind::Other, "bad").is_err());
    invalid.occurrence = target.occurrence;
    invalid.operation = "fs.write".to_string();
    assert!(ScriptedFault::at_host_occurrence(&invalid, std::io::ErrorKind::Other, "bad").is_err());
}

#[test]
fn simulated_root_and_declared_directories_have_consistent_file_boundaries() {
    let world = SimulationWorld::from_json(r#"{"directories":["/work"]}"#).unwrap();
    let mut driver = world.driver(1, ExecutionProfile::default());
    for path in ["/", "/work/"] {
        assert!(driver.fs_exists(&path.into()));
        assert_eq!(
            driver.fs_list_dir(&path.into()).unwrap(),
            if path == "/" { vec!["work"] } else { vec![] }
        );
        assert_eq!(
            driver.fs_read_text(&path.into()).unwrap_err().kind(),
            std::io::ErrorKind::IsADirectory
        );
        assert_eq!(
            driver
                .fs_write_text(&path.into(), "invalid")
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::IsADirectory
        );
    }
    assert!(driver.files.is_empty());
    driver.fs_write_text(&"/work/a".into(), "valid").unwrap();
    assert_eq!(driver.fs_read_text(&"/work/a".into()).unwrap(), "valid");
    assert!(driver.fs_exists(&"/work/a".into()));
    assert_eq!(driver.fs_list_dir(&"/work".into()).unwrap(), ["a"]);
}

#[test]
fn inferred_directories_and_missing_parents_match_host_boundaries() {
    let world = SimulationWorld::from_json(r#"{"files":{"/work/nested/a":"value"}}"#).unwrap();
    let mut driver = world.driver(1, ExecutionProfile::default());
    for (path, names) in [
        ("/", vec!["work"]),
        ("/work", vec!["nested"]),
        ("/work/nested", vec!["a"]),
    ] {
        assert!(driver.fs_exists(&path.into()));
        assert_eq!(driver.fs_list_dir(&path.into()).unwrap(), names);
        assert_eq!(
            driver.fs_read_text(&path.into()).unwrap_err().kind(),
            std::io::ErrorKind::IsADirectory
        );
        assert_eq!(
            driver
                .fs_write_text(&path.into(), "bad")
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::IsADirectory
        );
    }
    assert_eq!(
        driver
            .fs_write_text(&"/work/nested/a/child".into(), "bad")
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::NotADirectory
    );
    assert_eq!(
        driver
            .fs_list_dir(&"/work/nested/a".into())
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::NotADirectory
    );
    assert_eq!(
        driver
            .fs_write_text(&"/missing/child".into(), "bad")
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::NotFound
    );
    assert!(!driver.fs_exists(&"/missing".into()));
    driver.fs_write_text(&"/work/new".into(), "valid").unwrap();
    driver.fs_write_text(&"relative".into(), "valid").unwrap();
    assert_eq!(
        driver.fs_list_dir(&"/work".into()).unwrap(),
        ["nested", "new"]
    );
    assert_eq!(driver.files["/work/nested/a"], b"value");
}

fn sleep(driver: &mut SimulationDriver, ms: u64) {
    driver.submit(crate::runtime::host::HostOp::Sleep { ms });
    assert_eq!(driver.complete(true).len(), 1);
}

#[test]
fn injection_snapshots_capture_mutable_stdin_and_clock_before_the_failure() {
    let world =
        SimulationWorld::from_json(r#"{"stdin":["first","remaining"],"nowMs":17}"#).unwrap();
    let mut driver = world.driver(1, ExecutionProfile::default());
    driver.read_line().unwrap();
    sleep(&mut driver, 5);
    driver.script_fault(ScriptedFault::new(
        "stdin.read_line",
        1,
        std::io::ErrorKind::Other,
        "injected",
    ));
    assert!(driver.read_line().is_err());
    assert_eq!(driver.fault_stdin().unwrap(), ["remaining"]);
    assert_eq!(driver.fault_now_ms(), Some(22));
    sleep(&mut driver, 3);
    assert_eq!(driver.read_line().unwrap().as_deref(), Some("remaining"));
    assert_eq!(driver.now_ms, 25);
    assert!(driver.stdin.is_empty());
}

#[test]
fn aggregate_options_refuse_unsupported_limits_without_clamping() {
    assert_eq!(MatrixOptions::default().max_fault_cases, 256);
    assert_eq!(
        MatrixOptions::default().aggregate_steps_per_phase,
        64_000_000
    );
    assert_eq!(MatrixOptions::default().max_report_bytes, 67_108_864);
    for options in [
        MatrixOptions {
            max_fault_cases: 4_097,
            ..Default::default()
        },
        MatrixOptions {
            aggregate_steps_per_phase: 0,
            ..Default::default()
        },
        MatrixOptions {
            aggregate_steps_per_phase: 1_000_000_001,
            ..Default::default()
        },
        MatrixOptions {
            max_report_bytes: 0,
            ..Default::default()
        },
        MatrixOptions {
            max_report_bytes: 268_435_457,
            ..Default::default()
        },
    ] {
        assert!(options.validate().is_err());
    }
    assert!(
        MatrixOptions {
            max_fault_cases: 0,
            max_report_bytes: 1,
            aggregate_steps_per_phase: 1,
            ..Default::default()
        }
        .validate()
        .is_ok()
    );
}

#[test]
fn logical_payload_admission_and_real_reservation_failure_have_separate_outcomes() {
    let mut ledger = bounds::Ledger::new(MatrixOptions {
        max_report_bytes: 100,
        max_fault_cases: 2,
        ..Default::default()
    })
    .unwrap();
    ledger.admit(100).unwrap();
    assert_eq!(ledger.admit(1), Err(AggregateReason::ReportBytes));
    assert_eq!(ledger.admit(usize::MAX), Err(AggregateReason::ReportBytes));
    assert_eq!(ledger.usage.report_bytes, 100);
    ledger.release(100);
    assert_eq!(ledger.usage.report_bytes, 0);
    assert_eq!(ledger.usage.peak_report_bytes, 100);
    ledger.case().unwrap();
    ledger.case().unwrap();
    assert_eq!(ledger.case(), Err(AggregateReason::CaseLimit));
    assert_eq!(ledger.usage.admitted_cases, 2);
    let mut retained = vec![7u8];
    assert_eq!(
        bounds::reserve(&mut retained, usize::MAX),
        Err(AggregateReason::ReportAllocation)
    );
    assert_eq!(retained, [7]);
    bounds::reserve(&mut retained, 3).unwrap();
    retained.extend([8, 9, 10]);
    assert_eq!(retained, [7, 8, 9, 10]);
}

#[test]
fn world_owner_inventory_includes_every_nested_key_value_and_collection_element() {
    use std::mem::size_of;
    let world = SimulationWorld::from_json(r#"{"files":{"/a":"first","/nested/b":"second"},"directories":["/empty"],"stdin":["line","remaining"],"env":{"MODE":"test"},"args":["argument"],"nowMs":17}"#).unwrap();
    let expected = size_of::<SimulationWorld>()
        + 3 * size_of::<(String, String)>()
        + 4 * size_of::<String>()
        + "/a".len()
        + "first".len()
        + "/nested/b".len()
        + "second".len()
        + "/empty".len()
        + "line".len()
        + "remaining".len()
        + "MODE".len()
        + "test".len()
        + "argument".len();
    assert_eq!(bounds::owned(&world).unwrap(), expected);
    let mut exact = bounds::Ledger::new(MatrixOptions {
        max_report_bytes: expected,
        ..Default::default()
    })
    .unwrap();
    exact.admit(expected).unwrap();
    let mut one_under = bounds::Ledger::new(MatrixOptions {
        max_report_bytes: expected - 1,
        ..Default::default()
    })
    .unwrap();
    assert_eq!(one_under.admit(expected), Err(AggregateReason::ReportBytes));
    assert_eq!(one_under.usage.report_bytes, 0);
}

#[test]
fn retained_world_copy_is_fallible_and_preserves_normalization_and_duplicate_diagnostics() {
    let world = SimulationWorld {
        files: [("work\\input".to_string(), "data".to_string())].into(),
        directories: ["empty/".to_string()].into(),
        stdin: vec!["line".to_string(), "remaining".to_string()],
        env: [("MODE".to_string(), "test".to_string())].into(),
        args: vec!["argument".to_string()],
        now_ms: 17,
        ..SimulationWorld::default()
    };
    let copy = copy_world(&world).unwrap();
    assert_eq!(copy, world);
    let normalized = copy.validate().unwrap();
    assert_eq!(
        normalized.files,
        [("work/input".to_string(), "data".to_string())].into()
    );
    assert_eq!(normalized.directories, ["empty".to_string()].into());
    assert_eq!(normalized.stdin, world.stdin);
    assert_eq!(normalized.env, world.env);
    assert_eq!(normalized.args, world.args);
    assert_eq!(normalized.now_ms, 17);
    assert_eq!(normalized_path("/".to_string()).unwrap(), "/");
    for (raw, expected) in [
        ("", "simulated paths must be nonempty and contain no NUL"),
        ("a//b", "simulated path `a//b` is not canonical"),
        ("a\\..\\b", "simulated path `a/../b` is not canonical"),
    ] {
        assert_eq!(
            normalized_path(raw.to_string()).unwrap_err().message(),
            expected
        );
    }
    let duplicate = SimulationWorld {
        files: [
            ("a/b".to_string(), "one".to_string()),
            ("a\\b".to_string(), "two".to_string()),
        ]
        .into(),
        ..Default::default()
    };
    assert_eq!(
        copy_world(&duplicate).unwrap().validate().unwrap_err(),
        "duplicate simulated file path `a/b`"
    );
    let duplicate = SimulationWorld {
        directories: ["a/b".to_string(), "a\\b".to_string()].into(),
        ..Default::default()
    };
    assert_eq!(
        copy_world(&duplicate).unwrap().validate().unwrap_err(),
        "duplicate simulated directory path `a/b`"
    );
}

#[test]
fn borrowed_world_validation_preserves_canonical_identity_and_rejection_order() {
    let world = SimulationWorld {
        files: [("work\\input/".to_string(), "data".repeat(1024))].into(),
        directories: ["empty\\".to_string(), "/".to_string()].into(),
        stdin: vec!["line".to_string()],
        env: [("MODE".to_string(), "test".to_string())].into(),
        args: vec!["argument".to_string()],
        now_ms: 17,
        ..SimulationWorld::default()
    };
    let before = world.clone();
    let contents = world.files.values().next().unwrap().as_ptr();
    world.validate_borrowed().unwrap();
    assert_eq!(world, before);
    assert_eq!(world.files.values().next().unwrap().as_ptr(), contents);
    let normalized = world.validate().unwrap();
    assert_eq!(normalized.files.keys().next().unwrap(), "work/input");
    assert_eq!(
        normalized.directories,
        ["/".to_string(), "empty".to_string()].into()
    );
    let files = |paths: &[&str]| SimulationWorld {
        files: paths
            .iter()
            .map(|path| (path.to_string(), "data".to_string()))
            .collect(),
        ..Default::default()
    };
    for (world, expected) in [
        (files(&["/"]), "simulated root `/` is a directory"),
        (
            files(&["a/b", "a\\b", "z//bad"]),
            "duplicate simulated file path `a/b`",
        ),
        (
            files(&["a\\..\\b"]),
            "simulated path `a/../b` is not canonical",
        ),
        (
            files(&[""]),
            "simulated paths must be nonempty and contain no NUL",
        ),
        (
            files(&["a\0b"]),
            "simulated paths must be nonempty and contain no NUL",
        ),
        (
            files(&["a/b", "a\\b/child"]),
            "simulated file `a/b` contains another path",
        ),
        (
            SimulationWorld {
                directories: ["a/b".to_string(), "a\\b/".to_string()].into(),
                ..Default::default()
            },
            "duplicate simulated directory path `a/b`",
        ),
        (
            SimulationWorld {
                files: files(&["a/c", "a\\b", "a\\b/child"]).files,
                directories: ["a/c".to_string()].into(),
                ..Default::default()
            },
            "simulated file `a/b` contains another path",
        ),
        (
            SimulationWorld {
                files: files(&["a/b"]).files,
                directories: ["a\\b/".to_string()].into(),
                ..Default::default()
            },
            "simulated path `a/b` is both a file and a directory",
        ),
        (
            SimulationWorld {
                env: [("A=B".to_string(), "bad".to_string())].into(),
                ..Default::default()
            },
            "simulated arguments or environment contain an invalid entry",
        ),
        (
            SimulationWorld {
                args: vec!["a\0b".to_string()],
                ..Default::default()
            },
            "simulated arguments or environment contain an invalid entry",
        ),
    ] {
        assert_eq!(world.validate_borrowed().unwrap_err(), expected);
        assert_eq!(world.validate().unwrap_err(), expected);
    }
    for (path, expected) in [
        ("é\\文/", "é/文"),
        ("relative", "relative"),
        ("/", "/"),
        ("\\", "/"),
    ] {
        let world = SimulationWorld {
            directories: [path.to_string()].into(),
            ..Default::default()
        };
        world.validate_borrowed().unwrap();
        assert_eq!(
            world.validate().unwrap().directories,
            [expected.to_string()].into()
        );
    }
}

#[test]
fn an_injected_failure_the_test_cannot_distinguish_is_uncovered() {
    let reports = uncovered_fixture_reports();
    let flags: Vec<Vec<bool>> = reports
        .iter()
        .map(|report| report.cases.iter().map(|case| case.uncovered).collect())
        .collect();
    assert_eq!(flags, [vec![true], vec![false], vec![false]]);
    assert!(!reports[0].baseline.uncovered);
    assert_eq!(reports[1].cases[0].facts.stdout, "write failed\n");
    assert!(reports[2].cases[0].facts.failure.is_some());
    let mut incomplete = reports[0].cases[0].clone();
    incomplete.execution_replay_complete = false;
    assert!(!uncovered(&reports[0].baseline.facts, &incomplete));
}

#[test]
fn a_divergent_replay_makes_the_case_incomplete_and_names_the_divergence() {
    let reports = uncovered_fixture_reports();
    let case = &reports[0].cases[0];
    let target = case.target.as_ref();
    assert!(case.complete);
    assert_eq!(replay_divergence(None, &case.facts, &case.replay), None);
    assert!(execution_replay_complete(
        target,
        &case.facts,
        &case.replay,
        false
    ));
    assert_eq!(
        replay_divergence(Some("host result 1 differs"), &case.facts, &case.replay),
        Some("host result 1 differs")
    );
    let mut changed = case.replay.clone();
    changed.stdout.push_str("only on replay\n");
    let divergence = replay_divergence(None, &case.facts, &changed);
    assert_eq!(
        divergence,
        Some("matrix facts differ on independent replay")
    );
    assert!(!execution_replay_complete(
        target,
        &case.facts,
        &changed,
        divergence.is_some()
    ));
    let reasons = case_reasons(target, &case.facts, &changed, divergence.is_some(), false);
    assert_eq!(
        reasons.iter().flatten().copied().collect::<Vec<_>>(),
        ["replay-divergence"]
    );
}

#[test]
fn links_and_roots_are_validated_and_reach_the_driver() {
    let world = SimulationWorld::from_json(
        r#"{"directories":["/work"],"files":{"/work/a":"x"},"links":{"/work/l":"a"},"roots":["/work"]}"#,
    )
    .unwrap();
    let driver = world.driver(1, crate::execution::ExecutionProfile::default());
    assert_eq!(driver.links["/work/l"], "a");
    assert!(driver.roots.contains("/work"));
    for text in [
        r#"{"roots":["/missing"]}"#,
        r#"{"files":{"/a":"x"},"links":{"/a":"b"}}"#,
        r#"{"links":{"/l":""}}"#,
        r#"{"links":{"/l":"a","/l":"b"}}"#,
        r#"{"roots":["/a","/a"]}"#,
    ] {
        assert!(SimulationWorld::from_json(text).is_err(), "{text}");
    }
}
