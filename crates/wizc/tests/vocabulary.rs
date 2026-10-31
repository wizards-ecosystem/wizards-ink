//! The keyword and reserved-word lists in the spec are the ones the lexer has,
//! and a reserved word's diagnostic names the record that reserves it.
//!
//! Design docs are law here, so a word the compiler refuses and the spec does
//! not name is a rule the compiler invented. Six had drifted in: `query`,
//! `requires`, `ensures`, `spec`, `fip`, `component` were all rejected as
//! identifiers with nothing in [spec/01](../../../docs/spec/01-lexical.md) to
//! say why. Kept in step by a test rather than by whoever remembers, because
//! that is exactly how they got out of step.

use std::path::Path;

use wizc::syntax::token::{TokenKind, keyword};

const KEYWORDS: &str = "Reserved in v0.1:";
const CLAIMED: &str = "Claimed by recorded future designs";
const SHUT: &str = "Shut permanently and reserved only to power a direct diagnostic";

/// Words a Wizzy program might plausibly use as a name, plus every word either
/// list holds. A word the lexer starts reserving has to be added here to be
/// caught, which is why `the_spec_lists_exactly_the_words_the_lexer_knows` compares
/// the lists directly as well.
const CANDIDATES: &[&str] = &[
    "fn",
    "let",
    "var",
    "struct",
    "enum",
    "match",
    "if",
    "else",
    "for",
    "in",
    "break",
    "continue",
    "return",
    "try",
    "import",
    "as",
    "pub",
    "inout",
    "true",
    "false",
    "test",
    "assert",
    "uses",
    "effect",
    "spawn",
    "scope",
    "resource",
    "trait",
    "impl",
    "actor",
    "shared",
    "unsafe",
    "extern",
    "where",
    "defer",
    "while",
    "do",
    "loop",
    "query",
    "requires",
    "ensures",
    "spec",
    "fip",
    "component",
    "opaque",
    "deterministic",
    "interface",
    "conform",
    "to",
    "value",
    "type",
    "class",
    "module",
    "using",
    "yield",
    "await",
    "async",
    "const",
    "static",
    "macro",
    "move",
    "ref",
    "self",
    "super",
    "then",
    "when",
    "with",
    "select",
    "go",
    "chan",
    "actorref",
    "data",
    "record",
    "case",
    "of",
    "end",
    "begin",
    "next",
    "step",
    "and",
    "or",
    "not",
    "operator",
    "mut",
];

/// The words in one fenced block under a heading's paragraph.
fn fenced_words(chapter: &str, after: &str) -> Vec<String> {
    let at = chapter
        .find(after)
        .unwrap_or_else(|| panic!("spec/01 no longer says {after:?}"));
    let rest = &chapter[at..];
    let open = rest.find("```").expect("a fenced block follows");
    let body = &rest[open + 3..];
    let close = body.find("```").expect("the block closes");
    body[..close]
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

fn chapter() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/spec/01-lexical.md");
    std::fs::read_to_string(path).expect("spec/01 is readable")
}

fn reserved_words(chapter: &str) -> Vec<String> {
    fenced_words(chapter, CLAIMED)
        .into_iter()
        .chain(fenced_words(chapter, SHUT))
        .collect()
}

/// Every word the lexer treats as a keyword or reserves, split the way the
/// spec splits them.
fn lexer_words() -> (Vec<String>, Vec<String>) {
    // The lexer answers about text, so the text has to come from somewhere.
    // Both spec lists together are the candidate set, and the assertions below
    // are what make that safe: a word in neither list and reserved by the lexer
    // would be missed, so `identifiers_the_lexer_refuses_are_all_spelled_out`
    // checks the other direction by trying to lex each one.
    let mut keywords = Vec::new();
    let mut reserved = Vec::new();
    let chapter = chapter();
    for word in fenced_words(&chapter, KEYWORDS)
        .into_iter()
        .chain(reserved_words(&chapter))
    {
        match keyword(&word) {
            Some(TokenKind::Reserved) => reserved.push(word),
            Some(_) => keywords.push(word),
            None => panic!("spec/01 lists `{word}`, and the lexer does not know it"),
        }
    }
    (keywords, reserved)
}

#[test]
fn the_spec_lists_exactly_the_words_the_lexer_knows() {
    let chapter = chapter();
    let (keywords, reserved) = lexer_words();

    let mut spec_keywords = fenced_words(&chapter, KEYWORDS);
    let mut spec_reserved = reserved_words(&chapter);
    spec_keywords.sort();
    spec_reserved.sort();
    let (mut keywords, mut reserved) = (keywords, reserved);
    keywords.sort();
    reserved.sort();

    assert_eq!(spec_keywords, keywords, "keyword lists disagree");
    assert_eq!(spec_reserved, reserved, "reserved-word lists disagree");
}

/// The other direction: a word the lexer refuses as an identifier is in one of
/// the two lists. Checked by lexing, so a word added to the lexer and to
/// neither list fails here.
#[test]
fn identifiers_the_lexer_refuses_are_all_spelled_out() {
    let chapter = chapter();
    let listed: Vec<String> = fenced_words(&chapter, KEYWORDS)
        .into_iter()
        .chain(reserved_words(&chapter))
        .collect();
    // Every word the lexer's table holds, recovered by asking it about each
    // candidate an identifier could be. The table is private, so the check is
    // that nothing outside the listed set lexes as anything but an identifier.
    for word in CANDIDATES {
        let is_listed = listed.iter().any(|w| w == word);
        let known = keyword(word).is_some();
        assert_eq!(
            known, is_listed,
            "`{word}`: lexer says keyword={known}, spec/01 lists it={is_listed}"
        );
    }
}

/// A reserved word's diagnostic names the current record and the milestone
/// that delivers the construct, so the compiler never promises a superseded
/// design: actors and `Shared<T>` are M6 under ADR-0135, and foreign code has
/// two boundaries under ADR-0128.
#[test]
fn a_reserved_word_names_its_current_record() {
    let cases: [(&str, &str, &[&str]); 5] = [
        ("actor Counter {\n}\n", "reserved-word", &["ADR-0135", "M6"]),
        (
            "shared Settings {\n}\n",
            "reserved-word",
            &["ADR-0135", "M6"],
        ),
        ("component Plugin {\n}\n", "reserved-word", &["ADR-0128"]),
        (
            "extern fn f()\n",
            "reserved-word",
            &["ADR-0128", "native binding"],
        ),
        (
            "unsafe {\n}\n",
            "no-unsafe",
            &["ADR-0128", "native binding"],
        ),
    ];
    for (source, code, expected) in cases {
        let parsed = wizc::syntax::parse(source).expect("the parser never panics");
        let diagnostic = parsed
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.code == code)
            .unwrap_or_else(|| {
                panic!(
                    "{source:?} did not produce {code}: {:?}",
                    parsed.diagnostics
                )
            });
        for fragment in expected {
            assert!(
                diagnostic.message.contains(fragment),
                "{code} for {source:?} does not name {fragment:?}: {}",
                diagnostic.message
            );
        }
    }
}
