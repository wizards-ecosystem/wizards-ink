//! A broken file is still a file the compiler has answers about ([ADR-0029]).

use std::fmt::Write as _;

use wizc::api::Session;
use wizc::syntax;
use wizc::{check, lower, project};

fn session(source: &str) -> Session {
    let source = source.to_string();
    std::thread::spawn(move || {
        let modules = vec![project::analyze_source("main", "main.wzi", source).unwrap()];
        Session::from_modules(modules, 0).unwrap()
    })
    .join()
    .expect("the compiler thread finishes")
}

fn codes(source: &str) -> Vec<&'static str> {
    session(source)
        .diagnostics()
        .unwrap()
        .iter()
        .map(|entry| entry.diagnostic.code)
        .collect()
}

fn checked_codes(checked: &check::Checked) -> impl Iterator<Item = &'static str> + '_ {
    checked
        .module_tables()
        .iter()
        .flat_map(|tables| tables.diagnostics.iter().map(|diagnostic| diagnostic.code))
}

fn deep(n: usize) -> String {
    format!(
        include_str!("fixtures/embedded/templates/resilience/deep-01.wzi"),
        "[".repeat(n),
        "]".repeat(n)
    )
}

/// The compiler work to refuse `depth` levels of nesting, parsing and checking.
fn refusal_work(depth: usize) -> u64 {
    use wizc::compiler_control::{CompilerProfile, CompilerRequest};
    let source = deep(depth);
    std::thread::spawn(move || {
        let request = CompilerRequest::new(CompilerProfile::default());
        let module = project::analyze_source_with_request(
            &request,
            &wizc::RootDatabase::default(),
            "main",
            "main.wzi",
            source,
        )
        .unwrap();
        let session = Session::from_modules_with_request(&request, vec![module], 0).unwrap();
        let found: Vec<_> = session
            .diagnostics()
            .unwrap()
            .iter()
            .map(|entry| entry.diagnostic.code)
            .collect();
        assert_eq!(found, ["nesting-limit"]);
        request.usage().work
    })
    .join()
    .expect("the compiler thread finishes")
}

#[test]
fn a_syntax_error_does_not_hide_the_type_errors() {
    let found = codes(include_str!(
        "fixtures/embedded/syntax-errors/resilience/a_syntax_error_does_not_hide_the_type_errors-01.wzi"
    ));
    assert!(found.contains(&"type-mismatch"), "{found:?}");
    assert!(found.contains(&"expected"), "{found:?}");
}

#[test]
fn the_two_halves_arrive_in_source_order() {
    let found = session(include_str!(
        "fixtures/embedded/syntax-errors/resilience/the_two_halves_arrive_in_source_order-01.wzi"
    ))
    .diagnostics()
    .unwrap();
    let spans: Vec<u32> = found
        .iter()
        .map(|entry| entry.diagnostic.span.start)
        .collect();
    let mut sorted = spans.clone();
    sorted.sort_unstable();
    assert_eq!(spans, sorted, "{found:?}");
}

#[test]
fn an_item_after_a_broken_one_is_still_checked() {
    let found = codes(include_str!(
        "fixtures/embedded/syntax-errors/resilience/an_item_after_a_broken_one_is_still_checked-01.wzi"
    ));
    assert!(found.contains(&"type-mismatch"), "{found:?}");
}

#[test]
fn a_type_error_inside_a_canonical_while_body_is_reported() {
    let found = codes(include_str!(
        "fixtures/embedded/programs/resilience/a_type_error_inside_a_canonical_while_body_is_reported-01.wzi"
    ));
    assert_eq!(found, vec!["type-mismatch"]);
}

#[test]
fn malformed_new_loop_shapes_are_one_diagnostic_each() {
    for (source, code) in [
        (
            include_str!(
                "fixtures/embedded/syntax-errors/resilience/malformed_new_loop_shapes_are_one_diagnostic_each-01.wzi"
            ),
            "while-needs-condition",
        ),
        (
            include_str!(
                "fixtures/embedded/syntax-errors/resilience/malformed_new_loop_shapes_are_one_diagnostic_each-02.wzi"
            ),
            "loop-has-condition",
        ),
    ] {
        assert_eq!(codes(source), vec![code], "{source}");
    }
}

