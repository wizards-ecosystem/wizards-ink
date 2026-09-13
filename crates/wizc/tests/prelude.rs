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
            project::analyze_source(name, &format!("{name}.wzi"), source.to_string()).unwrap()
        })
        .collect();
    Session::from_modules(modules, 0).unwrap()
}

#[test]
fn a_module_named_prelude_is_an_ordinary_module() {
    // It used to take the compiler prelude's place three ways at once: the
    // real one was never added, everything `pub` in it was published to every
    // module without an import, and the editor stopped seeing its errors.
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
            .any(|f| f.ends_with("prelude.wzi")),
        "{:?}",
        session.files().unwrap()
    );
    assert!(session.format("prelude.wzi").unwrap().is_some());
}

#[test]
fn nothing_a_module_named_prelude_defines_is_published() {
    // `other` imports nothing, so it sees nothing: the prelude publish is
    // the compiler's, and a filename cannot claim it.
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
    let codes: Vec<&str> = session
        .diagnostics()
        .unwrap()
        .iter()
        .map(|entry| entry.diagnostic.code)
        .collect();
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
            .any(|f| f.contains("prelude"))
    );
    assert!(session.format("<prelude>").unwrap().is_none());
    assert!(session.expected_type("<prelude>", 0).unwrap().is_none());
    assert!(session.fits("<prelude>", 0).unwrap().is_none());
    assert!(session.diagnostics().unwrap().is_empty());
}

#[test]
fn a_definition_in_the_prelude_is_not_a_place_to_jump_to() {
    // The location is real and the file is not: an editor cannot open
    // `<prelude>`, and a location that cannot be opened is worse than none.
    let source = include_str!(
        "fixtures/embedded/programs/prelude/a_definition_in_the_prelude_is_not_a_place_to_jump_to-01.wzi"
    );
    let session = program(&[("main", source)]);
    let at = source.find("xs.map").expect("map") as u32 + 3;
    assert!(session.definition("main.wzi", at).unwrap().is_none());
    let hover = session.hover("main.wzi", at).unwrap().expect("a hover");
    assert_eq!(hover.what, "fn map");
    assert!(hover.span.is_none(), "{:?}", hover.span.map(|s| s.file));
}

#[test]
fn a_first_argument_that_fits_nothing_says_so() {
    // The prelude function is one more overload candidate, held to the same
    // first-argument test, it used to be forwarded to unconditionally, which
    // turned a good `no-overload` into a type mismatch against `List<{error}>`.
    let session = program(&[(
        "main",
        include_str!(
            "fixtures/embedded/programs/prelude/a_first_argument_that_fits_nothing_says_so-01.wzi"
        ),
    )]);
    let codes: Vec<&str> = session
        .diagnostics()
        .unwrap()
        .iter()
        .map(|entry| entry.diagnostic.code)
        .collect();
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
    // `filter` kept an empty builtin set after its builtin moved into the
    // prelude, and an empty set read as "several built-in functions".
    let session = program(&[(
        "main",
        include_str!(
            "fixtures/embedded/programs/prelude/a_name_with_no_builtins_left_is_not_an_overload_set-01.wzi"
        ),
    )]);
    let codes: Vec<&str> = session
        .diagnostics()
        .unwrap()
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

#[test]
fn the_documented_inventory_is_generated_from_the_compiler() {
    assert_eq!(
        include_str!("../../../docs/spec/prelude-inventory.md"),
        wizc::inventory::standard_inventory_markdown().unwrap()
    );
}

/// The identifier words that name a shared-memory primitive. A name is refused
/// when one of its words, split on `_` and on case changes, is exactly one of
/// these: `Mutex` and `spin_lock` are, `clock` is not. An exact-word rule
/// cannot see a primitive hiding under an unrelated name; it enforces the
/// vocabulary, and the decision it guards ([ADR-0135]) is enforced by review.
const SHARED_MEMORY_WORDS: [&str; 15] = [
    "mutex",
    "rwlock",
    "lock",
    "unlock",
    "spinlock",
    "spin",
    "atomic",
    "atomics",
    "shared",
    "cell",
    "refcell",
    "guard",
    "fence",
    "volatile",
    "semaphore",
];

fn identifier_words(name: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut previous_lower = false;
    for ch in name.chars() {
        if matches!(ch, '_' | '.' | ' ') {
            if !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
            previous_lower = false;
            continue;
        }
        if ch.is_uppercase() && previous_lower && !word.is_empty() {
            words.push(std::mem::take(&mut word));
        }
        previous_lower = ch.is_lowercase();
        word.extend(ch.to_lowercase());
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

fn shared_memory_word(name: &str) -> Option<&'static str> {
    identifier_words(name).into_iter().find_map(|word| {
        SHARED_MEMORY_WORDS
            .into_iter()
            .find(|reserved| *reserved == word)
    })
}

/// Ordinary concurrency is tasks, values, moves and actors; direct shared
/// memory is an expert library at M6 ([ADR-0135]). The shipped surface may not
/// grow a lock or an atomic before then, and the way it would is by accident:
/// a helper added beside the collections, not a decision anyone recorded.
#[test]
fn the_shipped_surface_exposes_no_shared_memory_primitive() {
    let inventory = wizc::inventory::standard_inventory().unwrap();
    assert!(inventory.len() > 100, "the inventory has entries to check");
    for entry in &inventory {
        if let Some(word) = shared_memory_word(&entry.name) {
            panic!(
                "the shipped surface names {} in {}, whose word `{word}` names a shared-memory \
                 primitive: direct shared memory is the expert module at M6 (ADR-0135), so a \
                 new one needs a superseding record, not an entry",
                entry.name, entry.scope
            );
        }
    }
}

/// The rule matches identifier words exactly, so a benign name that merely
/// contains a reserved spelling passes and a primitive under any casing fails.
#[test]
fn the_shared_memory_rule_matches_words_not_substrings() {
    for innocent in [
        "clock",
        "block",
        "Cellar",
        "guardian",
        "spinner",
        "atomically",
        "Fencer",
        "unlocked",
        "shareholder",
        "sort_by_key",
        "is_ascii_alpha",
        "ParseError",
    ] {
        assert_eq!(shared_memory_word(innocent), None, "{innocent}");
    }
    for (forbidden, word) in [
        ("Mutex", "mutex"),
        ("RwLock", "lock"),
        ("spin_lock", "spin"),
        ("try_lock", "lock"),
        ("unlock", "unlock"),
        ("AtomicInt", "atomic"),
        ("SharedCell", "shared"),
        ("Cell", "cell"),
        ("LockGuard", "lock"),
        ("fence", "fence"),
        ("volatile_read", "volatile"),
        ("Semaphore", "semaphore"),
        ("std.sync.Mutex", "mutex"),
    ] {
        assert_eq!(shared_memory_word(forbidden), Some(word), "{forbidden}");
    }
    assert_eq!(identifier_words("HTTPServer"), ["httpserver"]);
    assert_eq!(identifier_words("read_line"), ["read", "line"]);
}
