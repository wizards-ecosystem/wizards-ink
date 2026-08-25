//! `Show`, `Eq`, `Ord`, `Hash`: derived structurally, asked for by bound.

use wizc::project;

fn codes(source: &str) -> Vec<&'static str> {
    let modules = project::with_prelude(vec![project::analyze_source(
        "main",
        "main.wzi",
        source.to_string(),
    )]);
    for module in &modules {
        let diagnostics = module.syntax_diagnostics();
        assert!(diagnostics.is_empty(), "syntax: {diagnostics:?}\n{source}");
    }
    project::check_modules(&modules, 0)
        .module_tables
        .iter()
        .flat_map(|t| t.diagnostics.iter().map(|d| d.code))
        .collect()
}

fn clean(source: &str) {
    let found = codes(source);
    assert!(found.is_empty(), "expected clean, got {found:?}\n{source}");
}

fn rejects(source: &str, code: &str) {
    let found = codes(source);
    assert!(
        found.contains(&code),
        "expected [{code}], got {found:?}\n{source}"
    );
}

/// Runs `main` and returns its output.
fn run(source: &str) -> String {
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn({
            let source = source.to_string();
            move || {
                let modules = project::with_prelude(vec![project::analyze_source(
                    "main", "main.wzi", source,
                )]);
                let checked = project::check_modules(&modules, 0);
                for table in &checked.module_tables {
                    assert!(table.diagnostics.is_empty(), "{:?}", table.diagnostics);
                }
                let units: Vec<_> = modules
                    .iter()
                    .map(|m| wizc::interp::ModuleUnit {
                        name: m.name.clone(),
                        path: m.path.clone(),
                        source: &m.source,
                        ast: &m.lowered.module,
                    })
                    .collect();
                let mut out = Vec::new();
                wizc::interp::run_main(
                    &checked,
                    &units,
                    vec!["main".into()],
                    wizc::interp::eval::TEST_SEED,
                    &mut out,
                )
                .expect("runs");
                String::from_utf8(out).expect("utf-8")
            }
        })
        .expect("thread")
        .join()
        .expect("no panic")
}

// ---- Show ----

#[test]
fn interpolation_needs_a_text_form() {
    clean("struct P {\n    x: Int\n}\n\nfn f(p: P) -> String {\n    \"{p}\"\n}\n");
    rejects(
        "fn f(g: fn(Int) -> Int) -> String {\n    \"{g}\"\n}\n",
        "not-displayable",
    );
    // A struct is only showable if every field is.
    rejects(
        "struct P {\n    go: fn(Int) -> Int\n}\n\nfn f(p: P) -> String {\n    \"{p}\"\n}\n",
        "not-displayable",
    );
}

#[test]
fn a_generic_needs_a_show_bound_to_interpolate() {
    rejects(
        "fn label<T>(x: T) -> String {\n    \"{x}\"\n}\n",
        "not-displayable",
    );
    clean("fn label<T: Show>(x: T) -> String {\n    \"{x}\"\n}\n");
}

// ---- Eq ----

#[test]
fn equality_is_structural_and_derived() {
    clean("struct P {\n    x: Int\n    y: Int\n}\n\nfn f(a: P, b: P) -> Bool {\n    a == b\n}\n");
    rejects(
        "fn f(a: fn(Int) -> Int, b: fn(Int) -> Int) -> Bool {\n    a == b\n}\n",
        "missing-bound",
    );
    rejects(
        "fn f<T>(a: T, b: T) -> Bool {\n    a == b\n}\n",
        "missing-bound",
    );
    clean("fn f<T: Eq>(a: T, b: T) -> Bool {\n    a == b\n}\n");
}

#[test]
fn an_ord_bound_induces_eq() {
    clean("fn f<T: Ord>(a: T, b: T) -> Bool {\n    a == b\n}\n");
}

// ---- Ord ----

#[test]
fn ordering_covers_every_structural_type() {
    clean("struct P {\n    x: Int\n}\n\nfn f(a: P, b: P) -> Bool {\n    a < b\n}\n");
    rejects(
        "fn f(a: Map<String, Int>, b: Map<String, Int>) -> Bool {\n    a < b\n}\n",
        "missing-bound",
    );
    rejects(
        "fn f<T>(a: T, b: T) -> Bool {\n    a < b\n}\n",
        "missing-bound",
    );
    clean("fn f<T: Ord>(a: T, b: T) -> Bool {\n    a < b\n}\n");
}

#[test]
fn sort_needs_an_order_and_gets_one() {
    assert_eq!(
        run("fn main() uses io {\n    var xs = [3, 1, 2]\n    xs.sort()\n    print(\"{xs}\")\n}\n"),
        "[1, 2, 3]\n"
    );
    // Structs sort field by field, enums by variant then payload.
    assert_eq!(
        run(
            "struct P {\n    x: Int\n    y: Int\n}\n\nfn main() uses io {\n    var ps = [P(x: 2, y: 1), P(x: 1, y: 9), P(x: 1, y: 2)]\n    ps.sort()\n    print(\"{ps}\")\n}\n"
        ),
        "[P(x: 1, y: 2), P(x: 1, y: 9), P(x: 2, y: 1)]\n"
    );
    assert_eq!(
        run(
            "fn main() uses io {\n    var xs = [Some(2), None, Some(1)]\n    xs.sort()\n    print(\"{xs}\")\n}\n"
        ),
        "[Some(1), Some(2), None]\n"
    );
    rejects(
        "fn f(ms: List<Map<String, Int>>) {\n    var copy = ms\n    copy.sort()\n}\n",
        "missing-bound",
    );
}

