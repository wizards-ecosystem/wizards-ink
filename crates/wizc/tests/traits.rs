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
    clean(include_str!(
        "fixtures/embedded/programs/traits/interpolation_needs_a_text_form-01.wzi"
    ));
    rejects(
        include_str!("fixtures/embedded/programs/traits/interpolation_needs_a_text_form-02.wzi"),
        "not-displayable",
    );
    // A struct is only showable if every field is.
    rejects(
        include_str!("fixtures/embedded/programs/traits/interpolation_needs_a_text_form-03.wzi"),
        "not-displayable",
    );
}

#[test]
fn a_generic_needs_a_show_bound_to_interpolate() {
    rejects(
        include_str!(
            "fixtures/embedded/programs/traits/a_generic_needs_a_show_bound_to_interpolate-01.wzi"
        ),
        "not-displayable",
    );
    clean(include_str!(
        "fixtures/embedded/programs/traits/a_generic_needs_a_show_bound_to_interpolate-02.wzi"
    ));
}

// ---- Eq ----

#[test]
fn equality_is_structural_and_derived() {
    clean(include_str!(
        "fixtures/embedded/programs/traits/equality_is_structural_and_derived-01.wzi"
    ));
    rejects(
        include_str!("fixtures/embedded/programs/traits/equality_is_structural_and_derived-02.wzi"),
        "missing-bound",
    );
    rejects(
        include_str!("fixtures/embedded/programs/traits/equality_is_structural_and_derived-03.wzi"),
        "missing-bound",
    );
    clean(include_str!(
        "fixtures/embedded/programs/traits/equality_is_structural_and_derived-04.wzi"
    ));
}

#[test]
fn an_ord_bound_induces_eq() {
    clean(include_str!(
        "fixtures/embedded/programs/traits/an_ord_bound_induces_eq-01.wzi"
    ));
}

// ---- Ord ----

#[test]
fn ordering_covers_every_structural_type() {
    clean(include_str!(
        "fixtures/embedded/programs/traits/ordering_covers_every_structural_type-01.wzi"
    ));
    rejects(
        include_str!(
            "fixtures/embedded/programs/traits/ordering_covers_every_structural_type-02.wzi"
        ),
        "missing-bound",
    );
    rejects(
        include_str!(
            "fixtures/embedded/programs/traits/ordering_covers_every_structural_type-03.wzi"
        ),
        "missing-bound",
    );
    clean(include_str!(
        "fixtures/embedded/programs/traits/ordering_covers_every_structural_type-04.wzi"
    ));
}

#[test]
fn sort_needs_an_order_and_gets_one() {
    assert_eq!(
        run(include_str!(
            "fixtures/embedded/programs/traits/sort_needs_an_order_and_gets_one-01.wzi"
        )),
        "[1, 2, 3]\n"
    );
    // Structs sort field by field, enums by variant then payload.
    assert_eq!(
        run(include_str!(
            "fixtures/embedded/programs/traits/sort_needs_an_order_and_gets_one-02.wzi"
        )),
        "[P(x: 1, y: 2), P(x: 1, y: 9), P(x: 2, y: 1)]\n"
    );
    assert_eq!(
        run(include_str!(
            "fixtures/embedded/programs/traits/sort_needs_an_order_and_gets_one-03.wzi"
        )),
        "[Some(1), Some(2), None]\n"
    );
    rejects(
        include_str!("fixtures/embedded/programs/traits/sort_needs_an_order_and_gets_one-04.wzi"),
        "missing-bound",
    );
}

/// IEEE totalOrder distinguishes the signed zeros while every Float stays finite.
#[test]
fn floats_sort_by_total_order() {
    assert_eq!(
        run(include_str!(
            "fixtures/embedded/programs/traits/floats_sort_by_total_order-01.wzi"
        )),
        "[-1.0, -0.0, 0.0, 1.0]\n"
    );
}

// ---- Hash ----

#[test]
fn any_hashable_type_is_a_map_key() {
    assert_eq!(
        run(include_str!(
            "fixtures/embedded/programs/traits/any_hashable_type_is_a_map_key-01.wzi"
        )),
        "6\n"
    );
    assert_eq!(
        run(include_str!(
            "fixtures/embedded/programs/traits/any_hashable_type_is_a_map_key-02.wzi"
        )),
        "here\n"
    );
    assert_eq!(
        run(include_str!(
            "fixtures/embedded/programs/traits/any_hashable_type_is_a_map_key-03.wzi"
        )),
        "7\n"
    );
}

#[test]
fn a_float_can_never_be_a_map_key() {
    rejects(
        include_str!("fixtures/embedded/programs/traits/a_float_can_never_be_a_map_key-01.wzi"),
        "map-key-type",
    );
    rejects(
        include_str!("fixtures/embedded/programs/traits/a_float_can_never_be_a_map_key-02.wzi"),
        "map-key-type",
    );
    rejects(
        include_str!("fixtures/embedded/programs/traits/a_float_can_never_be_a_map_key-03.wzi"),
        "map-key-type",
    );
}

#[test]
fn a_generic_key_needs_a_hash_bound() {
    rejects(
        include_str!("fixtures/embedded/programs/traits/a_generic_key_needs_a_hash_bound-01.wzi"),
        "map-key-type",
    );
    clean(include_str!(
        "fixtures/embedded/programs/traits/a_generic_key_needs_a_hash_bound-02.wzi"
    ));
}

/// A map used as a key hashes by content, not by insertion order — the same
/// rule its `==` already follows.
#[test]
fn map_keys_ignore_insertion_order() {
    assert_eq!(
        run(include_str!(
            "fixtures/embedded/programs/traits/map_keys_ignore_insertion_order-01.wzi"
        )),
        "same\n"
    );
}

// ---- bounds at the call site ----

#[test]
fn a_bound_is_checked_where_the_generic_is_used() {
    let ordered = include_str!(
        "fixtures/embedded/programs/traits/a_bound_is_checked_where_the_generic_is_used-01.wzi"
    );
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
    clean(include_str!(
        "fixtures/embedded/programs/traits/a_bound_flows_through_a_generic_struct-01.wzi"
    ));
    rejects(
        include_str!(
            "fixtures/embedded/programs/traits/a_bound_flows_through_a_generic_struct-02.wzi"
        ),
        "missing-bound",
    );
}

#[test]
fn an_unknown_trait_name_is_an_error() {
    rejects(
        include_str!("fixtures/embedded/programs/traits/an_unknown_trait_name_is_an_error-01.wzi"),
        "unknown-trait",
    );
}
