//! The `uses`-clause merge driver.
//!
//! Effect clauses are written by `wzi fix`, not by hand, so two branches that
//! touch the same function almost always conflict on a line neither author
//! typed. Git cannot tell that line apart from any other; this can
//! ([docs/design/tooling.md]).
//!
//! The rule is narrow on purpose. If the two sides differ **anywhere except**
//! their `uses` clauses, the driver declines and git falls back to conflict
//! markers — a merge driver that guesses at real code is worse than no merge
//! driver. If the only disagreement is the clauses, it emits the code with the
//! **union** of both sides' effects. A union is never a silent lie: a clause
//! that is too small is unsound, but one that is too big is a `dead-effect`
//! error with a machine-applicable fix, so the worst case is a program that
//! refuses to compile and tells you to run `wzi fix`.

use std::collections::BTreeSet;

use crate::span::Span;
use crate::syntax::kind::NodeKind;
use crate::syntax::lexer::{self, Lexed};
use crate::syntax::parser;
use crate::syntax::token::TokenKind;
use crate::syntax::tree::{NodeId, SyntaxTree};

/// One function's clause, found by the name it belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Clause {
    name: String,
    /// The whole ` uses a, b` run, so replacing it needs no re-lexing.
    span: Span,
    effects: Vec<String>,
}

