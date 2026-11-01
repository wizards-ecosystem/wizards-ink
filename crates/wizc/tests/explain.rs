//! `wzi explain` promises a long-form answer for a code the compiler emits.
//! A code that no longer exists would be an answer to a question nobody can
//! ask, so the two lists are checked against each other.

use std::path::Path;

/// One mistake each, chosen to reach every code a person actually hits.
const PROGRAMS: &[&str] = &[
    include_str!("fixtures/embedded/programs/explain/codes-01.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-02.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-03.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-04.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-05.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-06.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-07.wzi"),
    include_str!("fixtures/embedded/syntax-errors/explain/codes-08.wzi"),
    include_str!("fixtures/embedded/syntax-errors/explain/codes-09.wzi"),
    include_str!("fixtures/embedded/syntax-errors/explain/codes-10.wzi"),
    include_str!("fixtures/embedded/syntax-errors/explain/codes-11.wzi"),
    include_str!("fixtures/embedded/syntax-errors/explain/codes-12.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-13.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-14.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-15.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-16.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-17.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-18.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-19.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-20.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-21.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-22.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-23.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-24.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-25.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-26.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-27.wzi"),
    include_str!("fixtures/embedded/syntax-errors/explain/codes-28.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-29.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-30.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-31.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-32.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-33.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-34.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-35.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-36.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-37.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-38.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-39.wzi"),
    include_str!("fixtures/embedded/programs/explain/codes-40.wzi"),
    include_str!("fixtures/embedded/programs/explain/conditional_patterns-01.wzi"),
    include_str!("fixtures/embedded/programs/explain/imports-01.wzi"),
];

fn compiler_sources() -> Vec<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sources = Vec::new();
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("readable directory") {
            let path = entry.expect("entry").path();
            let name = path.file_stem().expect("named entry");
            if name == "explain" || name == "tests" {
                continue;
            }
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                sources.push(std::fs::read_to_string(&path).expect("readable source"));
            }
        }
    }
    sources
}

/// Every diagnostic one program draws, lexical and syntactic ones included.
fn codes(source: &str) -> Vec<&'static str> {
    use wizc::syntax;
    let lexed = syntax::lex(source).unwrap();
    let parsed = syntax::parse(source).unwrap();
    let lowered = wizc::lower::lower(source).unwrap();
    let checked = wizc::check::check_program(&[("main".to_string(), &lowered.module)], 0).unwrap();
    lexed
        .diagnostics
        .iter()
        .chain(&parsed.diagnostics)
        .chain(&lowered.diagnostics)
        .map(|d| d.code)
        .chain(
            checked
                .module_tables()
                .iter()
                .flat_map(|t| t.diagnostics.iter().map(|d| d.code)),
        )
        .collect()
}

#[test]
fn every_explained_code_is_one_the_compiler_emits() {
    let sources = compiler_sources();
    let missing: Vec<&str> = wizc::explain::explained()
        .unwrap()
        .into_iter()
        .filter(|code| {
            let quoted = format!("\"{code}\"");
            !sources.iter().any(|source| source.contains(&quoted))
        })
        .collect();
    assert!(
        missing.is_empty(),
        "explained codes no diagnostic uses: {missing:?}"
    );
}

#[test]
fn the_codes_that_matter_most_are_explained() {
    // Wizzy's distinctive decisions are the ones a newcomer trips over, so
    // those carry the burden of explaining themselves.
    for code in [
        "missing-effect",
        "dead-effect",
        "use-after-move",
        "resource-not-consumed",
        "spawn-outside-scope",
        "no-string-plus",
        "while-needs-condition",
        "loop-has-condition",
        "no-do-while",
        "no-loop-labels",
        "no-loop-values",
        "no-word-operators",
        "no-glob-imports",
        "no-operator-overloading",
        "no-pointers",
        "non-exhaustive",
        "ambiguous-variant",
        "inout-needs-ref",
        "amp-spacing",
        "inout-for-list",
        "inout-loop-pattern",
        "hole",
        "nondeterministic-driver",
        "nondeterministic-channel",
        "deterministic-channel-unknown",
        "deterministic-owner-unknown",
        "deterministic-cleanup-unknown",
        "deterministic-unknown",
        "deterministic-termination",
        "nondeterministic-scope",
        "deterministic-effect",
        "opaque-copy-contract",
    ] {
        assert!(
            wizc::explain::explain(code).is_some(),
            "`{code}` has no long-form explanation"
        );
    }
}

#[test]
fn literal_range_explanation_names_the_domains_and_the_conversions() {
    let explanation = wizc::explain::explain("int-literal-range")
        .expect("literal range diagnostics have an explanation");
    let normalized = explanation.split_whitespace().collect::<Vec<_>>().join(" ");
    for name in ["Uint8", "Int8", "Uint128", "checked_uint8", "context"] {
        assert!(normalized.contains(name), "missing {name}: {normalized}");
    }
}

#[test]
fn explanations_name_the_current_collection_and_reserved_surfaces() {
    let iterable =
        wizc::explain::explain("not-iterable").expect("iteration failures have an explanation");
    for name in ["List", "Map", "Set", "Deque", "Bytes", "Range"] {
        assert!(iterable.contains(name), "missing {name}: {iterable}");
    }

    let reserved =
        wizc::explain::explain("reserved-word").expect("reserved words have an explanation");
    assert!(
        !reserved.contains("reserved for a future version"),
        "{reserved}"
    );

    let keyword =
        wizc::explain::explain("keyword-name").expect("active keyword names have an explanation");
    assert!(keyword.contains("active Wizzy syntax"), "{keyword}");
    assert!(keyword.contains("recovered syntax tree"), "{keyword}");
    assert!(keyword.contains("Rename"), "{keyword}");
}

/// The other direction, which is the one that drifted.
///
/// [every_explained_code_is_one_the_compiler_emits] catches an explanation for
/// a code that no longer exists. Nothing caught a code with no explanation, and
/// fifteen accumulated, including `hole`, which is one of the language's
/// distinctive features.
///
/// A code reaches this by being *emitted*: `PROGRAMS` are the ones that
/// draw it. A code with neither an entry here nor an explanation is still
/// missed, which is what the list above is for, but a code that any of these
/// programs produces cannot slip through.
#[test]
fn nothing_these_programs_report_is_left_unexplained() {
    let mut seen: Vec<&'static str> = Vec::new();
    for source in PROGRAMS {
        for code in codes(source) {
            if !seen.contains(&code) {
                seen.push(code);
            }
        }
    }
    assert!(seen.len() > 25, "only {} codes drawn: {seen:?}", seen.len());
    let unexplained: Vec<&str> = seen
        .into_iter()
        .filter(|code| wizc::explain::explain(code).is_none())
        .collect();
    assert!(
        unexplained.is_empty(),
        "`wzi explain` has nothing to say about: {unexplained:?}"
    );
}
