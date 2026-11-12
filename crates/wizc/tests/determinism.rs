//! Runs that repeat: replay, seeds and simulated hosts.
//! [ADR-0030].

use std::fmt::Write as _;

use wizc::authority::Launch;
use wizc::execution::{ConfigurationError, ExecutionOptions, ExecutionProfile, FailureCause};
use wizc::interp::{self, ModuleUnit};
use wizc::project::{self, ModuleData};
use wizc::runtime::{RuntimeDriver, ScheduleStrategy, ScriptedFault, SimulationDriver};

struct Key {
    name: String,
    source: String,
    code: u8,
    stdout: String,
    stderr: String,
    effects: String,
}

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

fn unscheduled_effects(driver: &SimulationDriver) -> Vec<&str> {
    driver
        .effect_trace()
        .iter()
        .map(|event| event.operation.as_str())
        .filter(|operation| *operation != "schedule" && !operation.starts_with("schedule:"))
        .collect()
}

fn run(source: &str) -> String {
    run_with(source, interp::eval::TEST_SEED)
}

fn predictability_keys() -> Vec<Key> {
    let study = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../evals/predictability");
    let mut paths: Vec<_> = std::fs::read_dir(study.join("snippets"))
        .expect("snippets directory")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "wzi"))
        .collect();
    paths.sort();
    assert_eq!(paths.len(), 16);
    paths
        .into_iter()
        .map(|path| {
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            let key = std::fs::read_to_string(study.join("expected").join(format!("{name}.txt")))
                .expect("answer key");
            let (status, rest) = key.split_once("\n--- stdout\n").expect("key layout");
            let (stdout, rest) = rest.split_once("--- stderr\n").expect("key layout");
            let (stderr, effects) = rest.split_once("--- effects\n").expect("key layout");
            Key {
                code: status.strip_prefix("exit ").unwrap().parse().unwrap(),
                stdout: stdout.to_string(),
                stderr: stderr.to_string(),
                effects: effects.to_string(),
                source: std::fs::read_to_string(&path).expect("snippet"),
                name,
            }
        })
        .collect()
}

fn snippet_modules(key: &Key) -> Vec<ModuleData> {
    let file = format!("{}.wzi", key.name);
    project::with_prelude(vec![
        project::analyze_source(&key.name, &file, key.source.clone()).unwrap(),
    ])
    .unwrap()
}

/// So a task whose result closes with authority is admitted joined or not, on every seed.
#[test]
fn a_task_result_belongs_to_the_scope_that_started_it() {
    let unjoined = include_str!(
        "fixtures/embedded/programs/determinism/a_task_result_belongs_to_the_scope_that_started_it-01.wzi"
    );
    let joined = include_str!(
        "fixtures/embedded/programs/determinism/a_task_result_belongs_to_the_scope_that_started_it-02.wzi"
    );
    for (source, expected) in [
        (unjoined, "after\nretired a\nend\n"),
        (joined, "retired a\nafter\nend\n"),
    ] {
        assert_eq!(run(source), expected);
        let modules = analyzed(source);
        let checked = project::check_modules(&modules, 0).unwrap();
        let units = units(&modules);
        for seed in 0..8 {
            let mut driver = SimulationDriver::new(seed);
            let outcome = wizc::vm::run_main_with_driver(
                &checked,
                &units,
                &Launch::unflagged(&checked),
                &mut driver,
            );
            assert_eq!(outcome.code, 0);
            assert_eq!(driver.stdout, expected, "seed {seed}");
        }
    }
}

