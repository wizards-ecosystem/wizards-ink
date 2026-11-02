use wizc::project;
use wizc::syntax;

const DOMAINS: [(&str, &str, &str); 10] = [
    ("Int8", "-128", "127"),
    ("Int16", "-32768", "32767"),
    ("Int32", "-2147483648", "2147483647"),
    ("Int", "-9223372036854775808", "9223372036854775807"),
    (
        "Int128",
        "-170141183460469231731687303715884105728",
        "170141183460469231731687303715884105727",
    ),
    ("Uint8", "0", "255"),
    ("Uint16", "0", "65535"),
    ("Uint32", "0", "4294967295"),
    ("Uint64", "0", "18446744073709551615"),
    ("Uint128", "0", "340282366920938463463374607431768211455"),
];

fn table_codes(checked: &wizc::check::Checked) -> Vec<String> {
    checked
        .module_tables()
        .iter()
        .flat_map(|tables| {
            tables
                .diagnostics
                .iter()
                .map(|diagnostic| diagnostic.code.to_string())
        })
        .collect()
}

fn checked_codes(source: &str) -> Vec<String> {
    let lexed = syntax::lex(source).unwrap();
    assert_eq!(lexed.diagnostics, vec![], "lex errors");
    let parsed = syntax::parse(source).unwrap();
    assert_eq!(parsed.diagnostics, vec![], "parse errors");
    let lowered = wizc::lower::lower(source).unwrap();
    assert_eq!(lowered.diagnostics, vec![], "lowering errors");
    let checked = wizc::check::check_program(&[("main".to_string(), &lowered.module)], 0).unwrap();
    table_codes(&checked)
}

fn code_count(codes: &[String], code: &str) -> usize {
    codes.iter().filter(|found| found.as_str() == code).count()
}

fn imported_module_diagnostics(imported: (&str, &str), main: &str) -> Vec<(String, String)> {
    let imported_module = wizc::lower::lower(imported.1).unwrap();
    let main_module = wizc::lower::lower(main).unwrap();
    let checked = wizc::check::check_program(
        &[
            (imported.0.to_string(), &imported_module.module),
            ("main".to_string(), &main_module.module),
        ],
        1,
    )
    .unwrap();
    checked
        .module_tables()
        .iter()
        .flat_map(|tables| &tables.diagnostics)
        .map(|diagnostic| (diagnostic.code.to_string(), diagnostic.message.clone()))
        .collect()
}

fn imported_module_codes(imported: (&str, &str), main: &str) -> Vec<String> {
    imported_module_diagnostics(imported, main)
        .into_iter()
        .map(|(code, _)| code)
        .collect()
}

fn assert_clean(source: &str) {
    let codes = checked_codes(source);
    assert!(codes.is_empty(), "expected clean, got {codes:?}\n{source}");
}

fn assert_code(source: &str, code: &str) {
    let codes = checked_codes(source);
    assert!(
        codes.iter().any(|candidate| candidate == code),
        "expected [{code}], got {codes:?}\n{source}"
    );
}

fn checked_messages(source: &str) -> Vec<String> {
    let lowered = wizc::lower::lower(source).unwrap();
    let checked = wizc::check::check_program(&[("main".to_string(), &lowered.module)], 0).unwrap();
    checked
        .module_tables()
        .iter()
        .flat_map(|tables| {
            tables
                .diagnostics
                .iter()
                .map(|diagnostic| diagnostic.message.clone())
        })
        .collect()
}

/// Literal ranges are decided in lowering: the diagnostics [`checked_codes`] insists are absent.
fn literal_codes(source: &str) -> Vec<String> {
    let lexed = syntax::lex(source).unwrap();
    let parsed = syntax::parse(source).unwrap();
    let lowered = wizc::lower::lower(source).unwrap();
    lexed
        .diagnostics
        .iter()
        .chain(parsed.diagnostics.iter())
        .chain(lowered.diagnostics.iter())
        .map(|diagnostic| diagnostic.code.to_string())
        .collect()
}

/// Generated because the size is the property ([ADR-0121]); a fixture would pin it.
fn generated(body: impl Fn(&mut Vec<String>)) -> String {
    let mut lines = vec!["fn main() {".to_string(), "    let v0 = 1".to_string()];
    body(&mut lines);
    lines.push("}".to_string());
    lines.push(String::new());
    lines.join("\n")
}

fn doubling_program(inner: &str) -> String {
    let lines = vec![
        "fn pair<T>(x: T) -> (T, T) {".to_string(),
        "    return (x, x)".to_string(),
        "}".to_string(),
        String::new(),
        "fn sink<T>(x: T) -> Int {".to_string(),
        "    return 1".to_string(),
        "}".to_string(),
        String::new(),
        "fn main() {".to_string(),
        format!("    let _ = {inner}"),
        "}".to_string(),
        String::new(),
    ];
    lines.join("\n")
}

fn nested_pairs(depth: usize) -> String {
    format!("{}1{}", "pair(".repeat(depth), ")".repeat(depth))
}

/// One past a bound, computed digit by digit rather than by any integer type.
fn beyond(bound: &str, step_down: bool) -> String {
    let (negative, digits) = match bound.strip_prefix('-') {
        Some(digits) => (true, digits),
        None => (false, bound),
    };
    if step_down && !negative && digits == "0" {
        return "-1".to_string();
    }
    let mut digits: Vec<u8> = digits.bytes().map(|digit| digit - b'0').collect();
    let mut index = digits.len();
    loop {
        index -= 1;
        if digits[index] == 9 {
            digits[index] = 0;
            if index == 0 {
                digits.insert(0, 1);
                break;
            }
        } else {
            digits[index] += 1;
            break;
        }
    }
    let text: String = digits
        .iter()
        .map(|digit| char::from(b'0' + digit))
        .collect();
    if negative { format!("-{text}") } else { text }
}

/// A heap's one observable order is pop order ([ADR-0094]).
#[test]
fn a_heap_is_not_iterable_sorted_or_a_key() {
    for (source, code) in [
        (
            include_str!(
                "fixtures/embedded/programs/check/a_heap_is_not_iterable_sorted_or_a_key-01.wzi"
            ),
            "not-iterable",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/a_heap_is_not_iterable_sorted_or_a_key-02.wzi"
            ),
            "map-key-type",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/a_heap_is_not_iterable_sorted_or_a_key-03.wzi"
            ),
            "missing-bound",
        ),
    ] {
        assert_code(source, code);
    }
}

/// The whole chain needs `Ord` once, so one mistake is one diagnostic.
#[test]
fn an_ordering_chain_compares_one_ordered_type() {
    let mut codes = checked_codes(include_str!(
        "fixtures/embedded/programs/check/an_ordering_chain_compares_one_ordered_type-01.wzi"
    ));
    codes.sort();
    assert_eq!(codes, ["missing-bound", "missing-bound", "type-mismatch"]);
}

/// `match` stays the exhaustive construct ([ADR-0136]).
#[test]
fn a_conditional_pattern_must_be_refutable() {
    let mut codes = checked_codes(include_str!(
        "fixtures/embedded/programs/check/a_conditional_pattern_must_be_refutable-01.wzi"
    ));
    codes.sort();
    assert_eq!(codes, ["irrefutable-let-pattern"; 3]);
    let mut codes = checked_codes(include_str!(
        "fixtures/embedded/programs/check/a_conditional_pattern_must_be_refutable-02.wzi"
    ));
    codes.sort();
    assert_eq!(codes, ["type-mismatch", "type-mismatch", "unknown-name"]);
}

/// The binding takes the error type, so the value it annotates draws no `cannot-infer`.
#[test]
fn an_invalid_annotation_settles_its_binding() {
    assert_eq!(
        checked_codes(include_str!(
            "fixtures/embedded/programs/check/an_invalid_annotation_settles_its_binding-01.wzi"
        )),
        ["unknown-type", "unknown-type"]
    );
    assert_eq!(
        checked_codes(include_str!(
            "fixtures/embedded/programs/check/an_invalid_annotation_settles_its_binding-02.wzi"
        )),
        ["unknown-type"]
    );
    assert_eq!(
        checked_codes(include_str!(
            "fixtures/embedded/programs/check/an_invalid_annotation_settles_its_binding-03.wzi"
        )),
        ["cannot-infer"]
    );
    // One unsettled value reports once, where it was introduced.
    let diagnostics = wizc::check::check_program(
        &[(
            "main".to_string(),
            &wizc::lower::lower(include_str!(
                "fixtures/embedded/programs/check/an_invalid_annotation_settles_its_binding-04.wzi"
            ))
            .unwrap()
            .module,
        )],
        0,
    )
    .unwrap();
    let found: Vec<_> = diagnostics
        .module_tables()
        .iter()
        .flat_map(|tables| {
            tables
                .diagnostics
                .iter()
                .map(|diagnostic| (diagnostic.code, diagnostic.span.start))
        })
        .collect();
    assert_eq!(found, [("cannot-infer", 28)]);
}

#[test]
fn list_extrema_require_an_ordered_element() {
    assert_code(
        include_str!(
            "fixtures/embedded/programs/check/list_extrema_require_an_ordered_element-01.wzi"
        ),
        "missing-bound",
    );
}

#[test]
fn parameter_binders_are_irrefutable_and_inout_is_a_plain_name() {
    assert_clean(include_str!(
        "fixtures/embedded/templates/parameter_patterns/clean-01.wzi"
    ));
    let diagnostic_source =
        include_str!("fixtures/embedded/templates/parameter_patterns/diagnostics-01.wzi");
    for code in [
        "refutable-binder",
        "duplicate-binding",
        "inout-pattern",
        "unknown-label",
    ] {
        assert_code(diagnostic_source, code);
    }
    let codes = checked_codes(include_str!(
        "fixtures/embedded/templates/parameter_patterns/recovery-01.wzi"
    ));
    assert_eq!(code_count(&codes, "refutable-binder"), 1);
}

#[test]
fn mutating_iteration_requires_one_mutable_list_place() {
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/mutating_iteration_requires_one_mutable_list_place-01.wzi"
    ));
    let diagnostics = include_str!(
        "fixtures/embedded/programs/check/mutating_iteration_requires_one_mutable_list_place-02.wzi"
    );
    for code in ["immutable", "inout-for-list", "inout-loop-pattern"] {
        assert_code(diagnostics, code);
    }
}

