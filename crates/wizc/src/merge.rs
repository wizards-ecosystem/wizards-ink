//! The `uses`-clause merge driver ([docs/design/tooling.md]): a three-way set merge of each clause.
//! Any other difference declines to git.

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::RootDatabase;
use crate::compiler_control::{CompilerError, CompilerRequest, publish_default};
use crate::db::SourceFile;
use crate::level::Level;
use crate::syntax::kind::NodeKind;
use crate::syntax::lexer::Lexed;
use crate::syntax::parser::Parsed;
use crate::syntax::token::TokenKind;
use crate::syntax::tree::{NodeId, SyntaxTree};
use wizir::span::Span;

struct Clause {
    name: String,
    public: bool,
    /// The whole ` uses a, b` run, so replacing it needs no re-lexing.
    span: Span,
    /// What precedes `uses` in that run: a space, or a comment's line break and the indent.
    lead: String,
    /// What the run leaves with no effects: a comment's line break when something follows on its line.
    bare: String,
    /// With no clause: just after the signature's last token, ahead of any comment.
    code_end: Option<u32>,
    effects: Vec<String>,
}

#[derive(Debug)]
pub enum Outcome {
    /// The sides agreed, or disagreed only about effects.
    Merged(String),
    /// Real code differs; git should show the conflict.
    Conflict(&'static str),
}

/// `level` is the language level of the package the file belongs to.
pub fn merge(base: &str, ours: &str, theirs: &str, level: Level) -> Result<Outcome, CompilerError> {
    let db = RootDatabase::default();
    publish_default(|request| {
        let reader = Reader {
            request,
            db: &db,
            level,
        };
        merge_with_reader(&reader, base, ours, theirs)
    })
}

/// One merge's sources are read under one request, database and language level.
struct Reader<'merge> {
    request: &'merge CompilerRequest,
    db: &'merge RootDatabase,
    level: Level,
}

impl Reader<'_> {
    fn analyze(&self, source: &str) -> Result<(Arc<Lexed>, Arc<Parsed>), CompilerError> {
        let request = self.request;
        self.db.with_database(|db| {
            let file = SourceFile::new(
                request,
                db,
                &request.control().copy_text("<merge>")?,
                &request.control().copy_text(source)?,
                self.level,
            )?;
            Ok((request.lex(db, file)?, request.parse(db, file)?))
        })
    }
}

fn merge_with_reader(
    reader: &Reader<'_>,
    base: &str,
    ours: &str,
    theirs: &str,
) -> Result<Outcome, CompilerError> {
    let request = reader.request;
    for source in [base, ours, theirs] {
        request.admit_source("<merge>", source)?;
    }
    if ours == theirs {
        return Ok(Outcome::Merged(request.control().copy_text(ours)?));
    }
    let (base_lexed, base_parsed) = reader.analyze(base)?;
    let (ours_lexed, ours_parsed) = reader.analyze(ours)?;
    let (theirs_lexed, theirs_parsed) = reader.analyze(theirs)?;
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
    with_merged_clauses(
        reader,
        ours,
        ours_parsed.diagnostics.len(),
        &base_clauses,
        &ours_clauses,
        &theirs_clauses,
    )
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
        let Some(clause) = clause_site(source, lexed, tree, item, name, public) else {
            return Vec::new();
        };
        clauses.push(clause);
    }
    clauses
}

/// The file with every clause cut out, to compare two sides on the code alone.
fn skeleton(source: &str, clauses: &[Clause]) -> String {
    let mut code = source.to_string();
    for clause in clauses.iter().rev() {
        code.replace_range(
            clause.span.start as usize..clause.span.end as usize,
            &clause.bare,
        );
    }
    code
}

