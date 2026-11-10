//! `supervise`: a panic or resource limit in the body is a value for its supervisor, and nothing
//! else catches it. Every program runs again without `supervise` and ends the process with code 1.

use wizc::check::Checked;
use wizc::execution::{ExecutionOptions, ExecutionProfile};
use wizc::interp::{self, ModuleUnit, RunOutcome};
use wizc::project::{self, ModuleData};
use wizc::runtime::observations::{
    Backend, Collector, Kind, Limits, ObservedDriver, Supervision, Timing,
};
use wizc::runtime::{ProductionDriver, SimulationDriver};
use wizc::vm;

const REQUEST: [&str; 2] = [
    include_str!(
        "fixtures/embedded/programs/supervise/a_request_bug_ends_that_request_only-01.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/supervise/a_request_bug_ends_that_request_only-02.wzi"
    ),
];
const PLUGIN: [&str; 2] = [
    include_str!("fixtures/embedded/programs/supervise/a_plugin_panic_is_contained-01.wzi"),
    include_str!("fixtures/embedded/programs/supervise/a_plugin_panic_is_contained-02.wzi"),
];
const NESTED: [&str; 2] = [
    include_str!(
        "fixtures/embedded/programs/supervise/nested_supervisors_report_to_the_outer-01.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/supervise/nested_supervisors_report_to_the_outer-02.wzi"
    ),
];
const CLEANUP: [&str; 2] = [
    include_str!("fixtures/embedded/programs/supervise/cleanup_across_a_supervised_panic-01.wzi"),
    include_str!("fixtures/embedded/programs/supervise/cleanup_across_a_supervised_panic-02.wzi"),
];
const MOVED: [&str; 2] = [
    include_str!(
        "fixtures/embedded/programs/supervise/a_moved_resource_closes_once_when_the_supervisor_is_cancelled-01.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/supervise/a_moved_resource_closes_once_when_the_supervisor_is_cancelled-02.wzi"
    ),
];
const TAKEN: [&str; 2] = [
    include_str!(
        "fixtures/embedded/programs/supervise/a_supervised_body_closes_the_resource_it_took-01.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/supervise/a_supervised_body_closes_the_resource_it_took-02.wzi"
    ),
];
const CANCELLATION: [&str; 2] = [
    include_str!(
        "fixtures/embedded/programs/supervise/cancellation_reaches_a_supervised_body-01.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/supervise/cancellation_reaches_a_supervised_body-02.wzi"
    ),
];
const RESTART: [&str; 2] = [
    include_str!(
        "fixtures/embedded/programs/supervise/restart_exhausts_after_a_repeated_crash-01.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/supervise/restart_exhausts_after_a_repeated_crash-02.wzi"
    ),
];
const CAPTURES: [&str; 2] = [
    include_str!(
        "fixtures/embedded/programs/supervise/a_restarted_body_sees_the_values_it_captured-01.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/supervise/a_restarted_body_sees_the_values_it_captured-02.wzi"
    ),
];
const LIMIT: [&str; 2] = [
    include_str!("fixtures/embedded/programs/supervise/a_resource_limit_is_a_fault-01.wzi"),
    include_str!("fixtures/embedded/programs/supervise/a_resource_limit_is_a_fault-02.wzi"),
];
const CONVERT: [&str; 2] = [
    include_str!("fixtures/embedded/programs/supervise/a_fault_converts_through_try-01.wzi"),
    include_str!("fixtures/embedded/programs/supervise/a_fault_converts_through_try-02.wzi"),
];
const ACCESSORS: [&str; 2] = [
    include_str!("fixtures/embedded/programs/supervise/a_fault_answers_its_accessors-01.wzi"),
    include_str!("fixtures/embedded/programs/supervise/a_fault_answers_its_accessors-02.wzi"),
];

const SENDABLE: &str =
    include_str!("fixtures/embedded/programs/supervise/a_fault_is_sendable-01.wzi");
const NEVER: &str =
    include_str!("fixtures/embedded/programs/supervise/a_never_cannot_be_written-01.wzi");

const OUTER_FAILURE: &str = include_str!(
    "fixtures/embedded/programs/supervise/an_outer_failure_is_not_outlived_by_a_restart-01.wzi"
);

