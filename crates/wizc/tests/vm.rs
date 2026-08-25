//! The differential gate: the bytecode VM and the tree-walker are two backends
//! over one meaning, so every program must produce byte-identical output on
//! both — including the text of a panic and the frames of its stack trace.

use std::path::{Path, PathBuf};

use wizc::interp::{self, ModuleUnit};
use wizc::project::{self, ModuleData};
use wizc::vm;

fn on_big_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(512 * 1024 * 1024)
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

/// Runs one program on both backends and returns their (output, panic) pairs.
fn both(sources: Vec<(String, String)>, args: Vec<String>) -> ((String, String), (String, String)) {
    run(sources, args, true)
}

/// The VM alone, for a property only the VM has.
fn only_vm(sources: Vec<(String, String)>, args: Vec<String>) -> (String, String) {
    run(sources, args, false).1
}

fn run(
    sources: Vec<(String, String)>,
    args: Vec<String>,
    walk: bool,
) -> ((String, String), (String, String)) {
    on_big_stack(move || {
        let modules: Vec<ModuleData> = sources
            .iter()
            .map(|(name, source)| {
                project::analyze_source(name, &format!("{name}.wzi"), source.clone())
            })
            .collect();
        let modules = project::with_prelude(modules);
        for module in &modules {
            let diagnostics = module.syntax_diagnostics();
            assert!(diagnostics.is_empty(), "{}: {diagnostics:?}", module.name);
        }
        let checked = project::check_modules(&modules, 0);
        for (module, tables) in modules.iter().zip(&checked.module_tables) {
            assert!(
                tables.diagnostics.is_empty(),
                "{}: {:?}",
                module.name,
                tables.diagnostics
            );
        }
        let units = units(&modules);

        let mut walked = Vec::new();
        let walk_panic = if walk {
            interp::run_main(
                &checked,
                &units,
                args.clone(),
                wizc::interp::eval::TEST_SEED,
                &mut walked,
            )
            .err()
            .unwrap_or_default()
        } else {
            String::new()
        };
        let mut compiled = Vec::new();
        let vm_panic = vm::run_main(
            &checked,
            &units,
            args,
            wizc::interp::eval::TEST_SEED,
            &mut compiled,
        )
        .err()
        .unwrap_or_default();

        (
            (String::from_utf8(walked).expect("utf-8"), walk_panic),
            (String::from_utf8(compiled).expect("utf-8"), vm_panic),
        )
    })
}

/// Asserts both backends agree, and returns what they printed.
fn on_vm(label: &str, source: &str) -> String {
    let compiled = only_vm(
        vec![("main".to_string(), source.to_string())],
        vec!["main".to_string()],
    );
    assert!(compiled.1.is_empty(), "{label} panicked:\n{}", compiled.1);
    compiled.0
}

fn agree(label: &str, source: &str) -> String {
    let (walked, compiled) = both(
        vec![("main".to_string(), source.to_string())],
        vec!["main".to_string()],
    );
    assert_eq!(
        walked.0, compiled.0,
        "{label}: output diverged\n--- tree-walker\n{}\n--- vm\n{}",
        walked.0, compiled.0
    );
    assert_eq!(
        walked.1, compiled.1,
        "{label}: panic diverged\n--- tree-walker\n{}\n--- vm\n{}",
        walked.1, compiled.1
    );
    walked.0
}

fn corpus(version: &str) -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(version);
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("corpus directory")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| path.extension().is_some_and(|e| e == "wzi"))
        .collect();
    paths.sort();
    paths
}

#[test]
fn the_whole_corpus_agrees() {
    for version in ["v0.1", "v0.2"] {
        for path in corpus(version) {
            let stem = path.file_stem().unwrap().to_string_lossy().to_string();
            let source = std::fs::read_to_string(&path).expect("readable example");
            let (walked, compiled) =
                both(vec![(stem.clone(), source)], vec![format!("{stem}.wzi")]);
            // Green threads exist only on the VM: the tree-walker is v0.1's
            // reference backend, frozen there. Where it says so in as many
            // words, that refusal is the agreement being checked.
            if walked.1.contains(interp::VM_ONLY) {
                assert!(
                    !compiled.1.contains(interp::VM_ONLY),
                    "{stem}: the VM refused a program only it can run"
                );
                continue;
            }
            assert_eq!(walked.0, compiled.0, "{stem}: output diverged");
            assert_eq!(walked.1, compiled.1, "{stem}: panic diverged");
        }
    }
}

#[test]
fn every_test_block_agrees() {
    for version in ["v0.1", "v0.2"] {
        for path in corpus(version) {
            let stem = path.file_stem().unwrap().to_string_lossy().to_string();
            let source = std::fs::read_to_string(&path).expect("readable example");
            let (walked, compiled) = on_big_stack(move || {
                let modules =
                    project::with_prelude(vec![project::analyze_source(&stem, "x.wzi", source)]);
                let checked = project::check_modules(&modules, 0);
                let units = units(&modules);
                let walked =
                    interp::run_tests(&checked, &units, wizc::interp::eval::TEST_SEED, None);
                let compiled = vm::run_tests(&checked, &units, wizc::interp::eval::TEST_SEED, None);
                (walked.tests, compiled.tests)
            });
            // A test the tree-walker refuses because it needs the VM is not a
            // disagreement: the reference backend is frozen short of green
            // threads on purpose.
            if walked.iter().any(|test| {
                test.failure
                    .as_deref()
                    .is_some_and(|f| f.contains(interp::VM_ONLY))
            }) {
                let vm_failures: Vec<&interp::TestRun> =
                    compiled.iter().filter(|t| t.failure.is_some()).collect();
                assert!(
                    vm_failures.is_empty(),
                    "{}: VM test failures {vm_failures:?}",
                    path.display()
                );
                continue;
            }
            // One comparison covers all three of what used to be compared
            // separately — and covers each test's *own* output, which sharing
            // one stream had made impossible to check.
            assert_eq!(walked, compiled, "{}", path.display());
        }
    }
}