fn with_merged_clauses(
    reader: &Reader<'_>,
    ours: &str,
    ours_diagnostics: usize,
    base_clauses: &[Clause],
    ours_clauses: &[Clause],
    theirs_clauses: &[Clause],
) -> Result<Outcome, CompilerError> {
    let mut merged = reader.request.control().copy_text(ours)?;
    let mut expected = Vec::new();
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
        // A clause only their side has keeps its place relative to the comment.
        let (span, lead) = match our_clause.code_end {
            Some(code_end) if their_clause.lead == " " => (Span::new(code_end, code_end), " "),
            Some(_) => (our_clause.span, their_clause.lead.as_str()),
            None => (our_clause.span, our_clause.lead.as_str()),
        };
        merged.replace_range(
            span.start as usize..span.end as usize,
            &clause_text(lead, &our_clause.bare, &effects),
        );
        expected.push(effects);
    }
    expected.reverse();
    if !holds_clauses(reader, &merged, ours_diagnostics, &expected)? {
        return Ok(Outcome::Conflict(
            "the merged file would not hold its clauses",
        ));
    }
    Ok(Outcome::Merged(merged))
}

/// A function with no clause gets the empty run where one would go, so the sides still line up.
fn clause_site(
    source: &str,
    lexed: &Lexed,
    tree: &SyntaxTree,
    item: NodeId,
    name: String,
    public: bool,
) -> Option<Clause> {
    let Some(clause) = tree.nodes_of(item, NodeKind::UsesClause).next() else {
        let (code_end, body) = signature_end(lexed, tree, item)?;
        let at = source[..body as usize].trim_end().len() as u32;
        return Some(Clause {
            name,
            public,
            span: Span::new(at, at),
            lead: " ".to_string(),
            bare: String::new(),
            code_end: Some(code_end),
            effects: Vec::new(),
        });
    };
    let span = tree.node(clause).span;
    // Take the space before `uses` too, so removing the clause leaves no trailing space.
    let start = source[..span.start as usize].trim_end().len() as u32;
    if comment_overlaps(lexed, span.start, span.end) {
        return None;
    }
    // A comment before `uses` ends its line, so the clause keeps that line break to stay out of it.
    let after_comment = comment_overlaps(lexed, start, span.start);
    let lead = if after_comment {
        source[start as usize..span.start as usize].to_string()
    } else {
        " ".to_string()
    };
    let rest = &source[span.end as usize..];
    let rest_of_line = rest.trim_start_matches([' ', '\t']);
    let bare =
        if after_comment && !rest_of_line.is_empty() && !rest_of_line.starts_with(['\n', '\r']) {
            let kept_space = if rest.starts_with(' ') { " " } else { "" };
            lead.strip_suffix(kept_space).unwrap_or(&lead).to_string()
        } else {
            String::new()
        };
    Some(Clause {
        name,
        public,
        span: Span::new(start, span.end),
        lead,
        bare,
        code_end: None,
        effects: effect_paths(source, tree, clause),
    })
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

fn clause_text(lead: &str, bare: &str, effects: &BTreeSet<String>) -> String {
    if effects.is_empty() {
        bare.to_string()
    } else {
        format!(
            "{lead}uses {}",
            effects
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
}

/// Whether `text` parses as well as ours did and holds exactly the merged clauses.
fn holds_clauses(
    reader: &Reader<'_>,
    text: &str,
    ours_diagnostics: usize,
    expected: &[BTreeSet<String>],
) -> Result<bool, CompilerError> {
    let (lexed, parsed) = reader.analyze(text)?;
    let found = clauses(text, &lexed, &parsed.tree);
    Ok(lexed.diagnostics.is_empty()
        && parsed.diagnostics.len() <= ours_diagnostics
        && found.len() == expected.len()
        && found
            .iter()
            .zip(expected)
            .all(|(clause, effects)| effect_set(clause) == *effects))
}

/// Just after the signature's last token, and where its body opens.
fn signature_end(lexed: &Lexed, tree: &SyntaxTree, item: NodeId) -> Option<(u32, u32)> {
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
        if !matches!(
            token.kind,
            TokenKind::Whitespace | TokenKind::Newline | TokenKind::Comment | TokenKind::DocComment
        ) {
            end = Some(token.span.end);
        }
    }
    Some((end?, body))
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