const SHIELDED: &str = include_str!(
    "fixtures/embedded/programs/supervise/cleanup_finishes_through_a_supervised_body-01.wzi"
);

const LEAVES: &str = include_str!(
    "fixtures/embedded/programs/supervise/return_and_try_leave_the_supervised_body-01.wzi"
);

const SHADOWED: &str = include_str!(
    "fixtures/embedded/programs/supervise/a_users_fault_and_accessor_names_shadow_the_builtins-01.wzi"
);

const LINEAR: [&str; 2] = [
    include_str!(
        "fixtures/embedded/programs/supervise/a_restarted_body_cannot_take_a_linear_value-01.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/supervise/a_restarted_body_cannot_take_a_linear_value-02.wzi"
    ),
];
const NOT_TRANSFER: &str =
    include_str!("fixtures/embedded/programs/supervise/a_supervised_value_must_be_transfer-01.wzi");
const NOT_A_RESTART: &str =
    include_str!("fixtures/embedded/programs/supervise/a_policy_must_be_a_restart-01.wzi");
const HUGE_LIMIT: &str = include_str!(
    "fixtures/embedded/programs/supervise/a_restart_limit_above_u32_is_a_panic-01.wzi"
);
const NEGATIVE_LIMIT: &str =
    include_str!("fixtures/embedded/programs/supervise/a_negative_restart_limit_is_a_panic-01.wzi");
const TREE_WALKER: &str =
    include_str!("fixtures/embedded/programs/supervise/the_tree_walker_refuses_supervise-01.wzi");
const EXIT: &str = include_str!("fixtures/embedded/programs/supervise/exit_is_not_a_fault-01.wzi");
const DEADLOCK: &str =
    include_str!("fixtures/embedded/programs/supervise/a_deadlock_is_not_a_fault-01.wzi");

struct Run {
    stdout: String,
    outcome: RunOutcome,
}

fn units(modules: &[ModuleData]) -> Vec<ModuleUnit<'_>> {
    modules.iter().map(ModuleData::unit).collect()
}

fn checked(source: &str) -> (Vec<ModuleData>, Checked) {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let diagnostics = &checked.module_tables()[0].diagnostics;
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    (modules, checked)
}

fn diagnostics(source: &str) -> Vec<String> {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    checked.module_tables()[0]
        .diagnostics
        .iter()
        .map(|diagnostic| format!("{}: {}", diagnostic.code, diagnostic.message))
        .collect()
}

fn run(source: &str, max_call_depth: Option<u32>) -> Run {
    let source = source.to_string();
    std::thread::spawn(move || {
        let (modules, checked) = checked(&source);
        let units = units(&modules);
        let launch = wizc::authority::Launch::unflagged(&checked);
        let profile = max_call_depth.map_or_else(ExecutionProfile::default, |max_call_depth| {
            ExecutionOptions { max_call_depth }.validate().unwrap()
        });
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let outcome = {
            let mut driver = ProductionDriver::new(
                vec!["main.wzi".to_string()],
                interp::eval::TEST_SEED,
                &mut stdout,
                &mut stderr,
            );
            vm::run_main_with_profile(&checked, &units, &launch, &mut driver, profile)
        };
        Run {
            stdout: String::from_utf8(stdout).expect("utf-8"),
            outcome,
        }
    })
    .join()
    .expect("no overflow")
}

fn supervised(pair: [&str; 2], max_call_depth: Option<u32>) -> String {
    let twin = run(pair[1], max_call_depth);
    assert_eq!(
        twin.outcome.code, 1,
        "the unsupervised twin ends the process"
    );
    let run = run(pair[0], max_call_depth);
    assert_eq!(
        run.outcome.code, 0,
        "a supervised fault is a value: {:?}\n{}",
        run.outcome.failure, run.stdout
    );
    run.stdout
}

fn twin_output(pair: [&str; 2]) -> (String, String) {
    let twin = run(pair[1], None);
    assert_eq!(twin.outcome.code, 1);
    (twin.stdout, twin.outcome.failure.expect("a failure text"))
}

fn lines(expected: &[&str]) -> String {
    expected.join("\n") + "\n"
}

