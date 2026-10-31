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
    run_on(source, vm::run_main)
}

/// The rendered panic of a program run on the tree walker.
fn walk(source: &str) -> String {
    run_on(source, wizc::interp::run_main).1
}

type RunMain = fn(
    &wizc::check::Checked,
    &[ModuleUnit<'_>],
    Vec<String>,
    u64,
    &mut dyn std::io::Write,
) -> Result<(), String>;

fn run_on(source: &str, run_main: RunMain) -> (String, String) {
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
        let panic = run_main(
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

/// Cancellation that reaches a task while a derived JSON codec is reading
/// closes the resource the task held, exactly once.
#[test]
fn cancellation_during_a_json_read_closes_what_its_task_held() {
    let (out, panic) = run(include_str!(
        "fixtures/embedded/programs/concurrency/cancellation_during_a_json_read_closes_what_its_task_held-01.wzi"
    ));
    assert_eq!(out, "closed task\n");
    assert!(panic.starts_with("panic: stop"), "{panic}");
}

/// A channel drain written as `while let` ends when the channel does, and a
/// cancelled `while let` closes the resource its pass held before the failure
/// re-raises ([ADR-0136]).
#[test]
fn a_while_let_drain_cleans_up_and_cancels_like_a_loop() {
    let (out, panic) = run(include_str!(
        "fixtures/embedded/programs/concurrency/a_while_let_drain_cleans_up_and_cancels_like_a_loop-01.wzi"
    ));
    assert_eq!(out, "received 1\nreceived 3\ntotal 4\nreleased turn 1\n");
    assert!(panic.starts_with("panic: stop"), "{panic}");
}

/// Cancellation inside an arm whose `_` already closed its resource closes
/// nothing a second time.
#[test]
fn cancellation_after_a_wildcard_keeps_the_early_close() {
    let (out, panic) = run(include_str!(
        "fixtures/embedded/programs/concurrency/cancellation_after_a_wildcard_keeps_the_early_close-01.wzi"
    ));
    assert_eq!(out, "closed early\ntask in arm\n");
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

/// `send`, `receive` and `join` close a payload they are left holding, so like
/// every operation whose cleanup depends on its type argument they are called,
/// not passed as values.
#[test]
fn payload_operations_are_called_not_passed() {
    let found = diagnostics(include_str!(
        "fixtures/embedded/programs/concurrency/payload_operations_are_called_not_passed-01.wzi"
    ));
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].starts_with(
            "effect-polymorphic-value: `send` forwards parameter-dependent cleanup effects"
        ),
        "{found:?}"
    );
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
#[derive(Debug, PartialEq, Eq)]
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

/// The ownership-transition model of a task handoff ([ADR-0132]). It imports
/// nothing from the runtime: it states the protocol as a four-state machine,
/// checks its invariants over every bounded interleaving, and predicts what
/// the runtime fixtures below must print.
mod handoff_model {
    use std::collections::HashSet;

    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
    pub(crate) enum State {
        SenderOwned,
        InFlight,
        ReceiverOwned,
        Retired,
    }

    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
    pub(crate) enum Owner {
        Sender,
        Store,
        Receiver,
        /// The scope that started a task owns its result until a join takes
        /// it or the scope exits.
        Scope,
    }

    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
    pub(crate) enum Handoff {
        /// A channel of capacity zero: the store is the waiting receiver's
        /// delivery, which only that receiver can take.
        Rendezvous,
        /// A channel with room: the store is its buffer.
        Buffered,
        /// A value a spawned task captures: the store is the pending task.
        SpawnArgument,
        /// A spawned task's result: the store is the scope that started it.
        TaskResult,
    }

    pub(crate) const HANDOFFS: [Handoff; 4] = [
        Handoff::Rendezvous,
        Handoff::Buffered,
        Handoff::SpawnArgument,
        Handoff::TaskResult,
    ];

    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
    pub(crate) enum Party {
        Sender,
        Receiver,
    }

    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
    pub(crate) enum Event {
        /// The store accepts the value: a send completes, a spawn registers
        /// its task, a task returns.
        Commit,
        /// The receiving side takes it: a receive returns, the task starts,
        /// a join returns.
        Take,
        /// Its owner closes it on purpose.
        Close,
        Cancel(Party),
        Panic(Party),
        /// The channel closes.
        ChannelClose,
        /// The store refuses the value: a send on a closed channel, a spawn
        /// refused admission.
        Reject,
        /// The store's last reference goes: a channel's last handle dropped.
        Abandon,
        /// The scope that started the task exits, after its children and,
        /// on every exit, after the owners its body acquired.
        ScopeExit,
    }

    pub(crate) const EVENTS: [Event; 11] = [
        Event::Commit,
        Event::Take,
        Event::Close,
        Event::Cancel(Party::Sender),
        Event::Cancel(Party::Receiver),
        Event::Panic(Party::Sender),
        Event::Panic(Party::Receiver),
        Event::ChannelClose,
        Event::Reject,
        Event::Abandon,
        Event::ScopeExit,
    ];

    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
    pub(crate) struct Machine {
        pub handoff: Handoff,
        pub state: State,
        pub closed: bool,
        /// Which side is gone: a failed or finished party owns nothing more.
        pub sender_live: bool,
        pub receiver_live: bool,
        pub discharges: u32,
        pub closer: Option<Owner>,
    }

    impl Machine {
        pub(crate) fn new(handoff: Handoff) -> Self {
            Self {
                handoff,
                state: State::SenderOwned,
                closed: false,
                sender_live: true,
                receiver_live: true,
                discharges: 0,
                closer: None,
            }
        }

        pub(crate) fn owner(&self) -> Option<Owner> {
            match self.state {
                State::SenderOwned => Some(Owner::Sender),
                State::InFlight => Some(self.store()),
                State::ReceiverOwned => Some(Owner::Receiver),
                State::Retired => None,
            }
        }

        fn store(&self) -> Owner {
            match self.handoff {
                Handoff::TaskResult => Owner::Scope,
                _ => Owner::Store,
            }
        }

        fn retire(&mut self, by: Owner) {
            self.state = State::Retired;
            self.discharges += 1;
            self.closer = Some(by);
        }

        /// Whether the protocol lets `event` happen now.
        pub(crate) fn admits(&self, event: Event) -> bool {
            let channel = matches!(self.handoff, Handoff::Rendezvous | Handoff::Buffered);
            match event {
                Event::Commit => {
                    self.state == State::SenderOwned
                        && self.sender_live
                        && !(channel && self.closed)
                        // A rendezvous completes only into a waiting receiver.
                        && (self.handoff != Handoff::Rendezvous || self.receiver_live)
                }
                Event::Take => self.state == State::InFlight && self.receiver_live,
                Event::Close => self.state == State::ReceiverOwned && self.receiver_live,
                Event::Cancel(Party::Sender) | Event::Panic(Party::Sender) => self.sender_live,
                Event::Cancel(Party::Receiver) | Event::Panic(Party::Receiver) => {
                    self.receiver_live
                }
                Event::ChannelClose => channel && !self.closed,
                Event::Reject => {
                    self.state == State::SenderOwned
                        && self.sender_live
                        && match self.handoff {
                            Handoff::Rendezvous | Handoff::Buffered => self.closed,
                            Handoff::SpawnArgument => true,
                            Handoff::TaskResult => false,
                        }
                }
                Event::Abandon => {
                    self.state == State::InFlight
                        && match self.handoff {
                            // The delivery belongs to its receiver, which is
                            // the one thing that can end it.
                            Handoff::Rendezvous => false,
                            Handoff::Buffered => true,
                            // Dropping a task handle leaves the result with its scope.
                            Handoff::SpawnArgument | Handoff::TaskResult => false,
                        }
                }
                Event::ScopeExit => {
                    self.handoff == Handoff::TaskResult && self.state != State::SenderOwned
                }
            }
        }

        pub(crate) fn step(&mut self, event: Event) {
            assert!(self.admits(event), "{self:?} does not admit {event:?}");
            match (self.state, event) {
                (State::SenderOwned, Event::Commit) => self.state = State::InFlight,
                (State::SenderOwned, Event::Reject) => {
                    self.sender_live = false;
                    self.retire(Owner::Sender);
                }
                (
                    State::SenderOwned,
                    Event::Cancel(Party::Sender) | Event::Panic(Party::Sender),
                ) => {
                    self.sender_live = false;
                    self.retire(Owner::Sender);
                }
                (State::InFlight, Event::Take) => self.state = State::ReceiverOwned,
                (State::InFlight, Event::Abandon) => self.retire(Owner::Store),
                (State::InFlight, Event::ScopeExit) => self.retire(Owner::Scope),
                (_, Event::ScopeExit) => {}
                // A delivery the receiver never took, and a task that never
                // started, are closed by the receiving side as it unwinds.
                (
                    State::InFlight,
                    Event::Cancel(Party::Receiver) | Event::Panic(Party::Receiver),
                ) if matches!(self.handoff, Handoff::Rendezvous | Handoff::SpawnArgument) => {
                    self.receiver_live = false;
                    self.retire(Owner::Store);
                }
                (State::ReceiverOwned, Event::Close) => self.retire(Owner::Receiver),
                (
                    State::ReceiverOwned,
                    Event::Cancel(Party::Receiver) | Event::Panic(Party::Receiver),
                ) => {
                    self.receiver_live = false;
                    self.retire(Owner::Receiver);
                }
                (_, Event::ChannelClose) => self.closed = true,
                (_, Event::Cancel(Party::Sender) | Event::Panic(Party::Sender)) => {
                    self.sender_live = false;
                }
                (_, Event::Cancel(Party::Receiver) | Event::Panic(Party::Receiver)) => {
                    self.receiver_live = false;
                }
                (state, event) => unreachable!("{state:?} admitted {event:?}"),
            }
            self.check();
        }

        /// Exactly one owner until the value retires, and one discharge after.
        pub(crate) fn check(&self) {
            match self.state {
                State::Retired => {
                    assert_eq!(self.discharges, 1, "{self:?}");
                    assert!(self.owner().is_none());
                }
                _ => {
                    assert_eq!(self.discharges, 0, "{self:?}");
                    assert!(self.owner().is_some());
                }
            }
        }

        /// The termination protocol: every party and store that still exists
        /// retires, and whatever it owns is closed by it.
        pub(crate) fn quiesce(&mut self) {
            match self.state {
                State::SenderOwned => self.retire(Owner::Sender),
                State::InFlight => self.retire(self.store()),
                State::ReceiverOwned => self.retire(Owner::Receiver),
                State::Retired => {}
            }
            self.sender_live = false;
            self.receiver_live = false;
            self.check();
        }

        /// Whether a failure of `party` is visible: the sender until its
        /// commit, the receiver until it closes the value. A spawned
        /// receiver runs only once it has taken the value.
        fn observed(&self, party: Party) -> bool {
            match party {
                Party::Sender => self.state == State::SenderOwned,
                Party::Receiver => match self.state {
                    State::ReceiverOwned => true,
                    _ if self.handoff == Handoff::SpawnArgument => false,
                    State::Retired => self.closer != Some(Owner::Receiver),
                    _ => true,
                },
            }
        }

        /// What a guest program can see of the run: ownership and its close,
        /// each party that unwinds, the channel closing, and the run's
        /// outcome. The store is invisible.
        pub(crate) fn observable(handoff: Handoff, events: &[Event]) -> (Vec<Seen>, Outcome) {
            let mut machine = Self::new(handoff);
            let mut seen = vec![Seen::SenderOwns];
            let mut outcome = Outcome::Finished;
            for &event in events {
                let failing = match event {
                    Event::Cancel(party) | Event::Panic(party) => Some(party),
                    Event::Reject => Some(Party::Sender),
                    _ => None,
                }
                .filter(|&party| machine.observed(party));
                let before = machine.state;
                machine.step(event);
                match machine.state {
                    State::ReceiverOwned if before != State::ReceiverOwned => {
                        seen.push(Seen::ReceiverOwns);
                    }
                    State::Retired if before != State::Retired => seen.push(Seen::Retired),
                    _ => {}
                }
                if event == Event::ChannelClose {
                    seen.push(Seen::ChannelClosed);
                }
                seen.extend(failing.map(Seen::Unwound));
                if outcome == Outcome::Finished {
                    outcome = match event {
                        Event::Panic(party) => Outcome::Panicked(party),
                        Event::Cancel(_) => Outcome::Bystander,
                        Event::Reject => Outcome::Rejected,
                        _ => Outcome::Finished,
                    };
                }
            }
            if machine.state != State::Retired {
                seen.push(Seen::Retired);
            }
            machine.quiesce();
            (seen, outcome)
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub(crate) enum Seen {
        SenderOwns,
        ReceiverOwns,
        Retired,
        Unwound(Party),
        ChannelClosed,
    }

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub(crate) enum Outcome {
        Finished,
        Panicked(Party),
        /// A task outside the handoff panicked, and the cancellation it
        /// caused is the run's first failure.
        Bystander,
        Rejected,
    }

    /// Every admitted interleaving up to `depth` events, followed by
    /// quiescence. Returns the distinct reachable machines.
    pub(crate) fn explore(handoff: Handoff, depth: usize) -> HashSet<Machine> {
        let mut reached = HashSet::new();
        let mut frontier = vec![Machine::new(handoff)];
        for _ in 0..=depth {
            let mut next = Vec::new();
            for machine in frontier {
                machine.check();
                let mut done = machine;
                done.quiesce();
                assert_eq!(done.discharges, 1);
                if !reached.insert(machine) {
                    continue;
                }
                for event in EVENTS {
                    if machine.admits(event) {
                        let mut stepped = machine;
                        stepped.step(event);
                        next.push(stepped);
                    }
                }
            }
            frontier = next;
        }
        reached
    }
}

#[test]
fn the_handoff_model_keeps_one_owner_and_one_discharge_over_every_interleaving() {
    use handoff_model::{HANDOFFS, State, explore};
    for handoff in HANDOFFS {
        let reached = explore(handoff, 6);
        assert_eq!(
            reached,
            explore(handoff, 7),
            "{handoff:?} reaches new machines past depth 6"
        );
        for state in [
            State::SenderOwned,
            State::InFlight,
            State::ReceiverOwned,
            State::Retired,
        ] {
            assert!(
                reached.iter().any(|machine| machine.state == state),
                "{handoff:?} never reaches {state:?}"
            );
        }
        assert!(
            reached
                .iter()
                .filter(|machine| machine.state == State::Retired)
                .all(|machine| machine.discharges == 1 && machine.closer.is_some()),
            "{handoff:?}"
        );
    }
}

/// Each fixture runs one interleaving of a handoff on the VM. What it prints
/// and how it ends, a sender's and a receiver's ownership, the one close, each
/// party's guard closed as it unwinds and whose panic ended the run, is what
/// the model predicts a program can see of that interleaving. No two claims
/// for one handoff predict the same run.
#[test]
fn handoffs_follow_the_ownership_model() {
    use Event::*;
    use Handoff::*;
    use handoff_model::{Event, Handoff, Machine, Outcome, Party, Seen};
    const FIXTURES: [(&str, Handoff, &[Event]); 24] = [
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-01.wzi"
            ),
            Rendezvous,
            &[Commit, Take, Close],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-02.wzi"
            ),
            Rendezvous,
            &[Commit, Cancel(Party::Receiver)],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-03.wzi"
            ),
            Rendezvous,
            &[Cancel(Party::Sender)],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-04.wzi"
            ),
            Rendezvous,
            &[ChannelClose, Reject],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-05.wzi"
            ),
            Buffered,
            &[Commit, Take, Close],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-06.wzi"
            ),
            Buffered,
            &[Commit, Abandon],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-07.wzi"
            ),
            Buffered,
            &[ChannelClose, Reject],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-08.wzi"
            ),
            Buffered,
            &[Commit, Take, Panic(Party::Receiver)],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-09.wzi"
            ),
            Buffered,
            &[Commit, ChannelClose, Take, Close],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-10.wzi"
            ),
            SpawnArgument,
            &[Commit, Take, Close],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-11.wzi"
            ),
            SpawnArgument,
            &[Commit, Cancel(Party::Receiver)],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-12.wzi"
            ),
            SpawnArgument,
            &[Commit, Take, Panic(Party::Receiver)],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-13.wzi"
            ),
            TaskResult,
            &[Commit, Take, Close],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-14.wzi"
            ),
            TaskResult,
            &[Commit, ScopeExit],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-15.wzi"
            ),
            TaskResult,
            &[Commit, ScopeExit],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-16.wzi"
            ),
            TaskResult,
            &[Panic(Party::Sender), Cancel(Party::Receiver)],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-17.wzi"
            ),
            TaskResult,
            &[Commit, Cancel(Party::Receiver), ScopeExit],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-18.wzi"
            ),
            Rendezvous,
            &[Commit, Panic(Party::Sender), Cancel(Party::Receiver)],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-19.wzi"
            ),
            Buffered,
            &[Cancel(Party::Sender)],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-20.wzi"
            ),
            Buffered,
            &[Panic(Party::Sender)],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-21.wzi"
            ),
            Buffered,
            &[Commit, Cancel(Party::Receiver), Abandon],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-22.wzi"
            ),
            SpawnArgument,
            &[Cancel(Party::Sender)],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-23.wzi"
            ),
            Rendezvous,
            &[Commit, Take, Cancel(Party::Receiver)],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-24.wzi"
            ),
            SpawnArgument,
            &[Commit, Take, Cancel(Party::Receiver)],
        ),
    ];
    for (later, (_, handoff, events)) in FIXTURES.iter().enumerate() {
        for (earlier, (_, other, claimed)) in FIXTURES[..later].iter().enumerate() {
            if handoff == other && events != claimed {
                assert_ne!(
                    Machine::observable(*handoff, events),
                    Machine::observable(*handoff, claimed),
                    "fixtures {:02} and {:02} claim different events that look alike",
                    earlier + 1,
                    later + 1
                );
            }
        }
    }
    for (index, (source, handoff, events)) in FIXTURES.into_iter().enumerate() {
        let (out, failure) = run(source);
        let seen: Vec<Seen> = out
            .lines()
            .filter_map(|line| match line {
                "sender owns a" => Some(Seen::SenderOwns),
                "receiver owns a" => Some(Seen::ReceiverOwns),
                "retired a" => Some(Seen::Retired),
                "sender unwinds" => Some(Seen::Unwound(Party::Sender)),
                "receiver unwinds" => Some(Seen::Unwound(Party::Receiver)),
                "the channel is closed" => Some(Seen::ChannelClosed),
                _ => None,
            })
            .collect();
        let outcome = match failure.lines().next() {
            None => Outcome::Finished,
            Some("panic: boom") => Outcome::Bystander,
            Some("panic: sender fails") => Outcome::Panicked(Party::Sender),
            Some("panic: receiver fails") => Outcome::Panicked(Party::Receiver),
            Some("panic: sent on a closed channel") => Outcome::Rejected,
            Some(_) => panic!("fixture {:02}: {failure}", index + 1),
        };
        assert_eq!(
            (seen, outcome),
            Machine::observable(handoff, events),
            "fixture {:02}: {out}{failure}",
            index + 1
        );
    }
}