#[test]
fn do_has_no_loop_to_recover_into() {
    let found = codes(include_str!(
        "fixtures/embedded/syntax-errors/resilience/do_has_no_loop_to_recover_into-01.wzi"
    ));
    assert!(found.contains(&"no-do-while"), "{found:?}");
}

/// The constructs G-055 keeps out of the language.
#[test]
fn closed_syntax_is_refused_once_and_the_rest_still_checks() {
    for (source, expected) in [
        (
            include_str!("fixtures/embedded/syntax-errors/faucet/word_operators-01.wzi"),
            &["no-word-operators"; 3][..],
        ),
        (
            include_str!("fixtures/embedded/syntax-errors/faucet/loop_labels-01.wzi"),
            &["no-loop-labels"; 5][..],
        ),
        (
            include_str!("fixtures/embedded/syntax-errors/faucet/loop_values-01.wzi"),
            &["no-loop-values"; 3][..],
        ),
        (
            include_str!("fixtures/embedded/syntax-errors/faucet/glob_imports-01.wzi"),
            &["no-glob-imports"; 2][..],
        ),
        (
            include_str!("fixtures/embedded/syntax-errors/faucet/operator_overloading-01.wzi"),
            &[
                "no-operator-overloading",
                "no-operator-overloading",
                "unknown-name",
            ][..],
        ),
        (
            include_str!("fixtures/embedded/syntax-errors/faucet/pointers-01.wzi"),
            &["no-pointers"; 4][..],
        ),
        (
            include_str!("fixtures/embedded/syntax-errors/faucet/attributes-01.wzi"),
            &["closed-punctuation"; 4][..],
        ),
        (
            include_str!("fixtures/embedded/syntax-errors/faucet/for_inout-01.wzi"),
            &["no-for-inout", "no-for-inout", "type-mismatch"][..],
        ),
    ] {
        assert_eq!(codes(source), expected, "{source}");
        assert!(
            wizc::explain::explain(expected[0]).is_some(),
            "`{}` has no explanation",
            expected[0]
        );
        assert!(
            matches!(
                wizc::fmt::format(source),
                Err(wizc::fmt::FormatError::Diagnostics(_))
            ),
            "{source}"
        );
    }
}

#[test]
fn nesting_within_the_limit_is_fine() {
    assert!(codes(&deep(200)).is_empty());
}

#[test]
fn nesting_past_the_limit_is_one_diagnostic() {
    // One, because the construct is skipped whole and its list is not reported as a type nobody can infer.
    assert_eq!(codes(&deep(300)), vec!["nesting-limit"]);
}

#[test]
fn nesting_past_the_limit_does_not_hang() {
    // Doubling the depth stays within linear work, in the parser and in the checker.
    let (single, double) = (refusal_work(12_000), refusal_work(24_000));
    assert!(
        single < double && double < 3 * single,
        "{single} work units, then {double}"
    );
}

#[test]
fn an_item_after_an_over_deep_one_is_still_checked() {
    let source = format!("{}\nfn later() -> Int {{\n    \"s\"\n}}\n", deep(300));
    let found = codes(&source);
    assert!(found.contains(&"nesting-limit"), "{found:?}");
    assert!(found.contains(&"type-mismatch"), "{found:?}");
}

#[test]
fn an_unreadable_character_does_not_invent_a_missing_argument() {
    let found = codes(include_str!(
        "fixtures/embedded/syntax-errors/resilience/an_unreadable_character_does_not_invent_a_missing_argument-01.wzi"
    ));
    assert_eq!(found, vec!["closed-punctuation"]);
}

#[test]
fn an_unreadable_character_in_a_list_is_one_diagnostic() {
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/syntax-errors/resilience/an_unreadable_character_in_a_list_is_one_diagnostic-01.wzi"
        )),
        vec!["closed-punctuation"]
    );
}

