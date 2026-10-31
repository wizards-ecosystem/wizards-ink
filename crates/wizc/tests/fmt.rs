//! The formatter's two safety properties, checked over the whole corpus and a
//! battery of adversarial layouts: formatting never changes what a program
//! means, and formatting twice equals formatting once.

use std::path::{Path, PathBuf};

use wizc::fmt;
use wizc::syntax::tree::{Child, NodeId};
use wizc::syntax::{self, lexer};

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
    let lexed = syntax::lex(source).unwrap();
    let parsed = syntax::parse(source).unwrap();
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
    if let Some(inner) = semantic_optional_inner(tree, lexed, source, node) {
        out.push("OptionalType".to_string());
        walk(tree, lexed, source, inner, out);
        out.push("/OptionalType".to_string());
        return;
    }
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
                let text = token.span.text(source);
                let text = if token.kind == wizc::syntax::token::TokenKind::StringText {
                    text.replace("\r\n", "\n").replace('\r', "\n")
                } else {
                    text.to_string()
                };
                out.push(format!("{:?}:{text}", token.kind));
            }
            Child::Node(inner) => walk(tree, lexed, source, *inner, out),
        }
    }
    out.push(format!("/{:?}", tree.kind(node)));
}

fn semantic_optional_inner(
    tree: &wizc::syntax::tree::SyntaxTree,
    lexed: &lexer::Lexed,
    source: &str,
    node: NodeId,
) -> Option<NodeId> {
    use wizc::syntax::kind::NodeKind;

    match tree.kind(node) {
        NodeKind::OptionalType => tree
            .child_nodes(node)
            .find(|child| is_type(tree.kind(*child))),
        NodeKind::PathType => {
            let mut direct = tree.node(node).children.iter().filter_map(|child| {
                let Child::Token(index) = child else {
                    return None;
                };
                let token = lexed.tokens[*index as usize];
                (!wizc::syntax::tree::is_trivia(token.kind)
                    && !matches!(
                        token.kind,
                        wizc::syntax::token::TokenKind::Newline
                            | wizc::syntax::token::TokenKind::Eof
                    ))
                .then_some(token)
            });
            let head = direct.next()?;
            if head.kind != wizc::syntax::token::TokenKind::Ident
                || head.span.text(source) != "Option"
                || direct.next().is_some()
            {
                return None;
            }
            let args = tree.node_of(node, NodeKind::TypeArgList)?;
            let mut types = tree
                .child_nodes(args)
                .filter(|child| is_type(tree.kind(*child)));
            let inner = types.next()?;
            types.next().is_none().then_some(inner)
        }
        _ => None,
    }
}

fn is_type(kind: wizc::syntax::kind::NodeKind) -> bool {
    use wizc::syntax::kind::NodeKind;

    matches!(
        kind,
        NodeKind::PathType | NodeKind::TupleType | NodeKind::FnType | NodeKind::OptionalType
    )
}

