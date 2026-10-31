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

/// `wzi explain-memory` shows an update writing each replacement into its
/// base, the reuse that is free when nothing else holds the base.
#[test]
fn an_update_writes_into_its_base() {
    let report = wizc::memory::explain(&session(include_str!(
        "fixtures/embedded/programs/memory/an_update_writes_into_its_base-01.wzi"
    )))
    .expect("program is executable");
    let main = report.iter().find(|e| e.function == "main").expect("main");
    let written: Vec<(&str, &str, usize)> = main
        .decisions
        .iter()
        .map(|d| (d.kind, d.place.as_str(), d.hops))
        .collect();
    assert_eq!(written, vec![("written", "x: 10", 1), ("written", "y", 1)]);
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

/// A call that runs its callee's general plan although its type arguments
/// are `Copy` is named with its reason: a requirement call, or a call to a
/// function whose Copy plan the checker declined (`relay`'s plan reports a
/// `large-send`). The call to `measured` takes the Copy plan and is not named.
#[test]
fn calls_that_run_the_general_plan_say_why() {
    let report = wizc::memory::explain(&session(include_str!(
        "fixtures/embedded/programs/memory/calls_that_run_the_general_plan_say_why-01.wzi"
    )))
    .expect("program is executable");
    let general: Vec<_> = report
        .iter()
        .flat_map(|entry| {
            entry
                .decisions
                .iter()
                .filter(|d| d.kind == "general")
                .map(|d| {
                    (
                        entry.function.as_str(),
                        d.place.as_str(),
                        d.callee.as_deref(),
                        d.reason,
                    )
                })
        })
        .collect();
    assert_eq!(
        general,
        [
            (
                "measured",
                "value.size()",
                Some("size"),
                Some("requirement")
            ),
            (
                "main",
                "relay(ch, [1], [2])",
                Some("relay"),
                Some("declined")
            ),
        ]
    );
    let text = wizc::memory::render(&report);
    assert!(
        text.contains(
            "runs the general plan of `size`: the dictionary names its implementation at run time"
        ),
        "{text}"
    );
    assert!(
        text.contains("runs the general plan of `relay`: the checker declined its Copy plan"),
        "{text}"
    );
    assert!(
        text.contains("it is not a call site and has no line"),
        "{text}"
    );
}

#[test]
fn an_abandoned_owner_moves_into_its_cleanup() {
    let counters = run_vm(include_str!(
        "fixtures/embedded/programs/memory/an_abandoned_owner_moves_into_its_cleanup-01.wzi"
    ));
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

/// What one run of a program shows its host.
#[cfg(not(target_family = "wasm"))]
#[derive(PartialEq, Eq, Debug)]
struct Observed {
    stdout: String,
    stderr: String,
    failure: Option<String>,
}

#[cfg(not(target_family = "wasm"))]
fn observe(
    session: &Session,
    program: &wizc::vm::Program,
    native: Option<&wizc::native::NativeProgram>,
) -> Observed {
    let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
    let main = session.checked.main_fn().expect("program main");
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let failure = {
        let mut driver = wizc::runtime::ProductionDriver::new(
            Vec::new(),
            wizc::interp::eval::TEST_SEED,
            &mut stdout,
            &mut stderr,
        );
        let mut machine = match native {
            Some(native) => {
                wizc::vm::Vm::new_native(program, &session.checked, &mut driver, native)
            }
            None => wizc::vm::Vm::new(program, &session.checked, &mut driver),
        }
        .expect("program matches its check");
        machine
            .call_named_fn(main)
            .err()
            .map(|panic| wizc::interp::render_panic(&panic, &units))
    };
    Observed {
        stdout: String::from_utf8(stdout).expect("utf-8 output"),
        stderr: String::from_utf8(stderr).expect("utf-8 errors"),
        failure,
    }
}

#[cfg(not(target_family = "wasm"))]
fn compiled(source: &str) -> (Session, wizc::vm::Program, wizc::native::NativeProgram) {
    let session = session(source);
    let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
    let program = wizc::vm::compile(&session.checked, &units).expect("program compiles");
    let native = wizc::native::NativeProgram::compile(&program).expect("program lowers natively");
    let main = session.checked.main_fn().expect("program main");
    native
        .require_native_hot_paths(&program, program.fn_body(main).expect("main body"))
        .expect("the hot path is native");
    (session, program, native)
}

/// Runs a program on the VM, natively, and natively with counters, which turn
/// the tree arena tier off, at the scheduler's own quantum.
#[cfg(not(target_family = "wasm"))]
fn agreed(source: &str, label: &str) -> Observed {
    let (session, program, native) = compiled(source);
    let vm = observe(&session, &program, None);
    let arena = observe(&session, &program, Some(&native));
    wizc::memory::reset_runtime_counters();
    let counted = observe(&session, &program, Some(&native));
    wizc::memory::stop_runtime_counters();
    assert_eq!(arena, vm, "{label}");
    assert_eq!(counted, vm, "{label}");
    vm
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn every_memory_workload_agrees_natively_and_on_the_vm() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../benchmarks/memory");
    let mut workloads: Vec<_> = std::fs::read_dir(&root)
        .expect("memory workloads")
        .map(|entry| entry.expect("workload entry").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "wzi"))
        .collect();
    workloads.sort();
    assert_eq!(workloads.len(), 7, "{workloads:?}");
    for path in workloads {
        let label = path.display().to_string();
        let observed = agreed(
            &std::fs::read_to_string(&path).expect("workload source"),
            &label,
        );
        assert_eq!(observed.failure, None, "{label}");
    }
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn a_trap_after_a_suspended_tree_loop_matches_the_vm() {
    let observed = agreed(
        include_str!(
            "fixtures/embedded/programs/memory/a_trap_after_a_suspended_tree_loop_matches_the_vm-01.wzi"
        ),
        "trap",
    );
    assert_eq!(observed.stdout, "");
    let failure = observed.failure.expect("the chain traps");
    assert!(
        failure.starts_with("panic: Int overflow in `+`\n"),
        "{failure}"
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn a_cancelled_task_with_a_suspended_tree_loop_matches_the_vm() {
    let observed = agreed(
        include_str!(
            "fixtures/embedded/programs/memory/a_cancelled_task_with_a_suspended_tree_loop_matches_the_vm-01.wzi"
        ),
        "cancellation",
    );
    assert_eq!(observed.stdout, "");
    let failure = observed.failure.expect("the failing child re-raises");
    assert!(
        failure.starts_with("panic: child failed after 199990000\n"),
        "{failure}"
    );
}

/// A native tree loop that yields keeps one state with its arena across every
/// yield: one region start, one export (the fallback that prints) and no tree
/// copied into another arena, however many quanta the chain takes, so the work
/// stays linear in the links. Wall-clock linearity belongs to the benchmark
/// gate.
#[cfg(not(target_family = "wasm"))]
#[test]
fn a_yielding_tree_loop_counts_one_region_and_no_arena_copies() {
    const QUANTUM: u64 = 4_000;
    for (source, links) in [
        (
            include_str!(
                "fixtures/embedded/programs/memory/a_yielding_tree_loop_counts_one_region_and_no_arena_copies-01.wzi"
            ),
            2_000_000,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/memory/a_yielding_tree_loop_counts_one_region_and_no_arena_copies-02.wzi"
            ),
            4_000_000,
        ),
    ] {
        let (observed, transitions) = transitions_of(source, "a yielding tree loop");
        assert_eq!(observed.stdout, "1\n");
        assert_eq!(observed.failure, None);
        assert_eq!(transitions.region_starts, 1, "{links}: {transitions:?}");
        assert_eq!(transitions.exports, 1, "{links}: {transitions:?}");
        assert_eq!(transitions.tree_copies, 0, "{links}: {transitions:?}");
        assert_eq!(
            transitions.tree_copied_fields, 0,
            "{links}: {transitions:?}"
        );
        assert_eq!(transitions.tree_arena_resets, 0, "{links}: {transitions:?}");
        assert_eq!(
            transitions.tree_reclaimed_fields, 0,
            "{links}: {transitions:?}"
        );
        assert!(
            transitions.yields >= links / QUANTUM,
            "{links}: {transitions:?}"
        );
    }
}

/// Runs a program on the VM and natively at the scheduler's own quantum, which
/// must agree, and returns the native run with the transitions it made.
#[cfg(not(target_family = "wasm"))]
fn transitions_of(source: &str, label: &str) -> (Observed, wizc::native::NativeTransitions) {
    let (observed, transitions, _) = transitions_and_counters_of(source, label);
    (observed, transitions)
}

#[cfg(not(target_family = "wasm"))]
fn transitions_and_counters_of(
    source: &str,
    label: &str,
) -> (
    Observed,
    wizc::native::NativeTransitions,
    wizc::memory::RuntimeCounters,
) {
    let (session, program, native) = compiled(source);
    let vm = observe(&session, &program, None);
    wizc::native::reset_transitions();
    let observed = observe(&session, &program, Some(&native));
    let transitions = wizc::native::transitions();
    assert_eq!(observed, vm, "{label}");
    wizc::memory::reset_runtime_counters();
    let counted = observe(&session, &program, Some(&native));
    let counters = wizc::memory::runtime_counters();
    wizc::memory::stop_runtime_counters();
    assert_eq!(counted, vm, "{label}");
    (observed, transitions, counters)
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn a_suspended_continuation_reclaims_its_arena_at_a_safe_point() {
    const ROUNDS: u64 = 16;
    const LINKS: u64 = 128;
    let appended_fields = ROUNDS * (2 * (LINKS + 1) + LINKS);
    for (source, fails) in [
        (
            include_str!(
                "fixtures/embedded/programs/memory/a_suspended_continuation_reclaims_its_arena_at_a_safe_point-01.wzi"
            ),
            false,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/memory/a_suspended_continuation_reclaims_its_arena_at_a_safe_point-02.wzi"
            ),
            true,
        ),
    ] {
        let (observed, transitions, counters) =
            transitions_and_counters_of(source, "short-lived trees between scalar stretches");
        if fails {
            assert_eq!(observed.stdout, "");
            let failure = observed.failure.expect("the completed rounds overflow");
            assert!(
                failure.starts_with("panic: Int overflow in `+`\n"),
                "{failure}"
            );
        } else {
            assert_eq!(observed.stdout, "322168\n");
            assert_eq!(observed.failure, None);
        }
        assert_eq!(transitions.region_starts, 1, "{transitions:?}");
        assert_eq!(transitions.tree_copies, 0, "{transitions:?}");
        assert!(
            transitions.tree_arena_resets >= ROUNDS / 2,
            "{transitions:?}"
        );
        assert!(
            transitions.tree_reclaimed_fields >= appended_fields * 3 / 4,
            "{transitions:?}"
        );
        assert_eq!(counters.live, 0, "{counters:?}");
        assert_eq!(counters.deferred, 0, "{counters:?}");
        assert_eq!(counters.unbudgeted_drained, 0, "{counters:?}");
        assert!(counters.max_deferred_batch <= 256, "{counters:?}");
        assert_eq!(counters.allocations, counters.logical_frees, "{counters:?}");
        assert_eq!(
            counters.system_allocations, counters.system_frees,
            "{counters:?}"
        );
    }
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn a_recursive_native_call_graph_makes_no_call_exits() {
    let (observed, transitions) = transitions_of(
        include_str!(
            "fixtures/embedded/programs/memory/a_recursive_native_call_graph_makes_no_call_exits-01.wzi"
        ),
        "build and sum",
    );
    assert_eq!(observed.stdout, "32640\n");
    assert_eq!(observed.failure, None);
    assert_eq!(transitions.call_exits, 0, "{transitions:?}");

    let (observed, transitions) = transitions_of(
        include_str!(
            "fixtures/embedded/programs/memory/a_recursive_native_call_graph_makes_no_call_exits-02.wzi"
        ),
        "an overflow in a nested sum",
    );
    let failure = observed.failure.expect("the sum overflows");
    assert!(
        failure.starts_with("panic: Int overflow in `+`\n"),
        "{failure}"
    );
    assert_eq!(transitions.call_exits, 0, "{transitions:?}");
}

/// The shared read loop retains one resident state across 50 native yields.
/// Finite entries before and after the loop are counted separately.
#[cfg(not(target_family = "wasm"))]
#[test]
fn a_read_only_native_loop_over_a_shared_list_stays_native() {
    for (source, expected, regions, fallbacks, exports) in [
        (
            include_str!(
                "fixtures/embedded/programs/memory/a_read_only_native_loop_over_a_shared_list_stays_native-01.wzi"
            ),
            "18900000 15\n",
            2,
            2,
            2,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/memory/a_read_only_native_loop_over_a_shared_list_stays_native-02.wzi"
            ),
            "18900000 64\n",
            3,
            2,
            3,
        ),
    ] {
        let (observed, transitions) = transitions_of(source, "a read-only loop");
        assert_eq!(observed.failure, None);
        assert_eq!(observed.stdout, expected);
        assert_eq!(transitions.region_starts, regions, "{transitions:?}");
        assert_eq!(transitions.vm_fallbacks, fallbacks, "{transitions:?}");
        assert_eq!(transitions.exports, exports, "{transitions:?}");
        assert_eq!(transitions.tree_copies, 0, "{transitions:?}");
        assert_eq!(transitions.yields, 200_000 / 4_000, "{transitions:?}");
    }
}

/// A refused loop stays on the VM for the rest of its activation.
/// Finite caller computation entries are counted separately.
#[cfg(not(target_family = "wasm"))]
#[test]
fn a_failed_guard_does_not_re_enter_every_turn() {
    for (source, expected, regions, fallbacks, exports) in [
        (
            include_str!(
                "fixtures/embedded/programs/memory/a_failed_guard_does_not_re_enter_every_turn-01.wzi"
            ),
            "525000\n",
            2,
            2,
            2,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/memory/a_failed_guard_does_not_re_enter_every_turn-02.wzi"
            ),
            "531250\n",
            7,
            7,
            7,
        ),
    ] {
        let (observed, transitions) = transitions_of(source, "a failing guard");
        assert_eq!(observed.failure, None);
        assert_eq!(observed.stdout, expected);
        assert_eq!(transitions.region_starts, regions, "{transitions:?}");
        assert_eq!(transitions.vm_fallbacks, fallbacks, "{transitions:?}");
        assert_eq!(transitions.exports, exports, "{transitions:?}");
        assert_eq!(transitions.tree_copies, 0, "{transitions:?}");
    }
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn a_yielding_native_loop_keeps_one_state() {
    let (observed, transitions) = transitions_of(
        include_str!(
            "fixtures/embedded/programs/memory/a_yielding_native_loop_keeps_one_state-01.wzi"
        ),
        "a yielding loop",
    );
    assert_eq!(observed.failure, None);
    assert_eq!(transitions.region_starts, 1, "{transitions:?}");

    let (observed, transitions) = transitions_of(
        include_str!(
            "fixtures/embedded/programs/memory/a_yielding_native_loop_keeps_one_state-02.wzi"
        ),
        "an overflow after yields",
    );
    let failure = observed.failure.expect("an element overflows");
    assert!(
        failure.starts_with("panic: Int overflow in `*`\n")
            || failure.starts_with("panic: Int overflow in `+`\n"),
        "{failure}"
    );
    assert_eq!(transitions.region_starts, 1, "{transitions:?}");
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn a_yield_inside_nested_native_calls_returns_without_fallback() {
    let (observed, transitions) = transitions_of(
        include_str!(
            "fixtures/embedded/programs/memory/a_yield_inside_nested_native_calls_returns_without_fallback-01.wzi"
        ),
        "yields inside build and sum",
    );
    assert_eq!(observed.failure, None);
    assert_eq!(transitions.vm_fallbacks, 1, "{transitions:?}");

    let (observed, transitions) = transitions_of(
        include_str!(
            "fixtures/embedded/programs/memory/a_yield_inside_nested_native_calls_returns_without_fallback-02.wzi"
        ),
        "an overflow after yields inside build and sum",
    );
    let failure = observed.failure.expect("a later sum overflows");
    assert!(
        failure.starts_with("panic: Int overflow in `+`\n"),
        "{failure}"
    );
    assert_eq!(transitions.vm_fallbacks, 0, "{transitions:?}");
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn a_hot_native_loop_carries_only_what_it_uses() {
    let (observed, _) = transitions_of(
        include_str!(
            "fixtures/embedded/programs/memory/a_hot_native_loop_carries_only_what_it_uses-01.wzi"
        ),
        "a hot loop",
    );
    assert_eq!(observed.failure, None);

    let (observed, _) = transitions_of(
        include_str!(
            "fixtures/embedded/programs/memory/a_hot_native_loop_carries_only_what_it_uses-02.wzi"
        ),
        "an overflow in a hot loop",
    );
    let failure = observed.failure.expect("the total overflows");
    assert!(
        failure.starts_with("panic: Int overflow in `+`\n"),
        "{failure}"
    );
}

/// A host whose scheduler panics at one scheduling event, so the machine is
/// dropped mid-run with whatever its tasks hold.
#[cfg(not(target_family = "wasm"))]
struct StopAt<'inner> {
    inner: wizc::runtime::ProductionDriver<'inner>,
    event: u64,
}

#[cfg(not(target_family = "wasm"))]
impl wizc::runtime::RuntimeDriver for StopAt<'_> {
    fn stdout(&mut self, text: &str) -> std::io::Result<()> {
        self.inner.stdout(text)
    }
    fn stderr(&mut self, text: &str) -> std::io::Result<()> {
        self.inner.stderr(text)
    }
    fn read_line(&mut self) -> std::io::Result<Option<String>> {
        self.inner.read_line()
    }
    fn args(&mut self) -> &[String] {
        self.inner.args()
    }
    fn env_var(&mut self, name: &str) -> Option<String> {
        self.inner.env_var(name)
    }
    fn fs_read_text(&mut self, path: &str) -> std::io::Result<String> {
        self.inner.fs_read_text(path)
    }
    fn fs_write_text(&mut self, path: &str, text: &str) -> std::io::Result<()> {
        self.inner.fs_write_text(path, text)
    }
    fn fs_read_bytes(&mut self, path: &str) -> std::io::Result<Vec<u8>> {
        self.inner.fs_read_bytes(path)
    }
    fn fs_write_bytes(&mut self, path: &str, bytes: &[u8]) -> std::io::Result<()> {
        self.inner.fs_write_bytes(path, bytes)
    }
    fn fs_exists(&mut self, path: &str) -> bool {
        self.inner.fs_exists(path)
    }
    fn fs_list_dir(&mut self, path: &str) -> std::io::Result<Vec<String>> {
        self.inner.fs_list_dir(path)
    }
    fn now_ms(&mut self) -> i64 {
        self.inner.now_ms()
    }
    fn sleep_ms(&mut self, ms: u64) {
        self.inner.sleep_ms(ms);
    }
    fn entropy(&mut self) -> u64 {
        self.inner.entropy()
    }
    fn request_exit(&mut self, code: u8) {
        self.inner.request_exit(code);
    }
    fn choose_task(&mut self, runnable: &[usize], event: u64) -> usize {
        assert_ne!(event, self.event, "the host stops");
        self.inner.choose_task(runnable, event)
    }
    fn choose_queued_task(
        &mut self,
        runnable: &std::collections::VecDeque<usize>,
        event: u64,
    ) -> usize {
        assert_ne!(event, self.event, "the host stops");
        self.inner.choose_queued_task(runnable, event)
    }
    fn effect_trace(&self) -> &[wizc::runtime::EffectEvent] {
        self.inner.effect_trace()
    }
    fn requested_exits(&self) -> &[u8] {
        self.inner.requested_exits()
    }
}

/// Runs a program to completion natively, then again under a host that stops
/// at scheduling event 4, while its child is resident at a yield, and drops the
/// machine from that panic. `exports_after_stop` counts the exports the
/// finished run makes after that point. Returns the counters teardown left.
#[cfg(not(target_family = "wasm"))]
fn torn_down_while_resident(
    source: &str,
    expected: &str,
    exports_after_stop: u64,
) -> wizc::memory::RuntimeCounters {
    let (session, program, native) = compiled(source);
    let vm = observe(&session, &program, None);
    let (observed, _) = transitions_of(source, "a resident task that finishes");
    assert_eq!(observed, vm);
    if !expected.is_empty() {
        assert_eq!(observed.stdout, expected);
    }
    // Counters turn the tree arena tier off, so the stopped run is compared
    // with a finished run on the same tier.
    wizc::memory::reset_runtime_counters();
    wizc::native::reset_transitions();
    assert_eq!(observe(&session, &program, Some(&native)), vm);
    let finished = wizc::native::transitions();
    wizc::memory::stop_runtime_counters();

    let main = session.checked.main_fn().expect("program main");
    wizc::memory::reset_runtime_counters();
    wizc::native::reset_transitions();
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = StopAt {
            inner: wizc::runtime::ProductionDriver::new(
                Vec::new(),
                wizc::interp::eval::TEST_SEED,
                &mut stdout,
                &mut stderr,
            ),
            event: 4,
        };
        let mut machine =
            wizc::vm::Vm::new_native(&program, &session.checked, &mut driver, &native)
                .expect("program matches its check");
        let _ = machine.call_named_fn(main);
    }));
    let transitions = wizc::native::transitions();
    let counters = wizc::memory::runtime_counters();
    wizc::memory::stop_runtime_counters();
    let payload = stopped.expect_err("the host stops mid-run");
    let message = payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .unwrap_or_default();
    assert!(message.contains("the host stops"), "{message}");
    // Stopped between yields of the child, whose state is not exported.
    assert!(transitions.yields >= 2, "{transitions:?}");
    assert!(transitions.yields < finished.yields, "{transitions:?}");
    assert_eq!(transitions.region_starts, finished.region_starts);
    assert_eq!(
        transitions.exports + exports_after_stop,
        finished.exports,
        "{transitions:?} {finished:?}"
    );
    assert_eq!(counters.live, 0, "{counters:?}");
    assert_eq!(counters.deferred, 0, "{counters:?}");
    assert_eq!(counters.unbudgeted_drained, 0, "{counters:?}");
    assert!(counters.max_deferred_batch <= 256, "{counters:?}");
    assert_eq!(counters.allocations, counters.logical_frees);

    assert_eq!(observe(&session, &program, Some(&native)), vm);
    counters
}