#[derive(Debug)]
pub enum Outcome {
    /// The sides agreed, or disagreed only about effects.
    Merged(String),
    /// Real code differs; git should show the conflict.
    Conflict(&'static str),
}

/// Merges two versions of one file.
pub fn merge(_base: &str, ours: &str, theirs: &str) -> Outcome {
    if ours == theirs {
        return Outcome::Merged(ours.to_string());
    }
    let (ours_lexed, ours_tree) = analyze(ours);
    let (theirs_lexed, theirs_tree) = analyze(theirs);
    if !ours_lexed.diagnostics.is_empty() || !theirs_lexed.diagnostics.is_empty() {
        return Outcome::Conflict("a side does not lex");
    }

    let ours_clauses = clauses(ours, &ours_lexed, &ours_tree);
    let theirs_clauses = clauses(theirs, &theirs_lexed, &theirs_tree);
    if ours_clauses.is_empty() != theirs_clauses.is_empty() {
        return Outcome::Conflict("a clause here is not one this driver can rewrite");
    }

    // Everything but the clauses has to be identical, token for token.
    if skeleton(ours, &ours_lexed, &ours_clauses)
        != skeleton(theirs, &theirs_lexed, &theirs_clauses)
    {
        return Outcome::Conflict("the two sides changed more than effect clauses");
    }
    if ours_clauses.len() != theirs_clauses.len() {
        return Outcome::Conflict("the two sides declare different functions");
    }

    // Rebuild ours, replacing each clause with the union. Back to front, so
    // earlier spans stay valid.
    let mut merged = ours.to_string();
    for (mine, yours) in ours_clauses.iter().zip(&theirs_clauses).rev() {
        if mine.name != yours.name {
            return Outcome::Conflict("the two sides declare different functions");
        }
        let union: BTreeSet<&str> = mine
            .effects
            .iter()
            .chain(&yours.effects)
            .map(String::as_str)
            .collect();
        let replacement = if union.is_empty() {
            String::new()
        } else {
            format!(" uses {}", union.into_iter().collect::<Vec<_>>().join(", "))
        };
        merged.replace_range(
            mine.span.start as usize..mine.span.end as usize,
            &replacement,
        );
    }
    Outcome::Merged(merged)
}

fn analyze(source: &str) -> (Lexed, SyntaxTree) {
    let lexed = lexer::lex(source);
    let parsed = parser::parse(source, &lexed);
    (lexed, parsed.tree)
}

/// Every function's clause, in source order. A function with no clause still
/// gets one, spanning the empty run where a clause would go, so a side that
/// gained an effect and a side that did not still line up.
fn clauses(source: &str, lexed: &Lexed, tree: &SyntaxTree) -> Vec<Clause> {
    let mut out = Vec::new();
    for item in tree.nodes_of(tree.root, NodeKind::FnItem) {
        let Some(name) = tree
            .tokens(lexed, item)
            .find(|token| token.kind == TokenKind::Ident)
            .map(|token| token.span.text(source).to_string())
        else {
            continue;
        };
        match tree.nodes_of(item, NodeKind::UsesClause).next() {
            Some(clause) => {
                if clause_has_comment(lexed, tree, clause) {
                    return Vec::new();
                }
                let span = tree.node(clause).span;
                // Take the space before `uses` too, so removing the clause
                // leaves no trailing space behind.
                let start = source[..span.start as usize]
                    .rfind(|c: char| !c.is_whitespace())
                    .map(|at| at + 1)
                    .unwrap_or(span.start as usize) as u32;
                out.push(Clause {
                    name,
                    span: Span::new(start, span.end),
                    effects: effect_paths(source, lexed, tree, clause),
                });
            }
            None => {
                let Some(at) = signature_end(lexed, tree, item) else {
                    return Vec::new();
                };
                out.push(Clause {
                    name,
                    span: Span::new(at, at),
                    effects: Vec::new(),
                });
            }
        }
    }
    out
}

/// Whether a clause holds a comment, which is text one side wrote and the
/// other did not — cutting the clause out would hide that difference.
fn clause_has_comment(lexed: &Lexed, tree: &SyntaxTree, clause: NodeId) -> bool {
    let span = tree.node(clause).span;
    lexed.tokens.iter().any(|token| {
        matches!(token.kind, TokenKind::Comment | TokenKind::DocComment)
            && token.span.start >= span.start
            && token.span.end <= span.end
    })
}

fn effect_paths(source: &str, lexed: &Lexed, tree: &SyntaxTree, clause: NodeId) -> Vec<String> {
    let mut paths = Vec::new();
    for path in tree.nodes_of(clause, NodeKind::EffectPath) {
        let span = tree.node(path).span;
        let text: String = span
            .text(source)
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        if !text.is_empty() {
            paths.push(text);
        }
    }
    let _ = lexed;
    paths
}

/// Where a clause would start: just after the last thing the *signature* said.
///
/// Walking back from the body over whitespace is not enough — a comment
/// between the signature and the brace would swallow the clause, and a clause
/// inside a comment is a clause that silently does not exist.
fn signature_end(lexed: &Lexed, tree: &SyntaxTree, item: NodeId) -> Option<u32> {
    let body = tree
        .nodes_of(item, NodeKind::Block)
        .next()
        .map(|block| tree.node(block).span.start)?;
    let start = tree.node(item).span.start;
    let mut end = None;
    for token in &lexed.tokens {
        if token.span.start < start {
            continue;
        }
        if token.span.end > body {
            break;
        }
        match token.kind {
            TokenKind::Whitespace | TokenKind::Newline => {}
            // A comment here means the signature and its body are separated by
            // something this driver must not write through.
            TokenKind::Comment | TokenKind::DocComment => {
                if end.is_some() {
                    return None;
                }
            }
            TokenKind::LBrace => break,
            _ => end = Some(token.span.end),
        }
    }
    end
}

/// The file with every clause cut out, so two sides can be compared on the
/// code alone.
fn skeleton(source: &str, lexed: &Lexed, clauses: &[Clause]) -> String {
    let _ = lexed;
    let mut out = source.to_string();
    for clause in clauses.iter().rev() {
        out.replace_range(clause.span.start as usize..clause.span.end as usize, "");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn merged(base: &str, ours: &str, theirs: &str) -> String {
        match merge(base, ours, theirs) {
            Outcome::Merged(text) => text,
            Outcome::Conflict(why) => panic!("expected a merge, got a conflict: {why}"),
        }
    }

    fn conflicted(base: &str, ours: &str, theirs: &str) -> &'static str {
        match merge(base, ours, theirs) {
            Outcome::Merged(text) => panic!("expected a conflict, got:\n{text}"),
            Outcome::Conflict(why) => why,
        }
    }

    const BASE: &str = "fn work() {\n    let x = 1\n}\n";

    #[test]
    fn one_side_gained_an_effect() {
        let ours = "fn work() uses io {\n    let x = 1\n}\n";
        assert_eq!(merged(BASE, ours, BASE), ours);
        assert_eq!(merged(BASE, BASE, ours), ours);
    }

    #[test]
    fn both_sides_gained_a_different_one() {
        // The union is never a silent lie: too many effects is a `dead-effect`
        // error with a machine-applicable fix, and `wzi fix` trims it.
        let ours = "fn work() uses io {\n    let x = 1\n}\n";
        let theirs = "fn work() uses fs.read {\n    let x = 1\n}\n";
        assert_eq!(
            merged(BASE, ours, theirs),
            "fn work() uses fs.read, io {\n    let x = 1\n}\n"
        );
    }

    #[test]
    fn a_clause_that_only_reordered_merges_to_the_same_thing() {
        let ours = "fn work() uses fs.read, io {\n    let x = 1\n}\n";
        let theirs = "fn work() uses io, fs.read {\n    let x = 1\n}\n";
        assert_eq!(merged(BASE, ours, theirs), ours);
    }

    #[test]
    fn every_function_is_merged_independently() {
        let base = "fn a() {\n    let x = 1\n}\n\nfn b() {\n    let y = 2\n}\n";
        let ours = "fn a() uses io {\n    let x = 1\n}\n\nfn b() {\n    let y = 2\n}\n";
        let theirs = "fn a() {\n    let x = 1\n}\n\nfn b() uses fs.read {\n    let y = 2\n}\n";
        assert_eq!(
            merged(base, ours, theirs),
            "fn a() uses io {\n    let x = 1\n}\n\nfn b() uses fs.read {\n    let y = 2\n}\n"
        );
    }

    #[test]
    fn real_code_is_left_to_git() {
        let ours = "fn work() uses io {\n    let x = 2\n}\n";
        let theirs = "fn work() {\n    let x = 3\n}\n";
        assert_eq!(
            conflicted(BASE, ours, theirs),
            "the two sides changed more than effect clauses"
        );
    }

    #[test]
    fn a_new_function_is_left_to_git() {
        let ours = "fn work() {\n    let x = 1\n}\n\nfn extra() {\n}\n";
        assert_eq!(
            conflicted(BASE, ours, BASE),
            "the two sides changed more than effect clauses"
        );
    }

    #[test]
    fn identical_sides_need_no_thought() {
        assert_eq!(merged(BASE, BASE, BASE), BASE);
    }

    #[test]
    fn a_return_type_or_generics_do_not_confuse_the_clause() {
        let base = "fn work<T: Show>(x: T) -> Int {\n    1\n}\n";
        let ours = "fn work<T: Show>(x: T) -> Int uses io {\n    1\n}\n";
        assert_eq!(merged(base, ours, base), ours);
    }
}