#[test]
fn mutating_iteration_holds_storage_not_a_spelling() {
    let diagnostics = include_str!(
        "fixtures/embedded/programs/check/mutating_iteration_holds_storage_not_a_spelling-01.wzi"
    );
    assert_eq!(
        checked_codes(diagnostics)
            .iter()
            .filter(|code| code.as_str() == "exclusivity")
            .count(),
        2
    );
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/mutating_iteration_holds_storage_not_a_spelling-02.wzi"
    ));
}

#[test]
fn naming_grammar_is_checked_exactly() {
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/naming_grammar_is_checked_exactly-01.wzi"
    ));
    assert_code(
        include_str!("fixtures/embedded/programs/check/naming_grammar_is_checked_exactly-02.wzi"),
        "noncanonical-name",
    );
}

#[test]
fn lowercase_pattern_names_never_silently_become_variants() {
    let source = include_str!(
        "fixtures/embedded/programs/check/lowercase_pattern_names_never_silently_become_variants-01.wzi"
    );
    assert_code(source, "variant-case");
    assert!(
        checked_messages(source)
            .iter()
            .any(|message| message.contains("Color.Red"))
    );
}

#[test]
fn labelled_first_arguments_resolve_only_plain_name_overloads() {
    assert_clean(include_str!(
        "fixtures/embedded/templates/parameter_patterns/labelled_overloads-01.wzi"
    ));
    assert_code(
        include_str!(
            "fixtures/embedded/templates/parameter_patterns/ambiguous_labelled_overload-01.wzi"
        ),
        "ambiguous-call",
    );
}

#[test]
fn a_let_binding_is_immutable() {
    assert_code(
        include_str!("fixtures/embedded/programs/check/a_let_binding_is_immutable-01.wzi"),
        "immutable",
    );
    assert_code(
        include_str!("fixtures/embedded/programs/check/a_let_binding_is_immutable-02.wzi"),
        "immutable",
    );
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/a_let_binding_is_immutable-03.wzi"
    ));
}

#[test]
fn assigning_unknown_name_suggests() {
    assert_code(
        include_str!("fixtures/embedded/programs/check/assigning_unknown_name_suggests-01.wzi"),
        "unknown-name",
    );
    for source in [
        include_str!("fixtures/embedded/programs/check/assigning_unknown_name_suggests-01.wzi"),
        include_str!("fixtures/embedded/programs/check/assigning_unknown_name_suggests-03.wzi"),
    ] {
        assert!(
            checked_messages(source)
                .iter()
                .any(|message| message.contains("Did you mean `counter`")),
            "{source}"
        );
    }
}

#[test]
fn bare_variants_are_local_values_and_constructors() {
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/bare_variants_are_local_values_and_constructors-01.wzi"
    ));
}

#[test]
fn two_bare_variants_are_always_ambiguous() {
    let source = include_str!(
        "fixtures/embedded/programs/check/two_bare_variants_are_always_ambiguous-01.wzi"
    );
    let codes = checked_codes(source);
    assert_eq!(code_count(&codes, "ambiguous-variant"), 5, "{codes:?}");
}

#[test]
fn nullary_variants_are_never_called() {
    let source =
        include_str!("fixtures/embedded/programs/check/nullary_variants_are_never_called-01.wzi");
    let messages = checked_messages(source);
    assert_eq!(
        messages
            .iter()
            .filter(|message| message.contains("without `()`"))
            .count(),
        4,
        "{messages:?}"
    );
    assert_code(source, "type-mismatch");
}

#[test]
fn struct_variant_collisions_follow_written_shape_and_expected_type() {
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/struct_variant_collisions_follow_written_shape_and_expected_type-01.wzi"
    ));
    assert_code(
        include_str!(
            "fixtures/embedded/programs/check/struct_variant_collisions_follow_written_shape_and_expected_type-02.wzi"
        ),
        "ambiguous-variant",
    );
}

#[test]
fn same_scope_shadowing_rejected() {
    assert_code(
        include_str!("fixtures/embedded/programs/check/same_scope_shadowing_rejected-01.wzi"),
        "duplicate-binding",
    );
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/same_scope_shadowing_rejected-02.wzi"
    ));
}

#[test]
fn int_float_never_mix() {
    assert_code(
        include_str!("fixtures/embedded/programs/check/int_float_never_mix-01.wzi"),
        "type-mismatch",
    );
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/int_float_never_mix-02.wzi"
    ));
}

#[test]
fn strings_do_not_concatenate_with_plus() {
    assert_code(
        include_str!(
            "fixtures/embedded/programs/check/strings_do_not_concatenate_with_plus-01.wzi"
        ),
        "no-string-plus",
    );
}

#[test]
fn conditions_must_be_bool() {
    assert_code(
        include_str!("fixtures/embedded/programs/check/conditions_must_be_bool-01.wzi"),
        "type-mismatch",
    );
    assert_code(
        include_str!("fixtures/embedded/programs/check/conditions_must_be_bool-02.wzi"),
        "type-mismatch",
    );
}

#[test]
fn fn_values_are_not_comparable() {
    assert_code(
        include_str!("fixtures/embedded/programs/check/fn_values_are_not_comparable-01.wzi"),
        "missing-bound",
    );
}

#[test]
fn or_else_needs_option() {
    assert_code(
        include_str!("fixtures/embedded/programs/check/or_else_needs_option-01.wzi"),
        "type-mismatch",
    );
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/or_else_needs_option-02.wzi"
    ));
}

#[test]
fn unused_results_are_errors() {
    assert_code(
        include_str!("fixtures/embedded/programs/check/unused_results_are_errors-01.wzi"),
        "unused-result",
    );
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/unused_results_are_errors-02.wzi"
    ));
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/unused_results_are_errors-03.wzi"
    ));
}

#[test]
fn a_break_outside_a_loop_is_refused() {
    assert_code(
        include_str!("fixtures/embedded/programs/check/a_break_outside_a_loop_is_refused-01.wzi"),
        "outside-loop",
    );
}

#[test]
fn if_as_value_needs_else() {
    assert_code(
        include_str!("fixtures/embedded/programs/check/if_as_value_needs_else-01.wzi"),
        "type-mismatch",
    );
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/if_as_value_needs_else-02.wzi"
    ));
}

#[test]
fn an_unknown_label_is_refused() {
    assert_code(
        include_str!("fixtures/embedded/programs/check/an_unknown_label_is_refused-01.wzi"),
        "unknown-label",
    );
}

#[test]
fn defaults_cover_missing_args() {
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/defaults_cover_missing_args-01.wzi"
    ));
    assert_code(
        include_str!("fixtures/embedded/programs/check/defaults_cover_missing_args-02.wzi"),
        "missing-arg",
    );
}

#[test]
fn default_must_be_const() {
    assert_code(
        include_str!("fixtures/embedded/programs/check/default_must_be_const-01.wzi"),
        "const-expr",
    );
}

/// A default is evaluated where the caller stands, so nothing inside the function is in scope.
#[test]
fn a_default_cannot_read_a_parameter() {
    for source in [
        include_str!("fixtures/embedded/programs/check/a_default_cannot_read_a_parameter-01.wzi"),
        include_str!("fixtures/embedded/programs/check/a_default_cannot_read_a_parameter-02.wzi"),
        include_str!("fixtures/embedded/programs/check/a_default_cannot_read_a_parameter-03.wzi"),
    ] {
        assert_code(source, "const-expr");
    }
    assert!(
        checked_messages(include_str!(
            "fixtures/embedded/programs/check/a_default_cannot_read_a_parameter-04.wzi"
        ))
        .is_empty()
    );
}

#[test]
fn inout_requires_ref_at_call() {
    let program =
        include_str!("fixtures/embedded/programs/check/inout_requires_ref_at_call-01.wzi");
    assert_code(
        &format!("{program}fn f() {{\n    var n = 0\n    bump(n)\n}}\n"),
        "inout-needs-ref",
    );
    assert_code(
        &format!("{program}fn f() {{\n    let n = 0\n    bump(&n)\n}}\n"),
        "immutable",
    );
    assert_clean(&format!(
        "{program}fn f() {{\n    var n = 0\n    bump(&n)\n    let _ = n\n}}\n"
    ));
}

#[test]
fn ref_on_plain_param_rejected() {
    assert_code(
        include_str!("fixtures/embedded/programs/check/ref_on_plain_param_rejected-01.wzi"),
        "ref-not-inout",
    );
}

#[test]
fn overlapping_inout_arguments_are_refused() {
    let sw = include_str!(
        "fixtures/embedded/programs/check/overlapping_inout_arguments_are_refused-01.wzi"
    );
    assert_code(
        &format!("{sw}fn f() {{\n    var x = 1\n    swap2(&x, &x)\n}}\n"),
        "exclusivity",
    );
    assert_clean(&format!(
        include_str!(
            "fixtures/embedded/templates/check/overlapping_inout_arguments_are_refused-02.wzi"
        ),
        sw = sw
    ));
    assert_code(
        &format!("{sw}fn f() {{\n    var xs = [1, 2]\n    swap2(&xs[0], &xs[1])\n}}\n"),
        "exclusivity",
    );
}

#[test]
fn a_closure_is_an_access_to_what_it_captures() {
    // spec/05: a non-escaping closure captures a `var` by reference, reaching held storage.
    for source in [
        include_str!(
            "fixtures/embedded/programs/check/a_closure_is_an_access_to_what_it_captures-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/a_closure_is_an_access_to_what_it_captures-02.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/a_closure_is_an_access_to_what_it_captures-03.wzi"
        ),
    ] {
        assert_code(source, "exclusivity");
    }

    assert_clean(include_str!(
        "fixtures/embedded/programs/check/a_closure_is_an_access_to_what_it_captures-04.wzi"
    ));
}