fn comments(source: &str) -> Vec<String> {
    let lexed = syntax::lex(source).unwrap();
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

/// The same lines with hostile indentation.
fn noisy(source: &str) -> String {
    source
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
        .collect()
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
/// canonical text: the formatter's output cannot depend on its input's layout,
/// only on its syntax.
#[test]
fn layout_noise_is_erased() {
    for path in corpus("v0.1") {
        let source = std::fs::read_to_string(&path).expect("readable example");
        let noisy = noisy(&source);
        let formatted = match fmt::format(&noisy) {
            Ok(formatted) => formatted,
            Err(fmt::FormatError::Diagnostics(_)) => continue,
            Err(fmt::FormatError::Compiler(error)) => panic!("{error}"),
        };
        assert_eq!(
            formatted,
            source,
            "{} did not come back from noisy layout",
            path.display()
        );
    }
}

/// Requirements sit one per line, a conformance's functions take the blank
/// line items take, and a bound keeps its path and arguments.
#[test]
fn interface_declarations_format_idempotently() {
    for (label, source) in [
        (
            "interface_declarations_format_idempotently-01",
            include_str!(
                "fixtures/embedded/programs/fmt/interface_declarations_format_idempotently-01.wzi"
            ),
        ),
        (
            "interface_declarations_format_idempotently-02",
            include_str!(
                "fixtures/embedded/programs/fmt/interface_declarations_format_idempotently-02.wzi"
            ),
        ),
    ] {
        let formatted = assert_safe(label, source);
        assert_eq!(formatted, source, "{label} is not in canonical form");
        assert_eq!(
            fmt::format(&noisy(source)).expect("noisy layout formats"),
            source,
            "{label} did not come back from noisy layout"
        );
    }
}

/// A labeled variant declaration and its construction take the constructor
/// layout: flat when it fits, one field per line with a trailing comma when not.
#[test]
fn labeled_variants_take_the_constructor_layout() {
    let canonical = include_str!(
        "fixtures/embedded/programs/fmt/labeled_variants_take_the_constructor_layout-01.wzi"
    );
    let label = "labeled_variants_take_the_constructor_layout-01";
    assert_eq!(assert_safe(label, canonical), canonical);
    let written = include_str!(
        "fixtures/embedded/layout-inputs/fmt/labeled_variants_take_the_constructor_layout-01.wzi"
    );
    assert_eq!(assert_safe(label, written), canonical);
}

/// A struct update takes the constructor layout with `..base` first, flat or
/// broken one argument per line.
#[test]
fn a_struct_update_takes_the_constructor_layout() {
    let canonical = include_str!(
        "fixtures/embedded/programs/fmt/a_struct_update_takes_the_constructor_layout-01.wzi"
    );
    let label = "a_struct_update_takes_the_constructor_layout-01";
    assert_eq!(assert_safe(label, canonical), canonical);
    let written = include_str!(
        "fixtures/embedded/layout-inputs/fmt/a_struct_update_takes_the_constructor_layout-01.wzi"
    );
    assert_eq!(assert_safe(label, written), canonical);
}

#[test]
fn adversarial_layouts() {
    let cases = [
        ("empty file", "\n"),
        ("only a comment", "// nothing here\n"),
        (
            "comment before EOF",
            include_str!("fixtures/embedded/layout-inputs/fmt/adversarial_layouts-01.wzi"),
        ),
        (
            "comment as the only block content",
            include_str!("fixtures/embedded/layout-inputs/fmt/adversarial_layouts-02.wzi"),
        ),
        (
            "comment inside an argument list",
            include_str!("fixtures/embedded/layout-inputs/fmt/adversarial_layouts-03.wzi"),
        ),
        (
            "nested closures",
            include_str!("fixtures/embedded/layout-inputs/fmt/adversarial_layouts-04.wzi"),
        ),
        (
            "deeply nested match",
            include_str!("fixtures/embedded/layout-inputs/fmt/adversarial_layouts-05.wzi"),
        ),
        (
            "inout paths and slices",
            include_str!("fixtures/embedded/layout-inputs/fmt/adversarial_layouts-06.wzi"),
        ),
        (
            "tuple assignment",
            include_str!("fixtures/embedded/layout-inputs/fmt/adversarial_layouts-07.wzi"),
        ),
        (
            "or patterns with guards",
            include_str!("fixtures/embedded/layout-inputs/fmt/adversarial_layouts-08.wzi"),
        ),
        (
            "generic signatures",
            include_str!("fixtures/embedded/layout-inputs/fmt/adversarial_layouts-09.wzi"),
        ),
        (
            "fn-typed parameters",
            include_str!("fixtures/embedded/layout-inputs/fmt/adversarial_layouts-10.wzi"),
        ),
        (
            "string holes with nested strings",
            include_str!("fixtures/embedded/layout-inputs/fmt/adversarial_layouts-11.wzi"),
        ),
        (
            "trailing commas everywhere",
            include_str!("fixtures/embedded/layout-inputs/fmt/adversarial_layouts-12.wzi"),
        ),
        (
            "line continuations",
            include_str!("fixtures/embedded/layout-inputs/fmt/adversarial_layouts-13.wzi"),
        ),
        (
            "doc comments on every item",
            include_str!("fixtures/embedded/layout-inputs/fmt/adversarial_layouts-14.wzi"),
        ),
        (
            "empty declarations",
            include_str!("fixtures/embedded/layout-inputs/fmt/adversarial_layouts-15.wzi"),
        ),
        (
            "condition and infinite loops",
            include_str!("fixtures/embedded/layout-inputs/fmt/adversarial_layouts-16.wzi"),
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
    let source =
        include_str!("fixtures/embedded/layout-inputs/fmt/output_respects_the_width-01.wzi");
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
            include_str!("fixtures/embedded/layout-inputs/fmt/audit_regressions-01.wzi"),
        ),
        (
            "struct doc comment between comma-separated fields",
            include_str!("fixtures/embedded/layout-inputs/fmt/audit_regressions-02.wzi"),
        ),
        (
            "enum variant trailing comment",
            include_str!("fixtures/embedded/layout-inputs/fmt/audit_regressions-03.wzi"),
        ),
        (
            "match arm trailing comment",
            include_str!("fixtures/embedded/layout-inputs/fmt/audit_regressions-04.wzi"),
        ),
        (
            "comment inside an enum payload",
            include_str!("fixtures/embedded/layout-inputs/fmt/audit_regressions-05.wzi"),
        ),
        // A comment just before a closing delimiter used to be glued to the
        // previous line and followed by a blank one.
        (
            "comment before a closing paren",
            include_str!("fixtures/embedded/layout-inputs/fmt/audit_regressions-06.wzi"),
        ),
        (
            "comment before a closing bracket",
            include_str!("fixtures/embedded/layout-inputs/fmt/audit_regressions-07.wzi"),
        ),
        (
            "comment after an opening bracket",
            include_str!("fixtures/embedded/layout-inputs/fmt/audit_regressions-08.wzi"),
        ),
        // A comment inside a broken method chain used to gain a stray space.
        (
            "comment inside a method chain",
            include_str!("fixtures/embedded/layout-inputs/fmt/audit_regressions-09.wzi"),
        ),
        // A comment inside a string hole must never grow a line break.
        (
            "comment inside a string hole",
            include_str!("fixtures/embedded/layout-inputs/fmt/audit_regressions-10.wzi"),
        ),
        (
            "comment inside a uses clause",
            include_str!("fixtures/embedded/layout-inputs/fmt/audit_regressions-11.wzi"),
        ),
        (
            "comment on a signature line",
            include_str!("fixtures/embedded/layout-inputs/fmt/audit_regressions-12.wzi"),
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
    let with_commas = fmt::format(include_str!(
        "fixtures/embedded/layout-inputs/fmt/a_separator_choice_never_moves_a_comment-01.wzi"
    ))
    .expect("formats");
    let with_newlines = fmt::format(include_str!(
        "fixtures/embedded/layout-inputs/fmt/a_separator_choice_never_moves_a_comment-02.wzi"
    ))
    .expect("formats");
    assert_eq!(with_commas, with_newlines);
    assert!(with_commas.contains("x: Int // c"), "{with_commas}");
}

/// The formatter must never format a dot path two different ways.
#[test]
fn spacing_in_the_input_never_survives() {
    assert_eq!(
        fmt::format(include_str!(
            "fixtures/embedded/layout-inputs/fmt/spacing_in_the_input_never_survives-01.wzi"
        ))
        .expect("formats"),
        fmt::format(include_str!(
            "fixtures/embedded/layout-inputs/fmt/spacing_in_the_input_never_survives-02.wzi"
        ))
        .expect("formats")
    );
    assert_eq!(
        fmt::format(include_str!(
            "fixtures/embedded/layout-inputs/fmt/spacing_in_the_input_never_survives-03.wzi"
        ))
        .expect("formats"),
        include_str!(
            "fixtures/embedded/layout-inputs/fmt/spacing_in_the_input_never_survives-04.wzi"
        )
    );
    assert_eq!(
        fmt::format(include_str!(
            "fixtures/embedded/layout-inputs/fmt/spacing_in_the_input_never_survives-05.wzi"
        ))
        .expect("formats"),
        include_str!(
            "fixtures/embedded/layout-inputs/fmt/spacing_in_the_input_never_survives-06.wzi"
        )
    );
}

#[test]
fn if_branches_share_one_layout() {
    assert_eq!(
        fmt::format(include_str!(
            "fixtures/embedded/layout-inputs/fmt/if_branches_share_one_layout-01.wzi"
        ))
        .expect("formats"),
        include_str!("fixtures/embedded/layout-inputs/fmt/if_branches_share_one_layout-02.wzi")
    );
}

/// `if let` joins its chain's one layout group and `while let` takes the
/// `while` layout ([ADR-0108], [ADR-0136]).
#[test]
fn conditional_patterns_take_the_if_and_while_layouts() {
    let canonical = include_str!(
        "fixtures/embedded/layout-inputs/fmt/conditional_patterns_take_the_if_and_while_layouts-02.wzi"
    );
    let noisy = include_str!(
        "fixtures/embedded/layout-inputs/fmt/conditional_patterns_take_the_if_and_while_layouts-01.wzi"
    );
    assert_eq!(assert_safe("noisy conditional patterns", noisy), canonical);
    assert_eq!(
        assert_safe("canonical conditional patterns", canonical),
        canonical
    );
}

/// A chain is one expression on the comparison level: it breaks before an
/// operator like any binary run, and a parenthesized comparison stays one
/// operand ([ADR-0136]).
#[test]
fn ordering_chains_format_as_one_expression() {
    let canonical = include_str!(
        "fixtures/embedded/layout-inputs/fmt/ordering_chains_format_as_one_expression-02.wzi"
    );
    let noisy = include_str!(
        "fixtures/embedded/layout-inputs/fmt/ordering_chains_format_as_one_expression-01.wzi"
    );
    assert_eq!(assert_safe("noisy chains", noisy), canonical);
    assert_eq!(assert_safe("canonical chains", canonical), canonical);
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
    let refused = fmt::format(&format!(
        include_str!("fixtures/embedded/templates/fmt/deep_expressions_do_not_overflow-01.wzi"),
        long = long
    ));
    let fmt::FormatError::Diagnostics(diagnostics) =
        refused.expect_err("a chain past the bound is refused")
    else {
        panic!("expected semantic diagnostics");
    };
    let codes: Vec<&str> = diagnostics.iter().map(|d| d.code).collect();
    assert!(codes.contains(&"nesting-limit"), "{codes:?}");

    // One a person might actually write still formats, on an ordinary stack.
    let ordinary = std::iter::repeat_n("1", 200)
        .collect::<Vec<_>>()
        .join(" + ");
    assert!(
        fmt::format(&format!(
            include_str!("fixtures/embedded/templates/fmt/deep_expressions_do_not_overflow-02.wzi"),
            ordinary = ordinary
        ))
        .is_ok()
    );
}

#[test]
fn later_examples_are_canonical_and_stable() {
    for path in corpus("v0.2").into_iter().chain(corpus("v0.3")) {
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
    let canonical = include_str!(
        "fixtures/embedded/layout-inputs/fmt/every_line_ending_is_written_back_as_lf-01.wzi"
    );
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

/// Bit operators are spaced like the other binary operators, `>>` keeps its
/// two closers together, prefix `~` stays flush, and a long chain breaks
/// before its loosest operator ([ADR-0157]).
#[test]
fn bit_operators_format_flush_and_spaced() {
    let canonical =
        include_str!("fixtures/embedded/programs/fmt/bit_operators_format_flush_and_spaced-01.wzi");
    let flush = include_str!(
        "fixtures/embedded/layout-inputs/fmt/bit_operators_format_flush_and_spaced-01.wzi"
    );
    assert_eq!(assert_safe("bit operators", flush), canonical);
    assert_eq!(assert_safe("canonical bit operators", canonical), canonical);
    assert_eq!(
        fmt::format(&noisy(canonical)).expect("noisy layout formats"),
        canonical
    );
}
