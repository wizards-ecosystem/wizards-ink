//! What an adversarial audit found the query API answering wrongly.
//!
//! Every case here is a question an editor asks constantly, and every one of
//! them used to come back with the wrong answer, a surprising one, or none.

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

/// The byte offset of the `n`th occurrence of a needle.
fn nth(source: &str, needle: &str, n: usize) -> u32 {
    source
        .match_indices(needle)
        .nth(n)
        .unwrap_or_else(|| panic!("`{needle}` #{n}"))
        .0 as u32
}

const PROGRAM: &str = include_str!("fixtures/embedded/programs/queries/nth-01.wzi");

#[test]
fn hovering_a_binding_declaration_answers_about_the_binding() {
    // The commonest hover there is: the name in a `let`. It used to report the
    // whole enclosing block, with type `()`.
    let session = session(PROGRAM);
    let at = nth(PROGRAM, "let u = ", 0) + 4;
    let hover = session.hover("main.wzi", at).expect("a hover");
    assert_eq!(hover.what, "binding");
    assert_eq!(hover.ty.as_deref(), Some("User"));
}

#[test]
fn a_tuple_binding_has_a_type_and_not_a_variable() {
    let session = session(PROGRAM);
    let at = nth(PROGRAM, "(low, high)", 0) + 1;
    assert_eq!(session.type_at("main.wzi", at).as_deref(), Some("Int"));
    let names: Vec<(String, String)> = session
        .symbols("main.wzi", nth(PROGRAM, "let n = shade", 0))
        .into_iter()
        .filter(|s| s.name == "low" || s.name == "high")
        .map(|s| (s.name, s.ty.expect("every binding has a type")))
        .collect();
    assert_eq!(
        names,
        vec![
            ("high".to_string(), "Int".to_string()),
            ("low".to_string(), "Int".to_string()),
        ]
    );
}

#[test]
fn a_shadow_wins_where_it_shadows() {
    let session = session(PROGRAM);
    let inside = nth(PROGRAM, "print(x)", 0) + 6;
    let shadow = session
        .symbols("main.wzi", inside)
        .into_iter()
        .find(|s| s.name == "x")
        .expect("x");
    assert_eq!(shadow.ty.as_deref(), Some("String"));
    // And the outer one is what is visible after the inner scope closes.
    let after = nth(PROGRAM, "let (low, high)", 0);
    let outer = session
        .symbols("main.wzi", after)
        .into_iter()
        .find(|s| s.name == "x")
        .expect("x");
    assert_eq!(outer.ty.as_deref(), Some("Int"));
}

#[test]
fn a_binding_is_not_in_scope_inside_its_own_initializer() {
    let source = include_str!(
        "fixtures/embedded/programs/queries/a_binding_is_not_in_scope_inside_its_own_initializer-01.wzi"
    );
    let session = session(source);
    let at = nth(source, "= y", 0) + 2;
    assert!(
        !session
            .symbols("main.wzi", at)
            .iter()
            .any(|s| s.name == "y"),
        "the checker calls this an unknown name, and so must the query"
    );
}

#[test]
fn a_type_is_nameable_too() {
    let session = session(PROGRAM);
    let symbols = session.symbols("main.wzi", nth(PROGRAM, "let u = ", 0));
    assert!(
        symbols
            .iter()
            .any(|s| s.name == "User" && s.kind == wizc::api::SymbolKind::Struct),
        "completion has to be able to offer a constructor"
    );
}

#[test]
fn bare_variants_are_symbols_with_value_and_constructor_types() {
    let source =
        include_str!("fixtures/embedded/programs/queries/bare_variants_are_queryable-01.wzi");
    let session = session(source);
    assert!(
        session.diagnostics().is_empty(),
        "{:?}",
        session.diagnostics()
    );

    let symbols = session.symbols("main.wzi", nth(source, "if red", 0));
    let red = symbols
        .iter()
        .find(|symbol| symbol.name == "Red")
        .expect("Red");
    assert!(red.kind == wizc::api::SymbolKind::Variant);
    assert_eq!(red.ty.as_deref(), Some("Color"));
    let rgb = symbols
        .iter()
        .find(|symbol| symbol.name == "Rgb")
        .expect("Rgb");
    assert!(rgb.kind == wizc::api::SymbolKind::Variant);
    assert_eq!(rgb.ty.as_deref(), Some("fn(Int) -> Color"));

    let red_value = nth(source, "Red", 1) + 1;
    let hover = session.hover("main.wzi", red_value).expect("value hover");
    assert_eq!(hover.what, "Color.Red");
    assert_eq!(hover.ty.as_deref(), Some("Color"));
    assert_eq!(
        session
            .definition("main.wzi", red_value)
            .map(|location| location.start.line),
        Some(0)
    );

    let red_pattern = nth(source, "Red", 2) + 1;
    let hover = session
        .hover("main.wzi", red_pattern)
        .expect("pattern hover");
    assert_eq!(hover.what, "Color.Red");
    assert_eq!(hover.ty.as_deref(), Some("Color"));
    assert_eq!(
        session
            .definition("main.wzi", red_pattern)
            .map(|location| location.start.line),
        Some(0)
    );
}