/// core.md §4: the walk that finds what a closure argument reads is total over the term syntax.
#[test]
fn a_subscript_inside_a_path_is_an_access_too() {
    let take = include_str!(
        "fixtures/embedded/programs/check/a_subscript_inside_a_path_is_an_access_too-01.wzi"
    );
    for read in ["ys[xs.len() - 3].a", "ys[0].a + xs.len()", "ys[xs.len()].a"] {
        assert_code(
            &format!(
                "{take}fn g() {{
    var xs = [1, 2, 3]
    let ys = [S(a: 7)]
    take(&xs, fn() {{ {read} }})
}}
"
            ),
            "exclusivity",
        );
    }
    assert_clean(&format!(
        "{take}fn g() {{
    var xs = [1, 2, 3]
    let ys = [S(a: 7)]
    let i = 0
    take(&xs, fn() {{ ys[i].a }})
}}
"
    ));
}

#[test]
fn exclusivity_is_about_storage_not_about_names() {
    // spec 02: a disjoint field is not overlapping storage.
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/exclusivity_is_about_storage_not_about_names-01.wzi"
    ));
    // A place's own path is evaluated before the call takes anything.
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/exclusivity_is_about_storage_not_about_names-02.wzi"
    ));
    // A receiver taken by value is not storage the call holds.
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/exclusivity_is_about_storage_not_about_names-03.wzi"
    ));
}

/// [ADR-0136] item 1: the callee and ordinary arguments evaluate before any `inout` access begins.
#[test]
fn arguments_evaluate_before_exclusive_access_begins() {
    for source in [
        include_str!(
            "fixtures/embedded/programs/check/arguments_evaluate_before_exclusive_access_begins-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/arguments_evaluate_before_exclusive_access_begins-02.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/arguments_evaluate_before_exclusive_access_begins-03.wzi"
        ),
    ] {
        assert_clean(source);
    }
    assert_code(
        include_str!(
            "fixtures/embedded/programs/check/arguments_evaluate_before_exclusive_access_begins-04.wzi"
        ),
        "exclusivity",
    );
    for source in [
        include_str!(
            "fixtures/embedded/programs/check/arguments_evaluate_before_exclusive_access_begins-05.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/arguments_evaluate_before_exclusive_access_begins-06.wzi"
        ),
    ] {
        assert_eq!(checked_codes(source), ["use-after-move"]);
    }
}

#[test]
fn exclusive_projections_stay_held_through_two_phase_calls() {
    let held_by_loop = "`xs` is held for mutating iteration, so its collection cannot be accessed inside the loop body";
    for (source, message) in [
        (
            include_str!(
                "fixtures/embedded/programs/check/arguments_evaluate_before_exclusive_access_begins-07.wzi"
            ),
            held_by_loop,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/arguments_evaluate_before_exclusive_access_begins-08.wzi"
            ),
            held_by_loop,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/arguments_evaluate_before_exclusive_access_begins-09.wzi"
            ),
            "`xs` is passed inout in this call, so a closure in its arguments cannot access it",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/arguments_evaluate_before_exclusive_access_begins-10.wzi"
            ),
            "`p` is passed inout in this call, so a closure in its arguments cannot access it",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/arguments_evaluate_before_exclusive_access_begins-11.wzi"
            ),
            "`xs` is passed inout twice with overlapping paths: two inout paths must be statically disjoint fields",
        ),
    ] {
        assert_eq!(checked_codes(source), ["exclusivity"], "{source}");
        assert_eq!(checked_messages(source), [message], "{source}");
    }
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/arguments_evaluate_before_exclusive_access_begins-12.wzi"
    ));
}

#[test]
fn struct_construction_needs_all_labels() {
    let s = include_str!(
        "fixtures/embedded/programs/check/struct_construction_needs_all_labels-01.wzi"
    );
    assert_code(
        &format!("{s}fn f() {{\n    let _ = User(1, \"a\")\n}}\n"),
        "labels-required",
    );
    assert_code(
        &format!("{s}fn f() {{\n    let _ = User(id: 1)\n}}\n"),
        "missing-fields",
    );
    assert_code(
        &format!("{s}fn f() {{\n    let _ = User(id: 1, name: \"a\", age: 3)\n}}\n"),
        "unknown-field",
    );
    assert_clean(&format!(
        "{s}fn f() {{\n    let _ = User(id: 1, name: \"a\")\n}}\n"
    ));
}

/// [ADR-0136] item 4: shorthand and terminal `..` included.
#[test]
fn a_labeled_variant_takes_the_struct_rules() {
    for source in [
        include_str!(
            "fixtures/embedded/programs/check/a_labeled_variant_takes_the_struct_rules-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/a_labeled_variant_takes_the_struct_rules-02.wzi"
        ),
    ] {
        assert_clean(source);
    }
    for (source, code) in [
        (
            include_str!(
                "fixtures/embedded/programs/check/a_labeled_variant_takes_the_struct_rules-03.wzi"
            ),
            "labels-required",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/a_labeled_variant_takes_the_struct_rules-04.wzi"
            ),
            "missing-fields",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/a_labeled_variant_takes_the_struct_rules-05.wzi"
            ),
            "unknown-field",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/a_labeled_variant_takes_the_struct_rules-06.wzi"
            ),
            "duplicate-arg",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/a_labeled_variant_takes_the_struct_rules-07.wzi"
            ),
            "unexpected-label",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/a_labeled_variant_takes_the_struct_rules-08.wzi"
            ),
            "missing-fields",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/a_labeled_variant_takes_the_struct_rules-09.wzi"
            ),
            "unknown-field",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/a_labeled_variant_takes_the_struct_rules-10.wzi"
            ),
            "label-in-variant",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/a_labeled_variant_takes_the_struct_rules-11.wzi"
            ),
            "non-exhaustive",
        ),
    ] {
        assert_code(source, code);
    }
    for (source, code) in [
        (
            include_str!(
                "fixtures/embedded/programs/check/a_labeled_variant_takes_the_struct_rules-12.wzi"
            ),
            "mixed-payload-labels",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/a_labeled_variant_takes_the_struct_rules-13.wzi"
            ),
            "duplicate-field",
        ),
    ] {
        let lowered = wizc::lower::lower(source).unwrap();
        let mut codes: Vec<String> = lowered
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code.to_string())
            .collect();
        let checked =
            wizc::check::check_program(&[("main".to_string(), &lowered.module)], 0).unwrap();
        codes.extend(table_codes(&checked));
        assert_eq!(codes, [code], "{source}");
    }
}

/// The base moves whole, so a linear field it still holds cannot be replaced ([ADR-0156]).
#[test]
fn a_struct_update_starts_with_its_base() {
    for source in [
        include_str!(
            "fixtures/embedded/programs/check/a_struct_update_starts_with_its_base-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/a_struct_update_starts_with_its_base-02.wzi"
        ),
    ] {
        assert_clean(source);
    }
    for (source, code) in [
        (
            include_str!(
                "fixtures/embedded/programs/check/a_struct_update_starts_with_its_base-03.wzi"
            ),
            "unknown-field",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/a_struct_update_starts_with_its_base-04.wzi"
            ),
            "duplicate-arg",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/a_struct_update_starts_with_its_base-05.wzi"
            ),
            "labels-required",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/a_struct_update_starts_with_its_base-06.wzi"
            ),
            "type-mismatch",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/a_struct_update_starts_with_its_base-07.wzi"
            ),
            "type-mismatch",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/a_struct_update_starts_with_its_base-08.wzi"
            ),
            "update-target",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/a_struct_update_starts_with_its_base-09.wzi"
            ),
            "update-target",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/a_struct_update_starts_with_its_base-10.wzi"
            ),
            "update-target",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/a_struct_update_starts_with_its_base-11.wzi"
            ),
            "resource-overwritten",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/a_struct_update_starts_with_its_base-12.wzi"
            ),
            "use-after-move",
        ),
    ] {
        assert_eq!(checked_codes(source), [code], "{source}");
    }
    let lowered = wizc::lower::lower(include_str!(
        "fixtures/embedded/programs/check/a_struct_update_starts_with_its_base-13.wzi"
    ))
    .unwrap();
    let codes: Vec<_> = lowered
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code)
        .collect();
    assert_eq!(codes, ["update-base"]);
    let checked = wizc::check::check_program(&[("main".to_string(), &lowered.module)], 0).unwrap();
    assert!(
        checked
            .module_tables()
            .iter()
            .all(|tables| tables.diagnostics.is_empty())
    );
}

/// Restoring the field by assignment first makes the base whole again (`vm.rs` runs that twin).
#[test]
fn a_partially_moved_base_cannot_be_updated() {
    let moved = "this part of the value was already moved";
    let replaced = "this update would replace a linear field of its base, which is still live";
    let source = include_str!(
        "fixtures/embedded/programs/check/a_partially_moved_base_cannot_be_updated-01.wzi"
    );
    assert_eq!(
        checked_codes(source),
        ["use-after-move", "resource-overwritten"]
    );
    assert_eq!(checked_messages(source), [moved, replaced]);
    let source = include_str!(
        "fixtures/embedded/programs/check/a_partially_moved_base_cannot_be_updated-02.wzi"
    );
    assert_eq!(checked_codes(source), ["use-after-move"]);
    assert_eq!(checked_messages(source), [moved]);
    assert_clean(include_str!(
        "fixtures/embedded/programs/vm/struct_updates_agree-04.wzi"
    ));
}

/// Struct fields have no defaults, so every label in an update names a replacement.
#[test]
fn struct_update_names_resolve_to_the_struct_fields() {
    for (source, code, message) in [
        (
            include_str!(
                "fixtures/embedded/programs/check/a_struct_update_starts_with_its_base-03.wzi"
            ),
            "unknown-field",
            "`Point` has no field `z`",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/a_struct_update_starts_with_its_base-04.wzi"
            ),
            "duplicate-arg",
            "field `x` is given twice",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/a_struct_update_starts_with_its_base-14.wzi"
            ),
            "duplicate-arg",
            "field `x` is given twice",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/a_struct_update_starts_with_its_base-15.wzi"
            ),
            "labels-required",
            "`Point` construction labels every field: `Point(field: value)`",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/a_struct_update_starts_with_its_base-16.wzi"
            ),
            "unknown-field",
            "`User` has no field `user_name`",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/a_struct_update_starts_with_its_base-17.wzi"
            ),
            "type-mismatch",
            "this expression has type Shape, but Point is required here",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/check/a_struct_update_starts_with_its_base-18.wzi"
            ),
            "update-target",
            "`..base` updates a struct: write `Type(..base, field: value)` with a struct type",
        ),
    ] {
        assert_eq!(checked_codes(source), [code], "{source}");
        assert_eq!(checked_messages(source), [message], "{source}");
    }
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/a_struct_update_starts_with_its_base-19.wzi"
    ));
}

