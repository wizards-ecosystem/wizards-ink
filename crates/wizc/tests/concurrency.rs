//! Structured concurrency: green threads on the VM.
//!
//! Scheduling here is deterministic — one thread, a FIFO ready queue, fuel
//! counted at call entries and loop back-edges — so every interleaving these
//! tests record is a fact about the design, not a race that happened to go one
//! way.

use wizc::interp::ModuleUnit;
use wizc::project::{self, ModuleData};
use wizc::vm;

fn on_big_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(f)
        .expect("thread")
        .join()
        .expect("no overflow")
}

fn units(modules: &[ModuleData]) -> Vec<ModuleUnit<'_>> {
    modules
        .iter()
        .map(|m| ModuleUnit {
            name: m.name.clone(),
            path: m.path.clone(),
            source: &m.source,
            ast: &m.lowered.module,
        })
        .collect()
}

/// Compiles and runs a program on the VM. Returns what it printed and the
/// rendered panic, if it had one.
fn run(source: &str) -> (String, String) {
    let source = source.to_string();
    on_big_stack(move || {
        let modules =
            project::with_prelude(vec![project::analyze_source("main", "main.wzi", source)]);
        let syntax = modules[0].syntax_diagnostics();
        assert!(syntax.is_empty(), "{syntax:?}");
        let checked = project::check_modules(&modules, 0);
        assert!(
            checked.module_tables[0].diagnostics.is_empty(),
            "{:?}",
            checked.module_tables[0].diagnostics
        );
        let units = units(&modules);
        let mut out = Vec::new();
        let panic = vm::run_main(&checked, &units, vec!["main.wzi".to_string()], &mut out)
            .err()
            .unwrap_or_default();
        (String::from_utf8(out).expect("utf-8"), panic)
    })
}

fn output(source: &str) -> String {
    let (out, panic) = run(source);
    assert!(panic.is_empty(), "unexpected panic:\n{panic}");
    out
}

/// The diagnostics a program produces, without running it.
fn diagnostics(source: &str) -> Vec<String> {
    let modules = project::with_prelude(vec![project::analyze_source(
        "main",
        "main.wzi",
        source.to_string(),
    )]);
    let checked = project::check_modules(&modules, 0);
    checked.module_tables[0]
        .diagnostics
        .iter()
        .map(|d| format!("{}: {}", d.code, d.message))
        .collect()
}

#[test]
fn a_scope_joins_every_task_it_started() {
    let out = output(
        "fn main() uses io {\n    scope {\n        let t = spawn print(\"child ran\")\n    }\n    print(\"scope closed\")\n}\n",
    );
    assert_eq!(out, "child ran\nscope closed\n");
}

#[test]
fn tasks_start_parked_and_run_in_spawn_order() {
    let out = output(
        "fn note(tag: String) -> Int uses io {\n    print(tag)\n    0\n}\nfn main() uses io {\n    scope {\n        let a = spawn note(\"a\")\n        let b = spawn note(\"b\")\n        print(\"parent first\")\n        let _ = a.join()\n        let _ = b.join()\n    }\n}\n",
    );
    assert_eq!(out, "parent first\na\nb\n");
}

#[test]
fn join_returns_a_finished_task_without_parking() {
    let out = output(
        "fn main() uses io {\n    scope {\n        let t = spawn 6 * 7\n        print(\"{t.join()} {t.join()}\")\n    }\n}\n",
    );
    assert_eq!(out, "42 42\n");
}

#[test]
fn a_scope_returns_the_value_of_its_block() {
    let out = output(
        "fn main() uses io {\n    let total = scope {\n        let a = spawn 20\n        let b = spawn 22\n        a.join() + b.join()\n    }\n    print(\"{total}\")\n}\n",
    );
    assert_eq!(out, "42\n");
}

#[test]
fn a_return_out_of_a_scope_still_waits() {
    let out = output(
        "fn pick() -> Int uses io {\n    scope {\n        let t = spawn slow()\n        return 1\n    }\n}\nfn slow() -> Int uses io {\n    for i in 0..20000 {\n        let x = i\n    }\n    print(\"slow finished\")\n    0\n}\nfn main() uses io {\n    print(\"{pick()}\")\n}\n",
    );
    assert_eq!(out, "slow finished\n1\n");
}

#[test]
fn a_break_out_of_a_scope_still_waits() {
    let out = output(
        "fn main() uses io {\n    for round in 1..=3 {\n        scope {\n            let t = spawn print(\"round {round}\")\n            if round == 2 {\n                break\n            }\n        }\n    }\n    print(\"done\")\n}\n",
    );
    assert_eq!(out, "round 1\nround 2\ndone\n");
}