#[test]
fn both_backends_observe_the_same_simulated_host_world() {
    let source = include_str!(
        "fixtures/embedded/programs/determinism/both_backends_observe_the_same_simulated_host_world-01.wzi"
    );
    let modules = analyzed(source);
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        modules[0].syntax_diagnostics().is_empty(),
        "{:?}",
        modules[0].syntax_diagnostics()
    );
    assert!(
        !checked.has_errors(),
        "{:?}",
        checked.module_tables()[0].diagnostics
    );
    let units = units(&modules);

    let configured = || {
        let mut driver = SimulationDriver::new(55);
        driver.args = vec!["main".to_string(), "one".to_string()];
        driver.env.insert("MODE".to_string(), "sim".to_string());
        driver.directories.insert("/work".to_string());
        driver
            .files
            .insert("/work/input".to_string(), b"loaded".to_vec());
        driver.stdin.push_back("answer\r\n".to_string());
        driver.now_ms = 100;
        driver
    };

    let mut tree = configured();
    let tree_outcome =
        interp::run_main_with_driver(&checked, &units, &Launch::unflagged(&checked), &mut tree);
    let mut vm = configured();
    let vm_outcome =
        wizc::vm::run_main_with_driver(&checked, &units, &Launch::unflagged(&checked), &mut vm);
    assert_eq!(tree_outcome.code, 0);
    assert_eq!(vm_outcome.code, 0);
    assert_eq!(tree.stdout, vm.stdout);
    assert_eq!(tree.stderr, "warning");
    assert_eq!(tree.stderr, vm.stderr);
    assert_eq!(tree.files, vm.files);
    assert_eq!(tree.now_ms, 105);
    assert_eq!(tree.now_ms, vm.now_ms);
    let tree_effects = unscheduled_effects(&tree);
    let vm_effects = unscheduled_effects(&vm);
    assert_eq!(tree_effects, vm_effects);
}

#[test]
fn scripted_host_faults_map_to_guest_results_on_both_backends() {
    let source = include_str!(
        "fixtures/embedded/programs/determinism/scripted_host_faults_map_to_guest_results_on_both_backends-01.wzi"
    );
    let modules = analyzed(source);
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        !checked.has_errors(),
        "{:?}",
        checked.module_tables()[0].diagnostics
    );
    let units = units(&modules);
    let configured = || {
        let mut driver = SimulationDriver::new(3);
        driver
            .files
            .insert("/input".to_string(), b"loaded".to_vec());
        driver.script_fault(ScriptedFault::new(
            "fs.read",
            1,
            std::io::ErrorKind::PermissionDenied,
            "denied",
        ));
        driver
    };

    let mut tree = configured();
    let tree_outcome =
        interp::run_main_with_driver(&checked, &units, &Launch::unflagged(&checked), &mut tree);
    let mut vm = configured();
    let vm_outcome =
        wizc::vm::run_main_with_driver(&checked, &units, &Launch::unflagged(&checked), &mut vm);
    assert_eq!(tree_outcome, vm_outcome);
    assert_eq!(tree_outcome.code, 0);
    assert_eq!(tree.stdout, "denied:/input\nloaded\n");
    assert_eq!(tree.stdout, vm.stdout);
    let tree_effects = unscheduled_effects(&tree);
    let vm_effects = unscheduled_effects(&vm);
    assert_eq!(tree_effects, vm_effects);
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
    let outcome =
        wizc::vm::run_main_with_driver(&checked, &units, &Launch::unflagged(&checked), &mut seeded);
    assert_eq!(outcome.code, 0);
    let recording = seeded.recording();
    assert_eq!(recording.profile(), ExecutionProfile::default());
    assert!(!recording.decisions.is_empty());

    let mut replay = SimulationDriver::replay(recording);
    let replayed =
        wizc::vm::run_main_with_driver(&checked, &units, &Launch::unflagged(&checked), &mut replay);
    assert_eq!(replayed.code, 0);
    assert_eq!(seeded.stdout, replay.stdout);
    assert_eq!(replay.divergence(), None);

    let mut fifo = SimulationDriver::new(0);
    fifo.strategy = ScheduleStrategy::Fifo;
    let fifo_outcome =
        wizc::vm::run_main_with_driver(&checked, &units, &Launch::unflagged(&checked), &mut fifo);
    assert_eq!(fifo_outcome.code, 0);
    assert_eq!(fifo.stdout, seeded.stdout);
}

