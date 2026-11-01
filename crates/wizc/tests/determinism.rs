//! The determinism rules as tests.
//! [ADR-0030](../../../docs/decisions/0030-deterministic-simulation.md).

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
        .filter(|operation| !operation.starts_with("schedule:"))
        .collect()
}

fn run(source: &str) -> String {
    run_with(source, interp::eval::TEST_SEED)
}

fn codes(source: &str) -> Vec<&'static str> {
    let modules = analyzed(source);
    assert!(
        modules[0].syntax_diagnostics().is_empty(),
        "{:?}",
        modules[0].syntax_diagnostics()
    );
    project::check_modules(&modules, 0)
        .unwrap()
        .module_tables()
        .iter()
        .flat_map(|tables| tables.diagnostics.iter().map(|diagnostic| diagnostic.code))
        .collect()
}

fn conflicts(source: &str) -> usize {
    codes(source)
        .iter()
        .filter(|code| **code == "nondeterministic-channel")
        .count()
}

fn diagnostics(source: &str) -> Vec<(&'static str, String)> {
    let modules = analyzed(source);
    project::check_modules(&modules, 0)
        .unwrap()
        .module_tables()
        .iter()
        .flat_map(|tables| {
            tables
                .diagnostics
                .iter()
                .map(|diagnostic| (diagnostic.code, diagnostic.message.clone()))
        })
        .collect()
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

#[test]
fn a_deterministic_scope_accepts_one_sender_and_one_receiver_owner() {
    let source = include_str!(
        "fixtures/embedded/programs/determinism/a_deterministic_scope_accepts_one_sender_and_one_receiver_owner-01.wzi"
    );
    assert!(codes(source).is_empty(), "{:?}", codes(source));
}

#[test]
fn channel_roles_flow_through_helpers_and_name_both_task_owners() {
    let source = include_str!(
        "fixtures/embedded/programs/determinism/channel_roles_flow_through_helpers_and_name_both_task_owners-01.wzi"
    );
    assert!(codes(source).contains(&"nondeterministic-channel"));
}

#[test]
fn a_loop_spawn_is_one_owner_per_turn() {
    let shared = include_str!(
        "fixtures/embedded/programs/determinism/a_loop_spawn_is_one_owner_per_turn-01.wzi"
    );
    assert!(codes(shared).contains(&"nondeterministic-channel"));

    let fresh = include_str!(
        "fixtures/embedded/programs/determinism/a_loop_spawn_is_one_owner_per_turn-02.wzi"
    );
    assert!(codes(fresh).is_empty(), "{:?}", codes(fresh));
}

#[test]
fn aliased_channel_arguments_cannot_enter_a_deterministic_helper() {
    let aliased = include_str!(
        "fixtures/embedded/programs/determinism/aliased_channel_arguments_cannot_enter_a_deterministic_helper-01.wzi"
    );
    assert!(codes(aliased).contains(&"deterministic-channel-aliased"));

    let distinct = include_str!(
        "fixtures/embedded/programs/determinism/aliased_channel_arguments_cannot_enter_a_deterministic_helper-02.wzi"
    );
    assert!(codes(distinct).is_empty(), "{:?}", codes(distinct));
}

#[test]
fn panic_only_cleanup_stays_outside_scope_facts() {
    let consumed = include_str!(
        "fixtures/embedded/programs/determinism/panic_only_cleanup_stays_outside_scope_facts-01.wzi"
    );
    assert!(codes(consumed).is_empty(), "{:?}", codes(consumed));

    let crossing = include_str!(
        "fixtures/embedded/programs/determinism/panic_only_cleanup_stays_outside_scope_facts-02.wzi"
    );
    assert!(codes(crossing).is_empty(), "{:?}", codes(crossing));

    let second_owner = include_str!(
        "fixtures/embedded/programs/determinism/panic_only_cleanup_stays_outside_scope_facts-03.wzi"
    );
    assert!(codes(second_owner).contains(&"nondeterministic-driver"));
}

#[test]
fn runtime_driver_operations_have_one_task_owner() {
    let source = include_str!(
        "fixtures/embedded/programs/determinism/runtime_driver_operations_have_one_task_owner-01.wzi"
    );
    assert!(codes(source).contains(&"nondeterministic-driver"));

    let one_owner = include_str!(
        "fixtures/embedded/programs/determinism/runtime_driver_operations_have_one_task_owner-02.wzi"
    );
    assert!(codes(one_owner).is_empty(), "{:?}", codes(one_owner));
}

#[test]
fn implicit_cleanup_belongs_to_the_task_that_runs_it() {
    let source = include_str!(
        "fixtures/embedded/programs/determinism/implicit_cleanup_belongs_to_the_task_that_runs_it-01.wzi"
    );
    assert!(codes(source).contains(&"nondeterministic-driver"));

    let generic = include_str!(
        "fixtures/embedded/programs/determinism/implicit_cleanup_belongs_to_the_task_that_runs_it-02.wzi"
    );
    let found = codes(generic);
    assert!(found.contains(&"nondeterministic-driver"), "{found:?}");
    assert!(
        !found.contains(&"deterministic-cleanup-unknown"),
        "{found:?}"
    );

    let unresolved = include_str!(
        "fixtures/embedded/programs/determinism/implicit_cleanup_belongs_to_the_task_that_runs_it-03.wzi"
    );
    assert!(
        codes(unresolved).contains(&"deterministic-cleanup-unknown"),
        "{:?}",
        codes(unresolved)
    );
}

#[test]
fn builtin_cleanup_has_the_task_owner_that_runs_it() {
    let normal = include_str!(
        "fixtures/embedded/programs/determinism/builtin_cleanup_has_the_task_owner_that_runs_it-01.wzi"
    );
    assert!(codes(normal).contains(&"nondeterministic-driver"));

    let panic_only = include_str!(
        "fixtures/embedded/programs/determinism/builtin_cleanup_has_the_task_owner_that_runs_it-02.wzi"
    );
    assert!(codes(panic_only).is_empty(), "{:?}", codes(panic_only));
}

/// The dropping task closes it, so a scope whose cleanup uses authority must drain the channel.
#[test]
fn a_value_left_in_a_channel_has_no_task_owner() {
    let left = include_str!(
        "fixtures/embedded/programs/determinism/a_value_left_in_a_channel_has_no_task_owner-01.wzi"
    );
    let found = diagnostics(left);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "nondeterministic-scope");
    assert!(
        found[0].1.starts_with("a `Ledger` left in channel `main@")
            && found[0]
                .1
                .ends_with("is closed by whichever task drops the channel last"),
        "{found:?}"
    );

    let authority_free = include_str!(
        "fixtures/embedded/programs/determinism/a_value_left_in_a_channel_has_no_task_owner-02.wzi"
    );
    assert!(
        codes(authority_free).is_empty(),
        "{:?}",
        codes(authority_free)
    );

    let drained = include_str!(
        "fixtures/embedded/programs/determinism/a_value_left_in_a_channel_has_no_task_owner-03.wzi"
    );
    assert!(codes(drained).is_empty(), "{:?}", codes(drained));
    assert_eq!(run(drained), "retired a\nafter\n");

    for (case, source) in [
        (
            "a drain inside a branch",
            include_str!(
                "fixtures/embedded/programs/determinism/a_value_left_in_a_channel_has_no_task_owner-04.wzi"
            ),
        ),
        (
            "a drain that may break",
            include_str!(
                "fixtures/embedded/programs/determinism/a_value_left_in_a_channel_has_no_task_owner-05.wzi"
            ),
        ),
        (
            "a drain after a return",
            include_str!(
                "fixtures/embedded/programs/determinism/a_value_left_in_a_channel_has_no_task_owner-06.wzi"
            ),
        ),
    ] {
        assert_eq!(codes(source), ["nondeterministic-scope"], "{case}");
    }
}