#[test]
fn threads_are_preempted_by_fuel_not_by_yielding() {
    let out = output(
        "fn spin(name: String) uses io {\n    for round in 1..=2 {\n        var total = 0\n        for i in 0..20000 {\n            total += i\n        }\n        print(\"{name} {round}\")\n    }\n}\nfn main() uses io {\n    scope {\n        let a = spawn spin(\"a\")\n        let b = spawn spin(\"b\")\n        a.join()\n        b.join()\n    }\n}\n",
    );
    assert_eq!(out, "a 1\nb 1\na 2\nb 2\n");
}

#[test]
fn a_failing_child_cancels_its_siblings_and_re_raises() {
    let (out, panic) = run(
        "fn boom() -> Int {\n    panic(\"child failed\")\n}\nfn spin() -> Int uses io {\n    for i in 0..2000000 {\n        let x = i\n    }\n    print(\"never printed\")\n    0\n}\nfn main() uses io {\n    scope {\n        let a = spawn spin()\n        let b = spawn boom()\n        print(\"{a.join()}\")\n    }\n}\n",
    );
    assert_eq!(out, "");
    assert!(panic.starts_with("panic: child failed"), "{panic}");
    // The child's trace runs through the spawn site, so the report reads as
    // one story rather than starting nowhere.
    assert!(panic.contains("in boom at"), "{panic}");
    assert!(panic.contains("in main at"), "{panic}");
}

#[test]
fn cancellation_reaches_a_thread_that_never_blocks() {
    let (out, panic) = run(
        "fn boom() -> Int {\n    panic(\"stop\")\n}\nfn main() {\n    scope {\n        let a = spawn forever()\n        let b = spawn boom()\n        let _ = a.join()\n    }\n}\nfn forever() -> Int {\n    for {\n        let x = 1\n    }\n    0\n}\n",
    );
    assert_eq!(out, "");
    assert!(panic.starts_with("panic: stop"), "{panic}");
}

#[test]
fn a_failure_reaches_a_parent_that_is_only_computing() {
    let (_, panic) = run(
        "fn boom() -> Int {\n    panic(\"stop\")\n}\nfn main() uses io {\n    scope {\n        let b = spawn boom()\n        var total = 0\n        for i in 0..2000000 {\n            total += i\n        }\n        print(\"{total}\")\n    }\n}\n",
    );
    assert!(panic.starts_with("panic: stop"), "{panic}");
}

#[test]
fn a_nested_scope_fails_outward() {
    let (out, panic) = run(
        "fn inner() -> Int {\n    scope {\n        let t = spawn boom()\n        t.join()\n    }\n}\nfn boom() -> Int {\n    panic(\"deep\")\n}\nfn main() uses io {\n    scope {\n        let t = spawn inner()\n        print(\"{t.join()}\")\n    }\n}\n",
    );
    assert_eq!(out, "");
    assert!(panic.starts_with("panic: deep"), "{panic}");
}

#[test]
fn a_rendezvous_send_waits_for_a_receiver() {
    let out = output(
        "fn produce(ch: Channel<Int>) uses io {\n    for n in 1..=3 {\n        ch.send(n)\n        print(\"sent {n}\")\n    }\n    ch.close()\n}\nfn main() uses io {\n    let ch: Channel<Int> = channel(0)\n    scope {\n        let p = spawn produce(ch)\n        for {\n            match ch.receive() {\n                Some(n) => {\n                    print(\"got {n}\")\n                }\n                None => {\n                    break\n                }\n            }\n        }\n        p.join()\n    }\n}\n",
    );
    assert_eq!(out, "sent 1\ngot 1\nsent 2\ngot 2\nsent 3\ngot 3\n");
}

#[test]
fn a_buffered_channel_takes_its_capacity_before_parking() {
    let out = output(
        "fn main() uses io {\n    let ch: Channel<Int> = channel(2)\n    scope {\n        let p = spawn fill(ch)\n        print(\"parent runs first\")\n        print(\"{ch.receive() ?? 0} {ch.receive() ?? 0} {ch.receive() ?? 0}\")\n        p.join()\n    }\n}\nfn fill(ch: Channel<Int>) uses io {\n    for n in 1..=3 {\n        ch.send(n)\n        print(\"buffered {n}\")\n    }\n}\n",
    );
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
    let out = output(
        "fn main() uses io {\n    let ch: Channel<Int> = channel(4)\n    ch.send(1)\n    ch.send(2)\n    ch.close()\n    print(\"{ch.receive()} {ch.receive()} {ch.receive()}\")\n}\n",
    );
    assert_eq!(out, "Some(1) Some(2) None\n");
}

