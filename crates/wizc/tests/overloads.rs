//! One name, several functions: resolved on the first argument.
//!
//! [spec/05](../../../docs/spec/05-functions.md) always said a dot-call
//! resolves among in-scope functions whose *first parameter* matches, and that
//! two candidates with the same name *and matching first parameter* is the
//! error. The implementation was stricter; ADR-0037 §2 closed the gap.

use wizc::api::Session;
use wizc::project;

fn session(source: &str) -> Session {
    let modules = vec![project::analyze_source("main", "main.wzi", source.to_string()).unwrap()];
    Session::from_modules(modules, 0).unwrap()
}

/// Runs a checked session on the VM and returns what it printed.
fn run(session: &Session) -> String {
    let units: Vec<wizc::interp::ModuleUnit> = session.modules.iter().map(|m| m.unit()).collect();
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

fn run_tree(session: &Session) -> String {
    let units: Vec<wizc::interp::ModuleUnit> = session.modules.iter().map(|m| m.unit()).collect();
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

fn codes(source: &str) -> Vec<&'static str> {
    session(source)
        .diagnostics()
        .unwrap()
        .iter()
        .map(|entry| entry.diagnostic.code)
        .collect()
}

const SHAPES: &str = include_str!("fixtures/embedded/programs/overloads/codes-01.wzi");

#[test]
fn a_name_carries_several_functions() {
    let source = format!(
        "{SHAPES}\nfn main() uses io {{\n    print(\"{{Pixel(r: 1).describe()}} {{Sound(hz: 2).describe()}} {{describe(3)}}\")\n}}\n"
    );
    assert!(codes(&source).is_empty(), "{:?}", codes(&source));
}

#[test]
fn two_that_one_argument_could_match_are_still_an_error() {
    // Identical first parameters.
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/overloads/two_that_one_argument_could_match_are_still_an_error-01.wzi"
        )),
        vec!["duplicate-name"]
    );
    // A type parameter matches anything, so it overlaps everything.
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/overloads/two_that_one_argument_could_match_are_still_an_error-02.wzi"
        )),
        vec!["duplicate-name"]
    );
    // Nothing to tell them apart by.
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/overloads/two_that_one_argument_could_match_are_still_an_error-03.wzi"
        )),
        vec!["duplicate-name"]
    );
    // A name that is a function and something else is still just taken.
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/overloads/two_that_one_argument_could_match_are_still_an_error-04.wzi"
        )),
        vec!["duplicate-name"]
    );
}

#[test]
fn the_error_names_the_other_one_and_why() {
    let session = session(include_str!(
        "fixtures/embedded/programs/overloads/the_error_names_the_other_one_and_why-01.wzi"
    ));
    let found = &session.diagnostics().unwrap()[0].diagnostic;
    assert_eq!(found.code, "duplicate-name");
    assert!(
        found.message.contains("could also match"),
        "{}",
        found.message
    );
    let label = found.labels.first().expect("a label at the other one");
    assert!(
        label.message.contains("Int") && label.message.contains("T"),
        "{}",
        label.message
    );
}

#[test]
fn a_resource_per_module_is_no_longer_one_resource_per_module() {
    // `close` is the name of a resource's cleanup, so one name per module was
    // one *resource* per module ([ADR-0028] needs `std.fs` to have both).
    let source = include_str!(
        "fixtures/embedded/programs/overloads/a_resource_per_module_is_no_longer_one_resource_per_module-01.wzi"
    );
    assert!(codes(source).is_empty(), "{:?}", codes(source));
}

#[test]
fn map_is_one_name_on_two_containers() {
    // `Option.map` was a builtin and `List.map` a prelude function, kept on
    // two shelves because a prelude function could not overload. It can now,
    // so `Option.map` moved into the prelude and the last builtin that called
    // back into Wizzy is gone.
    let source = include_str!(
        "fixtures/embedded/programs/overloads/map_is_one_name_on_two_containers-01.wzi"
    );
    assert!(codes(source).is_empty(), "{:?}", codes(source));
}

#[test]
fn a_pub_clause_may_reserve_headroom() {
    // A `pub` clause is a promise about what a function may ever do, and
    // widening one is a major version ([ADR-0034]), so reserving headroom is
    // deliberate, and reporting it would be reporting the deliberate act. An
    // audit found the alternative (a warning) fought two other mechanisms:
    // `wzi fix` narrowed the clause back, and `--deny-warnings` failed CI.
    use wizc::diagnostics::Severity;
    let public = session(include_str!(
        "fixtures/embedded/programs/overloads/a_pub_clause_may_reserve_headroom-01.wzi"
    ));
    assert!(
        public.diagnostics().unwrap().is_empty(),
        "{:?}",
        public.diagnostics().unwrap()
    );

    // It stays visible where a reader looks for it, rather than vanishing.
    let row = public
        .effects()
        .unwrap()
        .into_iter()
        .find(|row| row.function == "sync")
        .expect("sync");
    assert!(row.inferred.is_empty(), "it does nothing");
    assert_eq!(row.reserved, vec!["io".to_string()], "and reserves io");

    // A private clause has no compatibility to protect, so it is still wrong.
    let private = session(include_str!(
        "fixtures/embedded/programs/overloads/a_pub_clause_may_reserve_headroom-02.wzi"
    ));
    let found = &private.diagnostics().unwrap()[0].diagnostic;
    assert_eq!(found.code, "dead-effect");
    assert_eq!(found.severity, Severity::Error);
}

#[test]
fn a_reserved_word_says_what_it_is_reserved_for() {
    // "Reserved for a future version" is a dead end. A word held for a decided
    // feature names the feature and the ADR that decided it.
    for (word, expected) in [
        ("query", "ADR-0035"),
        ("fip", "ADR-0032"),
        ("component", "ADR-0026"),
    ] {
        let source = format!(
            include_str!(
                "fixtures/embedded/templates/overloads/a_reserved_word_says_what_it_is_reserved_for-01.wzi"
            ),
            word = word
        );
        let module = project::analyze_source("main", "main.wzi", source).unwrap();
        let found = module.syntax_diagnostics();
        let first = found.first().unwrap_or_else(|| panic!("{word}: clean"));
        assert_eq!(first.code, "reserved-word", "{word}");
        assert!(
            first.message.contains(expected),
            "{word}: {}",
            first.message
        );
    }
}

/// A program of several modules, entry first.
fn program(sources: &[(&str, &str)]) -> Session {
    let modules = sources
        .iter()
        .map(|(name, source)| {
            project::analyze_source(name, &format!("{name}.wzi"), source.to_string()).unwrap()
        })
        .collect();
    Session::from_modules(modules, 0).unwrap()
}

/// A function written beside its type is callable on that type from anywhere
/// ([ADR-0092]). Candidacy follows the receiver's type rather than the import
/// list, so this module shadows, `pub` still gates, and no import can change
/// what an existing dot-call means.
#[test]
fn a_dot_call_reaches_the_types_home_module() {
    let session = program(&[
        (
            "main",
            include_str!(
                "fixtures/embedded/programs/overloads/a_dot_call_reaches_the_types_home_module-01.wzi"
            ),
        ),
        (
            "shapes",
            include_str!(
                "fixtures/embedded/programs/overloads/a_dot_call_reaches_the_types_home_module-02.wzi"
            ),
        ),
        (
            "helpers",
            include_str!(
                "fixtures/embedded/programs/overloads/a_dot_call_reaches_the_types_home_module-03.wzi"
            ),
        ),
    ]);
    let found = session.diagnostics().unwrap();
    assert!(found.is_empty(), "{found:?}");
    // `b.area()` is the home module's; `c.area()` is this module's, which
    // shadows the home module's for that type alone.
    assert_eq!(run(&session), "9\n999 6\nsquare 2 kind\n");
}

