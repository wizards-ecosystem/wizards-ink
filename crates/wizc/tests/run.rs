use std::path::Path;

use wizc::interp::{self, ModuleUnit};
use wizc::project::{self, ModuleData};
use wizc::vm;

fn on_big_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(f)
        .expect("interpreter thread")
        .join()
        .expect("interpreter thread completes")
}

fn analyze(sources: &[(&str, &str)]) -> Vec<ModuleData> {
    project::with_prelude(
        sources
            .iter()
            .map(|(name, source)| {
                project::analyze_source(name, &format!("{name}.wzi"), source.to_string())
            })
            .collect(),
    )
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

/// Checks and runs `fn main()`; returns (run result, captured stdout).
fn run_on_vm(sources: Vec<(String, String)>, args: Vec<String>) -> (Result<(), String>, String) {
    on_big_stack(move || {
        let refs: Vec<(&str, &str)> = sources
            .iter()
            .map(|(n, s)| (n.as_str(), s.as_str()))
            .collect();
        let modules = analyze(&refs);
        let checked = project::check_modules(&modules, 0);
        let units = units(&modules);
        let mut out = Vec::new();
        let result = vm::run_main(
            &checked,
            &units,
            args,
            wizc::interp::eval::TEST_SEED,
            &mut out,
        );
        (result, String::from_utf8(out).expect("utf-8 output"))
    })
}

fn run_modules(sources: Vec<(String, String)>, args: Vec<String>) -> (Result<(), String>, String) {
    on_big_stack(move || {
        let refs: Vec<(&str, &str)> = sources
            .iter()
            .map(|(n, s)| (n.as_str(), s.as_str()))
            .collect();
        let modules = analyze(&refs);
        for m in &modules {
            let diags = m.syntax_diagnostics();
            assert!(diags.is_empty(), "{}: {:?}", m.name, diags);
        }
        let checked = project::check_modules(&modules, 0);
        for (m, t) in modules.iter().zip(&checked.module_tables) {
            assert!(t.diagnostics.is_empty(), "{}: {:?}", m.name, t.diagnostics);
        }
        let units = units(&modules);
        let mut out = Vec::new();
        let result = interp::run_main(
            &checked,
            &units,
            args,
            wizc::interp::eval::TEST_SEED,
            &mut out,
        );
        (result, String::from_utf8(out).expect("utf-8 output"))
    })
}

fn run(source: &str) -> (Result<(), String>, String) {
    run_modules(
        vec![("main".to_string(), source.to_string())],
        vec!["main".to_string()],
    )
}

fn run_ok(source: &str) -> String {
    let (result, out) = run(source);
    if let Err(panic) = result {
        panic!("unexpected panic:\n{panic}\n--- output so far:\n{out}");
    }
    out
}

fn run_panics(source: &str) -> String {
    let (result, out) = run(source);
    match result {
        Err(panic) => panic,
        Ok(()) => panic!("expected a panic, got output:\n{out}"),
    }
}

// ---- the acceptance corpus ----

/// Every `.wzi` in one example directory, sorted.
fn corpus(version: &str) -> Vec<std::path::PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(version);
    let mut paths: Vec<_> = std::fs::read_dir(&dir)
        .expect("corpus directory")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "wzi"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "no examples in {}", dir.display());
    paths
}

/// Every example runs, and its output matches the recorded one byte for byte.
fn run_to_golden(version: &str, golden_subdir: &str) {
    let golden_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(golden_subdir);
    for path in corpus(version) {
        let stem = path.file_stem().unwrap().to_string_lossy().to_string();
        let source = std::fs::read_to_string(&path).expect("readable example");
        let golden_path = golden_dir.join(format!("{stem}.out"));
        let golden = std::fs::read_to_string(&golden_path)
            .unwrap_or_else(|_| panic!("missing golden file {}", golden_path.display()))
            .replace("\r\n", "\n");

        let sources = vec![(stem.clone(), source)];
        let args = vec![format!("{stem}.wzi")];
        let (result, out) = run_modules(sources.clone(), args.clone());
        // The tree-walker is v0.1's reference backend: where it says a program
        // needs the VM, the VM is what produces the golden.
        let (result, out) = match &result {
            Err(panic) if panic.contains(interp::VM_ONLY) => run_on_vm(sources, args),
            _ => (result, out),
        };
        if let Err(panic) = result {
            panic!("{stem} panicked:\n{panic}");
        }
        assert_eq!(out, golden, "{stem}: output diverged from golden file");
    }
}