#[test]
fn sending_on_a_closed_channel_traps() {
    let (_, panic) = run("fn main() {
    let ch: Channel<Int> = channel(1)
    ch.close()
    ch.send(1)
}
");
    assert!(
        panic.starts_with("panic: sent on a closed channel"),
        "{panic}"
    );
}

#[test]
fn a_negative_capacity_traps() {
    let (_, panic) = run("fn main() {
    let ch: Channel<Int> = channel(-1)
    ch.close()
}
");
    assert!(
        panic.starts_with("panic: channel capacity -1 is negative"),
        "{panic}"
    );
}

#[test]
fn a_program_that_cannot_progress_says_so() {
    let (_, panic) = run(
        "fn main() uses io {\n    let ch: Channel<Int> = channel(0)\n    scope {\n        print(\"{ch.receive() ?? 0}\")\n    }\n}\n",
    );
    assert!(panic.starts_with("panic: every task is blocked"), "{panic}");
}

#[test]
fn a_callback_may_block_because_it_runs_on_the_wizzy_stack() {
    // `map` is a prelude function, not a builtin, so its callback runs on the
    // Wizzy stack and parks like anything else. This is the host-stack edge
    // that closed ([docs/design/concurrency.md]).
    let (out, panic) = run(
        "fn main() uses io {\n    let ch: Channel<Int> = channel(1)\n    scope {\n        let t = spawn ch.send(5)\n        let got = [1].map(fn(x) { x + (ch.receive() ?? 0) })\n        print(\"{got}\")\n    }\n}\n",
    );
    assert!(panic.is_empty(), "{panic}");
    assert_eq!(
        out,
        "[6]
"
    );
}

#[test]
fn a_builtin_that_still_calls_back_says_what_to_do_instead() {
    // `Option.map` has not moved yet, and a builtin's callback is still on the
    // host stack — a clear refusal rather than a corrupt machine.
    let (_, panic) = run(
        "fn main() uses io {\n    let ch: Channel<Int> = channel(1)\n    scope {\n        let t = spawn ch.send(5)\n        let some: Option<Int> = Some(1)\n        let got = some.map(fn(x) { x + (ch.receive() ?? 0) })\n        print(\"{got}\")\n    }\n}\n",
    );
    assert!(panic.contains("cannot suspend inside `map`"), "{panic}");
    // And the way out it names is one that exists: `Option.map` has no loop
    // to write out with `for`.
    assert!(panic.contains("`match`"), "{panic}");
}

#[test]
fn spawn_needs_a_scope() {
    let found = diagnostics("fn main() uses io {\n    let t = spawn print(\"hi\")\n}\n");
    assert_eq!(
        found,
        vec!["spawn-outside-scope: `spawn` needs an enclosing `scope`".to_string()]
    );
}

#[test]
fn a_closure_body_is_its_own_place_to_run() {
    let found = diagnostics(
        "fn main() uses io {\n    scope {\n        let f = fn() { spawn print(\"hi\") }\n    }\n}\n",
    );
    assert!(
        found.iter().any(|d| d.starts_with("spawn-outside-scope")),
        "{found:?}"
    );
}

#[test]
fn spawn_absorbs_what_the_spawned_body_does() {
    let found = diagnostics(
        "fn quiet() {\n    scope {\n        let t = spawn print(\"loud\")\n    }\n}\nfn main() uses io {\n    quiet()\n}\n",
    );
    assert!(
        found.iter().any(|d| d.starts_with("missing-effect")),
        "{found:?}"
    );
}

#[test]
fn a_task_handle_has_no_derived_traits() {
    let found = diagnostics(
        "fn main() uses io {\n    scope {\n        let t = spawn 1\n        print(\"{t}\")\n    }\n}\n",
    );
    assert!(!found.is_empty(), "a task is not showable");
}

#[test]
fn a_task_is_not_a_constant() {
    let found = diagnostics("const T = scope { 1 }\nfn main() {\n    let x = T\n}\n");
    assert!(!found.is_empty(), "a scope is not a constant expression");
}

#[test]
fn a_failing_task_cancels_what_it_started_itself() {
    let (out, panic) = run(
        "fn a() -> Int uses io {\n    scope {\n        let g = spawn print(\"grandchild ran\")\n        panic(\"boom\")\n    }\n}\nfn main() uses io {\n    scope {\n        let ta = spawn a()\n        let _ = ta.join()\n    }\n}\n",
    );
    // Nothing a dying task started may outlive the frame that started it.
    assert_eq!(out, "");
    assert!(panic.starts_with("panic: boom"), "{panic}");
}
