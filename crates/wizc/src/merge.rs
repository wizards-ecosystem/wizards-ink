//! The `uses`-clause merge driver.
//!
//! Private effect clauses are normally written by `wzi fix`, so two branches
//! often conflict on a line neither author typed. Git cannot tell that line
//! apart from any other; this can ([docs/design/tooling.md]).
//!
//! The rule is narrow on purpose. If the two sides differ **anywhere except**
//! their `uses` clauses, the driver declines and git falls back to conflict
//! markers: a merge driver that guesses at real code is worse than no merge
//! driver. If the only disagreement is the clauses, it emits the code with the
//! three-way set merge. Removals therefore remain removals. Divergent additions
//! to public headroom are refused because their union is a public contract that
//! neither branch approved.

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::RootDatabase;
use crate::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use crate::db::SourceFile;
use crate::span::Span;
use crate::syntax::kind::NodeKind;
use crate::syntax::lexer::Lexed;
use crate::syntax::parser::Parsed;
use crate::syntax::token::TokenKind;
use crate::syntax::tree::{NodeId, SyntaxTree};

/// One function's clause, found by the name it belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Clause {
    name: String,
    public: bool,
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
pub fn merge(base: &str, ours: &str, theirs: &str) -> Result<Outcome, CompilerError> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let db = RootDatabase::default();
    let result = merge_with_request(&request, &db, base, ours, theirs)?;
    request.try_publish()?;
    Ok(result)
}

pub(crate) fn merge_with_request(
    request: &CompilerRequest,
    db: &RootDatabase,
    base: &str,
    ours: &str,
    theirs: &str,
) -> Result<Outcome, CompilerError> {
    for source in [base, ours, theirs] {
        request.admit_source("<merge>", source)?;
    }
    if ours == theirs {
        return Ok(Outcome::Merged(request.control().copy_text(ours)?));
    }
    let (base_lexed, base_parsed) = analyze(request, db, base)?;
    let (ours_lexed, ours_parsed) = analyze(request, db, ours)?;
    let (theirs_lexed, theirs_parsed) = analyze(request, db, theirs)?;
    if !base_lexed.diagnostics.is_empty()
        || !ours_lexed.diagnostics.is_empty()
        || !theirs_lexed.diagnostics.is_empty()
    {
        return Ok(Outcome::Conflict("a side does not lex"));
    }

    let base_clauses = clauses(base, &base_lexed, &base_parsed.tree);
    let ours_clauses = clauses(ours, &ours_lexed, &ours_parsed.tree);
    let theirs_clauses = clauses(theirs, &theirs_lexed, &theirs_parsed.tree);
    if ours_clauses.is_empty() != theirs_clauses.is_empty() {
        return Ok(Outcome::Conflict(
            "a clause here is not one this driver can rewrite",
        ));
    }

    // Everything but the clauses has to be identical, token for token.
    if skeleton(ours, &ours_clauses) != skeleton(theirs, &theirs_clauses) {
        return Ok(Outcome::Conflict(
            "the two sides changed more than effect clauses",
        ));
    }
    if ours_clauses.len() != theirs_clauses.len() {
        return Ok(Outcome::Conflict(
            "the two sides declare different functions",
        ));
    }

    // Rebuild ours, replacing each clause with the set merge. Back to front, so
    // earlier spans stay valid.
    let mut merged = request.control().copy_text(ours)?;
    for (mine, yours) in ours_clauses.iter().zip(&theirs_clauses).rev() {
        if mine.name != yours.name || mine.public != yours.public {
            return Ok(Outcome::Conflict(
                "the two sides declare different functions",
            ));
        }
        let Some(original) = unique_clause(&base_clauses, &mine.name) else {
            return Ok(Outcome::Conflict(
                "the base does not declare the same functions",
            ));
        };
        let effects = match merge_effects(original, mine, yours) {
            Ok(effects) => effects,
            Err(why) => return Ok(Outcome::Conflict(why)),
        };
        let replacement = if effects.is_empty() {
            String::new()
        } else {
            format!(
                " uses {}",
                effects.into_iter().collect::<Vec<_>>().join(", ")
            )
        };
        merged.replace_range(
            mine.span.start as usize..mine.span.end as usize,
            &replacement,
        );
    }
    Ok(Outcome::Merged(merged))
}

fn unique_clause<'a>(clauses: &'a [Clause], name: &str) -> Option<&'a Clause> {
    let mut found = clauses.iter().filter(|clause| clause.name == name);
    let clause = found.next()?;
    found.next().is_none().then_some(clause)
}