#[test]
fn ctor_is_a_function_value() {
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/ctor_is_a_function_value-01.wzi"
    ));
}

#[test]
fn generics_infer() {
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/generics_infer-01.wzi"
    ));
}

#[test]
fn explicit_type_arguments_apply_to_every_direct_generic_callable() {
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/explicit_type_arguments_apply_to_every_direct_generic_callable-01.wzi"
    ));
}

#[test]
fn explicit_type_arguments_are_complete_and_direct() {
    let source = include_str!(
        "fixtures/embedded/programs/check/explicit_type_arguments_are_complete_and_direct-01.wzi"
    );
    for code in [
        "type-arity",
        "type-application-value",
        "missing-bound",
        "unknown-type",
    ] {
        assert_code(source, code);
    }
}

#[test]
fn stored_callables_have_only_their_structural_interface() {
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/stored_callables_have_only_their_structural_interface-01.wzi"
    ));
    let diagnostics = include_str!(
        "fixtures/embedded/programs/check/stored_callables_have_only_their_structural_interface-02.wzi"
    );
    assert_code(diagnostics, "unexpected-label");
    assert_code(diagnostics, "arity");
}

#[test]
fn exhaustiveness_uses_what_the_arms_settled() {
    for source in [
        include_str!(
            "fixtures/embedded/programs/check/exhaustiveness_uses_what_the_arms_settled-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/exhaustiveness_uses_what_the_arms_settled-02.wzi"
        ),
    ] {
        assert_eq!(checked_codes(source), ["non-exhaustive"]);
    }
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/exhaustiveness_uses_what_the_arms_settled-03.wzi"
    ));
}

#[test]
fn a_constructor_argument_takes_no_ref() {
    assert_eq!(
        checked_codes(include_str!(
            "fixtures/embedded/programs/check/a_constructor_argument_takes_no_ref-01.wzi"
        )),
        ["ref-not-inout"; 3]
    );
}

#[test]
fn assigning_to_a_marked_import_reports_nothing_further() {
    let codes = checked_codes(include_str!(
        "fixtures/embedded/programs/check/assigning_to_a_marked_import_reports_nothing_further-01.wzi"
    ));
    assert_eq!(codes, ["unknown-module"]);
}

#[test]
fn a_format_spec_asks_nothing_of_an_unreached_value() {
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/a_format_spec_asks_nothing_of_an_unreached_value-01.wzi"
    ));
}

#[test]
fn a_struct_sharing_a_variant_name_keeps_the_expected_type() {
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/a_struct_sharing_a_variant_name_keeps_the_expected_type-01.wzi"
    ));
}

#[test]
fn a_failed_pattern_keeps_its_names() {
    assert_eq!(
        checked_codes(include_str!(
            "fixtures/embedded/programs/check/a_failed_pattern_keeps_its_names-01.wzi"
        )),
        [
            "unknown-variant",
            "unknown-variant",
            "unknown-variant",
            "unknown-field",
            "duplicate-field",
            "duplicate-field",
            "struct-pattern-field",
            "pattern-type",
            "pattern-arity",
        ]
    );
}

#[test]
fn a_diagnostic_names_a_type_parameter_as_written() {
    let messages = checked_messages(include_str!(
        "fixtures/embedded/programs/check/a_diagnostic_names_a_type_parameter_as_written-01.wzi"
    ));
    assert!(!messages.is_empty());
    for message in messages {
        assert!(message.contains("Beta"), "{message}");
    }
}

#[test]
fn a_parameter_pattern_checks_what_it_retained() {
    let messages = checked_messages(include_str!(
        "fixtures/embedded/programs/check/a_parameter_pattern_checks_what_it_retained-01.wzi"
    ));
    for name in ["missing_a", "missing_b"] {
        assert!(
            messages.contains(&format!("cannot find `{name}`")),
            "{messages:?}"
        );
    }
}

#[test]
fn a_rejected_variant_call_owes_no_inference() {
    assert_eq!(
        checked_codes(include_str!(
            "fixtures/embedded/programs/check/a_rejected_variant_call_owes_no_inference-01.wzi"
        )),
        ["unknown-variant"; 2]
    );
}

#[test]
fn a_rejected_tuple_pattern_owes_no_coverage() {
    assert_eq!(
        checked_codes(include_str!(
            "fixtures/embedded/programs/check/a_rejected_tuple_pattern_owes_no_coverage-01.wzi"
        )),
        ["pattern-type"]
    );
}

#[test]
fn an_unreached_tuple_element_matches_any_pattern() {
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/an_unreached_tuple_element_matches_any_pattern-01.wzi"
    ));
}

#[test]
fn non_exhaustive_match_rejected() {
    assert_code(
        include_str!("fixtures/embedded/programs/check/non_exhaustive_match_rejected-01.wzi"),
        "non-exhaustive",
    );
    assert_code(
        include_str!("fixtures/embedded/programs/check/non_exhaustive_match_rejected-02.wzi"),
        "non-exhaustive",
    );
    assert_code(
        include_str!("fixtures/embedded/programs/check/non_exhaustive_match_rejected-03.wzi"),
        "non-exhaustive",
    );
}

#[test]
fn guards_do_not_count_for_exhaustiveness() {
    assert_code(
        include_str!(
            "fixtures/embedded/programs/check/guards_do_not_count_for_exhaustiveness-01.wzi"
        ),
        "non-exhaustive",
    );
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/guards_do_not_count_for_exhaustiveness-02.wzi"
    ));
}

#[test]
fn a_match_over_an_empty_enum_takes_an_arm_like_any_other() {
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/a_match_over_an_empty_enum_takes_an_arm_like_any_other-01.wzi"
    ));
    let codes = checked_codes(include_str!(
        "fixtures/embedded/programs/check/a_match_over_an_empty_enum_takes_an_arm_like_any_other-02.wzi"
    ));
    assert_eq!(code_count(&codes, "unreachable-arm"), 2, "{codes:?}");
    assert_code(
        include_str!(
            "fixtures/embedded/programs/check/a_match_over_an_empty_enum_takes_an_arm_like_any_other-03.wzi"
        ),
        "non-exhaustive",
    );
    assert_code(
        include_str!(
            "fixtures/embedded/programs/check/a_match_over_an_empty_enum_takes_an_arm_like_any_other-04.wzi"
        ),
        "empty-match",
    );
}

#[test]
fn an_unreachable_match_arm_is_refused() {
    assert_code(
        include_str!("fixtures/embedded/programs/check/an_unreachable_match_arm_is_refused-01.wzi"),
        "unreachable-arm",
    );
    assert_code(
        include_str!("fixtures/embedded/programs/check/an_unreachable_match_arm_is_refused-02.wzi"),
        "unreachable-arm",
    );
}

#[test]
fn or_patterns_bind_consistently() {
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/or_patterns_bind_consistently-01.wzi"
    ));
    assert_code(
        include_str!("fixtures/embedded/programs/check/or_patterns_bind_consistently-02.wzi"),
        "or-pattern-bindings",
    );
}

#[test]
fn struct_patterns_check_fields() {
    let s = include_str!("fixtures/embedded/programs/check/struct_patterns_check_fields-01.wzi");
    assert_clean(&format!(
        "{s}fn f(u: User) -> Int {{\n    match u {{\n        User(name, age, ..) => name.chars().len() + age\n    }}\n}}\n"
    ));
    assert_code(
        &format!(
            "{s}fn f(u: User) -> Int {{\n    match u {{\n        User(id, name) => id\n    }}\n}}\n"
        ),
        "missing-fields",
    );
}

#[test]
fn try_needs_result_return() {
    assert_code(
        include_str!("fixtures/embedded/programs/check/try_needs_result_return-01.wzi"),
        "try-needs-result",
    );
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/try_needs_result_return-02.wzi"
    ));
}

#[test]
fn try_operand_must_be_result() {
    assert_code(
        include_str!("fixtures/embedded/programs/check/try_operand_must_be_result-01.wzi"),
        "try-operand",
    );
}

/// `try` binds at the unary level ([ADR-0043]), so its operand never reaches past an operator.
#[test]
fn try_takes_one_operand_not_the_line() {
    const PARSE: &str =
        include_str!("fixtures/embedded/programs/check/try_takes_one_operand_not_the_line-01.wzi");
    for body in [
        "    Ok(try parse(a) + try parse(b))\n",
        "    Ok(1 + try parse(a) + 2)\n",
        "    Ok(try parse(a) * 2)\n",
        "    Ok(try parse(a) + 1)\n",
    ] {
        let source =
            format!("{PARSE}fn f(a: String, b: String) -> Result<Int, ParseError> {{\n{body}}}\n");
        assert_clean(&source);
    }
}

/// A chain is postfix, so it still binds tighter than `try`.
#[test]
fn try_still_covers_a_whole_chain() {
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/try_still_covers_a_whole_chain-01.wzi"
    ));
}

#[test]
fn a_try_with_nothing_after_it_is_ordinary() {
    const PARSE: &str = include_str!(
        "fixtures/embedded/programs/check/a_try_with_nothing_after_it_is_ordinary-01.wzi"
    );
    for body in [
        "    Ok((try parse(a)) + (try parse(b)))\n",
        "    Ok(1 + (try parse(a)))\n",
        include_str!(
            "fixtures/embedded/templates/check/a_try_with_nothing_after_it_is_ordinary-02.wzi"
        ),
    ] {
        let source =
            format!("{PARSE}fn f(a: String, b: String) -> Result<Int, ParseError> {{\n{body}}}\n");
        assert_clean(&source);
    }
}

#[test]
fn ufcs_dot_and_free_form_agree() {
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/ufcs_dot_and_free_form_agree-01.wzi"
    ));
}

