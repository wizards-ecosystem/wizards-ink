//! The determinism discipline, as executable requirements.
//!
//! [ADR-0030](../../../docs/decisions/0030-deterministic-simulation.md) makes
//! these spec-level rules for the whole standard library, and the reason they
//! are tests rather than prose is the cautionary tale in the ADR: Pony shipped
//! a deterministic test mode *without* a static guarantee and it silently
//! rotted for four years while scheduler paths read real clocks.
//!
//! What is checked here is the part that is true today. What is not built yet
//! — simulated capabilities, the strategy-driven test driver — is named in the
//! ADR rather than pretended at.

use wizc::interp::{self, ModuleUnit};
use wizc::project::{self, ModuleData};

fn on_big_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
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

/// Runs a program on the VM with a given seed, returning what it printed.
fn run_with(source: &str, seed: u64) -> String {
    let source = source.to_string();
    on_big_stack(move || {
        let modules =
            project::with_prelude(vec![project::analyze_source("main", "main.wzi", source)]);
        let syntax = modules[0].syntax_diagnostics();
        assert!(syntax.is_empty(), "{syntax:?}");
        let checked = project::check_modules(&modules, 0);
        let found: Vec<String> = checked
            .module_tables
            .iter()
            .flat_map(|t| t.diagnostics.iter().map(|d| d.code.to_string()))
            .collect();
        assert!(found.is_empty(), "{found:?}");
        let units = units(&modules);
        let mut out = Vec::new();
        wizc::vm::run_main(&checked, &units, vec!["main".to_string()], seed, &mut out)
            .expect("no panic");
        String::from_utf8(out).expect("utf-8")
    })
}

fn run(source: &str) -> String {
    run_with(source, interp::eval::TEST_SEED)
}

#[test]
fn a_seed_is_the_whole_of_a_run() {
    // The claim ADR-0030 buys: fix the seed and the run is the run. Scheduling
    // is deterministic already, so randomness was the only other input.
    let source = "\
import std.random

fn main() uses io, random {
    var xs: List<Int> = []
    for i in 0..20 {
        xs.push(random.int(1, 1000000))
    }
    print(\"{xs}\")
}
";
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
    // Scheduling is deterministic by construction, so a concurrent program
    // with no `random` is reproducible whatever the seed.
    let source = "\
fn work(id: Int, ch: Channel<Int>) {
    var total = 0
    for i in 0..50 {
        total += i * id
    }
    ch.send(total)
}

fn main() uses io {
    let ch: Channel<Int> = channel(8)
    var seen: List<Int> = []
    scope {
        for id in 0..8 {
            let t = spawn work(id, ch)
        }
        for i in 0..8 {
            seen.push(ch.receive() ?? 0)
        }
    }
    print(\"{seen}\")
}
";
    let first = run_with(source, 1);
    for seed in [1u64, 2, 999, 0xFFFF_FFFF_FFFF_FFFF] {
        assert_eq!(
            run_with(source, seed),
            first,
            "scheduling must not depend on the seed"
        );
    }
}

#[test]
fn iteration_order_never_depends_on_a_hash() {
    // Insertion-ordered maps are decided (spec/03). The rule this test holds
    // is stronger and is what makes them safe: the order a program observes
    // must not depend on any hash value, so a differently-seeded process
    // cannot iterate differently.
    let source = "\
fn main() uses io {
    var m: Map<String, Int> = [:]
    for i in 0..40 {
        m[\"key-{i}\"] = i
    }
    var seen: List<String> = []
    for k in m.keys() {
        seen.push(k)
    }
    print(\"{seen}\")
    var n: Map<Int, Int> = [:]
    n[97] = 1
    n[3] = 2
    n[55] = 3
    print(\"{n.keys()}\")
}
";
    let out = run(source);
    assert!(out.starts_with("[\"key-0\", \"key-1\", \"key-2\""), "{out}");
    assert!(out.ends_with("[97, 3, 55]\n"), "insertion order: {out}");
    // And the order is the same however the process was seeded.
    for seed in [1u64, 7, 12345] {
        assert_eq!(run_with(source, seed), out);
    }
}

#[test]
fn nothing_observable_comes_from_an_address() {
    // Two values built separately must be indistinguishable. A program that
    // could tell them apart would be reading an allocation identity, which is
    // the leak that made ASLR reach Pony's actor ordering.
    let source = "\
struct Point {
    x: Int
    y: Int
}

fn main() uses io {
    let a = Point(x: 1, y: 2)
    let b = Point(x: 1, y: 2)
    print(\"{a == b} {a} {b}\")
    let xs = [1, 2, 3]
    let ys = [1, 2, 3]
    print(\"{xs == ys} {xs} {ys}\")
    var m: Map<String, Int> = [:]
    m[\"a\"] = 1
    var n: Map<String, Int> = [:]
    n[\"a\"] = 1
    print(\"{m == n}\")
}
";
    assert_eq!(
        run(source),
        "true Point(x: 1, y: 2) Point(x: 1, y: 2)\ntrue [1, 2, 3] [1, 2, 3]\ntrue\n"
    );
}

#[test]
fn float_arithmetic_is_exactly_ieee() {
    // No fast-math, no FMA contraction, no reassociation: the same expression
    // gives the same bits, and the bits are the ones IEEE-754 specifies.
    let source = "\
fn main() uses io {
    print(\"{0.1 + 0.2}\")
    print(\"{(0.1 + 0.2) == 0.3}\")
    let a = 9007199254740992.0
    print(\"{(a + 1.0) - a} {a + (1.0 - a)}\")
    print(\"{1.0 / 3.0}\")
    print(\"{0.0 / 0.0} {1.0 / 0.0} {-1.0 / 0.0}\")
}
";
    // `a` is 2^53: adding one rounds away, which is the whole point — no
    // extended precision, no reassociation, no FMA contraction.
    assert_eq!(
        run(source),
        "0.30000000000000004\nfalse\n0.0 1.0\n0.3333333333333333\nNaN inf -inf\n"
    );
}

#[test]
fn the_corpus_runs_the_same_way_twice() {
    // The end-to-end version of all of the above, over programs that are not
    // written to be tested.
    for entry in std::fs::read_dir("../../examples/v0.1").expect("examples") {
        let path = entry.expect("entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("wzi") {
            continue;
        }
        let name = path.display().to_string();
        // Programs that read stdin or the clock are not comparable this way.
        let source = std::fs::read_to_string(&path).expect("read");
        if source.contains("std.io") || source.contains("std.time") {
            continue;
        }
        let modules = project::load_program(&path).expect("load");
        let checked = project::check_modules(&modules, 0);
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
