use crate::db::phase::scan;
use crate::syntax::kind::NodeKind as K;
use crate::syntax::token::TokenKind as T;
use crate::syntax::tree::{Child, NodeId};

use super::buffer::Buffer;
use super::doc::DocId;
use super::sequence::Piece;
use super::text::flatten;
use super::{Builder, FLAT_WIDTH, FResult, Kid, is_type};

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
    Expr,
    StatementExpr,
    Type,
    Pattern,
    Block {
        /// Permits `{ expr }` on one line for a single expression statement that fits.
        inline: bool,
        /// Makes the final expression the block's value, so an `if` there is an expression.
        tail: bool,
        group: Grouping,
    },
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
    If { statement: bool, group: Grouping },
    Hole,
}

impl Flat {
    fn token_spacing(&mut self, kind: T) -> TokenSpacing {
        let (before, after) = match self {
            Self::Spaced(_) => (false, true),
            Self::Labeled(_) => (false, kind == T::Colon),
            Self::OrPattern => (true, true),
            Self::Guard => (true, false),
            Self::Let(equal) => {
                *equal |= kind == T::Eq;
                (kind == T::Eq, matches!(kind, T::Let | T::Var | T::Colon))
            }
            Self::Assign(equal) => {
                *equal = true;
                (true, false)
            }
            Self::Param { equal, colon } => {
                *equal |= kind == T::Eq;
                *colon |= kind == T::Colon;
                (
                    kind == T::Eq,
                    matches!(kind, T::Colon | T::Inout | T::Ident | T::Eq),
                )
            }
            Self::Closure => (kind == T::Arrow, kind == T::Arrow),
            Self::If { .. } => (kind == T::Else, matches!(kind, T::If | T::Else)),
            Self::Flush(_) | Self::KeywordStmt | Self::Assert | Self::Hole => (false, false),
        };
        TokenSpacing {
            before,
            after,
            skip: matches!(self, Self::Assert) && kind == T::Comma,
        }
    }
}

struct TokenSpacing {
    before: bool,
    after: bool,
    skip: bool,
}

enum ChildFinish {
    Plain,
    Assigned,
    SpaceAfter,
    Hole { outer: bool, needs_lines: bool },
}

impl<'meter> Builder<'meter> {
    pub(super) fn walk(&mut self, node: NodeId, emit: Emit) -> FResult<DocId> {
        #[cfg(feature = "stack-profile")]
        crate::stack_profile::sample("fmt.walk");
        self.drive_from(|this| this.emit(node, emit))?;
        self.take_doc()
    }

    pub(super) fn drive_from(
        &mut self,
        start: impl FnOnce(&mut Self) -> FResult<()>,
    ) -> FResult<()> {
        let boundary = self.pending.len();
        let results = self.completed.len();
        start(self)?;
        while self.pending.len() > boundary {
            self.meter.work(1)?;
            let next = self.pending.pop().expect("a formatter continuation");
            next(self)?;
        }
        debug_assert_eq!(self.completed.len(), results + 1);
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
        self.pending.push(self.meter, next)
    }

    pub(super) fn emit(&mut self, node: NodeId, emit: Emit) -> FResult<()> {
        self.later(move |this| this.dispatch(node, emit))
    }

    pub(super) fn complete(&mut self, doc: DocId) -> FResult<()> {
        self.meter.nodes(1)?;
        self.completed.push(self.meter, Built::Doc(doc))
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
        self.complete(doc)
    }

    pub(super) fn complete_concat<const N: usize>(&mut self, docs: [DocId; N]) -> FResult<()> {
        let doc = self.concat(docs)?;
        self.complete(doc)
    }

    pub(super) fn emit_verbatim(&mut self, node: NodeId) -> FResult<()> {
        let doc = self.verbatim(node)?;
        self.complete(doc)
    }

    pub(super) fn flat(&mut self, node: NodeId, style: Flat) -> FResult<()> {
        self.flat_next(self.kids(node)?.into_iter(), Buffer::new(), style)
    }