#[test]
fn call_depth_profile_is_part_of_recording_and_replay_admission() {
    let source = include_str!("fixtures/g027/profile_replay.wzi");
    let modules = analyzed(source);
    assert!(modules[0].syntax_diagnostics().is_empty());
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let units = units(&modules);
    let launch = Launch::unflagged(&checked);

    for tree in [false, true] {
        let run = |driver: &mut dyn RuntimeDriver, profile| {
            if tree {
                interp::run_main_with_profile(&checked, &units, &launch, driver, profile)
            } else {
                wizc::vm::run_main_with_profile(&checked, &units, &launch, driver, profile)
            }
        };
        for maximum in 0..=2 {
            let profile = ExecutionOptions {
                max_call_depth: maximum,
            }
            .validate()
            .unwrap();
            let mut recorded = SimulationDriver::with_profile(1234, profile);
            let outcome = run(&mut recorded, profile);
            assert_eq!(outcome.configuration_error, None);
            assert_eq!(outcome.entry_error, None);
            if maximum == 2 {
                assert_eq!(outcome.code, 0);
                assert!(outcome.failure_detail.is_none());
                assert_eq!(recorded.stdout, "leaf\nleaf\n");
            } else {
                assert_eq!(outcome.code, 1);
                let failure = outcome.failure_detail.as_ref().unwrap();
                assert!(matches!(
                    &failure.cause,
                    FailureCause::ResourceLimit(limit)
                        if limit.limit == maximum && limit.attempted == u64::from(maximum) + 1
                ));
                assert!(recorded.stdout.is_empty());
            }
            let recording = recorded.recording();
            assert_eq!(recording.profile(), profile);
            assert_eq!(recording.seed, 1234);

            let mut replay = SimulationDriver::replay(recording.clone());
            let replayed = run(&mut replay, profile);
            assert_eq!(replayed, outcome);
            assert_eq!(replay.stdout, recorded.stdout);
            assert_eq!(replay.stderr, recorded.stderr);
            assert_eq!(replay.divergence(), None);
            assert_eq!(replay.recording(), recording);

            let requested = (maximum + 1) % 3;
            let changed = ExecutionOptions {
                max_call_depth: requested,
            }
            .validate()
            .unwrap();
            let mut refused = SimulationDriver::replay(recording);
            let outcome = run(&mut refused, changed);
            assert_eq!(outcome.code, 1);
            assert_eq!(
                outcome.configuration_error,
                Some(ConfigurationError::ReplayCallDepth {
                    recorded: maximum,
                    requested,
                })
            );
            assert_eq!(outcome.entry_error, None);
            assert!(outcome.failure_detail.is_none());
            assert!(refused.stdout.is_empty());
            assert!(refused.stderr.is_empty());
            assert!(refused.effect_trace().is_empty());
            assert!(refused.decisions().is_empty());
            assert_eq!(refused.divergence(), None);
            assert_eq!(refused.recording().profile(), profile);
        }
    }
}