#[test]
fn a_file_with_an_unreadable_character_is_not_formatted() {
    // The formatter re-emits from its tree, so it declines a file it cannot read.
    let source = include_str!(
        "fixtures/embedded/syntax-errors/resilience/a_file_with_an_unreadable_character_is_not_formatted-01.wzi"
    );
    assert!(wizc::fmt::format(source).is_err());
}

#[test]
fn a_reserved_word_where_a_name_goes_is_reported_once() {
    let found = codes(include_str!(
        "fixtures/embedded/syntax-errors/resilience/a_reserved_word_where_a_name_goes_is_reported_once-01.wzi"
    ));
    assert_eq!(
        found,
        vec!["no-where-clause", "no-where-clause", "no-where-clause"],
        "one per occurrence: the field, the label, the access"
    );
}

#[test]
fn a_reserved_word_can_be_read_and_written() {
    // Five occurrences, five diagnostics: `where + 1` does not split the body.
    let found = codes(include_str!(
        "fixtures/embedded/syntax-errors/resilience/a_reserved_word_can_be_read_and_written-01.wzi"
    ));
    assert_eq!(
        found
            .iter()
            .filter(|code| **code == "reserved-word")
            .count(),
        2
    );
    assert_eq!(
        found
            .iter()
            .filter(|code| **code == "no-where-clause")
            .count(),
        3
    );
    assert_eq!(found.len(), 5, "{found:?}");
}

#[test]
fn an_import_of_a_reserved_word_says_which_word() {
    let found = codes(include_str!(
        "fixtures/embedded/syntax-errors/resilience/an_import_of_a_reserved_word_says_which_word-01.wzi"
    ));
    assert!(found.contains(&"reserved-word"), "{found:?}");
}

#[test]
fn a_loop_keyword_is_still_not_a_name() {
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/syntax-errors/resilience/a_loop_keyword_is_still_not_a_name-01.wzi"
        )),
        vec!["keyword-name"]
    );
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/syntax-errors/resilience/a_loop_keyword_is_still_not_a_name-02.wzi"
        )),
        vec!["keyword-name"]
    );
}

#[test]
fn a_reserved_word_is_a_name_in_every_position() {
    for source in [
        include_str!(
            "fixtures/embedded/syntax-errors/resilience/a_reserved_word_is_a_name_in_every_position-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/syntax-errors/resilience/a_reserved_word_is_a_name_in_every_position-02.wzi"
        ),
    ] {
        let found = codes(source);
        assert!(
            found.iter().all(|code| *code == "reserved-word"),
            "{found:?}"
        );
    }
}

/// An unknown name stops effect checking, so inventing one would hide a real diagnostic.
#[test]
fn a_reserved_word_does_not_become_an_unknown_name() {
    let found = codes(include_str!(
        "fixtures/embedded/syntax-errors/resilience/a_reserved_word_does_not_become_an_unknown_name-01.wzi"
    ));
    assert!(found.contains(&"no-where-clause"), "{found:?}");
    assert!(found.contains(&"missing-effect"), "{found:?}");
    assert!(!found.contains(&"unknown-name"), "{found:?}");
}

/// `a + b + c` leans left and is built by a loop, and a long `else if` recurses into itself.
#[test]
fn a_chain_is_nesting_too() {
    let long: String = std::iter::repeat_n("1", 4000)
        .collect::<Vec<_>>()
        .join(" + ");
    let found = codes(&format!(
        include_str!("fixtures/embedded/templates/resilience/a_chain_is_nesting_too-01.wzi"),
        long = long
    ));
    assert!(found.contains(&"nesting-limit"), "{found:?}");
    assert_eq!(
        found
            .iter()
            .filter(|&&code| code == "nesting-limit")
            .count(),
        1,
        "{found:?}"
    );

    let mut chain = String::from(include_str!(
        "fixtures/embedded/templates/resilience/a_chain_is_nesting_too-02.wzi"
    ));
    for index in 1..2_000 {
        write!(chain, " else if n == {index} {{ {index} }}").unwrap();
    }
    chain.push_str(
        " else { 0 }
}
",
    );
    let found = codes(&chain);
    assert!(found.contains(&"nesting-limit"), "{found:?}");
    assert_eq!(
        found
            .iter()
            .filter(|&&code| code == "nesting-limit")
            .count(),
        1,
        "{found:?}"
    );
}

