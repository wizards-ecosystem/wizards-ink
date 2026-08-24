//! The prelude is part of every program and part of nobody's program.
//!
//! Every case here is one an adversarial audit found: a module named
//! `prelude` used to take the compiler's place, and what the prelude defines
//! used to reach tools that should not have seen it.

use wizc::api::Session;
use wizc::project;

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
fn a_module_named_prelude_is_an_ordinary_module() {
    // It used to take the compiler prelude's place three ways at once: the
    // real one was never added, everything `pub` in it was published to every
    // module without an import, and the editor stopped seeing its errors.
    let session = program(&[
        (
            "main",
            "import prelude\n\nfn main() uses io {\n    let xs = [1, 2, 3]\n    print(\"{xs.map(fn(x) { x * 2 })} {prelude.secret()}\")\n}\n",
        ),
        ("prelude", "pub fn secret() -> Int {\n    42\n}\n"),
        ("other", "pub fn peek() -> Int {\n    7\n}\n"),
    ]);
    let found = session.diagnostics();
    assert!(found.is_empty(), "{found:?}");
    // Its file is a file like any other: listed, and open to every query.
    assert!(
        session.files().iter().any(|f| f.ends_with("prelude.wzi")),
        "{:?}",
        session.files()
    );
    assert!(session.format("prelude.wzi").is_some());
}

#[test]
fn nothing_a_module_named_prelude_defines_is_published() {
    // `other` imports nothing, so it sees nothing — the prelude publish is
    // the compiler's, and a filename cannot claim it.
    let session = program(&[
        ("main", "fn main() uses io {\n    print(\"hi\")\n}\n"),
        ("prelude", "pub fn secret() -> Int {\n    42\n}\n"),
        ("other", "pub fn peek() -> Int {\n    secret()\n}\n"),
    ]);
    let codes: Vec<&str> = session
        .diagnostics()
        .iter()
        .map(|entry| entry.diagnostic.code)
        .collect();
    assert_eq!(codes, vec!["unknown-name"], "{codes:?}");
}

#[test]
fn the_compilers_prelude_is_not_a_file_anyone_can_ask_about() {
    let session = program(&[("main", "fn main() uses io {\n    print(\"hi\")\n}\n")]);
    assert!(!session.files().iter().any(|f| f.contains("prelude")));
    assert!(session.format("<prelude>").is_none());
    assert!(session.expected_type("<prelude>", 0).is_none());
    assert!(session.fits("<prelude>", 0).is_none());
    assert!(session.diagnostics().is_empty());
}

#[test]
fn a_definition_in_the_prelude_is_not_a_place_to_jump_to() {
    // The location is real and the file is not: an editor cannot open
    // `<prelude>`, and a location that cannot be opened is worse than none.
    let source = "fn main() uses io {\n    let xs = [1, 2, 3]\n    print(\"{xs.map(fn(x) { x * 2 })}\")\n}\n";
    let session = program(&[("main", source)]);
    let at = source.find("xs.map").expect("map") as u32 + 3;
    assert!(session.definition("main.wzi", at).is_none());
    let hover = session.hover("main.wzi", at).expect("a hover");
    assert_eq!(hover.what, "fn map");
    assert!(hover.span.is_none(), "{:?}", hover.span.map(|s| s.file));
}

#[test]
fn a_first_argument_that_fits_nothing_says_so() {
    // The prelude function is one more overload candidate, held to the same
    // first-argument test — it used to be forwarded to unconditionally, which
    // turned a good `no-overload` into a type mismatch against `List<{error}>`.
    let session = program(&[(
        "main",
        "fn main() uses io {\n    print(\"{map(5, fn(x) { x + 1 })}\")\n}\n",
    )]);
    let codes: Vec<&str> = session
        .diagnostics()
        .iter()
        .map(|entry| entry.diagnostic.code)
        .collect();
    assert_eq!(codes, vec!["no-overload"], "{codes:?}");
    assert!(
        !session.diagnostics()[0]
            .diagnostic
            .message
            .contains("{error}"),
        "{}",
        session.diagnostics()[0].diagnostic.message
    );
}

#[test]
fn a_name_with_no_builtins_left_is_not_an_overload_set() {
    // `filter` kept an empty builtin set after its builtin moved into the
    // prelude, and an empty set read as "several built-in functions".
    let session = program(&[(
        "main",
        "fn main() uses io {\n    let f = filter\n    print(\"{f}\")\n}\n",
    )]);
    let codes: Vec<&str> = session
        .diagnostics()
        .iter()
        .map(|entry| entry.diagnostic.code)
        .collect();
    assert!(
        !codes.contains(&"ambiguous-builtin"),
        "there is exactly one `filter`: {codes:?}"
    );
}

#[test]
fn expected_type_never_answers_with_a_sentinel() {
    // A probe whose hole nothing pins down is not an answer about a position.
    // It used to be returned anyway, as the string `{error}`, at 45 of the
    // 128 cursor positions in a file this size.
    let source = "fn add(a: Int, b: Int) -> Int {\n    a + b\n}\n\nfn main() uses io {\n    let x: Int = 1\n    let y = add(x, 2)\n    print(\"v={y}\")\n}\n";
    let session = program(&[("main", source)]);
    for offset in 0..source.len() as u32 {
        if let Some(ty) = session.expected_type("main.wzi", offset) {
            assert!(
                !ty.contains("{error}") && ty != "_",
                "offset {offset} answered `{ty}`"
            );
        }
    }
}
