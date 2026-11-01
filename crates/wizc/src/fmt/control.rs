use super::walk::*;
use super::*;

impl Builder<'_> {
    pub(super) fn emit_if(&mut self, node: NodeId, statement: bool, group: bool) -> FResult<()> {
        let statement = statement
            || self
                .kids(node)?
                .find_map(self.meter, |kid| {
                    matches!(kid, Kid::Token(index) if self.kind(*index) == T::Else).then_some(())
                })?
                .is_none();
        self.flat(node, Flat::If { statement, group })?;
        Ok(())
    }

    pub(super) fn emit_statement(&mut self, node: NodeId, tail: bool) -> FResult<()> {
        match self.tree.kind(node) {
            K::LetStmt => self.flat(node, Flat::Let(false))?,
            K::AssignStmt => self.flat(node, Flat::Assign(false))?,
            K::ForStmt | K::WhileStmt | K::LoopStmt => self.emit_loop(node)?,
            K::ReturnStmt | K::BreakStmt | K::ContinueStmt => self.flat(node, Flat::KeywordStmt)?,
            K::AssertStmt => self.flat(node, Flat::Assert)?,
            K::ExprStmt => match self.kids(node)?.into_iter().next() {
                Some(Kid::Node(inner)) => self.emit(inner, Emit::Expr(!tail))?,
                _ => {
                    let doc = self.verbatim(node)?;
                    self.complete(doc)?;
                }
            },
            _ => {
                let doc = self.verbatim(node)?;
                self.complete(doc)?;
            }
        };
        Ok(())
    }

    pub(super) fn emit_loop(&mut self, node: NodeId) -> FResult<()> {
        let kids = self.kids(node)?;
        let mut last_block = None;
        for (index, kid) in kids.iter().enumerate().rev() {
            self.meter.work(1)?;
            if matches!(kid, Kid::Node(node) if self.tree.kind(*node) == K::Block) {
                last_block = Some(index);
                break;
            }
        }
        self.meter.nodes(1)?;
        self.loop_next(LoopState {
            kids: kids.into_iter().enumerate(),
            last_block,
            parts: Buffer::new(),
            body: None,
            flush_next: false,
        })?;
        Ok(())
    }

    pub(super) fn loop_next(&mut self, mut state: LoopState) -> FResult<()> {
        while state.kids.len() != 0 {
            self.meter.work(1)?;
            let (index, kid) = state.kids.next().expect("a formatter work item");
            match kid {
                Kid::Token(token) => {
                    if matches!(self.kind(token), T::In | T::Inout | T::Amp) {
                        state.parts.push(self.meter, self.arena.text(" ")?)?;
                        state.flush_next = self.kind(token) == T::Amp;
                    }
                    state.parts.push(self.meter, self.token(token)?)?;
                }
                Kid::Node(child) => {
                    if Some(index) == state.last_block {
                        state.body = Some(child);
                        continue;
                    }
                    if !state.flush_next {
                        state.parts.push(self.meter, self.arena.text(" ")?)?;
                    }
                    state.flush_next = false;
                    self.later(move |this| {
                        state.parts.push(this.meter, this.take_doc()?)?;
                        this.loop_next(state)?;
                        Ok(())
                    })?;
                    self.emit(
                        child,
                        if is_pattern(self.tree.kind(child)) {
                            Emit::Pattern
                        } else {
                            Emit::Expr(false)
                        },
                    )?;
                    return Ok(());
                }
            }
        }
        if let Some(body) = state.body {
            state.parts.push(self.meter, self.arena.text(" ")?)?;
            self.later(move |this| {
                state.parts.push(this.meter, this.take_doc()?)?;
                this.complete_parts(state.parts)?;
                Ok(())
            })?;
            self.emit(body, Emit::Block(false, false, Grouping::Grouped))?;
        } else {
            self.complete_parts(state.parts)?;
        };
        Ok(())
    }

    pub(super) fn emit_match(&mut self, node: NodeId) -> FResult<()> {
        self.match_next(
            self.kids(node)?.into_iter(),
            Buffer::new(),
            Buffer::new(),
            None,
        )?;
        Ok(())
    }

    pub(super) fn match_next(
        &mut self,
        mut kids: std::vec::IntoIter<Kid>,
        mut head: Buffer<DocId>,
        mut arms: Buffer<NodeId>,
        mut close: Option<usize>,
    ) -> FResult<()> {
        while kids.len() != 0 {
            self.meter.work(1)?;
            let kid = kids.next().expect("a formatter work item");
            match kid {
                Kid::Token(index) => match self.kind(index) {
                    T::LBrace => {
                        head.push(self.meter, self.arena.text(" ")?)?;
                        head.push(self.meter, self.token(index)?)?;
                    }
                    T::RBrace => close = Some(index),
                    T::Comma => {}
                    _ => head.push(self.meter, self.token(index)?)?,
                },
                Kid::Node(node) if self.tree.kind(node) == K::MatchArm => {
                    arms.push(self.meter, node)?
                }
                Kid::Node(child) => {
                    head.push(self.meter, self.arena.text(" ")?)?;
                    self.later(move |this| {
                        head.push(this.meter, this.take_doc()?)?;
                        this.match_next(kids, head, arms, close)?;
                        Ok(())
                    })?;
                    self.emit(child, Emit::Expr(false))?;
                    return Ok(());
                }
            }
        }
        let head = self.arena.concat(head)?;
        if self.in_hole {
            self.hole_arms_next(
                arms.into_iter().enumerate(),
                Buffer::from_iter(self.meter, [head])?,
                close,
            )?;
        } else {
            let last = arms.len().saturating_sub(1);
            self.meter.nodes(1)?;
            self.sequence_next(SequenceState {
                elements: arms.into_iter().enumerate(),
                emit: Emit::MatchArm,
                last,
                tail: false,
                pieces: Buffer::new(),
                previous: None,
                blank_between: false,
                finish: SequenceFinish::Braced {
                    open: head,
                    close,
                    inline: false,
                    group: Grouping::Ungrouped,
                },
            })?;
        };
        Ok(())
    }

    pub(super) fn hole_arms_next(
        &mut self,
        mut arms: std::iter::Enumerate<std::vec::IntoIter<NodeId>>,
        mut parts: Buffer<DocId>,
        close: Option<usize>,
    ) -> FResult<()> {
        self.meter.work(1)?;
        if let Some((index, arm)) = arms.next() {
            if index > 0 {
                parts.push(self.meter, self.arena.text(",")?)?;
            }
            parts.push(self.meter, self.arena.text(" ")?)?;
            self.later(move |this| {
                parts.push(this.meter, this.take_doc()?)?;
                this.hole_arms_next(arms, parts, close)?;
                Ok(())
            })?;
            self.emit(arm, Emit::MatchArm)?;
            return Ok(());
        }
        parts.push(self.meter, self.arena.text(" ")?)?;
        parts.push(self.meter, self.token_or(close, Some("}"))?)?;
        self.complete_parts(parts)?;
        Ok(())
    }

    pub(super) fn emit_match_arm(&mut self, node: NodeId) -> FResult<()> {
        self.match_arm_next(self.kids(node)?.into_iter(), Buffer::new(), None, false)?;
        Ok(())
    }

    pub(super) fn match_arm_next(
        &mut self,
        mut kids: std::vec::IntoIter<Kid>,
        mut head: Buffer<DocId>,
        mut body: Option<NodeId>,
        mut arrow: bool,
    ) -> FResult<()> {
        while kids.len() != 0 {
            self.meter.work(1)?;
            let kid = kids.next().expect("a formatter work item");
            match kid {
                Kid::Token(index) => {
                    head.push(self.meter, self.arena.text(" ")?)?;
                    head.push(self.meter, self.token(index)?)?;
                    arrow = true;
                }
                Kid::Node(node) if arrow => body = Some(node),
                Kid::Node(child) => {
                    self.later(move |this| {
                        head.push(this.meter, this.take_doc()?)?;
                        this.match_arm_next(kids, head, body, arrow)?;
                        Ok(())
                    })?;
                    self.emit(
                        child,
                        if self.tree.kind(child) == K::MatchGuard {
                            Emit::MatchGuard
                        } else {
                            Emit::Pattern
                        },
                    )?;
                    return Ok(());
                }
            }
        }
        let head = self.arena.concat(head)?;
        let Some(body) = body else {
            self.complete(head)?;
            return Ok(());
        };
        let braced = matches!(self.tree.kind(body), K::Block | K::MatchExpr);
        let space = if braced {
            Some(self.arena.text(" ")?)
        } else {
            None
        };
        self.later(move |this| {
            let value = this.take_doc()?;
            if let Some(space) = space {
                this.complete_parts(Buffer::from_iter(this.meter, [head, space, value])?)?;
            } else {
                let line = this.arena.line()?;
                let tail = this
                    .arena
                    .concat(Buffer::from_iter(this.meter, [line, value])?)?;
                let tail = this.arena.indent(tail)?;
                let doc = this
                    .arena
                    .concat(Buffer::from_iter(this.meter, [head, tail])?)?;
                let doc = this.arena.group(doc)?;
                this.complete(doc)?;
            };
            Ok(())
        })?;
        self.emit(body, Emit::Expr(false))?;
        Ok(())
    }
}