#[test]
fn v01_examples_run_to_golden_output() {
    run_to_golden("v0.1", ".");
}

#[test]
fn v02_examples_run_to_golden_output() {
    run_to_golden("v0.2", "v0.2");
}

/// Every test block in a corpus passes; returns how many ran.
fn corpus_test_blocks(version: &str) -> usize {
    let mut total = 0;
    for path in corpus(version) {
        let stem = path.file_stem().unwrap().to_string_lossy().to_string();
        let source = std::fs::read_to_string(&path).expect("readable example");
        let outcome = on_big_stack(move || {
            let modules = analyze(&[(&stem, &source)]);
            let checked = project::check_modules(&modules, 0);
            let units = units(&modules);
            let walked = interp::run_tests(&checked, &units, wizc::interp::eval::TEST_SEED, None);
            let vm_only = |run: &interp::TestRun| {
                run.failure
                    .as_deref()
                    .is_some_and(|report| report.contains(interp::VM_ONLY))
            };
            let outcome = if walked.tests.iter().any(vm_only) {
                vm::run_tests(&checked, &units, wizc::interp::eval::TEST_SEED, None)
            } else {
                walked
            };
            let failures: Vec<interp::TestRun> = outcome
                .tests
                .iter()
                .filter(|t| t.failure.is_some())
                .cloned()
                .collect();
            (outcome.passed(), failures)
        });
        assert!(outcome.1.is_empty(), "failed tests: {:?}", outcome.1);
        total += outcome.0;
    }
    total
}

#[test]
fn v01_example_test_blocks_all_pass() {
    assert!(corpus_test_blocks("v0.1") >= 9);
}

#[test]
fn v02_example_test_blocks_all_pass() {
    assert!(corpus_test_blocks("v0.2") >= 3);
}

// ---- semantics probes beyond the corpus ----

#[test]
fn value_semantics_are_deep() {
    let out = run_ok(
        "struct Inner {\n    items: List<Int>\n}\nstruct Outer {\n    inner: Inner\n}\nfn main() uses io {\n    var a = Outer(inner: Inner(items: [1, 2]))\n    let b = a\n    a.inner.items[0] = 99\n    print(\"{a.inner.items}\")\n    print(\"{b.inner.items}\")\n}\n",
    );
    assert_eq!(out, "[99, 2]\n[1, 2]\n");
}

#[test]
fn inout_paths_reach_fields_indexes_and_slices() {
    let out = run_ok(
        "struct P {\n    x: Int\n    y: Int\n}\nfn bump(n: inout Int) {\n    n += 1\n}\nfn rev(seg: inout List<Int>) {\n    var out: List<Int> = []\n    var i = seg.len()\n    for i > 0 {\n        i -= 1\n        out.push(seg[i])\n    }\n    seg = out\n}\nfn main() uses io {\n    var p = P(x: 1, y: 10)\n    bump(&p.x)\n    var xs = [1, 2, 3, 4, 5]\n    bump(&xs[2])\n    var m = [\"a\": 5]\n    bump(&m[\"a\"])\n    rev(&xs[1..4])\n    print(\"{p.x} {xs} {m[\"a\"] ?? 0}\")\n}\n",
    );
    assert_eq!(out, "2 [1, 4, 4, 2, 5] 6\n");
}

#[test]
fn slice_reads_and_writes() {
    let out = run_ok(
        "fn main() uses io {\n    var xs = [1, 2, 3, 4, 5]\n    let mid = xs[1..4]\n    xs[0..2] = [9]\n    print(\"{mid} {xs}\")\n    let s = \"wizards\"\n    print(s[0..3])\n}\n",
    );
    assert_eq!(out, "[2, 3, 4] [9, 3, 4, 5]\nwiz\n");
}

#[test]
fn nonescaping_closures_share_mutations() {
    let out = run_ok(
        "fn main() uses io {\n    var total = 0\n    let doubled = [1, 2, 3].map(fn(n) {\n        total += n\n        n * 2\n    })\n    print(\"{doubled} {total}\")\n}\n",
    );
    assert_eq!(out, "[2, 4, 6] 6\n");
}

