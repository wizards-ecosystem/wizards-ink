use crate::compiler_control::CompilerError;
use crate::syntax::kind::NodeKind as N;
use crate::syntax::token::TokenKind as T;
use crate::syntax::tree::NodeId;

use super::buffer::Buffer;
use super::doc::DocId;
use super::walk::{Built, Emit, Grouping};
use super::{Builder, SignificantChild};

pub(super) struct Piece {
    pub(super) doc: DocId,
    pub(super) blank_before: bool,
}

/// The brackets around a comma list, and whether its final comma counts: `(x,)` is not `(x)`.
#[derive(Clone, Copy)]
pub(super) struct Delimiters {
    open: Option<usize>,
    close: Option<usize>,
    open_text: &'static str,
    close_text: &'static str,
    keep_trailing_comma: bool,
}

impl Delimiters {
    pub(super) fn parens(open: Option<usize>, close: Option<usize>) -> Self {
        Self::new(open, close, "(", ")")
    }

    pub(super) fn angles(open: Option<usize>, close: Option<usize>) -> Self {
        Self::new(open, close, "<", ">")
    }

    fn new(
        open: Option<usize>,
        close: Option<usize>,
        open_text: &'static str,
        close_text: &'static str,
    ) -> Self {
        Self {
            open,
            close,
            open_text,
            close_text,
            keep_trailing_comma: false,
        }
    }

    fn brackets(open: Option<usize>, close: Option<usize>) -> Self {
        Self::new(open, close, "[", "]")
    }
}

/// A delimited node's parts; separator commas stay in the token stream.
pub(super) struct Delimited {
    pub(super) open: Option<usize>,
    pub(super) close: Option<usize>,
    pub(super) elements: Buffer<NodeId>,
}

struct ListState {
    delimiters: Delimiters,
    elements: std::iter::Enumerate<std::vec::IntoIter<NodeId>>,
    emit: Emit,
    last: usize,
    open: DocId,
    parts: Buffer<DocId>,
    ended_line: bool,
    group: Grouping,
}

struct SequenceState {
    elements: std::iter::Enumerate<std::vec::IntoIter<NodeId>>,
    emit: Emit,
    last: usize,
    pieces: Buffer<Piece>,
    previous: Option<N>,
    blank_between: bool,
    finish: SequenceFinish,
}

pub(super) enum SequenceFinish {
    Pieces,
    Braced {
        open: DocId,
        close: Option<usize>,
        inline: bool,
        group: Grouping,
    },
}

