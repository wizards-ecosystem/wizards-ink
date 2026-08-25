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

/// Fifty thousand in-place mutations, on both backends.
///
/// A ratio of two sizes reads like the better test and is the worse one: the
/// durations are milliseconds, so a busy machine turns it flaky. The margin
/// here is what makes it reliable instead — 50,000 pushes take about a tenth
/// of a second per backend, and copying the list each time is 1.25 billion
/// element copies, which is minutes. The budget catches the shape of the bug
/// rather than a regression of any particular size: between a tenth of a
/// second and thirty of them, this says nothing.
fn stays_linear(program: impl Fn(usize) -> String) {
    let budget = Duration::from_secs(30);
    let (_, walking, running) = both(&program(50_000));
    assert!(walking < budget, "tree-walker took {walking:?}");
    assert!(running < budget, "VM took {running:?}");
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

fn codes(source: &str) -> Vec<&'static str> {
    let modules = vec![project::analyze_source(
        "main",
        "main.wzi",
        source.to_string(),
    )];
    Session::from_modules(modules, 0)
        .diagnostics()
        .iter()
        .map(|entry| entry.diagnostic.code)
        .collect()
}

/// Nothing in the call may read the place — in *any* expression form.
///
/// This is the whole of what makes the move safe rather than merely fast: the
/// value is gone from its slot between the take and the writeback, and
/// [Checker::check_exclusivity]'s walker is what says nothing looks. The
/// walker had four blind spots, and each one let a program that checks clean
/// put `()` into a `List<Int>` — one of them crashed the interpreter on
/// `unreachable!` afterwards. The walker is exhaustive now, so a new
/// expression form cannot compile until it has been considered; these are the
/// four that were missing, plus the one case that was covered.
#[test]
fn nothing_else_in_the_call_may_read_the_place() {
    const HOLD: &str = "fn hold(xs: inout List<Int>, f: fn() -> Int) -> Int {\n    let n = f()\n    xs.push(9)\n    n\n}\n\n";
    const RUN: &str = "fn run(xs: inout List<Int>, f: fn()) {\n    f()\n    xs.push(9)\n}\n\n";
    for (what, source) in [
        (
            "a plain argument",
            "fn take(xs: inout List<Int>, n: Int) {\n    xs.push(n)\n}\n\nfn main() uses io {\n    var xs = [1, 2, 3]\n    take(&xs, xs.len())\n}\n".to_string(),
        ),
        (
            "a match guard",
            format!("{HOLD}fn main() uses io {{\n    var xs = [1, 2, 3]\n    let n = hold(&xs, fn() {{ match 0 {{ z if xs.len() > 0 => 1, _ => 2 }} }})\n    print(\"{{n}}\")\n}}\n"),
        ),
        (
            "an assert message",
            format!("{RUN}fn main() uses io {{\n    var xs = [1, 2, 3]\n    run(&xs, fn() {{ assert false, \"saw {{xs}}\" }})\n}}\n"),
        ),
        (
            "a scope body",
            format!("{RUN}fn main() uses io {{\n    var xs = [1, 2, 3]\n    run(&xs, fn() {{ scope {{ print(\"{{xs}}\") }} }})\n}}\n"),
        ),
        (
            "a spawn body",
            format!("{RUN}fn main() uses io {{\n    var xs = [1, 2, 3]\n    run(&xs, fn() {{ scope {{ let t = spawn print(\"{{xs}}\") }} }})\n}}\n"),
        ),
        (
            "the right-hand side of an operator",
            format!("{HOLD}fn main() uses io {{\n    var xs = [1, 2, 3]\n    let n = hold(&xs, fn() {{ 1 + xs.len() }})\n    print(\"{{n}}\")\n}}\n"),
        ),
    ] {
        let found = codes(&source);
        assert!(
            found.contains(&"exclusivity"),
            "{what} read the place and was allowed: {found:?}"
        );
    }
}

/// A slice with more path after it writes through to the original.
///
/// The place checker read a range index as an element, so `xs[a..b][0]` was
/// `Int is not indexable` and no program could reach the branches all three
/// place navigators carry for exactly this shape. Three copies of unreachable
/// code are three copies of untested code.
#[test]
fn a_slice_with_a_path_after_it_reaches_the_original() {
    let (out, _, _) = both(
        "fn touch(xs: inout List<Int>) {
    xs.push(0)
}

fn main() uses io {
    var g = [[1, 2], [3, 4], [5, 6]]
    g[1..3][0] = [9, 9]
    var xs = [1, 2, 3, 4, 5]
    xs[1..4][0] = 99
    touch(&g[0..2][0])
    print(\"{g} {xs}\")
}
",
    );
    assert_eq!(
        out,
        "[[1, 2, 0], [9, 9], [5, 6]] [1, 99, 3, 4, 5]
"
    );
}