#[test]
fn a_local_ufcs_function_shadows_a_builtin() {
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/a_local_ufcs_function_shadows_a_builtin-01.wzi"
    ));
}

#[test]
fn inout_first_param_dot_callable() {
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/inout_first_param_dot_callable-01.wzi"
    ));
    assert_code(
        include_str!("fixtures/embedded/programs/check/inout_first_param_dot_callable-02.wzi"),
        "immutable",
    );
}

#[test]
fn an_optional_chain_flattens_its_options() {
    let s = include_str!(
        "fixtures/embedded/programs/check/an_optional_chain_flattens_its_options-01.wzi"
    );
    assert_clean(&format!(
        "{s}fn f(u: Option<User>) -> String {{\n    u?.nickname ?? \"anon\"\n}}\n"
    ));
    assert_clean(&format!(
        "{s}fn f(u: Option<User>) -> Int {{\n    u?.name?.chars()?.len() ?? 0\n}}\n"
    ));
    assert_code(
        include_str!(
            "fixtures/embedded/programs/check/an_optional_chain_flattens_its_options-02.wzi"
        ),
        "type-mismatch",
    );
}

#[test]
fn closure_params_infer_from_context() {
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/closure_params_infer_from_context-01.wzi"
    ));
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/closure_params_infer_from_context-02.wzi"
    ));
}

#[test]
fn nonescaping_closures_may_mutate_captures() {
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/nonescaping_closures_may_mutate_captures-01.wzi"
    ));
}

#[test]
fn escaping_closures_cannot_mutate_captures() {
    // spec/05 names this error.
    assert_code(
        include_str!(
            "fixtures/embedded/programs/check/escaping_closures_cannot_mutate_captures-01.wzi"
        ),
        "escaping-capture",
    );
    // A struct field is a store, so the closure outlives the frame.
    assert_code(
        include_str!(
            "fixtures/embedded/programs/check/escaping_closures_cannot_mutate_captures-02.wzi"
        ),
        "escaping-capture",
    );
    assert_code(
        include_str!(
            "fixtures/embedded/programs/check/escaping_closures_cannot_mutate_captures-03.wzi"
        ),
        "escaping-capture",
    );
}

#[test]
fn a_callback_captured_by_a_returned_closure_is_escaping() {
    let source = include_str!(
        "fixtures/embedded/programs/check/a_callback_captured_by_a_returned_closure_is_escaping-01.wzi"
    );
    let lowered = wizc::lower::lower(source).unwrap();
    let checked = wizc::check::check_program(&[("main".to_string(), &lowered.module)], 0).unwrap();
    let retain = checked
        .world()
        .fns
        .iter()
        .find(|function| function.name == "retain")
        .expect("retain");
    assert!(!retain.params[0].nonescaping);
}

/// spec/05: a closure parameter is non-escaping unless the function stores or returns it.
#[test]
fn a_closure_escapes_exactly_when_the_callee_can_keep_it() {
    // Only ever called, so it cannot outlive the call.
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/a_closure_escapes_exactly_when_the_callee_can_keep_it-01.wzi"
    ));
    assert_code(
        include_str!(
            "fixtures/embedded/programs/check/a_closure_escapes_exactly_when_the_callee_can_keep_it-02.wzi"
        ),
        "escaping-capture",
    );
    assert_code(
        include_str!(
            "fixtures/embedded/programs/check/a_closure_escapes_exactly_when_the_callee_can_keep_it-03.wzi"
        ),
        "escaping-capture",
    );
    // A generic parameter is a store to this pass: `T` comes back out.
    assert_code(
        include_str!(
            "fixtures/embedded/programs/check/a_closure_escapes_exactly_when_the_callee_can_keep_it-04.wzi"
        ),
        "escaping-capture",
    );
}

/// spec/05, the rank-1 boundary: returned or kept, itself or through a local, a parameter escapes.
#[test]
fn fn_params_do_not_escape() {
    for fixture in [
        include_str!("fixtures/embedded/programs/check/fn_params_do_not_escape-01.wzi"),
        include_str!("fixtures/embedded/programs/check/fn_params_do_not_escape-05.wzi"),
    ] {
        assert_eq!(checked_codes(fixture), ["escaping-effectful-fn"]);
    }
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/fn_params_do_not_escape-02.wzi"
    ));
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/fn_params_do_not_escape-03.wzi"
    ));
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/fn_params_do_not_escape-04.wzi"
    ));
}

#[test]
fn a_map_key_type_is_restricted() {
    assert_code(
        include_str!("fixtures/embedded/programs/check/a_map_key_type_is_restricted-01.wzi"),
        "map-key-type",
    );
}

#[test]
fn set_elements_must_hash() {
    let source = include_str!("fixtures/embedded/programs/check/set_elements_must_hash-01.wzi");
    let codes = checked_codes(source);
    assert_eq!(
        code_count(&codes, "set-element-type"),
        2,
        "one diagnostic per invalid Set type: {codes:?}"
    );
}

#[test]
fn empty_literals_need_context() {
    assert_code(
        include_str!("fixtures/embedded/programs/check/empty_literals_need_context-01.wzi"),
        "cannot-infer",
    );
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/empty_literals_need_context-02.wzi"
    ));
}

#[test]
fn strings_not_position_indexable() {
    assert_code(
        include_str!("fixtures/embedded/programs/check/strings_not_position_indexable-01.wzi"),
        "no-string-index",
    );
}

#[test]
fn string_positions_require_explicit_units() {
    let old_positions = include_str!(
        "fixtures/embedded/programs/check/string_positions_require_explicit_units-01.wzi"
    );
    let codes = checked_codes(old_positions);
    assert_eq!(codes, vec!["no-string-slice", "no-string-slice"]);
    let messages = checked_messages(old_positions);
    let slice_message = "a bracket does not say whether its unit is code points or bytes: use `text.slice(range)` or `text.byte_slice(range)`";
    assert_eq!(messages, vec![slice_message, slice_message]);
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/string_positions_require_explicit_units-03.wzi"
    ));
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/string_positions_require_explicit_units-02.wzi"
    ));
}

#[test]
fn string_positions_are_not_assignable() {
    let source =
        include_str!("fixtures/embedded/programs/check/string_positions_are_not_assignable-01.wzi");
    assert_eq!(
        checked_codes(source),
        vec!["no-string-position-write", "no-string-position-write"]
    );
    for message in checked_messages(source) {
        assert!(
            message.contains("assign the whole variable"),
            "wrong write guidance: {message}"
        );
        assert!(
            !message.contains("slice(range)"),
            "false write fix: {message}"
        );
    }
}

#[test]
fn a_constant_cycle_is_refused() {
    assert_code(
        include_str!("fixtures/embedded/programs/check/a_constant_cycle_is_refused-01.wzi"),
        "const-cycle",
    );
}

#[test]
fn const_must_be_compile_time() {
    assert_code(
        include_str!("fixtures/embedded/programs/check/const_must_be_compile_time-01.wzi"),
        "const-expr",
    );
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/const_must_be_compile_time-02.wzi"
    ));
}

#[test]
fn standard_library_imports_resolve_by_name() {
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/standard_library_imports_resolve_by_name-01.wzi"
    ));
    assert_code(
        include_str!(
            "fixtures/embedded/programs/check/standard_library_imports_resolve_by_name-02.wzi"
        ),
        "unknown-module",
    );
}

#[test]
fn project_modules_respect_pub() {
    let geometry =
        include_str!("fixtures/embedded/programs/check/project_modules_respect_pub-01.wzi");
    let main = include_str!("fixtures/embedded/programs/check/project_modules_respect_pub-02.wzi");
    let check = |main_src: &str| -> Vec<String> {
        let build = |src: &str| wizc::lower::lower(src).unwrap();
        let geo_module = build(geometry);
        let main_module = build(main_src);
        let checked = wizc::check::check_program(
            &[
                ("geometry".to_string(), &geo_module.module),
                ("main".to_string(), &main_module.module),
            ],
            1,
        )
        .unwrap();
        table_codes(&checked)
    };
    assert_eq!(check(main), Vec::<String>::new());
    let private =
        include_str!("fixtures/embedded/programs/check/project_modules_respect_pub-03.wzi");
    assert!(check(private).contains(&"private-item".to_string()));
}

#[test]
fn opaque_types_are_transparent_only_to_their_defining_module() {
    let vault = include_str!(
        "fixtures/embedded/programs/check/opaque_types_are_transparent_only_to_their_defining_module-01.wzi"
    );
    let check = |main: &str| {
        let build = |name: &str, source: &str| {
            let lexed = syntax::lex(source).unwrap();
            assert!(
                lexed.diagnostics.is_empty(),
                "{name}: {:?}",
                lexed.diagnostics
            );
            let parsed = syntax::parse(source).unwrap();
            assert!(
                parsed.diagnostics.is_empty(),
                "{name}: {:?}",
                parsed.diagnostics
            );
            let lowered = wizc::lower::lower(source).unwrap();
            assert!(
                lowered.diagnostics.is_empty(),
                "{name}: {:?}",
                lowered.diagnostics
            );
            lowered
        };
        let vault_module = build("vault", vault);
        let main_module = build("main", main);
        let checked = wizc::check::check_program(
            &[
                ("vault".to_string(), &vault_module.module),
                ("main".to_string(), &main_module.module),
            ],
            1,
        )
        .unwrap();
        checked
            .module_tables()
            .iter()
            .flat_map(|table| &table.diagnostics)
            .map(|diagnostic| (diagnostic.code.to_string(), diagnostic.message.clone()))
            .collect::<Vec<_>>()
    };

    let clean = include_str!(
        "fixtures/embedded/programs/check/opaque_types_are_transparent_only_to_their_defining_module-02.wzi"
    );
    assert!(check(clean).is_empty(), "{:?}", check(clean));

    let value_access = check(include_str!(
        "fixtures/embedded/programs/check/opaque_types_are_transparent_only_to_their_defining_module-03.wzi"
    ));
    assert!(
        value_access
            .iter()
            .filter(|(code, _)| code == "sealed-representation")
            .count()
            >= 2,
        "{value_access:?}"
    );
    for code in ["missing-bound", "not-displayable", "map-key-type"] {
        assert!(
            value_access.iter().any(|(found, _)| found == code),
            "{code}: {value_access:?}"
        );
    }
    assert!(
        value_access.iter().any(|(code, message)| {
            code == "sealed-representation" && message.contains("`vault.token`")
        }),
        "{value_access:?}"
    );

    for source in [
        include_str!(
            "fixtures/embedded/programs/check/opaque_types_are_transparent_only_to_their_defining_module-04.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/opaque_types_are_transparent_only_to_their_defining_module-05.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/opaque_types_are_transparent_only_to_their_defining_module-06.wzi"
        ),
    ] {
        let found = check(source);
        assert!(
            found
                .iter()
                .any(|(code, _)| code == "sealed-representation"),
            "{found:?}"
        );
    }

    let resource = check(include_str!(
        "fixtures/embedded/programs/check/opaque_types_are_transparent_only_to_their_defining_module-07.wzi"
    ));
    assert!(
        resource.iter().any(|(code, _)| code == "missing-bound"),
        "{resource:?}"
    );

    let formatted = wizc::fmt::format(vault).expect("opaque declarations format");
    assert!(formatted.contains("pub opaque struct Token"), "{formatted}");
    assert!(
        formatted.contains("pub opaque enum Decision"),
        "{formatted}"
    );
    assert!(
        formatted.contains("pub opaque resource Permit"),
        "{formatted}"
    );
}