/// The native tier gives every handoff fixture the VM's answer, retirement of
/// a channel's last handle included.
#[cfg(not(target_family = "wasm"))]
#[test]
fn handoffs_agree_natively() {
    let fixtures = [
        include_str!(
            "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-02.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-03.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-04.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-05.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-06.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-07.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-08.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-09.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-10.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-11.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-12.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-13.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-14.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-15.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-16.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-17.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-18.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-19.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-20.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-21.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-22.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-23.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-24.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/a_value_left_in_a_channel_closes_in_the_task_that_drops_it_last-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/a_value_left_in_a_channel_closes_in_the_task_that_drops_it_last-02.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/a_cancelled_receive_closes_its_delivery_in_the_receiver-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/a_dropped_channel_closes_its_buffer_oldest_first-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/an_unjoined_task_result_closes_when_its_scope_exits-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/an_unjoined_task_result_closes_when_its_scope_exits-02.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/a_failing_scope_closes_its_unjoined_results_in_its_own_task-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/a_failing_scope_closes_its_unjoined_results_in_its_own_task-02.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/a_join_after_its_scope_exits_fails-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/a_scope_closes_its_leftover_results_in_spawn_order-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/a_scope_closes_its_leftover_results_in_spawn_order-02.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/a_scope_closes_its_leftover_results_in_spawn_order-03.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/a_scope_closes_its_leftover_results_in_spawn_order-04.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/a_scope_closes_its_leftover_results_in_spawn_order-05.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/a_scope_closes_its_leftover_results_in_spawn_order-06.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/a_scope_closes_its_leftover_results_in_spawn_order-07.wzi"
        ),
    ];
    let mut native_regions = 0;
    for source in fixtures {
        let source = source.to_string();
        let (vm, native, regions) = std::thread::spawn(move || {
            let modules = project::with_prelude(vec![
                project::analyze_source("main", "main.wzi", source).unwrap(),
            ])
            .unwrap();
            let checked = project::check_modules(&modules, 0).unwrap();
            assert!(!checked.has_errors());
            let units = units(&modules);
            let program = vm::compile(&checked, &units).expect("program compiles");
            let native = wizc::native::NativeProgram::compile(&program).expect("program lowers");
            let regions = program
                .bodies()
                .iter()
                .enumerate()
                .filter(|(index, body)| {
                    (0..body.code.len())
                        .any(|pc| native.supports_region(vm::code::BodyId(*index as u32), pc))
                })
                .count();
            let main = checked.main_fn().expect("program main");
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
                    let profile = wizc::execution::ExecutionProfile::default();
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
                Observed {
                    stdout: String::from_utf8(stdout).expect("utf-8 output"),
                    failure,
                }
            };
            (observe(None), observe(Some(&native)), regions)
        })
        .join()
        .expect("the fixture runs");
        assert_eq!(native, vm);
        native_regions += regions;
    }
    assert!(native_regions > 0, "no handoff fixture has a native region");
}