#[test]
fn a_chain_a_person_might_write_is_fine() {
    let ordinary: String = std::iter::repeat_n("1", 200)
        .collect::<Vec<_>>()
        .join(" + ");
    assert!(
        codes(&format!(
            include_str!(
                "fixtures/embedded/templates/resilience/a_chain_a_person_might_write_is_fine-01.wzi"
            ),
            ordinary = ordinary
        ))
        .is_empty()
    );
}

/// 250 chained links inside 200 nested parens is a tree 50,455 deep, so both axes count as one depth.
#[test]
fn nesting_is_bounded_by_depth_not_by_one_axis_at_a_time() {
    let mut expr = String::from("a");
    for _ in 0..250 {
        expr.push_str(".b");
    }
    for _ in 0..200 {
        let mut wrapped = format!("({expr})");
        for _ in 0..250 {
            wrapped.push_str(".b");
        }
        expr = wrapped;
    }
    let text = format!(
        include_str!(
            "fixtures/embedded/templates/resilience/nesting_is_bounded_by_depth_not_by_one_axis_at_a_time-01.wzi"
        ),
        expr = expr
    );
    assert!(text.len() > 100_000, "{} bytes", text.len());

    std::thread::spawn(move || {
        let lexed = syntax::lex(&text).unwrap();
        let parsed = syntax::parse(&text).unwrap();
        let codes: Vec<&str> = parsed
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code)
            .collect();
        assert!(
            codes.contains(&"nesting-limit"),
            "no bound was reported: {codes:?}"
        );
        assert_eq!(
            codes
                .iter()
                .filter(|code| **code == "nesting-limit")
                .count(),
            1,
            "{codes:?}"
        );
        assert!(codes.len() < 5, "{} diagnostics: {codes:?}", codes.len());

        // Every later pass survives the tree it produced.
        let lowered = lower::lower(&text).unwrap();
        let _ = check::check_program(&[("main".to_string(), &lowered.module)], 0).unwrap();
        assert_eq!(parsed.tree.reconstruct(&lexed, &text), text);
    })
    .join()
    .expect("the compiler thread finishes");
}

#[test]
fn a_statement_after_a_deep_one_is_still_read() {
    let deep = format!("{}1{}", "(".repeat(400), ")".repeat(400));
    std::thread::spawn(move || {
        let text = format!(
            include_str!(
                "fixtures/embedded/templates/resilience/a_statement_after_a_deep_one_is_still_read-01.wzi"
            ),
            deep = deep
        );
        let parsed = syntax::parse(&text).unwrap();
        let lowered = lower::lower(&text).unwrap();
        let checked = check::check_program(&[("main".to_string(), &lowered.module)], 0).unwrap();
        let codes: Vec<&str> = parsed
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code)
            .chain(
                checked_codes(&checked),
            )
            .collect();
        assert!(codes.contains(&"nesting-limit"), "{codes:?}");
        assert!(codes.contains(&"unknown-name"), "{codes:?}");
    })
    .join()
    .expect("the compiler thread finishes");
}

#[test]
fn one_mistake_is_reported_once() {
    for (source, code) in [
        // `trait Foo { .. }`: only `reserved-word`, no missing newline for `Foo {`, no bad item for the brace.
        (
            include_str!(
                "fixtures/embedded/syntax-errors/resilience/one_mistake_is_reported_once-01.wzi"
            ),
            "no-user-traits",
        ),
        (
            include_str!(
                "fixtures/embedded/syntax-errors/resilience/one_mistake_is_reported_once-02.wzi"
            ),
            "no-user-traits",
        ),
        // `List<>`: reading `>` as a type would consume the closer and add `expected >`.
        (
            include_str!(
                "fixtures/embedded/programs/resilience/one_mistake_is_reported_once-03.wzi"
            ),
            "type-arity",
        ),
    ] {
        let parsed = syntax::parse(source).unwrap();
        let lowered = lower::lower(source).unwrap();
        let checked = check::check_program(&[("main".to_string(), &lowered.module)], 0).unwrap();
        let codes: Vec<&str> = parsed
            .diagnostics
            .iter()
            .chain(lowered.diagnostics.iter())
            .map(|diagnostic| diagnostic.code)
            .chain(checked_codes(&checked))
            .collect();
        assert_eq!(codes, vec![code], "{source:?}");
    }
}

