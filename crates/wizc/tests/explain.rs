//! `wzi explain` promises a long-form answer for a code the compiler emits.
//! A code that no longer exists would be an answer to a question nobody can
//! ask, so the two lists are checked against each other.

use std::path::Path;

fn compiler_sources() -> Vec<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sources = Vec::new();
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("readable directory") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                sources.push(std::fs::read_to_string(&path).expect("readable source"));
            }
        }
    }
    sources
}

#[test]
fn every_explained_code_is_one_the_compiler_emits() {
    let sources = compiler_sources();
    let missing: Vec<&str> = wizc::explain::explained()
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
        "one-loop",
        "non-exhaustive",
        "inout-needs-ref",
    ] {
        assert!(
            wizc::explain::explain(code).is_some(),
            "`{code}` has no long-form explanation"
        );
    }
}
