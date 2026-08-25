//! A broken file is still a file the compiler has answers about.
//!
//! [ADR-0029](../../../docs/decisions/0029-marked-core.md) says errors are
//! marks, not walls. Two things had grown that contradicted it: the semantic
//! half of a file's diagnostics was thrown away whenever the syntactic half
//! was non-empty, and a word that means a loop was parsed as an error tree, so
//! one wrong keyword became four diagnostics and a file that stopped making
//! sense partway down.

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

fn codes(source: &str) -> Vec<&'static str> {
    session(source)
        .diagnostics()
        .iter()
        .map(|entry| entry.diagnostic.code)
        .collect()
}

#[test]
fn a_syntax_error_does_not_hide_the_type_errors() {
    let found = codes(
        "fn f() -> Int {\n    \"not an int\"\n}\n\nfn main() uses io {\n    print(\"hi\"\n}\n",
    );
    assert!(found.contains(&"type-mismatch"), "{found:?}");
    assert!(found.contains(&"expected"), "{found:?}");
}

#[test]
fn the_two_halves_arrive_in_source_order() {
    let found =
        session("fn main() uses io {\n    let n: Int = \"s\"\n    print(\"hi\"\n}\n").diagnostics();
    let spans: Vec<u32> = found.iter().map(|e| e.diagnostic.span.start).collect();
    let mut sorted = spans.clone();
    sorted.sort();
    assert_eq!(spans, sorted, "{found:?}");
}

#[test]
fn an_item_after_a_broken_one_is_still_checked() {
    let found =
        codes("enum A {\n    P Q\n}\n\nfn later() -> Int {\n    \"s\"\n}\n\nfn main() {\n}\n");
    assert!(found.contains(&"type-mismatch"), "{found:?}");
}

#[test]
fn while_is_one_diagnostic_and_the_loop_still_checks() {
    // The word is wrong and the loop is not: `while` parses as the `for` it
    // means, so what follows is checked instead of resynchronised past.
    let found = codes(
        "fn main() uses io {\n    var i = 0\n    while i < 3 {\n        i = i + 1\n    }\n    print(\"{i}\")\n}\n",
    );
    assert_eq!(found, vec!["one-loop"]);
}

#[test]
fn a_type_error_inside_a_while_body_is_reported() {
    let found = codes(
        "fn main() uses io {\n    var i = 0\n    while i < 3 {\n        let n: Int = \"s\"\n    }\n}\n",
    );
    assert!(found.contains(&"one-loop"), "{found:?}");
    assert!(found.contains(&"type-mismatch"), "{found:?}");
}

#[test]
fn loop_is_the_for_with_no_condition() {
    let found = codes(
        "fn main() {\n    var i = 0\n    loop {\n        i = i + 1\n        if i > 2 {\n            break\n        }\n    }\n}\n",
    );
    assert_eq!(found, vec!["one-loop"]);
}

#[test]
fn both_misspelled_loops_carry_a_machine_applicable_edit() {
    for source in [
        "fn main() {\n    while true {\n    }\n}\n",
        "fn main() {\n    loop {\n        break\n    }\n}\n",
    ] {
        let found = session(source).diagnostics();
        let fixit = found
            .iter()
            .find(|e| e.diagnostic.code == "one-loop")
            .and_then(|e| e.diagnostic.fixits.first())
            .expect("a fix for the keyword");
        assert_eq!(
            fixit.applicability,
            wizc::diagnostics::Applicability::MachineApplicable
        );
        assert_eq!(fixit.edits[0].replacement, "for");
    }
}

#[test]
fn do_has_no_loop_to_recover_into() {
    // `do { } while` is a different shape, not a misspelt `for`, so it stays
    // an error tree rather than being bent into one.
    let found = codes("fn main() {\n    do {\n    }\n}\n");
    assert!(found.contains(&"one-loop"), "{found:?}");
}