#[test]
fn one_requests_bug_ends_that_request_only() {
    assert_eq!(
        supervised(REQUEST, None),
        lines(&[
            "request 0 -> 10",
            "request 1 -> 20",
            "request 2 -> 30",
            "request 3 failed: index 3 is out of bounds (length 3)",
            "request 4 failed: index 4 is out of bounds (length 3)",
        ])
    );
    let (output, _) = twin_output(REQUEST);
    assert_eq!(
        output,
        lines(&["request 0 -> 10", "request 1 -> 20", "request 2 -> 30"])
    );
}

#[test]
fn a_plugin_that_panics_is_contained() {
    assert_eq!(
        supervised(PLUGIN, None),
        lines(&[
            "1 -> 8",
            "1 -> 0",
            "5 -> 12",
            "5 -> plugin failed: division by zero",
            "9 -> 16",
            "9 -> 2",
        ])
    );
    let (output, _) = twin_output(PLUGIN);
    assert_eq!(output, lines(&["1 -> 8", "1 -> 0", "5 -> 12"]));
}

#[test]
fn nested_supervisors_report_to_the_outer() {
    assert_eq!(
        supervised(NESTED, None),
        lines(&[
            "run inner",
            "run inner",
            "inner gave up after 1 restart",
            "outer: crash inner, 0 restarts",
        ])
    );
    let (output, failure) = twin_output(NESTED);
    assert_eq!(output, "run inner\n");
    assert!(failure.starts_with("panic: crash inner"), "{failure}");
}

#[test]
fn a_supervised_panic_closes_in_reverse_order_and_suppresses_what_fails() {
    assert_eq!(
        supervised(CLEANUP, None),
        lines(&[
            "closing third",
            "closing second",
            "closing first",
            "fault: work failed",
            "suppressed: close failed second",
            "end",
        ])
    );
    let (output, failure) = twin_output(CLEANUP);
    assert_eq!(
        output,
        lines(&["closing third", "closing second", "closing first"])
    );
    assert!(
        failure.contains("suppressed panic: close failed second"),
        "{failure}"
    );
}

#[test]
fn a_supervised_body_closes_the_resource_it_took() {
    assert_eq!(
        supervised(TAKEN, None),
        lines(&["closing M", "fault: body failed", "5", "closing N"])
    );
    let (output, _) = twin_output(TAKEN);
    assert_eq!(output, "closing M\n");
}

#[test]
fn a_resource_moved_into_a_cancelled_supervisor_closes_once() {
    for source in MOVED {
        let run = run(source, None);
        assert_eq!(run.outcome.code, 1);
        assert_eq!(run.stdout, "closing L\n");
        assert!(
            run.outcome
                .failure
                .is_some_and(|failure| failure.starts_with("panic: sibling failed"))
        );
    }
}

#[test]
fn cancellation_reaches_a_supervised_body_and_is_not_converted() {
    let supervised = run(CANCELLATION[0], None);
    assert_eq!(supervised.outcome.code, 1);
    assert_eq!(supervised.stdout, "");
    assert!(
        supervised
            .outcome
            .failure
            .is_some_and(|failure| failure.starts_with("panic: sibling failed")),
        "the sibling's panic is the primary failure"
    );
    let (output, failure) = twin_output(CANCELLATION);
    assert_eq!(output, "");
    assert!(failure.starts_with("panic: sibling failed"), "{failure}");
}

#[test]
fn restart_runs_the_body_again_and_gives_up_after_its_limit() {
    assert_eq!(
        supervised(RESTART, None),
        lines(&[
            "run x",
            "run x",
            "run x",
            "restarts 2, incarnation 2",
            "panic: always x",
        ])
    );
    let (output, _) = twin_output(RESTART);
    assert_eq!(output, "run x\n");
}

#[test]
fn a_restarted_body_sees_the_values_it_captured() {
    assert_eq!(
        supervised(CAPTURES, None),
        lines(&[
            "attempt holds 2 entries",
            "attempt holds 2 entries",
            "attempt holds 2 entries",
            "gave up after 2, seed holds 1 entry",
        ])
    );
    let (output, _) = twin_output(CAPTURES);
    assert_eq!(output, "attempt holds 2 entries\n");
}