/// [ADR-0092] gives the name to a *fitting* local function ([ADR-0120]).
#[test]
fn a_shadowed_tier_answers_a_call_the_winner_cannot_take() {
    let session = program(&[(
        "main",
        include_str!(
            "fixtures/embedded/programs/overloads/a_shadowed_tier_answers_a_call_the_winner_cannot_take-01.wzi"
        ),
    )]);
    let found = session.diagnostics().unwrap();
    assert!(found.is_empty(), "{found:?}");
    // `xs.get(0, 0)` and `get(xs, 5, -1)` are the local one; `xs.get(i)` inside it
    // and `get(xs, 0, fallback)` reach past it to the prelude and back again.
    assert_eq!(run(&session), "7 -1 7\n");
    assert_eq!(run_tree(&session), "7 -1 7\n");
}

/// The same fall-through across a home module, in both spellings.
#[test]
fn a_shadowed_home_module_function_answers_the_arity_it_declared() {
    let session = program(&[
        (
            "main",
            include_str!(
                "fixtures/embedded/programs/overloads/a_shadowed_tier_answers_a_call_the_winner_cannot_take-02.wzi"
            ),
        ),
        (
            "shapes",
            include_str!(
                "fixtures/embedded/programs/overloads/a_dot_call_reaches_the_types_home_module-02.wzi"
            ),
        ),
    ]);
    let found = session.diagnostics().unwrap();
    assert!(found.is_empty(), "{found:?}");
    assert_eq!(run(&session), "6 3\n");
}

/// A local rejected for a missing bound still owns the name; nothing falls through.
#[test]
fn a_bound_rejected_local_still_shadows() {
    let session = program(&[(
        "main",
        include_str!("fixtures/embedded/programs/queries/receiver_bound_shadowing-01.wzi"),
    )]);
    let codes: Vec<&str> = session
        .diagnostics()
        .unwrap()
        .iter()
        .map(|d| d.diagnostic.code)
        .collect();
    assert_eq!(codes, vec!["missing-bound", "missing-bound"]);
}

#[test]
fn a_private_function_does_not_leave_its_module_by_dot_call() {
    let session = program(&[
        (
            "main",
            include_str!(
                "fixtures/embedded/programs/overloads/a_dot_call_reaches_the_types_home_module-04.wzi"
            ),
        ),
        (
            "shapes",
            include_str!(
                "fixtures/embedded/programs/overloads/a_dot_call_reaches_the_types_home_module-02.wzi"
            ),
        ),
    ]);
    let codes: Vec<&str> = session
        .diagnostics()
        .unwrap()
        .iter()
        .map(|d| d.diagnostic.code)
        .collect();
    assert_eq!(codes, vec!["unknown-method"]);
}

#[test]
fn a_qualified_call_resolves_inside_the_module_it_names() {
    // An adversarial audit found `m.f(x)` resolving among the *caller's*
    // candidates once `f` was overloaded, so a private local function, a
    // builtin, or the prelude could silently answer for the module named.
    let session = program(&[
        (
            "main",
            include_str!(
                "fixtures/embedded/programs/overloads/a_qualified_call_resolves_inside_the_module_it_names-01.wzi"
            ),
        ),
        (
            "lib",
            include_str!(
                "fixtures/embedded/programs/overloads/a_qualified_call_resolves_inside_the_module_it_names-02.wzi"
            ),
        ),
    ]);
    let found = session.diagnostics().unwrap();
    assert!(found.is_empty(), "{found:?}");
    assert_eq!(run(&session), "LIB pixel 1\nLIB sound 9\n");
}

#[test]
fn a_qualified_call_that_fits_nothing_says_which_module() {
    let session = program(&[
        (
            "main",
            include_str!(
                "fixtures/embedded/programs/overloads/a_qualified_call_that_fits_nothing_says_which_module-01.wzi"
            ),
        ),
        (
            "lib",
            include_str!(
                "fixtures/embedded/programs/overloads/a_qualified_call_that_fits_nothing_says_which_module-02.wzi"
            ),
        ),
    ]);
    let found = session.diagnostics().unwrap();
    assert_eq!(found[0].diagnostic.code, "no-overload");
    assert!(
        found[0].diagnostic.message.contains("in that module"),
        "{}",
        found[0].diagnostic.message
    );
}

#[test]
fn a_qualified_overload_needs_a_resolved_first_argument() {
    let session = program(&[
        (
            "main",
            include_str!(
                "fixtures/embedded/programs/overloads/a_qualified_overload_needs_a_resolved_first_argument-01.wzi"
            ),
        ),
        (
            "shapes",
            include_str!(
                "fixtures/embedded/programs/overloads/a_qualified_overload_needs_a_resolved_first_argument-02.wzi"
            ),
        ),
    ]);
    let found = session.diagnostics().unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].diagnostic.code, "cannot-infer");
}

#[test]
fn a_module_with_two_resources_can_have_both_consumed_from_outside() {
    // The use case ADR-0037 §2 exists for: `std.fs` needs a `FileHandle` and a
    // `Dir`. UFCS is module-local, so `fs.close(h)` is the only way a consumer
    // ends one, and it was the path the qualified-call bug broke.
    let session = program(&[
        (
            "main",
            include_str!(
                "fixtures/embedded/programs/overloads/a_module_with_two_resources_can_have_both_consumed_from_outside-01.wzi"
            ),
        ),
        (
            "fs2",
            include_str!(
                "fixtures/embedded/programs/overloads/a_module_with_two_resources_can_have_both_consumed_from_outside-02.wzi"
            ),
        ),
    ]);
    let found = session.diagnostics().unwrap();
    assert!(found.is_empty(), "{found:?}");
    assert_eq!(run(&session), "closed file a.txt\nclosed dir /tmp\n");
}

#[test]
fn main_is_the_entry_point_so_there_is_one() {
    // Two `main`s with disjoint first parameters passed the overlap test, and
    // every consumer of `main` went through `sole_fn()`, so entry-point
    // validation silently never ran and `wzi capabilities` reported nothing.
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/overloads/main_is_the_entry_point_so_there_is_one-01.wzi"
        )),
        vec!["main-signature"]
    );
}

#[test]
fn a_type_parameter_is_one_variable_and_not_a_wildcard() {
    // `overlaps` recursed position-wise, so `(T, T)` matched `(Int, String)`.
    // No argument is both, so they are distinguishable and must be legal.
    assert!(
        codes(
            include_str!("fixtures/embedded/programs/overloads/a_type_parameter_is_one_variable_and_not_a_wildcard-01.wzi")
        )
        .is_empty(),
        "disjoint: {:?}",
        codes(
            include_str!("fixtures/embedded/programs/overloads/a_type_parameter_is_one_variable_and_not_a_wildcard-01.wzi")
        )
    );
    assert!(
        codes(include_str!("fixtures/embedded/programs/overloads/a_type_parameter_is_one_variable_and_not_a_wildcard-03.wzi"))
            .is_empty(),
        "a function type is disjoint the same way"
    );
    // And a parameter that really does match still clashes.
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/overloads/a_type_parameter_is_one_variable_and_not_a_wildcard-04.wzi"
        )),
        vec!["duplicate-name"]
    );
}

#[test]
fn a_type_parameter_is_named_the_way_it_was_written() {
    // Design rule 3: a tool that says `T0` where the author wrote `Elem` is
    // reading something the IR lost. That applies to every message.
    let clash = session(include_str!(
        "fixtures/embedded/programs/overloads/a_type_parameter_is_named_the_way_it_was_written-01.wzi"
    ));
    let label = &clash.diagnostics().unwrap()[0].diagnostic.labels[0].message;
    assert!(label.contains("Elem"), "{label}");
    assert!(!label.contains("T0") && !label.contains("T,"), "{label}");

    let key = session(include_str!(
        "fixtures/embedded/programs/overloads/a_type_parameter_is_named_the_way_it_was_written-02.wzi"
    ));
    let message = &key.diagnostics().unwrap()[0].diagnostic.message;
    assert!(message.contains("Elem"), "{message}");
}

