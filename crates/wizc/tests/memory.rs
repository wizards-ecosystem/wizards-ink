//! `wzi explain-memory`: the engine says what it decided, and nothing more.

use wizc::api::Session;
use wizc::project;

#[path = "memory/ownership.rs"]
mod ownership;

fn session(source: &str) -> Session {
    let modules = vec![project::analyze_source("main", "main.wzi", source.to_string()).unwrap()];
    let session = Session::from_modules(modules, 0).unwrap();
    let found = session.diagnostics().unwrap();
    assert!(found.is_empty(), "{:?}", found);
    session
}

const PROGRAM: &str = include_str!("fixtures/embedded/programs/memory/session-01.wzi");

fn execute_vm(source: &str) -> (Result<(), String>, wizc::memory::RuntimeCounters) {
    let session = session(source);
    let units = session
        .modules
        .iter()
        .map(|module| module.unit())
        .collect::<Vec<_>>();
    let mut output = Vec::new();
    wizc::memory::reset_runtime_counters();
    let result = wizc::vm::run_main(
        &session.checked,
        &units,
        vec!["main.wzi".to_string()],
        wizc::interp::eval::TEST_SEED,
        &mut output,
    );
    (result, wizc::memory::runtime_counters())
}

fn run_vm(source: &str) -> wizc::memory::RuntimeCounters {
    let (result, counters) = execute_vm(source);
    result.expect("memory probe runs");
    counters
}

#[test]
fn vm_frames_bound_reuse_and_release_every_heap_cell() {
    let counters = run_vm(include_str!(
        "fixtures/embedded/programs/memory/vm_frames_bound_reuse_and_release_every_heap_cell-01.wzi"
    ));
    assert!(counters.reuses > 0, "{counters:?}");
    assert!(
        counters.system_allocations < counters.allocations,
        "{counters:?}"
    );
    assert_eq!(counters.live, 0, "{counters:?}");
    assert_eq!(counters.pooled, 0, "{counters:?}");
    assert_eq!(counters.allocations, counters.logical_frees);
    assert_eq!(counters.system_allocations, counters.system_frees);
    assert_eq!(counters.unbudgeted_drained, 0, "{counters:?}");
}

#[test]
fn deep_drops_are_deferred_and_fully_reclaimed() {
    let counters = run_vm(include_str!(
        "fixtures/embedded/programs/memory/deep_drops_are_deferred_and_fully_reclaimed-01.wzi"
    ));
    assert!(counters.deferred_enqueued > 0, "{counters:?}");
    assert_eq!(counters.deferred, 0, "{counters:?}");
    assert!(
        counters.deferred_drained >= counters.deferred_enqueued,
        "{counters:?}"
    );
    assert!(counters.deferred_turns > 0, "{counters:?}");
    assert!(counters.max_deferred_batch <= 256, "{counters:?}");
    assert_eq!(counters.live, 0, "{counters:?}");
    assert_eq!(counters.allocations, counters.logical_frees);
    assert_eq!(counters.system_allocations, counters.system_frees);
    assert_eq!(counters.unbudgeted_drained, 0, "{counters:?}");
}

#[test]
fn cancelled_tasks_reclaim_deferred_drops() {
    let (result, counters) = execute_vm(include_str!(
        "fixtures/embedded/programs/memory/cancelled_tasks_reclaim_deferred_drops-01.wzi"
    ));
    assert!(result.is_err(), "the sibling failure must escape");
    assert!(counters.deferred_enqueued > 0, "{counters:?}");
    assert_eq!(counters.deferred, 0, "{counters:?}");
    // Retirement must not pay for the whole queue in one step.
    assert!(counters.max_deferred_batch <= 256, "{counters:?}");
    assert_eq!(counters.live, 0, "{counters:?}");
    assert_eq!(counters.allocations, counters.logical_frees);
    assert_eq!(counters.system_allocations, counters.system_frees);
    assert_eq!(counters.unbudgeted_drained, 0, "{counters:?}");
}

#[test]
fn every_inout_argument_is_threaded_rather_than_copied() {
    let report = wizc::memory::explain(&session(PROGRAM)).expect("program is executable");
    let main = report
        .iter()
        .find(|entry| entry.function == "main")
        .expect("main");
    let threaded: Vec<(&str, &str)> = main
        .decisions
        .iter()
        .filter(|d| d.kind == "threaded")
        .map(|d| (d.place.as_str(), d.callee.as_deref().unwrap_or("")))
        .collect();
    assert_eq!(
        threaded,
        vec![("xs", "push"), ("rows[0]", "push"), ("c", "bump")]
    );
}

#[test]
fn a_path_reports_the_hops_it_uniquifies() {
    let report = wizc::memory::explain(&session(PROGRAM)).expect("program is executable");
    let main = report.iter().find(|e| e.function == "main").expect("main");
    let hops: Vec<(&str, usize)> = main
        .decisions
        .iter()
        .map(|d| (d.place.as_str(), d.hops))
        .collect();
    assert_eq!(
        hops,
        vec![("xs", 0), ("rows[0]", 1), ("c", 0), ("m[\"a\"] = 1", 1)]
    );
    // And a write through a path is a decision too, not just a `&` argument.
    let bump = report.iter().find(|e| e.function == "bump").expect("bump");
    assert_eq!(bump.decisions.len(), 1);
    assert_eq!(bump.decisions[0].kind, "written");
    assert_eq!(bump.decisions[0].hops, 1);
}

#[test]
fn the_prelude_is_not_a_decision_anyone_asked_about() {
    let report = wizc::memory::explain(&session(include_str!(
        "fixtures/embedded/programs/memory/the_prelude_is_not_a_decision_anyone_asked_about-01.wzi"
    )))
    .expect("program is executable");
    assert!(
        report
            .iter()
            .all(|entry| !entry.at.file.contains("prelude")),
        "{:?}",
        report.iter().map(|e| &e.at.file).collect::<Vec<_>>()
    );
}

