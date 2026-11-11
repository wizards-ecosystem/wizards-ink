use super::*;

/// A full queue of at least `len` tasks whose ring buffer wraps, so not one contiguous slice.
fn wrapped_queue(len: usize) -> VecDeque<usize> {
    let mut queue = VecDeque::with_capacity(len);
    queue.extend(0..queue.capacity());
    queue.rotate_left(queue.len() / 2);
    assert!(!queue.as_slices().1.is_empty());
    queue
}

#[test]
fn fifo_scheduling_cost_is_independent_of_the_queue_length() {
    let decide = |queue: &VecDeque<usize>| {
        let mut driver = SimulationDriver::new(7);
        driver.strategy = ScheduleStrategy::Fifo;
        // No cost meter reaches the driver; copying the long queue per decision takes seconds.
        let started = std::time::Instant::now();
        for event in 0..2_000 {
            assert_eq!(driver.choose_queued_task(queue, event), 0);
        }
        let elapsed = started.elapsed();
        assert_eq!(driver.decisions(), vec![queue[0]; 2_000]);
        assert_eq!(driver.effect_trace().len(), 2_000);
        elapsed
    };
    let short = decide(&wrapped_queue(16));
    let long = decide(&wrapped_queue(1_000_000));
    assert!(
        long <= short * 4 + std::time::Duration::from_millis(100),
        "a FIFO decision over 1,000,000 queued tasks took {long:?} for 2,000 decisions, \
             over 16 took {short:?}"
    );
}

#[test]
fn a_queued_choice_equals_the_choice_over_the_same_tasks() {
    for strategy in [ScheduleStrategy::Fifo, ScheduleStrategy::Seeded] {
        for seed in [1, 2, 3, 99] {
            let queue = wrapped_queue(40);
            let tasks: Vec<_> = queue.iter().copied().collect();
            let mut queued = SimulationDriver::new(seed);
            let mut listed = SimulationDriver::new(seed);
            queued.strategy = strategy.clone();
            listed.strategy = strategy.clone();
            for event in 0..200 {
                assert_eq!(
                    queued.choose_queued_task(&queue, event),
                    listed.choose_task(&tasks, event)
                );
            }
            assert_eq!(queued.decisions(), listed.decisions());
            assert_eq!(queued.effect_trace(), listed.effect_trace());
        }
    }
}

// Apple's filesystems reject names that are not valid UTF-8, so the entry cannot exist there.
#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn production_directory_listing_rejects_a_non_unicode_name() {
    use std::os::unix::ffi::OsStringExt;

    let root = std::env::temp_dir().join(format!(
        "wizzy-invalid-directory-entry-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::create_dir(&root).expect("temporary directory");
    let invalid = std::ffi::OsString::from_vec(vec![b'n', b'a', b'm', b'e', 0xff]);
    std::fs::write(root.join(invalid), []).expect("non-Unicode directory entry");

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = ProductionDriver::new(Vec::new(), 0, &mut stdout, &mut stderr);
    let error = driver
        .fs_list_dir(&root.to_str().expect("Unicode temporary path").into())
        .expect_err("the guest cannot represent the entry name");
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert!(
        driver.effect_trace()[0]
            .operation
            .as_str()
            .contains("Unsupported")
    );
    drop(driver);

    std::fs::remove_dir_all(root).expect("remove temporary directory");
}

#[cfg(windows)]
#[test]
fn a_non_unicode_windows_directory_name_is_rejected() {
    use std::os::windows::ffi::OsStringExt;

    let name = std::ffi::OsString::from_wide(&[0xd800]);
    let error = directory_entry_name(name).expect_err("an unpaired surrogate is not Unicode");
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
}

#[test]
fn simulated_directories_are_immediate_and_sorted() {
    let mut driver = SimulationDriver::new(1);
    driver
        .directories
        .extend(["/work".to_string(), "/work/nested".to_string()]);
    driver.files.extend([
        ("/work/zeta".to_string(), Vec::new()),
        ("/work/alpha".to_string(), Vec::new()),
        ("/work/nested/hidden".to_string(), Vec::new()),
    ]);
    assert_eq!(
        driver.fs_list_dir(&"\\work\\".into()).expect("directory"),
        ["alpha", "nested", "zeta"]
    );
}

#[test]
fn production_writes_do_not_create_missing_parent_directories() {
    let root = std::env::temp_dir().join(format!("wizzy-parent-{}", std::process::id()));
    let missing = root.join("missing").join("child");
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = ProductionDriver::new(Vec::new(), 1, &mut stdout, &mut stderr);
    let result = driver.fs_write_text(&missing.to_str().unwrap().into(), "bad");
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::NotFound);
    assert!(!root.exists());
}

