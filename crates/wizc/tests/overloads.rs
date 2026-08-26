//! One name, several functions — resolved on the first argument.
//!
//! [spec/05](../../../docs/spec/05-functions.md) always said a dot-call
//! resolves among in-scope functions whose *first parameter* matches, and that
//! two candidates with the same name *and matching first parameter* is the
//! error. The implementation was stricter; ADR-0037 §2 closed the gap.

use wizc::api::Session;
use wizc::project;

fn session(source: &str) -> Session {
    let modules = vec![project::analyze_source(
        "main",
        "main.wzi",
        source.to_string(),
    )];
    Session::from_modules(modules, 0)
}

/// Runs a checked session on the VM and returns what it printed.
fn run(session: &Session) -> String {
    let units: Vec<wizc::interp::ModuleUnit> = session
        .modules
        .iter()
        .map(|m| wizc::interp::ModuleUnit {
            name: m.name.clone(),
            path: m.path.clone(),
            source: &m.source,
            ast: &m.lowered.module,
        })
        .collect();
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

fn codes(source: &str) -> Vec<&'static str> {
    session(source)
        .diagnostics()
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
    let found = &session.diagnostics()[0].diagnostic;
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
    // widening one is a major version ([ADR-0034]) — so reserving headroom is
    // deliberate, and reporting it would be reporting the deliberate act. An
    // audit found the alternative (a warning) fought two other mechanisms:
    // `wzi fix` narrowed the clause back, and `--deny-warnings` failed CI.
    use wizc::diagnostics::Severity;
    let public = session(include_str!(
        "fixtures/embedded/programs/overloads/a_pub_clause_may_reserve_headroom-01.wzi"
    ));
    assert!(
        public.diagnostics().is_empty(),
        "{:?}",
        public.diagnostics()
    );

    // It stays visible where a reader looks for it, rather than vanishing.
    let row = public
        .effects()
        .into_iter()
        .find(|row| row.function == "sync")
        .expect("sync");
    assert!(row.effects.is_empty(), "it does nothing");
    assert_eq!(row.reserved, vec!["io".to_string()], "and reserves io");

    // A private clause has no compatibility to protect, so it is still wrong.
    let private = session(include_str!(
        "fixtures/embedded/programs/overloads/a_pub_clause_may_reserve_headroom-02.wzi"
    ));
    let found = &private.diagnostics()[0].diagnostic;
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
        let module = project::analyze_source("main", "main.wzi", source);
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
            project::analyze_source(name, &format!("{name}.wzi"), source.to_string())
        })
        .collect();
    Session::from_modules(modules, 0)
}

#[test]
fn a_qualified_call_resolves_inside_the_module_it_names() {
    // An adversarial audit found `m.f(x)` resolving among the *caller's*
    // candidates once `f` was overloaded — so a private local function, a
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
    let found = session.diagnostics();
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
    let found = session.diagnostics();
    assert_eq!(found[0].diagnostic.code, "no-overload");
    assert!(
        found[0].diagnostic.message.contains("in that module"),
        "{}",
        found[0].diagnostic.message
    );
}

#[test]
fn a_module_with_two_resources_can_have_both_consumed_from_outside() {
    // The use case ADR-0037 §2 exists for: `std.fs` needs a `FileHandle` and a
    // `Dir`. UFCS is module-local, so `fs.close(h)` is the only way a consumer
    // ends one — and it was the path the qualified-call bug broke.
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
    let found = session.diagnostics();
    assert!(found.is_empty(), "{found:?}");
    assert_eq!(run(&session), "closed file a.txt\nclosed dir /tmp\n");
}

