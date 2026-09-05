use crate::span::Span;
use crate::syntax::kind::NodeKind;
use crate::syntax::lexer::Lexed;
use crate::syntax::token::{Token, TokenKind};
use serde::Serialize;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, salsa::Update)]
pub struct NodeId(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, salsa::Update)]
pub enum Child {
    Node(NodeId),
    Token(u32),
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, salsa::Update)]
pub struct Node {
    pub kind: NodeKind,
    pub span: Span,
    pub children: Vec<Child>,
}

/// Lossless: the root holds every lexed token exactly once, in source order.
/// Node spans cover significant tokens only, so diagnostics never underline trivia.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, salsa::Update)]
pub struct SyntaxTree {
    pub nodes: Vec<Node>,
    pub root: NodeId,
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

impl SyntaxTree {
    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id.0 as usize]
    }

    pub fn kind(&self, id: NodeId) -> NodeKind {
        self.node(id).kind
    }

    pub fn child_nodes<'t>(&'t self, id: NodeId) -> impl Iterator<Item = NodeId> + 't {
        self.node(id).children.iter().filter_map(|c| match c {
            Child::Node(n) => Some(*n),
            Child::Token(_) => None,
        })
    }

    pub fn nodes_of<'t>(&'t self, id: NodeId, kind: NodeKind) -> impl Iterator<Item = NodeId> + 't {
        self.child_nodes(id).filter(move |n| self.kind(*n) == kind)
    }

    pub fn node_of(&self, id: NodeId, kind: NodeKind) -> Option<NodeId> {
        self.nodes_of(id, kind).next()
    }

    pub fn tokens<'t>(&'t self, lexed: &'t Lexed, id: NodeId) -> impl Iterator<Item = &'t Token> {
        self.node(id).children.iter().filter_map(|c| match c {
            Child::Token(t) => {
                let token = &lexed.tokens[*t as usize];
                (!is_trivia(token.kind)).then_some(token)
            }
            Child::Node(_) => None,
        })
    }

    pub fn token_of(&self, lexed: &Lexed, id: NodeId, kind: TokenKind) -> Option<Token> {
        self.tokens(lexed, id).find(|t| t.kind == kind).copied()
    }

    pub fn has_token(&self, lexed: &Lexed, id: NodeId, kind: TokenKind) -> bool {
        self.token_of(lexed, id, kind).is_some()
    }

    /// Reassembles the exact source text — the losslessness contract.
    pub fn reconstruct(&self, lexed: &Lexed, source: &str) -> String {
        let mut out = String::with_capacity(source.len());
        let mut pending = vec![self.node(self.root).children.iter()];
        while let Some(children) = pending.last_mut() {
            match children.next() {
                Some(Child::Token(t)) => {
                    out.push_str(lexed.tokens[*t as usize].span.text(source));
                }
                Some(Child::Node(n)) => pending.push(self.node(*n).children.iter()),
                None => {
                    pending.pop();
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::{lexer, parser};

    #[test]
    fn reconstruction_preserves_tokens_trivia_and_recovery() {
        for source in [
            "",
            "// before\r\nlet items = [1,\r\n    2] // after\r\n",
            "fn main() {\n    let text = \"界 {1 + 2}\"\n}\n",
            "fn main() { let value = [1, @, 2] }\n",
        ] {
            let lexed = lexer::lex(source);
            let parsed = parser::parse(source, &lexed);
            assert_eq!(parsed.tree.reconstruct(&lexed, source), source);
        }
    }

    #[test]
    fn deeply_nested_arenas_reconstruct_on_an_ordinary_stack() {
        std::thread::spawn(|| {
            const DEPTH: usize = 20_000;
            let source = format!("{}value{}", "(".repeat(DEPTH), ")".repeat(DEPTH));
            let lexed = lexer::lex(&source);
            let mut nodes = vec![Node {
                kind: NodeKind::NameExpr,
                span: lexed.tokens[DEPTH].span,
                children: vec![Child::Token(DEPTH as u32)],
            }];
            let mut root = NodeId(0);
            for open in (0..DEPTH).rev() {
                let close = 2 * DEPTH - open;
                let next = NodeId(nodes.len() as u32);
                nodes.push(Node {
                    kind: NodeKind::ParenExpr,
                    span: Span {
                        start: lexed.tokens[open].span.start,
                        end: lexed.tokens[close].span.end,
                    },
                    children: vec![
                        Child::Token(open as u32),
                        Child::Node(root),
                        Child::Token(close as u32),
                    ],
                });
                root = next;
            }
            let tree = SyntaxTree { nodes, root };
            assert_eq!(tree.reconstruct(&lexed, &source), source);
        })
        .join()
        .expect("syntax reconstruction fits the ordinary thread stack");
    }
}
