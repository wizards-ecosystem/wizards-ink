use crate::span::Span;
use crate::syntax::kind::NodeKind;
use crate::syntax::lexer::Lexed;
use crate::syntax::token::{Token, TokenKind};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize)]
pub struct NodeId(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
pub enum Child {
    Node(NodeId),
    Token(u32),
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
pub struct Node {
    pub kind: NodeKind,
    pub span: Span,
    pub children: Vec<Child>,
}

/// Lossless: the root holds every lexed token exactly once, in source order.
/// Node spans cover significant tokens only, so diagnostics never underline trivia.
#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
pub struct SyntaxTree {
    pub nodes: Vec<Node>,
    pub root: NodeId,
}

impl SyntaxTree {
    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id.0 as usize]
    }

    pub fn kind(&self, id: NodeId) -> NodeKind {
        self.node(id).kind
    }

    pub fn child_nodes(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        self.node(id)
            .children
            .iter()
            .filter_map(|child| match child {
                Child::Node(node) => Some(*node),
                Child::Token(_) => None,
            })
    }

    pub fn nodes_of(&self, id: NodeId, kind: NodeKind) -> impl Iterator<Item = NodeId> + '_ {
        self.child_nodes(id)
            .filter(move |node| self.kind(*node) == kind)
    }

    pub fn node_of(&self, id: NodeId, kind: NodeKind) -> Option<NodeId> {
        self.nodes_of(id, kind).next()
    }

    pub fn tokens<'tree>(
        &'tree self,
        lexed: &'tree Lexed,
        id: NodeId,
    ) -> impl Iterator<Item = &'tree Token> {
        self.node(id)
            .children
            .iter()
            .filter_map(|child| match child {
                Child::Token(token) => {
                    let token = &lexed.tokens[*token as usize];
                    (!is_trivia(token.kind)).then_some(token)
                }
                Child::Node(_) => None,
            })
    }

    pub fn token_of(&self, lexed: &Lexed, id: NodeId, kind: TokenKind) -> Option<Token> {
        self.tokens(lexed, id)
            .find(|token| token.kind == kind)
            .copied()
    }

    pub fn has_token(&self, lexed: &Lexed, id: NodeId, kind: TokenKind) -> bool {
        self.token_of(lexed, id, kind).is_some()
    }

    /// Reassembles the exact source text: the losslessness contract.
    pub fn reconstruct(&self, lexed: &Lexed, source: &str) -> String {
        let mut text = String::with_capacity(source.len());
        let mut pending = vec![self.node(self.root).children.iter()];
        while let Some(children) = pending.last_mut() {
            match children.next() {
                Some(Child::Token(token)) => {
                    text.push_str(lexed.tokens[*token as usize].span.text(source));
                }
                Some(Child::Node(node)) => pending.push(self.node(*node).children.iter()),
                None => {
                    pending.pop();
                }
            }
        }
        text
    }
}

/// Whether a token carries no meaning for the grammar.
///
/// A token the lexer could not read is *not* trivia. Dropping it turns
/// `f(1, @)` into `f(1)` and the checker then reports a missing argument the
/// programmer plainly wrote: an unreadable thing has to occupy its position
/// so it can be marked there
/// ([ADR-0029](../../../../docs/decisions/0029-marked-core.md)).
pub fn is_trivia(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Whitespace | TokenKind::Comment | TokenKind::DocComment
    )
}

#[cfg(test)]
mod tests;
