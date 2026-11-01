//! `wzi explain` and the codes the compiler emits, checked against each other.

use std::path::Path;

/// One mistake each, chosen to reach every code a person actually hits.
const PROGRAMS: &[&str] = &[
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-01.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-02.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-03.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-04.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-05.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-06.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-07.wzi"
    ),
    include_str!(
        "fixtures/embedded/syntax-errors/explain/nothing_these_programs_report_is_left_unexplained-37.wzi"
    ),
    include_str!(
        "fixtures/embedded/syntax-errors/explain/nothing_these_programs_report_is_left_unexplained-38.wzi"
    ),
    include_str!(
        "fixtures/embedded/syntax-errors/explain/nothing_these_programs_report_is_left_unexplained-39.wzi"
    ),
    include_str!(
        "fixtures/embedded/syntax-errors/explain/nothing_these_programs_report_is_left_unexplained-40.wzi"
    ),
    include_str!(
        "fixtures/embedded/syntax-errors/explain/nothing_these_programs_report_is_left_unexplained-41.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-08.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-09.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-10.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-11.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-12.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-13.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-14.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-15.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-16.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-17.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-18.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-19.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-20.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-21.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-22.wzi"
    ),
    include_str!(
        "fixtures/embedded/syntax-errors/explain/nothing_these_programs_report_is_left_unexplained-42.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-23.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-24.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-25.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-26.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-27.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-28.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-29.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-30.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-31.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-32.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-33.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-34.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-35.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/explain/nothing_these_programs_report_is_left_unexplained-36.wzi"
    ),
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
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                sources.push(std::fs::read_to_string(&path).expect("readable source"));
            }
        }
    }
    sources
}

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
        .map(|diagnostic| diagnostic.code)
        .chain(
            checked
                .module_tables()
                .iter()
                .flat_map(|tables| tables.diagnostics.iter().map(|diagnostic| diagnostic.code)),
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
    // These carry the burden of explaining themselves: a newcomer trips over them first.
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

/// A code with neither an entry nor an explanation is still missed: see the list above.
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