#[test]
fn a_scripted_fault_fires_once_at_its_exact_occurrence() {
    let mut driver = SimulationDriver::new(1);
    driver.script_fault(ScriptedFault::new(
        "fs.write",
        2,
        io::ErrorKind::PermissionDenied,
        "disk is read-only",
    ));
    driver
        .fs_write_text(&"/first".into(), "one")
        .expect("first write");
    let error = driver
        .fs_write_text(&"/second".into(), "two")
        .expect_err("scripted failure");
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert!(!driver.files.contains_key("/second"));
    driver
        .fs_write_text(&"/second".into(), "three")
        .expect("the one-shot fault retired");
    assert_eq!(driver.files["/second"], b"three");
}

#[test]
fn replay_checks_effect_results_and_finishes_the_whole_recording() {
    let mut recorded = SimulationDriver::new(42);
    recorded.args = vec!["app".to_string()];
    recorded.env.insert("MODE".to_string(), "test".to_string());
    recorded
        .files
        .insert("/input".to_string(), b"hello".to_vec());
    let _ = recorded.args();
    let _ = recorded.env_var("MODE");
    let _ = recorded.fs_read_text(&"/input".into());
    let _ = recorded.entropy();
    let _ = recorded.choose_task(&[2, 7], 0);
    recorded.finish();
    let recording = recorded.recording();

    let mut replay = SimulationDriver::replay(recording.clone());
    replay.args = vec!["app".to_string()];
    replay.env.insert("MODE".to_string(), "test".to_string());
    replay.files.insert("/input".to_string(), b"hello".to_vec());
    let _ = replay.args();
    let _ = replay.env_var("MODE");
    let _ = replay.fs_read_text(&"/input".into());
    let _ = replay.entropy();
    let _ = replay.choose_task(&[2, 7], 0);
    replay.finish();
    assert_eq!(replay.divergence(), None);

    let mut changed = SimulationDriver::replay(recording);
    changed.args = vec!["app".to_string()];
    changed
        .env
        .insert("MODE".to_string(), "changed".to_string());
    changed
        .files
        .insert("/input".to_string(), b"hello".to_vec());
    let _ = changed.args();
    let _ = changed.env_var("MODE");
    assert!(
        changed
            .divergence()
            .is_some_and(|message| message.contains("event 1"))
    );
}

#[test]
fn default_simulation_profile_preserves_seeded_events_and_recording_identity() {
    let mut default = SimulationDriver::new(42);
    let mut explicit = SimulationDriver::with_profile(42, ExecutionProfile::default());
    assert_eq!(default.profile().max_call_depth(), 65_536);
    assert_eq!(default.recording().profile(), ExecutionProfile::default());
    assert_eq!(default.entropy(), explicit.entropy());
    assert_eq!(
        default.choose_task(&[2, 7], 0),
        explicit.choose_task(&[2, 7], 0)
    );
    assert_eq!(default.recording(), explicit.recording());
}