#[test]
fn a_direct_calls_callee_has_an_answer() {
    let session = session(PROGRAM);
    let at = nth(PROGRAM, "shade(true)", 0) + 1;
    assert_eq!(
        session.type_at("main.wzi", at).as_deref(),
        Some("fn(Bool) -> Int")
    );
    let hover = session.hover("main.wzi", at).expect("a hover");
    assert_eq!(hover.what, "fn shade");
}

#[test]
fn callable_field_queries_use_the_instantiated_type() {
    let source = include_str!(
        "fixtures/embedded/programs/queries/callable_field_queries_use_the_instantiated_type-01.wzi"
    );
    let session = session(source);
    assert!(
        session.diagnostics().is_empty(),
        "{:?}",
        session.diagnostics()
    );

    for (needle, ty) in [
        ("number.make()", "fn() -> Int"),
        ("maybe?.make()", "fn() -> String"),
    ] {
        let at = nth(source, needle, 0) + needle.find("make").unwrap() as u32;
        assert_eq!(session.type_at("main.wzi", at).as_deref(), Some(ty));
        let hover = session.hover("main.wzi", at).expect("a field hover");
        assert_eq!(hover.what, "field Factory.make");
        assert_eq!(hover.ty.as_deref(), Some(ty));
        let definition = session
            .definition("main.wzi", at)
            .expect("the field declaration");
        assert_eq!((definition.start.line, definition.start.column), (1, 4));
        assert_eq!((definition.end.line, definition.end.column), (1, 8));
    }
}

#[test]
fn a_constructor_has_one_as_well() {
    let session = session(PROGRAM);
    let at = nth(PROGRAM, "User(id: 7", 0) + 1;
    let hover = session.hover("main.wzi", at).expect("a hover");
    assert_eq!(hover.what, "struct User");
    assert_eq!(
        session.definition("main.wzi", at).map(|at| at.start.line),
        Some(0)
    );
}

#[test]
fn a_jump_lands_on_the_name_not_the_whole_declaration() {
    let session = session(PROGRAM);
    let at = nth(PROGRAM, "shade(true)", 0) + 1;
    let found = session.definition("main.wzi", at).expect("a definition");
    assert_eq!(found.start.line, 5);
    assert_eq!(found.start.column, 3, "the `s` of `shade`");
    assert_eq!(found.end.column, 8);
}

#[test]
fn inside_a_test_block_effects_are_allowed() {
    let session = session(PROGRAM);
    let at = nth(PROGRAM, "inside a test", 0);
    let allowed = session
        .allowed_effects("main.wzi", at)
        .expect("inside a test is somewhere");
    assert!(allowed.contains(&"io".to_string()), "{allowed:?}");
}

#[test]
fn nowhere_is_not_the_same_answer_as_nothing() {
    let session = session(PROGRAM);
    // Between two items: not inside any function at all.
    let nowhere = nth(
        PROGRAM,
        include_str!(
            "fixtures/embedded/templates/queries/nowhere_is_not_the_same_answer_as_nothing-01.wzi"
        ),
        0,
    );
    assert!(session.allowed_effects("main.wzi", nowhere).is_none());
    // Inside a pure function: here, and nothing.
    let pure = nth(PROGRAM, "if on {", 0);
    assert_eq!(
        session.allowed_effects("main.wzi", pure),
        Some(Vec::new()),
        "`shade` may do nothing, which is an answer"
    );
}

#[test]
fn formatting_a_file_that_is_not_open_is_not_a_diagnostic() {
    let session = session(PROGRAM);
    assert!(
        session.format("nowhere.wzi").is_none(),
        "a client error is not a squiggle at byte zero"
    );
}

#[test]
fn effects_answer_even_when_the_program_does_not_check() {
    // A half-written program is the normal state in an editor, and the query
    // used to abort the process on one.
    let session = session(include_str!(
        "fixtures/embedded/programs/queries/effects_answer_even_when_the_program_does_not_check-01.wzi"
    ));
    assert!(session.checked.has_errors());
    let rows = session.effects();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].function, "f");
}

