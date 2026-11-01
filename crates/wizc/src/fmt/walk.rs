use super::*;

pub(super) type Continuation<'builder> =
    Box<dyn FnOnce(&mut Builder<'builder>) -> FResult<()> + 'builder>;

pub(super) enum Built {
    Doc(DocId),
    Pieces(Buffer<Piece>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Grouping {
    Grouped,
    Ungrouped,
}

#[derive(Clone, Copy)]
pub(super) enum Emit {
    Expr(bool),
    Type,
    Pattern,
    Block(bool, bool, Grouping),
    Stmt(bool),
    Param,
    Arg,
    MapEntry,
    MatchArm,
    MatchGuard,
    StringHole,
    GenericParam,
    Item,
    Field,
    Variant,
    /// One payload entry of a variant: a type, or a labeled field.
    Payload,
    Requirement,
}

#[derive(Clone, Copy)]
pub(super) enum Flat {
    Flush(Emit),
    Spaced(Emit),
    Labeled(Emit),
    OrPattern,
    KeywordStmt,
    Assert,
    Guard,
    Let(bool),
    Assign(bool),
    Param { equal: bool, colon: bool },
    Closure,
    If { statement: bool, group: bool },
    Hole,
}

pub(super) struct ListState {
    pub(super) delimiters: Delimiters,
    pub(super) elements: std::iter::Enumerate<std::vec::IntoIter<NodeId>>,
    pub(super) emit: Emit,
    pub(super) last: usize,
    pub(super) open: DocId,
    pub(super) parts: Buffer<DocId>,
    pub(super) ended_line: bool,
    pub(super) group: bool,
}

pub(super) struct SequenceState {
    pub(super) elements: std::iter::Enumerate<std::vec::IntoIter<NodeId>>,
    pub(super) emit: Emit,
    pub(super) last: usize,
    pub(super) tail: bool,
    pub(super) pieces: Buffer<Piece>,
    pub(super) previous: Option<K>,
    pub(super) blank_between: bool,
    pub(super) finish: SequenceFinish,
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

pub(super) struct ChainState {
    pub(super) base: DocId,
    pub(super) spine: std::iter::Enumerate<std::vec::IntoIter<NodeId>>,
    pub(super) last: usize,
    pub(super) links: Buffer<(bool, DocId)>,
}

pub(super) struct LinkState {
    pub(super) chain: ChainState,
    pub(super) index: usize,
    pub(super) kids: std::vec::IntoIter<Kid>,
    pub(super) parts: Buffer<DocId>,
    pub(super) pending_dot: Option<(DocId, DocId)>,
    pub(super) dot: bool,
}

pub(super) struct LoopState {
    pub(super) kids: std::iter::Enumerate<std::vec::IntoIter<Kid>>,
    pub(super) last_block: Option<usize>,
    pub(super) parts: Buffer<DocId>,
    pub(super) body: Option<NodeId>,
    pub(super) flush_next: bool,
}

impl<'meter> Builder<'meter> {
    pub(super) fn walk(&mut self, node: NodeId, emit: Emit) -> FResult<DocId> {
        Ok({
            #[cfg(feature = "stack-profile")]
            crate::stack_profile::sample("fmt.walk");
            let boundary = self.pending.len();
            let results = self.completed.len();
            self.emit(node, emit)?;
            self.drive(boundary)?;
            debug_assert_eq!(self.completed.len(), results + 1);
            self.take_doc()?
        })
    }

    pub(super) fn walk_list(
        &mut self,
        delimiters: Delimiters,
        elements: &[NodeId],
        emit: Emit,
        group: bool,
    ) -> FResult<DocId> {
        Ok({
            let boundary = self.pending.len();
            let results = self.completed.len();
            let elements = Buffer::from_iter(self.meter, elements.iter().copied())?;
            self.later(move |this| this.emit_list(delimiters, elements, emit, group))?;
            self.drive(boundary)?;
            debug_assert_eq!(self.completed.len(), results + 1);
            self.take_doc()?
        })
    }

    pub(super) fn walk_sequence(
        &mut self,
        elements: &[NodeId],
        emit: Emit,
        blank_between: bool,
        tail: bool,
    ) -> FResult<Buffer<Piece>> {
        Ok({
            let boundary = self.pending.len();
            let results = self.completed.len();
            let last = elements.len().saturating_sub(1);
            let elements = Buffer::from_iter(self.meter, elements.iter().copied())?;
            self.later(move |this| {
                this.meter.nodes(1)?;
                this.sequence_next(SequenceState {
                    elements: elements.into_iter().enumerate(),
                    emit,
                    last,
                    tail,
                    pieces: Buffer::new(),
                    previous: None,
                    blank_between,
                    finish: SequenceFinish::Pieces,
                })?;
                Ok(())
            })?;
            self.drive(boundary)?;
            debug_assert_eq!(self.completed.len(), results + 1);
            self.meter.work(1)?;
            match self.completed.pop() {
                Some(Built::Pieces(pieces)) => pieces,
                _ => unreachable!("a completed formatter sequence"),
            }
        })
    }

    pub(super) fn walk_braced(
        &mut self,
        open: DocId,
        close: Option<usize>,
        elements: &[NodeId],
        emit: Emit,
        blank_between: bool,
    ) -> FResult<DocId> {
        Ok({
            let boundary = self.pending.len();
            let results = self.completed.len();
            let last = elements.len().saturating_sub(1);
            let elements = Buffer::from_iter(self.meter, elements.iter().copied())?;
            self.later(move |this| {
                this.meter.nodes(1)?;
                this.sequence_next(SequenceState {
                    elements: elements.into_iter().enumerate(),
                    emit,
                    last,
                    tail: false,
                    pieces: Buffer::new(),
                    previous: None,
                    blank_between,
                    finish: SequenceFinish::Braced {
                        open,
                        close,
                        inline: false,
                        group: Grouping::Ungrouped,
                    },
                })?;
                Ok(())
            })?;
            self.drive(boundary)?;
            debug_assert_eq!(self.completed.len(), results + 1);
            self.take_doc()?
        })
    }

    pub(super) fn drive(&mut self, boundary: usize) -> FResult<()> {
        while self.pending.len() > boundary {
            self.meter.work(1)?;
            let next = self.pending.pop().expect("a formatter continuation");
            next(self)?;
        }
        Ok(())
    }

    pub(super) fn later(
        &mut self,
        next: impl FnOnce(&mut Self) -> FResult<()> + 'meter,
    ) -> FResult<()> {
        self.meter.nodes(1)?;
        let required = self
            .pending
            .len()
            .checked_add(1)
            .ok_or_else(|| self.meter.overflow_error())?;
        self.pending.reserve(self.meter, required)?;
        let next = crate::compiler_control::allocation::prepare_box(self.meter)?.write(next);
        self.pending.push(self.meter, next)?;
        Ok(())
    }

    pub(super) fn emit(&mut self, node: NodeId, emit: Emit) -> FResult<()> {
        self.later(move |this| this.dispatch(node, emit))?;
        Ok(())
    }

    pub(super) fn complete(&mut self, doc: DocId) -> FResult<()> {
        self.meter.nodes(1)?;
        self.completed.push(self.meter, Built::Doc(doc))?;
        Ok(())
    }

    pub(super) fn take_doc(&mut self) -> FResult<DocId> {
        self.meter.work(1)?;
        Ok(match self.completed.pop() {
            Some(Built::Doc(doc)) => doc,
            _ => unreachable!("a completed child document"),
        })
    }

    pub(super) fn complete_parts(&mut self, parts: Buffer<DocId>) -> FResult<()> {
        let doc = self.arena.concat(parts)?;
        self.complete(doc)?;
        Ok(())
    }

    pub(super) fn dispatch(&mut self, node: NodeId, emit: Emit) -> FResult<()> {
        self.meter.work(1)?;
        match emit {
            Emit::Expr(statement) => self.emit_expr(node, statement)?,
            Emit::Type => self.emit_type(node)?,
            Emit::Pattern => self.emit_pattern(node)?,
            Emit::Block(inline, tail, group) => self.emit_block(node, inline, tail, group)?,
            Emit::Stmt(tail) => self.emit_statement(node, tail)?,
            Emit::Param => self.flat(
                node,
                Flat::Param {
                    equal: false,
                    colon: false,
                },
            )?,
            Emit::Arg => self.flat(node, Flat::Labeled(Emit::Expr(false)))?,
            Emit::MapEntry => self.flat(node, Flat::Spaced(Emit::Expr(false)))?,
            Emit::MatchArm => self.emit_match_arm(node)?,
            Emit::MatchGuard => self.flat(node, Flat::Guard)?,
            Emit::StringHole => self.flat(node, Flat::Hole)?,
            Emit::GenericParam => {
                let doc = self.generic_param(node)?;
                self.complete(doc)?;
            }
            Emit::Item => {
                let doc = self.item(node, false)?;
                self.complete(doc)?;
            }
            Emit::Field => {
                let doc = self.field_def(node, false)?;
                self.complete(doc)?;
            }
            Emit::Variant => {
                let doc = self.variant_def(node, false)?;
                self.complete(doc)?;
            }
            Emit::Payload if self.tree.kind(node) == K::FieldDef => {
                let doc = self.field_def(node, false)?;
                self.complete(doc)?;
            }
            Emit::Payload => self.emit_type(node)?,
            Emit::Requirement => {
                let doc = self.fn_item(node)?;
                self.complete(doc)?;
            }
        };
        Ok(())
    }

    pub(super) fn flat(&mut self, node: NodeId, style: Flat) -> FResult<()> {
        self.flat_next(self.kids(node)?.into_iter(), Buffer::new(), style)?;
        Ok(())
    }

    pub(super) fn flat_next(
        &mut self,
        mut kids: std::vec::IntoIter<Kid>,
        mut parts: Buffer<DocId>,
        mut style: Flat,
    ) -> FResult<()> {
        while kids.len() != 0 {
            self.meter.work(1)?;
            let kid = kids.next().expect("a formatter work item");
            match kid {
                Kid::Token(index) => {
                    let kind = self.kind(index);
                    let (before, after, skip) = match &mut style {
                        Flat::Spaced(_) => (false, true, false),
                        Flat::Labeled(_) => (false, kind == T::Colon, false),
                        Flat::OrPattern => (true, true, false),
                        Flat::Guard => (true, false, false),
                        Flat::Assert => (false, false, kind == T::Comma),
                        Flat::Let(equal) => {
                            *equal |= kind == T::Eq;
                            (
                                kind == T::Eq,
                                matches!(kind, T::Let | T::Var | T::Colon),
                                false,
                            )
                        }
                        Flat::Assign(equal) => {
                            *equal = true;
                            (true, false, false)
                        }
                        Flat::Param { equal, colon } => {
                            *equal |= kind == T::Eq;
                            *colon |= kind == T::Colon;
                            (
                                kind == T::Eq,
                                matches!(kind, T::Colon | T::Inout | T::Ident | T::Eq),
                                false,
                            )
                        }
                        Flat::Closure => (kind == T::Arrow, kind == T::Arrow, false),
                        Flat::If { .. } => {
                            (kind == T::Else, matches!(kind, T::If | T::Else), false)
                        }
                        _ => (false, false, false),
                    };
                    if before {
                        parts.push(self.meter, self.arena.text(" ")?)?;
                    }
                    parts.push(
                        self.meter,
                        if skip {
                            self.skip(index)?
                        } else {
                            self.token(index)?
                        },
                    )?;
                    if skip {
                        parts.push(self.meter, self.arena.text(",")?)?;
                    }
                    if after {
                        parts.push(self.meter, self.arena.text(" ")?)?;
                    }
                }
                Kid::Node(child) => {
                    let kind = self.tree.kind(child);
                    let mut after_space = false;
                    let mut assigned = false;
                    let mut hole = None;
                    let mode = match style {
                        Flat::Flush(emit) | Flat::Spaced(emit) | Flat::Labeled(emit) => emit,
                        Flat::OrPattern => Emit::Pattern,
                        Flat::KeywordStmt | Flat::Assert | Flat::Guard => {
                            parts.push(self.meter, self.arena.text(" ")?)?;
                            Emit::Expr(false)
                        }
                        Flat::Let(equal) => {
                            if equal {
                                assigned = true;
                                Emit::Expr(false)
                            } else if is_type(kind) {
                                Emit::Type
                            } else {
                                Emit::Pattern
                            }
                        }
                        Flat::Assign(equal) => {
                            assigned = equal;
                            Emit::Expr(false)
                        }
                        Flat::Param { equal, colon } => {
                            if equal {
                                Emit::Expr(false)
                            } else if colon {
                                Emit::Type
                            } else {
                                Emit::Pattern
                            }
                        }
                        Flat::Closure => match kind {
                            K::ParamList => {
                                self.later(move |this| {
                                    parts.push(this.meter, this.take_doc()?)?;
                                    this.flat_next(kids, parts, style)?;
                                    Ok(())
                                })?;
                                self.emit_delimited(child, Emit::Param, false, true)?;
                                return Ok(());
                            }
                            K::Block => {
                                parts.push(self.meter, self.arena.text(" ")?)?;
                                Emit::Block(true, true, Grouping::Grouped)
                            }
                            _ => Emit::Type,
                        },
                        Flat::If { statement, .. } => match kind {
                            K::Block => Emit::Block(!statement, !statement, Grouping::Ungrouped),
                            K::IfExpr => {
                                self.later(move |this| {
                                    parts.push(this.meter, this.take_doc()?)?;
                                    this.flat_next(kids, parts, style)?;
                                    Ok(())
                                })?;
                                self.later(move |this| this.emit_if(child, statement, false))?;
                                return Ok(());
                            }
                            _ => {
                                after_space = true;
                                Emit::Expr(false)
                            }
                        },
                        Flat::Hole => {
                            let needs_lines = self.hole_needs_lines(child)?;
                            let outer = std::mem::replace(&mut self.in_hole, true);
                            hole = Some((outer, needs_lines));
                            Emit::Expr(false)
                        }
                    };
                    self.later(move |this| {
                        let mut doc = this.take_doc()?;
                        if assigned {
                            if this.breaks_itself(child)? {
                                let space = this.arena.text(" ")?;
                                doc = this
                                    .arena
                                    .concat(Buffer::from_iter(this.meter, [space, doc])?)?;
                            } else {
                                let line = this.arena.line()?;
                                let inner = this
                                    .arena
                                    .concat(Buffer::from_iter(this.meter, [line, doc])?)?;
                                let inner = this.arena.indent(inner)?;
                                doc = this.arena.group(inner)?;
                            }
                        }
                        if let Some((outer, needs_lines)) = hole {
                            this.in_hole = outer;
                            if !needs_lines {
                                let rendered = this.arena.render(doc, FLAT_WIDTH)?;
                                let flat =
                                    flatten(this.meter, scan::trim_end(this.meter, &rendered)?)?;
                                doc = this.arena.text(flat)?;
                            }
                        }
                        parts.push(this.meter, doc)?;
                        if after_space {
                            parts.push(this.meter, this.arena.text(" ")?)?;
                        }
                        this.flat_next(kids, parts, style)?;
                        Ok(())
                    })?;
                    self.emit(child, mode)?;
                    return Ok(());
                }
            }
        }
        let mut doc = self.arena.concat(parts)?;
        if matches!(style, Flat::If { group: true, .. }) {
            doc = self.arena.group(doc)?;
        }
        self.complete(doc)?;
        Ok(())
    }
}
