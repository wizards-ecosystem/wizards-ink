use super::walk::*;
use super::*;

impl<'a> Builder<'a> {
    pub(super) fn emit_if(&mut self, node: NodeId, statement: bool, group: bool) {
        let statement = statement
            || !self
                .kids(node)
                .iter()
                .any(|kid| matches!(kid, Kid::Tok(index) if self.kind(*index) == T::Else));
        self.flat(node, Flat::If { statement, group });
    }

    pub(super) fn emit_stmt(&mut self, node: NodeId, tail: bool) {
        match self.tree.kind(node) {
            K::LetStmt => self.flat(node, Flat::Let(false)),
            K::AssignStmt => self.flat(node, Flat::Assign(false)),
            K::ForStmt | K::WhileStmt | K::LoopStmt => self.emit_loop(node),
            K::ReturnStmt | K::BreakStmt | K::ContinueStmt => self.flat(node, Flat::KeywordStmt),
            K::AssertStmt => self.flat(node, Flat::Assert),
            K::ExprStmt => match self.kids(node).into_iter().next() {
                Some(Kid::Node(inner)) => self.emit(inner, Emit::Expr(!tail)),
                _ => {
                    let doc = self.verbatim(node);
                    self.complete(doc);
                }
            },
            _ => {
                let doc = self.verbatim(node);
                self.complete(doc);
            }
        }
    }

    pub(super) fn emit_loop(&mut self, node: NodeId) {
        let kids = self.kids(node);
        let last_block = kids
            .iter()
            .rposition(|kid| matches!(kid, Kid::Node(node) if self.tree.kind(*node) == K::Block));
        self.loop_next(LoopState {
            kids: kids.into_iter().enumerate(),
            last_block,
            parts: Vec::new(),
            body: None,
            flush_next: false,
        });
    }

    pub(super) fn loop_next(&mut self, mut state: LoopState) {
        while let Some((index, kid)) = state.kids.next() {
            match kid {
                Kid::Tok(token) => {
                    if matches!(self.kind(token), T::In | T::Inout | T::Amp) {
                        state.parts.push(self.arena.text(" "));
                        state.flush_next = self.kind(token) == T::Amp;
                    }
                    state.parts.push(self.tok(token));
                }
                Kid::Node(child) => {
                    if Some(index) == state.last_block {
                        state.body = Some(child);
                        continue;
                    }
                    if !state.flush_next {
                        state.parts.push(self.arena.text(" "));
                    }
                    state.flush_next = false;
                    self.later(move |this| {
                        state.parts.push(this.take_doc());
                        this.loop_next(state);
                    });
                    self.emit(
                        child,
                        if is_pattern(self.tree.kind(child)) {
                            Emit::Pattern
                        } else {
                            Emit::Expr(false)
                        },
                    );
                    return;
                }
            }
        }
        if let Some(body) = state.body {
            state.parts.push(self.arena.text(" "));
            self.later(move |this| {
                state.parts.push(this.take_doc());
                this.complete_parts(state.parts);
            });
            self.emit(body, Emit::Block(false, false, true));
        } else {
            self.complete_parts(state.parts);
        }
    }

    pub(super) fn emit_match(&mut self, node: NodeId) {
        self.match_next(self.kids(node).into_iter(), Vec::new(), Vec::new(), None);
    }

    pub(super) fn match_next(
        &mut self,
        mut kids: std::vec::IntoIter<Kid>,
        mut head: Vec<DocId>,
        mut arms: Vec<NodeId>,
        mut close: Option<usize>,
    ) {
        while let Some(kid) = kids.next() {
            match kid {
                Kid::Tok(index) => match self.kind(index) {
                    T::LBrace => {
                        head.push(self.arena.text(" "));
                        head.push(self.tok(index));
                    }
                    T::RBrace => close = Some(index),
                    T::Comma => {}
                    _ => head.push(self.tok(index)),
                },
                Kid::Node(node) if self.tree.kind(node) == K::MatchArm => arms.push(node),
                Kid::Node(child) => {
                    head.push(self.arena.text(" "));
                    self.later(move |this| {
                        head.push(this.take_doc());
                        this.match_next(kids, head, arms, close);
                    });
                    self.emit(child, Emit::Expr(false));
                    return;
                }
            }
        }
        let head = self.arena.concat(head);
        if self.in_hole {
            self.hole_arms_next(arms.into_iter().enumerate(), vec![head], close);
        } else {
            let last = arms.len().saturating_sub(1);
            self.sequence_next(SequenceState {
                elements: arms.into_iter().enumerate(),
                emit: Emit::MatchArm,
                last,
                tail: false,
                pieces: Vec::new(),
                previous: None,
                blank_between: false,
                finish: SequenceFinish::Braced {
                    open: head,
                    close,
                    inline: false,
                    group: false,
                },
            });
        }
    }

    pub(super) fn hole_arms_next(
        &mut self,
        mut arms: std::iter::Enumerate<std::vec::IntoIter<NodeId>>,
        mut parts: Vec<DocId>,
        close: Option<usize>,
    ) {
        if let Some((index, arm)) = arms.next() {
            if index > 0 {
                parts.push(self.arena.text(","));
            }
            parts.push(self.arena.text(" "));
            self.later(move |this| {
                parts.push(this.take_doc());
                this.hole_arms_next(arms, parts, close);
            });
            self.emit(arm, Emit::MatchArm);
            return;
        }
        parts.push(self.arena.text(" "));
        parts.push(
            close
                .map(|index| self.tok(index))
                .unwrap_or_else(|| self.arena.text("}")),
        );
        self.complete_parts(parts);
    }

    pub(super) fn emit_match_arm(&mut self, node: NodeId) {
        self.match_arm_next(self.kids(node).into_iter(), Vec::new(), None, false);
    }

    pub(super) fn match_arm_next(
        &mut self,
        mut kids: std::vec::IntoIter<Kid>,
        mut head: Vec<DocId>,
        mut body: Option<NodeId>,
        mut arrow: bool,
    ) {
        while let Some(kid) = kids.next() {
            match kid {
                Kid::Tok(index) => {
                    head.push(self.arena.text(" "));
                    head.push(self.tok(index));
                    arrow = true;
                }
                Kid::Node(node) if arrow => body = Some(node),
                Kid::Node(child) => {
                    self.later(move |this| {
                        head.push(this.take_doc());
                        this.match_arm_next(kids, head, body, arrow);
                    });
                    self.emit(
                        child,
                        if self.tree.kind(child) == K::MatchGuard {
                            Emit::MatchGuard
                        } else {
                            Emit::Pattern
                        },
                    );
                    return;
                }
            }
        }
        let head = self.arena.concat(head);
        let Some(body) = body else {
            self.complete(head);
            return;
        };
        let braced = matches!(self.tree.kind(body), K::Block | K::MatchExpr);
        let space = braced.then(|| self.arena.text(" "));
        self.later(move |this| {
            let value = this.take_doc();
            if let Some(space) = space {
                this.complete_parts(vec![head, space, value]);
            } else {
                let line = this.arena.line();
                let tail = this.arena.concat(vec![line, value]);
                let tail = this.arena.indent(tail);
                let doc = this.arena.concat(vec![head, tail]);
                let doc = this.arena.group(doc);
                this.complete(doc);
            }
        });
        self.emit(body, Emit::Expr(false));
    }
}