#[test]
fn a_resource_limit_is_a_fault_and_the_body_has_its_own_call_count() {
    let output = supervised(LIMIT, Some(64));
    assert!(
        output.starts_with("fresh count: 50\nlimit: true\n"),
        "{output}"
    );
    assert!(
        output.contains("resource limit reached: guest-call-depth (limit 64, attempted 65)"),
        "{output}"
    );
}

#[test]
fn a_fault_converts_through_try() {
    assert_eq!(
        supervised(CONVERT, None),
        lines(&["ok 2", "internal panic: n too big"])
    );
}

#[test]
fn a_fault_answers_its_accessors() {
    assert_eq!(
        supervised(ACCESSORS, None),
        lines(&[
            "kind panic: true",
            "message: index 7 is out of bounds (length 2)",
            "summary: panic: index 7 is out of bounds (length 2)",
            "site: true",
            "report: true",
            "incarnation 0, restarts 0",
            "suppressed 1",
            "  close failed h",
        ])
    );
}

#[test]
fn a_fault_is_sendable_nested_spawned_and_through_a_channel() {
    let run = run(SENDABLE, None);
    assert_eq!(run.outcome.code, 0, "{:?}", run.outcome.failure);
    assert_eq!(
        run.stdout,
        lines(&[
            "nested: fault boom",
            "spawned: fault boom",
            "received: panic: boom",
        ])
    );
}

#[test]
fn never_is_not_a_type_a_program_can_write() {
    let found = diagnostics(NEVER);
    assert!(
        found
            .iter()
            .any(|message| message.starts_with("unknown-type") && message.contains("`Never`")),
        "{found:?}"
    );
}

#[test]
fn a_failed_enclosing_scope_stops_a_restart_and_is_delivered_after_its_children_unwind() {
    let run = run(OUTER_FAILURE, None);
    assert_eq!(run.outcome.code, 1);
    assert_eq!(run.stdout, lines(&["serve", "slow 1 closed"]));
    assert!(
        run.outcome
            .failure
            .is_some_and(|failure| failure.starts_with("panic: b failed")
                && !failure.contains("serve failed")),
        "the contained body fault is not a suppressed failure"
    );
}

#[test]
fn a_cleanup_that_waits_in_supervise_finishes_when_its_task_is_cancelled() {
    let run = run(SHIELDED, None);
    assert_eq!(run.outcome.code, 1);
    assert_eq!(run.stdout, lines(&["working", "settled 7", "closed 7"]));
    assert!(
        run.outcome
            .failure
            .is_some_and(|failure| failure.starts_with("panic: sibling failed")),
    );
}

#[test]
fn the_observation_trace_numbers_each_incarnation() {
    let supervised = std::thread::spawn(|| {
        let (modules, checked) = checked(RESTART[0]);
        let units = units(&modules);
        let launch = wizc::authority::Launch::unflagged(&checked);
        let mut inner = SimulationDriver::new(47);
        let mut observed = ObservedDriver::new(
            &mut inner,
            Collector::new(
                &units,
                Backend::Vm,
                47,
                ExecutionProfile::default(),
                Timing::Logical,
                Limits::default(),
            ),
        );
        vm::run_main_with_driver(&checked, &units, &launch, &mut observed);
        observed
            .collector
            .events
            .iter()
            .filter_map(|event| match event.observation.kind {
                Kind::Supervised {
                    outcome,
                    incarnation,
                    restarts,
                } => Some((outcome, incarnation, restarts)),
                _ => None,
            })
            .collect::<Vec<_>>()
    })
    .join()
    .expect("no overflow");
    assert_eq!(
        supervised,
        vec![
            (Supervision::Restarted, 0, 1),
            (Supervision::Restarted, 1, 2),
            (Supervision::Returned, 2, 2),
        ]
    );
}

#[test]
fn return_and_try_leave_the_supervised_body_and_not_the_function() {
    let run = run(LEAVES, None);
    assert_eq!(run.outcome.code, 0, "{:?}", run.outcome.failure);
    assert_eq!(
        run.stdout,
        lines(&[
            "after the body",
            "110",
            "after the body",
            "Ok(3)",
            "after the body",
            "Err(\"not positive\")",
        ])
    );
}