/// The tree elaborates ([ADR-0029]).
#[test]
fn the_arguments_of_an_unknown_call_are_still_checked() {
    let source = include_str!(
        "fixtures/embedded/programs/resilience/the_arguments_of_an_unknown_call_are_still_checked-01.wzi"
    );
    let lowered = lower::lower(source).unwrap();
    let checked = check::check_program(&[("main".to_string(), &lowered.module)], 0).unwrap();
    let messages: Vec<&String> = checked
        .module_tables()
        .iter()
        .flat_map(|tables| {
            tables
                .diagnostics
                .iter()
                .map(|diagnostic| &diagnostic.message)
        })
        .collect();
    assert!(
        messages.iter().any(|message| message.contains("`g`")),
        "{messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|message| message.contains("zzz_canary")),
        "{messages:?}"
    );
}

/// spec/01 does not continue a line onto an `else`, so it is an error, and reading it keeps it one.
#[test]
fn an_else_on_its_own_line_is_read_anyway() {
    let source = include_str!(
        "fixtures/embedded/syntax-errors/resilience/an_else_on_its_own_line_is_read_anyway-01.wzi"
    );
    let parsed = syntax::parse(source).unwrap();
    let lowered = lower::lower(source).unwrap();
    let checked = check::check_program(&[("main".to_string(), &lowered.module)], 0).unwrap();
    let codes: Vec<&str> = parsed
        .diagnostics
        .iter()
        .chain(lowered.diagnostics.iter())
        .map(|diagnostic| diagnostic.code)
        .chain(checked_codes(&checked))
        .collect();
    // The mistake, and the real error inside the branch.
    assert_eq!(
        codes,
        vec!["else-on-its-own-line", "unknown-name"],
        "{codes:?}"
    );

    let fix = parsed.diagnostics[0].fixits.first().expect("a fix-it");
    let edit = fix.edits.first().expect("an edit");
    let mut fixed = source.to_string();
    fixed.replace_range(
        edit.span.start as usize..edit.span.end as usize,
        &edit.replacement,
    );
    assert_eq!(
        fixed,
        include_str!(
            "fixtures/embedded/programs/resilience/an_else_on_its_own_line_is_read_anyway-02.wzi"
        )
    );
}

/// The tree elaborates ([ADR-0029]).
#[test]
fn an_item_with_no_name_still_has_its_body_checked() {
    for source in [
        include_str!(
            "fixtures/embedded/syntax-errors/resilience/an_item_with_no_name_still_has_its_body_checked-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/syntax-errors/resilience/an_item_with_no_name_still_has_its_body_checked-02.wzi"
        ),
        include_str!(
            "fixtures/embedded/syntax-errors/resilience/an_item_with_no_name_still_has_its_body_checked-03.wzi"
        ),
        include_str!(
            "fixtures/embedded/syntax-errors/resilience/an_item_with_no_name_still_has_its_body_checked-04.wzi"
        ),
    ] {
        let lowered = lower::lower(source).unwrap();
        let checked = check::check_program(&[("main".to_string(), &lowered.module)], 0).unwrap();
        let messages: Vec<String> = checked
            .module_tables()
            .iter()
            .flat_map(|tables| {
                tables
                    .diagnostics
                    .iter()
                    .map(|diagnostic| diagnostic.message.clone())
            })
            .collect();
        assert!(
            messages
                .iter()
                .any(|message| message.contains("zzz_canary")),
            "{source:?}: {messages:?}"
        );
    }

    // Two are not duplicates: each is registered under where its missing name would have been.
    let source = include_str!(
        "fixtures/embedded/syntax-errors/resilience/an_item_with_no_name_still_has_its_body_checked-05.wzi"
    );
    let lowered = lower::lower(source).unwrap();
    let checked = check::check_program(&[("main".to_string(), &lowered.module)], 0).unwrap();
    let codes: Vec<&str> = checked_codes(&checked).collect();
    assert!(!codes.contains(&"duplicate-name"), "{codes:?}");
    assert_eq!(
        codes.iter().filter(|code| **code == "unknown-name").count(),
        2
    );
}