#[test]
fn duplicate_map_key_cleanup_has_the_task_owner_that_runs_it() {
    let source = include_str!(
        "fixtures/embedded/programs/determinism/duplicate_map_key_cleanup_has_the_task_owner_that_runs_it-01.wzi"
    );
    let found = codes(source);
    assert!(found.contains(&"nondeterministic-channel"), "{found:?}");
}

/// A loop that never settles is widened to unknown and refused.
#[test]
fn channel_bindings_reach_a_fixed_point_in_a_loop() {
    let carried = include_str!(
        "fixtures/embedded/programs/determinism/channel_bindings_reach_a_fixed_point_in_a_loop-01.wzi"
    );
    assert_eq!(codes(carried), ["nondeterministic-channel"]);

    let single = include_str!(
        "fixtures/embedded/programs/determinism/channel_bindings_reach_a_fixed_point_in_a_loop-02.wzi"
    );
    assert!(codes(single).is_empty(), "{:?}", codes(single));
    assert_eq!(run(single), "");

    let unsettled = include_str!(
        "fixtures/embedded/programs/determinism/channel_bindings_reach_a_fixed_point_in_a_loop-03.wzi"
    );
    let found = codes(unsettled);
    assert!(
        found.contains(&"deterministic-channel-unknown"),
        "{found:?}"
    );

    // A turn that does not settle is discarded with what it reported.
    let rewalked = include_str!(
        "fixtures/embedded/programs/determinism/channel_bindings_reach_a_fixed_point_in_a_loop-04.wzi"
    );
    assert_eq!(
        codes(rewalked),
        ["nondeterministic-channel", "nondeterministic-channel"]
    );
}

