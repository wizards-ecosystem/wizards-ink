use crate::db::phase::scan;
use crate::syntax::kind::NodeKind as K;
use crate::syntax::token::TokenKind as T;
use crate::syntax::tree::NodeId;

use super::buffer::Buffer;
use super::doc::DocId;
use super::text::normalize_line_endings;
use super::walk::{Emit, Flat, Grouping};
use super::{Builder, FResult, Kid};

struct ChainState {
    base: DocId,
    spine: std::iter::Enumerate<std::vec::IntoIter<NodeId>>,
    last: usize,
    links: Buffer<(bool, DocId)>,
}

struct LinkState {
    chain: ChainState,
    index: usize,
    kids: std::vec::IntoIter<Kid>,
    parts: Buffer<DocId>,
    pending_dot: Option<(DocId, DocId)>,
    dot: bool,
}

impl Builder<'_> {
    pub(super) fn emit_expr(&mut self, node: NodeId, statement: bool) -> FResult<()> {
        match self.tree.kind(node) {
            K::NameExpr | K::LiteralExpr => {
                let doc = self.tokens_flush(node)?;
                self.complete(doc)
            }
            K::StringExpr => self.emit_string(node),
            K::ParenExpr => self.emit_paren(node),
            K::TupleExpr => self.emit_tuple(node, Emit::Expr),
            K::ListExpr => self.emit_delimited(node, Emit::Expr),
            K::MapExpr => self.emit_delimited(node, Emit::MapEntry),
            K::UnaryExpr | K::RefExpr | K::RangeExpr => self.flat(node, Flat::Flush(Emit::Expr)),
            K::BinaryExpr => self.emit_binary(node),
            K::TryExpr | K::SpawnExpr | K::ScopeExpr => self.flat(node, Flat::Spaced(Emit::Expr)),
            K::ReturnStmt | K::BreakStmt | K::ContinueStmt => self.flat(node, Flat::KeywordStmt),
            K::FieldExpr | K::CallExpr | K::IndexExpr => self.emit_postfix(node),
            K::IfExpr => self.emit_if(node, statement, Grouping::Grouped),
            K::LetCondition => self.flat(node, Flat::Let(false)),
            K::MatchExpr => self.emit_match(node),
            K::ClosureExpr => self.flat(node, Flat::Closure),
            K::Block => self.emit(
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

    fn emit_string(&mut self, node: NodeId) -> FResult<()> {
        if let (Some(first), Some(last)) = (self.first_token(node)?, self.last_token(node)?) {
            let opening = self.token_text(first);
            let multiline = self.kind(first) == T::StringOpen
                && opening.len() >= 3
                && scan::starts_with(self.meter, &opening[opening.len() - 3..], "\"\"\"")?;
            let commented = self.has_comments(first, last)?;
            if multiline || commented {
                let leading = self.gap_doc(first)?;
                let span = crate::span::Span::new(
                    self.lexed.tokens[first].span.start,
                    self.lexed.tokens[last].span.end,
                );
                self.advance_past(last);
                let text = span.text(self.source);
                let doc = if multiline {
                    self.arena
                        .verbatim_block(normalize_line_endings(self.meter, text)?)?
                } else {
                    self.arena.text(text)?
                };
                return self.complete_concat([leading, doc]);
            }
        }
        self.flat(node, Flat::Flush(Emit::StringHole))
    }

    fn emit_paren(&mut self, node: NodeId) -> FResult<()> {
        let open = self.arena.nil()?;
        self.paren_next(self.kids(node)?.into_iter(), open, None, Buffer::new())
    }

    fn emit_binary(&mut self, node: NodeId) -> FResult<()> {
        let mut left = None;
        let mut operator = Buffer::new();
        let mut right = None;
        for kid in self.kids(node)? {
            self.meter.work(1)?;
            match kid {
                Kid::Node(node) if left.is_none() => left = Some(node),
                Kid::Node(node) => right = Some(node),
                Kid::Token(index) => operator.push(self.meter, index)?,
            }
        }
        self.later(move |this| {
            let mut head = Buffer::new();
            if left.is_some() {
                head.push(this.meter, this.take_doc()?)?;
            }
            let mut docs = Buffer::new();
            for index in operator {
                this.meter.work(1)?;
                this.push_token(&mut docs, index)?;
            }
            let operator = docs;
            let Some(right) = right else {
                for doc in operator {
                    this.meter.work(1)?;
                    this.push_space(&mut head)?;
                    head.push(this.meter, doc)?;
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

    fn emit_postfix(&mut self, node: NodeId) -> FResult<()> {
        let mut spine = Buffer::new();
        let mut base = node;
        while matches!(
            self.tree.kind(base),
            K::FieldExpr | K::CallExpr | K::IndexExpr
        ) {
            self.meter.work(1)?;
            let Some(Kid::Node(inner)) = self.kids(base)?.into_iter().next() else {
                break;
            };
            spine.push(self.meter, base)?;
            base = inner;
        }
        if spine.is_empty() {
            let doc = self.tokens_flush(node)?;
            return self.complete(doc);
        }
        spine.reverse(self.meter)?;
        self.later(move |this| {
            let base = this.take_doc()?;
            let last = spine.len() - 1;
            this.meter.nodes(1)?;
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
        mut kids: std::vec::IntoIter<Kid>,
        mut open: DocId,
        mut close: Option<usize>,
        mut inner: Buffer<DocId>,
    ) -> FResult<()> {
        while kids.len() != 0 {
            self.meter.work(1)?;
            match kids.next().expect("a formatter work item") {
                Kid::Token(index) => match self.kind(index) {
                    T::RParen => close = Some(index),
                    T::LParen if inner.is_empty() => open = self.token(index)?,
                    _ => self.push_token(&mut inner, index)?,
                },
                Kid::Node(child) => {
                    self.later(move |this| {
                        inner.push(this.meter, this.take_doc()?)?;
                        this.paren_next(kids, open, close, inner)
                    })?;
                    return self.emit(child, Emit::Expr);
                }
            }
        }
        let inside = self.closing_doc(close)?;
        let close = self.token_or(close, None)?;
        let mut body = Buffer::from_iter(self.meter, [self.arena.softline()?])?;
        body.extend(self.meter, inner)?;
        body.push(self.meter, inside)?;
        let body = self.arena.concat(body)?;
        let body = self.arena.indent(body)?;
        let line = self.arena.softline()?;
        let doc = self.concat([open, body, line, close])?;
        let doc = self.arena.group(doc)?;
        self.complete(doc)
    }

    fn finish_binary(&mut self, head: Buffer<DocId>, operator: Buffer<DocId>) -> FResult<()> {
        let value = self.take_doc()?;
        let mut tail = Buffer::from_iter(self.meter, [self.arena.line()?])?;
        tail.extend(self.meter, operator)?;
        self.push_space(&mut tail)?;
        tail.push(self.meter, value)?;
        let tail = self.arena.concat(tail)?;
        let tail = self.arena.indent(tail)?;
        let head = self.arena.concat(head)?;
        let doc = self.concat([head, tail])?;
        let doc = self.arena.group(doc)?;
        self.complete(doc)
    }

    fn chain_next(&mut self, mut state: ChainState) -> FResult<()> {
        self.meter.work(1)?;
        let Some((index, link)) = state.spine.next() else {
            return self.finish_chain(state);
        };
        let mut kids = self.kids(link)?.into_iter();
        self.meter.work(1)?;
        kids.next();
        self.meter.nodes(1)?;
        self.link_next(LinkState {
            chain: state,
            index,
            kids,
            parts: Buffer::new(),
            pending_dot: None,
            dot: false,
        })
    }

    fn finish_chain(&mut self, state: ChainState) -> FResult<()> {
        let mut dots = 0;
        for (dot, _) in state.links.iter() {
            self.meter.work(1)?;
            if *dot {
                dots += 1;
            }
        }
        if dots < 2 {
            let indent = state
                .links
                .find_map(self.meter, |&(dot, doc)| {
                    (dot && self.arena.must_break(doc)).then_some(())
                })?
                .is_some();
            let docs = Buffer::from_iter(self.meter, state.links.into_iter().map(|(_, doc)| doc))?;
            let tail = self.arena.concat(docs)?;
            let tail = if indent {
                self.arena.indent(tail)?
            } else {
                tail
            };
            return self.complete_concat([state.base, tail]);
        }
        let mut parts = Buffer::new();
        for (dot, doc) in state.links {
            self.meter.work(1)?;
            if dot {
                parts.push(self.meter, self.arena.softline()?)?;
            }
            parts.push(self.meter, doc)?;
        }
        let tail = self.arena.concat(parts)?;
        let tail = self.arena.indent(tail)?;
        let doc = self.concat([state.base, tail])?;
        let doc = self.arena.group(doc)?;
        self.complete(doc)
    }

    fn link_next(&mut self, mut state: LinkState) -> FResult<()> {
        while state.kids.len() != 0 {
            self.meter.work(1)?;
            match state.kids.next().expect("a formatter work item") {
                Kid::Token(index) => {
                    if matches!(self.kind(index), T::Dot | T::QuestionDot) {
                        state.dot = true;
                        let leading = self.gap_doc(index)?;
                        let token = self.token(index)?;
                        state.pending_dot = Some((leading, token));
                        continue;
                    }
                    if let Some((leading, dot)) = state.pending_dot.take() {
                        let between = self.gap_doc(index)?;
                        state.parts.extend(self.meter, [leading, between, dot])?;
                    }
                    self.push_token(&mut state.parts, index)?;
                }
                Kid::Node(child) => {
                    if let Some((leading, dot)) = state.pending_dot.take() {
                        let between = self.leading_doc(child)?;
                        state.parts.extend(self.meter, [leading, between, dot])?;
                    }
                    self.later(move |this| {
                        state.parts.push(this.meter, this.take_doc()?)?;
                        this.link_next(state)
                    })?;
                    return match self.tree.kind(child) {
                        K::ArgList => self.emit_delimited(child, Emit::Arg),
                        K::TypeArgList => self.emit_delimited(child, Emit::Type),
                        _ => self.emit(child, Emit::Expr),
                    };
                }
            }
        }
        if let Some((leading, dot)) = state.pending_dot {
            state.parts.extend(self.meter, [leading, dot])?;
        }
        if state.index < state.chain.last
            && let Some(trailing) = self.trailing_comment()?
        {
            state.parts.push(self.meter, trailing)?;
        }
        let doc = self.arena.concat(state.parts)?;
        state
            .chain
            .links
            .push_record(self.meter, (state.dot, doc))?;
        self.later(move |this| this.chain_next(state.chain))
    }
}
