//! `f(&x)` is a move, so mutation happens where the value lives.
//!
//! [ADR-0003](../../../docs/decisions/0003-value-semantics-inout.md) makes
//! `f(&x)` mean `x = f(x_owned)`, and
//! [ADR-0010](../../../docs/decisions/0010-memory-optimized-rc.md) makes that
//! free when nothing else holds the value. The tree-walker used to *read* the
//! argument out of its slot, which left the slot holding a second reference,
//! so every `Rc::make_mut` underneath copied: `xs.push(i)` in a loop cost the
//! length of `xs` each time, and 200k pushes took three minutes against the
//! VM's tenth of a second.
//!
//! Both backends are timed here, because the gate between them says nothing
//! about how long either takes to agree.

use std::time::{Duration, Instant};

use wizc::api::Session;
use wizc::project;

fn session(source: &str) -> Session {
    let modules = vec![project::analyze_source(
        "main",
        "main.wzi",
        source.to_string(),
    )];
    let session = Session::from_modules(modules, 0);
    let found = session.diagnostics();
    assert!(found.is_empty(), "{found:?}");
    session
}

fn units<'a>(session: &'a Session) -> Vec<wizc::interp::ModuleUnit<'a>> {
    session
        .modules
        .iter()
        .map(|m| wizc::interp::ModuleUnit {
            name: m.name.clone(),
            path: m.path.clone(),
            source: &m.source,
            ast: &m.lowered.module,
        })
        .collect()
}

fn tree_walk(session: &Session) -> String {
    let units = units(session);
    let mut out = Vec::new();
    wizc::interp::run_main(
        &session.checked,
        &units,
        vec!["main".to_string()],
        wizc::interp::eval::TEST_SEED,
        &mut out,
    )
    .expect("no panic");
    String::from_utf8(out).expect("utf-8")
}

fn vm(session: &Session) -> String {
    let units = units(session);
    let mut out = Vec::new();
    wizc::vm::run_main(
        &session.checked,
        &units,
        vec!["main".to_string()],
        wizc::interp::eval::TEST_SEED,
        &mut out,
    )
    .expect("no panic");
    String::from_utf8(out).expect("utf-8")
}

/// Both backends, timed, on the same program.
fn both(source: &str) -> (String, Duration, Duration) {
    let session = session(source);
    let start = Instant::now();
    let walked = tree_walk(&session);
    let walking = start.elapsed();
    let start = Instant::now();
    let ran = vm(&session);
    let running = start.elapsed();
    assert_eq!(walked, ran, "the backends disagree");
    (walked, walking, running)
}

/// Growing by a factor of four costs a factor of four, not sixteen.
///
/// An absolute time would be a flaky test on a loaded machine; a ratio of the
/// same work at two sizes is what tells linear from quadratic, and it has to
/// be loose enough to survive a slow one.
fn stays_linear(program: impl Fn(usize) -> String) {
    let small = 2_000;
    let large = 8_000;
    let (_, walk_small, vm_small) = both(&program(small));
    let (_, walk_large, vm_large) = both(&program(large));
    for (name, small, large) in [
        ("tree-walker", walk_small, walk_large),
        ("VM", vm_small, vm_large),
    ] {
        let ratio = large.as_secs_f64() / small.as_secs_f64().max(1e-6);
        assert!(
            ratio < 8.0,
            "{name}: 4x the work cost {ratio:.1}x the time ({small:?} then {large:?})"
        );
    }
}

#[test]
fn pushing_to_a_local_list_is_linear() {
    stays_linear(|n| {
        format!(
            "fn main() uses io {{\n    var xs: List<Int> = []\n    for i in 0..{n} {{\n        xs.push(i)\n    }}\n    print(\"{{xs.len()}}\")\n}}\n"
        )
    });
}

#[test]
fn pushing_through_a_field_is_linear() {
    stays_linear(|n| {
        format!(
            "struct Bag {{\n    items: List<Int>\n}}\n\nfn main() uses io {{\n    var b = Bag(items: [])\n    for i in 0..{n} {{\n        b.items.push(i)\n    }}\n    print(\"{{b.items.len()}}\")\n}}\n"
        )
    });
}

#[test]
fn pushing_through_a_user_function_is_linear() {
    stays_linear(|n| {
        format!(
            "fn add(xs: inout List<Int>, v: Int) {{\n    xs.push(v)\n}}\n\nfn main() uses io {{\n    var xs: List<Int> = []\n    for i in 0..{n} {{\n        add(&xs, i)\n    }}\n    print(\"{{xs.len()}}\")\n}}\n"
        )
    });
}

#[test]
fn writing_a_map_key_is_linear() {
    stays_linear(|n| {
        format!(
            "fn main() uses io {{\n    var m: Map<Int, Int> = [:]\n    for i in 0..{n} {{\n        m[i] = i\n    }}\n    print(\"{{m.len()}}\")\n}}\n"
        )
    });
}

#[test]
fn a_value_the_program_still_shares_is_still_copied() {
    // The speed comes from uniqueness, not from mutating through a shared
    // reference: `copy` has to keep what it was given.
    let (out, _, _) = both(
        "fn main() uses io {\n    var xs = [1, 2, 3]\n    let copy = xs\n    xs.push(4)\n    print(\"{xs} {copy}\")\n}\n",
    );
    assert_eq!(out, "[1, 2, 3, 4] [1, 2, 3]\n");
}

#[test]
fn a_map_entry_keeps_its_position_when_written_through() {
    // Insertion order is guaranteed on every backend, so taking an entry out
    // and putting it back must not move it to the end.
    let (out, _, _) = both(
        "fn main() uses io {\n    var m: Map<String, Int> = [:]\n    m[\"a\"] = 1\n    m[\"b\"] = 2\n    m[\"a\"] = 3\n    print(\"{m.keys()}\")\n}\n",
    );
    assert_eq!(out, "[\"a\", \"b\"]\n");
}

#[test]
fn two_disjoint_paths_of_one_value_are_both_written_back() {
    let (out, _, _) = both(
        "struct Pair {\n    a: List<Int>\n    b: List<Int>\n}\n\nfn both(x: inout List<Int>, y: inout List<Int>) {\n    x.push(1)\n    y.push(2)\n}\n\nfn main() uses io {\n    var p = Pair(a: [0], b: [9])\n    both(&p.a, &p.b)\n    print(\"{p.a} {p.b}\")\n}\n",
    );
    assert_eq!(out, "[0, 1] [9, 2]\n");
}

#[test]
fn nothing_else_in_the_call_may_read_the_place() {
    // This is what makes the move safe rather than merely fast: the value is
    // gone from its slot between the take and the writeback, and exclusivity
    // means no other argument was allowed to look.
    let modules = vec![project::analyze_source(
        "main",
        "main.wzi",
        "fn take(xs: inout List<Int>, n: Int) {\n    xs.push(n)\n}\n\nfn main() uses io {\n    var xs = [1, 2, 3]\n    take(&xs, xs.len())\n}\n".to_string(),
    )];
    let found = Session::from_modules(modules, 0).diagnostics();
    assert_eq!(
        found.iter().map(|e| e.diagnostic.code).collect::<Vec<_>>(),
        vec!["exclusivity"]
    );
}
