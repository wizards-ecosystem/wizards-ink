//! Runs that repeat: replay, seeds and simulated hosts.
//! [ADR-0030].

use wizc::authority::CheckedLaunch;
use wizc::interp::ModuleUnit;
use wizc::project::{self, ModuleData};
use wizexec::authority::Launch;
use wizexec::execution::{
    Budget, ConfigurationError, ExecutionOptions, ExecutionProfile, FailureCause, FailureSite,
    TaskKey,
};
use wizexec::runtime::{ScheduleStrategy, SimulationDriver};

fn analyzed(source: &str) -> Vec<ModuleData> {
    project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap()
}

fn units(modules: &[ModuleData]) -> Vec<ModuleUnit<'_>> {
    modules.iter().map(|module| module.unit()).collect()
}

fn run_with(source: &str, seed: u64) -> String {
    let source = source.to_string();
    std::thread::spawn(move || {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source).unwrap(),
        ])
        .unwrap();
        let syntax = modules[0].syntax_diagnostics();
        assert!(syntax.is_empty(), "{syntax:?}");
        let checked = project::check_modules(&modules, 0).unwrap();
        let found: Vec<String> = checked
            .module_tables()
            .iter()
            .flat_map(|tables| {
                tables
                    .diagnostics
                    .iter()
                    .map(|diagnostic| diagnostic.code.to_string())
            })
            .collect();
        assert!(found.is_empty(), "{found:?}");
        let units = units(&modules);
        let mut printed = Vec::new();
        wizc::vm::run_main(
            &checked,
            &units,
            vec!["main".to_string()],
            seed,
            &mut printed,
        )
        .expect("no panic");
        String::from_utf8(printed).expect("utf-8")
    })
    .join()
    .expect("no overflow")
}

#[test]
fn a_recorded_concurrent_run_replays_decisions_and_effects() {
    let source = include_str!(
        "fixtures/embedded/programs/determinism/a_recorded_concurrent_run_replays_decisions_and_effects-01.wzi"
    );
    let modules = analyzed(source);
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        !checked.has_errors(),
        "{:?}",
        checked.module_tables()[0].diagnostics
    );
    let units = units(&modules);

    let mut seeded = SimulationDriver::new(1234);
    let outcome = wizc::vm::run_main_with_driver(
        &checked,
        &units,
        &Launch::unflagged(&checked, &units).unwrap(),
        &mut seeded,
    );
    assert_eq!(outcome.code, 0);
    let recording = seeded.recording();
    assert_eq!(recording.profile(), ExecutionProfile::default());
    assert!(!recording.decisions.is_empty());

    let mut replay = SimulationDriver::replay(recording);
    let replayed = wizc::vm::run_main_with_driver(
        &checked,
        &units,
        &Launch::unflagged(&checked, &units).unwrap(),
        &mut replay,
    );
    assert_eq!(replayed.code, 0);
    assert_eq!(seeded.stdout, replay.stdout);
    assert_eq!(replay.divergence(), None);

    let shallower = ExecutionOptions {
        max_call_depth: ExecutionProfile::default().max_call_depth() - 1,
        ..ExecutionOptions::default()
    }
    .validate()
    .unwrap();
    let mut elsewhere = SimulationDriver::replay(seeded.recording());
    let refused = wizc::vm::run_main_with_profile(
        &checked,
        &units,
        &Launch::unflagged(&checked, &units).unwrap(),
        &mut elsewhere,
        shallower,
    );
    assert!(
        matches!(
            refused.configuration_error,
            Some(ConfigurationError::ReplayCallDepth { .. })
        ),
        "{:?}",
        refused.failure
    );
    assert!(elsewhere.stdout.is_empty() && elsewhere.recording().decisions.is_empty());

    let less_memory = ExecutionOptions {
        max_memory: 0,
        ..ExecutionOptions::default()
    }
    .validate()
    .unwrap();
    let mut elsewhere = SimulationDriver::replay(seeded.recording());
    let refused = wizc::vm::run_main_with_profile(
        &checked,
        &units,
        &Launch::unflagged(&checked, &units).unwrap(),
        &mut elsewhere,
        less_memory,
    );
    assert!(
        matches!(
            refused.configuration_error,
            Some(ConfigurationError::ReplayMemory { .. })
        ),
        "{:?}",
        refused.failure
    );
    assert!(elsewhere.stdout.is_empty() && elsewhere.recording().decisions.is_empty());

    let mut bounded = SimulationDriver::with_profile(1234, less_memory);
    let stopped = wizc::vm::run_main_with_profile(
        &checked,
        &units,
        &Launch::unflagged(&checked, &units).unwrap(),
        &mut bounded,
        less_memory,
    );
    assert_eq!(stopped.code, 1);
    let FailureCause::ResourceLimit(limit) = stopped.failure_detail.unwrap().cause else {
        panic!("the root frame requires guest memory");
    };
    assert_eq!(limit.budget, Budget::Memory);
    assert_eq!(limit.limit, 0);
    assert!(limit.attempted > 0);
    assert_eq!(limit.task, TaskKey::ROOT);
    assert_eq!(limit.site, FailureSite::HostEntry);
    assert!(bounded.stdout.is_empty());

    let mut fifo = SimulationDriver::new(0);
    fifo.strategy = ScheduleStrategy::Fifo;
    let fifo_outcome = wizc::vm::run_main_with_driver(
        &checked,
        &units,
        &Launch::unflagged(&checked, &units).unwrap(),
        &mut fifo,
    );
    assert_eq!(fifo_outcome.code, 0);
    assert_eq!(fifo.stdout, seeded.stdout);
}

