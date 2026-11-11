//! The prelude is part of every program and part of nobody's program:
//! a module named `prelude` does not take the compiler's place, and its definitions stay out of tools.

use wizc::api::Session;
use wizc::project;

fn program(sources: &[(&str, &str)]) -> Session {
    let modules = sources
        .iter()
        .map(|(name, source)| {
            project::analyze_source(name, &format!("{name}.wzi"), source.to_string()).unwrap()
        })
        .collect();
    Session::from_modules(modules, 0).unwrap()
}

fn codes(session: &Session) -> Vec<&'static str> {
    session
        .diagnostics()
        .unwrap()
        .iter()
        .map(|entry| entry.diagnostic.code)
        .collect()
}

#[test]
fn a_module_named_prelude_is_an_ordinary_module() {
    let session = program(&[
        (
            "main",
            include_str!(
                "fixtures/embedded/programs/prelude/a_module_named_prelude_is_an_ordinary_module-01.wzi"
            ),
        ),
        (
            "prelude",
            include_str!(
                "fixtures/embedded/programs/prelude/a_module_named_prelude_is_an_ordinary_module-02.wzi"
            ),
        ),
        (
            "other",
            include_str!(
                "fixtures/embedded/programs/prelude/a_module_named_prelude_is_an_ordinary_module-03.wzi"
            ),
        ),
    ]);
    let found = session.diagnostics().unwrap();
    assert!(found.is_empty(), "{found:?}");
    // Its file is a file like any other: listed, and open to every query.
    assert!(
        session
            .files()
            .unwrap()
            .iter()
            .any(|file| file.ends_with("prelude.wzi")),
        "{:?}",
        session.files().unwrap()
    );
    assert!(session.format("prelude.wzi").unwrap().is_some());
}

#[test]
fn nothing_a_module_named_prelude_defines_is_published() {
    // `other` imports nothing, so it sees nothing; a filename cannot claim the prelude publish.
    let session = program(&[
        (
            "main",
            include_str!(
                "fixtures/embedded/programs/prelude/nothing_a_module_named_prelude_defines_is_published-01.wzi"
            ),
        ),
        (
            "prelude",
            include_str!(
                "fixtures/embedded/programs/prelude/nothing_a_module_named_prelude_defines_is_published-02.wzi"
            ),
        ),
        (
            "other",
            include_str!(
                "fixtures/embedded/programs/prelude/nothing_a_module_named_prelude_defines_is_published-03.wzi"
            ),
        ),
    ]);
    let codes = codes(&session);
    assert_eq!(codes, vec!["unknown-name"], "{codes:?}");
}

#[test]
fn the_compilers_prelude_is_not_a_file_anyone_can_ask_about() {
    let session = program(&[(
        "main",
        include_str!(
            "fixtures/embedded/programs/prelude/the_compilers_prelude_is_not_a_file_anyone_can_ask_about-01.wzi"
        ),
    )]);
    assert!(
        !session
            .files()
            .unwrap()
            .iter()
            .any(|file| file.contains("prelude"))
    );
    assert!(session.format("<prelude>").unwrap().is_none());
    assert!(session.expected_type("<prelude>", 0).unwrap().is_none());
    assert!(session.fits("<prelude>", 0).unwrap().is_none());
    assert!(session.diagnostics().unwrap().is_empty());
}

#[test]
fn a_definition_in_the_prelude_is_not_a_place_to_jump_to() {
    // An editor cannot open `<prelude>`, and a location that cannot be opened is worse than none.
    let source = include_str!(
        "fixtures/embedded/programs/prelude/a_definition_in_the_prelude_is_not_a_place_to_jump_to-01.wzi"
    );
    let session = program(&[("main", source)]);
    let at = source.find("xs.map").expect("map") as u32 + 3;
    assert!(session.definition("main.wzi", at).unwrap().is_none());
    let hover = session.hover("main.wzi", at).unwrap().expect("a hover");
    assert_eq!(hover.what, "fn map");
    assert!(
        hover.span.is_none(),
        "{:?}",
        hover.span.map(|span| span.file)
    );
}

#[test]
fn a_first_argument_that_fits_nothing_says_so() {
    // The prelude function is one more overload candidate, held to the same first-argument test.
    let session = program(&[(
        "main",
        include_str!(
            "fixtures/embedded/programs/prelude/a_first_argument_that_fits_nothing_says_so-01.wzi"
        ),
    )]);
    let codes = codes(&session);
    assert_eq!(codes, vec!["no-overload"], "{codes:?}");
    assert!(
        !session.diagnostics().unwrap()[0]
            .diagnostic
            .message
            .contains("{error}"),
        "{}",
        session.diagnostics().unwrap()[0].diagnostic.message
    );
}

#[test]
fn a_name_with_no_builtins_left_is_not_an_overload_set() {
    // An empty builtin set must not read as "several built-in functions".
    let session = program(&[(
        "main",
        include_str!(
            "fixtures/embedded/programs/prelude/a_name_with_no_builtins_left_is_not_an_overload_set-01.wzi"
        ),
    )]);
    let codes = codes(&session);
    assert!(
        !codes.contains(&"ambiguous-builtin"),
        "there is exactly one `filter`: {codes:?}"
    );
}

#[test]
fn expected_type_never_answers_with_a_sentinel() {
    // A probe whose hole nothing pins down is not an answer about a position.
    let source = include_str!(
        "fixtures/embedded/programs/prelude/expected_type_never_answers_with_a_sentinel-01.wzi"
    );
    let session = program(&[("main", source)]);
    for offset in 0..source.len() as u32 {
        if let Some(ty) = session.expected_type("main.wzi", offset).unwrap() {
            assert!(
                !ty.contains("{error}") && ty != "_",
                "offset {offset} answered `{ty}`"
            );
        }
    }
}

#[test]
fn ordering_keys_are_visible_to_tools() {
    let source = include_str!(
        "fixtures/embedded/programs/prelude/the_compilers_prelude_is_not_a_file_anyone_can_ask_about-01.wzi"
    );
    let session = program(&[("main", source)]);
    let symbols = session
        .symbols("main.wzi", source.find("print").expect("body") as u32)
        .unwrap();
    assert!(
        symbols.iter().any(|symbol| {
            symbol.name == "Desc"
                && symbol.kind == wizc::api::SymbolKind::Variant
                && symbol.ty.as_deref() == Some("fn(T) -> Desc<T>")
        }),
        "Desc constructor"
    );
    assert!(
        symbols
            .iter()
            .any(|symbol| { symbol.name == "Desc" && symbol.kind == wizc::api::SymbolKind::Enum }),
        "Desc type"
    );
    assert!(
        symbols.iter().any(|symbol| {
            symbol.name == "sort_by_key" && symbol.kind == wizc::api::SymbolKind::Function
        }),
        "sort_by_key"
    );
}
