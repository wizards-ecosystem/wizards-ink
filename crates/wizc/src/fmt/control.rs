use crate::syntax::kind::NodeKind as K;
use crate::syntax::token::TokenKind as T;
use crate::syntax::tree::NodeId;

use super::buffer::Buffer;
use super::doc::DocId;
use super::sequence::SequenceFinish;
use super::walk::{Emit, Flat, Grouping};
use super::{Builder, FResult, Kid, is_pattern};

struct LoopState {
    kids: std::iter::Enumerate<std::vec::IntoIter<Kid>>,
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
    ) -> FResult<()> {
        let statement = statement || !self.has_token(node, T::Else)?;
        self.flat(node, Flat::If { statement, group })
    }

    pub(super) fn emit_statement(&mut self, node: NodeId, tail: bool) -> FResult<()> {
        match self.tree.kind(node) {
            K::LetStmt => self.flat(node, Flat::Let(false)),
            K::AssignStmt => self.flat(node, Flat::Assign(false)),
            K::ForStmt | K::WhileStmt | K::LoopStmt => self.emit_loop(node),
            K::ReturnStmt | K::BreakStmt | K::ContinueStmt => self.flat(node, Flat::KeywordStmt),
            K::AssertStmt => self.flat(node, Flat::Assert),
            K::ExprStmt => match self.kids(node)?.into_iter().next() {
                Some(Kid::Node(inner)) if tail => self.emit(inner, Emit::Expr),
                Some(Kid::Node(inner)) => self.emit(inner, Emit::StatementExpr),
                _ => self.emit_verbatim(node),
            },
            _ => self.emit_verbatim(node),
        }
    }

    pub(super) fn emit_match(&mut self, node: NodeId) -> FResult<()> {
        self.match_next(
            self.kids(node)?.into_iter(),
            Buffer::new(),
            Buffer::new(),
            None,
        )
    }

    pub(super) fn emit_match_arm(&mut self, node: NodeId) -> FResult<()> {
        self.match_arm_next(self.kids(node)?.into_iter(), Buffer::new(), None, false)
    }

    fn emit_loop(&mut self, node: NodeId) -> FResult<()> {
        let kids = self.kids(node)?;
        let mut last_block = None;
        for (index, kid) in kids.iter().enumerate().rev() {
            self.meter.work(1)?;
            if matches!(kid, Kid::Node(node) if self.tree.kind(*node) == K::Block) {
                last_block = Some(index);
                break;
            }
        }
        self.meter.nodes(1)?;
        self.loop_next(LoopState {
            kids: kids.into_iter().enumerate(),
            last_block,
            parts: Buffer::new(),
            body: None,
            flush_next: false,
        })
    }

    fn match_next(
        &mut self,
        mut kids: std::vec::IntoIter<Kid>,
        mut head: Buffer<DocId>,
        mut arms: Buffer<NodeId>,
        mut close: Option<usize>,
    ) -> FResult<()> {
        while kids.len() != 0 {
            self.meter.work(1)?;
            match kids.next().expect("a formatter work item") {
                Kid::Token(index) => match self.kind(index) {
                    T::LBrace => self.push_space_token(&mut head, index)?,
                    T::RBrace => close = Some(index),
                    T::Comma => {}
                    _ => self.push_token(&mut head, index)?,
                },
                Kid::Node(node) if self.tree.kind(node) == K::MatchArm => {
                    arms.push(self.meter, node)?;
                }
                Kid::Node(child) => {
                    self.push_space(&mut head)?;
                    self.later(move |this| {
                        head.push(this.meter, this.take_doc()?)?;
                        this.match_next(kids, head, arms, close)
                    })?;
                    return self.emit(child, Emit::Expr);
                }
            }
        }
        let head = self.arena.concat(head)?;
        if self.in_hole {
            return self.hole_arms_next(
                arms.into_iter().enumerate(),
                Buffer::from_iter(self.meter, [head])?,
                close,
            );
        }
        let finish = SequenceFinish::Braced {
            open: head,
            close,
            inline: false,
            group: Grouping::Ungrouped,
        };
        self.start_sequence(arms, Emit::MatchArm, false, false, finish)
    }

    fn match_arm_next(
        &mut self,
        mut kids: std::vec::IntoIter<Kid>,
        mut head: Buffer<DocId>,
        mut body: Option<NodeId>,
        mut arrow: bool,
    ) -> FResult<()> {
        while kids.len() != 0 {
            self.meter.work(1)?;
            match kids.next().expect("a formatter work item") {
                Kid::Token(index) => {
                    self.push_space_token(&mut head, index)?;
                    arrow = true;
                }
                Kid::Node(node) if arrow => body = Some(node),
                Kid::Node(child) => {
                    self.later(move |this| {
                        head.push(this.meter, this.take_doc()?)?;
                        this.match_arm_next(kids, head, body, arrow)
                    })?;
                    let emit = if self.tree.kind(child) == K::MatchGuard {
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
        let braced = matches!(self.tree.kind(body), K::Block | K::MatchExpr);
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

    fn loop_next(&mut self, mut state: LoopState) -> FResult<()> {
        while state.kids.len() != 0 {
            self.meter.work(1)?;
            let (index, kid) = state.kids.next().expect("a formatter work item");
            match kid {
                Kid::Token(token) => {
                    if matches!(self.kind(token), T::In | T::Inout | T::Amp) {
                        self.push_space(&mut state.parts)?;
                        state.flush_next = self.kind(token) == T::Amp;
                    }
                    self.push_token(&mut state.parts, token)?;
                }
                Kid::Node(child) if Some(index) == state.last_block => state.body = Some(child),
                Kid::Node(child) => {
                    if !state.flush_next {
                        self.push_space(&mut state.parts)?;
                    }
                    state.flush_next = false;
                    self.later(move |this| {
                        state.parts.push(this.meter, this.take_doc()?)?;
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
            state.parts.push(this.meter, this.take_doc()?)?;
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
    ) -> FResult<()> {
        self.meter.work(1)?;
        if let Some((index, arm)) = arms.next() {
            if index > 0 {
                parts.push(self.meter, self.arena.text(",")?)?;
            }
            self.push_space(&mut parts)?;
            self.later(move |this| {
                parts.push(this.meter, this.take_doc()?)?;
                this.hole_arms_next(arms, parts, close)
            })?;
            return self.emit(arm, Emit::MatchArm);
        }
        self.push_space(&mut parts)?;
        parts.push(self.meter, self.token_or(close, Some("}"))?)?;
        self.complete_parts(parts)
    }
}