// [R-CALL]: a failure outcome of an inout primitive performs no writeback and cleans what it took at the call.
#[test]
fn a_result_the_memory_limit_refuses_writes_nothing_back() {
    let source = r#"import std.fs

resource Marker {
    name: String
}

fn close(marker: Marker) uses io {
    match marker {
        Marker(name: name) => print("closed {name}")
    }
}

fn main(caps: Caps) uses fs.read, io {
    let dir = fs.read_only(caps, "data").unwrap()
    let marker = Marker(name: "marker")
    var files = [fs.open_read(dir, "big.bin").unwrap()]
    let _ = fs.read(&files[0], 65536)
    let _ = files
    let _ = marker
}
"#;
    let modules = analyzed(source);
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        !checked.has_errors(),
        "{:?}",
        checked.module_tables()[0].diagnostics
    );
    let units = units(&modules);
    let profile = ExecutionOptions {
        max_memory: 32_768,
        ..ExecutionOptions::default()
    }
    .validate()
    .unwrap();
    let mut driver = SimulationDriver::with_profile(0, profile);
    driver.roots.insert("/".to_string());
    driver.directories.insert(SimulationDriver::rooted("data"));
    driver
        .files
        .insert(SimulationDriver::rooted("data/big.bin"), vec![7; 65_536]);
    let outcome = wizc::vm::run_main_with_profile(
        &checked,
        &units,
        &Launch::unflagged(&checked, &units).unwrap(),
        &mut driver,
        profile,
    );
    let effects: Vec<String> = driver
        .recording()
        .effects
        .iter()
        .map(|event| event.operation.as_str().to_string())
        .collect();
    let closes = effects
        .iter()
        .filter(|effect| effect.starts_with("fs.close"))
        .count();
    let message = outcome.failure.unwrap_or_default();
    assert!(
        closes == 1
            && message.starts_with("resource limit reached: guest-memory")
            && !message.contains("suppressed")
            && driver.stdout == b"closed marker\n",
        "{message}\n{effects:?}\n{}",
        String::from_utf8_lossy(&driver.stdout)
    );
}

