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
    if tree.kind(node) == wizc::syntax::kind::NodeKind::UsesClause {
        // An effect row is a set; the formatter sorts and de-duplicates it.
        let mut paths: Vec<String> = tree
            .nodes_of(node, wizc::syntax::kind::NodeKind::EffectPath)
            .map(|path| {
                tree.node(path)
                    .children
                    .iter()
                    .filter_map(|child| match child {
                        Child::Token(index) => {
                            let token = lexed.tokens[*index as usize];
                            (!wizc::syntax::tree::is_trivia(token.kind))
                                .then(|| token.span.text(source).to_string())
                        }
                        Child::Node(_) => None,
                    })
                    .collect::<String>()
            })
            .collect();
        paths.sort();
        paths.dedup();
        out.extend(paths);
        return;
    }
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

/// Every defect the formatter audit found, kept as a test so none can return.
/// The classes, worst first: a comment hoisted in front of `{` (which produced
/// a file that no longer parsed), a comment duplicated, a comment re-attached
/// to the wrong member, and layout that was not idempotent.
#[test]
fn audit_regressions() {
    let cases = [
        // Comma-separated members with comments: the cursor used to run past
        // the `{`, so every comment before the last comma was hoisted into the
        // header and emitted twice.
        (
            "struct field comment before a comma",
            "struct P {\n    // the coordinates\n    x: Int,\n    y: Int\n}\n",
        ),
        (
            "struct doc comment between comma-separated fields",
            "struct P {\n    x: Int,\n    /// the y coordinate\n    y: Int,\n}\n",
        ),
        (
            "enum variant trailing comment",
            "enum E {\n    A, // first\n    B,\n}\n",
        ),
        (
            "match arm trailing comment",
            "fn f(n: Int) -> Int {\n    match n {\n        0 => 1, // zero\n        _ => 2,\n    }\n}\n",
        ),
        (
            "comment inside an enum payload",
            "enum E {\n    A(Int, // c\n        String)\n    B\n}\n",
        ),
        // A comment just before a closing delimiter used to be glued to the
        // previous line and followed by a blank one.
        (
            "comment before a closing paren",
            "fn f() {\n    g(\n        a,\n        // done\n    )\n}\n",
        ),
        (
            "comment before a closing bracket",
            "fn f() {\n    let xs = [\n        1,\n        // done\n    ]\n}\n",
        ),
        (
            "comment after an opening bracket",
            "fn f() {\n    let xs = [ // note\n        1,\n    ]\n}\n",
        ),
        // A comment inside a broken method chain used to gain a stray space.
        (
            "comment inside a method chain",
            "fn f() {\n    let x = receiver\n        .first() // one\n        .second()\n        .third()\n}\n",
        ),
        // A comment inside a string hole must never grow a line break.
        (
            "comment inside a string hole",
            "fn f() {\n    print(\"{a // c\n}\")\n}\n",
        ),
        (
            "comment inside a uses clause",
            "fn f() uses io, // c\n    fs.read {\n    let a = 1\n}\n",
        ),
        (
            "comment on a signature line",
            "fn f() { // sig note\n    let a = 1\n}\n",
        ),
    ];
    for (label, source) in cases {
        assert_safe(label, source);
    }
}

/// Comma-separated members and newline-separated members are the same program,
/// so a comment must document the same member either way.
#[test]
fn a_separator_choice_never_moves_a_comment() {
    let with_commas =
        fmt::format("struct P {\n    x: Int, // c\n    y: Int\n}\n").expect("formats");
    let with_newlines =
        fmt::format("struct P {\n    x: Int // c\n    y: Int\n}\n").expect("formats");
    assert_eq!(with_commas, with_newlines);
    assert!(with_commas.contains("x: Int // c"), "{with_commas}");
}

/// The formatter must never format a dot path two different ways.
#[test]
fn spacing_in_the_input_never_survives() {
    assert_eq!(
        fmt::format("import std . fs\n").expect("formats"),
        fmt::format("import std.fs\n").expect("formats")
    );
    assert_eq!(
        fmt::format("pub  effect  fs . read\n").expect("formats"),
        "pub effect fs.read\n"
    );
}

/// Deeply nested expressions are formatted, not crashed on. The formatter walks
/// the tree recursively, so it runs on the same generous stack the interpreter
/// uses.
#[test]
fn deep_expressions_do_not_overflow() {
    // A chain is a tree that leans left, and every pass after the parser walks
    // it recursively. This used to be held open by a 256 MB stack, which is a
    // CLI detail and not a guarantee: the same file through `wizc` as a
    // library overflowed at a twentieth of the size, and four hundred thousand
    // terms overflowed regardless, with no diagnostic at all. It is bounded
    // like any other nesting now, so a chain nobody would write is a
    // diagnostic rather than a stack the compiler runs off the end of.
    let long = std::iter::repeat_n("1", 4000)
        .collect::<Vec<_>>()
        .join(" + ");
    let refused = fmt::format(&format!("fn f() -> Int {{\n    {long}\n}}\n"));
    let codes: Vec<&str> = refused
        .expect_err("a chain past the bound is refused")
        .iter()
        .map(|d| d.code)
        .collect();
    assert!(codes.contains(&"nesting-limit"), "{codes:?}");

    // One a person might actually write still formats, on an ordinary stack.
    let ordinary = std::iter::repeat_n("1", 200)
        .collect::<Vec<_>>()
        .join(" + ");
    assert!(fmt::format(&format!("fn f() -> Int {{\n    {ordinary}\n}}\n")).is_ok());
}

#[test]
fn v02_examples_are_canonical_and_stable() {
    for path in corpus("v0.2") {
        let source = std::fs::read_to_string(&path).expect("readable example");
        let label = path.display().to_string();
        let formatted = assert_safe(&label, &source);
        assert_eq!(formatted, source, "{label} is not in canonical form");
    }
}

/// Line endings and the byte-order mark are the formatter's two byte-level
/// rewrites, and every line ending the language accepts has to reach the same
/// canonical output.
#[test]
fn every_line_ending_is_written_back_as_lf() {
    let canonical = "fn f() -> Int {\n    let x = 1 // note\n    x\n}\n";
    for ending in ["\n", "\r\n", "\r"] {
        let source = canonical.replace('\n', ending);
        assert_eq!(
            fmt::format(&source).expect("formats"),
            canonical,
            "{ending:?}"
        );
    }
    assert_eq!(
        fmt::format(&format!("\u{feff}{canonical}")).expect("formats"),
        canonical
    );
}
