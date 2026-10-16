//! Structured concurrency: green threads on the VM.
//!
//! Scheduling here is deterministic (one thread, a FIFO ready queue, fuel
//! counted at call entries and loop back-edges) so every interleaving these
//! tests record is a fact about the design, not a race that happened to go one
//! way.

use wizc::interp::ModuleUnit;
use wizc::project::{self, ModuleData};
use wizc::vm;

fn units(modules: &[ModuleData]) -> Vec<ModuleUnit<'_>> {
    modules.iter().map(|m| m.unit()).collect()
}

/// Compiles and runs a program on the VM. Returns what it printed and the
/// rendered panic, if it had one.
fn run(source: &str) -> (String, String) {
    let source = source.to_string();
    std::thread::spawn(move || {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source).unwrap(),
        ])
        .unwrap();
        let syntax = modules[0].syntax_diagnostics();
        assert!(syntax.is_empty(), "{syntax:?}");
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(
            checked.module_tables()[0].diagnostics.is_empty(),
            "{:?}",
            checked.module_tables()[0].diagnostics
        );
        let units = units(&modules);
        let mut out = Vec::new();
        let panic = vm::run_main(
            &checked,
            &units,
            vec!["main.wzi".to_string()],
            wizc::interp::eval::TEST_SEED,
            &mut out,
        )
        .err()
        .unwrap_or_default();
        (String::from_utf8(out).expect("utf-8"), panic)
    })
    .join()
    .expect("no overflow")
}

fn output(source: &str) -> String {
    let (out, panic) = run(source);
    assert!(panic.is_empty(), "unexpected panic:\n{panic}");
    out
}

/// The diagnostics a program produces, without running it.
fn diagnostics(source: &str) -> Vec<String> {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    checked.module_tables()[0]
        .diagnostics
        .iter()
        .map(|d| format!("{}: {}", d.code, d.message))
        .collect()
}

#[test]
fn a_scope_joins_every_task_it_started() {
    let out = output(include_str!(
        "fixtures/embedded/programs/concurrency/a_scope_joins_every_task_it_started-01.wzi"
    ));
    assert_eq!(out, "child ran\nscope closed\n");
}

#[test]
fn tasks_start_parked_and_run_in_spawn_order() {
    let out = output(include_str!(
        "fixtures/embedded/programs/concurrency/tasks_start_parked_and_run_in_spawn_order-01.wzi"
    ));
    assert_eq!(out, "parent first\na\nb\n");
}

#[test]
fn join_returns_a_finished_task_without_parking() {
    let out = output(include_str!(
        "fixtures/embedded/programs/concurrency/join_returns_a_finished_task_without_parking-01.wzi"
    ));
    assert_eq!(out, "42 42\n");
}

#[test]
fn a_scope_returns_the_value_of_its_block() {
    let out = output(include_str!(
        "fixtures/embedded/programs/concurrency/a_scope_returns_the_value_of_its_block-01.wzi"
    ));
    assert_eq!(out, "42\n");
}

#[test]
fn a_return_out_of_a_scope_still_waits() {
    let out = output(include_str!(
        "fixtures/embedded/programs/concurrency/a_return_out_of_a_scope_still_waits-01.wzi"
    ));
    assert_eq!(out, "slow finished\n1\n");
}

#[test]
fn a_break_out_of_a_scope_still_waits() {
    let out = output(include_str!(
        "fixtures/embedded/programs/concurrency/a_break_out_of_a_scope_still_waits-01.wzi"
    ));
    assert_eq!(out, "round 1\nround 2\ndone\n");
}

#[test]
fn threads_are_preempted_by_fuel_not_by_yielding() {
    let out = output(include_str!(
        "fixtures/embedded/programs/concurrency/threads_are_preempted_by_fuel_not_by_yielding-01.wzi"
    ));
    assert_eq!(out, "a 1\nb 1\na 2\nb 2\n");
}

#[test]
fn a_failing_child_cancels_its_siblings_and_re_raises() {
    let (out, panic) = run(include_str!(
        "fixtures/embedded/programs/concurrency/a_failing_child_cancels_its_siblings_and_re_raises-01.wzi"
    ));
    assert_eq!(out, "");
    assert!(panic.starts_with("panic: child failed"), "{panic}");
    // The child's trace runs through the spawn site, so the report reads as
    // one story rather than starting nowhere.
    assert!(panic.contains("in boom at"), "{panic}");
    assert!(panic.contains("in main at"), "{panic}");
}