#[test]
fn a_close_that_nests_without_end_stops_at_the_memory_limit() {
    let source = r"resource Fuse {}

fn close(fuse: Fuse) {
    let _next = Fuse()
    match fuse {
        Fuse() => {}
    }
}

fn main() {
    let _first = Fuse()
}
";
    let modules = analyzed(source);
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        !checked.has_errors(),
        "{:?}",
        checked.module_tables()[0].diagnostics
    );
    let units = units(&modules);
    let profile = ExecutionOptions {
        max_memory: 1 << 20,
        ..ExecutionOptions::default()
    }
    .validate()
    .unwrap();
    let mut driver = SimulationDriver::with_profile(0, profile);
    let stopped = wizc::vm::run_main_with_profile(
        &checked,
        &units,
        &Launch::unflagged(&checked, &units).unwrap(),
        &mut driver,
        profile,
    );
    let FailureCause::ResourceLimit(limit) = stopped.failure_detail.unwrap().cause else {
        panic!("the closes stop at a resource limit");
    };
    assert_eq!((limit.budget, limit.limit), (Budget::Memory, 1 << 20));

    let mono = wizc::vm::compile_mono(&checked, &units).unwrap();
    let record = wizexec::authority::record::LaunchRecord {
        launch: Launch::unflagged_for(&mono),
        profile,
    };
    let loaded = wizgen::load(&mono, &record).unwrap();
    let stopped = loaded.run(&mut SimulationDriver::with_profile(0, profile));
    let failure = stopped.failure.unwrap();
    assert!(
        failure.starts_with("panic: host allocation failed\n"),
        "{failure}"
    );
    assert_eq!(failure.matches("guest-memory").count(), 1, "{failure}");
}

#[test]
fn a_task_chain_stops_at_the_memory_limit() {
    let source = r#"resource Fuse {
    left: Int
}

fn close(fuse: Fuse) {
    match fuse {
        Fuse(left: left) =>
            if left > 0 {
                scope {
                    let next = Fuse(left: left - 1)
                    let _ = spawn drop_it(next)
                }
            }
    }
}

fn drop_it(fuse: Fuse) {}

fn main() uses io {
    let _first = Fuse(left: 5000)
    print("start")
}
"#;
    let modules = analyzed(source);
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        !checked.has_errors(),
        "{:?}",
        checked.module_tables()[0].diagnostics
    );
    let units = units(&modules);
    let profile = ExecutionOptions {
        max_memory: 100_000,
        ..ExecutionOptions::default()
    }
    .validate()
    .unwrap();
    let mut driver = SimulationDriver::with_profile(0, profile);
    let stopped = wizc::vm::run_main_with_profile(
        &checked,
        &units,
        &Launch::unflagged(&checked, &units).unwrap(),
        &mut driver,
        profile,
    );
    let FailureCause::ResourceLimit(limit) = stopped.failure_detail.unwrap().cause else {
        panic!("the task chain stops at its memory limit");
    };
    assert_eq!((limit.budget, limit.limit), (Budget::Memory, 100_000));
    assert_eq!(driver.stdout, b"start\n");

    let mono = wizc::vm::compile_mono(&checked, &units).unwrap();
    let record = wizexec::authority::record::LaunchRecord {
        launch: Launch::unflagged_for(&mono),
        profile,
    };
    let loaded = wizgen::load(&mono, &record).unwrap();
    let stopped = loaded.run(&mut SimulationDriver::with_profile(0, profile));
    assert!(
        stopped
            .failure
            .as_deref()
            .is_some_and(|failure| failure.contains("guest-memory")),
        "{:?}",
        stopped.failure
    );
}

#[test]
fn a_seed_is_the_whole_of_a_run() {
    // Scheduling is deterministic already, so randomness is the only other input ([ADR-0030]).
    let source =
        include_str!("fixtures/embedded/programs/determinism/a_seed_is_the_whole_of_a_run-01.wzi");
    let first = run_with(source, 42);
    for _ in 0..5 {
        assert_eq!(run_with(source, 42), first, "same seed, same run");
    }
    assert_ne!(
        run_with(source, 43),
        first,
        "a different seed really is a different run"
    );
}
