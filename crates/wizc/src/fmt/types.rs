use super::walk::*;
use super::*;

impl<'a> Builder<'a> {
    pub(super) fn emit_pattern(&mut self, node: NodeId) {
        match self.tree.kind(node) {
            K::PathPat => self.emit_path(node, Emit::Pattern),
            K::TuplePat => self.emit_delimited(node, Emit::Pattern, true, true),
            K::LiteralPat | K::RangePat | K::RestPat => {
                self.flat(node, Flat::Flush(Emit::Expr(false)))
            }
            K::OrPat => self.flat(node, Flat::OrPattern),
            K::PatArg => self.flat(node, Flat::Labeled(Emit::Pattern)),
            _ => {
                let doc = self.verbatim(node);
                self.complete(doc);
            }
        }
    }

    pub(super) fn emit_type(&mut self, node: NodeId) {
        match self.tree.kind(node) {
            K::PathType => {
                if let Some(inner) = option_path_inner(self.tree, self.lexed, self.source, node)
                    && !self.optional_needs_explicit_form(inner)
                    && !self.type_path_has_comments(node)
                {
                    let head = self
                        .kids(node)
                        .into_iter()
                        .find_map(|kid| match kid {
                            Kid::Tok(index) => Some(index),
                            Kid::Node(_) => None,
                        })
                        .expect("Option path has a name");
                    let args = self
                        .tree
                        .node_of(node, K::TypeArgList)
                        .expect("Option path has type arguments");
                    let (open, close, _) = self.split_delimited(args);
                    let leading = self.skip(head);
                    let before = self.skip(open.expect("type arguments have `<`"));
                    self.later(move |this| {
                        let inner = this.take_doc();
                        let before_question = this.skip(close.expect("type arguments have `>`"));
                        let question = this.arena.text("?");
                        this.complete_parts(vec![
                            leading,
                            before,
                            inner,
                            before_question,
                            question,
                        ]);
                    });
                    self.emit(inner, Emit::Type);
                } else {
                    self.emit_path(node, Emit::Type);
                }
            }
            K::TupleType => self.emit_delimited(node, Emit::Type, false, true),
            K::FnType => self.emit_fn_type(node),
            K::OptionalType => {
                let Some(inner) = self
                    .tree
                    .child_nodes(node)
                    .find(|child| is_type(self.tree.kind(*child)))
                else {
                    let doc = self.verbatim(node);
                    self.complete(doc);
                    return;
                };
                let Some(question) = self.kids(node).into_iter().find_map(|kid| match kid {
                    Kid::Tok(index) if self.kind(index) == T::Question => Some(index),
                    _ => None,
                }) else {
                    let doc = self.verbatim(node);
                    self.complete(doc);
                    return;
                };
                let explicit = self.optional_needs_explicit_form(inner);
                let open = explicit.then(|| self.arena.text("Option<"));
                self.later(move |this| {
                    let inner = this.take_doc();
                    if let Some(open) = open {
                        let before_close = this.skip(question);
                        let close = this.arena.text(">");
                        this.complete_parts(vec![open, inner, before_close, close]);
                    } else {
                        let question = this.tok(question);
                        this.complete_parts(vec![inner, question]);
                    }
                });
                self.emit(inner, Emit::Type);
            }
            _ => {
                let doc = self.verbatim(node);
                self.complete(doc);
            }
        }
    }

    pub(super) fn emit_path(&mut self, node: NodeId, emit: Emit) {
        let mut parts = Vec::new();
        let mut args = None;
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => parts.push(self.tok(index)),
                Kid::Node(node) => args = Some(node),
            }
        }
        let head = self.arena.concat(parts);
        let Some(args) = args else {
            self.complete(head);
            return;
        };
        self.later(move |this| {
            let list = this.take_doc();
            this.complete_parts(vec![head, list]);
        });
        self.emit_delimited(args, emit, false, true);
    }

    pub(super) fn emit_fn_type(&mut self, node: NodeId) {
        let mut open = None;
        let mut close = None;
        let mut arrow = None;
        let mut keyword = None;
        let mut params = Vec::new();
        let mut ret = None;
        let mut row = None;
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => match self.kind(index) {
                    T::Fn => keyword = Some(index),
                    T::LParen => open = Some(index),
                    T::RParen => close = Some(index),
                    T::Arrow => arrow = Some(index),
                    _ => {}
                },
                Kid::Node(node) if self.tree.kind(node) == K::UsesClause => row = Some(node),
                Kid::Node(node) => {
                    if arrow.is_some() {
                        ret = Some(node);
                    } else {
                        params.push(node);
                    }
                }
            }
        }
        let mut parts = Vec::new();
        if let Some(keyword) = keyword {
            parts.push(self.tok(keyword));
        }
        self.later(move |this| {
            parts.push(this.take_doc());
            if let Some(arrow) = arrow {
                parts.push(this.arena.text(" "));
                parts.push(this.tok(arrow));
                parts.push(this.arena.text(" "));
            }
            this.later(move |this| {
                if ret.is_some() {
                    parts.push(this.take_doc());
                }
                if let Some(row) = row {
                    parts.push(this.arena.text(" "));
                    parts.push(this.uses_clause(row));
                }
                this.complete_parts(parts);
            });
            if let Some(ret) = ret {
                this.emit(ret, Emit::Type);
            }
        });
        self.emit_list(Delims::parens(open, close), params, Emit::Type, true);
    }
}