#[test]
fn finite_generic_receiver_shapes_are_disjoint() {
    let checked = session(include_str!(
        "fixtures/embedded/programs/overloads/finite_generic_receiver_shapes_are_disjoint-01.wzi"
    ));
    assert!(
        checked.diagnostics().unwrap().is_empty(),
        "{:?}",
        checked.diagnostics().unwrap()
    );
    assert_eq!(run(&checked), "1\n2\n");
    assert_eq!(run_tree(&checked), "1\n2\n");
}

#[test]
fn heap_receiver_arguments_share_one_variable() {
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/overloads/heap_receiver_arguments_share_one_variable-01.wzi"
        )),
        vec!["duplicate-name"]
    );
}

const LABELLED: &str = include_str!(
    "fixtures/embedded/programs/overloads/a_labelled_first_argument_still_picks_an_overload-01.wzi"
);

/// A label is the parameter's real name, and may be written anywhere.
///
/// Resolution keys on the first *parameter*, and the argument filling it is
/// not always the first one written. It used to refuse the call outright,
/// which contradicted [spec/05](../../../docs/spec/05-functions.md): labels
/// are the caller's choice, never a restriction.
#[test]
fn a_labelled_first_argument_still_picks_an_overload() {
    let session = session(LABELLED);
    let found = session.diagnostics().unwrap();
    assert!(found.is_empty(), "{found:?}");
    assert_eq!(run(&session), "a pixel 1\nb sound 440\nc pixel 3\n");
}

#[test]
fn a_label_that_names_no_first_parameter_is_reported() {
    let found = codes(include_str!(
        "fixtures/embedded/programs/overloads/a_label_that_names_no_first_parameter_is_reported-01.wzi"
    ));
    assert_eq!(found, vec!["ambiguous-name"]);
}

#[test]
fn an_overloaded_name_used_as_a_value_says_which_one_is_missing() {
    // Genuinely ambiguous: a value is one function, and there is no argument
    // to pick it by. The message used to call user functions built-in.
    let found = codes(&format!(
        "{SHAPES}\nfn main() uses io {{\n    let f = describe\n    print(f(1))\n}}\n"
    ));
    assert!(found.contains(&"ambiguous-name"), "{found:?}");
}