#[test]
fn an_unnamed_item_is_not_offered_as_a_name() {
    let source = include_str!(
        "fixtures/embedded/syntax-errors/resilience/an_unnamed_item_is_not_offered_as_a_name-01.wzi"
    );
    let session = Session::from_modules(
        vec![project::analyze_source("main", "main.wzi", source.to_string()).unwrap()],
        0,
    )
    .unwrap();
    let offset = source.find("???").expect("the hole") as u32;
    for symbol in session.symbols("main.wzi", offset).unwrap() {
        assert!(
            !symbol.name.is_empty() && !symbol.name.starts_with('\0'),
            "offered {:?}",
            symbol.name
        );
    }
}

/// A cut-short statement did not discard its value, and `unused-result` sorts ahead of the cause.
#[test]
fn junk_that_ends_a_statement_is_the_whole_complaint() {
    for (source, cause) in [
        (
            include_str!(
                "fixtures/embedded/syntax-errors/resilience/junk_that_ends_a_statement_is_the_whole_complaint-01.wzi"
            ),
            "no-increment",
        ),
        (
            include_str!(
                "fixtures/embedded/syntax-errors/resilience/junk_that_ends_a_statement_is_the_whole_complaint-02.wzi"
            ),
            "no-decrement",
        ),
        (
            include_str!(
                "fixtures/embedded/syntax-errors/resilience/junk_that_ends_a_statement_is_the_whole_complaint-03.wzi"
            ),
            "no-semicolons",
        ),
        (
            include_str!(
                "fixtures/embedded/syntax-errors/resilience/junk_that_ends_a_statement_is_the_whole_complaint-04.wzi"
            ),
            "closed-punctuation",
        ),
    ] {
        let found = codes(source);
        assert_eq!(found, vec![cause], "{source}");
    }
}

#[test]
fn a_cut_short_statement_still_reports_what_is_wrong_inside_it() {
    let found = codes(include_str!(
        "fixtures/embedded/syntax-errors/resilience/a_cut_short_statement_still_reports_what_is_wrong_inside_it-01.wzi"
    ));
    assert!(found.contains(&"unknown-name"), "{found:?}");
    assert!(found.contains(&"closed-punctuation"), "{found:?}");
    assert!(!found.contains(&"unused-result"), "{found:?}");
}

/// `cannot find x` about `x` would be a cascade about a mistake nobody made.
#[test]
fn a_wildcard_written_with_arguments_still_binds_them() {
    let found = codes(include_str!(
        "fixtures/embedded/programs/resilience/a_wildcard_written_with_arguments_still_binds_them-01.wzi"
    ));
    assert_eq!(found, vec!["wildcard-args"], "{found:?}");
}

#[test]
fn a_name_nested_in_a_refused_wildcard_binds_too() {
    let found = codes(include_str!(
        "fixtures/embedded/programs/resilience/a_name_nested_in_a_refused_wildcard_binds_too-01.wzi"
    ));
    assert_eq!(found, vec!["wildcard-args"], "{found:?}");
}

/// The mention may be exactly what did not parse, so such a body is no evidence nothing mentions a name.
#[test]
fn a_body_that_did_not_parse_reports_no_unused_bindings() {
    let found = codes(include_str!(
        "fixtures/embedded/syntax-errors/resilience/a_body_that_did_not_parse_reports_no_unused_bindings-01.wzi"
    ));
    assert!(!found.contains(&"unused-binding"), "{found:?}");
    assert!(!found.is_empty(), "the body has to have failed to parse");
}