// ---- semantics probes, run through both backends ----

#[test]
fn value_semantics_agree() {
    let out = agree(
        "deep value semantics",
        "struct Inner {\n    items: List<Int>\n}\nstruct Outer {\n    inner: Inner\n}\nfn main() uses io {\n    var a = Outer(inner: Inner(items: [1, 2]))\n    let b = a\n    a.inner.items[0] = 99\n    print(\"{a.inner.items}\")\n    print(\"{b.inner.items}\")\n}\n",
    );
    assert_eq!(out, "[99, 2]\n[1, 2]\n");
}

#[test]
fn inout_paths_agree() {
    let out = agree(
        "inout paths",
        "struct P {\n    x: Int\n    y: Int\n}\nfn bump(n: inout Int) {\n    n += 1\n}\nfn rev(seg: inout List<Int>) {\n    var out: List<Int> = []\n    var i = seg.len()\n    for i > 0 {\n        i -= 1\n        out.push(seg[i])\n    }\n    seg = out\n}\nfn main() uses io {\n    var p = P(x: 1, y: 10)\n    bump(&p.x)\n    var xs = [1, 2, 3, 4, 5]\n    bump(&xs[2])\n    var m = [\"a\": 5]\n    bump(&m[\"a\"])\n    rev(&xs[1..4])\n    print(\"{p.x} {xs} {m[\"a\"] ?? 0}\")\n}\n",
    );
    assert_eq!(out, "2 [1, 4, 4, 2, 5] 6\n");
}

#[test]
fn slices_agree() {
    let out = agree(
        "slices",
        "fn main() uses io {\n    var xs = [1, 2, 3, 4, 5]\n    let mid = xs[1..4]\n    xs[0..2] = [9]\n    print(\"{mid} {xs}\")\n    let s = \"wizards\"\n    print(s[0..3])\n}\n",
    );
    assert_eq!(out, "[2, 3, 4] [9, 3, 4, 5]\nwiz\n");
}

#[test]
fn closures_agree() {
    assert_eq!(
        agree(
            "non-escaping closures share",
            "fn main() uses io {\n    var total = 0\n    let doubled = [1, 2, 3].map(fn(n) {\n        total += n\n        n * 2\n    })\n    print(\"{doubled} {total}\")\n}\n",
        ),
        "[2, 4, 6] 6\n"
    );
    assert_eq!(
        agree(
            "escaping closures snapshot",
            "fn main() uses io {\n    var count = 10\n    let report = fn() -> Int { count }\n    count = 99\n    print(\"{report()}\")\n}\n",
        ),
        "10\n"
    );
    assert_eq!(
        agree(
            "nested closures",
            "fn main() uses io {\n    var total = 0\n    let outer = [1, 2].map(fn(a) {\n        [10, 20].map(fn(b) {\n            total += a * b\n            a + b\n        })\n    })\n    print(\"{outer} {total}\")\n}\n",
        ),
        "[[11, 21], [12, 22]] 90\n"
    );
}

#[test]
fn optional_chains_agree() {
    let out = agree(
        "optional chains short-circuit",
        "fn describe(s: String, extra: String) -> String {\n    \"{s}{extra}\"\n}\nfn noisy() -> String uses io {\n    print(\"evaluated\")\n    \"!\"\n}\nfn main() uses io {\n    let absent: Option<String> = None\n    let r = absent?.describe(noisy())\n    print(\"{r.is_none()}\")\n}\n",
    );
    assert_eq!(out, "true\n");
}

#[test]
fn optional_field_chains_agree() {
    let out = agree(
        "optional field chains",
        "struct User {\n    name: String\n    nickname: Option<String>\n}\nfn main() uses io {\n    let a = Some(User(name: \"Ada\", nickname: Some(\"A\")))\n    let b: Option<User> = None\n    print(\"{a?.nickname ?? \"none\"}\")\n    print(\"{b?.name ?? \"none\"}\")\n    print(\"{a?.name?.len() ?? 0}\")\n}\n",
    );
    assert_eq!(out, "A\nnone\n3\n");
}

#[test]
fn tuple_assignment_agrees() {
    let out = agree(
        "tuple assignment",
        "fn main() uses io {\n    var a = 1\n    var b = 2\n    (a, b) = (b, a)\n    print(\"{a} {b}\")\n}\n",
    );
    assert_eq!(out, "2 1\n");
}