/// Here the cleanup gives the spawned receiver a runtime-driver operation.
#[test]
fn a_cancelled_receive_closes_its_delivery_in_the_receiver() {
    let source = include_str!(
        "fixtures/embedded/programs/determinism/a_cancelled_receive_closes_its_delivery_in_the_receiver-01.wzi"
    );
    let found = diagnostics(source);
    assert!(
        found
            .iter()
            .any(|(code, message)| *code == "nondeterministic-driver"
                && message.starts_with(
                    "runtime-driver operations belong to both the scope body and spawn `main@"
                )),
        "{found:?}"
    );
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
fn channel_identities_survive_ordinary_storage() {
    let source = include_str!(
        "fixtures/embedded/programs/determinism/channel_identities_survive_ordinary_storage-01.wzi"
    );
    assert!(codes(source).is_empty(), "{:?}", codes(source));
}

#[test]
fn cleanup_uses_only_each_live_resource_leaf() {
    let source = include_str!(
        "fixtures/embedded/programs/determinism/cleanup_uses_only_each_live_resource_leaf-01.wzi"
    );
    assert!(codes(source).is_empty(), "{:?}", codes(source));
}

#[test]
fn indexed_aggregate_updates_are_precise_or_conservative() {
    let precise = include_str!(
        "fixtures/embedded/programs/determinism/indexed_aggregate_updates_are_precise_or_conservative-01.wzi"
    );
    assert!(codes(precise).is_empty(), "{:?}", codes(precise));

    let dynamic = include_str!(
        "fixtures/embedded/programs/determinism/indexed_aggregate_updates_are_precise_or_conservative-02.wzi"
    );
    let found = codes(dynamic);
    assert!(found.contains(&"nondeterministic-channel"), "{found:?}");
}

#[test]
fn repeated_generic_nominals_keep_their_type_argument_dependencies() {
    let source = include_str!(
        "fixtures/embedded/programs/determinism/repeated_generic_nominals_keep_their_type_argument_dependencies-01.wzi"
    );
    assert!(codes(source).is_empty(), "{:?}", codes(source));

    let variants = include_str!(
        "fixtures/embedded/programs/determinism/repeated_generic_nominals_keep_their_type_argument_dependencies-02.wzi"
    );
    assert!(codes(variants).is_empty(), "{:?}", codes(variants));
}

#[test]
fn helper_allocations_are_fresh_but_forwarded_channels_are_not() {
    for source in [
        include_str!(
            "fixtures/embedded/programs/determinism/helper_allocations_are_fresh_but_forwarded_channels_are_not-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/determinism/helper_allocations_are_fresh_but_forwarded_channels_are_not-02.wzi"
        ),
    ] {
        assert!(codes(source).is_empty(), "{:?}", codes(source));
    }

    let forwarded = codes(include_str!(
        "fixtures/embedded/programs/determinism/helper_allocations_are_fresh_but_forwarded_channels_are_not-03.wzi"
    ));
    assert!(
        forwarded.contains(&"nondeterministic-channel"),
        "{forwarded:?}"
    );

    let recursive = codes(include_str!(
        "fixtures/embedded/programs/determinism/helper_allocations_are_fresh_but_forwarded_channels_are_not-04.wzi"
    ));
    assert!(recursive.is_empty(), "{recursive:?}");
}

#[test]
fn an_inout_reassignment_reaches_the_caller() {
    let rejected = r#"
fn retarget(c: inout Channel<Int>, d: Channel<Int>) {
    c = d
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = a
        retarget(&c, b)
        let _ = spawn b.send(1)
        c.send(2)
    }
}
"#;
    assert_eq!(codes(rejected), ["nondeterministic-channel"]);
    let accepted = r#"
fn retarget(c: inout Channel<Int>, d: Channel<Int>) {
    c = d
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = a
        retarget(&c, b)
        let _ = spawn a.send(1)
        c.send(2)
    }
}
"#;
    assert!(codes(accepted).is_empty(), "{:?}", codes(accepted));
}

#[test]
fn an_inout_parameter_joins_every_return() {
    let rejected = r#"
fn go() -> Bool {
    true
}

fn set(c: inout Channel<Int>, a: Channel<Int>, b: Channel<Int>) {
    c = a
    if go() {
        return
    }
    c = b
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = b
        set(&c, a, b)
        let _ = spawn a.send(1)
        c.send(2)
    }
}
"#;
    assert_eq!(codes(rejected), ["nondeterministic-channel"]);
    let rejected_2 = r#"
fn may() -> Result<Int, String> {
    Ok(1)
}

fn set(c: inout Channel<Int>, a: Channel<Int>, b: Channel<Int>) -> Result<Int, String> {
    c = a
    let _ = try may()
    c = b
    Ok(0)
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = b
        let _ = set(&c, a, b)
        let _ = spawn a.send(1)
        c.send(2)
    }
}
"#;
    assert_eq!(codes(rejected_2), ["nondeterministic-channel"]);
    let accepted = r#"
fn go() -> Bool {
    true
}

fn set(c: inout Channel<Int>, a: Channel<Int>, b: Channel<Int>) {
    c = a
    if go() {
        c = b
        return
    }
    c = b
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = b
        set(&c, a, b)
        let _ = spawn a.send(1)
        c.send(2)
    }
}
"#;
    assert!(codes(accepted).is_empty(), "{:?}", codes(accepted));
}

