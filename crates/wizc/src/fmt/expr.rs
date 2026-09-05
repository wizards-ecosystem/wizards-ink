use super::walk::*;
use super::*;

impl<'a> Builder<'a> {
    pub(super) fn emit_expr(&mut self, node: NodeId, statement: bool) {
        match self.tree.kind(node) {
            K::NameExpr | K::LiteralExpr => {
                let doc = self.tokens_flush(node);
                self.complete(doc);
            }
            K::StringExpr => self.emit_string(node),
            K::ParenExpr => self.emit_paren(node),
            K::TupleExpr => self.emit_delimited(node, Emit::Expr(false), true, true),
            K::ListExpr => self.emit_delimited(node, Emit::Expr(false), false, true),
            K::MapExpr => self.emit_delimited(node, Emit::MapEntry, false, true),
            K::UnaryExpr | K::RefExpr | K::RangeExpr => {
                self.flat(node, Flat::Flush(Emit::Expr(false)))
            }
            K::BinaryExpr => self.emit_binary(node),
            K::TryExpr | K::SpawnExpr | K::ScopeExpr => {
                self.flat(node, Flat::Spaced(Emit::Expr(false)))
            }
            K::ReturnStmt | K::BreakStmt | K::ContinueStmt => self.flat(node, Flat::KeywordStmt),
            K::FieldExpr | K::CallExpr | K::IndexExpr => self.emit_postfix(node),
            K::IfExpr => self.emit_if(node, statement, true),
            K::MatchExpr => self.emit_match(node),
            K::ClosureExpr => self.flat(node, Flat::Closure),
            K::Block => self.emit(node, Emit::Block(false, true, true)),
            _ => {
                let doc = self.verbatim(node);
                self.complete(doc);
            }
        }
    }

    pub(super) fn emit_paren(&mut self, node: NodeId) {
        let open = self.arena.nil();
        self.paren_next(self.kids(node).into_iter(), open, None, Vec::new());
    }

    pub(super) fn paren_next(
        &mut self,
        mut kids: std::vec::IntoIter<Kid>,
        mut open: DocId,
        mut close: Option<usize>,
        mut inner: Vec<DocId>,
    ) {
        while let Some(kid) = kids.next() {
            match kid {
                Kid::Tok(index) => match self.kind(index) {
                    T::RParen => close = Some(index),
                    T::LParen if inner.is_empty() => open = self.tok(index),
                    _ => inner.push(self.tok(index)),
                },
                Kid::Node(child) => {
                    self.later(move |this| {
                        inner.push(this.take_doc());
                        this.paren_next(kids, open, close, inner);
                    });
                    self.emit(child, Emit::Expr(false));
                    return;
                }
            }
        }
        let inside = close
            .and_then(|index| self.closing_comments(index))
            .unwrap_or_else(|| self.arena.nil());
        let close = close
            .map(|index| self.tok(index))
            .unwrap_or_else(|| self.arena.nil());
        let mut body = vec![self.arena.softline()];
        body.append(&mut inner);
        body.push(inside);
        let body = self.arena.concat(body);
        let body = self.arena.indent(body);
        let line = self.arena.softline();
        let doc = self.arena.concat(vec![open, body, line, close]);
        let doc = self.arena.group(doc);
        self.complete(doc);
    }

    pub(super) fn emit_binary(&mut self, node: NodeId) {
        let mut lhs = None;
        let mut operator = Vec::new();
        let mut rhs = None;
        for kid in self.kids(node) {
            match kid {
                Kid::Node(node) if lhs.is_none() => lhs = Some(node),
                Kid::Node(node) => rhs = Some(node),
                Kid::Tok(index) => operator.push(index),
            }
        }
        self.later(move |this| {
            let mut head = Vec::new();
            if lhs.is_some() {
                head.push(this.take_doc());
            }
            let operator: Vec<_> = operator.into_iter().map(|index| this.tok(index)).collect();
            let Some(rhs) = rhs else {
                for doc in operator {
                    head.push(this.arena.text(" "));
                    head.push(doc);
                }
                this.complete_parts(head);
                return;
            };
            this.later(move |this| {
                let value = this.take_doc();
                let mut tail = vec![this.arena.line()];
                tail.extend(operator);
                tail.push(this.arena.text(" "));
                tail.push(value);
                let tail = this.arena.concat(tail);
                let tail = this.arena.indent(tail);
                let head = this.arena.concat(head);
                let doc = this.arena.concat(vec![head, tail]);
                let doc = this.arena.group(doc);
                this.complete(doc);
            });
            this.emit(rhs, Emit::Expr(false));
        });
        if let Some(lhs) = lhs {
            self.emit(lhs, Emit::Expr(false));
        }
    }