#[test]
fn traps_agree_including_their_stacks() {
    for (label, source) in [
        (
            "overflow",
            "fn main() uses io {\n    var n = 9223372036854775807\n    n += 1\n    print(\"{n}\")\n}\n",
        ),
        (
            "division by zero",
            "fn half(n: Int, d: Int) -> Int {\n    n / d\n}\nfn main() uses io {\n    print(\"{half(1, 0)}\")\n}\n",
        ),
        (
            "index out of bounds",
            "fn at(xs: List<Int>, i: Int) -> Int {\n    xs[i]\n}\nfn main() uses io {\n    print(\"{at([1], 4)}\")\n}\n",
        ),
        (
            "unwrap on None",
            "fn main() uses io {\n    let absent: Option<Int> = None\n    print(\"{absent.unwrap()}\")\n}\n",
        ),
        (
            "assert with an interpolated message",
            "fn percent(part: Int, whole: Int) -> Int {\n    assert whole != 0, \"zero whole (part was {part})\"\n    part * 100 / whole\n}\nfn main() uses io {\n    print(\"{percent(1, 0)}\")\n}\n",
        ),
        (
            "explicit panic",
            "fn main() {\n    panic(\"unreachable\")\n}\n",
        ),
    ] {
        let (walked, compiled) = both(
            vec![("main".to_string(), source.to_string())],
            vec!["main".to_string()],
        );
        assert!(!walked.1.is_empty(), "{label}: expected a panic");
        assert_eq!(walked.0, compiled.0, "{label}: output before the trap");
        assert_eq!(walked.1, compiled.1, "{label}: panic report");
    }
}

#[test]
fn generics_and_traits_agree() {
    let out = agree(
        "generics, sorting, hashable keys",
        "struct Cell {\n    row: Int\n    col: Int\n}\n\nfn tally<K: Hash>(keys: List<K>) -> Map<K, Int> {\n    var out: Map<K, Int> = [:]\n    for k in keys {\n        out[k] = (out[k] ?? 0) + 1\n    }\n    out\n}\n\nfn main() uses io {\n    var cells = [Cell(row: 2, col: 1), Cell(row: 1, col: 9)]\n    cells.sort()\n    print(\"{cells}\")\n    let counts = tally([(1, 2), (1, 2), (3, 4)])\n    print(\"{counts[(1, 2)] ?? 0}\")\n    var readings = [1.5, 0.0 / 0.0, -2.0]\n    readings.sort()\n    print(\"{readings}\")\n}\n",
    );
    assert_eq!(
        out,
        "[Cell(row: 1, col: 9), Cell(row: 2, col: 1)]\n2\n[-2.0, 1.5, NaN]\n"
    );
}

#[test]
fn defaults_labels_and_writebacks_agree() {
    let out = agree(
        "defaults, labels, inout writeback",
        "fn clamp(x: Int, low: Int = 0, high: Int = 100) -> Int {\n    if x < low { low } else if x > high { high } else { x }\n}\nfn grow(xs: inout List<Int>, by: Int = 1) {\n    xs.push(by)\n}\nfn main() uses io {\n    print(\"{clamp(-5)} {clamp(50, high: 10)} {clamp(5, 0, 10)}\")\n    var xs = [1]\n    grow(&xs)\n    grow(&xs, 7)\n    xs.grow(9)\n    print(\"{xs}\")\n}\n",
    );
    assert_eq!(out, "0 10 5\n[1, 1, 7, 9]\n");
}

#[test]
fn control_flow_agrees() {
    let out = agree(
        "every loop form, break, continue",
        "fn main() uses io {\n    var seen: List<Int> = []\n    for i in 0..5 {\n        if i == 1 {\n            continue\n        }\n        if i == 4 {\n            break\n        }\n        seen.push(i)\n    }\n    var n = 0\n    for n < 3 {\n        n += 1\n        if n == 2 {\n            continue\n        }\n        seen.push(n * 10)\n    }\n    var k = 0\n    for {\n        k += 1\n        if k > 2 {\n            break\n        }\n        seen.push(k * 100)\n    }\n    for (key, value) in [\"a\": 1, \"b\": 2] {\n        seen.push(value)\n        print(key)\n    }\n    print(\"{seen}\")\n}\n",
    );
    assert_eq!(out, "a\nb\n[0, 2, 3, 10, 30, 100, 200, 1, 2]\n");
}

#[test]
fn patterns_agree() {
    let out = agree(
        "every pattern form",
        "struct User {\n    id: Int\n    name: String\n}\nenum Shape {\n    Circle(Float)\n    Rect(Float, Float)\n    Empty\n}\nfn describe(s: Shape) -> String {\n    match s {\n        Circle(r) => \"circle {r}\"\n        Shape.Rect(w, h) => \"{w}x{h}\"\n        Empty => \"nothing\"\n    }\n}\nfn band(n: Int) -> String {\n    match n {\n        0..=4 => \"low\"\n        5 | 6 | 7 => \"mid\"\n        x if x > 100 => \"huge\"\n        _ => \"high\"\n    }\n}\nfn main() uses io {\n    print(describe(Shape.Circle(2.0)))\n    print(describe(Shape.Rect(1.0, 2.0)))\n    print(describe(Shape.Empty))\n    print(\"{band(2)} {band(6)} {band(50)} {band(500)}\")\n    let u = User(id: 7, name: \"Ada\")\n    match u {\n        User(id, ..) => print(\"{id}\")\n    }\n    match (1, \"x\") {\n        (n, s) => print(\"{n}{s}\")\n    }\n}\n",
    );
    assert_eq!(
        out,
        "circle 2.0\n1.0x2.0\nnothing\nlow mid high huge\n7\n1x\n"
    );
}

