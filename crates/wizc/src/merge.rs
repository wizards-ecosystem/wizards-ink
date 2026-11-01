//! The `uses`-clause merge driver ([docs/design/tooling.md]): a three-way set merge of each clause.
//! Any other difference declines to git.

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::RootDatabase;
use crate::compiler_control::{CompilerError, CompilerRequest, publish_default};
use crate::db::SourceFile;
use crate::span::Span;
use crate::syntax::kind::NodeKind;
use crate::syntax::lexer::Lexed;
use crate::syntax::parser::Parsed;
use crate::syntax::token::TokenKind;
use crate::syntax::tree::{NodeId, SyntaxTree};

struct Clause {
    name: String,
    public: bool,
    /// The whole ` uses a, b` run, so replacing it needs no re-lexing.
    span: Span,
    /// What precedes `uses` in that run: a space, or a comment's line break and the indent.
    lead: String,
    effects: Vec<String>,
}

#[derive(Debug)]
pub enum Outcome {
    /// The sides agreed, or disagreed only about effects.
    Merged(String),
    /// Real code differs; git should show the conflict.
    Conflict(&'static str),
}

pub fn merge(base: &str, ours: &str, theirs: &str) -> Result<Outcome, CompilerError> {
    let db = RootDatabase::default();
    publish_default(|request| merge_with_request(request, &db, base, ours, theirs))
}

pub(super) fn merge_with_request(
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
    with_merged_clauses(request, ours, &base_clauses, &ours_clauses, &theirs_clauses)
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
            &request.control().copy_text("<merge>")?,
            &request.control().copy_text(source)?,
        )?;
        Ok((request.lex(db, file)?, request.parse(db, file)?))
    })
}

/// Every function's clause in source order; empty when one cannot be rewritten.
fn clauses(source: &str, lexed: &Lexed, tree: &SyntaxTree) -> Vec<Clause> {
    let mut clauses = Vec::new();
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
        let Some((span, lead, effects)) = clause_site(source, lexed, tree, item) else {
            return Vec::new();
        };
        clauses.push(Clause {
            name,
            public,
            span,
            lead,
            effects,
        });
    }
    clauses
}

/// The file with every clause cut out, to compare two sides on the code alone.
fn skeleton(source: &str, clauses: &[Clause]) -> String {
    let mut code = source.to_string();
    for clause in clauses.iter().rev() {
        code.replace_range(clause.span.start as usize..clause.span.end as usize, "");
    }
    code
}

fn with_merged_clauses(
    request: &CompilerRequest,
    ours: &str,
    base_clauses: &[Clause],
    ours_clauses: &[Clause],
    theirs_clauses: &[Clause],
) -> Result<Outcome, CompilerError> {
    let mut merged = request.control().copy_text(ours)?;
    // Back to front, so earlier spans stay valid.
    for (our_clause, their_clause) in ours_clauses.iter().zip(theirs_clauses).rev() {
        if our_clause.name != their_clause.name || our_clause.public != their_clause.public {
            return Ok(Outcome::Conflict(
                "the two sides declare different functions",
            ));
        }
        let Some(base_clause) = unique_clause(base_clauses, &our_clause.name) else {
            return Ok(Outcome::Conflict(
                "the base does not declare the same functions",
            ));
        };
        let effects = match merge_effects(base_clause, our_clause, their_clause) {
            Ok(effects) => effects,
            Err(reason) => return Ok(Outcome::Conflict(reason)),
        };
        merged.replace_range(
            our_clause.span.start as usize..our_clause.span.end as usize,
            &clause_text(&our_clause.lead, effects),
        );
    }
    Ok(Outcome::Merged(merged))
}

/// A function with no clause gets the empty run where one would go, so the sides still line up.
fn clause_site(
    source: &str,
    lexed: &Lexed,
    tree: &SyntaxTree,
    item: NodeId,
) -> Option<(Span, String, Vec<String>)> {
    let Some(clause) = tree.nodes_of(item, NodeKind::UsesClause).next() else {
        let at = signature_end(lexed, tree, item)?;
        return Some((Span::new(at, at), " ".to_string(), Vec::new()));
    };
    let span = tree.node(clause).span;
    // Take the space before `uses` too, so removing the clause leaves no trailing space.
    let start = source[..span.start as usize]
        .rfind(|character: char| !character.is_whitespace())
        .map_or(span.start as usize, |at| at + 1) as u32;
    if comment_overlaps(lexed, span.start, span.end) {
        return None;
    }
    // A comment before `uses` ends its line, so the clause keeps that line break to stay out of it.
    let lead = if comment_overlaps(lexed, start, span.start) {
        source[start as usize..span.start as usize].to_string()
    } else {
        " ".to_string()
    };
    Some((
        Span::new(start, span.end),
        lead,
        effect_paths(source, tree, clause),
    ))
}

fn unique_clause<'clauses>(clauses: &'clauses [Clause], name: &str) -> Option<&'clauses Clause> {
    let mut found = clauses.iter().filter(|clause| clause.name == name);
    let clause = found.next()?;
    found.next().is_none().then_some(clause)
}

fn merge_effects(
    base: &Clause,
    ours: &Clause,
    theirs: &Clause,
) -> Result<BTreeSet<String>, &'static str> {
    let base_effects = effect_set(base);
    let our_effects = effect_set(ours);
    let their_effects = effect_set(theirs);
    let added_ours: BTreeSet<String> = our_effects.difference(&base_effects).cloned().collect();
    let added_theirs: BTreeSet<String> = their_effects.difference(&base_effects).cloned().collect();
    let added: BTreeSet<String> = added_ours.union(&added_theirs).cloned().collect();
    // Their union would be a public contract neither branch approved.
    if ours.public && added != added_ours && added != added_theirs {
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

fn clause_text(lead: &str, effects: BTreeSet<String>) -> String {
    if effects.is_empty() {
        String::new()
    } else {
        format!(
            "{lead}uses {}",
            effects.into_iter().collect::<Vec<_>>().join(", ")
        )
    }
}

/// Just after the signature's last token; none past a comment, which would swallow the clause.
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

/// Whether a comment touches `start..end`, counting one that ends exactly at `start`.
fn comment_overlaps(lexed: &Lexed, start: u32, end: u32) -> bool {
    lexed.tokens.iter().any(|token| {
        matches!(token.kind, TokenKind::Comment | TokenKind::DocComment)
            && token.span.end >= start
            && token.span.start < end
    })
}

fn effect_paths(source: &str, tree: &SyntaxTree, clause: NodeId) -> Vec<String> {
    let mut paths = Vec::new();
    for path in tree.nodes_of(clause, NodeKind::EffectPath) {
        let span = tree.node(path).span;
        let text: String = span
            .text(source)
            .chars()
            .filter(|character| !character.is_whitespace())
            .collect();
        if !text.is_empty() {
            paths.push(text);
        }
    }
    paths
}

fn effect_set(clause: &Clause) -> BTreeSet<String> {
    clause.effects.iter().cloned().collect()
}

#[cfg(test)]
mod tests;
