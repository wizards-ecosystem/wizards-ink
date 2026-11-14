//! Runs that repeat: replay, seeds and simulated hosts.
//! [ADR-0030].

use wizc::authority::Launch;
use wizc::execution::ExecutionProfile;
use wizc::interp::{self, ModuleUnit};
use wizc::project::{self, ModuleData};
use wizc::runtime::{ScheduleStrategy, SimulationDriver};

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
