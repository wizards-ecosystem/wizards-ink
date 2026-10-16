//! A machine-applicable fix-it produces source the compiler still accepts.
//!
//! `wzi fix` applies these without asking, so one that produces something the
//! formatter or the parser refuses corrupts a file the author had merely
//! written a typo in. The guard inside `wzi fix` catches it at the moment of
//! writing; this catches it before anyone runs the tool.
//!
//! "Machine applicable" is the whole claim being tested. A `MaybeIncorrect`
//! fix-it (`count++` becoming `count += 1`, which guesses at intent) is
//! deliberately not applied and deliberately not checked here.

use wizc::diagnostics::{Applicability, Diagnostic, TextEdit};
use wizc::syntax;

/// Everything one program reports, lexical and syntactic first.
fn diagnostics(source: &str) -> Vec<Diagnostic> {
    let lexed = syntax::lex(source).unwrap();
    let parsed = syntax::parse(source).unwrap();
    let lowered = wizc::lower::lower(source).unwrap();
    let checked = wizc::check::check_program(&[("main".to_string(), &lowered.module)], 0).unwrap();
    lexed
        .diagnostics
        .iter()
        .chain(&parsed.diagnostics)
        .chain(&lowered.diagnostics)
        .cloned()
        .chain(
            checked
                .module_tables()
                .iter()
                .flat_map(|t| t.diagnostics.iter().cloned()),
        )
        .collect()
}

fn certain_edits(source: &str) -> Vec<TextEdit> {
    diagnostics(source)
        .iter()
        .flat_map(|d| &d.fixits)
        .filter(|f| f.applicability == Applicability::MachineApplicable)
        .flat_map(|f| f.edits.iter().cloned())
        .collect()
}

/// Whether the text lexes and parses. The formatter's own bar, since `wzi fix`
/// formats what it patched.
fn readable(source: &str) -> bool {
    let lexed = syntax::lex(source).unwrap();
    lexed.diagnostics.is_empty() && syntax::parse(source).unwrap().diagnostics.is_empty()
}

#[test]
fn callable_ambiguity_offers_choices_but_no_automatic_edits() {
    let source = include_str!(
        "fixtures/embedded/programs/overloads/a_callable_field_and_ufcs_candidate_are_ambiguous-01.wzi"
    );
    let found = diagnostics(source);
    let ambiguity = found
        .iter()
        .find(|diagnostic| diagnostic.code == "ambiguous-call")
        .expect("an ambiguity");
    assert_eq!(ambiguity.fixits.len(), 2, "{ambiguity:?}");
    assert!(
        ambiguity
            .fixits
            .iter()
            .all(|fix| fix.applicability == Applicability::MaybeIncorrect)
    );
    assert!(certain_edits(source).is_empty());
}

/// Discarding is a decision about the value, so the edit is offered and never
/// applied by `wzi fix`.
#[test]
fn an_unused_result_offers_its_explicit_discard() {
    let source = include_str!("fixtures/embedded/programs/check/unused_results_are_errors-01.wzi");
    let found = diagnostics(source);
    let unused = found
        .iter()
        .find(|diagnostic| diagnostic.code == "unused-result")
        .expect("an unused result");
    let [fix] = unused.fixits.as_slice() else {
        panic!("one discard fix: {unused:?}")
    };
    assert_eq!(fix.applicability, Applicability::MaybeIncorrect);
    assert!(certain_edits(source).is_empty());
    let patched = wizc::diagnostics::apply(source, &fix.edits)
        .expect("edit application succeeds")
        .expect("applies");
    assert_eq!(
        patched,
        include_str!("fixtures/embedded/programs/check/unused_results_are_errors-02.wzi")
    );
    assert!(diagnostics(&patched).is_empty(), "{patched}");
}

/// Programs that draw at least one certain fix, one mistake at a time.
const BROKEN: &[&str] = &[
    include_str!("fixtures/embedded/syntax-errors/fixits/readable-01.wzi"),
    include_str!("fixtures/embedded/syntax-errors/fixits/readable-02.wzi"),
    include_str!("fixtures/embedded/syntax-errors/fixits/readable-05.wzi"),
    include_str!("fixtures/embedded/syntax-errors/fixits/readable-06.wzi"),
    include_str!("fixtures/embedded/syntax-errors/fixits/readable-07.wzi"),
    include_str!("fixtures/embedded/syntax-errors/fixits/readable-08.wzi"),
    include_str!("fixtures/embedded/templates/imports/a_bare_import_names_its_binding-01.wzi"),
];

#[test]
fn every_certain_fix_leaves_the_file_readable() {
    let mut applied = 0;
    for source in BROKEN {
        let edits = certain_edits(source);
        assert!(!edits.is_empty(), "no certain fix for:\n{source}");
        let patched = wizc::diagnostics::apply(source, &edits)
            .expect("edit application succeeds")
            .unwrap_or_else(|| panic!("fixes overlap or fall off the text:\n{source}"));
        assert_ne!(
            &patched.as_str(),
            source,
            "the fix changed nothing:\n{source}"
        );
        assert!(
            readable(&patched),
            "a machine-applicable fix left source the parser refuses\n--- in\n{source}--- out\n{patched}"
        );
        applied += 1;
    }
    assert_eq!(applied, BROKEN.len());
}

/// Applying them all is a fixpoint: nothing certain remains, and running the
/// tool again is a no-op. `wzi fix` loops precisely because one round can
/// uncover another's diagnostics, so a round that undoes itself would spin.
#[test]
fn applying_every_certain_fix_settles() {
    for source in BROKEN {
        let mut text = source.to_string();
        let mut rounds = 0;
        loop {
            let edits = certain_edits(&text);
            if edits.is_empty() {
                break;
            }
            let patched = wizc::diagnostics::apply(&text, &edits)
                .expect("edit application succeeds")
                .expect("applies");
            if patched == text {
                break;
            }
            text = patched;
            rounds += 1;
            assert!(rounds < 8, "no fixpoint after {rounds} rounds:\n{text}");
        }
    }
}

/// Edits that overlap are refused rather than raced.
#[test]
fn overlapping_edits_are_refused() {
    let edits = vec![
        TextEdit {
            span: wizc::span::Span::new(0, 4),
            replacement: "a".to_string(),
        },
        TextEdit {
            span: wizc::span::Span::new(2, 6),
            replacement: "b".to_string(),
        },
    ];
    assert!(
        wizc::diagnostics::apply("0123456789", &edits)
            .unwrap()
            .is_none()
    );
}

/// A span past the end, or inside a character, belongs to a different text.
#[test]
fn an_edit_that_does_not_fit_this_text_is_refused() {
    let past = vec![TextEdit {
        span: wizc::span::Span::new(0, 99),
        replacement: String::new(),
    }];
    assert!(wizc::diagnostics::apply("short", &past).unwrap().is_none());

    let mid_char = vec![TextEdit {
        span: wizc::span::Span::new(1, 2),
        replacement: String::new(),
    }];
    assert!(wizc::diagnostics::apply("😀", &mid_char).unwrap().is_none());
}