/// One mistake inside an overloaded call is one diagnostic.
///
/// Resolving the name infers the first argument, and checking the call
/// infers it again against the parameter it landed on. Both reported, so
/// everything wrong in that argument was said twice.
#[test]
fn a_mistake_inside_an_overloaded_argument_is_reported_once() {
    let found = codes(&format!(
        "{SHAPES}
fn main() uses io {{
    print(describe(Pixel(r: \"not an int\")))
}}
"
    ));
    assert_eq!(found, vec!["type-mismatch"]);
}

/// The same call means the same thing however its labels are ordered.
///
/// A label may be written anywhere ([spec/05](../../../docs/spec/05-functions.md)),
/// so `f(a: 1, b: true)` and `f(b: true, a: 1)` are one call. Taking the
/// first label in source order made them two different functions, quietly,
/// with no diagnostic, on a program that checked clean.
#[test]
fn labels_that_name_two_candidates_first_are_ambiguous() {
    let found = codes(include_str!(
        "fixtures/embedded/programs/overloads/labels_that_name_two_candidates_first_are_ambiguous-01.wzi"
    ));
    assert_eq!(found, vec!["ambiguous-call", "ambiguous-call"]);
}

/// Every argument is checked, whichever one the labels picked.
///
/// The cleanup loop skipped `args[0]` on the assumption it was the one
/// already inferred. A label can pick a later one, and then `args[0]` was
/// never looked at: an undefined name in it was reported or not depending on
/// the order the labels were written in.
#[test]
fn an_argument_a_label_did_not_pick_is_still_checked() {
    let found = codes(include_str!(
        "fixtures/embedded/programs/overloads/an_argument_a_label_did_not_pick_is_still_checked-01.wzi"
    ));
    assert!(found.contains(&"unknown-name"), "{found:?}");
}

/// What the resolution probe found is not kept, in any of the places the
/// checker keeps things.
///
/// Rolling back only the diagnostics left the lists that are read at the end:
/// a `???` inside an overloaded call's first argument was answered twice, and
/// so was a value with no text form.
#[test]
fn a_probe_leaves_nothing_behind() {
    let hole = codes(&format!(
        "{SHAPES}\nfn main() uses io {{\n    print(describe(Pixel(r: ???)))\n}}\n"
    ));
    assert_eq!(hole.iter().filter(|c| **c == "hole").count(), 1, "{hole:?}");

    let shown = codes(include_str!(
        "fixtures/embedded/programs/overloads/a_probe_leaves_nothing_behind-01.wzi"
    ));
    assert_eq!(
        shown.iter().filter(|c| **c == "not-displayable").count(),
        1,
        "{shown:?}"
    );
}

#[test]
fn a_marked_first_argument_is_not_a_second_complaint() {
    let found = codes(&format!(
        "{SHAPES}\nfn main() uses io {{\n    print(describe(nosuch()))\n}}\n"
    ));
    assert_eq!(found, vec!["unknown-name"]);
}

#[test]
fn a_field_holding_a_function_is_dot_callable() {
    const SOURCE: &str = include_str!(
        "fixtures/embedded/programs/overloads/a_field_holding_a_function_is_dot_callable-01.wzi"
    );
    let opened = session(SOURCE);
    assert!(
        opened.diagnostics().unwrap().is_empty(),
        "{:?}",
        opened.diagnostics().unwrap()
    );
    assert_eq!(run(&opened), "4\n");
}

#[test]
fn a_generic_callable_field_is_instantiated_at_the_call() {
    let opened = session(include_str!(
        "fixtures/embedded/programs/overloads/a_generic_callable_field_is_instantiated_at_the_call-01.wzi"
    ));
    assert!(
        opened.diagnostics().unwrap().is_empty(),
        "{:?}",
        opened.diagnostics().unwrap()
    );
    assert_eq!(run(&opened), "1\n");
}

#[test]
fn a_callable_field_and_ufcs_candidate_are_ambiguous() {
    const SOURCE: &str = include_str!(
        "fixtures/embedded/programs/overloads/a_callable_field_and_ufcs_candidate_are_ambiguous-01.wzi"
    );
    let opened = session(SOURCE);
    let found = opened.diagnostics().unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    let diagnostic = &found[0].diagnostic;
    assert_eq!(diagnostic.code, "ambiguous-call");
    assert!(diagnostic.message.contains("both a field of Handler"));
    assert_eq!(diagnostic.fixits.len(), 2);
    let field = wizc::diagnostics::apply(SOURCE, &diagnostic.fixits[0].edits)
        .unwrap()
        .unwrap();
    let function = wizc::diagnostics::apply(SOURCE, &diagnostic.fixits[1].edits)
        .unwrap()
        .unwrap();
    assert!(field.contains("(h.f)(3)"), "{field}");
    assert!(function.contains("f(h, 3)"), "{function}");
    assert!(session(&field).diagnostics().unwrap().is_empty());
    assert!(session(&function).diagnostics().unwrap().is_empty());
}

#[test]
fn callable_field_fixes_preserve_multiline_argument_comments() {
    const SOURCE: &str = include_str!(
        "fixtures/embedded/programs/overloads/callable_field_fixes_preserve_multiline_argument_comments-01.wzi"
    );
    let opened = session(SOURCE);
    let found = opened.diagnostics().unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    let diagnostic = &found[0].diagnostic;
    assert_eq!(diagnostic.code, "ambiguous-call");
    assert_eq!(diagnostic.fixits.len(), 2, "{diagnostic:?}");
    assert!(
        diagnostic
            .fixits
            .iter()
            .all(|fix| { fix.applicability == wizc::diagnostics::Applicability::MaybeIncorrect })
    );

    let field = wizc::diagnostics::apply(SOURCE, &diagnostic.fixits[0].edits)
        .unwrap()
        .unwrap();
    let function = wizc::diagnostics::apply(SOURCE, &diagnostic.fixits[1].edits)
        .unwrap()
        .unwrap();
    assert_eq!(field, SOURCE.replacen("handler.f(", "(handler.f)(", 1));
    assert_eq!(function, SOURCE.replacen("handler.f(", "f(handler,", 1));
    assert!(session(&field).diagnostics().unwrap().is_empty(), "{field}");
    assert!(
        session(&function).diagnostics().unwrap().is_empty(),
        "{function}"
    );
}

#[test]
fn later_resource_flow_does_not_disambiguate_a_callable_field() {
    const SOURCE: &str = include_str!(
        "fixtures/embedded/programs/overloads/later_resource_flow_does_not_disambiguate_a_callable_field-01.wzi"
    );
    let opened = session(SOURCE);
    let found = opened.diagnostics().unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    let diagnostic = &found[0].diagnostic;
    assert_eq!(diagnostic.code, "ambiguous-call");
    assert_eq!(diagnostic.fixits.len(), 2, "{diagnostic:?}");
    assert!(
        diagnostic
            .fixits
            .iter()
            .all(|fix| fix.applicability == wizc::diagnostics::Applicability::MaybeIncorrect)
    );

    let field = wizc::diagnostics::apply(SOURCE, &diagnostic.fixits[0].edits)
        .unwrap()
        .unwrap();
    let function = wizc::diagnostics::apply(SOURCE, &diagnostic.fixits[1].edits)
        .unwrap()
        .unwrap();
    let field = session(&field);
    let function = session(&function);
    assert!(
        field.diagnostics().unwrap().is_empty(),
        "{:?}",
        field.diagnostics().unwrap()
    );
    assert_eq!(run(&field), "4\n");
    assert_eq!(run_tree(&field), "4\n");
    let function_codes: Vec<_> = function
        .diagnostics()
        .unwrap()
        .iter()
        .map(|entry| entry.diagnostic.code)
        .collect();
    assert_eq!(function_codes, vec!["use-after-move"]);
}

#[test]
fn a_callable_field_wins_when_ufcs_has_wrong_arity() {
    let opened = session(include_str!(
        "fixtures/embedded/programs/overloads/a_callable_field_wins_when_ufcs_has_wrong_arity-01.wzi"
    ));
    assert!(
        opened.diagnostics().unwrap().is_empty(),
        "{:?}",
        opened.diagnostics().unwrap()
    );
    assert_eq!(run(&opened), "4\n");
}

#[test]
fn argument_types_make_each_interpretation_win_in_its_direction() {
    let field = session(include_str!(
        "fixtures/embedded/programs/overloads/a_callable_field_wins_when_ufcs_argument_type_is_wrong-01.wzi"
    ));
    assert!(
        field.diagnostics().unwrap().is_empty(),
        "{:?}",
        field.diagnostics().unwrap()
    );
    assert_eq!(run(&field), "4\n");
    assert_eq!(run_tree(&field), "4\n");

    let ufcs = session(include_str!(
        "fixtures/embedded/programs/overloads/ufcs_wins_when_callable_field_argument_type_is_wrong-01.wzi"
    ));
    assert!(
        ufcs.diagnostics().unwrap().is_empty(),
        "{:?}",
        ufcs.diagnostics().unwrap()
    );
    assert_eq!(run(&ufcs), "13\n");
    assert_eq!(run_tree(&ufcs), "13\n");
}

#[test]
fn a_delayed_generic_bound_is_part_of_ufcs_viability() {
    let opened = session(include_str!(
        "fixtures/embedded/programs/overloads/a_generic_ufcs_bound_failure_leaves_the_callable_field-01.wzi"
    ));
    assert!(
        opened.diagnostics().unwrap().is_empty(),
        "{:?}",
        opened.diagnostics().unwrap()
    );
    assert_eq!(run(&opened), "7\n");
    assert_eq!(run_tree(&opened), "7\n");
}

#[test]
fn generic_ufcs_arguments_share_one_unification_transaction() {
    let opened = session(include_str!(
        "fixtures/embedded/programs/overloads/generic_ufcs_arguments_share_one_inference_transaction-01.wzi"
    ));
    assert!(
        opened.diagnostics().unwrap().is_empty(),
        "{:?}",
        opened.diagnostics().unwrap()
    );
    assert_eq!(run(&opened), "7\n");
    assert_eq!(run_tree(&opened), "7\n");
}

#[test]
fn an_inout_ufcs_receiver_must_be_a_mutable_exclusive_place() {
    let immutable = session(include_str!(
        "fixtures/embedded/programs/overloads/an_immutable_receiver_rejects_only_the_inout_ufcs_candidate-01.wzi"
    ));
    assert!(
        immutable.diagnostics().unwrap().is_empty(),
        "{:?}",
        immutable.diagnostics().unwrap()
    );
    assert_eq!(run(&immutable), "4\n");
    assert_eq!(run_tree(&immutable), "4\n");

    // Arguments are evaluated before exclusive access begins, so an argument
    // that reads the receiver no longer rules the `inout` candidate out.
    let both = session(include_str!(
        "fixtures/embedded/programs/overloads/an_argument_that_reads_the_receiver_leaves_both_candidates_viable-01.wzi"
    ));
    let codes: Vec<_> = both
        .diagnostics()
        .unwrap()
        .into_iter()
        .map(|found| found.diagnostic.code)
        .collect();
    assert_eq!(codes, ["ambiguous-call"]);
}

#[test]
fn a_failed_field_probe_leaks_no_escaping_capture_state() {
    let opened = session(include_str!(
        "fixtures/embedded/programs/overloads/a_failed_escaping_field_probe_leaves_a_nonescaping_ufcs_closure_intact-01.wzi"
    ));
    assert!(
        opened.diagnostics().unwrap().is_empty(),
        "{:?}",
        opened.diagnostics().unwrap()
    );
    assert_eq!(run(&opened), "1 1\n");
    assert_eq!(run_tree(&opened), "1 1\n");
}

#[test]
fn ambiguity_keeps_shared_context_for_an_unannotated_closure() {
    const SOURCE: &str = include_str!(
        "fixtures/embedded/programs/overloads/an_ambiguous_unannotated_closure_uses_the_shared_argument_context-01.wzi"
    );
    let opened = session(SOURCE);
    let found = opened.diagnostics().unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    let diagnostic = &found[0].diagnostic;
    assert_eq!(diagnostic.code, "ambiguous-call");
    assert_eq!(diagnostic.fixits.len(), 2, "{diagnostic:?}");

    let field = wizc::diagnostics::apply(SOURCE, &diagnostic.fixits[0].edits)
        .unwrap()
        .unwrap();
    let function = wizc::diagnostics::apply(SOURCE, &diagnostic.fixits[1].edits)
        .unwrap()
        .unwrap();
    let field = session(&field);
    let function = session(&function);
    assert!(
        field.diagnostics().unwrap().is_empty(),
        "{:?}",
        field.diagnostics().unwrap()
    );
    assert!(
        function.diagnostics().unwrap().is_empty(),
        "{:?}",
        function.diagnostics().unwrap()
    );
    assert_eq!(run(&field), "2\n");
    assert_eq!(run(&function), "1\n");
}

#[test]
fn return_only_bounds_do_not_disambiguate_a_dot_call() {
    const SOURCE: &str = include_str!(
        "fixtures/embedded/programs/overloads/return_only_bounds_do_not_disambiguate_a_dot_call-01.wzi"
    );
    let opened = session(SOURCE);
    let found = opened.diagnostics().unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    let diagnostic = &found[0].diagnostic;
    assert_eq!(diagnostic.code, "ambiguous-call");
    assert_eq!(diagnostic.fixits.len(), 2, "{diagnostic:?}");

    let field = wizc::diagnostics::apply(SOURCE, &diagnostic.fixits[0].edits)
        .unwrap()
        .unwrap();
    let function = wizc::diagnostics::apply(SOURCE, &diagnostic.fixits[1].edits)
        .unwrap()
        .unwrap();
    let field = session(&field);
    assert!(
        field.diagnostics().unwrap().is_empty(),
        "{:?}",
        field.diagnostics().unwrap()
    );
    assert_eq!(run(&field), "1.5\n");
    assert_eq!(run_tree(&field), "1.5\n");
    assert_eq!(codes(&function), vec!["missing-bound"]);
}

#[test]
fn an_unconstrained_candidate_return_is_potentially_viable() {
    const SOURCE: &str = include_str!(
        "fixtures/embedded/programs/overloads/an_unconstrained_candidate_return_remains_potentially_viable-01.wzi"
    );
    let opened = session(SOURCE);
    let found = opened.diagnostics().unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    let diagnostic = &found[0].diagnostic;
    assert_eq!(diagnostic.code, "ambiguous-call");
    assert_eq!(diagnostic.fixits.len(), 2, "{diagnostic:?}");

    let field = wizc::diagnostics::apply(SOURCE, &diagnostic.fixits[0].edits)
        .unwrap()
        .unwrap();
    let function = wizc::diagnostics::apply(SOURCE, &diagnostic.fixits[1].edits)
        .unwrap()
        .unwrap();
    let field = session(&field);
    assert!(
        field.diagnostics().unwrap().is_empty(),
        "{:?}",
        field.diagnostics().unwrap()
    );
    assert_eq!(run(&field), "3\n");
    assert_eq!(run_tree(&field), "3\n");
    assert_eq!(codes(&function), vec!["cannot-infer"]);
}

#[test]
fn a_later_argument_can_settle_a_shared_outer_expected_type() {
    const SOURCE: &str = include_str!(
        "fixtures/embedded/programs/overloads/a_later_argument_can_settle_a_shared_outer_expected_type-01.wzi"
    );
    let opened = session(SOURCE);
    let found = opened.diagnostics().unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    let diagnostic = &found[0].diagnostic;
    assert_eq!(diagnostic.code, "ambiguous-call");
    assert_eq!(diagnostic.fixits.len(), 2, "{diagnostic:?}");

    let field = wizc::diagnostics::apply(SOURCE, &diagnostic.fixits[0].edits)
        .unwrap()
        .unwrap();
    let function = wizc::diagnostics::apply(SOURCE, &diagnostic.fixits[1].edits)
        .unwrap()
        .unwrap();
    let field = session(&field);
    let function = session(&function);
    assert!(
        field.diagnostics().unwrap().is_empty(),
        "{:?}",
        field.diagnostics().unwrap()
    );
    assert!(
        function.diagnostics().unwrap().is_empty(),
        "{:?}",
        function.diagnostics().unwrap()
    );
    assert_eq!(run(&field), "[3]\n");
    assert_eq!(run_tree(&field), "[3]\n");
    assert_eq!(run(&function), "[]\n");
    assert_eq!(run_tree(&function), "[]\n");
}

#[test]
fn shared_result_context_never_resolves_collisions_by_source_order() {
    let forward = codes(include_str!(
        "fixtures/embedded/programs/overloads/shared_result_context_does_not_resolve_collisions_in_source_order-01.wzi"
    ));
    let reversed = codes(include_str!(
        "fixtures/embedded/programs/overloads/shared_result_context_does_not_resolve_collisions_in_source_order-02.wzi"
    ));
    assert_eq!(forward, vec!["ambiguous-call", "ambiguous-call"]);
    assert_eq!(reversed, forward);
}

#[test]
fn parent_shape_and_finish_obligations_do_not_disambiguate_inputs() {
    const NUMERIC: &str = include_str!(
        "fixtures/embedded/programs/overloads/a_numeric_parent_does_not_disambiguate_callable_inputs-01.wzi"
    );
    let numeric = session(NUMERIC);
    let found = numeric.diagnostics().unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    let ambiguity = &found[0].diagnostic;
    assert_eq!(ambiguity.code, "ambiguous-call");
    let field = wizc::diagnostics::apply(NUMERIC, &ambiguity.fixits[0].edits)
        .unwrap()
        .unwrap();
    let function = wizc::diagnostics::apply(NUMERIC, &ambiguity.fixits[1].edits)
        .unwrap()
        .unwrap();
    let field = session(&field);
    assert!(
        field.diagnostics().unwrap().is_empty(),
        "{:?}",
        field.diagnostics().unwrap()
    );
    assert_eq!(run(&field), "-3\n");
    assert_eq!(codes(&function), vec!["numeric-op"]);

    const BOUND: &str = include_str!(
        "fixtures/embedded/programs/overloads/an_outer_bound_does_not_disambiguate_callable_inputs-01.wzi"
    );
    let bound = session(BOUND);
    let found = bound.diagnostics().unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    let ambiguity = &found[0].diagnostic;
    assert_eq!(ambiguity.code, "ambiguous-call");
    let field = wizc::diagnostics::apply(BOUND, &ambiguity.fixits[0].edits)
        .unwrap()
        .unwrap();
    let function = wizc::diagnostics::apply(BOUND, &ambiguity.fixits[1].edits)
        .unwrap()
        .unwrap();
    assert!(session(&field).diagnostics().unwrap().is_empty(), "{field}");
    assert_eq!(codes(&function), vec!["missing-bound"]);

    const FORMAT: &str = include_str!(
        "fixtures/embedded/programs/overloads/a_format_requirement_does_not_disambiguate_callable_inputs-01.wzi"
    );
    let formatted = session(FORMAT);
    let found = formatted.diagnostics().unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    let ambiguity = &found[0].diagnostic;
    assert_eq!(ambiguity.code, "ambiguous-call");
    let field = wizc::diagnostics::apply(FORMAT, &ambiguity.fixits[0].edits)
        .unwrap()
        .unwrap();
    let function = wizc::diagnostics::apply(FORMAT, &ambiguity.fixits[1].edits)
        .unwrap()
        .unwrap();
    let field = session(&field);
    assert!(
        field.diagnostics().unwrap().is_empty(),
        "{:?}",
        field.diagnostics().unwrap()
    );
    assert_eq!(run(&field), "f\n");
    assert_eq!(codes(&function), vec!["bad-format-for-type"]);
}

#[test]
fn optional_result_context_does_not_disambiguate_inputs() {
    let opened = session(include_str!(
        "fixtures/embedded/programs/overloads/optional_result_context_does_not_disambiguate_inputs-01.wzi"
    ));
    let found = opened.diagnostics().unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].diagnostic.code, "ambiguous-call");
}

#[test]
fn a_local_ufcs_function_shadows_a_matching_builtin_in_both_spellings() {
    let opened = session(include_str!(
        "fixtures/embedded/programs/overloads/a_local_ufcs_function_shadows_a_matching_builtin-01.wzi"
    ));
    assert!(
        opened.diagnostics().unwrap().is_empty(),
        "{:?}",
        opened.diagnostics().unwrap()
    );
    assert_eq!(run(&opened), "99\n");
    assert_eq!(run_tree(&opened), "99\n");
}

#[test]
fn a_marked_argument_makes_neither_interpretation_viable() {
    let found = codes(include_str!(
        "fixtures/embedded/templates/overloads/a_missing_expression_makes_neither_callable_interpretation_viable-01.wzi"
    ));
    assert_eq!(found, vec!["expected-expression"]);
}

#[test]
fn a_typed_hole_keeps_both_callable_interpretations_viable() {
    let opened = session(include_str!(
        "fixtures/embedded/programs/overloads/a_typed_hole_keeps_both_callable_interpretations_viable-01.wzi"
    ));
    let found = opened.diagnostics().unwrap();
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(
        found
            .iter()
            .any(|entry| entry.diagnostic.code == "ambiguous-call"),
        "{found:?}"
    );
    let hole = found
        .iter()
        .find(|entry| entry.diagnostic.code == "hole")
        .expect("the typed hole remains reportable");
    assert!(
        hole.diagnostic
            .message
            .starts_with("nothing here says what `???` should be"),
        "{hole:?}"
    );
    assert!(!hole.diagnostic.message.contains("Int"), "{hole:?}");

    let reordered = session(include_str!(
        "fixtures/embedded/programs/overloads/a_typed_hole_in_an_ambiguity_has_no_candidate_context-01.wzi"
    ));
    let reordered_diagnostics = reordered.diagnostics().unwrap();
    let reordered_hole = reordered_diagnostics
        .iter()
        .find(|entry| entry.diagnostic.code == "hole")
        .expect("the reordered collision's typed hole");
    assert_eq!(reordered_hole.diagnostic.message, hole.diagnostic.message);
}

#[test]
fn an_ambiguous_closure_pattern_leaves_no_candidate_tables() {
    let opened = session(include_str!(
        "fixtures/embedded/programs/overloads/an_ambiguous_closure_pattern_leaves_no_candidate_tables-01.wzi"
    ));
    let found = opened.diagnostics().unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].diagnostic.code, "ambiguous-call");
    let ast = opened.modules[0].ast();
    let variant = ast
        .pats
        .iter()
        .position(|pat| {
            matches!(
                &pat.kind,
                wizc::ast::PatKind::Path { segments, .. }
                    if segments.first().is_some_and(|name| name.text == "One")
            )
        })
        .expect("the closure's variant pattern");
    assert!(
        !opened.checked.module_tables()[0]
            .pat_res
            .contains_key(&wizc::ast::PatId(variant as u32)),
        "a rejected candidate left pattern resolution behind: {:?}",
        opened.checked.module_tables()[0].pat_res
    );
}