#[test]
fn try_propagation_agrees() {
    let out = agree(
        "try",
        "enum E {\n    Bad(String)\n}\nfn parse(text: String) -> Result<Int, E> {\n    match text.parse_int() {\n        Ok(n) => Ok(n)\n        Err(_) => Err(E.Bad(text))\n    }\n}\nfn total(a: String, b: String) -> Result<Int, E> {\n    let x = try parse(a)\n    let y = try parse(b)\n    Ok(x + y)\n}\nfn main() uses io {\n    print(\"{total(\"1\", \"2\")}\")\n    print(\"{total(\"1\", \"z\")}\")\n}\n",
    );
    assert_eq!(out, "Ok(3)\nErr(Bad(\"z\"))\n");
}

#[test]
fn string_formatting_agrees() {
    let out = agree(
        "format specs",
        "fn main() uses io {\n    let name = \"Wizzy\"\n    let price = 19.994\n    let qty = 3\n    print(\"{name:<10}|{qty:5}|{qty:03}|{price:.2}|{price:,}|{qty:x}|{price:.1%}\")\n    print(\"set: {{1, 2}}\")\n}\n",
    );
    assert!(out.contains("Wizzy     |"), "{out}");
}

#[test]
fn recursion_agrees() {
    let out = agree(
        "recursion and mutual recursion",
        "fn even(n: Int) -> Bool {\n    if n == 0 { true } else { odd(n - 1) }\n}\nfn odd(n: Int) -> Bool {\n    if n == 0 { false } else { even(n - 1) }\n}\nfn fib(n: Int) -> Int {\n    if n < 2 { n } else { fib(n - 1) + fib(n - 2) }\n}\nfn main() uses io {\n    print(\"{even(10)} {odd(7)} {fib(20)}\")\n}\n",
    );
    assert_eq!(out, "true true 6765\n");
}

#[test]
fn constants_agree() {
    let out = agree(
        "constants in dependency order",
        "struct P {\n    x: Int\n}\nlet BASE = 10\nlet DOUBLE = BASE * 2\nlet ORIGIN = P(x: DOUBLE)\nlet GREETING = \"base {BASE}, doubled {DOUBLE}\"\nfn main() uses io {\n    print(GREETING)\n    print(\"{ORIGIN.x}\")\n}\n",
    );
    assert_eq!(out, "base 10, doubled 20\n20\n");
}

#[test]
fn modules_agree() {
    let geometry = "pub struct Point {\n    x: Int\n    y: Int\n}\n\npub fn area(w: Int, h: Int) -> Int {\n    w * h\n}\n";
    let main = "import geometry\n\nfn main() uses io {\n    let p = geometry.Point(x: 3, y: 4)\n    print(\"{geometry.area(p.x, p.y)}\")\n}\n";
    let (walked, compiled) = both(
        vec![
            ("main".to_string(), main.to_string()),
            ("geometry".to_string(), geometry.to_string()),
        ],
        vec!["main".to_string()],
    );
    assert_eq!(walked, compiled);
    assert_eq!(walked.0, "12\n");
}

#[test]
fn function_values_agree() {
    let out = agree(
        "first-class functions",
        "fn double(n: Int) -> Int {\n    n * 2\n}\nfn apply(f: fn(Int) -> Int, x: Int) -> Int {\n    f(f(x))\n}\nstruct Wrap {\n    value: Int\n}\nfn main() uses io {\n    print(\"{apply(double, 5)}\")\n    let g = double\n    print(\"{g(7)}\")\n    print(\"{[1, 2].map(Wrap)}\")\n    print(\"{[1, 2].map(Some)}\")\n}\n",
    );
    assert_eq!(
        out,
        "20\n14\n[Wrap(value: 1), Wrap(value: 2)]\n[Some(1), Some(2)]\n"
    );
}