#[test]
fn an_opaque_field_is_sealed_as_a_place() {
    let vault = include_str!(
        "fixtures/embedded/programs/check/an_opaque_field_is_sealed_as_a_place-01.wzi"
    );
    let main = include_str!(
        "fixtures/embedded/programs/check/an_opaque_field_is_sealed_as_a_place-02.wzi"
    );
    assert_eq!(
        imported_module_codes(("vault", vault), main),
        ["sealed-representation"; 3]
    );
}

#[test]
fn an_overloaded_module_function_is_not_a_value() {
    let shapes = include_str!(
        "fixtures/embedded/programs/check/an_overloaded_module_function_is_not_a_value-01.wzi"
    );
    let main = include_str!(
        "fixtures/embedded/programs/check/an_overloaded_module_function_is_not_a_value-02.wzi"
    );
    assert_eq!(
        imported_module_codes(("shapes", shapes), main),
        ["ambiguous-name"]
    );
}

#[test]
fn a_module_overload_walks_its_first_argument_once() {
    let shapes = include_str!(
        "fixtures/embedded/programs/check/a_module_overload_walks_its_first_argument_once-01.wzi"
    );
    let main = include_str!(
        "fixtures/embedded/programs/check/a_module_overload_walks_its_first_argument_once-02.wzi"
    );
    assert_eq!(
        imported_module_codes(("shapes", shapes), main),
        ["type-mismatch"]
    );
}

#[test]
fn a_binder_is_refutable_only_where_it_selects_a_variant() {
    let geometry = include_str!(
        "fixtures/embedded/programs/check/a_binder_is_refutable_only_where_it_selects_a_variant-01.wzi"
    );
    let imported_struct = include_str!(
        "fixtures/embedded/programs/check/a_binder_is_refutable_only_where_it_selects_a_variant-02.wzi"
    );
    assert_eq!(
        imported_module_codes(("geometry", geometry), imported_struct),
        Vec::<String>::new()
    );
    let imported_variant = include_str!(
        "fixtures/embedded/programs/check/a_binder_is_refutable_only_where_it_selects_a_variant-03.wzi"
    );
    assert_eq!(
        imported_module_codes(("geometry", geometry), imported_variant),
        ["refutable-binder"]
    );
    let open_scrutinee = checked_codes(include_str!(
        "fixtures/embedded/programs/check/a_binder_is_refutable_only_where_it_selects_a_variant-04.wzi"
    ));
    assert_eq!(code_count(&open_scrutinee, "refutable-binder"), 1);
}

#[test]
fn a_misspelled_method_suggests_from_the_receiver_home() {
    let shapes = include_str!(
        "fixtures/embedded/programs/check/a_misspelled_method_suggests_from_the_receiver_home-01.wzi"
    );
    let main = include_str!(
        "fixtures/embedded/programs/check/a_misspelled_method_suggests_from_the_receiver_home-02.wzi"
    );
    let diagnostics = imported_module_diagnostics(("shapes", shapes), main);
    let [(code, message)] = diagnostics.as_slice() else {
        panic!("{diagnostics:?}");
    };
    assert_eq!(code, "unknown-method");
    assert!(message.ends_with("Did you mean `frobnicate`?"), "{message}");
}

#[test]
fn a_refused_call_still_checks_its_arguments() {
    let shapes = include_str!(
        "fixtures/embedded/programs/check/a_refused_call_still_checks_its_arguments-01.wzi"
    );
    let main = include_str!(
        "fixtures/embedded/programs/check/a_refused_call_still_checks_its_arguments-02.wzi"
    );
    let codes = imported_module_codes(("shapes", shapes), main);
    assert_eq!(code_count(&codes, "unknown-name"), 7, "{codes:?}");
    assert_eq!(code_count(&codes, "unused-binding"), 0, "{codes:?}");
}

#[test]
fn a_sealed_field_reports_once_under_any_projection() {
    let vault = include_str!(
        "fixtures/embedded/programs/check/a_sealed_field_reports_once_under_any_projection-01.wzi"
    );
    let main = include_str!(
        "fixtures/embedded/programs/check/a_sealed_field_reports_once_under_any_projection-02.wzi"
    );
    assert_eq!(
        imported_module_codes(("vault", vault), main),
        ["sealed-representation"; 4]
    );
}

#[test]
fn a_sealed_function_field_is_not_a_call() {
    let vault = include_str!(
        "fixtures/embedded/programs/check/a_sealed_function_field_is_not_a_call-01.wzi"
    );
    assert_eq!(
        imported_module_codes(
            ("vault", vault),
            include_str!(
                "fixtures/embedded/programs/check/a_sealed_function_field_is_not_a_call-02.wzi"
            )
        ),
        ["sealed-representation"]
    );
    assert_eq!(
        imported_module_codes(
            ("vault", vault),
            include_str!(
                "fixtures/embedded/programs/check/a_sealed_function_field_is_not_a_call-03.wzi"
            )
        ),
        Vec::<String>::new()
    );
}

#[test]
fn a_failed_let_pattern_rebinds_its_names() {
    assert_eq!(
        checked_codes(include_str!(
            "fixtures/embedded/programs/check/a_failed_let_pattern_rebinds_its_names-01.wzi"
        )),
        [
            "duplicate-field",
            "duplicate-binding",
            "unused-binding",
            "refutable-binder",
            "unknown-variant",
            "duplicate-binding",
            "unused-binding"
        ]
    );
}

#[test]
fn a_refused_index_is_still_checked() {
    let vault =
        include_str!("fixtures/embedded/programs/check/a_refused_index_is_still_checked-01.wzi");
    let main =
        include_str!("fixtures/embedded/programs/check/a_refused_index_is_still_checked-02.wzi");
    assert_eq!(
        imported_module_codes(("vault", vault), main),
        [
            "sealed-representation",
            "unknown-name",
            "unknown-name",
            "unknown-name",
            "bad-index",
            "unknown-name"
        ]
    );
}

#[test]
fn a_pattern_on_an_unknown_value_says_so() {
    let messages = checked_messages(include_str!(
        "fixtures/embedded/programs/check/a_pattern_on_an_unknown_value_says_so-01.wzi"
    ));
    assert!(
        messages
            .iter()
            .any(|message| message.contains("the value's type is not known here")),
        "{messages:?}"
    );
    assert!(
        messages.iter().all(|message| !message.contains("{error}")),
        "{messages:?}"
    );
}

#[test]
fn one_binder_is_refutable_once() {
    assert_eq!(
        checked_codes(include_str!(
            "fixtures/embedded/programs/check/one_binder_is_refutable_once-01.wzi"
        )),
        ["refutable-binder"; 3]
    );
}

#[test]
fn opaque_copy_contract_is_checked_at_the_declaration() {
    let source = include_str!(
        "fixtures/embedded/programs/check/opaque_copy_contract_is_checked_at_the_declaration-01.wzi"
    );
    let codes = checked_codes(source);
    assert_eq!(code_count(&codes, "opaque-copy-contract"), 4, "{codes:?}");

    let vault = include_str!(
        "fixtures/embedded/programs/check/opaque_copy_contract_is_checked_at_the_declaration-02.wzi"
    );
    let main = include_str!(
        "fixtures/embedded/programs/check/opaque_copy_contract_is_checked_at_the_declaration-03.wzi"
    );
    let modules = project::with_prelude(vec![
        project::analyze_source("vault", "vault.wzi", vault.to_string()).unwrap(),
        project::analyze_source("main", "main.wzi", main.to_string()).unwrap(),
    ])
    .unwrap();
    for module in &modules {
        assert!(
            module.syntax_diagnostics().is_empty(),
            "{}: {:?}",
            module.name,
            module.syntax_diagnostics()
        );
    }
    let checked = project::check_modules(&modules, 1).unwrap();
    let diagnostics: Vec<_> = checked
        .module_tables()
        .iter()
        .flat_map(|table| &table.diagnostics)
        .collect();
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn a_wrong_main_signature_is_refused() {
    assert_code(
        include_str!("fixtures/embedded/programs/check/a_wrong_main_signature_is_refused-01.wzi"),
        "main-signature",
    );
}

#[test]
fn enum_needs_variant_construction() {
    assert_code(
        include_str!("fixtures/embedded/programs/check/enum_needs_variant_construction-01.wzi"),
        "type-as-value",
    );
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/enum_needs_variant_construction-02.wzi"
    ));
}

#[test]
fn a_jump_is_an_expression_and_needs_no_block() {
    // A jump has type `Never` ([ADR-0045]), so it fits wherever a value is wanted.
    for word in ["return Ok(n)", "break", "continue"] {
        let source = format!(
            include_str!(
                "fixtures/embedded/templates/check/a_jump_is_an_expression_and_needs_no_block-01.wzi"
            ),
            word = word
        );
        let parsed = syntax::parse(&source).unwrap();
        assert!(
            parsed.diagnostics.is_empty(),
            "{word}: {:?}",
            parsed.diagnostics
        );
    }
}