#[test]
fn nested_callable_probes_restore_each_input_context() {
    const SOURCE: &str = include_str!(
        "fixtures/embedded/programs/overloads/nested_callable_probes_restore_each_context-01.wzi"
    );
    let opened = session(SOURCE);
    let found = opened.diagnostics().unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    let diagnostic = &found[0].diagnostic;
    assert_eq!(diagnostic.code, "ambiguous-call");
    assert_eq!(diagnostic.fixits.len(), 2, "{diagnostic:?}");

    let field = wizc::diagnostics::apply(SOURCE, &diagnostic.fixits[0].edits)
        .unwrap()
        .unwrap();
    let function = wizc::diagnostics::apply(SOURCE, &diagnostic.fixits[1].edits)
        .unwrap()
        .unwrap();
    let field_opened = session(&field);
    let function_opened = session(&function);
    let field_diagnostics = field_opened.diagnostics().unwrap();
    let function_diagnostics = function_opened.diagnostics().unwrap();
    assert_eq!(field_diagnostics.len(), 1, "{field_diagnostics:?}");
    assert_eq!(function_diagnostics.len(), 1, "{function_diagnostics:?}");
    assert_eq!(field_diagnostics[0].diagnostic.code, "ambiguous-call");
    assert_eq!(function_diagnostics[0].diagnostic.code, "ambiguous-call");

    let field = wizc::diagnostics::apply(&field, &field_diagnostics[0].diagnostic.fixits[0].edits)
        .unwrap()
        .unwrap();
    let function = wizc::diagnostics::apply(
        &function,
        &function_diagnostics[0].diagnostic.fixits[1].edits,
    )
    .unwrap()
    .unwrap();
    let field = session(&field);
    let function = session(&function);
    assert!(
        field.diagnostics().unwrap().is_empty(),
        "{:?}",
        field.diagnostics().unwrap()
    );
    assert!(
        function.diagnostics().unwrap().is_empty(),
        "{:?}",
        function.diagnostics().unwrap()
    );
    assert_eq!(run(&field), "4\n");
    assert_eq!(run_tree(&field), "4\n");
    assert_eq!(run(&function), "20\n");
    assert_eq!(run_tree(&function), "20\n");
}