/// The compiler bound a name with nothing known about it, so whether it is a binding is not known.
#[test]
fn a_marked_binding_is_not_reported_unused() {
    let found = codes(include_str!(
        "fixtures/embedded/programs/resilience/a_marked_binding_is_not_reported_unused-01.wzi"
    ));
    assert_eq!(found, vec!["unknown-name"], "{found:?}");
}

#[test]
fn a_name_nothing_mentions_is_still_reported() {
    let found = codes(include_str!(
        "fixtures/embedded/programs/resilience/a_name_nothing_mentions_is_still_reported-01.wzi"
    ));
    assert_eq!(found, vec!["unused-binding"], "{found:?}");
}

/// Recovery counts depth and stops at a brace it did not open.
#[test]
fn a_keyless_map_entry_does_not_eat_the_rest_of_the_file() {
    let unclosed = include_str!(
        "fixtures/embedded/syntax-errors/resilience/a_keyless_map_entry_does_not_eat_the_rest_of_the_file-01.wzi"
    );
    let found = codes(unclosed);
    assert!(found.contains(&"map-entry-needs-a-key"), "{found:?}");
    // `expected` is the unclosed bracket; no `unknown-name` means `later` still resolved.
    assert!(found.contains(&"expected"), "{found:?}");
    assert!(!found.contains(&"unknown-name"), "{found:?}");

    let nested = include_str!(
        "fixtures/embedded/syntax-errors/resilience/a_keyless_map_entry_does_not_eat_the_rest_of_the_file-02.wzi"
    );
    assert_eq!(
        syntax::parse(nested)
            .unwrap()
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code)
            .collect::<Vec<_>>(),
        vec!["map-entry-needs-a-key"]
    );
    // The refused map is read as nothing, so nothing checks it again.
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/syntax-errors/resilience/a_keyless_map_entry_does_not_eat_the_rest_of_the_file-03.wzi"
        )),
        vec!["map-entry-needs-a-key"]
    );
}

#[test]
fn refused_operators_preserve_operand_diagnostics_without_operator_cascades() {
    let cases: [(&str, &[&str]); 4] = [
        (
            include_str!("fixtures/embedded/syntax-errors/faucet/recovery_operands-01.wzi"),
            &[
                "unknown-name",
                "no-word-operators",
                "no-word-operators",
                "unknown-name",
                "no-word-operators",
                "unknown-name",
                "no-pointers",
                "unknown-name",
                "no-pointers",
                "unknown-name",
                "no-word-operators",
                "unknown-name",
                "no-word-operators",
                "type-mismatch",
                "no-pointers",
                "type-mismatch",
                "no-word-operators",
                "no-word-operators",
            ],
        ),
        (
            include_str!("fixtures/embedded/syntax-errors/faucet/recovery_linearity-01.wzi"),
            &["no-pointers", "use-after-move", "no-pointers"],
        ),
        (
            include_str!("fixtures/embedded/syntax-errors/faucet/recovery_effects-01.wzi"),
            &["missing-effect", "no-pointers"],
        ),
        (
            include_str!("fixtures/embedded/syntax-errors/faucet/recovery_tasks-01.wzi"),
            &["no-pointers", "task-escapes-scope"],
        ),
    ];
    for (source, expected) in cases {
        assert_eq!(codes(source), expected, "{source}");
        assert!(matches!(
            wizc::fmt::format(source),
            Err(wizc::fmt::FormatError::Diagnostics(_))
        ));
    }
}