#[test]
fn escaping_closures_snapshot_captures() {
    let out = run_ok(
        "fn main() uses io {\n    var count = 10\n    let report = fn() -> Int { count }\n    count = 99\n    print(\"{report()}\")\n}\n",
    );
    assert_eq!(out, "10\n");
}

#[test]
fn optional_chain_short_circuits_argument_evaluation() {
    let out = run_ok(
        "fn describe(s: String, extra: String) -> String {\n    \"{s}{extra}\"\n}\nfn noisy() -> String uses io {\n    print(\"evaluated\")\n    \"!\"\n}\nfn main() uses io {\n    let absent: Option<String> = None\n    let r = absent?.describe(noisy())\n    print(\"{r.is_none()}\")\n}\n",
    );
    assert_eq!(out, "true\n");
}

#[test]
fn tuple_assignment_swaps() {
    let out = run_ok(
        "fn main() uses io {\n    var a = 1\n    var b = 2\n    (a, b) = (b, a)\n    print(\"{a} {b}\")\n}\n",
    );
    assert_eq!(out, "2 1\n");
}

#[test]
fn constants_evaluate_in_dependency_order() {
    let out = run_ok(
        "let AREA = WIDTH * HEIGHT\nlet WIDTH = 6\nlet HEIGHT = 7\nfn main() uses io {\n    print(\"{AREA}\")\n}\n",
    );
    assert_eq!(out, "42\n");
}

#[test]
fn generic_functions_run_type_erased() {
    let out = run_ok(
        "struct Pair<A, B> {\n    first: A\n    second: B\n}\nfn swap_pair<A, B>(p: Pair<A, B>) -> Pair<B, A> {\n    Pair(first: p.second, second: p.first)\n}\nfn main() uses io {\n    let q = swap_pair(Pair(first: 1, second: \"a\"))\n    print(\"{q.first} {q.second}\")\n}\n",
    );
    assert_eq!(out, "a 1\n");
}

#[test]
fn project_modules_run_qualified() {
    let geometry = "pub struct Point {\n    x: Float\n    y: Float\n}\n\npub let ORIGIN = Point(x: 0.0, y: 0.0)\n\npub fn norm(p: Point) -> Float {\n    sqrt(p.x * p.x + p.y * p.y)\n}\n";
    let main = "import geometry\n\nfn main() uses io {\n    let p = geometry.Point(x: 3.0, y: 4.0)\n    print(\"{geometry.norm(p)} {geometry.ORIGIN.x}\")\n}\n";
    let (result, out) = run_modules(
        vec![
            ("main".to_string(), main.to_string()),
            ("geometry".to_string(), geometry.to_string()),
        ],
        vec!["main".to_string()],
    );
    result.expect("runs clean");
    assert_eq!(out, "5.0 0.0\n");
}

// ---- panics: traps are real and carry positions ----

#[test]
fn int_overflow_traps() {
    let panic = run_panics("fn main() {\n    var n = 9_223_372_036_854_775_807\n    n += 1\n}\n");
    assert!(panic.contains("Int overflow"), "{panic}");
    assert!(panic.contains("main.wzi:3"), "{panic}");
}

#[test]
fn division_by_zero_traps() {
    let panic = run_panics("fn main() {\n    let z = 0\n    let _ = 1 / z\n}\n");
    assert!(panic.contains("division by zero"), "{panic}");
}

#[test]
fn out_of_bounds_traps() {
    let panic = run_panics("fn main() {\n    let xs = [1]\n    let _ = xs[5]\n}\n");
    assert!(panic.contains("out of bounds"), "{panic}");
}

#[test]
fn unwrap_none_traps_with_stack() {
    let panic = run_panics(
        "fn deep() -> Int {\n    let n: Option<Int> = None\n    n.unwrap()\n}\nfn mid() -> Int {\n    deep()\n}\nfn main() {\n    let _ = mid()\n}\n",
    );
    assert!(panic.contains("unwrap on None"), "{panic}");
    assert!(panic.contains("in deep"), "{panic}");
    assert!(panic.contains("in mid"), "{panic}");
}

#[test]
fn assert_messages_interpolate() {
    let panic = run_panics(
        "fn main() {\n    let total = 90\n    assert total == 100, \"percentages must sum to 100, got {total}\"\n}\n",
    );
    assert!(panic.contains("got 90"), "{panic}");
}