#[test]
fn each_cleanup_starts_from_the_state_of_its_caller() {
    let rejected = r#"
resource Marker {
    channel: Channel<Int>
}

fn close(marker: Marker) {
    match marker {
        Marker(channel: channel) => channel.send(1)
    }
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        let first = Marker(channel: a)
        let second = Marker(channel: b)
        let _ = spawn a.send(2)
        let _ = spawn b.send(2)
    }
}
"#;
    assert_eq!(conflicts(rejected), 2);
    let rejected_2 = r#"
resource Marker {
    channel: Channel<Int>
}

fn close(marker: Marker) {
    match marker {
        Marker(channel: channel) => channel.send(1)
    }
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        let pair = (Marker(channel: a), Marker(channel: b))
        let _ = spawn a.send(2)
    }
}
"#;
    assert_eq!(conflicts(rejected_2), 1);
    let accepted = r#"
resource Marker {
    channel: Channel<Int>
}

fn close(marker: Marker) {
    match marker {
        Marker(channel: channel) => channel.send(1)
    }
}

resource Other {
    channel: Channel<Int>
}

fn close(other: Other) {
    match other {
        Other(channel: channel) => channel.send(1)
    }
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        let first = Marker(channel: a)
        let second = Other(channel: b)
    }
}
"#;
    assert!(codes(accepted).is_empty(), "{:?}", codes(accepted));
}

#[test]
fn a_loop_exit_holds_what_each_break_and_continue_held() {
    let rejected = r#"
fn go() -> Bool {
    true
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = b
        loop {
            c = a
            if go() {
                break
            }
            c = b
        }
        let _ = spawn a.send(1)
        c.send(2)
    }
}
"#;
    assert_eq!(codes(rejected), ["nondeterministic-channel"]);
    let rejected_2 = r#"
fn go() -> Bool {
    true
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = b
        for _ in 0..2 {
            c = a
            if go() {
                break
            }
            c = b
        }
        let _ = spawn a.send(1)
        c.send(2)
    }
}
"#;
    assert_eq!(codes(rejected_2), ["nondeterministic-channel"]);
    let rejected_3 = r#"
fn go() -> Bool {
    true
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = b
        let _ = spawn a.send(1)
        var i = 0
        while i < 3 {
            i += 1
            c.send(2)
            c = a
            if go() {
                continue
            }
            c = b
        }
    }
}
"#;
    assert_eq!(codes(rejected_3), ["nondeterministic-channel"]);
    let accepted = r#"
fn go() -> Bool {
    true
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = a
        loop {
            c = b
            if go() {
                break
            }
            c = a
        }
        let _ = spawn a.send(1)
        c.send(2)
    }
}
"#;
    assert!(codes(accepted).is_empty(), "{:?}", codes(accepted));
}

#[test]
fn a_conditional_operand_may_not_have_run() {
    let rejected = r#"
fn go() -> Bool {
    true
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = a
        let _ = go() && {
            c = b
            true
        }
        let _ = spawn a.send(1)
        c.send(2)
    }
}
"#;
    assert_eq!(codes(rejected), ["nondeterministic-channel"]);
    let rejected_2 = r#"
fn maybe() -> Option<Int> {
    None
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = a
        let _ = maybe() ?? {
            c = b
            3
        }
        let _ = spawn a.send(1)
        c.send(2)
    }
}
"#;
    assert_eq!(codes(rejected_2), ["nondeterministic-channel"]);
    let rejected_3 = r#"
fn one() -> Int {
    1
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = a
        let _ = 1 < one() < {
            c = b
            3
        }
        let _ = spawn a.send(1)
        c.send(2)
    }
}
"#;
    assert_eq!(codes(rejected_3), ["nondeterministic-channel"]);
    let rejected_4 = r#"
fn maybe() -> Option<Int> {
    None
}

fn first(x: Int, y: Int) -> Int {
    x + y
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = a
        let _ = maybe()?.first({
            c = b
            3
        })
        let _ = spawn a.send(1)
        c.send(2)
    }
}
"#;
    assert_eq!(codes(rejected_4), ["nondeterministic-channel"]);
    let rejected_5 = r#"
fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = a
        assert true, {
            c = b
            "unreached"
        }
        let _ = spawn a.send(1)
        c.send(2)
    }
}
"#;
    assert_eq!(codes(rejected_5), ["nondeterministic-channel"]);
    let accepted = r#"
fn go() -> Bool {
    true
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = a
        c = b
        let _ = go() && {
            c = b
            true
        }
        let _ = spawn a.send(1)
        c.send(2)
    }
}
"#;
    assert!(codes(accepted).is_empty(), "{:?}", codes(accepted));
}

#[test]
fn a_tuple_assignment_updates_each_target() {
    let rejected = r#"
fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = a
        var d = b
        (c, d) = (d, c)
        let _ = spawn b.send(1)
        c.send(2)
    }
}
"#;
    assert_eq!(codes(rejected), ["nondeterministic-channel"]);
    let rejected_2 = r#"