/// The programs an adversarial audit used to pull the two backends apart.
/// Each one is a divergence that shipped; none may come back.
#[test]
fn audited_divergences_stay_fixed() {
    let cases = [
        (
            "a passing assert never builds its message",
            "fn tick() -> Int uses io {\n    print(\"tick\")\n    0\n}\nfn main() uses io {\n    let d = 0\n    assert true, \"n={tick()} {1 / d}\"\n    print(\"survived\")\n}\n",
        ),
        (
            "index expressions in a place run in source order",
            "fn n(v: Int, tag: String) -> Int uses io {\n    print(tag)\n    v\n}\nfn main() uses io {\n    var g = [[0]]\n    g[n(0, \"outer\")][n(0, \"inner\")] = 1\n    var m = [\"a\": [\"b\": 0]]\n    m[key(\"first\")][key(\"second\")] = 7\n    print(\"{g} {m}\")\n}\nfn key(tag: String) -> String uses io {\n    print(tag)\n    if tag == \"first\" { \"a\" } else { \"b\" }\n}\n",
        ),
        (
            "the least Int modulo -1 is 0, which is an Int",
            "fn main() uses io {
    let lo = -9223372036854775807 - 1
    print(\"{lo % -1}\")
}
",
        ),
        (
            "the least Int divided by -1 is not an Int, and traps",
            "fn main() uses io {
    let lo = -9223372036854775807 - 1
    print(\"{lo / -1}\")
}
",
        ),
        (
            "modulo by zero says modulo",
            "fn main() uses io {\n    let d = 0\n    print(\"{7 % d}\")\n}\n",
        ),
        (
            "negation overflow says negation",
            "fn main() uses io {\n    var n = -9223372036854775807\n    n -= 1\n    print(\"{-n}\")\n}\n",
        ),
        (
            "a trap reading an inout place points at the place",
            "fn bump(n: inout Int) {\n    n += 1\n}\nfn main() uses io {\n    var xs = [1]\n    bump(&xs[5])\n    print(\"{xs}\")\n}\n",
        ),
        (
            "a trap reading an inout slice points at the slice",
            "fn rev(xs: inout List<Int>) {\n    xs.push(0)\n}\nfn main() uses io {\n    var xs = [1]\n    rev(&xs[1..9])\n    print(\"{xs}\")\n}\n",
        ),
        (
            "a missing map key as an inout place points at the key",
            "fn bump(n: inout Int) {\n    n += 1\n}\nfn main() uses io {\n    var m = [\"a\": 1]\n    bump(&m[\"z\"])\n    print(\"{m}\")\n}\n",
        ),
        (
            "call depth is one limit with one message",
            "fn down(n: Int) -> Int {\n    if n == 0 { 0 } else { down(n - 1) + 1 }\n}\nfn main() uses io {\n    print(\"{down(4000)}\")\n}\n",
        ),
        (
            "a lazily-taken range costs nothing past the break",
            "fn main() uses io {\n    var total = 0\n    for _ in 0..1000000000 {\n        total += 1\n        if total == 5 {\n            break\n        }\n    }\n    print(\"{total}\")\n}\n",
        ),
    ];
    for (label, source) in cases {
        let (walked, compiled) = both(
            vec![("main".to_string(), source.to_string())],
            vec!["main".to_string()],
        );
        assert_eq!(
            walked.0, compiled.0,
            "{label}: output diverged\n--- tree-walker\n{}\n--- vm\n{}",
            walked.0, compiled.0
        );
        assert_eq!(
            walked.1, compiled.1,
            "{label}: panic diverged\n--- tree-walker\n{}\n--- vm\n{}",
            walked.1, compiled.1
        );
    }
}

#[test]
fn ownership_threading_leaves_no_hole() {
    // `f(&x)` moves the value out of its place and the writeback puts it back
    // ([docs/design/memory.md]). Every route back out has to fill the hole:
    // an ordinary return, a `return` inside the callee, a failing `try`, and
    // the cleanup a failing `try` runs on the way past.
    let out = agree(
        "ownership threading",
        "import std.io\n\
         resource Handle {\n    id: Int\n    log: List<Int>\n}\n\
         fn close(h: Handle) uses io {\n    match h {\n        Handle(id: id, log: log) => print(\"closed {id} with {log.len()}\")\n    }\n}\n\
         fn note(h: inout Handle, n: Int) -> Result<Int, String> {\n    if n < 0 {\n        return Err(\"negative\")\n    }\n    h.log.push(n)\n    Ok(n)\n}\n\
         fn work(n: Int) -> Result<Int, String> uses io {\n    var h = Handle(id: 7, log: [])\n    let got = try note(&h, n)\n    print(\"{h.log}\")\n    h.close()\n    Ok(got)\n}\n\
         fn main() uses io {\n    match work(3) {\n        Ok(v) => print(\"ok {v}\")\n        Err(e) => print(\"err {e}\")\n    }\n    match work(-1) {\n        Ok(v) => print(\"ok {v}\")\n        Err(e) => print(\"err {e}\")\n    }\n}\n",
    );
    assert_eq!(
        out,
        "[3]\nclosed 7 with 1\nok 3\nclosed 7 with 0\nerr negative\n"
    );
}

#[test]
fn a_place_taken_from_is_still_a_copy_of_what_shares_it() {
    // Moving out of a place must not make a shared value's copy follow it:
    // value semantics is what the uniqueness is *for*.
    let out = agree(
        "threading keeps value semantics",
        "fn add(xs: inout List<Int>, n: Int) {\n    xs.push(n)\n}\n\
         fn main() uses io {\n\
         \x20   var g = [1, 2]\n    let h = g\n    add(&g, 3)\n    print(\"{g} {h}\")\n\
         \x20   var m: Map<String, List<Int>> = [\"a\": [1]]\n    let seen = m\n    add(&m[\"a\"], 2)\n    print(\"{m} {seen}\")\n\
         \x20   var rows = [[1], [2]]\n    let before = rows\n    add(&rows[1], 7)\n    print(\"{rows} {before}\")\n}\n",
    );
    assert_eq!(
        out,
        "[1, 2, 3] [1, 2]\n[\"a\": [1, 2]] [\"a\": [1]]\n[[1], [2, 7]] [[1], [2]]\n"
    );
}

#[test]
fn accumulation_is_linear() {
    // With no ownership threading, reading a list out of its place to pass it
    // `inout` left a second reference, so every `push` copied the whole list
    // and accumulation was quadratic. This is small enough to be quick when
    // that holds and far too slow when it does not.
    //
    // The VM alone: ownership threading is an IR-level optimisation, and the
    // tree-walker is deliberately without one ([docs/design/memory.md]).
    let out = on_vm(
        "accumulation",
        "fn main() uses io {\n\
         \x20   var xs: List<Int> = []\n    for i in 0..6000 {\n        xs.push(i)\n    }\n\
         \x20   for i in 0..6000 {\n        xs[i] = xs.len() - i\n    }\n\
         \x20   print(\"{xs.len()} {xs[0]}\")\n}\n",
    );
    assert_eq!(out, "6000 6000\n");
}