#[test]
fn nested_collisions_are_candidate_neutral_boundaries() {
    let used = session(include_str!(
        "fixtures/embedded/programs/overloads/an_ambiguous_argument_still_uses_its_local-01.wzi"
    ));
    let found = used.diagnostics().unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].diagnostic.code, "ambiguous-call");

    let nested = session(include_str!(
        "fixtures/embedded/programs/overloads/nested_collisions_are_potential_inside_candidate_probes-01.wzi"
    ));
    let found = nested.diagnostics().unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].diagnostic.code, "ambiguous-call");
    assert!(
        found[0]
            .diagnostic
            .message
            .starts_with("`f` is both a field of Outer"),
        "{found:?}"
    );

    let missing = codes(include_str!(
        "fixtures/embedded/templates/overloads/a_missing_nested_collision_is_not_potential-01.wzi"
    ));
    assert_eq!(missing, vec!["expected-expression"]);

    let missing_sibling = codes(include_str!(
        "fixtures/embedded/templates/overloads/a_missing_sibling_overrides_a_nested_potential-01.wzi"
    ));
    assert_eq!(missing_sibling, vec!["expected-expression"]);
}

#[test]
fn structural_input_recovery_is_total_and_scope_aware() {
    let hidden_use = codes(include_str!(
        "fixtures/embedded/programs/overloads/an_ambiguous_nested_input_recovers_a_hidden_local_use-01.wzi"
    ));
    assert_eq!(hidden_use, vec!["ambiguous-call"]);

    let block_shadow = codes(include_str!(
        "fixtures/embedded/programs/overloads/an_ambiguous_input_block_keeps_shadowed_outer_local_unused-01.wzi"
    ));
    assert_eq!(block_shadow, vec!["unused-binding", "ambiguous-call"]);

    let closure_shadow = codes(include_str!(
        "fixtures/embedded/programs/overloads/an_ambiguous_input_closure_keeps_shadowed_outer_local_unused-01.wzi"
    ));
    assert_eq!(closure_shadow, vec!["unused-binding", "ambiguous-call"]);

    let hidden_missing = codes(include_str!(
        "fixtures/embedded/templates/overloads/a_hidden_missing_input_still_dominates_callable_probes-01.wzi"
    ));
    assert_eq!(hidden_missing, vec!["expected-expression"]);
}

#[test]
fn structural_resource_shapes_remain_overload_candidates() {
    let opened = session(include_str!(
        "fixtures/embedded/programs/overloads/illegal_resource_shapes_stay_definitive_under_potential_closure_inputs-01.wzi"
    ));
    let codes: Vec<_> = opened
        .diagnostics()
        .unwrap()
        .iter()
        .map(|diagnostic| diagnostic.diagnostic.code)
        .collect();
    assert_eq!(codes, vec!["ambiguous-call", "ambiguous-call"]);
}