    pub(super) fn emit_postfix(&mut self, node: NodeId) {
        let mut spine = Vec::new();
        let mut base = node;
        while matches!(
            self.tree.kind(base),
            K::FieldExpr | K::CallExpr | K::IndexExpr
        ) {
            let Some(Kid::Node(inner)) = self.kids(base).into_iter().next() else {
                break;
            };
            spine.push(base);
            base = inner;
        }
        if spine.is_empty() {
            let doc = self.tokens_flush(node);
            self.complete(doc);
            return;
        }
        spine.reverse();
        self.later(move |this| {
            let base = this.take_doc();
            let last = spine.len() - 1;
            this.chain_next(ChainState {
                base,
                spine: spine.into_iter().enumerate(),
                last,
                links: Vec::new(),
            });
        });
        self.emit(base, Emit::Expr(false));
    }

    pub(super) fn chain_next(&mut self, mut state: ChainState) {
        if let Some((index, link)) = state.spine.next() {
            let mut kids = self.kids(link).into_iter();
            kids.next();
            self.link_next(LinkState {
                chain: state,
                index,
                kids,
                parts: Vec::new(),
                pending_dot: None,
                dot: false,
            });
            return;
        }
        let dots = state.links.iter().filter(|(dot, _)| *dot).count();
        if dots < 2 {
            let indent = state
                .links
                .iter()
                .any(|&(dot, doc)| dot && self.arena.must_break(doc));
            let tail = self
                .arena
                .concat(state.links.into_iter().map(|(_, doc)| doc).collect());
            let tail = if indent {
                self.arena.indent(tail)
            } else {
                tail
            };
            self.complete_parts(vec![state.base, tail]);
            return;
        }
        let mut parts = Vec::new();
        for (dot, doc) in state.links {
            if dot {
                parts.push(self.arena.softline());
            }
            parts.push(doc);
        }
        let tail = self.arena.concat(parts);
        let tail = self.arena.indent(tail);
        let doc = self.arena.concat(vec![state.base, tail]);
        let doc = self.arena.group(doc);
        self.complete(doc);
    }

    pub(super) fn link_next(&mut self, mut state: LinkState) {
        while let Some(kid) = state.kids.next() {
            match kid {
                Kid::Tok(index) => {
                    if matches!(self.kind(index), T::Dot | T::QuestionDot) {
                        state.dot = true;
                        let leading = self.gap_doc(index);
                        let token = self.tok(index);
                        state.pending_dot = Some((leading, token));
                        continue;
                    }
                    if let Some((leading, dot)) = state.pending_dot.take() {
                        let between = self.gap_doc(index);
                        state.parts.extend([leading, between, dot]);
                    }
                    state.parts.push(self.tok(index));
                }
                Kid::Node(child) => {
                    if let Some((leading, dot)) = state.pending_dot.take() {
                        let between = self
                            .first_tok(child)
                            .map(|index| self.gap_doc(index))
                            .unwrap_or_else(|| self.arena.nil());
                        state.parts.extend([leading, between, dot]);
                    }
                    self.later(move |this| {
                        state.parts.push(this.take_doc());
                        this.link_next(state);
                    });
                    match self.tree.kind(child) {
                        K::ArgList => self.emit_delimited(child, Emit::Arg, false, true),
                        K::TypeArgList => self.emit_delimited(child, Emit::Type, false, true),
                        _ => self.emit(child, Emit::Expr(false)),
                    }
                    return;
                }
            }
        }
        if let Some((leading, dot)) = state.pending_dot {
            state.parts.extend([leading, dot]);
        }
        if state.index < state.chain.last
            && let Some(trailing) = self.trailing_comment()
        {
            state.parts.push(trailing);
        }
        let doc = self.arena.concat(state.parts);
        state.chain.links.push((state.dot, doc));
        self.later(move |this| this.chain_next(state.chain));
    }

    pub(super) fn emit_string(&mut self, node: NodeId) {
        if let (Some(first), Some(last)) = (self.first_tok(node), self.last_tok(node)) {
            let multiline =
                self.kind(first) == T::StringOpen && self.token_text(first).ends_with("\"\"\"");
            let commented =
                (first..=last).any(|index| matches!(self.kind(index), T::Comment | T::DocComment));
            if multiline || commented {
                let leading = self.gap_doc(first);
                let span = crate::span::Span::new(
                    self.lexed.tokens[first].span.start,
                    self.lexed.tokens[last].span.end,
                );
                self.cursor = self.cursor.max(last + 1);
                self.emitted_any = true;
                let text = span.text(self.source);
                let doc = if multiline {
                    self.arena.verbatim_block(normalize_line_endings(text))
                } else {
                    self.arena.text(text)
                };
                self.complete_parts(vec![leading, doc]);
                return;
            }
        }
        self.flat(node, Flat::Flush(Emit::StringHole));
    }
}
