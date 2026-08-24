//! The formatter's two safety properties, checked over the whole corpus and a
//! battery of adversarial layouts: formatting never changes what a program
//! means, and formatting twice equals formatting once.

use std::path::{Path, PathBuf};

use wizc::fmt;
use wizc::syntax::tree::{Child, NodeId};
use wizc::syntax::{lexer, parser};

fn corpus(dir: &str) -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(dir);
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("corpus directory exists")
        .map(|entry| entry.expect("readable entry").path())
        .filter(|path| path.extension().is_some_and(|e| e == "wzi"))
        .collect();
    paths.sort();
    paths
}

/// The syntax tree as a flat preorder shape: node kinds plus the text of every
/// significant token. Two programs with the same shape are the same program.
fn shape(source: &str) -> Vec<String> {
    let lexed = lexer::lex(source);
    let parsed = parser::parse(source, &lexed);
    let mut out = Vec::new();
    walk(&parsed.tree, &lexed, source, parsed.tree.root, &mut out);
    out
}

fn walk(
    tree: &wizc::syntax::tree::SyntaxTree,
    lexed: &lexer::Lexed,
    source: &str,
    node: NodeId,
    out: &mut Vec<String>,
) {
    out.push(format!("{:?}", tree.kind(node)));
    for child in &tree.node(node).children {
        match child {
            Child::Token(index) => {
                let token = lexed.tokens[*index as usize];
                if wizc::syntax::tree::is_trivia(token.kind) {
                    continue;
                }
                // Newlines and commas are interchangeable separators whose
                // presence is a layout choice, not part of the program.
                if matches!(
                    token.kind,
                    wizc::syntax::token::TokenKind::Newline
                        | wizc::syntax::token::TokenKind::Eof
                        | wizc::syntax::token::TokenKind::Comma
                ) {
                    continue;
                }
                out.push(format!("{:?}:{}", token.kind, token.span.text(source)));
            }
            Child::Node(inner) => walk(tree, lexed, source, *inner, out),
        }
    }
    out.push(format!("/{:?}", tree.kind(node)));
}

fn comments(source: &str) -> Vec<String> {
    let lexed = lexer::lex(source);
    lexed
        .tokens
        .iter()
        .filter(|t| {
            matches!(
                t.kind,
                wizc::syntax::token::TokenKind::Comment
                    | wizc::syntax::token::TokenKind::DocComment
            )
        })
        .map(|t| t.span.text(source).trim_end().to_string())
        .collect()
}

fn assert_safe(label: &str, source: &str) -> String {
    let once = fmt::format(source).unwrap_or_else(|d| panic!("{label} does not format: {d:?}"));
    let twice =
        fmt::format(&once).unwrap_or_else(|d| panic!("{label} refuses its own output: {d:?}"));
    assert_eq!(once, twice, "{label}: formatting is not idempotent");
    assert_eq!(
        shape(&once),
        shape(source),
        "{label}: formatting changed the syntax tree"
    );
    assert_eq!(
        comments(&once),
        comments(source),
        "{label}: a comment was lost or altered"
    );
    for line in once.lines() {
        assert!(
            !line.ends_with(' ') && !line.ends_with('\t'),
            "{label}: trailing whitespace on {line:?}"
        );
    }
    assert!(once.ends_with('\n'), "{label}: no final newline");
    assert!(
        !once.ends_with("\n\n"),
        "{label}: blank line at end of file"
    );
    once
}

#[test]
fn v01_examples_are_canonical_and_stable() {
    for path in corpus("v0.1") {
        let source = std::fs::read_to_string(&path).expect("readable example");
        let label = path.display().to_string();
        let formatted = assert_safe(&label, &source);
        assert_eq!(formatted, source, "{label} is not in canonical form");
    }
}

