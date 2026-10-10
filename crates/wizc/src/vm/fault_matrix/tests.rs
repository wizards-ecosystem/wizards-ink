use super::*;
use crate::runtime::{RuntimeDriver, ScriptedFault};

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
    assert_eq!(driver.fs_read_text("/a").unwrap(), "first");
    assert_eq!(driver.fs_list_dir("/").unwrap(), ["a"]);
    assert_eq!(driver.read_line().unwrap().as_deref(), Some("line"));
    assert_eq!(driver.env_var("MODE").as_deref(), Some("test"));
    assert_eq!(driver.args(), ["argument"]);
    assert_eq!(driver.now_ms(), 17);
    let recording = driver.recording();
    let mut replay = world.replay(recording);
    replay.fs_read_text("/a").unwrap();
    replay.fs_list_dir("/").unwrap();
    replay.read_line().unwrap();
    replay.env_var("MODE");
    replay.args();
    replay.now_ms();
    replay.finish();
    assert_eq!(replay.divergence(), None);
    assert_eq!(driver.host_occurrences(), replay.host_occurrences());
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
    baseline.fs_write_text("/a", "one").unwrap();
    baseline.fs_write_text("/a", "one").unwrap();
    assert_eq!(baseline.host_occurrences()[1].occurrence, 2);
    let target = &baseline.host_occurrences()[1];
    let mut injected = world.driver(1, ExecutionProfile::default());
    injected.script_fault(ScriptedFault::new(
        &target.operation,
        2,
        std::io::ErrorKind::PermissionDenied,
        "injected",
    ));
    injected.fs_write_text("/a", "one").unwrap();
    assert!(injected.fs_write_text("/a", "one").is_err());
    assert_eq!(injected.applied_faults(), 1);
    assert!(injected.host_occurrences()[1].injected);
    assert_eq!(injected.files["/a"], "one");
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
    assert!(MatrixOptions { steps_per_phase: 0 }.validate().is_err());
    assert!(
        MatrixOptions {
            steps_per_phase: MatrixOptions::MAX_SUPPORTED_STEPS + 1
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
        baseline.fs_write_text("/a", text).unwrap();
    }
    let target = &baseline.host_occurrences()[2];
    assert_eq!(target.occurrence, 2);
    let mut exact = world.driver(1, ExecutionProfile::default());
    exact.script_fault(
        ScriptedFault::at_host_occurrence(target, std::io::ErrorKind::PermissionDenied, "exact")
            .unwrap(),
    );
    exact.fs_write_text("/a", "one:longer").unwrap();
    exact.fs_write_text("/a", "one").unwrap();
    assert!(exact.fs_write_text("/a", "one").is_err());
    assert_eq!(exact.applied_faults(), 1);
    assert_eq!(exact.host_occurrences()[2].request, target.request);
    assert_eq!(exact.files["/a"], "one");

    let mut broad = world.driver(1, ExecutionProfile::default());
    broad.script_fault(ScriptedFault::new(
        "fs.write:\"/a\"",
        2,
        std::io::ErrorKind::PermissionDenied,
        "broad",
    ));
    broad.fs_write_text("/a", "one:longer").unwrap();
    assert!(broad.fs_write_text("/a", "one").is_err());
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
        assert!(driver.fs_exists(path));
        assert_eq!(
            driver.fs_list_dir(path).unwrap(),
            if path == "/" { vec!["work"] } else { vec![] }
        );
        assert_eq!(
            driver.fs_read_text(path).unwrap_err().kind(),
            std::io::ErrorKind::IsADirectory
        );
        assert_eq!(
            driver.fs_write_text(path, "invalid").unwrap_err().kind(),
            std::io::ErrorKind::IsADirectory
        );
    }
    assert!(driver.files.is_empty());
    driver.fs_write_text("/work/a", "valid").unwrap();
    assert_eq!(driver.fs_read_text("/work/a").unwrap(), "valid");
    assert!(driver.fs_exists("/work/a"));
    assert_eq!(driver.fs_list_dir("/work").unwrap(), ["a"]);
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
        assert!(driver.fs_exists(path));
        assert_eq!(driver.fs_list_dir(path).unwrap(), names);
        assert_eq!(
            driver.fs_read_text(path).unwrap_err().kind(),
            std::io::ErrorKind::IsADirectory
        );
        assert_eq!(
            driver.fs_write_text(path, "bad").unwrap_err().kind(),
            std::io::ErrorKind::IsADirectory
        );
    }
    assert_eq!(
        driver
            .fs_write_text("/work/nested/a/child", "bad")
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::NotADirectory
    );
    assert_eq!(
        driver.fs_list_dir("/work/nested/a").unwrap_err().kind(),
        std::io::ErrorKind::NotADirectory
    );
    assert_eq!(
        driver
            .fs_write_text("/missing/child", "bad")
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::NotFound
    );
    assert!(!driver.fs_exists("/missing"));
    driver.fs_write_text("/work/new", "valid").unwrap();
    driver.fs_write_text("relative", "valid").unwrap();
    assert_eq!(driver.fs_list_dir("/work").unwrap(), ["nested", "new"]);
    assert_eq!(driver.files["/work/nested/a"], "value");
}

#[test]
fn injection_snapshots_capture_mutable_stdin_and_clock_before_the_failure() {
    let world =
        SimulationWorld::from_json(r#"{"stdin":["first","remaining"],"nowMs":17}"#).unwrap();
    let mut driver = world.driver(1, ExecutionProfile::default());
    driver.read_line().unwrap();
    driver.sleep_ms(5);
    driver.script_fault(ScriptedFault::new(
        "stdin.read_line",
        1,
        std::io::ErrorKind::Other,
        "injected",
    ));
    assert!(driver.read_line().is_err());
    assert_eq!(driver.fault_stdin().unwrap(), ["remaining"]);
    assert_eq!(driver.fault_now_ms(), Some(22));
    driver.sleep_ms(3);
    assert_eq!(driver.read_line().unwrap().as_deref(), Some("remaining"));
    assert_eq!(driver.now_ms, 25);
    assert!(driver.stdin.is_empty());
}