#[test]
fn a_spawned_constant_trap_unwinds_the_task() {
    let (out, panic) = run(include_str!(
        "fixtures/embedded/programs/concurrency/a_spawned_constant_trap_unwinds_the_task-01.wzi"
    ));
    assert_eq!(out, "");
    assert!(panic.starts_with("panic: division by zero"), "{panic}");
    assert!(panic.contains("main.wzi:1"), "{panic}");
}

#[test]
fn cancellation_reaches_a_thread_that_never_blocks() {
    let (out, panic) = run(include_str!(
        "fixtures/embedded/programs/concurrency/cancellation_reaches_a_thread_that_never_blocks-01.wzi"
    ));
    assert_eq!(out, "");
    assert!(panic.starts_with("panic: stop"), "{panic}");
}

/// Cancellation inside an argument arrives before exclusive access begins,
/// so the task closes its ledger exactly as it was.
#[test]
fn cancellation_during_argument_evaluation_writes_nothing_back() {
    let (out, panic) = run(include_str!(
        "fixtures/embedded/programs/concurrency/cancellation_during_argument_evaluation_writes_nothing_back-01.wzi"
    ));
    assert_eq!(out, "closed task [1]\n");
    assert!(panic.starts_with("panic: stop"), "{panic}");
}

/// Cancellation inside an update's replacement closes the base the update had
/// already taken, exactly once.
#[test]
fn cancellation_during_an_update_closes_its_base() {
    let (out, panic) = run(include_str!(
        "fixtures/embedded/programs/concurrency/cancellation_during_an_update_closes_its_base-01.wzi"
    ));
    assert_eq!(out, "closed task\n");
    assert!(panic.starts_with("panic: stop"), "{panic}");
}

#[test]
fn a_failure_reaches_a_parent_that_is_only_computing() {
    let (_, panic) = run(include_str!(
        "fixtures/embedded/programs/concurrency/a_failure_reaches_a_parent_that_is_only_computing-01.wzi"
    ));
    assert!(panic.starts_with("panic: stop"), "{panic}");
}

#[test]
fn a_nested_scope_fails_outward() {
    let (out, panic) = run(include_str!(
        "fixtures/embedded/programs/concurrency/a_nested_scope_fails_outward-01.wzi"
    ));
    assert_eq!(out, "");
    assert!(panic.starts_with("panic: deep"), "{panic}");
}

#[test]
fn one_local_passed_twice_keeps_its_borrowed_argument_alive() {
    let out = output(include_str!(
        "fixtures/embedded/programs/concurrency/one_local_passed_twice_keeps_its_borrowed_argument_alive-01.wzi"
    ));
    assert_eq!(out, "got 7\n");
}

#[test]
fn a_scope_failure_supersedes_a_delivered_channel_wake() {
    let (out, panic) = run(include_str!(
        "fixtures/embedded/programs/concurrency/a_scope_failure_supersedes_a_delivered_channel_wake-01.wzi"
    ));
    assert_eq!(out, "");
    assert!(panic.starts_with("panic: boom"), "{panic}");
}

#[test]
fn a_blocking_builtin_called_as_a_value_retries_cleanly() {
    let out = output(include_str!(
        "fixtures/embedded/programs/concurrency/a_blocking_builtin_called_as_a_value_retries_cleanly-01.wzi"
    ));
    assert_eq!(out, "got 41\n");
}

#[test]
fn a_rendezvous_send_waits_for_a_receiver() {
    let out = output(include_str!(
        "fixtures/embedded/programs/concurrency/a_rendezvous_send_waits_for_a_receiver-01.wzi"
    ));
    assert_eq!(out, "sent 1\ngot 1\nsent 2\ngot 2\nsent 3\ngot 3\n");
}

#[test]
fn a_buffered_channel_takes_its_capacity_before_parking() {
    let out = output(include_str!(
        "fixtures/embedded/programs/concurrency/a_buffered_channel_takes_its_capacity_before_parking-01.wzi"
    ));
    assert_eq!(
        out,
        "parent runs first
buffered 1
buffered 2
buffered 3
1 2 3
"
    );
}

#[test]
fn a_closed_channel_drains_then_reads_none() {
    let out = output(include_str!(
        "fixtures/embedded/programs/concurrency/a_closed_channel_drains_then_reads_none-01.wzi"
    ));
    assert_eq!(out, "Some(1) Some(2) None\n");
}

#[test]
fn sending_on_a_closed_channel_traps() {
    let (_, panic) = run(include_str!(
        "fixtures/embedded/programs/concurrency/sending_on_a_closed_channel_traps-01.wzi"
    ));
    assert!(
        panic.starts_with("panic: sent on a closed channel"),
        "{panic}"
    );
}