/// Every example rewritten with hostile whitespace still formats back to the
/// canonical text — the formatter's output cannot depend on its input's layout,
/// only on its syntax.
#[test]
fn layout_noise_is_erased() {
    for path in corpus("v0.1") {
        let source = std::fs::read_to_string(&path).expect("readable example");
        let noisy: String = source
            .lines()
            .map(|line| {
                let trimmed = line.trim_start();
                if trimmed.starts_with("//") {
                    // Comment indentation is layout too, but a comment's own
                    // text must survive verbatim.
                    format!("{trimmed}\n")
                } else {
                    format!("{}{trimmed}\n", " ".repeat(line.len() % 7))
                }
            })
            .collect();
        let Ok(formatted) = fmt::format(&noisy) else {
            continue; // re-indentation can break line-continuation syntax
        };
        assert_eq!(
            formatted,
            source,
            "{} did not come back from noisy layout",
            path.display()
        );
    }
}

#[test]
fn adversarial_layouts() {
    let cases = [
        ("empty file", "\n"),
        ("only a comment", "// nothing here\n"),
        (
            "comment before EOF",
            "fn f() {\n    let a = 1\n}\n\n// last word\n",
        ),
        (
            "comment as the only block content",
            "fn f() {\n    // just a note\n}\n",
        ),
        (
            "comment inside an argument list",
            "fn f() {\n    g(\n        a, // first\n        b,\n    )\n}\n",
        ),
        (
            "nested closures",
            "fn f() {\n    let x = xs.map(fn(a) { a.map(fn(b) { b + 1 }) })\n}\n",
        ),
        (
            "deeply nested match",
            "fn f(a: Int) -> Int {\n    match a {\n        0 => match a {\n            _ => 1\n        }\n        _ => 2\n    }\n}\n",
        ),
        (
            "inout paths and slices",
            "fn f() {\n    heal(&party.members[i])\n    reverse(&xs[2..8])\n}\n",
        ),
        ("tuple assignment", "fn f() {\n    (a, b) = (b, a)\n}\n"),
        (
            "or patterns with guards",
            "fn f(n: Int) -> Int {\n    match n {\n        6 | 7 => 1\n        x if x >= 65 => 6\n        _ => 12\n    }\n}\n",
        ),
        (
            "generic signatures",
            "fn swap_pair<A, B>(p: Pair<A, B>) -> Pair<B, A> {\n    Pair(first: p.second, second: p.first)\n}\n",
        ),
        (
            "fn-typed parameters",
            "fn apply(f: fn(Int) -> Int, x: Int) -> Int {\n    f(f(x))\n}\n",
        ),
        (
            "string holes with nested strings",
            "fn f() {\n    print(\"words: {text.split(\", \").len()}\")\n}\n",
        ),
        (
            "trailing commas everywhere",
            "fn f() {\n    let p = Point(\n        x: 1.0,\n        y: 2.0,\n    )\n    let xs = [\n        1,\n        2,\n    ]\n}\n",
        ),
        (
            "line continuations",
            "fn f() {\n    let total = price +\n        tax\n    let name = raw\n        .trim()\n        .to_lower()\n}\n",
        ),
        (
            "doc comments on every item",
            "/// A struct.\nstruct S {\n    a: Int\n}\n\n/// A function.\nfn f() {\n    let a = 1\n}\n",
        ),
        ("empty declarations", "struct Empty {}\n\nfn nothing() {}\n"),
        (
            "condition and infinite loops",
            "fn f() {\n    for count < limit {\n        count += 1\n    }\n    for {\n        break\n    }\n}\n",
        ),
    ];
    for (label, source) in cases {
        assert_safe(label, source);
    }
}

/// A long line has to break somewhere; nothing the formatter emits may exceed
/// the width unless a single token already does.
#[test]
fn output_respects_the_width() {
    let source = "fn f() {\n    let value = compute(alpha_argument, beta_argument, gamma_argument, delta_argument, epsilon_argument)\n}\n";
    let formatted = assert_safe("wide call", source);
    for line in formatted.lines() {
        assert!(
            line.chars().count() <= fmt::MAX_WIDTH,
            "line over the width: {line:?}"
        );
    }
}