    fn dispatch(&mut self, node: NodeId, emit: Emit) -> FResult<()> {
        self.meter.work(1)?;
        match emit {
            Emit::Expr => self.emit_expr(node, false),
            Emit::StatementExpr => self.emit_expr(node, true),
            Emit::Type => self.emit_type(node),
            Emit::Pattern => self.emit_pattern(node),
            Emit::Block {
                inline,
                tail,
                group,
            } => self.emit_block(node, inline, tail, group),
            Emit::Stmt(tail) => self.emit_statement(node, tail),
            Emit::Param => self.flat(
                node,
                Flat::Param {
                    equal: false,
                    colon: false,
                },
            ),
            Emit::Arg => self.flat(node, Flat::Labeled(Emit::Expr)),
            Emit::MapEntry => self.flat(node, Flat::Spaced(Emit::Expr)),
            Emit::MatchArm => self.emit_match_arm(node),
            Emit::MatchGuard => self.flat(node, Flat::Guard),
            Emit::StringHole => self.flat(node, Flat::Hole),
            Emit::GenericParam => {
                let doc = self.generic_param(node)?;
                self.complete(doc)
            }
            Emit::Item => {
                let doc = self.item(node)?;
                self.complete(doc)
            }
            Emit::Field => {
                let doc = self.field_def(node)?;
                self.complete(doc)
            }
            Emit::Variant => {
                let doc = self.variant_def(node)?;
                self.complete(doc)
            }
            Emit::Payload if self.tree.kind(node) == K::FieldDef => {
                let doc = self.field_def(node)?;
                self.complete(doc)
            }
            Emit::Payload => self.emit_type(node),
            Emit::Requirement => {
                let doc = self.fn_item(node)?;
                self.complete(doc)
            }
        }
    }

    fn flat_next(
        &mut self,
        mut kids: std::vec::IntoIter<Kid>,
        mut parts: Buffer<DocId>,
        mut style: Flat,
    ) -> FResult<()> {
        while kids.len() != 0 {
            self.meter.work(1)?;
            match kids.next().expect("a formatter work item") {
                Kid::Token(index) => self.flat_token(index, &mut parts, &mut style)?,
                Kid::Node(child) => return self.flat_child(child, kids, parts, style),
            }
        }
        let mut doc = self.arena.concat(parts)?;
        if matches!(
            style,
            Flat::If {
                group: Grouping::Grouped,
                ..
            }
        ) {
            doc = self.arena.group(doc)?;
        }
        self.complete(doc)
    }

    fn flat_token(
        &mut self,
        index: usize,
        parts: &mut Buffer<DocId>,
        style: &mut Flat,
    ) -> FResult<()> {
        let spacing = style.token_spacing(self.kind(index));
        if spacing.before {
            self.push_space(parts)?;
        }
        if spacing.skip {
            let leading = self.skip(index)?;
            parts.push(self.meter, leading)?;
            parts.push(self.meter, self.arena.text(",")?)?;
        } else {
            self.push_token(parts, index)?;
        }
        if spacing.after {
            self.push_space(parts)?;
        }
        Ok(())
    }

    fn flat_child(
        &mut self,
        child: NodeId,
        kids: std::vec::IntoIter<Kid>,
        mut parts: Buffer<DocId>,
        style: Flat,
    ) -> FResult<()> {
        let kind = self.tree.kind(child);
        let (mode, finish) = match style {
            Flat::Flush(emit) | Flat::Spaced(emit) | Flat::Labeled(emit) => {
                (emit, ChildFinish::Plain)
            }
            Flat::OrPattern => (Emit::Pattern, ChildFinish::Plain),
            Flat::KeywordStmt | Flat::Assert | Flat::Guard => {
                self.push_space(&mut parts)?;
                (Emit::Expr, ChildFinish::Plain)
            }
            Flat::Let(true) => (Emit::Expr, ChildFinish::Assigned),
            Flat::Let(false) if is_type(kind) => (Emit::Type, ChildFinish::Plain),
            Flat::Let(false) => (Emit::Pattern, ChildFinish::Plain),
            Flat::Assign(true) => (Emit::Expr, ChildFinish::Assigned),
            Flat::Assign(false) => (Emit::Expr, ChildFinish::Plain),
            Flat::Param { equal: true, .. } => (Emit::Expr, ChildFinish::Plain),
            Flat::Param { colon: true, .. } => (Emit::Type, ChildFinish::Plain),
            Flat::Param { .. } => (Emit::Pattern, ChildFinish::Plain),
            Flat::Closure if kind == K::ParamList => {
                self.resume_flat(kids, parts, style)?;
                return self.emit_delimited(child, Emit::Param);
            }
            Flat::Closure if kind == K::Block => {
                self.push_space(&mut parts)?;
                let body = Emit::Block {
                    inline: true,
                    tail: true,
                    group: Grouping::Grouped,
                };
                (body, ChildFinish::Plain)
            }
            Flat::Closure => (Emit::Type, ChildFinish::Plain),
            Flat::If { statement, .. } if kind == K::Block => {
                let body = Emit::Block {
                    inline: !statement,
                    tail: !statement,
                    group: Grouping::Ungrouped,
                };
                (body, ChildFinish::Plain)
            }
            Flat::If { statement, .. } if kind == K::IfExpr => {
                self.resume_flat(kids, parts, style)?;
                return self.later(move |this| this.emit_if(child, statement, Grouping::Ungrouped));
            }
            Flat::If { .. } => (Emit::Expr, ChildFinish::SpaceAfter),
            Flat::Hole => {
                let needs_lines = self.hole_needs_lines(child)?;
                let outer = std::mem::replace(&mut self.in_hole, true);
                (Emit::Expr, ChildFinish::Hole { outer, needs_lines })
            }
        };
        self.later(move |this| {
            let doc = this.take_doc()?;
            let doc = this.finish_flat_child(child, doc, &finish)?;
            parts.push(this.meter, doc)?;
            if matches!(finish, ChildFinish::SpaceAfter) {
                this.push_space(&mut parts)?;
            }
            this.flat_next(kids, parts, style)
        })?;
        self.emit(child, mode)
    }