fn merge_effects(
    base: &Clause,
    ours: &Clause,
    theirs: &Clause,
) -> Result<BTreeSet<String>, &'static str> {
    let public = ours.public;
    let base_effects: BTreeSet<String> = base.effects.iter().cloned().collect();
    let our_effects: BTreeSet<String> = ours.effects.iter().cloned().collect();
    let their_effects: BTreeSet<String> = theirs.effects.iter().cloned().collect();
    let added_ours: BTreeSet<String> = our_effects.difference(&base_effects).cloned().collect();
    let added_theirs: BTreeSet<String> = their_effects.difference(&base_effects).cloned().collect();
    let added: BTreeSet<String> = added_ours.union(&added_theirs).cloned().collect();
    if public && added != added_ours && added != added_theirs {
        return Err("both sides added different public effect headroom");
    }
    let removed: BTreeSet<String> = base_effects
        .difference(&our_effects)
        .chain(base_effects.difference(&their_effects))
        .cloned()
        .collect();
    let mut merged = base_effects;
    merged.retain(|effect| !removed.contains(effect));
    merged.extend(added);
    Ok(merged)
}

fn analyze(
    request: &CompilerRequest,
    db: &RootDatabase,
    source: &str,
) -> Result<(Arc<Lexed>, Arc<Parsed>), CompilerError> {
    db.with_database(|db| {
        let file = SourceFile::new(
            request,
            db,
            request.control().copy_text("<merge>")?,
            request.control().copy_text(source)?,
        )?;
        Ok((request.lex(db, file)?, request.parse(db, file)?))
    })
}

/// Every function's clause, in source order. A function with no clause still
/// gets one, spanning the empty run where a clause would go, so a side that
/// gained an effect and a side that did not still line up.
fn clauses(source: &str, lexed: &Lexed, tree: &SyntaxTree) -> Vec<Clause> {
    let mut out = Vec::new();
    for item in tree.nodes_of(tree.root, NodeKind::FnItem) {
        let public = tree
            .tokens(lexed, item)
            .any(|token| token.kind == TokenKind::Pub);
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
                    public,
                    span: Span::new(start, span.end),
                    effects: effect_paths(source, tree, clause),
                });
            }
            None => {
                let Some(at) = signature_end(lexed, tree, item) else {
                    return Vec::new();
                };
                out.push(Clause {
                    name,
                    public,
                    span: Span::new(at, at),
                    effects: Vec::new(),
                });
            }
        }
    }
    out
}

/// Whether a clause holds a comment, which is text one side wrote and the
/// other did not: cutting the clause out would hide that difference.
fn clause_has_comment(lexed: &Lexed, tree: &SyntaxTree, clause: NodeId) -> bool {
    let span = tree.node(clause).span;
    lexed.tokens.iter().any(|token| {
        matches!(token.kind, TokenKind::Comment | TokenKind::DocComment)
            && token.span.start >= span.start
            && token.span.end <= span.end
    })
}

fn effect_paths(source: &str, tree: &SyntaxTree, clause: NodeId) -> Vec<String> {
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

    paths
}

/// Where a clause would start: just after the last thing the *signature* said.
///
/// Walking back from the body over whitespace is not enough: a comment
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
fn skeleton(source: &str, clauses: &[Clause]) -> String {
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
        match merge(base, ours, theirs).unwrap() {
            Outcome::Merged(text) => text,
            Outcome::Conflict(why) => panic!("expected a merge, got a conflict: {why}"),
        }
    }

    fn conflicted(base: &str, ours: &str, theirs: &str) -> &'static str {
        match merge(base, ours, theirs).unwrap() {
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
        let ours = "fn work() uses io {\n    let x = 1\n}\n";
        let theirs = "fn work() uses fs.read {\n    let x = 1\n}\n";
        assert_eq!(
            merged(BASE, ours, theirs),
            "fn work() uses fs.read, io {\n    let x = 1\n}\n"
        );
    }

    #[test]
    fn a_removal_is_not_resurrected_by_the_unchanged_side() {
        let base = "fn work() uses io {\n    let x = 1\n}\n";
        assert_eq!(merged(base, BASE, base), BASE);
        assert_eq!(merged(base, base, BASE), BASE);
    }

    #[test]
    fn independent_removals_are_combined() {
        let base = "fn work() uses fs.read, io {\n    let x = 1\n}\n";
        let ours = "fn work() uses io {\n    let x = 1\n}\n";
        let theirs = "fn work() uses fs.read {\n    let x = 1\n}\n";
        assert_eq!(merged(base, ours, theirs), BASE);
    }

    #[test]
    fn divergent_public_headroom_is_a_conflict() {
        let base = "pub fn work() {\n    let x = 1\n}\n";
        let ours = "pub fn work() uses io {\n    let x = 1\n}\n";
        let theirs = "pub fn work() uses fs.read {\n    let x = 1\n}\n";
        assert_eq!(
            conflicted(base, ours, theirs),
            "both sides added different public effect headroom"
        );
    }

    #[test]
    fn public_headroom_one_side_already_approved_can_merge() {
        let base = "pub fn work() {\n    let x = 1\n}\n";
        let ours = "pub fn work() uses io {\n    let x = 1\n}\n";
        let theirs = "pub fn work() uses fs.read, io {\n    let x = 1\n}\n";
        assert_eq!(merged(base, ours, theirs), theirs);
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