#[test]
fn a_place_is_taken_only_when_nothing_else_can_run() {
    // An adversarial audit of ownership threading found the hole observable
    // three ways, all of them the same window: the value left its place while
    // later arguments were still being evaluated. A place is now checked where
    // it is written and taken only once the call is ready, so the window is
    // not there to observe.

    // Two places whose paths are evaluated before either is taken. (Reading
    // the *other* argument's root is now an exclusivity error, which is what
    // the spec always said; this is the legal shape of the same program.)
    assert_eq!(
        agree(
            "a sibling place expression",
            "fn two(a: inout List<Int>, b: inout List<Int>) {\n    a.push(1)\n    b.push(2)\n}\n\
             fn main() uses io {\n    var xs = [1, 2, 3]\n    var ys = [[9], [8], [7]]\n    two(&xs, &ys[ys.len() - 3])\n    print(\"{xs} {ys}\")\n}\n",
        ),
        "[1, 2, 3, 1] [[9, 2], [8], [7]]\n"
    );

    // A failing `try` in a later argument leaves the call without returning.
    assert_eq!(
        agree(
            "a try in a sibling argument",
            "fn maybe(b: Bool) -> Result<Int, String> {\n    if b { Ok(1) } else { Err(\"nope\") }\n}\n\
             fn add(xs: inout List<Int>, n: Int) {\n    xs.push(n)\n}\n\
             fn bump(n: inout Int, by: Int) {\n    n += by\n}\n\
             struct Box {\n    items: List<Int>\n}\n\
             fn main() uses io {\n\
             \x20   var m = [\"a\": [1]]\n    var s = Box(items: [7])\n    var n = 5\n    var rows = [[1], [2]]\n\
             \x20   let r1 = [false].map(fn(b) -> Result<Int, String> {\n        add(&m[\"a\"], try maybe(b))\n        Ok(0)\n    })\n\
             \x20   let r2 = [false].map(fn(b) -> Result<Int, String> {\n        add(&s.items, try maybe(b))\n        Ok(0)\n    })\n\
             \x20   let r3 = [false].map(fn(b) -> Result<Int, String> {\n        bump(&n, try maybe(b))\n        Ok(0)\n    })\n\
             \x20   let r4 = [false].map(fn(b) -> Result<Int, String> {\n        add(&rows[1], try maybe(b))\n        Ok(0)\n    })\n\
             \x20   print(\"{m} {s} {n} {rows}\")\n    print(\"{r1}{r2}{r3}{r4}\")\n}\n",
        ),
        "[\"a\": [1]] Box(items: [7]) 5 [[1], [2]]\n\
         [Err(\"nope\")][Err(\"nope\")][Err(\"nope\")][Err(\"nope\")]\n"
    );

    // And a resource is still a resource on the way out.
    assert_eq!(
        agree(
            "a resource across a failing sibling",
            "import std.io\n\
             resource Handle {\n    id: Int\n    log: List<Int>\n}\n\
             fn close(h: Handle) uses io {\n    match h {\n        Handle(id: id, log: log) => print(\"closed {id} with {log}\")\n    }\n}\n\
             fn maybe(b: Bool) -> Result<Int, String> {\n    if b { Ok(1) } else { Err(\"nope\") }\n}\n\
             fn note(h: inout Handle, n: Int) {\n    h.log.push(n)\n}\n\
             fn main() uses io {\n    var h = Handle(id: 7, log: [])\n    let r = [false].map(fn(b) -> Result<Int, String> {\n        note(&h, try maybe(b))\n        Ok(0)\n    })\n    print(\"r = {r}\")\n    close(h)\n}\n",
        ),
        "r = [Err(\"nope\")]\nclosed 7 with []\n"
    );
}

#[test]
fn a_runaway_stack_trace_counts_its_middle() {
    // A recursion that runs away has thousands of identical frames. What is
    // worth reading is where it stopped and how it started; the rest is a
    // number. Both backends print the same thing, elision included.
    let (walked, compiled) = both(
        vec![(
            "main".to_string(),
            "fn down(n: Int) -> Int {\n    if n == 0 { 0 } else { 1 + down(n - 1) }\n}\n\nfn main() uses io {\n    print(\"{down(10000)}\")\n}\n".to_string(),
        )],
        vec!["main".to_string()],
    );
    assert_eq!(walked.1, compiled.1, "the two backends diverged");
    let trace = compiled.1;
    assert!(trace.contains("call depth limit reached"), "{trace}");
    assert!(trace.contains("more frames ..."), "{trace}");
    assert!(trace.contains("in main at"), "{trace}");
    assert!(
        trace.lines().count() < 40,
        "a trace nobody can read is a trace nobody reads: {} lines",
        trace.lines().count()
    );
}