    fn resume_flat(
        &mut self,
        kids: std::vec::IntoIter<Kid>,
        mut parts: Buffer<DocId>,
        style: Flat,
    ) -> FResult<()> {
        self.later(move |this| {
            parts.push(this.meter, this.take_doc()?)?;
            this.flat_next(kids, parts, style)
        })
    }

    fn hole_needs_lines(&self, root: NodeId) -> FResult<bool> {
        let mut pending = Buffer::from_records(self.meter, [root])?;
        while !pending.is_empty() {
            self.meter.work(1)?;
            let node = pending.pop().expect("a formatter work item");
            let children = &self.tree.node(node).children;
            if self.tree.kind(node) == K::Block {
                let mut count = 0;
                for child in children {
                    self.meter.work(1)?;
                    if matches!(child, Child::Node(_)) {
                        count += 1;
                    }
                    if count == 2 {
                        return Ok(true);
                    }
                }
            }
            for child in children {
                self.meter.work(1)?;
                if let Child::Node(child) = child {
                    pending.push_record(self.meter, *child)?;
                }
            }
        }
        Ok(false)
    }

    fn finish_flat_child(
        &mut self,
        child: NodeId,
        doc: DocId,
        finish: &ChildFinish,
    ) -> FResult<DocId> {
        match *finish {
            ChildFinish::Plain | ChildFinish::SpaceAfter => Ok(doc),
            ChildFinish::Assigned if self.breaks_itself(child)? => {
                let space = self.arena.text(" ")?;
                self.concat([space, doc])
            }
            ChildFinish::Assigned => {
                let inner = self.hanging(doc)?;
                self.arena.group(inner)
            }
            ChildFinish::Hole { outer, needs_lines } => {
                self.in_hole = outer;
                if needs_lines {
                    return Ok(doc);
                }
                let rendered = self.arena.render(doc, FLAT_WIDTH)?;
                let flat = flatten(self.meter, scan::trim_end(self.meter, &rendered)?)?;
                self.arena.text(flat)
            }
        }
    }

    /// Whether a value has its own break points, so `=` needs none; a prefix defers to its operand.
    fn breaks_itself(&self, mut node: NodeId) -> FResult<bool> {
        loop {
            self.meter.work(1)?;
            match self.tree.kind(node) {
                K::MatchExpr
                | K::IfExpr
                | K::ListExpr
                | K::MapExpr
                | K::TupleExpr
                | K::ParenExpr
                | K::CallExpr
                | K::Block => return Ok(true),
                K::UnaryExpr | K::RefExpr | K::TryExpr | K::SpawnExpr | K::ScopeExpr => {
                    let kids = self.kids(node)?;
                    let mut inner = None;
                    for kid in kids.iter().rev() {
                        self.meter.work(1)?;
                        if let Kid::Node(node) = kid {
                            inner = Some(*node);
                            break;
                        }
                    }
                    let Some(inner) = inner else {
                        return Ok(false);
                    };
                    node = inner;
                }
                _ => return Ok(false),
            }
        }
    }
}
