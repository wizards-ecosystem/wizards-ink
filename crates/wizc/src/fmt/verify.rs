use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{append_text, copy_text, text_eq};
use crate::db::phase::scan;
use crate::syntax::kind::NodeKind as N;
use crate::syntax::lexer::Lexed;
use crate::syntax::parser::Parsed;
use crate::syntax::token::TokenKind as T;
use crate::syntax::tree::{Child, NodeId, SyntaxTree, is_trivia};

use super::FormatError;
use super::buffer::Buffer;
use super::text::{normalize_line_endings, sort_paths};
use super::types::semantic_optional_inner;

pub(super) struct ParsedText<'source> {
    pub(super) source: &'source str,
    pub(super) lexed: &'source Lexed,
    pub(super) parsed: &'source Parsed,
}

pub(super) fn verify(
    budget: &dyn Budget,
    input: &ParsedText<'_>,
    output: &ParsedText<'_>,
) -> Result<(), FormatError> {
    let broken = !output.lexed.diagnostics.is_empty() || !output.parsed.diagnostics.is_empty();
    let same_shape =
        !broken && shapes_equal(budget, &shape(budget, input)?, &shape(budget, output)?)?;
    let left = comments(budget, input)?;
    let right = comments(budget, output)?;
    let same_comments = texts_equal(budget, &left, &right)?;
    if broken || !same_shape || !same_comments {
        let reason = if broken {
            "the result does not parse"
        } else if !same_shape {
            "the result is a different program"
        } else {
            "a comment was moved or lost"
        };
        let diagnostic = crate::compiler_control::diagnostics::new(
            budget,
            crate::diagnostics::Severity::Error,
            "fmt-unstable",
            crate::span::Span::new(0, 0),
            format_args!(
                "`wzi fmt` refused to rewrite this file: {reason}. This is a formatter bug: please report it with the file."
            ),
        )?;
        let mut diagnostics = Vec::new();
        let mut capacity = 0;
        crate::compiler_control::materialize::push_admitting_shell(
            budget,
            &mut diagnostics,
            &mut capacity,
            diagnostic,
        )?;
        return Err(FormatError::Diagnostics(diagnostics));
    }
    budget.poll()?;
    Ok(())
}

fn shapes_equal(
    budget: &dyn Budget,
    left: &[(N, String)],
    right: &[(N, String)],
) -> Result<bool, CompilerError> {
    budget.work(1)?;
    if left.len() != right.len() {
        return Ok(false);
    }
    for ((left_kind, left_text), (right_kind, right_text)) in left.iter().zip(right) {
        budget.work(1)?;
        if left_kind != right_kind || !text_eq(budget, left_text, right_text)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn shape(budget: &dyn Budget, text: &ParsedText<'_>) -> Result<Buffer<(N, String)>, CompilerError> {
    let ParsedText {
        source,
        lexed,
        parsed,
    } = *text;
    let mut entries = Buffer::new();
    let tree = &parsed.tree;
    budget.nodes(1)?;
    let mut pending = Buffer::from_iter(budget, [(N::Module, Child::Node(tree.root))])?;
    while !pending.is_empty() {
        budget.work(1)?;
        let (kind, child) = pending.pop().expect("a shape frame");
        let node = match child {
            Child::Node(node) => node,
            Child::Token(index) => {
                let token = lexed.tokens[index as usize];
                if is_trivia(token.kind) || matches!(token.kind, T::Newline | T::Eof | T::Comma) {
                    continue;
                }
                let text = token.span.text(source);
                let text = if token.kind == T::StringText {
                    normalize_line_endings(budget, text)?
                } else {
                    copy_text(budget, text)?
                };
                budget.nodes(1)?;
                entries.push(budget, (kind, text))?;
                continue;
            }
        };
        let kind = tree.kind(node);
        budget.nodes(1)?;
        if let Some(inner) = semantic_optional_inner(budget, tree, lexed, source, node)? {
            entries.push(budget, (N::OptionalType, String::new()))?;
            budget.nodes(1)?;
            pending.push(budget, (N::OptionalType, Child::Node(inner)))?;
            continue;
        }
        entries.push(budget, (kind, String::new()))?;
        if kind == N::UsesClause {
            for path in effect_paths(budget, tree, lexed, source, node)? {
                budget.work(1)?;
                budget.nodes(1)?;
                entries.push(budget, (N::EffectPath, path))?;
            }
            continue;
        }
        for child in tree.node(node).children.iter().rev() {
            budget.work(1)?;
            budget.nodes(1)?;
            pending.push(budget, (kind, *child))?;
        }
    }
    Ok(entries)
}

fn comments(budget: &dyn Budget, text: &ParsedText<'_>) -> Result<Buffer<String>, CompilerError> {
    let mut comments = Buffer::new();
    for token in &text.lexed.tokens {
        budget.work(1)?;
        if matches!(token.kind, T::Comment | T::DocComment) {
            let text = scan::trim_end(budget, token.span.text(text.source))?;
            comments.push(budget, copy_text(budget, text)?)?;
        }
    }
    Ok(comments)
}

fn texts_equal(
    budget: &dyn Budget,
    left: &[String],
    right: &[String],
) -> Result<bool, CompilerError> {
    budget.work(1)?;
    if left.len() != right.len() {
        return Ok(false);
    }
    for (left, right) in left.iter().zip(right) {
        budget.work(1)?;
        if !text_eq(budget, left, right)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn effect_paths(
    budget: &dyn Budget,
    tree: &SyntaxTree,
    lexed: &Lexed,
    source: &str,
    node: NodeId,
) -> Result<Buffer<String>, CompilerError> {
    let mut paths = Buffer::new();
    for child in &tree.node(node).children {
        budget.work(1)?;
        let Child::Node(path) = child else { continue };
        if tree.kind(*path) != N::EffectPath {
            continue;
        }
        let mut text = String::new();
        let mut capacity = 0;
        for child in &tree.node(*path).children {
            budget.work(1)?;
            if let Child::Token(index) = child {
                let token = lexed.tokens[*index as usize];
                if !is_trivia(token.kind) {
                    append_text(budget, &mut text, &mut capacity, token.span.text(source))?;
                }
            }
        }
        paths.push(budget, text)?;
    }
    sort_paths(budget, &mut paths)?;
    Ok(paths)
}

#[cfg(test)]
mod tests;
