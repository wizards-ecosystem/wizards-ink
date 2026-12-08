use crate::compiler_control::CompilerError;
use crate::db::phase::scan;
use crate::syntax::kind::NodeKind as N;
use crate::syntax::token::TokenKind as T;
use crate::syntax::tree::NodeId;

use super::buffer::Buffer;
use super::doc::DocId;
use super::text::normalize_line_endings;
use super::walk::{Emit, Flat, Grouping};
use super::{Builder, SignificantChild};

struct ChainState {
    base: DocId,
    spine: std::iter::Enumerate<std::vec::IntoIter<NodeId>>,
    last: usize,
    links: Buffer<Link>,
}

struct Link {
    dot: bool,
    doc: DocId,
    ended_line: bool,
}

struct LinkState {
    chain: ChainState,
    index: usize,
    children: std::vec::IntoIter<SignificantChild>,
    parts: Buffer<DocId>,
    pending_dot: Option<(DocId, DocId)>,
    dot: bool,
}

impl Builder<'_> {
    pub(super) fn emit_expr(&mut self, node: NodeId, statement: bool) -> Result<(), CompilerError> {
        match self.tree.kind(node) {
            N::NameExpr | N::LiteralExpr => {
                let doc = self.tokens_flush(node)?;
                self.complete(doc)
            }
            N::StringExpr => self.emit_string(node),
            N::ParenExpr => self.emit_paren(node),
            N::TupleExpr => self.emit_tuple(node, Emit::Expr),
            N::ListExpr => self.emit_delimited(node, Emit::Expr),
            N::MapExpr => self.emit_delimited(node, Emit::MapEntry),
            N::UnaryExpr | N::RefExpr | N::RangeExpr => self.flat(node, Flat::Flush(Emit::Expr)),
            N::BinaryExpr => self.emit_binary(node),
            N::TryExpr | N::SpawnExpr | N::ScopeExpr => self.flat(node, Flat::Spaced(Emit::Expr)),
            N::SuperviseExpr => self.flat(node, Flat::Supervise),
            N::ReturnStmt | N::BreakStmt | N::ContinueStmt => self.flat(node, Flat::KeywordStmt),
            N::FieldExpr | N::CallExpr | N::IndexExpr => self.emit_postfix(node),
            N::IfExpr => self.emit_if(node, statement, Grouping::Grouped),
            N::LetCondition => self.flat(node, Flat::Let { equal: false }),
            N::MatchExpr => self.emit_match(node),
            N::ClosureExpr => self.flat(node, Flat::Closure),
            N::Block => self.emit(
                node,
                Emit::Block {
                    inline: false,
                    tail: true,
                    group: Grouping::Grouped,
                },
            ),
            _ => self.emit_verbatim(node),
        }
    }

    fn emit_string(&mut self, node: NodeId) -> Result<(), CompilerError> {
        if let (Some(first), Some(last)) = (self.first_token(node)?, self.last_token(node)?) {
            let multiline = self.opens_multiline(first)?;
            let commented = self.has_comments(first, last)?;
            if multiline || commented {
                let leading = self.gap_doc(first)?;
                let span = wizir::span::Span::new(
                    self.lexed.tokens[first].span.start,
                    self.lexed.tokens[last].span.end,
                );
                self.advance_past(last);
                let text = normalize_line_endings(self.budget, span.text(self.source))?;
                let doc = if multiline {
                    self.arena.verbatim_block(text)?
                } else {
                    self.arena.multiline_text(text)?
                };
                return self.complete_concat([leading, doc]);
            }
        }
        self.flat(node, Flat::Flush(Emit::StringHole))
    }

    pub(super) fn opens_multiline(&self, token: usize) -> Result<bool, CompilerError> {
        let opening = self.token_text(token);
        Ok(self.kind(token) == T::StringOpen
            && opening.len() >= 3
            && scan::starts_with(self.budget, &opening[opening.len() - 3..], "\"\"\"")?)
    }

    fn emit_paren(&mut self, node: NodeId) -> Result<(), CompilerError> {
        let open = self.arena.nil()?;
        self.paren_next(
            self.significant_children(node)?.into_iter(),
            open,
            None,
            Buffer::new(),
        )
    }

    fn emit_binary(&mut self, node: NodeId) -> Result<(), CompilerError> {
        let mut left = None;
        let mut operator_tokens = Buffer::new();
        let mut right = None;
        for child in self.significant_children(node)? {
            self.budget.work(1)?;
            match child {
                SignificantChild::Node(node) if left.is_none() => left = Some(node),
                SignificantChild::Node(node) => right = Some(node),
                SignificantChild::Token(index) => operator_tokens.push(self.budget, index)?,
            }
        }
        self.later(move |this| {
            let mut head = Buffer::new();
            if left.is_some() {
                head.push(this.budget, this.take_doc()?)?;
            }
            let mut operator = Buffer::new();
            for index in operator_tokens {
                this.budget.work(1)?;
                this.push_token(&mut operator, index)?;
            }
            let Some(right) = right else {
                for doc in operator {
                    this.budget.work(1)?;
                    this.push_space(&mut head)?;
                    head.push(this.budget, doc)?;
                }
                return this.complete_parts(head);
            };
            this.later(move |this| this.finish_binary(head, operator))?;
            this.emit(right, Emit::Expr)
        })?;
        match left {
            Some(left) => self.emit(left, Emit::Expr),
            None => Ok(()),
        }
    }

    fn emit_postfix(&mut self, node: NodeId) -> Result<(), CompilerError> {
        let mut spine = Buffer::new();
        let mut base = node;
        while matches!(
            self.tree.kind(base),
            N::FieldExpr | N::CallExpr | N::IndexExpr
        ) {
            self.budget.work(1)?;
            let Some(SignificantChild::Node(inner)) =
                self.significant_children(base)?.into_iter().next()
            else {
                break;
            };
            spine.push(self.budget, base)?;
            base = inner;
        }
        if spine.is_empty() {
            let doc = self.tokens_flush(node)?;
            return self.complete(doc);
        }
        spine.reverse(self.budget)?;
        self.later(move |this| {
            let base = this.take_doc()?;
            let last = spine.len() - 1;
            this.budget.nodes(1)?;
            this.chain_next(ChainState {
                base,
                spine: spine.into_iter().enumerate(),
                last,
                links: Buffer::new(),
            })
        })?;
        self.emit(base, Emit::Expr)
    }

    fn paren_next(
        &mut self,
        mut children: std::vec::IntoIter<SignificantChild>,
        mut open: DocId,
        mut close: Option<usize>,
        mut inner: Buffer<DocId>,
    ) -> Result<(), CompilerError> {
        while children.len() != 0 {
            self.budget.work(1)?;
            match children.next().expect("a formatter work item") {
                SignificantChild::Token(index) => match self.kind(index) {
                    T::RParen => close = Some(index),
                    T::LParen if inner.is_empty() => open = self.token(index)?,
                    _ => self.push_token(&mut inner, index)?,
                },
                SignificantChild::Node(child) => {
                    self.later(move |this| {
                        inner.push(this.budget, this.take_doc()?)?;
                        this.paren_next(children, open, close, inner)
                    })?;
                    return self.emit(child, Emit::Expr);
                }
            }
        }
        let inside = self.closing_doc(close)?;
        let close = self.token_or(close, None)?;
        let mut body = Buffer::from_iter(self.budget, [self.arena.softline()?])?;
        body.extend(self.budget, inner)?;
        body.push(self.budget, inside)?;
        let body = self.arena.concat(body)?;
        let body = self.arena.indent(body)?;
        let line = self.arena.softline()?;
        let doc = self.concat([open, body, line, close])?;
        let doc = self.arena.group(doc)?;
        self.complete(doc)
    }

    fn finish_binary(
        &mut self,
        head: Buffer<DocId>,
        operator: Buffer<DocId>,
    ) -> Result<(), CompilerError> {
        let value = self.take_doc()?;
        let mut tail = Buffer::from_iter(self.budget, [self.arena.line()?])?;
        tail.extend(self.budget, operator)?;
        self.push_space(&mut tail)?;
        tail.push(self.budget, value)?;
        let tail = self.arena.concat(tail)?;
        let tail = self.arena.indent(tail)?;
        let head = self.arena.concat(head)?;
        let doc = self.concat([head, tail])?;
        let doc = self.arena.group(doc)?;
        self.complete(doc)
    }

    fn chain_next(&mut self, mut state: ChainState) -> Result<(), CompilerError> {
        self.budget.work(1)?;
        let Some((index, link)) = state.spine.next() else {
            return self.finish_chain(state);
        };
        let mut children = self.significant_children(link)?.into_iter();
        self.budget.work(1)?;
        children.next();
        self.budget.nodes(1)?;
        self.link_next(LinkState {
            chain: state,
            index,
            children,
            parts: Buffer::new(),
            pending_dot: None,
            dot: false,
        })
    }

    fn finish_chain(&mut self, state: ChainState) -> Result<(), CompilerError> {
        let mut dots = 0;
        for link in state.links.iter() {
            self.budget.work(1)?;
            if link.dot {
                dots += 1;
            }
        }
        if dots < 2 {
            let indent = state
                .links
                .find_map(self.budget, |link| {
                    (link.ended_line || (link.dot && self.arena.must_break(link.doc))).then_some(())
                })?
                .is_some();
            let docs =
                Buffer::from_iter(self.budget, state.links.into_iter().map(|link| link.doc))?;
            let tail = self.arena.concat(docs)?;
            let tail = if indent {
                self.arena.indent(tail)?
            } else {
                tail
            };
            return self.complete_concat([state.base, tail]);
        }
        let mut parts = Buffer::new();
        let mut line_ended = false;
        for link in state.links {
            self.budget.work(1)?;
            if link.dot && !line_ended {
                parts.push(self.budget, self.arena.softline()?)?;
            }
            parts.push(self.budget, link.doc)?;
            line_ended = link.ended_line;
        }
        let tail = self.arena.concat(parts)?;
        let tail = self.arena.indent(tail)?;
        let doc = self.concat([state.base, tail])?;
        let doc = self.arena.group(doc)?;
        self.complete(doc)
    }

    fn link_next(&mut self, mut state: LinkState) -> Result<(), CompilerError> {
        while state.children.len() != 0 {
            self.budget.work(1)?;
            match state.children.next().expect("a formatter work item") {
                SignificantChild::Token(index) => {
                    if matches!(self.kind(index), T::Dot | T::QuestionDot) {
                        state.dot = true;
                        let leading = self.gap_doc(index)?;
                        let token = self.token(index)?;
                        state.pending_dot = Some((leading, token));
                        continue;
                    }
                    if let Some((leading, dot)) = state.pending_dot.take() {
                        let between = self.gap_doc(index)?;
                        state.parts.extend(self.budget, [leading, between, dot])?;
                    }
                    self.push_token(&mut state.parts, index)?;
                }
                SignificantChild::Node(child) => {
                    if let Some((leading, dot)) = state.pending_dot.take() {
                        let between = self.leading_doc(child)?;
                        state.parts.extend(self.budget, [leading, between, dot])?;
                    }
                    self.later(move |this| {
                        state.parts.push(this.budget, this.take_doc()?)?;
                        this.link_next(state)
                    })?;
                    return match self.tree.kind(child) {
                        N::ArgList => self.emit_delimited(child, Emit::Arg),
                        N::TypeArgList => self.emit_delimited(child, Emit::Type),
                        _ => self.emit(child, Emit::Expr),
                    };
                }
            }
        }
        if let Some((leading, dot)) = state.pending_dot {
            state.parts.extend(self.budget, [leading, dot])?;
        }
        let mut ended_line = false;
        if state.index < state.chain.last
            && let Some(trailing) = self.trailing_comment()?
        {
            state.parts.push(self.budget, trailing)?;
            ended_line = true;
        }
        let doc = self.arena.concat(state.parts)?;
        state.chain.links.push_record(
            self.budget,
            Link {
                dot: state.dot,
                doc,
                ended_line,
            },
        )?;
        self.later(move |this| this.chain_next(state.chain))
    }
}