#[test]
fn a_users_fault_type_and_accessor_names_shadow_the_compilers() {
    let run = run(SHADOWED, None);
    assert_eq!(run.outcome.code, 0, "{:?}", run.outcome.failure);
    assert_eq!(
        run.stdout,
        lines(&["11 message 10 summary 10 report 10 site 10", "12 13 14 15",])
    );
}

#[test]
fn a_restarted_body_cannot_take_a_linear_value() {
    let found = diagnostics(LINEAR[0]);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].starts_with("restart-needs-copy-captures"),
        "{found:?}"
    );
    assert_eq!(diagnostics(LINEAR[1]), Vec::<String>::new());
}

#[test]
fn a_supervised_value_must_be_transfer_and_a_policy_must_be_a_restart() {
    let found = diagnostics(NOT_TRANSFER);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].starts_with("missing-bound"), "{found:?}");
    assert!(
        found[0].contains("a supervised body hands its value"),
        "{found:?}"
    );
    let found = diagnostics(NOT_A_RESTART);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("`supervise` policy"), "{found:?}");
}

#[test]
fn a_restart_limit_outside_zero_to_u32_max_is_a_panic() {
    for (source, message) in [
        (NEGATIVE_LIMIT, "restart(limit:) needs a limit of 0 or more"),
        (
            HUGE_LIMIT,
            "restart(limit:) needs a limit of 4294967295 or less",
        ),
    ] {
        let run = run(source, None);
        assert_eq!(run.outcome.code, 1);
        assert!(
            run.outcome
                .failure
                .is_some_and(|failure| failure.contains(message))
        );
    }
}

#[test]
fn the_tree_walker_refuses_supervise_like_a_scope() {
    let (modules, checked) = checked(TREE_WALKER);
    let units = units(&modules);
    let launch = wizc::authority::Launch::unflagged(&checked);
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = ProductionDriver::new(
        Vec::new(),
        interp::eval::TEST_SEED,
        &mut stdout,
        &mut stderr,
    );
    let outcome = interp::run_main_with_driver(&checked, &units, &launch, &mut driver);
    assert_eq!(outcome.code, 1);
    assert!(
        outcome
            .failure
            .is_some_and(|failure| failure.contains(interp::VM_ONLY)),
        "the structured-concurrency refusal"
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn the_native_tier_refuses_a_function_with_supervise_and_the_vm_runs_it() {
    let source = REQUEST[0].to_string();
    std::thread::spawn(move || {
        let (modules, checked) = checked(&source);
        let units = units(&modules);
        let program = vm::compile(&checked, &units).expect("program compiles");
        let native = wizc::native::NativeProgram::compile(&program).expect("program lowers");
        let handle = checked
            .world()
            .fns
            .iter()
            .position(|function| function.name == "handle")
            .map(|index| wizc::check::types::FnId(index as u32))
            .expect("handle");
        assert!(!native.supports(program.fn_body(handle).expect("handle body")));
        let main = checked.main_fn().expect("main");
        let observe = |native: Option<&wizc::native::NativeProgram>| {
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            {
                let mut driver = ProductionDriver::new(
                    Vec::new(),
                    interp::eval::TEST_SEED,
                    &mut stdout,
                    &mut stderr,
                );
                let mut machine = match native {
                    Some(native) => vm::Vm::new_native(&program, &checked, &mut driver, native),
                    None => vm::Vm::new(&program, &checked, &mut driver),
                }
                .expect("program matches its check");
                machine.call_named_fn(main).expect("main runs");
            }
            String::from_utf8(stdout).expect("utf-8")
        };
        assert_eq!(observe(Some(&native)), observe(None));
    })
    .join()
    .expect("no overflow");
}

#[test]
fn termination_and_deadlock_are_not_faults() {
    let quit = run(EXIT, None);
    assert_eq!(quit.outcome.code, 3);
    assert_eq!(
        quit.stdout,
        "quit ran
"
    );

    let stuck = run(DEADLOCK, None);
    assert_eq!(stuck.outcome.code, 1);
    assert_eq!(stuck.stdout, "");
    assert!(
        stuck
            .outcome
            .failure
            .is_some_and(|failure| failure.starts_with("panic: every task is blocked")),
    );
}
