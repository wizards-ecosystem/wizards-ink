//! `Show`, `Eq`, `Ord`, `Hash`, `Data`: derived structurally, asked for by bound.

use wizc::project;

fn codes(source: &str) -> Vec<&'static str> {
    codes_in_modules(
        vec![project::analyze_source("main", "main.wzi", source.to_string()).unwrap()],
        0,
    )
}

fn codes_in_modules(modules: Vec<project::ModuleData>, entry: usize) -> Vec<&'static str> {
    let modules = project::with_prelude(modules).unwrap();
    for module in &modules {
        let diagnostics = module.syntax_diagnostics();
        assert!(
            diagnostics.is_empty(),
            "syntax in {}: {diagnostics:?}",
            module.path
        );
    }
    project::check_modules(&modules, entry)
        .unwrap()
        .module_tables()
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
    std::thread::spawn({
        let source = source.to_string();
        move || {
            let modules = project::with_prelude(vec![
                project::analyze_source("main", "main.wzi", source).unwrap(),
            ])
            .unwrap();
            let checked = project::check_modules(&modules, 0).unwrap();
            for table in checked.module_tables() {
                assert!(table.diagnostics.is_empty(), "{:?}", table.diagnostics);
            }
            let units: Vec<_> = modules.iter().map(|m| m.unit()).collect();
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

/// Numeric order ties the signed zeros; stable sort preserves their Show representations.
#[test]
fn floats_sort_stably_by_numeric_order() {
    assert_eq!(
        run(include_str!(
            "fixtures/embedded/programs/traits/floats_sort_stably_by_numeric_order-01.wzi"
        )),
        "[-1.0, 0.0, -0.0, 1.0]\n"
    );
}

#[test]
fn desc_traits_follow_the_payload() {
    clean(include_str!(
        "fixtures/embedded/programs/traits/desc_traits_follow_the_payload-01.wzi"
    ));
    rejects(
        include_str!("fixtures/embedded/programs/traits/desc_traits_follow_the_payload-02.wzi"),
        "map-key-type",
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

/// A map used as a key hashes by content, not by insertion order: the same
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
fn signature_trait_checks_ignore_declaration_order() {
    for source in [
        include_str!(
            "fixtures/embedded/programs/traits/trait_checks_ignore_declaration_order-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/traits/trait_checks_ignore_declaration_order-02.wzi"
        ),
    ] {
        assert_eq!(
            codes(source),
            vec!["map-key-type", "set-element-type", "missing-bound"]
        );
    }
}

#[test]
fn signature_trait_checks_see_imported_nominal_bodies_in_either_module_order() {
    const MAIN: &str = include_str!(
        "fixtures/embedded/programs/traits/trait_checks_see_imported_nominal_bodies-01.wzi"
    );
    const KEYS: &str = include_str!(
        "fixtures/embedded/programs/traits/trait_checks_see_imported_nominal_bodies-02.wzi"
    );

    for keys_first in [false, true] {
        let main = project::analyze_source("main", "main.wzi", MAIN.to_string()).unwrap();
        let keys = project::analyze_source("keys", "keys.wzi", KEYS.to_string()).unwrap();
        let (modules, entry) = if keys_first {
            (vec![keys, main], 1)
        } else {
            (vec![main, keys], 0)
        };
        assert_eq!(
            codes_in_modules(modules, entry),
            vec!["map-key-type", "set-element-type", "missing-bound"]
        );
    }
}

#[test]
fn recursive_derivation_tracks_transformed_arguments_without_expanding_them() {
    rejects(
        include_str!(
            "fixtures/embedded/programs/traits/a_transformed_recursive_argument_still_has_to_hash-01.wzi"
        ),
        "map-key-type",
    );
    clean(include_str!(
        "fixtures/embedded/programs/traits/growing_polymorphic_recursion_derives_structurally-01.wzi"
    ));
}

// ---- identity-free data ----

#[test]
fn data_is_a_public_structural_bound() {
    clean(include_str!(
        "fixtures/embedded/programs/traits/data_is_a_public_structural_bound-01.wzi"
    ));
    rejects(
        include_str!("fixtures/embedded/programs/traits/data_is_a_public_structural_bound-02.wzi"),
        "missing-bound",
    );
}

#[test]
fn pure_recursive_data_can_cross_identity_boundaries() {
    clean(include_str!(
        "fixtures/embedded/programs/traits/pure_recursive_data_can_cross_identity_boundaries-01.wzi"
    ));
}

#[test]
fn identity_owned_payloads_reject_transitive_identities() {
    for source in [
        include_str!("fixtures/embedded/programs/traits/a_channel_cannot_own_a_closure-01.wzi"),
        include_str!(
            "fixtures/embedded/programs/traits/a_channel_cannot_own_itself_through_a_nominal-01.wzi"
        ),
        include_str!("fixtures/embedded/programs/traits/a_task_result_cannot_be_a_channel-01.wzi"),
        include_str!("fixtures/embedded/programs/traits/a_task_result_cannot_be_a_function-01.wzi"),
        include_str!(
            "fixtures/embedded/programs/traits/inferred_channel_messages_still_require_data-01.wzi"
        ),
    ] {
        assert_eq!(codes(source), vec!["missing-bound"], "{source}");
    }
}

#[test]
fn identities_can_still_live_in_ordinary_value_collections() {
    clean(include_str!(
        "fixtures/embedded/programs/traits/identities_can_still_live_in_ordinary_value_collections-01.wzi"
    ));
}

#[test]
fn an_unknown_trait_name_is_an_error() {
    rejects(
        include_str!("fixtures/embedded/programs/traits/an_unknown_trait_name_is_an_error-01.wzi"),
        "unknown-trait",
    );
}

// ---- explicit interfaces (ADR-0133) ----

/// `interface` and `conform` are keywords, and a program that uses either as a
/// name is told which record took the word.
#[test]
fn a_reserved_spelling_names_its_record() {
    for source in [
        include_str!(
            "fixtures/embedded/syntax-errors/interfaces/a_reserved_spelling_names_its_record-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/syntax-errors/interfaces/a_reserved_spelling_names_its_record-02.wzi"
        ),
    ] {
        let parsed = wizc::syntax::parse(source).expect("the parser never panics");
        assert!(!parsed.diagnostics.is_empty(), "{source}");
        for diagnostic in &parsed.diagnostics {
            assert_eq!(diagnostic.code, "keyword-name", "{source}");
            assert!(
                diagnostic.message.contains("ADR-0133"),
                "{}",
                diagnostic.message
            );
        }
    }
}

/// What every text that shows an interface says until the checker lands.
const UNTIL_CHECKED: &str =
    "an `interface` or `conform` declaration is refused with `unchecked-interface`";

/// What a text that states a reserved choice as a rule says beside it.
const RESERVED: &str = "a shape no program compiles with is reserved, not frozen";

/// The refusal of `trait` and `impl` names the mechanism Wizzy has instead,
/// apart from the caveat that follows it, which names both words too.
#[test]
fn trait_and_impl_point_at_interfaces() {
    for (source, keyword) in [
        (
            include_str!(
                "fixtures/embedded/syntax-errors/resilience/one_mistake_is_reported_once-01.wzi"
            ),
            "interface",
        ),
        (
            include_str!(
                "fixtures/embedded/syntax-errors/resilience/one_mistake_is_reported_once-02.wzi"
            ),
            "conform",
        ),
    ] {
        let parsed = wizc::syntax::parse(source).expect("the parser never panics");
        let refusal = parsed
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.code == "no-user-traits")
            .expect("a `trait` or `impl` item is refused");
        let (mechanism, caveat) = refusal
            .message
            .split_once(" (until ")
            .expect("the interim caveat follows the mechanism");
        assert!(
            mechanism.contains(&format!("`{keyword}`")),
            "{}",
            refusal.message
        );
        assert!(caveat.contains(UNTIL_CHECKED), "{}", refusal.message);
    }
}

/// Every explanation that shows an interface says it is refused, and the
/// four that state a reserved choice as a rule say it can still change.
#[test]
fn explanations_that_show_an_interface_say_it_is_refused() {
    for (code, states_a_rule) in [
        ("no-user-traits", false),
        ("requirement-body", true),
        ("expected-requirement", true),
        ("expected-implementation", true),
        ("pub-conformance", true),
    ] {
        let explanation = wizc::explain::explain(code).expect("an explanation");
        let normalized = explanation.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(normalized.contains(UNTIL_CHECKED), "{code}: {normalized}");
        assert_eq!(normalized.contains(RESERVED), states_a_rule, "{code}");
    }
}

/// Both declarations parse and format, and the checker refuses each one a
/// program declares, so no program compiles with an interface yet.
#[test]
fn the_checker_refuses_each_interface_and_conformance() {
    for source in [
        include_str!(
            "fixtures/embedded/programs/fmt/interface_declarations_format_idempotently-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/fmt/interface_declarations_format_idempotently-02.wzi"
        ),
    ] {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
        ])
        .unwrap();
        let syntax = modules[0].syntax_diagnostics();
        assert!(syntax.is_empty(), "{syntax:?}");
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(checked.has_errors());
        let refusals: Vec<_> = checked
            .module_tables()
            .iter()
            .flat_map(|table| table.diagnostics.iter())
            .filter(|diagnostic| diagnostic.code == "unchecked-interface")
            .collect();
        assert_eq!(refusals.len(), 2, "one interface and one conformance");
        for refusal in refusals {
            assert!(refusal.message.contains("G-046"), "{}", refusal.message);
            assert!(refusal.message.contains("ADR-0133"), "{}", refusal.message);
            assert!(
                refusal
                    .message
                    .ends_with("its shape is reserved, not frozen (ADR-0122)"),
                "{}",
                refusal.message
            );
        }
    }
    assert!(wizc::explain::explain("unchecked-interface").is_some());
}
