use super::walk::*;
use super::*;

impl Builder<'_> {
    pub(super) fn emit_expr(&mut self, node: NodeId, statement: bool) -> FResult<()> {
        match self.tree.kind(node) {
            K::NameExpr | K::LiteralExpr => {
                let doc = self.tokens_flush(node)?;
                self.complete(doc)?;
            }
            K::StringExpr => self.emit_string(node)?,
            K::ParenExpr => self.emit_paren(node)?,
            K::TupleExpr => self.emit_delimited(node, Emit::Expr(false), true, true)?,
            K::ListExpr => self.emit_delimited(node, Emit::Expr(false), false, true)?,
            K::MapExpr => self.emit_delimited(node, Emit::MapEntry, false, true)?,
            K::UnaryExpr | K::RefExpr | K::RangeExpr => {
                self.flat(node, Flat::Flush(Emit::Expr(false)))?
            }
            K::BinaryExpr => self.emit_binary(node)?,
            K::TryExpr | K::SpawnExpr | K::ScopeExpr => {
                self.flat(node, Flat::Spaced(Emit::Expr(false)))?
            }
            K::ReturnStmt | K::BreakStmt | K::ContinueStmt => self.flat(node, Flat::KeywordStmt)?,
            K::FieldExpr | K::CallExpr | K::IndexExpr => self.emit_postfix(node)?,
            K::IfExpr => self.emit_if(node, statement, true)?,
            K::LetCondition => self.flat(node, Flat::Let(false))?,
            K::MatchExpr => self.emit_match(node)?,
            K::ClosureExpr => self.flat(node, Flat::Closure)?,
            K::Block => self.emit(node, Emit::Block(false, true, Grouping::Grouped))?,
            _ => {
                let doc = self.verbatim(node)?;
                self.complete(doc)?;
            }
        };
        Ok(())
    }

    pub(super) fn emit_paren(&mut self, node: NodeId) -> FResult<()> {
        let open = self.arena.nil()?;
        self.paren_next(self.kids(node)?.into_iter(), open, None, Buffer::new())?;
        Ok(())
    }

    pub(super) fn paren_next(
        &mut self,
        mut kids: std::vec::IntoIter<Kid>,
        mut open: DocId,
        mut close: Option<usize>,
        mut inner: Buffer<DocId>,
    ) -> FResult<()> {
        while kids.len() != 0 {
            self.meter.work(1)?;
            let kid = kids.next().expect("a formatter work item");
            match kid {
                Kid::Token(index) => match self.kind(index) {
                    T::RParen => close = Some(index),
                    T::LParen if inner.is_empty() => open = self.token(index)?,
                    _ => inner.push(self.meter, self.token(index)?)?,
                },
                Kid::Node(child) => {
                    self.later(move |this| {
                        inner.push(this.meter, this.take_doc()?)?;
                        this.paren_next(kids, open, close, inner)?;
                        Ok(())
                    })?;
                    self.emit(child, Emit::Expr(false))?;
                    return Ok(());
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
        let doc = self
            .arena
            .concat(Buffer::from_iter(self.meter, [open, body, line, close])?)?;
        let doc = self.arena.group(doc)?;
        self.complete(doc)?;
        Ok(())
    }

    pub(super) fn emit_binary(&mut self, node: NodeId) -> FResult<()> {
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
                docs.push(this.meter, this.token(index)?)?;
            }
            let operator = docs;
            let Some(right) = right else {
                for doc in operator {
                    this.meter.work(1)?;
                    head.push(this.meter, this.arena.text(" ")?)?;
                    head.push(this.meter, doc)?;
                }
                this.complete_parts(head)?;
                return Ok(());
            };
            this.later(move |this| {
                let value = this.take_doc()?;
                let mut tail = Buffer::from_iter(this.meter, [this.arena.line()?])?;
                tail.extend(this.meter, operator)?;
                tail.push(this.meter, this.arena.text(" ")?)?;
                tail.push(this.meter, value)?;
                let tail = this.arena.concat(tail)?;
                let tail = this.arena.indent(tail)?;
                let head = this.arena.concat(head)?;
                let doc = this
                    .arena
                    .concat(Buffer::from_iter(this.meter, [head, tail])?)?;
                let doc = this.arena.group(doc)?;
                this.complete(doc)?;
                Ok(())
            })?;
            this.emit(right, Emit::Expr(false))?;
            Ok(())
        })?;
        if let Some(left) = left {
            self.emit(left, Emit::Expr(false))?;
        };
        Ok(())
    }

    pub(super) fn emit_postfix(&mut self, node: NodeId) -> FResult<()> {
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
            self.complete(doc)?;
            return Ok(());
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
            })?;
            Ok(())
        })?;
        self.emit(base, Emit::Expr(false))?;
        Ok(())
    }

    pub(super) fn chain_next(&mut self, mut state: ChainState) -> FResult<()> {
        self.meter.work(1)?;
        if let Some((index, link)) = state.spine.next() {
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
            })?;
            return Ok(());
        }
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
            self.complete_parts(Buffer::from_iter(self.meter, [state.base, tail])?)?;
            return Ok(());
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
        let doc = self
            .arena
            .concat(Buffer::from_iter(self.meter, [state.base, tail])?)?;
        let doc = self.arena.group(doc)?;
        self.complete(doc)?;
        Ok(())
    }

    pub(super) fn link_next(&mut self, mut state: LinkState) -> FResult<()> {
        while state.kids.len() != 0 {
            self.meter.work(1)?;
            let kid = state.kids.next().expect("a formatter work item");
            match kid {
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
                    state.parts.push(self.meter, self.token(index)?)?;
                }
                Kid::Node(child) => {
                    if let Some((leading, dot)) = state.pending_dot.take() {
                        let between = self.leading_doc(child)?;
                        state.parts.extend(self.meter, [leading, between, dot])?;
                    }
                    self.later(move |this| {
                        state.parts.push(this.meter, this.take_doc()?)?;
                        this.link_next(state)?;
                        Ok(())
                    })?;
                    match self.tree.kind(child) {
                        K::ArgList => self.emit_delimited(child, Emit::Arg, false, true)?,
                        K::TypeArgList => self.emit_delimited(child, Emit::Type, false, true)?,
                        _ => self.emit(child, Emit::Expr(false))?,
                    }
                    return Ok(());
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
        self.later(move |this| this.chain_next(state.chain))?;
        Ok(())
    }

    pub(super) fn emit_string(&mut self, node: NodeId) -> FResult<()> {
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
                self.cursor = self.cursor.max(last + 1);
                self.emitted_any = true;
                let text = span.text(self.source);
                let doc = if multiline {
                    self.arena
                        .verbatim_block(normalize_line_endings(self.meter, text)?)?
                } else {
                    self.arena.text(text)?
                };
                self.complete_parts(Buffer::from_iter(self.meter, [leading, doc])?)?;
                return Ok(());
            }
        }
        self.flat(node, Flat::Flush(Emit::StringHole))?;
        Ok(())
    }
}