#[test]
fn a_negative_capacity_traps() {
    let (_, panic) = run(include_str!(
        "fixtures/embedded/programs/concurrency/a_negative_capacity_traps-01.wzi"
    ));
    assert!(
        panic.starts_with("panic: channel capacity -1 is negative"),
        "{panic}"
    );
}

#[test]
fn a_program_that_cannot_progress_says_so() {
    let (_, panic) = run(include_str!(
        "fixtures/embedded/programs/concurrency/a_program_that_cannot_progress_says_so-01.wzi"
    ));
    assert!(panic.starts_with("panic: every task is blocked"), "{panic}");
}

#[test]
fn a_callback_may_block_because_it_runs_on_the_wizzy_stack() {
    // `map` is a prelude function, not a builtin, so its callback runs on the
    // Wizzy stack and parks like anything else. This is the host-stack edge
    // that closed ([docs/design/concurrency.md]).
    let (out, panic) = run(include_str!(
        "fixtures/embedded/programs/concurrency/a_callback_may_block_because_it_runs_on_the_wizzy_stack-01.wzi"
    ));
    assert!(panic.is_empty(), "{panic}");
    assert_eq!(
        out,
        "[6]
"
    );
}

#[test]
fn sort_by_key_callbacks_may_suspend() {
    let (out, panic) = run(include_str!(
        "fixtures/embedded/programs/concurrency/sort_by_key_callbacks_may_suspend-01.wzi"
    ));
    assert!(panic.is_empty(), "{panic}");
    assert_eq!(out, "key 2 after 20\nkey 1 after 10\n[1, 2]\n");
}

#[test]
fn no_builtin_calls_back_into_wizzy_any_more() {
    // `Option.map` was the last one. It is a prelude function now, so its
    // callback runs on the Wizzy stack and parks like anything else: the
    // host-stack edge is closed rather than narrowed.
    let (out, panic) = run(include_str!(
        "fixtures/embedded/programs/concurrency/no_builtin_calls_back_into_wizzy_any_more-01.wzi"
    ));
    assert!(panic.is_empty(), "{panic}");
    assert_eq!(
        out,
        "Some(6)
"
    );
}

#[test]
fn spawn_needs_a_scope() {
    let found = diagnostics(include_str!(
        "fixtures/embedded/programs/concurrency/spawn_needs_a_scope-01.wzi"
    ));
    assert_eq!(
        found,
        vec!["spawn-outside-scope: `spawn` needs an enclosing `scope`".to_string()]
    );
}

#[test]
fn a_closure_body_is_its_own_place_to_run() {
    let found = diagnostics(include_str!(
        "fixtures/embedded/programs/concurrency/a_closure_body_is_its_own_place_to_run-01.wzi"
    ));
    assert!(
        found.iter().any(|d| d.starts_with("spawn-outside-scope")),
        "{found:?}"
    );
}

#[test]
fn spawn_absorbs_what_the_spawned_body_does() {
    let found = diagnostics(include_str!(
        "fixtures/embedded/programs/concurrency/spawn_absorbs_what_the_spawned_body_does-01.wzi"
    ));
    assert!(
        found.iter().any(|d| d.starts_with("missing-effect")),
        "{found:?}"
    );
}

#[test]
fn spawned_callbacks_cannot_share_captured_mutation() {
    let found = diagnostics(include_str!(
        "fixtures/embedded/programs/concurrency/spawned_callbacks_cannot_share_captured_mutation-01.wzi"
    ));
    assert!(
        found.iter().any(|d| d.starts_with("escaping-capture")),
        "{found:?}"
    );
}

#[test]
fn a_task_handle_has_no_derived_traits() {
    let found = diagnostics(include_str!(
        "fixtures/embedded/programs/concurrency/a_task_handle_has_no_derived_traits-01.wzi"
    ));
    assert!(!found.is_empty(), "a task is not showable");
}

#[test]
fn a_task_is_not_a_constant() {
    let found = diagnostics(include_str!(
        "fixtures/embedded/syntax-errors/concurrency/a_task_is_not_a_constant-01.wzi"
    ));
    assert!(!found.is_empty(), "a scope is not a constant expression");
}

#[test]
fn a_failing_task_cancels_what_it_started_itself() {
    let (out, panic) = run(include_str!(
        "fixtures/embedded/programs/concurrency/a_failing_task_cancels_what_it_started_itself-01.wzi"
    ));
    // Nothing a dying task started may outlive the frame that started it.
    assert_eq!(out, "");
    assert!(panic.starts_with("panic: boom"), "{panic}");
}