#[test]
fn a_nested_collision_stays_potential_through_a_numeric_parent() {
    const SOURCE: &str = include_str!(
        "fixtures/embedded/programs/overloads/a_nested_collision_is_potential_through_a_numeric_parent-01.wzi"
    );
    let opened = session(SOURCE);
    let found = opened.diagnostics().unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    let diagnostic = &found[0].diagnostic;
    assert_eq!(diagnostic.code, "ambiguous-call");
    assert!(
        diagnostic
            .message
            .starts_with("`apply` is both a field of Outer"),
        "{diagnostic:?}"
    );
    assert_eq!(diagnostic.fixits.len(), 2, "{diagnostic:?}");

    let field = wizc::diagnostics::apply(SOURCE, &diagnostic.fixits[0].edits)
        .unwrap()
        .unwrap();
    let function = wizc::diagnostics::apply(SOURCE, &diagnostic.fixits[1].edits)
        .unwrap()
        .unwrap();
    let field = session(&field);
    let function = session(&function);
    assert!(
        field.diagnostics().unwrap().is_empty(),
        "{:?}",
        field.diagnostics().unwrap()
    );
    assert!(
        function.diagnostics().unwrap().is_empty(),
        "{:?}",
        function.diagnostics().unwrap()
    );
    assert_eq!(run(&field), "-3\n");
    assert_eq!(run_tree(&field), "-3\n");
    assert_eq!(run(&function), "-20\n");
    assert_eq!(run_tree(&function), "-20\n");

    const GENERIC_SOURCE: &str = include_str!(
        "fixtures/embedded/programs/overloads/a_nested_collision_taints_an_unresolved_closure_return-01.wzi"
    );
    let generic = session(GENERIC_SOURCE);
    let found = generic.diagnostics().unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    let diagnostic = &found[0].diagnostic;
    assert_eq!(diagnostic.code, "ambiguous-call");
    assert_eq!(diagnostic.fixits.len(), 2, "{diagnostic:?}");
    let field = wizc::diagnostics::apply(GENERIC_SOURCE, &diagnostic.fixits[0].edits)
        .unwrap()
        .unwrap();
    let function = wizc::diagnostics::apply(GENERIC_SOURCE, &diagnostic.fixits[1].edits)
        .unwrap()
        .unwrap();
    let field = session(&field);
    let function = session(&function);
    assert!(
        field.diagnostics().unwrap().is_empty(),
        "{:?}",
        field.diagnostics().unwrap()
    );
    assert!(
        function.diagnostics().unwrap().is_empty(),
        "{:?}",
        function.diagnostics().unwrap()
    );
    assert_eq!(run(&field), "3\n");
    assert_eq!(run_tree(&field), "3\n");
    assert_eq!(run(&function), "20\n");
    assert_eq!(run_tree(&function), "20\n");
}

#[test]
fn independent_inputs_still_reject_a_candidate_with_a_potential_sibling() {
    let type_sibling = session(include_str!(
        "fixtures/embedded/programs/overloads/an_independent_sibling_type_rejects_a_potential_candidate-01.wzi"
    ));
    assert!(
        type_sibling.diagnostics().unwrap().is_empty(),
        "{:?}",
        type_sibling.diagnostics().unwrap()
    );
    assert_eq!(run(&type_sibling), "3\n");
    assert_eq!(run_tree(&type_sibling), "3\n");

    let reversed = session(include_str!(
        "fixtures/embedded/programs/overloads/an_independent_sibling_before_a_potential_argument_is_still_definitive-01.wzi"
    ));
    assert!(
        reversed.diagnostics().unwrap().is_empty(),
        "{:?}",
        reversed.diagnostics().unwrap()
    );
    assert_eq!(run(&reversed), "3\n");
    assert_eq!(run_tree(&reversed), "3\n");

    let ufcs = session(include_str!(
        "fixtures/embedded/programs/overloads/an_independent_sibling_type_can_leave_only_the_ufcs_candidate-01.wzi"
    ));
    assert!(
        ufcs.diagnostics().unwrap().is_empty(),
        "{:?}",
        ufcs.diagnostics().unwrap()
    );
    assert_eq!(run(&ufcs), "22\n");
    assert_eq!(run_tree(&ufcs), "22\n");

    let arity = session(include_str!(
        "fixtures/embedded/programs/overloads/an_independent_arity_error_rejects_a_potential_candidate-01.wzi"
    ));
    assert!(
        arity.diagnostics().unwrap().is_empty(),
        "{:?}",
        arity.diagnostics().unwrap()
    );
    assert_eq!(run(&arity), "3\n");
    assert_eq!(run_tree(&arity), "3\n");

    let label = session(include_str!(
        "fixtures/embedded/programs/overloads/an_independent_label_error_rejects_a_potential_candidate-01.wzi"
    ));
    assert!(
        label.diagnostics().unwrap().is_empty(),
        "{:?}",
        label.diagnostics().unwrap()
    );
    assert_eq!(run(&label), "22\n");
    assert_eq!(run_tree(&label), "22\n");

    let inout = session(include_str!(
        "fixtures/embedded/programs/overloads/an_independent_inout_error_rejects_a_potential_candidate-01.wzi"
    ));
    assert!(
        inout.diagnostics().unwrap().is_empty(),
        "{:?}",
        inout.diagnostics().unwrap()
    );
    assert_eq!(run(&inout), "3\n");
    assert_eq!(run_tree(&inout), "3\n");

    let bound = session(include_str!(
        "fixtures/embedded/programs/overloads/an_independent_bound_rejects_a_potential_candidate-01.wzi"
    ));
    assert!(
        bound.diagnostics().unwrap().is_empty(),
        "{:?}",
        bound.diagnostics().unwrap()
    );
    assert_eq!(run(&bound), "3\n");
    assert_eq!(run_tree(&bound), "3\n");
}

#[test]
fn nested_collision_depth_does_not_branch_candidate_probes() {
    const DEPTH: usize = 14;
    let mut nested = "1".to_string();
    for _ in 0..DEPTH {
        nested = format!("handler.f({nested})");
    }
    let source = format!(
        include_str!(
            "fixtures/embedded/templates/overloads/nested_collision_depth_does_not_branch_candidate_probes-01.wzi"
        ),
        nested = nested,
    );
    assert_eq!(codes(&source), vec!["ambiguous-call"]);
}

#[test]
fn a_uniquely_resolving_nested_collision_chain_stays_bounded() {
    fn check(depth: usize) -> std::time::Duration {
        let mut nested = "1".to_string();
        for _ in 0..depth {
            nested = format!("handler.f({nested}, 0)");
        }
        let source = format!(
            include_str!(
                "fixtures/embedded/templates/overloads/a_uniquely_resolving_nested_collision_chain-01.wzi"
            ),
            nested = nested,
        );
        let start = std::time::Instant::now();
        let opened = session(&source);
        let elapsed = start.elapsed();
        assert!(
            opened.diagnostics().unwrap().is_empty(),
            "{:?}",
            opened.diagnostics().unwrap()
        );
        elapsed
    }

    let fastest = |depth| (0..3).map(|_| check(depth)).min().unwrap();
    let small = fastest(10);
    let large = fastest(80);
    assert!(large < small * 6, "10 deep: {small:?}; 80 deep: {large:?}");

    let with_uses = |depth| {
        let binding =
            include_str!("fixtures/embedded/templates/overloads/a_unique_local_binding-01.wzi");
        let locals = (0..depth)
            .map(|index| binding.replace("{index}", &index.to_string()))
            .collect::<String>();
        let mut nested = "1".to_string();
        for index in (0..depth).rev() {
            nested = format!("handler.f(x{index}, {nested})");
        }
        let source = format!(
            include_str!(
                "fixtures/embedded/templates/overloads/a_uniquely_resolving_chain_uses_each_local-01.wzi"
            ),
            locals = locals,
            nested = nested,
        );
        let start = std::time::Instant::now();
        let opened = session(&source);
        let elapsed = start.elapsed();
        assert!(
            opened.diagnostics().unwrap().is_empty(),
            "{:?}",
            opened.diagnostics().unwrap()
        );
        elapsed
    };
    let small = (0..3).map(|_| with_uses(10)).min().unwrap();
    let large = (0..3).map(|_| with_uses(80)).min().unwrap();
    assert!(large < small * 6, "10 deep: {small:?}; 80 deep: {large:?}");
}