/// A value left in a channel is closed by the task that drops the channel's
/// last handle: the holder that lets go after `main`, or `main` once it has
/// joined the holder.
#[test]
fn a_value_left_in_a_channel_closes_in_the_task_that_drops_it_last() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/concurrency/a_value_left_in_a_channel_closes_in_the_task_that_drops_it_last-01.wzi"
        )),
        "main lets go
holder lets go
retired a
"
    );
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/concurrency/a_value_left_in_a_channel_closes_in_the_task_that_drops_it_last-02.wzi"
        )),
        "holder lets go
retired a
main lets go
"
    );
}

/// A channel dropped with several messages buffered closes them oldest first.
#[test]
fn a_dropped_channel_closes_its_buffer_oldest_first() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/concurrency/a_dropped_channel_closes_its_buffer_oldest_first-01.wzi"
        )),
        "retired a\nretired b\nretired c\nafter\n"
    );
}

/// A receive delivered a value and then cancelled by `exit` closes it in the
/// receiver: the sender has already let go and the receiver never took it.
#[test]
fn a_cancelled_receive_closes_its_delivery_in_the_receiver() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/concurrency/a_cancelled_receive_closes_its_delivery_in_the_receiver-01.wzi"
        )),
        "sender let go\nretired a\n"
    );
}