/// What one run showed: its output and its rendered failure.
#[cfg(not(target_family = "wasm"))]
#[derive(Debug, PartialEq)]
struct Observed {
    stdout: String,
    failure: Option<String>,
}

/// Runs a program on the VM and natively, which must agree, and returns the
/// native run with the native transitions it made.
#[cfg(not(target_family = "wasm"))]
fn native_transitions(source: &str) -> (Observed, wizc::native::NativeTransitions) {
    let (observed, transitions, _) =
        native_run(source, wizc::execution::ExecutionProfile::default());
    (observed, transitions)
}

/// Runs a program on the VM and natively under `profile`, each with memory
/// counters, which must agree on what they show, and returns the native run
/// with its transitions and both runs' counters, VM first.
#[cfg(not(target_family = "wasm"))]
fn native_run(
    source: &str,
    profile: wizc::execution::ExecutionProfile,
) -> (
    Observed,
    wizc::native::NativeTransitions,
    [wizc::memory::RuntimeCounters; 2],
) {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let units = units(&modules);
    let program = vm::compile(&checked, &units).expect("program compiles");
    let native = wizc::native::NativeProgram::compile(&program).expect("program lowers natively");
    let main = checked.main_fn().expect("program main");
    native
        .require_native_hot_paths(&program, program.fn_body(main).expect("main body"))
        .expect("the hot path is native");
    let observe = |native: Option<&wizc::native::NativeProgram>| {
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
                Some(native) => vm::Vm::new_native_with_profile(
                    &program,
                    &checked,
                    &mut driver,
                    native,
                    profile,
                ),
                None => vm::Vm::new_with_profile(&program, &checked, &mut driver, profile),
            }
            .expect("program matches its check");
            machine
                .call_named_fn(main)
                .err()
                .map(|panic| wizc::interp::render_panic(&panic, &units))
        };
        assert!(stderr.is_empty());
        Observed {
            stdout: String::from_utf8(stdout).expect("utf-8 output"),
            failure,
        }
    };
    let on_vm = observe(None);
    wizc::native::reset_transitions();
    let natively = observe(Some(&native));
    let transitions = wizc::native::transitions();
    assert_eq!(natively, on_vm);
    let counted = |native: Option<&wizc::native::NativeProgram>| {
        wizc::memory::reset_runtime_counters();
        let observed = observe(native);
        let counters = wizc::memory::runtime_counters();
        wizc::memory::stop_runtime_counters();
        assert_eq!(observed, on_vm);
        counters
    };
    let counters = [counted(None), counted(Some(&native))];
    (natively, transitions, counters)
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_spawns_do_not_export_their_parent() {
    let (observed, transitions) = native_transitions(include_str!(
        "fixtures/embedded/programs/concurrency/native_spawns_do_not_export_their_parent-01.wzi"
    ));
    assert_eq!(observed.stdout, "5000050000\n");
    assert_eq!(observed.failure, None);
    assert_eq!(transitions.spawn_exits, 0, "{transitions:?}");
    // The parent exports once, at the fallback that leaves its scope.
    assert_eq!(transitions.exports, 1, "{transitions:?}");

    let (observed, transitions) = native_transitions(include_str!(
        "fixtures/embedded/programs/concurrency/native_spawns_do_not_export_their_parent-02.wzi"
    ));
    assert_eq!(observed.stdout, "");
    let failure = observed.failure.expect("one child divides by zero");
    assert!(
        failure.starts_with("panic: division by zero\n"),
        "{failure}"
    );
    assert_eq!(transitions.spawn_exits, 0, "{transitions:?}");
    assert_eq!(transitions.exports, 2, "{transitions:?}");
}

/// A parent that traps, or is refused a call, in the same chunk as its native
/// spawns: the parent never yields and no child runs a native first chunk, so
/// the failure falls in the chunk that queued them. The queued children are
/// registered before the failure and cancelled with the parent's scope, as on
/// the VM; that each root permit is retired exactly once is checked by the
/// scheduler's own assertions when it frees each task.
#[cfg(not(target_family = "wasm"))]
#[test]
fn a_parent_that_fails_after_native_spawns_cancels_its_queued_children() {
    let (observed, transitions, _) = native_run(
        include_str!(
            "fixtures/embedded/programs/concurrency/a_parent_that_fails_after_native_spawns_cancels_its_queued_children-01.wzi"
        ),
        wizc::execution::ExecutionProfile::default(),
    );
    assert_eq!(observed.stdout, "");
    let failure = observed.failure.expect("the parent divides by zero");
    assert!(
        failure.starts_with("panic: division by zero\n"),
        "{failure}"
    );
    assert_eq!(transitions.spawn_exits, 0, "{transitions:?}");
    assert_eq!(transitions.yields, 0, "{transitions:?}");
    assert_eq!(transitions.closure_starts, 0, "{transitions:?}");

    let (observed, transitions, _) = native_run(
        include_str!(
            "fixtures/embedded/programs/concurrency/a_parent_that_fails_after_native_spawns_cancels_its_queued_children-02.wzi"
        ),
        depth_profile(8),
    );
    assert_eq!(observed.stdout, "");
    let failure = observed.failure.expect("the parent is refused a call");
    assert!(
        failure.starts_with("resource limit reached: guest-call-depth (limit 8, attempted 9)\n"),
        "{failure}"
    );
    assert_eq!(transitions.spawn_exits, 0, "{transitions:?}");
    assert_eq!(transitions.yields, 0, "{transitions:?}");
    assert_eq!(transitions.closure_starts, 0, "{transitions:?}");
}