#[test]
fn a_wide_collision_input_is_checked_without_branching_or_suffix_replay() {
    let items = std::iter::repeat_n("inner.g(1)", 4096)
        .collect::<Vec<_>>()
        .join(", ");
    let source = format!(
        include_str!(
            "fixtures/embedded/templates/overloads/a_wide_collision_input_stays_bounded-01.wzi"
        ),
        items = items,
    );
    assert_eq!(codes(&source), vec!["ambiguous-call"]);
}

#[test]
fn a_nested_builtin_probe_commits_only_inside_its_parent() {
    let opened = session(include_str!(
        "fixtures/embedded/programs/overloads/a_nested_builtin_probe_commits_only_inside_its_parent-01.wzi"
    ));
    assert!(
        opened.diagnostics().unwrap().is_empty(),
        "{:?}",
        opened.diagnostics().unwrap()
    );
    assert_eq!(run(&opened), "2\n");
    assert_eq!(run_tree(&opened), "2\n");
}

#[test]
fn neither_viable_interpretation_uses_the_ordinary_ufcs_diagnostic() {
    let opened = session(include_str!(
        "fixtures/embedded/programs/overloads/neither_viable_interpretation_keeps_the_ordinary_ufcs_diagnostic-01.wzi"
    ));
    let found = opened.diagnostics().unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].diagnostic.code, "type-mismatch");
    assert!(found[0].diagnostic.message.contains("String"), "{found:?}");
}

#[test]
fn an_inout_ufcs_ambiguity_inserts_ref_in_its_function_fix() {
    const SOURCE: &str = include_str!(
        "fixtures/embedded/programs/overloads/an_inout_ufcs_ambiguity_has_two_compiling_fixes-01.wzi"
    );
    let opened = session(SOURCE);
    let found = opened.diagnostics().unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    let diagnostic = &found[0].diagnostic;
    assert_eq!(diagnostic.code, "ambiguous-call");
    assert_eq!(diagnostic.fixits.len(), 2, "{diagnostic:?}");

    let field = wizc::diagnostics::apply(SOURCE, &diagnostic.fixits[0].edits)
        .unwrap()
        .unwrap();
    let function = wizc::diagnostics::apply(SOURCE, &diagnostic.fixits[1].edits)
        .unwrap()
        .unwrap();
    assert!(field.contains("(handler.f)(3)"), "{field}");
    assert!(function.contains("f(&handler, 3)"), "{function}");

    let field = session(&field);
    let function = session(&function);
    assert!(
        field.diagnostics().unwrap().is_empty(),
        "{:?}",
        field.diagnostics().unwrap()
    );
    assert!(
        function.diagnostics().unwrap().is_empty(),
        "{:?}",
        function.diagnostics().unwrap()
    );
    assert_eq!(run(&field), "4\n");
    assert_eq!(run(&function), "14\n");
}

#[test]
fn a_callable_field_wins_when_ufcs_defaults_do_not_cover_required_arguments() {
    let opened = session(include_str!(
        "fixtures/embedded/programs/overloads/a_callable_field_wins_when_ufcs_defaults_do_not_cover_required_arguments-01.wzi"
    ));
    assert!(
        opened.diagnostics().unwrap().is_empty(),
        "{:?}",
        opened.diagnostics().unwrap()
    );
    assert_eq!(run(&opened), "4\n");
}

#[test]
fn neither_call_shape_keeps_the_ufcs_argument_diagnostic() {
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/overloads/neither_call_shape_keeps_the_ufcs_argument_diagnostic-01.wzi"
        )),
        vec!["missing-arg"]
    );
}

#[test]
fn labels_and_inout_select_ufcs_when_a_callable_field_cannot_take_them() {
    let labelled = session(include_str!(
        "fixtures/embedded/programs/overloads/a_label_disambiguates_a_callable_field_from_ufcs-01.wzi"
    ));
    assert!(
        labelled.diagnostics().unwrap().is_empty(),
        "{:?}",
        labelled.diagnostics().unwrap()
    );
    assert_eq!(run(&labelled), "13\n");

    let inout = session(include_str!(
        "fixtures/embedded/programs/overloads/an_inout_argument_disambiguates_a_callable_field_from_ufcs-01.wzi"
    ));
    assert!(
        inout.diagnostics().unwrap().is_empty(),
        "{:?}",
        inout.diagnostics().unwrap()
    );
    assert_eq!(run(&inout), "4\n");
}

#[test]
fn a_wrong_field_arity_leaves_only_ufcs() {
    let opened = session(include_str!(
        "fixtures/embedded/programs/overloads/a_wrong_field_arity_leaves_only_ufcs-01.wzi"
    ));
    assert!(
        opened.diagnostics().unwrap().is_empty(),
        "{:?}",
        opened.diagnostics().unwrap()
    );
    assert_eq!(run(&opened), "10\n");
}

#[test]
fn a_zero_argument_callable_field_ambiguity_has_exact_fixes() {
    const SOURCE: &str = include_str!(
        "fixtures/embedded/programs/overloads/a_zero_argument_callable_field_ambiguity_has_exact_fixes-01.wzi"
    );
    let opened = session(SOURCE);
    let found = opened.diagnostics().unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    let diagnostic = &found[0].diagnostic;
    assert_eq!(diagnostic.code, "ambiguous-call");
    assert_eq!(diagnostic.fixits.len(), 2, "{diagnostic:?}");

    let field = wizc::diagnostics::apply(SOURCE, &diagnostic.fixits[0].edits)
        .unwrap()
        .unwrap();
    let function = wizc::diagnostics::apply(SOURCE, &diagnostic.fixits[1].edits)
        .unwrap()
        .unwrap();
    assert!(field.contains("(handler.f)()"), "{field}");
    assert!(function.contains("f(handler)"), "{function}");
    assert!(session(&field).diagnostics().unwrap().is_empty(), "{field}");
    assert!(
        session(&function).diagnostics().unwrap().is_empty(),
        "{function}"
    );
}

#[test]
fn an_optional_callable_field_ambiguity_does_not_offer_a_false_fix() {
    let opened = session(include_str!(
        "fixtures/embedded/programs/overloads/an_optional_callable_field_ambiguity_does_not_offer_a_false_fix-01.wzi"
    ));
    let found = opened.diagnostics().unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    let diagnostic = &found[0].diagnostic;
    assert_eq!(diagnostic.code, "ambiguous-call");
    assert!(
        diagnostic
            .message
            .ends_with(". Choose one inside a `match` so `None` still short-circuits"),
        "{diagnostic:?}"
    );
    assert!(diagnostic.fixits.is_empty(), "{diagnostic:?}");
}

#[test]
fn a_noncallable_field_does_not_shadow_ufcs() {
    let opened = session(include_str!(
        "fixtures/embedded/programs/overloads/a_noncallable_field_does_not_shadow_ufcs-01.wzi"
    ));
    assert!(
        opened.diagnostics().unwrap().is_empty(),
        "{:?}",
        opened.diagnostics().unwrap()
    );
    assert_eq!(run(&opened), "5\n");
}

#[test]
fn callable_facts_describe_the_selected_overload_not_the_name_group() {
    let source = include_str!("fixtures/embedded/programs/queries/g053_callable_targets.wzi");
    let checked = session(source);
    assert!(!checked.checked.has_errors());
    for (needle, expected) in [
        ("choose(1)", Vec::<String>::new()),
        ("choose(\"body\")", vec!["io".to_string()]),
    ] {
        let hover = checked
            .hover("main.wzi", source.find(needle).unwrap() as u32)
            .unwrap()
            .unwrap();
        let facts = hover.callable.unwrap();
        assert_eq!(facts.inferred, expected);
        assert!(!facts.unknown);
    }
    let at = source.find("let number").unwrap() as u32;
    let choose = checked
        .symbols("main.wzi", at)
        .unwrap()
        .into_iter()
        .find(|symbol| symbol.name == "choose")
        .unwrap();
    assert!(choose.callable.unwrap().unknown);
}