#[test]
fn float_semantics_are_ieee() {
    let out = run_ok(
        "fn main() uses io {\n    let inf = 1.0 / 0.0\n    let nan = 0.0 / 0.0\n    print(\"{inf} {nan} {nan == nan} {-0.0 == 0.0}\")\n}\n",
    );
    assert_eq!(out, "inf NaN false true\n");
}

#[test]
fn integer_division_truncates_toward_zero() {
    let out = run_ok("fn main() uses io {\n    print(\"{-7 / 2} {-7 % 2}\")\n}\n");
    assert_eq!(out, "-3 -1\n");
}

#[test]
fn map_iteration_is_insertion_ordered() {
    let out = run_ok(
        "fn main() uses io {\n    var m = [\"b\": 1, \"a\": 2]\n    m[\"c\"] = 3\n    m[\"b\"] = 9\n    let _ = m.remove(\"a\")\n    m[\"a\"] = 4\n    var keys: List<String> = []\n    for (k, _) in m {\n        keys.push(k)\n    }\n    print(keys.join(\"\"))\n}\n",
    );
    assert_eq!(out, "bca\n");
}

/// `inout` is call-by-value-result, and "result" means every way out.
///
/// [spec/05](../../../docs/spec/05-functions.md) now says so: the copy goes
/// back when the callee returns, whether that return carries an `Err`, comes
/// from an early `return`, or falls off the end. A write-back conditional on
/// how a function ended would make `inout` a reference in the easy case and
/// something else in the hard one.
#[test]
fn inout_writes_back_on_every_way_out() {
    let out = run_ok(
        "fn fails() -> Result<Int, String> {\n    Err(\"no\")\n}\n\
         fn errs(x: inout Int) -> Result<Int, String> {\n    x = 1\n    let n = try fails()\n    Ok(n)\n}\n\
         fn early(x: inout Int) -> Int {\n    x = 2\n    if true {\n        return 7\n    }\n    x = 99\n    8\n}\n\
         fn broke(x: inout Int) {\n    for i in 0..5 {\n        x += 1\n        if i == 2 {\n            break\n        }\n    }\n}\n\
         fn main() uses io {\n\
         \x20   var a = 0\n    let r = errs(&a)\n\
         \x20   var b = 0\n    let s = early(&b)\n\
         \x20   var c = 0\n    broke(&c)\n\
         \x20   print(\"{a} {r} {b} {s} {c}\")\n}\n",
    );
    assert_eq!(out, "1 Err(\"no\") 2 7 3\n");
}

/// What every format spec actually renders, on both backends.
///
/// [spec/08](../../../docs/spec/08-strings.md) gives the grammar and a table of
/// meanings; this is the table run rather than read. Negative hex is here
/// because it is the one the spec had to choose: sign-magnitude, since `Int` is
/// one 64-bit type and a two's-complement rendering states a width nobody wrote.
#[test]
fn every_format_spec_renders_what_the_table_says() {
    let out = run_ok(
        "fn main() uses io {\n\
         \x20   let n = 1234567\n\
         \x20   let f = 3.14159\n\
         \x20   let s = \"hi\"\n\
         \x20   print(\"{n:,}|{n:+}|{n:08}|{n:x}|{n:X}|{n:b}|{n:+,}|{n:>10}|{n:^11}\")\n\
         \x20   print(\"{-42:,}|{-42:08}|{-42:+}|{-255:x}|{-255:b}|{0:x}\")\n\
         \x20   print(\"{f:.2}|{f:.0}|{f:8.2}|{f:<8.2}|{f:^8.2}|{f:+.2}|{f:e}|{f:.1%}|{f:08.2}\")\n\
         \x20   print(\"{s:<5}|{s:>5}|{s:^5}|{s:2}|{true:>6}\")\n\
         \x20   print(\"{1234567.5:,}|{1234567.5:,.2}\")\n}\n",
    );
    assert_eq!(
        out,
        "1,234,567|+1234567|01234567|12d687|12D687|100101101011010000111|+1,234,567|   1234567|  1234567  \n\
         -42|-0000042|-42|-ff|-11111111|0\n\
         3.14|3|    3.14|3.14    |  3.14  |+3.14|3.14159e0|314.2%|00003.14\n\
         hi   |   hi| hi  |hi|  true\n\
         1,234,567.5|1,234,567.50\n"
    );
}