#[test]
fn budgeted_children_replay_their_typed_failure_and_quiescent_cleanup() {
    let source = include_str!("fixtures/g027/child_profile_replay.wzi");
    let modules = analyzed(source);
    assert!(
        modules
            .iter()
            .all(|module| module.syntax_diagnostics().is_empty())
    );
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let units = units(&modules);
    let launch = Launch::unflagged(&checked);

    for maximum in [1, 2] {
        let profile = ExecutionOptions {
            max_call_depth: maximum,
        }
        .validate()
        .unwrap();
        for seed in [41, 1234] {
            let mut recorded = SimulationDriver::with_profile(seed, profile);
            let outcome =
                wizc::vm::run_main_with_profile(&checked, &units, &launch, &mut recorded, profile);
            assert!(outcome.configuration_error.is_none());
            assert!(outcome.entry_error.is_none());
            assert!(recorded.stderr.is_empty());
            if maximum == 1 {
                assert_eq!(outcome.code, 1);
                let failure = outcome
                    .failure_detail
                    .as_ref()
                    .expect("typed child refusal");
                let FailureCause::ResourceLimit(limit) = &failure.cause else {
                    panic!("the child's leaf exceeds its own allowance")
                };
                assert_eq!((limit.limit, limit.attempted), (1, 2));
                assert_ne!(limit.task, wizc::execution::TaskKey::ROOT);
                assert_eq!(limit.callee.name, "leaf");
                assert!(failure.suppressed.is_empty());
                assert_eq!(recorded.stdout, "closed child\nclosed root\n");
            } else {
                assert_eq!(outcome.code, 0);
                assert!(outcome.failure_detail.is_none());
                assert!(outcome.failure.is_none());
                assert_eq!(
                    recorded.stdout,
                    "closed child\n7\nclosed child\n7\nclosed root\n"
                );
            }
            let recording = recorded.recording();
            assert_eq!(recording.profile(), profile);
            assert!(!recording.decisions.is_empty());
            let mut replay = SimulationDriver::replay(recording.clone());
            let replayed =
                wizc::vm::run_main_with_profile(&checked, &units, &launch, &mut replay, profile);
            assert_eq!(replayed, outcome);
            assert_eq!(replay.stdout, recorded.stdout);
            assert_eq!(replay.stderr, recorded.stderr);
            assert_eq!(replay.recording(), recording);
            assert_eq!(replay.divergence(), None);
        }
    }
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

#[test]
fn concurrency_is_reproducible_without_a_seed_at_all() {
    let source = include_str!(
        "fixtures/embedded/programs/determinism/concurrency_is_reproducible_without_a_seed_at_all-01.wzi"
    );
    let first = run_with(source, 1);
    for seed in [1u64, 2, 999, 0xFFFF_FFFF_FFFF_FFFF] {
        assert_eq!(
            run_with(source, seed),
            first,
            "scheduling must not depend on the seed"
        );
    }
}

/// [ADR-0166]'s acceptance; the tree walker may refuse a snippet that spawns tasks by name.
#[test]
#[cfg(not(target_family = "wasm"))]
fn predictability_keys_hold_on_every_backend() {
    use wizc::interp::RunOutcome;
    use wizc::vm::{NativeTier, code::BodyId};
    const SPAWNING: [&str; 7] = [
        "s07_snapshot",
        "s08_crates",
        "s09_backlog",
        "s10_failover",
        "s11_mirrors",
        "s14_renders",
        "s15_spinner",
    ];
    let mut refused = Vec::new();
    for key in predictability_keys() {
        let refusal = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                let modules = snippet_modules(&key);
                let rows = wizc::api::Session::from_modules(modules.clone(), 0)
                    .unwrap()
                    .effects()
                    .unwrap();
                let effects = rows.iter().fold(String::new(), |mut effects, row| {
                    writeln!(
                        effects,
                        "{}: uses [{}] behavior [{}] forwards [{}]",
                        row.function,
                        row.inferred.join(", "),
                        row.behavior.join(", "),
                        row.forwards.join(", "),
                    )
                    .unwrap();
                    effects
                });
                assert_eq!(effects, key.effects, "{} effects", key.name);
                let checked = project::check_modules(&modules, 0).unwrap();
                assert!(!checked.has_errors(), "{}", key.name);
                let units = units(&modules);
                let program = wizc::vm::compile(&checked, &units).expect("the snippet compiles");
                let native =
                    wizc::native::NativeProgram::compile(&program).expect("the snippet lowers");
                assert!(
                    (0..program.bodies().len()).any(|body| {
                        let body = BodyId(body as u32);
                        (0..program.body(body).code.len())
                            .any(|pc| native.supports_region(body, pc))
                    }),
                    "{} has no native region",
                    key.name
                );
                let launch = Launch::unflagged(&checked);
                let observe = |run: &dyn Fn(&mut SimulationDriver) -> RunOutcome| {
                    let mut driver = SimulationDriver::new(interp::eval::TEST_SEED);
                    driver.strategy = ScheduleStrategy::Fifo;
                    let outcome = run(&mut driver);
                    let stderr = [
                        driver.stderr.as_str(),
                        outcome.entry_error.as_deref().unwrap_or_default(),
                        outcome.failure.as_deref().unwrap_or_default(),
                    ]
                    .concat();
                    (outcome.code, driver.stdout, stderr)
                };
                let vm = observe(&|driver| {
                    wizc::vm::run_main_with_driver(&checked, &units, &launch, driver)
                });
                wizc::native::reset_transitions();
                let natively = observe(&|driver| {
                    wizc::vm::run_main_on(
                        &checked,
                        &units,
                        &launch,
                        driver,
                        ExecutionProfile::default(),
                        Some(NativeTier {
                            program: &program,
                            native: &native,
                        }),
                    )
                });
                let entered = wizc::native::transitions().region_starts;
                let walked = observe(&|driver| {
                    interp::run_main_with_driver(&checked, &units, &launch, driver)
                });
                let answer = (key.code, key.stdout.clone(), key.stderr.clone());
                assert_eq!(vm, answer, "{} on the VM", key.name);
                assert_eq!(natively, answer, "{} on the native tier", key.name);
                assert!(entered > 0, "{} never entered native code", key.name);
                if !SPAWNING.contains(&key.name.as_str()) {
                    assert_eq!(walked, answer, "{} on the tree walker", key.name);
                    return None;
                }
                let (code, stdout, stderr) = walked;
                assert_eq!(code, 1, "{}", key.name);
                assert!(
                    stderr.starts_with(&format!("panic: {}\n", interp::VM_ONLY)),
                    "{} was not refused: {stderr}",
                    key.name
                );
                assert!(key.stdout.starts_with(&stdout), "{}: {stdout}", key.name);
                Some(key.name)
            })
            .unwrap()
            .join()
            .expect("the snippet runs");
        refused.extend(refusal);
    }
    assert_eq!(refused, SPAWNING);
}