/// A result no join took belongs to the scope that started its task, which
/// closes it as it exits, in its own task: whether the handle went before the
/// task finished or after, the close comes at the end of the scope.
#[test]
fn an_unjoined_task_result_closes_when_its_scope_exits() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/concurrency/an_unjoined_task_result_closes_when_its_scope_exits-01.wzi"
        )),
        "main lets go\ntask finishes\nretired a\nafter\n"
    );
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/concurrency/an_unjoined_task_result_closes_when_its_scope_exits-02.wzi"
        )),
        "task finishes\nmain lets go\nafter\nretired a\nend\n"
    );
}

/// A scope that fails closes the results no join took in its own task as it
/// unwinds: after a child that finished first, and after waiting for a child
/// it had to cancel.
#[test]
fn a_failing_scope_closes_its_unjoined_results_in_its_own_task() {
    for source in [
        include_str!(
            "fixtures/embedded/programs/concurrency/a_failing_scope_closes_its_unjoined_results_in_its_own_task-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/a_failing_scope_closes_its_unjoined_results_in_its_own_task-02.wzi"
        ),
    ] {
        let (out, failure) = run(source);
        assert_eq!(out, "sender owns a\nretired a\n");
        assert!(failure.starts_with("panic: boom"), "{failure}");
    }
}