/// A child whose first chunk, run before the child has a frame, is refused a
/// call reports the VM's resource limit; its success counterpart finishes.
#[cfg(not(target_family = "wasm"))]
#[test]
fn a_resource_limit_in_a_childs_first_chunk_matches_the_vm() {
    let (observed, transitions, _) = native_run(
        include_str!(
            "fixtures/embedded/programs/concurrency/a_resource_limit_in_a_childs_first_chunk_matches_the_vm-01.wzi"
        ),
        depth_profile(16),
    );
    assert_eq!(observed.stdout, "11\n");
    assert_eq!(observed.failure, None);
    assert_eq!(transitions.spawn_exits, 0, "{transitions:?}");
    assert_eq!(transitions.closure_starts, 1, "{transitions:?}");

    let (observed, transitions, _) = native_run(
        include_str!(
            "fixtures/embedded/programs/concurrency/a_resource_limit_in_a_childs_first_chunk_matches_the_vm-02.wzi"
        ),
        depth_profile(16),
    );
    assert_eq!(observed.stdout, "");
    let failure = observed.failure.expect("the child is refused a call");
    assert!(
        failure.starts_with("resource limit reached: guest-call-depth (limit 16, attempted 17)\n"),
        "{failure}"
    );
    assert_eq!(transitions.spawn_exits, 0, "{transitions:?}");
    assert_eq!(transitions.closure_starts, 1, "{transitions:?}");
}

/// Children whose first chunks run natively and call bodies that build and
/// drop trees, with and without a failing child, keep every deferred drop within
/// the scheduler's per-turn budget ([ADR-0018]), as on the VM. The drops happen
/// where the counted runs leave compiled code, which they do before a tree is
/// built; no drop inside a native first chunk is known, so the first chunk's
/// heap context is defensive and this test checks the budget, not that need.
#[cfg(not(target_family = "wasm"))]
#[test]
fn a_childs_first_chunk_drops_within_the_deferred_budget() {
    let within_budget = |counters: &wizc::memory::RuntimeCounters| {
        assert!(counters.deferred_enqueued > 0, "{counters:?}");
        assert!(counters.max_deferred_batch <= 256, "{counters:?}");
        assert_eq!(counters.unbudgeted_drained, 0, "{counters:?}");
        assert_eq!(counters.deferred, 0, "{counters:?}");
        assert_eq!(counters.live, 0, "{counters:?}");
    };
    let (observed, transitions, [vm, native]) = native_run(
        include_str!(
            "fixtures/embedded/programs/concurrency/a_childs_first_chunk_drops_within_the_deferred_budget-01.wzi"
        ),
        wizc::execution::ExecutionProfile::default(),
    );
    assert_eq!(observed.stdout, "268419068\n");
    assert_eq!(observed.failure, None);
    assert_eq!(transitions.closure_starts, 8, "{transitions:?}");
    within_budget(&vm);
    within_budget(&native);

    let (observed, transitions, [vm, native]) = native_run(
        include_str!(
            "fixtures/embedded/programs/concurrency/a_childs_first_chunk_drops_within_the_deferred_budget-02.wzi"
        ),
        wizc::execution::ExecutionProfile::default(),
    );
    assert!(transitions.closure_starts > 0, "{transitions:?}");
    let failure = observed.failure.expect("one child divides by zero");
    assert!(
        failure.starts_with("panic: division by zero\n"),
        "{failure}"
    );
    within_budget(&vm);
    within_budget(&native);
}

#[cfg(not(target_family = "wasm"))]
fn depth_profile(max_call_depth: u32) -> wizc::execution::ExecutionProfile {
    wizc::execution::ExecutionOptions { max_call_depth }
        .validate()
        .expect("a supported profile")
}