impl Builder<'_> {
    /// `open a, b, c close`: flat when it fits, else one element per line with a trailing comma.
    pub(super) fn walk_list(
        &mut self,
        delimiters: Delimiters,
        elements: &[NodeId],
        emit: Emit,
        group: Grouping,
    ) -> Result<DocId, CompilerError> {
        self.drive_from(|this| {
            let elements = Buffer::from_iter(this.budget, elements.iter().copied())?;
            this.later(move |this| this.emit_list(delimiters, elements, emit, group))
        })?;
        self.take_doc()
    }

    pub(super) fn walk_items(&mut self, items: &[NodeId]) -> Result<Buffer<Piece>, CompilerError> {
        self.drive_sequence(items, Emit::Item, true, SequenceFinish::Pieces)?;
        self.budget.work(1)?;
        match self.completed.pop() {
            Some(Built::Pieces(pieces)) => Ok(pieces),
            _ => unreachable!("a completed formatter sequence"),
        }
    }

    /// `head` + `{ ... }` around newline-separated members.
    pub(super) fn walk_braced(
        &mut self,
        head: DocId,
        close: Option<usize>,
        elements: &[NodeId],
        emit: Emit,
        blank_between: bool,
    ) -> Result<DocId, CompilerError> {
        let finish = SequenceFinish::Braced {
            open: head,
            close,
            inline: false,
            group: Grouping::Ungrouped,
        };
        self.drive_sequence(elements, emit, blank_between, finish)?;
        self.take_doc()
    }

    pub(super) fn start_sequence(
        &mut self,
        elements: Buffer<NodeId>,
        emit: Emit,
        blank_between: bool,
        finish: SequenceFinish,
    ) -> Result<(), CompilerError> {
        let last = elements.len().saturating_sub(1);
        self.budget.nodes(1)?;
        self.sequence_next(SequenceState {
            elements: elements.into_iter().enumerate(),
            emit,
            last,
            pieces: Buffer::new(),
            previous: None,
            blank_between,
            finish,
        })
    }

    pub(super) fn emit_delimited(&mut self, node: NodeId, emit: Emit) -> Result<(), CompilerError> {
        self.delimited_list(node, emit, false)
    }

    pub(super) fn emit_tuple(&mut self, node: NodeId, emit: Emit) -> Result<(), CompilerError> {
        self.delimited_list(node, emit, true)
    }

    pub(super) fn emit_list(
        &mut self,
        delimiters: Delimiters,
        elements: Buffer<NodeId>,
        emit: Emit,
        group: Grouping,
    ) -> Result<(), CompilerError> {
        let open = self.token_or(delimiters.open, Some(delimiters.open_text))?;
        if elements.is_empty() {
            return self.empty_list(delimiters, open, group);
        }
        let last = elements.len() - 1;
        self.budget.nodes(1)?;
        self.list_next(ListState {
            delimiters,
            elements: elements.into_iter().enumerate(),
            emit,
            last,
            open,
            parts: Buffer::new(),
            ended_line: false,
            group,
        })
    }

    pub(super) fn block(&mut self, node: NodeId, tail: bool) -> Result<DocId, CompilerError> {
        self.walk(
            node,
            Emit::Block {
                inline: false,
                tail,
                group: Grouping::Grouped,
            },
        )
    }

    pub(super) fn emit_block(
        &mut self,
        node: NodeId,
        inline_allowed: bool,
        tail: bool,
        group: Grouping,
    ) -> Result<(), CompilerError> {
        let mut open = None;
        let mut close = None;
        let mut elements = Buffer::new();
        for child in self.significant_children(node)? {
            self.budget.work(1)?;
            match child {
                SignificantChild::Token(index) => match self.kind(index) {
                    T::LBrace => open = Some(index),
                    T::RBrace => close = Some(index),
                    _ => {}
                },
                SignificantChild::Node(node) => elements.push(self.budget, node)?,
            }
        }
        let open = self.token_or(open, None)?;
        let inline = inline_allowed
            && elements.len() == 1
            && self.tree.kind(elements[0]) == N::ExprStmt
            && !self.statement_is_control(elements[0])?;
        let finish = SequenceFinish::Braced {
            open,
            close,
            inline,
            group,
        };
        self.start_sequence(elements, Emit::Stmt { tail }, false, finish)
    }

    pub(super) fn join_pieces(&mut self, pieces: Buffer<Piece>) -> Result<DocId, CompilerError> {
        let mut parts = Buffer::new();
        for (index, piece) in pieces.into_iter().enumerate() {
            self.budget.work(1)?;
            if index > 0 {
                let separator = if piece.blank_before {
                    self.arena.blank()?
                } else {
                    self.arena.hardline()?
                };
                parts.push(self.budget, separator)?;
            }
            parts.push(self.budget, piece.doc)?;
        }
        self.arena.concat(parts)
    }

    pub(super) fn split_delimited(&self, node: NodeId) -> Result<Delimited, CompilerError> {
        let mut open = None;
        let mut close = None;
        let mut elements = Buffer::new();
        for child in self.significant_children(node)? {
            self.budget.work(1)?;
            match child {
                SignificantChild::Token(index) => match self.kind(index) {
                    T::LParen | T::LBracket | T::Lt if open.is_none() => open = Some(index),
                    T::RParen | T::RBracket | T::Gt => close = Some(index),
                    _ => {}
                },
                SignificantChild::Node(inner) => elements.push(self.budget, inner)?,
            }
        }
        Ok(Delimited {
            open,
            close,
            elements,
        })
    }

    fn drive_sequence(
        &mut self,
        elements: &[NodeId],
        emit: Emit,
        blank_between: bool,
        finish: SequenceFinish,
    ) -> Result<(), CompilerError> {
        self.drive_from(|this| {
            let elements = Buffer::from_iter(this.budget, elements.iter().copied())?;
            this.later(move |this| this.start_sequence(elements, emit, blank_between, finish))
        })
    }

    fn sequence_next(&mut self, mut state: SequenceState) -> Result<(), CompilerError> {
        while state.elements.len() != 0 {
            self.budget.work(1)?;
            let (index, element) = state.elements.next().expect("a formatter work item");
            let Some(first) = self.first_token(element)? else {
                continue;
            };
            let separate = state.blank_between
                && !(state.previous == Some(N::ImportItem)
                    && self.tree.kind(element) == N::ImportItem);
            let before = state.pieces.len();
            let newlines = self.leading_pieces(first, &mut state.pieces)?;
            let commented = state.pieces.len() > before;
            if separate && state.previous.is_some() && commented {
                state.pieces[before].blank_before = true;
            }
            let emit = match state.emit {
                Emit::Stmt { tail } => Emit::Stmt {
                    tail: tail && index == state.last,
                },
                other => other,
            };
            self.later(move |this| {
                let mut doc = this.take_doc()?;
                if let Some(trailing) = this.trailing_comment()? {
                    doc = this.concat([doc, trailing])?;
                }
                let blank_before = !state.pieces.is_empty()
                    && (newlines >= 2 || (separate && state.previous.is_some() && !commented));
                state
                    .pieces
                    .push_record(this.budget, Piece { doc, blank_before })?;
                state.previous = Some(this.tree.kind(element));
                this.sequence_next(state)
            })?;
            return self.emit(element, emit);
        }
        match state.finish {
            SequenceFinish::Pieces => self
                .completed
                .push_record(self.budget, Built::Pieces(state.pieces)),
            SequenceFinish::Braced {
                open,
                close,
                inline,
                group,
            } => self.finish_braced(state.pieces, open, close, inline, group),
        }
    }

    fn delimited_list(
        &mut self,
        node: NodeId,
        emit: Emit,
        keep_single: bool,
    ) -> Result<(), CompilerError> {
        let Delimited {
            open,
            close,
            elements,
        } = self.split_delimited(node)?;
        let mut delimiters = match open.map(|index| self.kind(index)) {
            Some(T::LBracket) => Delimiters::brackets(open, close),
            Some(T::Lt) => Delimiters::angles(open, close),
            _ => Delimiters::parens(open, close),
        };
        delimiters.keep_trailing_comma = keep_single && elements.len() == 1;
        self.emit_list(delimiters, elements, emit, Grouping::Grouped)
    }

    fn empty_list(
        &mut self,
        delimiters: Delimiters,
        open: DocId,
        group: Grouping,
    ) -> Result<(), CompilerError> {
        let inside = match delimiters.close {
            Some(index) => self.closing_comments(index)?,
            None => None,
        };
        let close = self.token_or(delimiters.close, Some(delimiters.close_text))?;
        let doc = match inside {
            Some(inside) => {
                let inside = self.arena.indent(inside)?;
                let line = self.arena.softline()?;
                self.concat([open, inside, line, close])?
            }
            None => self.concat([open, close])?,
        };
        self.complete_list(doc, group)
    }

    fn list_next(&mut self, mut state: ListState) -> Result<(), CompilerError> {
        self.budget.work(1)?;
        let Some((index, element)) = state.elements.next() else {
            return self.finish_list(state);
        };
        if index > 0 && !std::mem::take(&mut state.ended_line) {
            state.parts.push(self.budget, self.arena.line()?)?;
        }
        let mut piece = Buffer::new();
        if let Some(first) = self.first_token(element)? {
            piece.push(self.budget, self.gap_doc(first)?)?;
        }
        let emit = state.emit;
        self.later(move |this| {
            piece.push(this.budget, this.take_doc()?)?;
            if let Some(comma) = this.next_comma()? {
                piece.push(this.budget, this.skip(comma)?)?;
            }
            piece.push(
                this.budget,
                if index < state.last || state.delimiters.keep_trailing_comma {
                    this.arena.text(",")?
                } else {
                    this.arena.if_break(",", "")?
                },
            )?;
            let trailing = if index == state.last {
                this.trailing_comment_before_break()?
            } else {
                this.trailing_comment()?
            };
            if let Some(trailing) = trailing {
                piece.push(this.budget, trailing)?;
                state.ended_line = index < state.last;
            }
            state.parts.push(this.budget, this.arena.concat(piece)?)?;
            this.list_next(state)
        })?;
        self.emit(element, emit)
    }

    /// Whether a statement is a control-flow form that always takes its own lines.
    fn statement_is_control(&self, node: NodeId) -> Result<bool, CompilerError> {
        let Some(SignificantChild::Node(inner)) =
            self.significant_children(node)?.into_iter().next()
        else {
            return Ok(false);
        };
        Ok(matches!(
            self.tree.kind(inner),
            N::MatchExpr | N::Block | N::ForStmt | N::WhileStmt | N::LoopStmt | N::IfExpr
        ))
    }

    fn finish_braced(
        &mut self,
        mut pieces: Buffer<Piece>,
        open: DocId,
        close: Option<usize>,
        inline: bool,
        group: Grouping,
    ) -> Result<(), CompilerError> {
        if let Some(close) = close {
            self.leading_pieces(close, &mut pieces)?;
        }
        let close = self.token_or(close, None)?;
        if pieces.is_empty() {
            return self.complete_concat([open, close]);
        }
        let body = self.join_pieces(pieces)?;
        let line = self.block_break(inline)?;
        let body = self.concat([line, body])?;
        let body = self.arena.indent(body)?;
        let line = self.block_break(inline)?;
        let mut doc = self.concat([open, body, line, close])?;
        if inline && group == Grouping::Grouped {
            doc = self.arena.group(doc)?;
        }
        self.complete(doc)
    }

    fn complete_list(&mut self, doc: DocId, group: Grouping) -> Result<(), CompilerError> {
        let doc = match group {
            Grouping::Grouped => self.arena.group(doc)?,
            Grouping::Ungrouped => doc,
        };
        self.complete(doc)
    }

    fn finish_list(&mut self, state: ListState) -> Result<(), CompilerError> {
        let body = self.arena.concat(state.parts)?;
        let inside = self.closing_doc(state.delimiters.close)?;
        let line = self.arena.softline()?;
        let body = self.concat([line, body, inside])?;
        let body = self.arena.indent(body)?;
        let line = self.arena.softline()?;
        let close = self.token_or(state.delimiters.close, Some(state.delimiters.close_text))?;
        let doc = self.concat([state.open, body, line, close])?;
        self.complete_list(doc, state.group)
    }

    fn next_comma(&self) -> Result<Option<usize>, CompilerError> {
        let mut index = self.cursor;
        loop {
            self.budget.work(1)?;
            match self.lexed.tokens.get(index).map(|token| token.kind) {
                Some(T::Whitespace | T::Newline) => index += 1,
                Some(T::Comma) => return Ok(Some(index)),
                _ => return Ok(None),
            }
        }
    }

    fn block_break(&mut self, inline: bool) -> Result<DocId, CompilerError> {
        if inline {
            self.arena.line()
        } else {
            self.arena.hardline()
        }
    }
}