#[test]
fn one_order_for_the_whole_language() {
    // `<` needs `Ord`, and `Ord` on `Float` is IEEE totalOrder
    // ([ADR-0024]) — `NaN` at the end, `-0.0` below `+0.0`. The tree-walker
    // used Rust's partial order for scalar floats, so it disagreed with the VM
    // on every `NaN` comparison *and* with its own `sort` and its own `<` on
    // lists. A differential fuzzer hit it on 46 of 200 seeds with no `NaN`
    // written anywhere: `x / 0.0` is enough.
    let out = agree(
        "float order",
        "fn main() uses io {\n\
         \x20   let nan = 0.0 / 0.0\n\
         \x20   let neg = 0.0 * -1.0\n\
         \x20   print(\"{nan <= nan} {nan >= nan} {nan > 1.0} {1.0 < nan}\")\n\
         \x20   print(\"{neg < 0.0} {[1.0] < [nan]} {[neg] < [0.0]}\")\n\
         \x20   var xs = [1.0, nan, neg, 0.0, -1.0]\n\
         \x20   xs.sort()\n\
         \x20   print(\"{xs}\")\n\
         }\n",
    );
    // Scalar and aggregate agree, and `sort` agrees with both.
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines[0], "true true true true",
        "NaN sorts above every number: {out}"
    );
    assert_eq!(
        lines[1], "true true true",
        "a list of floats must order the way the floats do: {out}"
    );
    assert_eq!(
        lines[2], "[-1.0, -0.0, 0.0, 1.0, NaN]",
        "NaN last, -0 below +0: {out}"
    );
}

/// A value nests as deep as the program that built it, and nothing bounds
/// that. Comparing, ordering or printing a deep one walked the Rust stack off
/// its end — a process abort, no Wizzy panic, no diagnostic — while *building*
/// it was fine. Building a value you cannot then compare or print is not a
/// language, so all three traversals are iterative.
#[test]
fn a_deeply_nested_value_can_be_compared_and_printed() {
    let source = "\
struct N {
    next: Option<N>
}

fn build(k: Int) -> N {
    var cur = N(next: None)
    for _ in 1..=k {
        cur = N(next: Some(cur))
    }
    cur
}