/// A scope closes every result no join took in spawn order on each way out:
/// its normal end, around results it joined, a child's failure, its own
/// panic, its cancellation by a failing sibling of its task, and `exit`.
/// Nested scopes left by one unwind close innermost first. The tree walker
/// refuses each program.
#[test]
fn a_scope_closes_its_leftover_results_in_spawn_order() {
    const THREE: &str = "opened a\nopened b\nopened c\nretired a\nretired b\nretired c\n";
    let cases = [
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_closes_its_leftover_results_in_spawn_order-01.wzi"
            ),
            format!("{THREE}after\n"),
            None,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_closes_its_leftover_results_in_spawn_order-02.wzi"
            ),
            "opened a\nopened b\nopened c\nopened d\nopened e\nretired d\nretired b\njoined\n\
             retired a\nretired c\nretired e\nafter\n"
                .to_string(),
            None,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_closes_its_leftover_results_in_spawn_order-03.wzi"
            ),
            THREE.to_string(),
            Some("panic: boom"),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_closes_its_leftover_results_in_spawn_order-04.wzi"
            ),
            THREE.to_string(),
            Some("panic: boom"),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_closes_its_leftover_results_in_spawn_order-05.wzi"
            ),
            THREE.to_string(),
            Some("panic: boom"),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_closes_its_leftover_results_in_spawn_order-06.wzi"
            ),
            THREE.to_string(),
            None,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_closes_its_leftover_results_in_spawn_order-07.wzi"
            ),
            "opened a\nopened b\nopened c\nopened d\nretired c\nretired d\nretired a\nretired b\n"
                .to_string(),
            Some("panic: boom"),
        ),
    ];
    for (source, expected, failure) in cases {
        let (out, panic) = run(source);
        assert_eq!(out, expected);
        match failure {
            Some(failure) => assert!(panic.starts_with(failure), "{panic}"),
            None => assert!(panic.is_empty(), "{panic}"),
        }
        let refused = walk(source);
        assert!(
            refused.starts_with(&format!("panic: {}", wizc::interp::VM_ONLY)),
            "{refused}"
        );
    }
}