/// A machine dropped while a task's native state is resident at a yield, with
/// or without direct calls in flight, releases it with the rest of the
/// machine: nothing leaks and the next run on the thread is unaffected.
#[cfg(not(target_family = "wasm"))]
#[test]
fn tearing_down_a_vm_with_a_resident_task_releases_its_state() {
    torn_down_while_resident(
        include_str!(
            "fixtures/embedded/programs/memory/tearing_down_a_vm_with_a_resident_task_releases_its_state-01.wzi"
        ),
        "1199997\n",
        0,
    );
    torn_down_while_resident(
        include_str!(
            "fixtures/embedded/programs/memory/tearing_down_a_vm_with_a_resident_task_releases_its_state-02.wzi"
        ),
        "",
        0,
    );
}

/// The resident task holds a 2,000-deep chain, so teardown must retire it
/// through synthetic turns under the per-turn bound ([ADR-0140]). Only the
/// task's tail, which reads the chain on the VM, exports after the stop.
#[cfg(not(target_family = "wasm"))]
#[test]
fn tearing_down_a_vm_with_a_resident_task_retires_its_deep_value_through_bounded_turns() {
    let counters = torn_down_while_resident(
        include_str!(
            "fixtures/embedded/programs/memory/tearing_down_a_vm_with_a_resident_task_retires_its_deep_value_through_bounded_turns-01.wzi"
        ),
        "1199998\n",
        1,
    );
    assert!(counters.deferred_turns > 0, "{counters:?}");
    assert!(counters.deferred_drained > 0, "{counters:?}");
}