#[test]
fn a_jump_fits_where_a_value_is_wanted() {
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/a_jump_fits_where_a_value_is_wanted-01.wzi"
    ));
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/a_jump_fits_where_a_value_is_wanted-02.wzi"
    ));
}

/// A pattern has nothing to subtract from, so the `-` is the number's sign.
#[test]
fn a_pattern_may_name_a_negative_int() {
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/a_pattern_may_name_a_negative_int-01.wzi"
    ));
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/a_pattern_may_name_a_negative_int-02.wzi"
    ));
    // The sign belongs to the number, which is the only way to write this one.
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/a_pattern_may_name_a_negative_int-03.wzi"
    ));
}

#[test]
fn a_range_pattern_covers_the_whole_signed_span() {
    // Both halves written out, so the only gap is the interior one.
    let codes = checked_codes(include_str!(
        "fixtures/embedded/programs/check/a_range_pattern_covers_the_whole_signed_span-01.wzi"
    ));
    assert_eq!(codes, vec!["non-exhaustive"]);
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/a_range_pattern_covers_the_whole_signed_span-02.wzi"
    ));
}

#[test]
fn an_out_of_range_pattern_literal_is_reported_once() {
    // A lowering diagnostic, so both halves are collected here.
    let source = include_str!(
        "fixtures/embedded/programs/check/an_out_of_range_pattern_literal_is_reported_once-01.wzi"
    );
    let lowered = wizc::lower::lower(source).unwrap();
    let checked = wizc::check::check_program(&[("main".to_string(), &lowered.module)], 0).unwrap();
    let codes: Vec<String> = lowered
        .diagnostics
        .iter()
        .chain(
            checked
                .module_tables()
                .iter()
                .flat_map(|tables| tables.diagnostics.iter()),
        )
        .map(|diagnostic| diagnostic.code.to_string())
        .collect();
    assert_eq!(
        codes,
        vec!["int-literal-range"],
        "and no complaint about arms that a marked pattern makes look wrong"
    );
}

/// The only spelling of `Int.MIN` has a magnitude one past `Int.MAX`.
#[test]
fn the_smallest_int_can_be_written() {
    let smallest =
        include_str!("fixtures/embedded/programs/check/the_smallest_int_can_be_written-01.wzi");
    assert!(literal_codes(smallest).is_empty(), "{smallest}");
    assert_clean(smallest);
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/the_smallest_int_can_be_written-02.wzi"
    ));
    // The literal's domain comes from its context, so the checker refuses it.
    for source in [
        include_str!("fixtures/embedded/programs/check/the_smallest_int_can_be_written-03.wzi"),
        include_str!("fixtures/embedded/programs/check/the_smallest_int_can_be_written-04.wzi"),
    ] {
        assert!(literal_codes(source).is_empty(), "{source}");
        assert_code(source, "int-literal-range");
    }
}

/// spec/01: a literal outside what binary64 holds is an error, neither an infinity nor a zero.
#[test]
fn a_float_literal_that_rounds_to_nothing_is_refused() {
    for source in ["1e-400", "1e400", "-1e-400"] {
        let program = format!(
            include_str!(
                "fixtures/embedded/templates/check/a_float_literal_that_rounds_to_nothing_is_refused-01.wzi"
            ),
            source = source
        );
        assert!(
            literal_codes(&program).contains(&"float-literal-range".to_string()),
            "{program}"
        );
    }
    // The smallest subnormal is a number, and so is a written zero.
    for source in ["5e-324", "1e-320", "0.0", "0e10", "0.000", "-0.0"] {
        let program = format!(
            include_str!(
                "fixtures/embedded/templates/check/a_float_literal_that_rounds_to_nothing_is_refused-01.wzi"
            ),
            source = source
        );
        assert!(literal_codes(&program).is_empty(), "{program}");
    }
}

#[test]
fn an_escape_that_names_no_character_is_refused() {
    for escape in [r"\u{110000}", r"\u{D800}", r"\u{DFFF}", r"\u{FFFFFF}"] {
        let program = format!(
            include_str!(
                "fixtures/embedded/templates/check/an_escape_that_names_no_character_is_refused-01.wzi"
            ),
            escape = escape
        );
        assert_eq!(
            literal_codes(&program),
            vec!["invalid-escape".to_string()],
            "{program}"
        );
    }
    // The brace the escape opened belongs to it, so one mistake draws one diagnostic.
    for escape in [r"\u{41x}", r"\u{}", r"\u{1234567}"] {
        let program = format!(
            include_str!(
                "fixtures/embedded/templates/check/an_escape_that_names_no_character_is_refused-01.wzi"
            ),
            escape = escape
        );
        assert_eq!(
            literal_codes(&program),
            vec!["invalid-escape".to_string()],
            "{program}"
        );
    }
    for escape in [r"\u{41}", r"\u{1F600}", r"\u{10FFFF}", r"\u{0}"] {
        let program = format!(
            include_str!(
                "fixtures/embedded/templates/check/an_escape_that_names_no_character_is_refused-01.wzi"
            ),
            escape = escape
        );
        assert!(literal_codes(&program).is_empty(), "{program}");
    }
}

#[test]
fn a_range_covered_by_a_union_of_arms_is_unreachable() {
    assert_code(
        include_str!(
            "fixtures/embedded/programs/check/a_range_covered_by_a_union_of_arms_is_unreachable-01.wzi"
        ),
        "unreachable-arm",
    );
    assert_code(
        include_str!(
            "fixtures/embedded/programs/check/a_range_covered_by_a_union_of_arms_is_unreachable-02.wzi"
        ),
        "unreachable-arm",
    );
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/a_range_covered_by_a_union_of_arms_is_unreachable-03.wzi"
    ));
    // A guard never counts toward coverage.
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/a_range_covered_by_a_union_of_arms_is_unreachable-04.wzi"
    ));
}

/// spec/01. A warning, for the reason `???` is one: an unfinished body is in progress.
#[test]
fn a_name_that_is_never_used_says_so() {
    for source in [
        include_str!("fixtures/embedded/programs/check/a_name_that_is_never_used_says_so-01.wzi"),
        include_str!("fixtures/embedded/programs/check/a_name_that_is_never_used_says_so-02.wzi"),
        include_str!("fixtures/embedded/programs/check/a_name_that_is_never_used_says_so-03.wzi"),
        include_str!("fixtures/embedded/programs/check/a_name_that_is_never_used_says_so-04.wzi"),
    ] {
        assert!(
            checked_codes(source).contains(&"unused-binding".to_string()),
            "not reported: {source}"
        );
    }

    // Mentioning it at all is using it, including assigning to it.
    for source in [
        include_str!("fixtures/embedded/programs/check/a_name_that_is_never_used_says_so-05.wzi"),
        include_str!("fixtures/embedded/programs/check/a_name_that_is_never_used_says_so-06.wzi"),
        include_str!("fixtures/embedded/programs/check/a_name_that_is_never_used_says_so-07.wzi"),
        include_str!("fixtures/embedded/programs/check/a_name_that_is_never_used_says_so-08.wzi"),
        include_str!("fixtures/embedded/programs/check/a_name_that_is_never_used_says_so-09.wzi"),
        include_str!("fixtures/embedded/programs/check/a_name_that_is_never_used_says_so-10.wzi"),
        include_str!("fixtures/embedded/programs/check/a_name_that_is_never_used_says_so-11.wzi"),
        // A parameter is the caller's contract.
        include_str!("fixtures/embedded/programs/check/a_name_that_is_never_used_says_so-12.wzi"),
        include_str!("fixtures/embedded/programs/check/a_name_that_is_never_used_says_so-13.wzi"),
    ] {
        assert!(
            !checked_codes(source).contains(&"unused-binding".to_string()),
            "wrongly reported: {source}"
        );
    }
}

/// `_` here would close the resource now, which is a different program.
#[test]
fn a_resource_bound_and_left_alone_is_not_unused() {
    // A `return` is a non-local exit, where cleanup is implicit, so this closes `h`.
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/a_resource_bound_and_left_alone_is_not_unused-01.wzi"
    ));
}

/// Edit distance has nothing near `null` to offer.
#[test]
fn reaching_for_a_null_is_told_about_option() {
    for source in [
        include_str!(
            "fixtures/embedded/programs/check/reaching_for_a_null_is_told_about_option-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/reaching_for_a_null_is_told_about_option-02.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/reaching_for_a_null_is_told_about_option-03.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/reaching_for_a_null_is_told_about_option-04.wzi"
        ),
    ] {
        assert!(
            checked_messages(source)
                .iter()
                .any(|message| message.contains("an absent value is `None`")),
            "{source}: {:?}",
            checked_messages(source)
        );
    }
}

#[test]
fn a_format_spec_must_suit_its_type() {
    for (spec, why) in [
        ("{n:,x}", "`,` on hex"),
        ("{n:,X}", "`,` on upper hex"),
        ("{n:,b}", "`,` on binary"),
        ("{f:,e}", "`,` on an exponent"),
        ("{n:.1}", "precision on an Int"),
        ("{n:e}", "an exponent on an Int"),
        ("{n:%}", "a percentage of an Int"),
        ("{f:x}", "hex of a Float"),
        ("{s:,}", "a separator on a String"),
        ("{s:+}", "a sign on a String"),
        ("{s:08}", "zero-padding a String"),
        ("{b:x}", "hex of a Bool"),
    ] {
        let source = format!(
            include_str!(
                "fixtures/embedded/templates/check/a_format_spec_must_suit_its_type-01.wzi"
            ),
            spec = spec
        );
        let codes = checked_codes(&source);
        assert_eq!(codes, vec!["bad-format-for-type"], "{why}: {spec}");
    }

    for spec in [
        "{n:,}", "{n:+}", "{n:08}", "{n:x}", "{n:X}", "{n:b}", "{n:>10}", "{n:^10}", "{n:+,}",
        "{f:.2}", "{f:,.2}", "{f:e}", "{f:.1%}", "{f:08.2}", "{f:+.2}", "{s:<5}", "{s:>5}",
        "{s:^5}", "{b:>6}",
    ] {
        let source = format!(
            include_str!(
                "fixtures/embedded/templates/check/a_format_spec_must_suit_its_type-01.wzi"
            ),
            spec = spec
        );
        assert_clean(&source);
    }

    for spec in ["{n:65536}", "{f:.65536}"] {
        let source = format!(
            include_str!(
                "fixtures/embedded/templates/check/a_format_spec_must_suit_its_type-01.wzi"
            ),
            spec = spec
        );
        let lowered = wizc::lower::lower(&source).unwrap();
        let codes: Vec<&str> = lowered
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code)
            .collect();
        assert_eq!(codes, ["bad-format-spec"], "{spec}");
    }
}