#[test]
fn sarif_carries_the_change_a_fix_would_make() {
    let session = session(include_str!(
        "fixtures/embedded/programs/queries/sarif_carries_the_change_a_fix_would_make-01.wzi"
    ));
    let found = session.diagnostics();
    let sources: Vec<(String, String)> = session
        .modules
        .iter()
        .map(|m| (m.path.clone(), m.source.clone()))
        .collect();
    let report = wizc::api::sarif(&found, &sources);
    let result = &report["runs"][0]["results"][0];
    let fix = &result["fixes"][0];
    // SARIF requires a fix to say what it changes; a description alone made
    // every run invalid.
    let change = &fix["artifactChanges"][0];
    assert_eq!(
        change["artifactLocation"]["uri"],
        serde_json::json!("main.wzi"),
        "a relative path is a relative URI"
    );
    assert_eq!(
        change["replacements"][0]["insertedContent"]["text"],
        serde_json::json!(" uses io")
    );
    // And every rule a result names is declared.
    let rules = report["runs"][0]["tool"]["driver"]["rules"]
        .as_array()
        .expect("rules");
    assert!(rules.iter().any(|rule| rule["id"] == result["ruleId"]));
}

#[test]
fn sarif_turns_a_path_into_a_uri() {
    let modules = vec![project::analyze_source(
        "abs",
        r"C:\scratch\a b\main.wzi",
        include_str!("fixtures/embedded/programs/queries/sarif_turns_a_path_into_a_uri-01.wzi")
            .to_string(),
    )];
    let session = Session::from_modules(modules, 0);
    let sources: Vec<(String, String)> = session
        .modules
        .iter()
        .map(|m| (m.path.clone(), m.source.clone()))
        .collect();
    let report = wizc::api::sarif(&session.diagnostics(), &sources);
    assert_eq!(
        report["runs"][0]["results"][0]["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
        serde_json::json!("file:///C:/scratch/a%20b/main.wzi")
    );
}

#[test]
fn a_position_in_utf16_is_not_a_position_in_bytes() {
    let source = include_str!(
        "fixtures/embedded/programs/queries/a_position_in_utf16_is_not_a_position_in_bytes-01.wzi"
    );
    let session = session(source);
    let wide = session
        .offset_of_utf16("main.wzi", 2, 26)
        .expect("a position");
    let narrow = session.offset_of("main.wzi", 2, 26).expect("a position");
    assert_ne!(wide, narrow, "three astral emoji sit between them");
    assert_eq!(&source[wide as usize..wide as usize + 3], "tag");
    // And back again.
    let at = session.at_utf16("main.wzi", wide).expect("a position");
    assert_eq!((at.line, at.column), (2, 26));
}

#[test]
fn a_dot_offers_what_can_follow_it() {
    let source =
        include_str!("fixtures/embedded/programs/queries/a_dot_offers_what_can_follow_it-01.wzi");
    let session = session(source);

    // A struct offers its fields, then every function whose first parameter it
    // fits — there are no methods, so this is the same UFCS resolution the
    // checker does, asked one token early.
    let after = nth(source, "{p.shift", 0) + 3;
    let names: Vec<String> = session
        .members("main.wzi", after)
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert!(names.contains(&"x".to_string()), "{names:?}");
    assert!(names.contains(&"y".to_string()), "{names:?}");
    assert!(names.contains(&"shift".to_string()), "{names:?}");
    assert!(
        !names.contains(&"len".to_string()),
        "no `len` takes a Point"
    );

    let after = nth(source, "{xs.len", 0) + 4;
    let names: Vec<String> = session
        .members("main.wzi", after)
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert!(names.contains(&"len".to_string()), "{names:?}");
    assert!(names.contains(&"push".to_string()), "{names:?}");
    assert!(
        !names.contains(&"shift".to_string()),
        "no `shift` takes a List"
    );
}

#[test]
fn away_from_a_dot_there_are_no_members() {
    let session = session(PROGRAM);
    assert!(
        session
            .members("main.wzi", nth(PROGRAM, "let x = 1", 0))
            .is_empty(),
        "which is what tells completion to offer everything instead"
    );
}

/// One name, several functions — and a dot offers the one that fits.
///
/// The lookup took the first function in the world with the name, so the
/// answer depended on declaration order: a `Sound` was offered `describe`
/// with `fn(Pixel) -> String` beside it, or was not offered it at all.
#[test]
fn a_dot_offers_the_overload_that_takes_this_receiver() {
    const SHAPES: &str = include_str!(
        "fixtures/embedded/programs/queries/a_dot_offers_the_overload_that_takes_this_receiver-01.wzi"
    );
    let session = session(SHAPES);
    let found = |needle: &str| -> Vec<(String, Option<String>)> {
        session
            .members("main.wzi", nth(SHAPES, needle, 0) + needle.len() as u32)
            .into_iter()
            .filter(|s| s.name == "describe")
            .map(|s| (s.name, s.ty))
            .collect()
    };
    assert_eq!(
        found("sound."),
        vec![(
            "describe".to_string(),
            Some("fn(Sound) -> String".to_string())
        )]
    );
    assert_eq!(
        found("pixel."),
        vec![(
            "describe".to_string(),
            Some("fn(Pixel) -> String".to_string())
        )]
    );
}

/// A position that is not after a dot is not a member position.
///
/// It used to take the nearest dot anywhere behind the cursor, so a question
/// asked halfway down a file was answered about an expression near the top.
#[test]
fn a_dot_offers_nothing_when_no_overload_takes_the_receiver() {
    let source = include_str!(
        "fixtures/embedded/programs/queries/a_dot_offers_nothing_when_no_overload_takes_the_receiver-01.wzi"
    );
    let session = session(source);
    let names: Vec<String> = session
        .members("main.wzi", nth(source, "{n}", 0) + 2)
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert!(!names.contains(&"describe".to_string()), "{names:?}");
}

/// A position that is not in the file is not a position.
///
/// `LineIndex` panics on an offset past the end, and an editor asks about the
/// position after the last character every time a cursor sits at the end of a
/// line — which took the whole language server down with it. And an offset
/// that *is* in the file can still be past the end of the line it was asked
/// about, in which case every query answered confidently about a later one.
#[test]
fn a_position_outside_the_file_is_no_position() {
    let source = include_str!(
        "fixtures/embedded/programs/queries/a_position_outside_the_file_is_no_position-01.wzi"
    );
    let session = session(source);
    // Line 2 is `}`, one character long.
    assert_eq!(session.offset_of("main.wzi", 2, 9), None);
    assert_eq!(session.offset_of("main.wzi", 0, 400), None);
    assert_eq!(session.offset_of_utf16("main.wzi", 2, 9), None);
    // The last position that *is* in the file still answers.
    assert_eq!(session.offset_of("main.wzi", 1, 4), Some(16));
    assert!(session.at("main.wzi", 4_000).is_none());
    assert!(session.at_utf16("main.wzi", 4_000).is_none());
}

#[test]
fn a_column_inside_a_character_is_no_position() {
    // Two bytes, one character: an offset between them is not a place.
    let source = include_str!(
        "fixtures/embedded/programs/queries/a_column_inside_a_character_is_no_position-01.wzi"
    );
    let session = session(source);
    assert!(session.at("main.wzi", 4).is_none());
    assert!(session.members("main.wzi", 4).is_empty());
}

/// A dot offers what a call here could reach, and nothing else.
///
/// The lookup searched every function in the program by name, so it offered
/// one from another module — which the checker then refuses — and printed its
/// signature, which for a private function is not the reader's to see.
#[test]
fn a_dot_does_not_offer_another_modules_function() {
    let other = project::analyze_source(
        "other",
        "other.wzi",
        include_str!("fixtures/embedded/programs/queries/a_dot_does_not_offer_another_modules_function-01.wzi").to_string(),
    );
    let main = project::analyze_source(
        "main",
        "main.wzi",
        include_str!("fixtures/embedded/programs/queries/a_dot_does_not_offer_another_modules_function-02.wzi").to_string(),
    );
    let session = Session::from_modules(vec![main, other], 0);
    let source = &session.modules[0].source.clone();
    let at = source.find("{t.n}").expect("the interpolation") as u32 + 3;
    let names: Vec<String> = session
        .members("main.wzi", at)
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert_eq!(names, vec!["n".to_string()], "only the field is in scope");
}

/// `a.f(b)` is `f(a, b)`, including when `a` is a map entry.
///
/// `m[k]` denotes two things and [spec/03](../../../docs/spec/03-types.md)
/// says both: a lookup, which is `Option<V>`, and a place, which is the `V`.
/// Only the lookup was ever asked, so `push(&m[k], 1)` worked and
/// `m[k].push(1)` did not — the one identity [spec/05] leads with.
#[test]
fn a_map_entry_is_both_a_lookup_and_a_place() {
    let session = session(include_str!(
        "fixtures/embedded/programs/queries/a_map_entry_is_both_a_lookup_and_a_place-01.wzi"
    ));
    let found = session.diagnostics();
    assert!(found.is_empty(), "{found:?}");
}