fn swapped(a: Channel<Int>, b: Channel<Int>) -> (Channel<Int>, Channel<Int>) {
    (b, a)
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = a
        var d = b
        (c, d) = swapped(a, b)
        let _ = spawn b.send(1)
        c.send(2)
    }
}
"#;
    assert_eq!(codes(rejected_2), ["nondeterministic-channel"]);
    let rejected_3 = r#"
struct Holder {
    channel: Channel<Int>
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var holder = Holder(channel: a)
        var n = 0
        ((holder.channel, n), n) = ((b, 1), 2)
        let _ = spawn b.send(1)
        holder.channel.send(2)
    }
}
"#;
    assert_eq!(codes(rejected_3), ["nondeterministic-channel"]);
    let rejected_4 = r#"
fn nothing() {
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        var f: fn() = nothing
        var n = 0
        (f, n) = (fn() { a.send(1) }, 1)
        let _ = spawn a.send(1)
        f()
    }
}
"#;
    assert_eq!(codes(rejected_4), ["nondeterministic-channel"]);
    let accepted = r#"
fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = a
        var d = b
        (c, d) = (d, c)
        let _ = spawn a.send(1)
        c.send(2)
    }
}
"#;
    assert!(codes(accepted).is_empty(), "{:?}", codes(accepted));
}

#[test]
fn a_failed_guard_keeps_what_it_assigned() {
    let rejected = r#"
fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = b
        let _ = spawn a.send(1)
        match 0 {
            0 if {
                c = a
                false
            } => {}
            _ => c.send(2)
        }
    }
}
"#;
    assert_eq!(codes(rejected), ["nondeterministic-channel"]);
    let accepted = r#"
fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = b
        let _ = spawn a.send(1)
        match 0 {
            0 if {
                c = b
                false
            } => {}
            _ => c.send(2)
        }
    }
}
"#;
    assert!(codes(accepted).is_empty(), "{:?}", codes(accepted));
}

#[test]
fn an_imprecise_cleanup_leaf_still_counts_for_a_send() {
    let rejected = r#"
resource Marker {
    name: String
}

fn close(marker: Marker) uses io {
    match marker {
        Marker(name: name) => print(name)
    }
}

struct Wrap<T> {
    inner: T
}

fn main() uses io {
    scope deterministic {
        let channel_of_wraps: Channel<Wrap<Wrap<Marker>>> = channel(1)
        channel_of_wraps.send(Wrap(inner: Wrap(inner: Marker(name: "a"))))
    }
}
"#;
    assert_eq!(codes(rejected), ["nondeterministic-scope"]);
    let accepted = r#"
resource Marker {
    name: String
}

fn close(marker: Marker) {
    match marker {
        Marker(name: _) => {}
    }
}

struct Wrap<T> {
    inner: T
}

fn main() {
    scope deterministic {
        let channel_of_wraps: Channel<Wrap<Wrap<Marker>>> = channel(1)
        channel_of_wraps.send(Wrap(inner: Wrap(inner: Marker(name: "a"))))
    }
}
"#;
    assert!(codes(accepted).is_empty(), "{:?}", codes(accepted));
}

#[test]
fn a_call_in_an_assignment_target_reaches_a_deterministic_scope() {
    let rejected = r#"
fn pick(a: Channel<Int>, b: Channel<Int>) -> Int {
    scope deterministic {
        let _ = spawn a.send(1)
        b.send(1)
    }
    0
}

fn outer(a: Channel<Int>, b: Channel<Int>) {
    var xs = [0]
    xs[pick(a, b)] = 1
}

fn main() {
    let c: Channel<Int> = channel(4)
    outer(c, c)
}
"#;
    assert_eq!(codes(rejected), ["deterministic-channel-aliased"]);
    let accepted = r#"
fn pick(a: Channel<Int>, b: Channel<Int>) -> Int {
    scope deterministic {
        let _ = spawn a.send(1)
        b.send(1)
    }
    0
}

fn outer(a: Channel<Int>, b: Channel<Int>) {
    var xs = [0]
    xs[pick(a, b)] = 1
}

fn main() {
    let c: Channel<Int> = channel(4)
    let d: Channel<Int> = channel(4)
    outer(c, d)
}
"#;
    assert!(codes(accepted).is_empty(), "{:?}", codes(accepted));
}

#[test]
fn a_closure_write_to_a_captured_var_reaches_its_creator() {
    let rejected = r#"
fn apply(f: fn()) {
    f()
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = a
        apply(fn() { c = b })
        let _ = spawn b.send(1)
        c.send(2)
    }
}
"#;
    assert_eq!(codes(rejected), ["nondeterministic-channel"]);
    let rejected_2 = r#"
fn twice(f: fn()) {
    f()
    f()
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = a
        let _ = spawn b.send(1)
        twice(fn() {
            c.send(2)
            c = b
        })
    }
}
"#;
    assert_eq!(codes(rejected_2), ["nondeterministic-channel"]);
    let rejected_3 = r#"
fn apply(f: fn()) {
    f()
}