/// IEEE totalOrder: sorting `Float` is total and deterministic, and `NaN` has a
/// place in it rather than poisoning the comparison.
#[test]
fn floats_sort_by_total_order() {
    assert_eq!(
        run(
            "fn main() uses io {\n    var xs = [1.0, 0.0 / 0.0, -1.0, 0.0]\n    xs.sort()\n    print(\"{xs}\")\n}\n"
        ),
        "[-1.0, 0.0, 1.0, NaN]\n"
    );
}

// ---- Hash ----

#[test]
fn any_hashable_type_is_a_map_key() {
    assert_eq!(
        run(
            "fn main() uses io {\n    var counts: Map<(Int, Int), Int> = [:]\n    counts[(1, 2)] = 5\n    counts[(1, 2)] = (counts[(1, 2)] ?? 0) + 1\n    print(\"{counts[(1, 2)] ?? 0}\")\n}\n"
        ),
        "6\n"
    );
    assert_eq!(
        run(
            "struct Cell {\n    row: Int\n    col: Int\n}\n\nfn main() uses io {\n    var seen: Map<Cell, String> = [:]\n    seen[Cell(row: 1, col: 2)] = \"here\"\n    print(seen[Cell(row: 1, col: 2)] ?? \"missing\")\n}\n"
        ),
        "here\n"
    );
    assert_eq!(
        run(
            "fn main() uses io {\n    var m: Map<List<Int>, Int> = [:]\n    m[[1, 2]] = 7\n    print(\"{m[[1, 2]] ?? 0}\")\n}\n"
        ),
        "7\n"
    );
}

#[test]
fn a_float_can_never_be_a_map_key() {
    rejects(
        "fn f(m: Map<Float, Int>) -> Int {\n    m.len()\n}\n",
        "map-key-type",
    );
    rejects(
        "struct P {\n    x: Float\n}\n\nfn f(m: Map<P, Int>) -> Int {\n    m.len()\n}\n",
        "map-key-type",
    );
    rejects(
        "fn f() {\n    var m: Map<(Int, Float), Int> = [:]\n    m[(1, 2.0)] = 3\n}\n",
        "map-key-type",
    );
}

#[test]
fn a_generic_key_needs_a_hash_bound() {
    rejects(
        "fn tally<K>(keys: List<K>) -> Map<K, Int> {\n    var out: Map<K, Int> = [:]\n    for k in keys {\n        out[k] = (out[k] ?? 0) + 1\n    }\n    out\n}\n",
        "map-key-type",
    );
    clean(
        "fn tally<K: Hash>(keys: List<K>) -> Map<K, Int> {\n    var out: Map<K, Int> = [:]\n    for k in keys {\n        out[k] = (out[k] ?? 0) + 1\n    }\n    out\n}\n",
    );
}

/// A map used as a key hashes by content, not by insertion order — the same
/// rule its `==` already follows.
#[test]
fn map_keys_ignore_insertion_order() {
    assert_eq!(
        run(
            "fn main() uses io {\n    var a: Map<String, Int> = [:]\n    a[\"x\"] = 1\n    a[\"y\"] = 2\n    var b: Map<String, Int> = [:]\n    b[\"y\"] = 2\n    b[\"x\"] = 1\n    var outer: Map<Map<String, Int>, String> = [:]\n    outer[a] = \"same\"\n    print(outer[b] ?? \"different\")\n}\n"
        ),
        "same\n"
    );
}

// ---- bounds at the call site ----

#[test]
fn a_bound_is_checked_where_the_generic_is_used() {
    let ordered = "fn largest<T: Ord>(xs: List<T>, fallback: T) -> T {\n    var best = fallback\n    for x in xs {\n        if x > best {\n            best = x\n        }\n    }\n    best\n}\n";
    clean(&format!(
        "{ordered}\nfn f(xs: List<Int>) -> Int {{\n    largest(xs, 0)\n}}\n"
    ));
    rejects(
        &format!(
            "{ordered}\nfn f(ms: List<Map<String, Int>>, empty: Map<String, Int>) -> Map<String, Int> {{\n    largest(ms, empty)\n}}\n"
        ),
        "missing-bound",
    );
}

#[test]
fn a_bound_flows_through_a_generic_struct() {
    clean(
        "struct Keyed<K: Hash, V> {\n    key: K\n    value: V\n}\n\nfn f() -> Keyed<String, Int> {\n    Keyed(key: \"a\", value: 1)\n}\n",
    );
    rejects(
        "struct Keyed<K: Hash, V> {\n    key: K\n    value: V\n}\n\nfn f() -> Keyed<Float, Int> {\n    Keyed(key: 1.0, value: 1)\n}\n",
        "missing-bound",
    );
}

#[test]
fn an_unknown_trait_name_is_an_error() {
    rejects(
        "fn f<T: Sortable>(x: T) -> T {\n    x\n}\n",
        "unknown-trait",
    );
}