#[test]
fn ranges_are_values_and_patterns_remain_patterns() {
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/ranges_are_values_and_patterns_remain_patterns-01.wzi"
    ));
    assert_code(
        include_str!(
            "fixtures/embedded/programs/check/ranges_are_values_and_patterns_remain_patterns-02.wzi"
        ),
        "type-mismatch",
    );
}

#[test]
fn optional_suffix_is_the_option_type() {
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/optional_suffix_is_the_option_type-01.wzi"
    ));
}

#[test]
fn collection_constructor_arity_is_checked() {
    let source = include_str!(
        "fixtures/embedded/programs/check/collection_constructor_arity_is_checked-01.wzi"
    );
    assert_code(source, "type-arity");
    assert_code(source, "arity");
}

#[test]
fn a_public_signature_cannot_name_a_private_type() {
    let private = include_str!(
        "fixtures/embedded/programs/check/a_public_signature_cannot_name_a_private_type-01.wzi"
    );
    for surface in [
        include_str!(
            "fixtures/embedded/programs/check/a_public_signature_cannot_name_a_private_type-02.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/a_public_signature_cannot_name_a_private_type-03.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/a_public_signature_cannot_name_a_private_type-04.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/a_public_signature_cannot_name_a_private_type-05.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/a_public_signature_cannot_name_a_private_type-06.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/a_public_signature_cannot_name_a_private_type-07.wzi"
        ),
    ] {
        let source = format!("{private}{surface}");
        assert_code(&source, "private-in-public");
    }
    assert_clean(&format!(
        "{private}fn inside() -> Closed {{\n    Closed(a: 1)\n}}\n\
         pub struct Open {{\n    a: Int\n}}\n\
         pub fn fine(o: Open) -> Open {{\n    o\n}}\n"
    ));
}

#[test]
fn an_inferred_type_that_doubles_per_line_is_refused_not_expanded() {
    let source = generated(|lines| {
        for index in 1..=22 {
            lines.push(format!(
                "    let v{index} = (v{}, v{})",
                index - 1,
                index - 1
            ));
        }
        lines.push("    let _ = v22".to_string());
    });
    let codes = checked_codes(&source);
    assert!(codes.contains(&"type-size-limit".to_string()), "{codes:?}");
    // Reported once, where growth crossed the ceiling.
    assert!(
        codes
            .iter()
            .filter(|code| *code == "type-size-limit")
            .count()
            < 22,
        "{codes:?}"
    );
}

#[test]
fn an_inferred_type_that_grows_one_layer_per_line_is_refused_too() {
    let source = generated(|lines| {
        for index in 1..=600 {
            lines.push(format!("    let v{index} = [v{}]", index - 1));
        }
        lines.push("    let _ = v600".to_string());
    });
    let codes = checked_codes(&source);
    assert!(codes.contains(&"type-size-limit".to_string()), "{codes:?}");
}

#[test]
fn an_ordinary_nested_type_is_nowhere_near_the_ceiling() {
    let source = generated(|lines| {
        for index in 1..=40 {
            lines.push(format!("    let v{index} = [v{}]", index - 1));
        }
        lines.push("    let _ = v40".to_string());
    });
    assert_clean(&source);
}

#[test]
fn a_call_that_doubles_its_argument_is_bounded_at_the_call() {
    for depth in [24, 40] {
        let codes = checked_codes(&doubling_program(&nested_pairs(depth)));
        assert_eq!(codes, vec!["type-size-limit".to_string()], "depth {depth}");
    }
}

#[test]
fn a_doubling_call_is_bounded_in_argument_position_too() {
    let inner = format!("sink({})", nested_pairs(30));
    let codes = checked_codes(&doubling_program(&inner));
    assert_eq!(codes, vec!["type-size-limit".to_string()]);
}

/// Every domain holds exactly its bounds ([ADR-0157]).
#[test]
fn integer_literals_take_their_domain_from_context_and_fit_it_exactly() {
    for (name, min, max) in DOMAINS {
        let program = |value: &str| {
            format!(
                include_str!(
                    "fixtures/embedded/templates/check/integer_literals_take_their_domain_from_context_and_fit_it_exactly-01.wzi"
                ),
                name = name,
                value = value
            )
        };
        assert_clean(&program(min));
        assert_clean(&program(max));
        for outside in [beyond(min, true), beyond(max, false)] {
            // Past `Uint128` no domain holds the magnitude, and lowering says so.
            let source = program(&outside);
            let codes = if outside.trim_start_matches('-').parse::<u128>().is_err() {
                literal_codes(&source)
            } else {
                checked_codes(&source)
            };
            assert_eq!(
                codes
                    .iter()
                    .filter(|code| *code == "int-literal-range")
                    .count(),
                24,
                "{name} {outside}: {codes:?}"
            );
        }
    }
    assert_eq!(
        checked_codes(include_str!(
            "fixtures/embedded/programs/check/integer_literals_take_their_domain_from_context_and_fit_it_exactly-01.wzi"
        )),
        ["int-literal-range"]
    );
    assert_eq!(
        checked_codes(include_str!(
            "fixtures/embedded/programs/check/integer_literals_take_their_domain_from_context_and_fit_it_exactly-02.wzi"
        )),
        ["int-literal-range"]
    );
}

#[test]
fn numeric_domains_never_mix_or_convert_implicitly() {
    for source in [
        include_str!(
            "fixtures/embedded/programs/check/numeric_domains_never_mix_or_convert_implicitly-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/numeric_domains_never_mix_or_convert_implicitly-02.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/numeric_domains_never_mix_or_convert_implicitly-03.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/numeric_domains_never_mix_or_convert_implicitly-04.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/numeric_domains_never_mix_or_convert_implicitly-05.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/numeric_domains_never_mix_or_convert_implicitly-06.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/numeric_domains_never_mix_or_convert_implicitly-07.wzi"
        ),
    ] {
        assert_code(source, "type-mismatch");
    }
    for source in [
        include_str!(
            "fixtures/embedded/programs/check/numeric_domains_never_mix_or_convert_implicitly-08.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/numeric_domains_never_mix_or_convert_implicitly-09.wzi"
        ),
    ] {
        assert_clean(source);
    }
}

#[test]
fn bit_operators_and_negation_need_the_right_domain() {
    for source in [
        include_str!(
            "fixtures/embedded/programs/check/bit_operators_and_negation_need_the_right_domain-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/bit_operators_and_negation_need_the_right_domain-02.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/bit_operators_and_negation_need_the_right_domain-03.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/bit_operators_and_negation_need_the_right_domain-04.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/bit_operators_and_negation_need_the_right_domain-05.wzi"
        ),
    ] {
        assert_code(source, "numeric-op");
    }
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/bit_operators_and_negation_need_the_right_domain-06.wzi"
    ));
}

/// IEEE comparison is neither an equivalence nor a total order.
#[test]
fn raw_floats_have_no_equality_order_or_hash() {
    for source in [
        include_str!(
            "fixtures/embedded/programs/check/raw_floats_have_no_equality_order_or_hash-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/raw_floats_have_no_equality_order_or_hash-02.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/raw_floats_have_no_equality_order_or_hash-03.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/raw_floats_have_no_equality_order_or_hash-04.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/raw_floats_have_no_equality_order_or_hash-05.wzi"
        ),
    ] {
        assert_code(source, "missing-bound");
    }
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/raw_floats_have_no_equality_order_or_hash-06.wzi"
    ));
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/raw_floats_have_no_equality_order_or_hash-07.wzi"
    ));
}

#[test]
fn a_module_overload_selects_by_its_first_argument() {
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/a_module_overload_selects_by_its_first_argument-01.wzi"
    ));
    assert_code(
        include_str!(
            "fixtures/embedded/programs/check/a_module_overload_selects_by_its_first_argument-02.wzi"
        ),
        "no-overload",
    );
}

#[test]
fn raw_float_literals_must_fit_their_width() {
    let program = |value: &str| {
        format!(
            include_str!(
                "fixtures/embedded/templates/check/raw_float_literals_must_fit_their_width-01.wzi"
            ),
            value = value
        )
    };
    for value in ["1e39", "1e-50", "-3.5e38"] {
        assert_code(&program(value), "float-literal-range");
    }
    for value in ["3.4e38", "1e-45", "-0.0", "0.1"] {
        assert_clean(&program(value));
    }
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/raw_float_literals_must_fit_their_width-01.wzi"
    ));
}

#[test]
fn integer_matches_are_exhaustive_over_their_own_domain() {
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/integer_matches_are_exhaustive_over_their_own_domain-01.wzi"
    ));
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/integer_matches_are_exhaustive_over_their_own_domain-02.wzi"
    ));
    assert_clean(include_str!(
        "fixtures/embedded/programs/check/integer_matches_are_exhaustive_over_their_own_domain-03.wzi"
    ));
    for source in [
        include_str!(
            "fixtures/embedded/programs/check/integer_matches_are_exhaustive_over_their_own_domain-04.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/integer_matches_are_exhaustive_over_their_own_domain-05.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/check/integer_matches_are_exhaustive_over_their_own_domain-06.wzi"
        ),
    ] {
        assert_code(source, "non-exhaustive");
    }
}

#[test]
fn an_empty_range_is_reported_once() {
    for source in [
        include_str!("fixtures/embedded/programs/check/an_empty_range_is_reported_once-01.wzi"),
        include_str!("fixtures/embedded/programs/check/an_empty_range_is_reported_once-02.wzi"),
    ] {
        assert_eq!(checked_codes(source), ["empty-range-pattern"]);
    }
}
