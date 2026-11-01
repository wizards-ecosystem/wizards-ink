use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{Budget, reserve_vec};
use crate::span::Span;

use super::lexer::Lexed;
use super::token::TokenKind;
use super::tree::{Child, NodeId, SyntaxTree, is_trivia};

struct Frame {
    node: NodeId,
    child: usize,
    significant: Option<Span>,
}

pub(crate) fn tree(
    source: &str,
    lexed: &Lexed,
    tree: &SyntaxTree,
    budget: &dyn Budget,
) -> Result<bool, CompilerError> {
    budget.work(1)?;
    if tree.root.0 as usize >= tree.nodes.len() {
        return Ok(false);
    }
    budget.nodes(2)?;
    let mut seen = Vec::new();
    let mut seen_capacity = 0;
    reserve_vec(budget, &mut seen, &mut seen_capacity, tree.nodes.len())?;
    for node in &tree.nodes {
        budget.work(1)?;
        if !span(source, node.span) {
            return Ok(false);
        }
        seen.push(false);
    }
    let mut stack = Vec::new();
    let mut stack_capacity = 0;
    budget.nodes(1)?;
    reserve_vec(budget, &mut stack, &mut stack_capacity, 1)?;
    stack.push(Frame {
        node: tree.root,
        child: 0,
        significant: None,
    });
    seen[tree.root.0 as usize] = true;
    let mut next_token = 0;
    let mut end = 0;
    while let Some(frame) = stack.last_mut() {
        budget.work(1)?;
        let node = &tree.nodes[frame.node.0 as usize];
        let Some(child) = node.children.get(frame.child).copied() else {
            let extent = frame.significant;
            if extent.map_or_else(|| !node.span.is_empty(), |expected| node.span != expected) {
                return Ok(false);
            }
            stack.pop();
            if let Some(parent) = stack.last_mut()
                && let Some(extent) = extent
                && !extent.is_empty()
            {
                extend(&mut parent.significant, extent);
            }
            continue;
        };
        frame.child += 1;
        match child {
            Child::Token(index) => {
                let Some(token) = lexed.tokens.get(index as usize) else {
                    return Ok(false);
                };
                if index as usize != next_token
                    || !span(source, token.span)
                    || token.span.start != end
                    || (token.kind == TokenKind::Eof) != (next_token + 1 == lexed.tokens.len())
                    || (token.kind == TokenKind::Eof && !token.span.is_empty())
                {
                    return Ok(false);
                }
                next_token += 1;
                end = token.span.end;
                if !is_trivia(token.kind) && token.kind != TokenKind::Eof {
                    extend(&mut frame.significant, token.span);
                }
            }
            Child::Node(child) => {
                let Some(visited) = seen.get_mut(child.0 as usize) else {
                    return Ok(false);
                };
                if *visited {
                    return Ok(false);
                }
                *visited = true;
                budget.nodes(1)?;
                let required = stack
                    .len()
                    .checked_add(1)
                    .ok_or_else(|| budget.overflow_error())?;
                reserve_vec(budget, &mut stack, &mut stack_capacity, required)?;
                stack.push(Frame {
                    node: child,
                    child: 0,
                    significant: None,
                });
            }
        }
    }
    for visited in seen {
        budget.work(1)?;
        if !visited {
            return Ok(false);
        }
    }
    budget.poll()?;
    Ok(next_token == lexed.tokens.len() && next_token > 0 && end as usize == source.len())
}

pub(crate) fn lexed(
    source: &str,
    lexed: &Lexed,
    budget: &dyn Budget,
) -> Result<bool, CompilerError> {
    let mut end = 0;
    for (index, token) in lexed.tokens.iter().enumerate() {
        budget.work(1)?;
        if !span(source, token.span)
            || token.span.start != end
            || (token.kind == TokenKind::Eof) != (index + 1 == lexed.tokens.len())
            || (token.kind == TokenKind::Eof && !token.span.is_empty())
        {
            return Ok(false);
        }
        end = token.span.end;
    }
    budget.poll()?;
    Ok(!lexed.tokens.is_empty() && end as usize == source.len())
}

pub(crate) fn span(source: &str, span: Span) -> bool {
    span.start <= span.end && source.get(span.start as usize..span.end as usize).is_some()
}

fn extend(extent: &mut Option<Span>, span: Span) {
    *extent = Some(match *extent {
        None => span,
        Some(previous) => Span::new(previous.start.min(span.start), previous.end.max(span.end)),
    });
}

#[cfg(test)]
mod tests;