fn relay(f: fn()) {
    f()
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = a
        relay(fn() {
            apply(fn() { c = b })
        })
        let _ = spawn b.send(1)
        c.send(2)
    }
}
"#;
    assert_eq!(codes(rejected_3), ["nondeterministic-channel"]);
    let rejected_4 = r#"
fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = a
        let _ = [1, 2].map(fn(value) {
            c = b
            value
        })
        let _ = spawn b.send(1)
        c.send(2)
    }
}
"#;
    assert_eq!(codes(rejected_4), ["nondeterministic-channel"]);
    let rejected_5 = r#"
fn apply(f: fn()) {
    f()
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = a
        apply(fn() {
            c = b
            return
        })
        let _ = spawn b.send(1)
        c.send(2)
    }
}
"#;
    assert_eq!(codes(rejected_5), ["nondeterministic-channel"]);
    let accepted = r#"
fn apply(f: fn()) {
    f()
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = a
        apply(fn() { c = a })
        let _ = spawn b.send(1)
        c.send(2)
    }
}
"#;
    assert!(codes(accepted).is_empty(), "{:?}", codes(accepted));
}

#[test]
fn a_recursive_call_with_new_arguments_is_walked() {
    let rejected = r#"
fn pass(c: Channel<Int>, d: Channel<Int>, n: Int) {
    c.send(1)
    if n > 0 {
        pass(d, c, n - 1)
    }
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        pass(a, b, 1)
        let _ = spawn b.send(2)
    }
}
"#;
    assert_eq!(codes(rejected), ["nondeterministic-channel"]);
    let rejected_2 = r#"
fn send_with(f: fn(), d: Channel<Int>, n: Int) {
    f()
    if n > 0 {
        send_with(fn() { d.send(1) }, d, n - 1)
    }
}

fn nothing() {
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        send_with(nothing, a, 1)
        let _ = spawn a.send(2)
    }
}
"#;
    assert_eq!(codes(rejected_2), ["nondeterministic-channel"]);
    let rejected_3 = r#"
fn deeper(c: Channel<Int>, n: Int) {
    c.send(1)
    let d: Channel<Int> = channel(1)
    if n > 0 {
        deeper(d, n - 1)
    }
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        deeper(a, 1)
    }
}
"#;
    assert_eq!(codes(rejected_3), ["deterministic-channel-unknown"]);
    let accepted = r#"
fn pass(c: Channel<Int>, n: Int) {
    c.send(1)
    if n > 0 {
        pass(c, n - 1)
    }
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        pass(a, 1)
        let _ = spawn b.send(2)
    }
}
"#;
    assert!(codes(accepted).is_empty(), "{:?}", codes(accepted));
    let accepted_2 = r#"
fn pass(c: Channel<Int>, d: Channel<Int>, n: Int) {
    c.send(1)
    if n > 0 {
        pass(d, c, n - 1)
    }
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        pass(a, b, 1)
    }
}
"#;
    assert!(codes(accepted_2).is_empty(), "{:?}", codes(accepted_2));
    let rejected_4 = r#"
fn pass(c: Channel<Int>, n: Int) {
    c.send(1)
    if n > 0 {
        scope {
            let _ = spawn pass(c, n - 1)
        }
    }
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        pass(a, 1)
    }
}
"#;
    assert_eq!(codes(rejected_4), ["nondeterministic-channel"]);
    let rejected_5 = r#"
fn apply(f: fn()) {
    f()
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = a
        apply(fn() {
            apply(fn() { c = b })
        })
        let _ = spawn b.send(1)
        c.send(2)
    }
}
"#;
    assert_eq!(codes(rejected_5), ["nondeterministic-channel"]);
}

#[test]
fn a_loop_starts_after_its_header() {
    let rejected = r#"
fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        let xs = [1]
        var c = a
        var i = 0
        loop {
            c = b
            for x in if i > 0 {
                break
            } else {
                xs
            } {
                i += x
            }
            c = a
            i += 1
        }
        let t = spawn c.send(1)
        b.send(2)
        t.join()
    }
}
"#;
    assert_eq!(codes(rejected), ["nondeterministic-channel"]);
    let rejected_2 = r#"
fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = a
        var i = 0
        loop {
            c = b
            while if i > 0 {
                break
            } else {
                i < 0
            } {
                i += 1
            }
            c = a
            i += 1
        }
        let t = spawn c.send(1)
        b.send(2)
        t.join()
    }
}
"#;
    assert_eq!(codes(rejected_2), ["nondeterministic-channel"]);
    let accepted = r#"
fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        for t in [spawn a.send(1)] {
            t.join()
        }
    }
}
"#;
    assert!(codes(accepted).is_empty(), "{:?}", codes(accepted));
}