#[test]
fn an_observed_recording_cannot_be_restamped_by_execution_admission() {
    let profile = crate::execution::ExecutionOptions { max_call_depth: 2 }
        .validate()
        .unwrap();
    let changed = crate::execution::ExecutionOptions { max_call_depth: 1 }
        .validate()
        .unwrap();
    let mut recorded = SimulationDriver::with_profile(7, profile);
    recorded.stdout("before").unwrap();
    let before = recorded.recording();
    assert_eq!(before.profile(), profile);
    assert_eq!(
        recorded.begin_execution(changed),
        Err(ConfigurationError::DriverCallDepth {
            configured: 2,
            requested: 1,
        })
    );
    assert_eq!(recorded.recording(), before);
    assert_eq!(recorded.stdout, "before");

    let mut replay = SimulationDriver::replay(before.clone());
    assert_eq!(replay.profile(), profile);
    assert_eq!(
        replay.begin_execution(changed),
        Err(ConfigurationError::ReplayCallDepth {
            recorded: 2,
            requested: 1,
        })
    );
    replay.finish();
    assert!(replay.effect_trace().is_empty());
    assert!(replay.decisions().is_empty());
    assert!(replay.stdout.is_empty());
    assert_eq!(replay.divergence(), None);
    assert_eq!(replay.recording().profile(), profile);

    replay.begin_execution(profile).unwrap();
    replay.stdout("before").unwrap();
    replay.finish();
    assert_eq!(replay.divergence(), None);
    assert_eq!(replay.recording(), before);
}

#[test]
fn an_admitted_replay_still_requires_every_recorded_event() {
    let profile = crate::execution::ExecutionOptions { max_call_depth: 1 }
        .validate()
        .unwrap();
    let mut recorded = SimulationDriver::with_profile(9, profile);
    recorded.stdout("one").unwrap();
    recorded.stdout("two").unwrap();
    let mut replay = SimulationDriver::replay(recorded.recording());
    assert!(replay.begin_execution(ExecutionProfile::default()).is_err());
    replay.finish();
    assert_eq!(replay.divergence(), None);
    replay.begin_execution(profile).unwrap();
    replay.stdout("one").unwrap();
    replay.finish();
    assert!(
        replay
            .divergence()
            .is_some_and(|message| message.contains("event 1"))
    );
}

#[test]
fn scheduling_never_changes_the_guest_entropy_stream() {
    let mut quiet = SimulationDriver::new(99);
    let mut scheduled = SimulationDriver::new(99);
    for event in 0..20 {
        let _ = scheduled.choose_task(&[1, 2, 3], event);
    }
    assert_eq!(quiet.entropy(), scheduled.entropy());
    assert_eq!(quiet.entropy(), scheduled.entropy());
}

#[test]
fn ending_before_the_recording_reports_the_first_missing_event() {
    let mut recorded = SimulationDriver::new(7);
    let _ = recorded.env_var("ONE");
    let _ = recorded.env_var("TWO");
    let mut replay = SimulationDriver::replay(recorded.recording());
    let _ = replay.env_var("ONE");
    replay.finish();
    assert!(
        replay
            .divergence()
            .is_some_and(|message| message.contains("event 1"))
    );
}

#[test]
fn every_write_request_traces_its_length_and_never_its_content() {
    let root = std::env::temp_dir().join(format!("wizzy-write-trace-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let (text, bytes) = (root.join("t").to_str().unwrap().to_string(), root.join("b"));
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut production = ProductionDriver::new(Vec::new(), 1, &mut stdout, &mut stderr);
    production
        .fs_write_text(&text.as_str().into(), "S3CRET")
        .unwrap();
    production
        .fs_write_bytes(&bytes.to_str().unwrap().into(), b"S3CRET")
        .unwrap();
    let mut simulated = SimulationDriver::new(1);
    simulated.fs_write_text(&"/t".into(), "S3CRET").unwrap();
    simulated.fs_write_bytes(&"/b".into(), b"S3CRET").unwrap();
    for trace in [production.effect_trace(), simulated.effect_trace()] {
        let operations: Vec<_> = trace.iter().map(|event| event.operation.as_str()).collect();
        assert!(
            operations
                .iter()
                .all(|operation| operation.contains("6 bytes=>Ok"))
        );
        assert!(
            operations
                .iter()
                .all(|operation| { !operation.contains("S3CRET") && !operation.contains("53 33") })
        );
    }
    let _ = std::fs::remove_dir_all(root);
}