#[test]
fn the_report_names_the_engine_that_backed_its_decisions() {
    let report = wizc::memory::explain(&session(PROGRAM)).expect("program is executable");
    let text = wizc::memory::render(&report);
    assert!(
        text.contains("moved out and put back around `push`"),
        "{text}"
    );
    assert!(
        text.contains("releases dead\nregisters on their exact CFG edge"),
        "{text}"
    );
    assert!(text.contains("same active frame"), "{text}");
    assert!(text.contains("owning green thread"), "{text}");
}

#[test]
fn a_program_that_decides_nothing_says_so() {
    let report = wizc::memory::explain(&session(include_str!(
        "fixtures/embedded/programs/memory/a_program_that_decides_nothing_says_so-01.wzi"
    )))
    .expect("program is executable");
    let text = wizc::memory::render(&report);
    assert!(text.starts_with("nothing here owns anything"), "{text}");
}

/// A cleanup moves its owner out of the slot rather than copying beside it.
/// The checker plans one set of drops for both backends, so a VM that read the
/// slot would hand `close` a second reference the interpreter never makes: the
/// same tables would then mean two different ownership disciplines. The extra
/// reference shows up here as an eleventh retain.
#[test]
fn an_abandoned_owner_moves_into_its_cleanup() {
    let counters = run_vm(include_str!(
        "fixtures/embedded/programs/memory/an_abandoned_owner_moves_into_its_cleanup-01.wzi"
    ));
    assert_eq!(counters.retains, 10, "{counters:?}");
    assert_eq!(counters.cow_clones, 0, "{counters:?}");
    assert_eq!(
        counters.releases,
        counters.retains + counters.allocations,
        "{counters:?}"
    );
    assert_eq!(counters.live, 0, "{counters:?}");
    assert_eq!(counters.allocations, counters.logical_frees, "{counters:?}");
    assert_eq!(counters.unbudgeted_drained, 0, "{counters:?}");
}

/// The one shape the benchmark gate does not exercise.
#[test]
fn a_retiring_task_hands_its_drops_to_the_scheduler() {
    let counters = run_vm(include_str!(
        "fixtures/embedded/programs/memory/a_retiring_task_hands_its_drops_to_the_scheduler-01.wzi"
    ));
    assert!(counters.deferred_enqueued > 0, "{counters:?}");
    assert!(counters.deferred_turns > 0, "{counters:?}");
    // Every turn keeps the bound, including the synthetic ones teardown takes.
    assert!(counters.max_deferred_batch <= 256, "{counters:?}");
    assert_eq!(counters.deferred, 0, "{counters:?}");
    assert_eq!(counters.live, 0, "{counters:?}");
    assert_eq!(counters.allocations, counters.logical_frees);
    assert_eq!(counters.unbudgeted_drained, 0, "{counters:?}");
}

/// Teardown has no scheduler turn to charge, so it takes synthetic ones under
/// the same bound ([ADR-0140]). Deep chains and copy-on-write sharing that
/// survive to shutdown are the case that used to be paid in one step.
#[test]
fn teardown_retires_wide_and_deep_structures_through_bounded_turns() {
    let counters = run_vm(include_str!(
        "fixtures/embedded/programs/memory/teardown_retires_wide_and_deep_structures_through_bounded_turns-01.wzi"
    ));
    assert!(counters.deferred_enqueued > 0, "{counters:?}");
    assert!(counters.cow_clones > 0, "{counters:?}");
    assert!(
        counters.deferred_turns > counters.deferred_enqueued / 256,
        "every retired value belongs to some bounded turn: {counters:?}"
    );
    assert!(counters.max_deferred_batch <= 256, "{counters:?}");
    assert_eq!(counters.deferred, 0, "{counters:?}");
    assert_eq!(counters.live, 0, "{counters:?}");
    assert_eq!(counters.allocations, counters.logical_frees);
    assert_eq!(counters.system_allocations, counters.system_frees);
    assert_eq!(counters.unbudgeted_drained, 0, "{counters:?}");
}

fn assert_teardown_was_bounded(counters: &wizc::memory::RuntimeCounters) {
    assert!(counters.deferred_enqueued > 0, "{counters:?}");
    assert!(counters.max_deferred_batch <= 256, "{counters:?}");
    assert_eq!(counters.deferred, 0, "{counters:?}");
    assert_eq!(counters.unbudgeted_drained, 0, "{counters:?}");
    assert_eq!(counters.live, 0, "{counters:?}");
    assert_eq!(counters.allocations, counters.logical_frees);
    assert_eq!(counters.system_allocations, counters.system_frees);
}

/// A module-level value the machine itself holds drops after the scheduler is
/// gone. It has to retire through the same bounded turns as orphaned task
/// work, never through the one drain no turn budgets ([ADR-0140]).
#[test]
fn teardown_retires_the_machines_own_values_through_bounded_turns() {
    let counters = run_vm(include_str!(
        "fixtures/embedded/programs/memory/teardown_retires_the_machines_own_values_through_bounded_turns-01.wzi"
    ));
    assert_teardown_was_bounded(&counters);
}

/// The abnormal exit of the same path: the program panics while a deep local
/// and a module-level value are alive.
#[test]
fn a_panicking_program_retires_its_survivors_through_bounded_turns() {
    let (result, counters) = execute_vm(include_str!(
        "fixtures/embedded/programs/memory/a_panicking_program_retires_its_survivors_through_bounded_turns-01.wzi"
    ));
    assert!(result.is_err(), "the panic must escape");
    assert_teardown_was_bounded(&counters);
}