#[test]
fn contextual_refusals_leave_ordinary_names_and_arguments_intact() {
    let source =
        include_str!("fixtures/embedded/syntax-errors/faucet/continuations_and_raw-01.wzi");
    assert_eq!(
        codes(source),
        [
            "no-word-operators",
            "no-word-operators",
            "no-pointers",
            "no-pointers",
            "no-pointers",
            "no-pointers",
            "expected-expression",
            "no-pointers",
            "expected-expression"
        ]
    );
    assert!(matches!(
        wizc::fmt::format(source),
        Err(wizc::fmt::FormatError::Diagnostics(_))
    ));
    let ordinary = include_str!(
        "fixtures/embedded/programs/faucet/contextual_refusals_leave_ordinary_names_and_arguments_intact-01.wzi"
    );
    assert!(codes(ordinary).is_empty());
    let formatted = wizc::fmt::format(ordinary).unwrap();
    assert!(codes(&formatted).is_empty());
}

#[test]
fn bit_assignment_refusal_keeps_operand_diagnostics_and_ordinary_bit_expressions() {
    let source = include_str!("fixtures/embedded/syntax-errors/faucet/bit_assignment-01.wzi");
    assert_eq!(
        codes(source),
        [
            "unknown-name",
            "no-bit-assignment",
            "no-bit-assignment",
            "unknown-name",
            "no-bit-assignment",
            "type-mismatch",
            "no-bit-assignment",
            "no-bit-assignment",
            "no-bit-assignment",
            "no-bit-assignment",
            "expected-expression",
            "no-bit-assignment",
            "expected-expression",
            "expected-expression",
            "expected",
            "expected-expression",
            "expected",
            "type-mismatch",
            "type-mismatch",
            "no-bit-assignment",
        ]
    );
    let parsed = syntax::parse(source).unwrap();
    let refusals: Vec<_> = parsed
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code == "no-bit-assignment")
        .collect();
    assert_eq!(refusals.len(), 9);
    for diagnostic in refusals {
        let operator = diagnostic.span.text(source);
        assert!(matches!(operator, "&=" | "|="));
        assert!(diagnostic.message.contains(operator));
        assert!(diagnostic.message.contains("for a mutable name"));
        assert!(diagnostic.fixits.is_empty());
    }
    assert!(matches!(
        wizc::fmt::format(source),
        Err(wizc::fmt::FormatError::Diagnostics(_))
    ));
    let ordinary =
        include_str!("fixtures/embedded/programs/fmt/bit_operators_format_flush_and_spaced-01.wzi");
    assert!(codes(ordinary).is_empty());
    assert_eq!(wizc::fmt::format(ordinary).unwrap(), ordinary);
}

#[test]
fn a_lone_brace_string_is_one_unparsed_hole() {
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/syntax-errors/strings/a_lone_brace_string_is_one_unparsed_hole-01.wzi"
        )),
        ["unparsed-hole"]
    );
}

#[test]
fn a_rejected_string_pattern_keeps_the_next_arm() {
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/syntax-errors/strings/a_rejected_string_pattern_keeps_the_next_arm-01.wzi"
        )),
        ["pattern-string-hole", "expected", "unknown-name"]
    );
}

#[test]
fn a_rejected_named_function_keeps_its_scope_and_hides_nothing_else() {
    for (source, rest) in [
        (
            include_str!(
                "fixtures/embedded/syntax-errors/resilience/a_rejected_named_function_keeps_its_scope-01.wzi"
            ),
            "type-mismatch",
        ),
        (
            include_str!(
                "fixtures/embedded/syntax-errors/resilience/a_rejected_named_function_keeps_its_scope-02.wzi"
            ),
            "unknown-name",
        ),
    ] {
        let found = session(source).diagnostics().unwrap();
        let codes: Vec<_> = found.iter().map(|entry| entry.diagnostic.code).collect();
        assert_eq!(codes, ["local-named-function", rest]);
        assert!(
            found
                .iter()
                .all(|entry| !entry.diagnostic.message.contains("{error}")),
            "{found:?}"
        );
    }
    let found = session(include_str!(
        "fixtures/embedded/syntax-errors/resilience/a_rejected_named_function_keeps_its_scope-03.wzi"
    ))
    .diagnostics()
    .unwrap();
    assert!(
        found
            .iter()
            .any(|entry| entry.diagnostic.code == "unknown-name"),
        "{found:?}"
    );
}