/// A send that is the last use of storage nothing else holds moves it; the
/// same send of a value the sender reads again copies it. Both programs print
/// the same thing, and only their cost reports differ: the runtime counters,
/// `explain-memory`, and the `large-send` lint that names the copying send.
#[test]
fn unique_and_aliased_sends_differ_only_in_cost() {
    let run = |source: &str| {
        let modules =
            vec![project::analyze_source("main", "main.wzi", source.to_string()).unwrap()];
        let session = Session::from_modules(modules, 0).unwrap();
        let lints: Vec<&str> = session
            .diagnostics()
            .unwrap()
            .iter()
            .map(|entry| entry.diagnostic.code)
            .collect();
        let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
        let mut output = Vec::new();
        wizc::memory::reset_runtime_counters();
        wizc::vm::run_main(
            &session.checked,
            &units,
            vec!["main.wzi".to_string()],
            wizc::interp::eval::TEST_SEED,
            &mut output,
        )
        .expect("the twin runs");
        let counters = wizc::memory::runtime_counters();
        wizc::memory::stop_runtime_counters();
        let report = wizc::memory::explain(&session).expect("the twin compiles");
        let sent: Vec<_> = report
            .iter()
            .flat_map(|entry| &entry.decisions)
            .filter(|decision| decision.kind == "sent")
            .map(|decision| (decision.place.clone(), decision.crossing))
            .collect();
        (String::from_utf8(output).unwrap(), counters, sent, lints)
    };
    let (unique, moved, unique_sent, unique_lints) = run(include_str!(
        "fixtures/embedded/programs/memory/unique_and_aliased_sends_differ_only_in_cost-01.wzi"
    ));
    let (aliased, copied, aliased_sent, aliased_lints) = run(include_str!(
        "fixtures/embedded/programs/memory/unique_and_aliased_sends_differ_only_in_cost-02.wzi"
    ));
    assert_eq!(unique, "499500\n");
    assert_eq!(aliased, unique);
    assert_eq!(
        (
            moved.crossing_moves,
            moved.crossing_copies,
            moved.crossing_promotes
        ),
        (1, 0, 0),
        "{moved:?}"
    );
    assert_eq!(
        (
            copied.crossing_moves,
            copied.crossing_copies,
            copied.crossing_promotes
        ),
        (0, 1, 0),
        "{copied:?}"
    );
    assert_eq!(unique_sent, [("xs".to_string(), Some("move-if-unshared"))]);
    assert_eq!(aliased_sent, [("xs".to_string(), Some("copy"))]);
    assert!(unique_lints.is_empty(), "{unique_lints:?}");
    assert_eq!(aliased_lints, ["large-send"]);
    for counters in [moved, copied] {
        assert_eq!(counters.live, 0, "{counters:?}");
        assert_eq!(counters.allocations, counters.logical_frees, "{counters:?}");
    }
}
