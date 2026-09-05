use super::walk::*;
use super::*;

impl<'a> Builder<'a> {
    pub(super) fn emit_delimited(
        &mut self,
        node: NodeId,
        emit: Emit,
        keep_single: bool,
        group: bool,
    ) {
        let (open, close, elements) = self.split_delimited(node);
        let delims = match open.map(|index| self.kind(index)) {
            Some(T::LBracket) => Delims::brackets(open, close),
            Some(T::Lt) => Delims::angles(open, close),
            _ => Delims::parens(open, close),
        }
        .keeping_comma(keep_single && elements.len() == 1);
        self.emit_list(delims, elements, emit, group);
    }

    pub(super) fn emit_list(
        &mut self,
        delims: Delims,
        elements: Vec<NodeId>,
        emit: Emit,
        group: bool,
    ) {
        let open = match delims.open {
            Some(index) => self.tok(index),
            None => self.arena.text(delims.open_text),
        };
        if elements.is_empty() {
            let inside = delims.close.and_then(|index| self.closing_comments(index));
            let close = match delims.close {
                Some(index) => self.tok(index),
                None => self.arena.text(delims.close_text),
            };
            let mut doc = match inside {
                Some(inside) => {
                    let inside = self.arena.indent(inside);
                    let line = self.arena.softline();
                    self.arena.concat(vec![open, inside, line, close])
                }
                None => self.arena.concat(vec![open, close]),
            };
            if group {
                doc = self.arena.group(doc);
            }
            self.complete(doc);
            return;
        }
        let last = elements.len() - 1;
        self.list_next(ListState {
            delims,
            elements: elements.into_iter().enumerate(),
            emit,
            last,
            open,
            parts: Vec::new(),
            ended_line: false,
            group,
        });
    }

    pub(super) fn list_next(&mut self, mut state: ListState) {
        if let Some((index, element)) = state.elements.next() {
            if index > 0 && !std::mem::take(&mut state.ended_line) {
                state.parts.push(self.arena.line());
            }
            let mut piece = Vec::new();
            if let Some(first) = self.first_tok(element) {
                piece.push(self.gap_doc(first));
            }
            let emit = state.emit;
            self.later(move |this| {
                piece.push(this.take_doc());
                if let Some(comma) = this.next_comma() {
                    piece.push(this.skip(comma));
                }
                piece.push(if index < state.last || state.delims.keep_trailing_comma {
                    this.arena.text(",")
                } else {
                    this.arena.if_break(",", "")
                });
                let trailing = if index == state.last {
                    this.trailing_comment_before_break()
                } else {
                    this.trailing_comment()
                };
                if let Some(trailing) = trailing {
                    piece.push(trailing);
                    state.ended_line = index < state.last;
                }
                state.parts.push(this.arena.concat(piece));
                this.list_next(state);
            });
            self.emit(element, emit);
            return;
        }
        let body = self.arena.concat(state.parts);
        let inside = state
            .delims
            .close
            .and_then(|index| self.closing_comments(index))
            .unwrap_or_else(|| self.arena.nil());
        let line = self.arena.softline();
        let body = self.arena.concat(vec![line, body, inside]);
        let body = self.arena.indent(body);
        let line = self.arena.softline();
        let close = match state.delims.close {
            Some(index) => self.tok(index),
            None => self.arena.text(state.delims.close_text),
        };
        let mut doc = self.arena.concat(vec![state.open, body, line, close]);
        if state.group {
            doc = self.arena.group(doc);
        }
        self.complete(doc);
    }

    pub(super) fn emit_block(
        &mut self,
        node: NodeId,
        inline_allowed: bool,
        tail: bool,
        group: bool,
    ) {
        let mut open = None;
        let mut close = None;
        let mut elements = Vec::new();
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => match self.kind(index) {
                    T::LBrace => open = Some(index),
                    T::RBrace => close = Some(index),
                    _ => {}
                },
                Kid::Node(node) => elements.push(node),
            }
        }
        let open = open
            .map(|index| self.tok(index))
            .unwrap_or_else(|| self.arena.nil());
        let inline = inline_allowed
            && elements.len() == 1
            && self.tree.kind(elements[0]) == K::ExprStmt
            && !self.stmt_is_control(elements[0]);
        let last = elements.len().saturating_sub(1);
        self.sequence_next(SequenceState {
            elements: elements.into_iter().enumerate(),
            emit: Emit::Stmt(false),
            last,
            tail,
            pieces: Vec::new(),
            previous: None,
            blank_between: false,
            finish: SequenceFinish::Braced {
                open,
                close,
                inline,
                group,
            },
        });
    }

    pub(super) fn sequence_next(&mut self, mut state: SequenceState) {
        while let Some((index, element)) = state.elements.next() {
            let Some(first) = self.first_tok(element) else {
                continue;
            };
            let separate = state.blank_between
                && !(state.previous == Some(K::ImportItem)
                    && self.tree.kind(element) == K::ImportItem);
            let before = state.pieces.len();
            let newlines = self.leading_pieces(first, &mut state.pieces);
            let commented = state.pieces.len() > before;
            if separate && state.previous.is_some() && commented {
                state.pieces[before].blank_before = true;
            }
            let emit = match state.emit {
                Emit::Stmt(_) => Emit::Stmt(state.tail && index == state.last),
                other => other,
            };
            self.later(move |this| {
                let mut doc = this.take_doc();
                if let Some(trailing) = this.trailing_comment() {
                    doc = this.arena.concat(vec![doc, trailing]);
                }
                let blank_before = !state.pieces.is_empty()
                    && (newlines >= 2 || (separate && state.previous.is_some() && !commented));
                state.pieces.push(Piece { doc, blank_before });
                state.previous = Some(this.tree.kind(element));
                this.sequence_next(state);
            });
            self.emit(element, emit);
            return;
        }
        let SequenceFinish::Braced {
            open,
            close,
            inline,
            group,
        } = state.finish
        else {
            self.completed.push(Built::Pieces(state.pieces));
            return;
        };
        if let Some(close) = close {
            self.leading_pieces(close, &mut state.pieces);
        }
        let close = close
            .map(|index| self.tok(index))
            .unwrap_or_else(|| self.arena.nil());
        if state.pieces.is_empty() {
            self.complete_parts(vec![open, close]);
            return;
        }
        let body = self.join_pieces(state.pieces);
        let line = if inline {
            self.arena.line()
        } else {
            self.arena.hardline()
        };
        let body = self.arena.concat(vec![line, body]);
        let body = self.arena.indent(body);
        let line = if inline {
            self.arena.line()
        } else {
            self.arena.hardline()
        };
        let mut doc = self.arena.concat(vec![open, body, line, close]);
        if inline && group {
            doc = self.arena.group(doc);
        }
        self.complete(doc);
    }
}