#[test]
fn recursion_coverage_compares_type_arguments() {
    let rejected = r#"
resource Loud {
    name: String
}

fn close(loud: Loud) uses io {
    match loud {
        Loud(name: name) => print("{name}")
    }
}

fn walk<T>(x: T, n: Int) uses io {
    if n > 0 {
        walk(Loud(name: "x"), n - 1)
    }
}

fn main() uses io {
    scope deterministic {
        let t = spawn print("driver")
        walk(1, 1)
        t.join()
    }
}
"#;
    assert_eq!(codes(rejected), ["nondeterministic-driver"]);
    let accepted = r#"
fn walk<T>(x: T, n: Int) {
    if n > 0 {
        walk(1, n - 1)
    }
}

fn main() {
    scope deterministic {
        walk(1, 1)
    }
}
"#;
    assert!(codes(accepted).is_empty(), "{:?}", codes(accepted));
}

#[test]
fn a_spawn_span_separates_the_starter_from_the_task() {
    let accepted = r#"
resource Marker {
    channel: Channel<Int>
}

fn close(marker: Marker) {
    match marker {
        Marker(channel: channel) => channel.send(1)
    }
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let x: Channel<Int> = channel(4)
        let marker = Marker(channel: a)
        let _ = spawn x.send(2)
    }
}
"#;
    assert!(codes(accepted).is_empty(), "{:?}", codes(accepted));
    let accepted_2 = r#"
resource Ledger {
    name: String
}

fn close(ledger: Ledger) uses io {
    match ledger {
        Ledger(name: name) => print(name)
    }
}

fn main() uses io {
    scope deterministic {
        let ledger = Ledger(name: "x")
        let t = spawn {
            let _ = ledger.name
        }
        t.join()
    }
}
"#;
    assert!(codes(accepted_2).is_empty(), "{:?}", codes(accepted_2));
    let rejected = r#"
resource Ledger {
    name: String
}

fn close(ledger: Ledger) uses io {
    match ledger {
        Ledger(name: name) => print(name)
    }
}

fn main() uses io {
    scope deterministic {
        let ledger = Ledger(name: "x")
        let t = spawn {
            let _ = ledger.name
        }
        t.join()
        print("b")
    }
}
"#;
    assert_eq!(codes(rejected), ["nondeterministic-driver"]);
    let accepted_3 = r#"
resource Ledger {
    name: String
}

fn close(ledger: Ledger) uses io {
    match ledger {
        Ledger(name: name) => print(name)
    }
}

fn consume(ledger: Ledger) {
    match ledger {
        Ledger(name: _) => {}
    }
}

fn main() uses io {
    let a: Channel<Int> = channel(1)
    scope deterministic {
        let ledger = Ledger(name: "x")
        let t = spawn {
            a.send(1)
            print("d")
        }
        consume(ledger)
        t.join()
    }
}
"#;
    assert!(codes(accepted_3).is_empty(), "{:?}", codes(accepted_3));
}

#[test]
fn one_spawn_site_on_two_call_paths_is_two_owners() {
    let rejected = r#"
fn start(c: Channel<Int>) {
    scope {
        let _ = spawn c.send(1)
    }
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let t1 = spawn start(a)
        let t2 = spawn start(a)
        t1.join()
        t2.join()
    }
}
"#;
    assert_eq!(codes(rejected), ["nondeterministic-channel"]);
    let accepted = r#"
fn start(c: Channel<Int>) {
    scope {
        let _ = spawn c.send(1)
    }
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        let t1 = spawn start(a)
        let t2 = spawn start(b)
        t1.join()
        t2.join()
    }
}
"#;
    assert!(codes(accepted).is_empty(), "{:?}", codes(accepted));
}

#[test]
fn a_diverged_branch_leaves_no_state_in_a_join() {
    let accepted = r#"
fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = a
        var i = 0
        loop {
            if i > 1 {
                c = b
                break
            }
            c.send(1)
            i += 1
        }
        let t = spawn b.send(2)
        t.join()
    }
}
"#;
    assert!(codes(accepted).is_empty(), "{:?}", codes(accepted));
    let accepted_2 = r#"
fn helper(a: Channel<Int>, d: Channel<Int>, n: Int) {
    var c = a
    if n > 0 {
        c = d
        return
    }
    c.send(1)
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        helper(a, b, 1)
        let t = spawn b.send(2)
        t.join()
    }
}
"#;
    assert!(codes(accepted_2).is_empty(), "{:?}", codes(accepted_2));
    let rejected = r#"
fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = a
        var i = 0
        loop {
            if i > 1 {
                c = b
                break
            }
            i += 1
        }
        let t = spawn b.send(2)
        c.send(1)
        t.join()
    }
}
"#;
    assert_eq!(codes(rejected), ["nondeterministic-channel"]);
}

#[test]
fn a_match_joins_only_its_arms() {
    let accepted = r#"
fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        let o: Int? = None
        var c = a
        match o {
            Some(_) => {
                c = b
            }
            None => {
                c = b
            }
        }
        let t = spawn c.send(1)
        a.send(2)
        t.join()
    }
}
"#;
    assert!(codes(accepted).is_empty(), "{:?}", codes(accepted));
    let rejected = r#"
fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        let o: Int? = None
        var c = a
        match o {
            Some(_) => {
                c = b
            }
            None => {}
        }
        let t = spawn c.send(1)
        a.send(2)
        t.join()
    }
}
"#;
    assert_eq!(codes(rejected), ["nondeterministic-channel"]);
}

#[test]
fn a_recursive_summary_settles_when_nothing_grows() {
    let accepted = r#"
fn f(c: inout Channel<Int>, n: Int) {
    if n > 0 {
        f(&c, n - 1)
    }
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        var c = a
        f(&c, 1)
        c.send(2)
    }
}
"#;
    assert!(codes(accepted).is_empty(), "{:?}", codes(accepted));
    let accepted_2 = r#"
fn pick(c: Channel<Int>, n: Int) -> Channel<Int> {
    if n > 0 {
        pick(c, n - 1)
    } else {
        c
    }
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        pick(a, 1).send(2)
    }
}
"#;
    assert!(codes(accepted_2).is_empty(), "{:?}", codes(accepted_2));
    let rejected = r#"
fn set(c: inout Channel<Int>, d: Channel<Int>, n: Int) {
    if n > 0 {
        set(&c, d, n - 1)
    } else {
        c = d
    }
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        var c = a
        set(&c, b, 1)
        let t = spawn b.send(1)
        c.send(2)
        t.join()
    }
}
"#;
    assert_eq!(codes(rejected), ["nondeterministic-channel"]);
    let rejected_2 = r#"
fn pick(c: Channel<Int>, d: Channel<Int>, n: Int) -> Channel<Int> {
    if n > 0 {
        pick(c, d, n - 1)
    } else {
        d
    }
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        let b: Channel<Int> = channel(4)
        let t = spawn b.send(1)
        pick(a, b, 1).send(2)
        t.join()
    }
}
"#;
    assert_eq!(codes(rejected_2), ["nondeterministic-channel"]);
    let rejected_3 = r#"
fn deeper(c: Channel<Int>, n: Int) {
    let d: Channel<Int> = channel(1)
    if n > 0 {
        deeper(d, n - 1)
    }
    c.send(1)
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        deeper(a, 1)
    }
}
"#;
    assert_eq!(codes(rejected_3), ["deterministic-channel-unknown"]);
}

#[test]
fn a_spawn_under_a_recursive_call_is_one_task_per_call() {
    let rejected = r#"
fn start(c: Channel<Int>, n: Int) {
    if n > 0 {
        scope {
            let _ = spawn c.send(n)
            start(c, n - 1)
        }
    }
}

fn main() {
    scope deterministic {
        let a: Channel<Int> = channel(4)
        start(a, 2)
    }
}
"#;
    assert_eq!(codes(rejected), ["nondeterministic-channel"]);
    let accepted = r#"
fn start(n: Int) {
    if n > 0 {
        scope {
            let c: Channel<Int> = channel(1)
            let _ = spawn c.send(n)
            start(n - 1)
        }
    }
}

fn main() {
    scope deterministic {
        start(2)
    }
}
"#;
    assert!(codes(accepted).is_empty(), "{:?}", codes(accepted));
    let accepted_2 = r#"
fn fork(n: Int) {
    if n > 0 {
        scope {
            let _ = spawn fork(n - 1)
        }
    }
}

fn main() {
    scope deterministic {
        fork(2)
    }
}
"#;
    assert!(codes(accepted_2).is_empty(), "{:?}", codes(accepted_2));
}

#[test]
fn concrete_callbacks_keep_their_exact_owner_facts() {
    let source = include_str!(
        "fixtures/embedded/programs/determinism/concrete_callbacks_keep_their_exact_owner_facts-01.wzi"
    );
    assert!(codes(source).is_empty(), "{:?}", codes(source));
}

#[test]
fn forbidden_behavior_cannot_enter_a_deterministic_scope() {
    let random = include_str!(
        "fixtures/embedded/programs/determinism/forbidden_behavior_cannot_enter_a_deterministic_scope-01.wzi"
    );
    let found = codes(random);
    assert!(found.contains(&"deterministic-effect"), "{found:?}");

    let terminate = include_str!(
        "fixtures/embedded/programs/determinism/forbidden_behavior_cannot_enter_a_deterministic_scope-02.wzi"
    );
    assert!(codes(terminate).contains(&"deterministic-termination"));

    let stored = codes(include_str!(
        "fixtures/embedded/programs/determinism/forbidden_behavior_cannot_enter_a_deterministic_scope-03.wzi"
    ));
    assert!(stored.contains(&"nondeterministic-scope"), "{stored:?}");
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
    // ADR-0030: scheduling is deterministic already, so randomness is the only other input.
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

/// ADR-0166's acceptance; the tree walker may refuse a snippet that spawns tasks by name.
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
    let out = run(source);
    assert!(out.starts_with("[\"key-0\", \"key-1\", \"key-2\""), "{out}");
    assert!(out.ends_with("[97, 3, 55]\n"), "insertion order: {out}");
    for seed in [1u64, 7, 12345] {
        assert_eq!(run_with(source, seed), out);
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