/// A handle that leaves its scope where the checker cannot see it, through a
/// callback, finds its result closed: the join fails rather than closing it
/// a second time.
#[test]
fn a_join_after_its_scope_exits_fails() {
    let (out, failure) = run(include_str!(
        "fixtures/embedded/programs/concurrency/a_join_after_its_scope_exits_fails-01.wzi"
    ));
    assert_eq!(out, "kept 1\n");
    assert!(
        failure.starts_with("panic: joined a task after the scope that started it exited"),
        "{failure}"
    );
}

/// A task handle cannot outlive the scope that started its task: not as the
/// scope's value, nor in a binding declared outside it, assigned or pushed
/// to, nor returned, nor captured by a closure the scope hands out. A handle
/// kept, passed and joined inside its scope, or one from an outer scope, is
/// admitted.
#[test]
fn a_task_handle_cannot_outlive_its_scope() {
    const SCOPE: &str =
        "task-escapes-scope: the value of this `scope` holds a handle to a task it started";
    let binding = |name: &str| {
        format!(
            "task-escapes-scope: `{name}` outlives the scope that started this task, so it cannot hold its handle"
        )
    };
    let refused = [
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_task_handle_cannot_outlive_its_scope-01.wzi"
            ),
            SCOPE.to_string(),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_task_handle_cannot_outlive_its_scope-02.wzi"
            ),
            binding("kept"),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_task_handle_cannot_outlive_its_scope-03.wzi"
            ),
            binding("tasks"),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_task_handle_cannot_outlive_its_scope-04.wzi"
            ),
            "task-escapes-scope: this returns a task handle past the scope that started its task"
                .to_string(),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_task_handle_cannot_outlive_its_scope-05.wzi"
            ),
            SCOPE.to_string(),
        ),
    ];
    for (source, expected) in refused {
        assert_eq!(diagnostics(source), [expected]);
    }
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/concurrency/a_task_handle_cannot_outlive_its_scope-06.wzi"
        )),
        "8\n"
    );
}