#[test]
#[ignore = "a soak: a seeded schedule can run s15_spinner's busy task for minutes"]
fn predictability_keys_hold_under_every_seeded_schedule() {
    for key in predictability_keys() {
        std::thread::spawn(move || {
            let modules = snippet_modules(&key);
            let checked = project::check_modules(&modules, 0).unwrap();
            assert!(!checked.has_errors(), "{}", key.name);
            let units = units(&modules);
            for seed in 0..8 {
                let mut driver = SimulationDriver::new(seed);
                let outcome = wizc::vm::run_main_with_driver(
                    &checked,
                    &units,
                    &Launch::unflagged(&checked),
                    &mut driver,
                );
                let name = &key.name;
                assert_eq!(outcome.code, key.code, "{name} seed {seed}");
                assert_eq!(driver.stdout, key.stdout, "{name} seed {seed}");
                let failure = outcome.failure.unwrap_or_default();
                assert_eq!(
                    failure.lines().next(),
                    key.stderr.lines().next(),
                    "{name} seed {seed}"
                );
            }
        })
        .join()
        .expect("no overflow");
    }
}

#[test]
fn iteration_order_never_depends_on_a_hash() {
    // spec/03 decides insertion order; this holds that the observed order depends on no hash value.
    let source = include_str!(
        "fixtures/embedded/programs/determinism/iteration_order_never_depends_on_a_hash-01.wzi"
    );
    let output = run(source);
    assert!(
        output.starts_with("[\"key-0\", \"key-1\", \"key-2\""),
        "{output}"
    );
    assert!(
        output.ends_with("[97, 3, 55]\n"),
        "insertion order: {output}"
    );
    for seed in [1u64, 7, 12345] {
        assert_eq!(run_with(source, seed), output);
    }
}

#[test]
fn nothing_observable_comes_from_an_address() {
    // A program that could tell them apart would be reading an allocation identity.
    let source = include_str!(
        "fixtures/embedded/programs/determinism/nothing_observable_comes_from_an_address-01.wzi"
    );
    assert_eq!(
        run(source),
        "true Point(x: 1, y: 2) Point(x: 1, y: 2)\ntrue [1, 2, 3] [1, 2, 3]\ntrue\n"
    );
}

#[test]
fn finite_float_arithmetic_is_exactly_ieee() {
    let source = include_str!(
        "fixtures/embedded/programs/determinism/finite_float_arithmetic_is_exactly_ieee-01.wzi"
    );
    // `a` is 2^53, so adding one rounds away under IEEE-754.
    assert_eq!(
        run(source),
        "0.30000000000000004\nfalse\n0.0 1.0\n0.3333333333333333\n"
    );
}

#[test]
fn the_corpus_runs_the_same_way_twice() {
    for entry in std::fs::read_dir("../../examples/v0.1").expect("examples") {
        let path = entry.expect("entry").path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("wzi") {
            continue;
        }
        let name = path.display().to_string();
        // Programs that read stdin or the clock are not comparable this way.
        let source = std::fs::read_to_string(&path).expect("read");
        if source.contains("std.io") || source.contains("std.time") {
            continue;
        }
        let modules = project::load_program(&path).expect("load");
        let checked = project::check_modules(&modules, 0).unwrap();
        if checked.main_fn().is_none() {
            continue;
        }
        let units = units(&modules);
        let mut first = Vec::new();
        if wizc::vm::run_main(
            &checked,
            &units,
            vec![name.clone()],
            interp::eval::TEST_SEED,
            &mut first,
        )
        .is_err()
        {
            continue;
        }
        for _ in 0..3 {
            let mut again = Vec::new();
            let _ = wizc::vm::run_main(
                &checked,
                &units,
                vec![name.clone()],
                interp::eval::TEST_SEED,
                &mut again,
            );
            assert_eq!(again, first, "{name} did not repeat");
        }
    }
}