#[test]
fn main_is_the_entry_point_so_there_is_one() {
    // Two `main`s with disjoint first parameters passed the overlap test, and
    // every consumer of `main` went through `sole_fn()` — so entry-point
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
            include_str!("fixtures/embedded/programs/overloads/a_type_parameter_is_one_variable_and_not_a_wildcard-02.wzi")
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
    let label = &clash.diagnostics()[0].diagnostic.labels[0].message;
    assert!(label.contains("Elem"), "{label}");
    assert!(!label.contains("T0") && !label.contains("T,"), "{label}");

    let key = session(include_str!(
        "fixtures/embedded/programs/overloads/a_type_parameter_is_named_the_way_it_was_written-02.wzi"
    ));
    let message = &key.diagnostics()[0].diagnostic.message;
    assert!(message.contains("Elem"), "{message}");
}

const LABELLED: &str = include_str!(
    "fixtures/embedded/programs/overloads/a_labelled_first_argument_still_picks_an_overload-01.wzi"
);

/// A label is the parameter's real name, and may be written anywhere.
///
/// Resolution keys on the first *parameter*, and the argument filling it is
/// not always the first one written. It used to refuse the call outright,
/// which contradicted [spec/05](../../../docs/spec/05-functions.md) — labels
/// are the caller's choice, never a restriction.
#[test]
fn a_labelled_first_argument_still_picks_an_overload() {
    let session = session(LABELLED);
    let found = session.diagnostics();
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
/// first label in source order made them two different functions — quietly,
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
        opened.diagnostics().is_empty(),
        "{:?}",
        opened.diagnostics()
    );
    assert_eq!(run(&opened), "4\n");
}

#[test]
fn a_generic_callable_field_is_instantiated_at_the_call() {
    let opened = session(include_str!(
        "fixtures/embedded/programs/overloads/a_generic_callable_field_is_instantiated_at_the_call-01.wzi"
    ));
    assert!(
        opened.diagnostics().is_empty(),
        "{:?}",
        opened.diagnostics()
    );
    assert_eq!(run(&opened), "1\n");
}

#[test]
fn a_callable_field_and_ufcs_candidate_are_ambiguous() {
    const SOURCE: &str = include_str!(
        "fixtures/embedded/programs/overloads/a_callable_field_and_ufcs_candidate_are_ambiguous-01.wzi"
    );
    let opened = session(SOURCE);
    let found = opened.diagnostics();
    assert_eq!(found.len(), 1, "{found:?}");
    let diagnostic = &found[0].diagnostic;
    assert_eq!(diagnostic.code, "ambiguous-call");
    assert!(diagnostic.message.contains("both a field of Handler"));
    assert_eq!(diagnostic.fixits.len(), 2);
    let field = wizc::diagnostics::apply(SOURCE, &diagnostic.fixits[0].edits).unwrap();
    let function = wizc::diagnostics::apply(SOURCE, &diagnostic.fixits[1].edits).unwrap();
    assert!(field.contains("(h.f)(3)"), "{field}");
    assert!(function.contains("f(h, 3)"), "{function}");
    assert!(session(&field).diagnostics().is_empty());
    assert!(session(&function).diagnostics().is_empty());
}

#[test]
fn an_optional_callable_field_ambiguity_does_not_offer_a_false_fix() {
    let opened = session(include_str!(
        "fixtures/embedded/programs/overloads/an_optional_callable_field_ambiguity_does_not_offer_a_false_fix-01.wzi"
    ));
    let found = opened.diagnostics();
    assert_eq!(found.len(), 1, "{found:?}");
    let diagnostic = &found[0].diagnostic;
    assert_eq!(diagnostic.code, "ambiguous-call");
    assert!(diagnostic.message.contains("inside a `match`"));
    assert!(diagnostic.fixits.is_empty(), "{diagnostic:?}");
}

#[test]
fn a_noncallable_field_does_not_shadow_ufcs() {
    let opened = session(include_str!(
        "fixtures/embedded/programs/overloads/a_noncallable_field_does_not_shadow_ufcs-01.wzi"
    ));
    assert!(
        opened.diagnostics().is_empty(),
        "{:?}",
        opened.diagnostics()
    );
    assert_eq!(run(&opened), "5\n");
}