/// Aggregates of resources cross like their parts, and a buffer or an
/// unjoined result that retires closes each leaf once, back to front.
#[test]
fn aggregates_cross_and_retire_leaf_by_leaf() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/concurrency/aggregates_cross_and_retire_leaf_by_leaf-01.wzi"
        )),
        "retired b\nretired a\nretired c\ntask took 1\nretired d\n"
    );
}

/// The `large-send` lint names a send of a bound collection the sender reads
/// again; a value made for the send, a scalar and a resource are not named.
#[test]
fn a_send_that_may_copy_an_unbounded_value_is_named() {
    assert_eq!(
        diagnostics(include_str!(
            "fixtures/embedded/programs/concurrency/a_send_that_may_copy_an_unbounded_value_is_named-01.wzi"
        )),
        [
            "large-send: this send may copy its `List<Int>`: the type has no size bound, and a send copies a value its sender can still use"
        ]
    );
}

/// A channel whose last handle goes in a drop large enough to be deferred
/// still closes its buffered message: the program's last frame drains its
/// deferred drops, a budget at a time, before it returns.
#[test]
fn a_buffered_message_left_in_a_deferred_drop_is_still_closed() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/concurrency/a_buffered_message_left_in_a_deferred_drop_is_still_closed-01.wzi"
        )),
        "end of main 5000\nretired deep\n"
    );
}
