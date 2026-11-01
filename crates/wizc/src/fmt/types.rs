use super::walk::*;
use super::*;

impl Builder<'_> {
    pub(super) fn emit_pattern(&mut self, node: NodeId) -> FResult<()> {
        match self.tree.kind(node) {
            K::PathPat => self.emit_path(node, Emit::Pattern)?,
            K::TuplePat => self.emit_delimited(node, Emit::Pattern, true, true)?,
            K::LiteralPat | K::RangePat | K::RestPat => {
                self.flat(node, Flat::Flush(Emit::Expr(false)))?
            }
            K::OrPat => self.flat(node, Flat::OrPattern)?,
            K::PatArg => self.flat(node, Flat::Labeled(Emit::Pattern))?,
            _ => {
                let doc = self.verbatim(node)?;
                self.complete(doc)?;
            }
        };
        Ok(())
    }

    pub(super) fn emit_type(&mut self, node: NodeId) -> FResult<()> {
        match self.tree.kind(node) {
            K::PathType => {
                if let Some(inner) =
                    option_path_inner(self.meter, self.tree, self.lexed, self.source, node)?
                    && !self.optional_needs_explicit_form(inner)?
                    && !self.type_path_has_comments(node)?
                {
                    let head = self
                        .kids(node)?
                        .find_map(self.meter, |kid| match kid {
                            Kid::Token(index) => Some(*index),
                            Kid::Node(_) => None,
                        })?
                        .expect("Option path has a name");
                    let args = self
                        .node_of(node, K::TypeArgList)?
                        .expect("Option path has type arguments");
                    let (open, close, _) = self.split_delimited(args)?;
                    let leading = self.skip(head)?;
                    let before = self.skip(open.expect("type arguments have `<`"))?;
                    self.later(move |this| {
                        let inner = this.take_doc()?;
                        let before_question = this.skip(close.expect("type arguments have `>`"))?;
                        let question = this.arena.text("?")?;
                        this.complete_parts(Buffer::from_iter(
                            this.meter,
                            [leading, before, inner, before_question, question],
                        )?)?;
                        Ok(())
                    })?;
                    self.emit(inner, Emit::Type)?;
                } else {
                    self.emit_path(node, Emit::Type)?;
                }
            }
            K::TupleType => self.emit_delimited(node, Emit::Type, false, true)?,
            K::FnType => self.emit_fn_type(node)?,
            K::OptionalType => {
                let Some(inner) = find_node(self.meter, self.tree, node, is_type)? else {
                    let doc = self.verbatim(node)?;
                    self.complete(doc)?;
                    return Ok(());
                };
                let Some(question) = self.kids(node)?.find_map(self.meter, |kid| match kid {
                    Kid::Token(index) if self.kind(*index) == T::Question => Some(*index),
                    _ => None,
                })?
                else {
                    let doc = self.verbatim(node)?;
                    self.complete(doc)?;
                    return Ok(());
                };
                let explicit = self.optional_needs_explicit_form(inner)?;
                let open = if explicit {
                    Some(self.arena.text("Option<")?)
                } else {
                    None
                };
                self.later(move |this| {
                    let inner = this.take_doc()?;
                    if let Some(open) = open {
                        let before_close = this.skip(question)?;
                        let close = this.arena.text(">")?;
                        this.complete_parts(Buffer::from_iter(
                            this.meter,
                            [open, inner, before_close, close],
                        )?)?;
                    } else {
                        let question = this.token(question)?;
                        this.complete_parts(Buffer::from_iter(this.meter, [inner, question])?)?;
                    };
                    Ok(())
                })?;
                self.emit(inner, Emit::Type)?;
            }
            _ => {
                let doc = self.verbatim(node)?;
                self.complete(doc)?;
            }
        };
        Ok(())
    }

    pub(super) fn emit_path(&mut self, node: NodeId, emit: Emit) -> FResult<()> {
        let mut parts = Buffer::new();
        let mut args = None;
        for kid in self.kids(node)? {
            self.meter.work(1)?;
            match kid {
                Kid::Token(index) => parts.push(self.meter, self.token(index)?)?,
                Kid::Node(node) => args = Some(node),
            }
        }
        let head = self.arena.concat(parts)?;
        let Some(args) = args else {
            self.complete(head)?;
            return Ok(());
        };
        self.later(move |this| {
            let list = this.take_doc()?;
            this.complete_parts(Buffer::from_iter(this.meter, [head, list])?)?;
            Ok(())
        })?;
        self.emit_delimited(args, emit, false, true)?;
        Ok(())
    }

    pub(super) fn emit_fn_type(&mut self, node: NodeId) -> FResult<()> {
        let mut open = None;
        let mut close = None;
        let mut arrow = None;
        let mut keyword = None;
        let mut params = Buffer::new();
        let mut return_type = None;
        let mut row = None;
        for kid in self.kids(node)? {
            self.meter.work(1)?;
            match kid {
                Kid::Token(index) => match self.kind(index) {
                    T::Fn => keyword = Some(index),
                    T::LParen => open = Some(index),
                    T::RParen => close = Some(index),
                    T::Arrow => arrow = Some(index),
                    _ => {}
                },
                Kid::Node(node) if self.tree.kind(node) == K::UsesClause => row = Some(node),
                Kid::Node(node) => {
                    if arrow.is_some() {
                        return_type = Some(node);
                    } else {
                        params.push(self.meter, node)?;
                    }
                }
            }
        }
        let mut parts = Buffer::new();
        if let Some(keyword) = keyword {
            parts.push(self.meter, self.token(keyword)?)?;
        }
        self.later(move |this| {
            parts.push(this.meter, this.take_doc()?)?;
            if let Some(arrow) = arrow {
                parts.push(this.meter, this.arena.text(" ")?)?;
                parts.push(this.meter, this.token(arrow)?)?;
                parts.push(this.meter, this.arena.text(" ")?)?;
            }
            this.later(move |this| {
                if return_type.is_some() {
                    parts.push(this.meter, this.take_doc()?)?;
                }
                if let Some(row) = row {
                    parts.push(this.meter, this.arena.text(" ")?)?;
                    parts.push(this.meter, this.uses_clause(row)?)?;
                }
                this.complete_parts(parts)?;
                Ok(())
            })?;
            if let Some(return_type) = return_type {
                this.emit(return_type, Emit::Type)?;
            };
            Ok(())
        })?;
        self.emit_list(Delimiters::parens(open, close), params, Emit::Type, true)?;
        Ok(())
    }
}
