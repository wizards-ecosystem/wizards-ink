use super::walk::*;
use super::*;

impl Builder<'_> {
    pub(super) fn emit_delimited(
        &mut self,
        node: NodeId,
        emit: Emit,
        keep_single: bool,
        group: bool,
    ) -> FResult<()> {
        let (open, close, elements) = self.split_delimited(node)?;
        let delimiters = match open.map(|index| self.kind(index)) {
            Some(T::LBracket) => Delimiters::brackets(open, close),
            Some(T::Lt) => Delimiters::angles(open, close),
            _ => Delimiters::parens(open, close),
        }
        .keeping_comma(keep_single && elements.len() == 1);
        self.emit_list(delimiters, elements, emit, group)?;
        Ok(())
    }

    pub(super) fn emit_list(
        &mut self,
        delimiters: Delimiters,
        elements: Buffer<NodeId>,
        emit: Emit,
        group: bool,
    ) -> FResult<()> {
        let open = match delimiters.open {
            Some(index) => self.token(index)?,
            None => self.arena.text(delimiters.open_text)?,
        };
        if elements.is_empty() {
            let inside = match delimiters.close {
                Some(index) => self.closing_comments(index)?,
                None => None,
            };
            let close = match delimiters.close {
                Some(index) => self.token(index)?,
                None => self.arena.text(delimiters.close_text)?,
            };
            let mut doc = match inside {
                Some(inside) => {
                    let inside = self.arena.indent(inside)?;
                    let line = self.arena.softline()?;
                    self.arena
                        .concat(Buffer::from_iter(self.meter, [open, inside, line, close])?)?
                }
                None => self
                    .arena
                    .concat(Buffer::from_iter(self.meter, [open, close])?)?,
            };
            if group {
                doc = self.arena.group(doc)?;
            }
            self.complete(doc)?;
            return Ok(());
        }
        let last = elements.len() - 1;
        self.meter.nodes(1)?;
        self.list_next(ListState {
            delimiters,
            elements: elements.into_iter().enumerate(),
            emit,
            last,
            open,
            parts: Buffer::new(),
            ended_line: false,
            group,
        })?;
        Ok(())
    }

    pub(super) fn list_next(&mut self, mut state: ListState) -> FResult<()> {
        self.meter.work(1)?;
        if let Some((index, element)) = state.elements.next() {
            if index > 0 && !std::mem::take(&mut state.ended_line) {
                state.parts.push(self.meter, self.arena.line()?)?;
            }
            let mut piece = Buffer::new();
            if let Some(first) = self.first_token(element)? {
                piece.push(self.meter, self.gap_doc(first)?)?;
            }
            let emit = state.emit;
            self.later(move |this| {
                piece.push(this.meter, this.take_doc()?)?;
                if let Some(comma) = this.next_comma()? {
                    piece.push(this.meter, this.skip(comma)?)?;
                }
                piece.push(
                    this.meter,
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
                    piece.push(this.meter, trailing)?;
                    state.ended_line = index < state.last;
                }
                state.parts.push(this.meter, this.arena.concat(piece)?)?;
                this.list_next(state)?;
                Ok(())
            })?;
            self.emit(element, emit)?;
            return Ok(());
        }
        let body = self.arena.concat(state.parts)?;
        let inside = self.closing_doc(state.delimiters.close)?;
        let line = self.arena.softline()?;
        let body = self
            .arena
            .concat(Buffer::from_iter(self.meter, [line, body, inside])?)?;
        let body = self.arena.indent(body)?;
        let line = self.arena.softline()?;
        let close = match state.delimiters.close {
            Some(index) => self.token(index)?,
            None => self.arena.text(state.delimiters.close_text)?,
        };
        let mut doc = self.arena.concat(Buffer::from_iter(
            self.meter,
            [state.open, body, line, close],
        )?)?;
        if state.group {
            doc = self.arena.group(doc)?;
        }
        self.complete(doc)?;
        Ok(())
    }

    pub(super) fn emit_block(
        &mut self,
        node: NodeId,
        inline_allowed: bool,
        tail: bool,
        group: Grouping,
    ) -> FResult<()> {
        let mut open = None;
        let mut close = None;
        let mut elements = Buffer::new();
        for kid in self.kids(node)? {
            self.meter.work(1)?;
            match kid {
                Kid::Token(index) => match self.kind(index) {
                    T::LBrace => open = Some(index),
                    T::RBrace => close = Some(index),
                    _ => {}
                },
                Kid::Node(node) => elements.push(self.meter, node)?,
            }
        }
        let open = self.token_or(open, None)?;
        let inline = inline_allowed
            && elements.len() == 1
            && self.tree.kind(elements[0]) == K::ExprStmt
            && !self.statement_is_control(elements[0])?;
        let last = elements.len().saturating_sub(1);
        self.meter.nodes(1)?;
        self.sequence_next(SequenceState {
            elements: elements.into_iter().enumerate(),
            emit: Emit::Stmt(false),
            last,
            tail,
            pieces: Buffer::new(),
            previous: None,
            blank_between: false,
            finish: SequenceFinish::Braced {
                open,
                close,
                inline,
                group,
            },
        })?;
        Ok(())
    }

    pub(super) fn sequence_next(&mut self, mut state: SequenceState) -> FResult<()> {
        while state.elements.len() != 0 {
            self.meter.work(1)?;
            let (index, element) = state.elements.next().expect("a formatter work item");
            let Some(first) = self.first_token(element)? else {
                continue;
            };
            let separate = state.blank_between
                && !(state.previous == Some(K::ImportItem)
                    && self.tree.kind(element) == K::ImportItem);
            let before = state.pieces.len();
            let newlines = self.leading_pieces(first, &mut state.pieces)?;
            let commented = state.pieces.len() > before;
            if separate && state.previous.is_some() && commented {
                state.pieces[before].blank_before = true;
            }
            let emit = match state.emit {
                Emit::Stmt(_) => Emit::Stmt(state.tail && index == state.last),
                other => other,
            };
            self.later(move |this| {
                let mut doc = this.take_doc()?;
                if let Some(trailing) = this.trailing_comment()? {
                    doc = this
                        .arena
                        .concat(Buffer::from_iter(this.meter, [doc, trailing])?)?;
                }
                let blank_before = !state.pieces.is_empty()
                    && (newlines >= 2 || (separate && state.previous.is_some() && !commented));
                state
                    .pieces
                    .push_record(this.meter, Piece { doc, blank_before })?;
                state.previous = Some(this.tree.kind(element));
                this.sequence_next(state)?;
                Ok(())
            })?;
            self.emit(element, emit)?;
            return Ok(());
        }
        let SequenceFinish::Braced {
            open,
            close,
            inline,
            group,
        } = state.finish
        else {
            self.completed
                .push_record(self.meter, Built::Pieces(state.pieces))?;
            return Ok(());
        };
        if let Some(close) = close {
            self.leading_pieces(close, &mut state.pieces)?;
        }
        let close = self.token_or(close, None)?;
        if state.pieces.is_empty() {
            self.complete_parts(Buffer::from_iter(self.meter, [open, close])?)?;
            return Ok(());
        }
        let body = self.join_pieces(state.pieces)?;
        let line = if inline {
            self.arena.line()?
        } else {
            self.arena.hardline()?
        };
        let body = self
            .arena
            .concat(Buffer::from_iter(self.meter, [line, body])?)?;
        let body = self.arena.indent(body)?;
        let line = if inline {
            self.arena.line()?
        } else {
            self.arena.hardline()?
        };
        let mut doc = self
            .arena
            .concat(Buffer::from_iter(self.meter, [open, body, line, close])?)?;
        if inline && group == Grouping::Grouped {
            doc = self.arena.group(doc)?;
        }
        self.complete(doc)?;
        Ok(())
    }
}
