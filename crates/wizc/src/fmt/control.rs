use crate::compiler_control::CompilerError;
use crate::syntax::kind::NodeKind as N;
use crate::syntax::token::TokenKind as T;
use crate::syntax::tree::NodeId;

use super::buffer::Buffer;
use super::doc::DocId;
use super::sequence::SequenceFinish;
use super::walk::{Emit, Flat, Grouping};
use super::{Builder, SignificantChild, is_pattern};

struct LoopState {
    children: std::iter::Enumerate<std::vec::IntoIter<SignificantChild>>,
    last_block: Option<usize>,
    parts: Buffer<DocId>,
    body: Option<NodeId>,
    flush_next: bool,
}

impl Builder<'_> {
    pub(super) fn emit_if(
        &mut self,
        node: NodeId,
        statement: bool,
        group: Grouping,
    ) -> Result<(), CompilerError> {
        let statement = statement || !self.has_token(node, T::Else)?;
        self.flat(node, Flat::If { statement, group })
    }

    pub(super) fn emit_statement(&mut self, node: NodeId, tail: bool) -> Result<(), CompilerError> {
        match self.tree.kind(node) {
            N::LetStmt => self.flat(node, Flat::Let { equal: false }),
            N::AssignStmt => self.flat(node, Flat::Assign { equal: false }),
            N::ForStmt | N::WhileStmt | N::LoopStmt => self.emit_loop(node),
            N::ReturnStmt | N::BreakStmt | N::ContinueStmt => self.flat(node, Flat::KeywordStmt),
            N::AssertStmt => self.flat(node, Flat::Assert),
            N::ExprStmt => match self.significant_children(node)?.into_iter().next() {
                Some(SignificantChild::Node(inner)) if tail => self.emit(inner, Emit::Expr),
                Some(SignificantChild::Node(inner)) => self.emit(inner, Emit::StatementExpr),
                _ => self.emit_verbatim(node),
            },
            _ => self.emit_verbatim(node),
        }
    }

    pub(super) fn emit_match(&mut self, node: NodeId) -> Result<(), CompilerError> {
        self.match_next(
            self.significant_children(node)?.into_iter(),
            Buffer::new(),
            Buffer::new(),
            None,
        )
    }

    pub(super) fn emit_match_arm(&mut self, node: NodeId) -> Result<(), CompilerError> {
        self.match_arm_next(
            self.significant_children(node)?.into_iter(),
            Buffer::new(),
            None,
            false,
        )
    }

    fn emit_loop(&mut self, node: NodeId) -> Result<(), CompilerError> {
        let children = self.significant_children(node)?;
        let mut last_block = None;
        for (index, child) in children.iter().enumerate().rev() {
            self.budget.work(1)?;
            if matches!(child, SignificantChild::Node(node) if self.tree.kind(*node) == N::Block) {
                last_block = Some(index);
                break;
            }
        }
        self.budget.nodes(1)?;
        self.loop_next(LoopState {
            children: children.into_iter().enumerate(),
            last_block,
            parts: Buffer::new(),
            body: None,
            flush_next: false,
        })
    }

    fn match_next(
        &mut self,
        mut children: std::vec::IntoIter<SignificantChild>,
        mut head: Buffer<DocId>,
        mut arms: Buffer<NodeId>,
        mut close: Option<usize>,
    ) -> Result<(), CompilerError> {
        while children.len() != 0 {
            self.budget.work(1)?;
            match children.next().expect("a formatter work item") {
                SignificantChild::Token(index) => match self.kind(index) {
                    T::LBrace => self.push_space_token(&mut head, index)?,
                    T::RBrace => close = Some(index),
                    T::Comma => {}
                    _ => self.push_token(&mut head, index)?,
                },
                SignificantChild::Node(node) if self.tree.kind(node) == N::MatchArm => {
                    arms.push(self.budget, node)?;
                }
                SignificantChild::Node(child) => {
                    self.push_space(&mut head)?;
                    self.later(move |this| {
                        head.push(this.budget, this.take_doc()?)?;
                        this.match_next(children, head, arms, close)
                    })?;
                    return self.emit(child, Emit::Expr);
                }
            }
        }
        let head = self.arena.concat(head)?;
        if self.in_hole {
            return self.hole_arms_next(
                arms.into_iter().enumerate(),
                Buffer::from_iter(self.budget, [head])?,
                close,
            );
        }
        let finish = SequenceFinish::Braced {
            open: head,
            close,
            inline: false,
            group: Grouping::Ungrouped,
        };
        self.start_sequence(arms, Emit::MatchArm, false, finish)
    }

    fn match_arm_next(
        &mut self,
        mut children: std::vec::IntoIter<SignificantChild>,
        mut head: Buffer<DocId>,
        mut body: Option<NodeId>,
        mut arrow: bool,
    ) -> Result<(), CompilerError> {
        while children.len() != 0 {
            self.budget.work(1)?;
            match children.next().expect("a formatter work item") {
                SignificantChild::Token(index) => {
                    self.push_space_token(&mut head, index)?;
                    arrow = true;
                }
                SignificantChild::Node(node) if arrow => body = Some(node),
                SignificantChild::Node(child) => {
                    self.later(move |this| {
                        head.push(this.budget, this.take_doc()?)?;
                        this.match_arm_next(children, head, body, arrow)
                    })?;
                    let emit = if self.tree.kind(child) == N::MatchGuard {
                        Emit::MatchGuard
                    } else {
                        Emit::Pattern
                    };
                    return self.emit(child, emit);
                }
            }
        }
        let head = self.arena.concat(head)?;
        let Some(body) = body else {
            return self.complete(head);
        };
        let braced = matches!(self.tree.kind(body), N::Block | N::MatchExpr);
        let space = if braced {
            Some(self.arena.text(" ")?)
        } else {
            None
        };
        self.later(move |this| {
            let value = this.take_doc()?;
            if let Some(space) = space {
                return this.complete_concat([head, space, value]);
            }
            let tail = this.hanging(value)?;
            let doc = this.concat([head, tail])?;
            let doc = this.arena.group(doc)?;
            this.complete(doc)
        })?;
        self.emit(body, Emit::Expr)
    }

    fn loop_next(&mut self, mut state: LoopState) -> Result<(), CompilerError> {
        while state.children.len() != 0 {
            self.budget.work(1)?;
            let (index, child) = state.children.next().expect("a formatter work item");
            match child {
                SignificantChild::Token(token) => {
                    if matches!(self.kind(token), T::In | T::Inout | T::Amp) {
                        self.push_space(&mut state.parts)?;
                        state.flush_next = self.kind(token) == T::Amp;
                    }
                    self.push_token(&mut state.parts, token)?;
                }
                SignificantChild::Node(child) if Some(index) == state.last_block => {
                    state.body = Some(child);
                }
                SignificantChild::Node(child) => {
                    if !state.flush_next {
                        self.push_space(&mut state.parts)?;
                    }
                    state.flush_next = false;
                    self.later(move |this| {
                        state.parts.push(this.budget, this.take_doc()?)?;
                        this.loop_next(state)
                    })?;
                    let emit = if is_pattern(self.tree.kind(child)) {
                        Emit::Pattern
                    } else {
                        Emit::Expr
                    };
                    return self.emit(child, emit);
                }
            }
        }
        let Some(body) = state.body else {
            return self.complete_parts(state.parts);
        };
        self.push_space(&mut state.parts)?;
        self.later(move |this| {
            state.parts.push(this.budget, this.take_doc()?)?;
            this.complete_parts(state.parts)
        })?;
        self.emit(
            body,
            Emit::Block {
                inline: false,
                tail: false,
                group: Grouping::Grouped,
            },
        )
    }

    fn hole_arms_next(
        &mut self,
        mut arms: std::iter::Enumerate<std::vec::IntoIter<NodeId>>,
        mut parts: Buffer<DocId>,
        close: Option<usize>,
    ) -> Result<(), CompilerError> {
        self.budget.work(1)?;
        if let Some((index, arm)) = arms.next() {
            if index > 0 {
                parts.push(self.budget, self.arena.text(",")?)?;
            }
            self.push_space(&mut parts)?;
            self.later(move |this| {
                parts.push(this.budget, this.take_doc()?)?;
                this.hole_arms_next(arms, parts, close)
            })?;
            return self.emit(arm, Emit::MatchArm);
        }
        self.push_space(&mut parts)?;
        parts.push(self.budget, self.token_or(close, Some("}"))?)?;
        self.complete_parts(parts)
    }
}