fn main() uses io {
    let n = build(50000)
    let m = build(50000)
    print(\"{n == m} {n < m}\")
    print(\"{\"{n}\".len()}\")
}
";
    let (walked, vm) = both(
        vec![("main".to_string(), source.to_string())],
        vec!["main.wzi".to_string()],
    );
    assert_eq!(walked.0, "true false\n750013\n", "tree-walker: {walked:?}");
    assert_eq!(vm, walked, "the backends disagree");
}

/// `a..=b` is the range from `a` to `b`, and `b` may be `Int.MAX`.
///
/// The upper bound used to be materialised eagerly as `end + 1`, so every
/// inclusive range touching `Int.MAX` trapped — including a one-element one.
/// A range that is perfectly well defined is not an overflow, and this test
/// once asserted the trap as if it were.
#[test]
fn an_inclusive_range_reaches_its_last_element() {
    let source = "\
fn main() uses io {
    let mx = 9223372036854775807
    var touching = 0
    for _ in (mx - 2)..=mx {
        touching += 1
    }
    var single = 0
    for _ in mx..=mx {
        single += 1
    }
    var sum = 0
    for i in 0..=3 {
        sum += i
    }
    var empty = 0
    for _ in 5..=1 {
        empty += 1
    }
    var stopped = 0
    for i in 0..=mx {
        if i == 3 {
            break
        }
        stopped += 1
    }
    var skipped = 0
    for i in 0..=5 {
        if i == 3 {
            continue
        }
        skipped += 1
    }
    let xs = [10, 20, 30, 40]
    print(\"{touching} {single} {sum} {empty} {stopped} {skipped}\")
    print(\"{xs[1..=2]} {xs[1..2]}\")
}
";
    let (walked, vm) = both(
        vec![("main".to_string(), source.to_string())],
        vec!["main.wzi".to_string()],
    );
    assert_eq!(walked.0, "3 1 6 0 3 5\n[20, 30] [20]\n", "{walked:?}");
    assert_eq!(walked.1, "", "it panicked: {}", walked.1);
    assert_eq!(vm, walked, "the backends disagree");
}

/// One type, one order.
///
/// ADR-0024 §28 makes `Ord` on `Float` IEEE totalOrder, and `<` and `sort`
/// implement it. `min` and `max` used Rust's `f64::min`/`max`, which are IEEE
/// `minimumNumber` — a different order, disagreeing in both directions:
/// `nan > 1.0` was `true` while `max(nan, 1.0)` was `1`, and `-0.0 < 0.0` was
/// `true` while `min(-0.0, 0.0)` was `0`.
///
/// `-0.0` also lost its sign under a precision spec, because `-0.0 < 0.0` is
/// false and that is what decided whether to write one.
#[test]
fn min_and_max_agree_with_less_than() {
    let source = "\
fn main() uses io {
    let nan = 0.0 / 0.0
    print(\"{nan > 1.0} {max(nan, 1.0)} {min(nan, 1.0)}\")
    print(\"{-0.0 < 0.0} {min(-0.0, 0.0)} {max(-0.0, 0.0)}\")
    var xs = [-1.0 / 0.0, -1.0, -0.0, 0.0, 1.0, 1.0 / 0.0, nan]
    xs.sort()
    print(\"{xs}\")
    print(\"{-0.0} {-0.0:.1} {0.0:.1} {-1.5:.1}\")
}
";
    let out = agree("float order", source);
    assert_eq!(
        out,
        "true NaN 1.0\n\
         true -0.0 0.0\n\
         [-inf, -1.0, -0.0, 0.0, 1.0, inf, NaN]\n\
         -0.0 -0.0 0.0 -1.5\n"
    );
}

/// spec/03 guarantees a map remembers the order its entries were inserted in,
/// and a map used as a *key* is still a map when it is read back.
///
/// Keys are sorted so that hashing agrees with equality — two maps holding the
/// same entries are the same key however they were built — and rebuilding the
/// value from that sorted form made the sort observable.
#[test]
fn a_map_used_as_a_key_keeps_its_order() {
    let source = "\
fn main() uses io {
    var m: Map<Map<String, Int>, Int> = [:]
    m[[\"b\": 1, \"a\": 2]] = 7
    print(\"{m}\")
    var n: Map<Map<String, Int>, Int> = [:]
    n[[\"a\": 2, \"b\": 1]] = 9
    print(\"{n}\")
    print(\"{m[[\"a\": 2, \"b\": 1]] ?? 0} {m[[\"b\": 1, \"a\": 2]] ?? 0}\")
}
";
    // The order each was written in survives, and both spellings still find
    // the same entry.
    assert_eq!(
        agree("a map as a key", source),
        "[[\"b\": 1, \"a\": 2]: 7]\n[[\"a\": 2, \"b\": 1]: 9]\n7 7\n"
    );
}

/// An exclusive range whose start is not before its end is empty, and slicing
/// is the one place where that is a panic instead.
///
/// `for i in 0..n` is the shape nearly every loop has, and `n == 0` is an
/// ordinary length; making it a panic would make every such loop wrong. Two
/// slice bounds are positions the author picked in one list, so a start past
/// the end there is a wrong answer rather than a small one.
#[test]
fn an_empty_range_is_empty_and_a_backwards_slice_is_not() {
    let source = "\
fn main() uses io {
    var n = 0
    for _ in 1..0 {
        n += 1
    }
    for _ in 5..5 {
        n += 1
    }
    for _ in 1..=0 {
        n += 1
    }
    for _ in 5..=5 {
        n += 1
    }
    let xs = [10, 20, 30, 40]
    print(\"{n} {xs[2..2]} {xs[4..4]}\")
}
";
    let (walked, vm) = both(
        vec![("main".to_string(), source.to_string())],
        vec!["main.wzi".to_string()],
    );
    assert_eq!(walked.0, "1 [] []\n", "{walked:?}");
    assert_eq!(vm, walked, "the backends disagree");

    let backwards = "\
fn main() uses io {
    let xs = [10, 20, 30, 40]
    print(\"{xs[3..1]}\")
}
";
    let (walked, vm) = both(
        vec![("main".to_string(), backwards.to_string())],
        vec!["main.wzi".to_string()],
    );
    assert!(
        walked.1.contains("slice 3..1 is out of bounds"),
        "{walked:?}"
    );
    assert_eq!(vm, walked, "the backends disagree");
}

/// A failed `assert` on a comparison says what the two sides were.
///
/// "assertion failed" alone is the least useful sentence a test suite can
/// print: the caret already says which assert, and the values are the part
/// nobody has. Both sides are evaluated once, left then right — which is what
/// comparing them did anyway — and rendered the way interpolation renders
/// them, so there is one notion of what a value looks like.
///
/// The two backends build the text by different routes, the tree-walker by
/// formatting and the VM by concatenating a register window, so this is on
/// both.
#[test]
fn a_failed_comparison_shows_both_sides() {
    for (source, expected) in [
        ("assert 1 + 2 == 4", "assertion failed: 3 == 4"),
        ("assert \"abc\" == \"abd\"", "assertion failed: abc == abd"),
        (
            "assert [1, 2] == [1, 3]",
            "assertion failed: [1, 2] == [1, 3]",
        ),
        ("assert 5 < 3", "assertion failed: 5 < 3"),
        ("assert 2.5 >= 9.0", "assertion failed: 2.5 >= 9.0"),
        ("assert 1 != 1", "assertion failed: 1 != 1"),
        // Not a comparison: there are no two sides, and `false` is what it is.
        ("assert false", "assertion failed"),
        ("assert 1 == 2, \"one is not two\"", "one is not two"),
    ] {
        let program = format!("fn main() {{\n    {source}\n}}\n");
        let (walked, vm) = both(
            vec![("main".to_string(), program.clone())],
            vec!["main.wzi".to_string()],
        );
        assert!(
            walked.1.starts_with(&format!("panic: {expected}")),
            "{source}: got {:?}",
            walked.1
        );
        assert_eq!(vm, walked, "the backends disagree on `{source}`");
    }
}

/// Each side is evaluated exactly once, in source order.
///
/// Keeping the operands to show them must not evaluate them twice: a call with
/// an effect on either side would happen twice, and a `var` read after one
/// would see it.
#[test]
fn showing_both_sides_evaluates_neither_twice() {
    let source = "\
fn bump(n: inout Int) -> Int {
    n += 1
    n
}
fn main() {
    var left = 0
    var right = 10
    assert bump(&left) == bump(&right)
}
";
    let (walked, vm) = both(
        vec![("main".to_string(), source.to_string())],
        vec!["main.wzi".to_string()],
    );
    assert!(
        walked.1.starts_with("panic: assertion failed: 1 == 11"),
        "{walked:?}"
    );
    assert_eq!(vm, walked, "the backends disagree");
}
