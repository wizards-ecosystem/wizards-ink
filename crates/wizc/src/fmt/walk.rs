use crate::compiler_control::CompilerError;
use crate::db::phase::scan;
use crate::syntax::kind::NodeKind as N;
use crate::syntax::token::TokenKind as T;
use crate::syntax::tree::{Child, NodeId};

use super::buffer::Buffer;
use super::doc::DocId;
use super::sequence::Piece;
use super::text::flatten;
use super::{Builder, FLAT_WIDTH, SignificantChild, is_type};

pub(super) type Continuation<'builder> =
    Box<dyn FnOnce(&mut Builder<'builder>) -> Result<(), CompilerError> + 'builder>;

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
    Stmt {
        tail: bool,
    },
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
    /// One line of a foreign declaration: a clause, a member or a member's clause.
    Foreign,
}

#[derive(Clone, Copy)]
pub(super) enum Flat {
    Flush(Emit),
    Spaced(Emit),
    Supervise,
    Labeled(Emit),
    KeywordStmt,
    Assert,
    Guard,
    Let { equal: bool },
    Assign { equal: bool },
    Param { equal: bool, colon: bool },
    Closure,
    If { statement: bool, group: Grouping },
    Hole,
}

impl Flat {
    fn advance_over_token(&mut self, kind: T) -> TokenSpacing {
        let (before, after) = match self {
            Self::Spaced(_) | Self::Supervise => (false, true),
            Self::Labeled(_) => (false, kind == T::Colon),
            Self::Guard => (true, false),
            Self::Let { equal } => {
                *equal |= kind == T::Eq;
                (kind == T::Eq, matches!(kind, T::Let | T::Var | T::Colon))
            }
            Self::Assign { equal } => {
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

impl<'builder> Builder<'builder> {
    pub(super) fn walk(&mut self, node: NodeId, emit: Emit) -> Result<DocId, CompilerError> {
        self.drive_from(|this| this.emit(node, emit))?;
        self.take_doc()
    }

    pub(super) fn drive_from(
        &mut self,
        start: impl FnOnce(&mut Self) -> Result<(), CompilerError>,
    ) -> Result<(), CompilerError> {
        let boundary = self.pending.len();
        let results = self.completed.len();
        start(self)?;
        while self.pending.len() > boundary {
            self.budget.work(1)?;
            let next = self.pending.pop().expect("a formatter continuation");
            next(self)?;
        }
        debug_assert_eq!(self.completed.len(), results + 1);
        Ok(())
    }

    pub(super) fn later(
        &mut self,
        next: impl FnOnce(&mut Self) -> Result<(), CompilerError> + 'builder,
    ) -> Result<(), CompilerError> {
        self.budget.nodes(1)?;
        let required = self
            .pending
            .len()
            .checked_add(1)
            .ok_or_else(|| self.budget.overflow_error())?;
        self.pending.reserve(self.budget, required)?;
        let next = crate::compiler_control::allocation::prepare_box(self.budget)?.write(next);
        self.pending.push(self.budget, next)
    }

    pub(super) fn emit(&mut self, node: NodeId, emit: Emit) -> Result<(), CompilerError> {
        self.later(move |this| this.dispatch(node, emit))
    }

    pub(super) fn complete(&mut self, doc: DocId) -> Result<(), CompilerError> {
        self.budget.nodes(1)?;
        self.completed.push(self.budget, Built::Doc(doc))
    }

    pub(super) fn take_doc(&mut self) -> Result<DocId, CompilerError> {
        self.budget.work(1)?;
        Ok(match self.completed.pop() {
            Some(Built::Doc(doc)) => doc,
            _ => unreachable!("a completed child document"),
        })
    }

    pub(super) fn complete_parts(&mut self, parts: Buffer<DocId>) -> Result<(), CompilerError> {
        let doc = self.arena.concat(parts)?;
        self.complete(doc)
    }

    pub(super) fn complete_concat<const N: usize>(
        &mut self,
        docs: [DocId; N],
    ) -> Result<(), CompilerError> {
        let doc = self.concat(docs)?;
        self.complete(doc)
    }

    pub(super) fn emit_verbatim(&mut self, node: NodeId) -> Result<(), CompilerError> {
        let doc = self.verbatim(node)?;
        self.complete(doc)
    }

    pub(super) fn flat(&mut self, node: NodeId, style: Flat) -> Result<(), CompilerError> {
        self.flat_next(
            self.significant_children(node)?.into_iter(),
            Buffer::new(),
            style,
        )
    }

    fn dispatch(&mut self, node: NodeId, emit: Emit) -> Result<(), CompilerError> {
        self.budget.work(1)?;
        match emit {
            Emit::Expr => self.emit_expr(node, false),
            Emit::StatementExpr => self.emit_expr(node, true),
            Emit::Pattern => self.emit_pattern(node),
            Emit::Block {
                inline,
                tail,
                group,
            } => self.emit_block(node, inline, tail, group),
            Emit::Stmt { tail } => self.emit_statement(node, tail),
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
            Emit::Payload if self.tree.kind(node) == N::FieldDef => {
                let doc = self.field_def(node)?;
                self.complete(doc)
            }
            Emit::Type | Emit::Payload => self.emit_type(node),
            Emit::Requirement => {
                let doc = self.fn_item(node)?;
                self.complete(doc)
            }
            Emit::Foreign => {
                let doc = self.foreign_line(node)?;
                self.complete(doc)
            }
        }
    }

    fn flat_next(
        &mut self,
        mut children: std::vec::IntoIter<SignificantChild>,
        mut parts: Buffer<DocId>,
        mut style: Flat,
    ) -> Result<(), CompilerError> {
        while children.len() != 0 {
            self.budget.work(1)?;
            match children.next().expect("a formatter work item") {
                SignificantChild::Token(index) => self.flat_token(index, &mut parts, &mut style)?,
                SignificantChild::Node(child) => {
                    return self.flat_child(child, children, parts, style);
                }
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
    ) -> Result<(), CompilerError> {
        let spacing = style.advance_over_token(self.kind(index));
        if spacing.before {
            self.push_space(parts)?;
        }
        if spacing.skip {
            let leading = self.skip(index)?;
            parts.push(self.budget, leading)?;
            parts.push(self.budget, self.arena.text(",")?)?;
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
        children: std::vec::IntoIter<SignificantChild>,
        mut parts: Buffer<DocId>,
        style: Flat,
    ) -> Result<(), CompilerError> {
        let kind = self.tree.kind(child);
        let (emit, finish) = match style {
            Flat::Flush(emit) | Flat::Spaced(emit) | Flat::Labeled(emit) => {
                (emit, ChildFinish::Plain)
            }
            Flat::KeywordStmt | Flat::Assert | Flat::Guard => {
                self.push_space(&mut parts)?;
                (Emit::Expr, ChildFinish::Plain)
            }
            Flat::Supervise if kind == N::Block => (Emit::Expr, ChildFinish::Plain),
            Flat::Let { equal: true } | Flat::Assign { equal: true } => {
                (Emit::Expr, ChildFinish::Assigned)
            }
            Flat::Let { equal: false } if is_type(kind) => (Emit::Type, ChildFinish::Plain),
            Flat::Assign { equal: false } | Flat::Param { equal: true, .. } => {
                (Emit::Expr, ChildFinish::Plain)
            }
            Flat::Param { colon: true, .. } => (Emit::Type, ChildFinish::Plain),
            Flat::Let { equal: false } | Flat::Param { .. } => (Emit::Pattern, ChildFinish::Plain),
            Flat::Closure if kind == N::ParamList => {
                self.resume_flat(children, parts, style)?;
                return self.emit_delimited(child, Emit::Param);
            }
            Flat::Closure if kind == N::Block => {
                self.push_space(&mut parts)?;
                let body = Emit::Block {
                    inline: true,
                    tail: true,
                    group: Grouping::Grouped,
                };
                (body, ChildFinish::Plain)
            }
            Flat::Closure => (Emit::Type, ChildFinish::Plain),
            Flat::If { statement, .. } if kind == N::Block => {
                let body = Emit::Block {
                    inline: !statement,
                    tail: !statement,
                    group: Grouping::Ungrouped,
                };
                (body, ChildFinish::Plain)
            }
            Flat::If { statement, .. } if kind == N::IfExpr => {
                self.resume_flat(children, parts, style)?;
                return self.later(move |this| this.emit_if(child, statement, Grouping::Ungrouped));
            }
            Flat::If { .. } | Flat::Supervise => (Emit::Expr, ChildFinish::SpaceAfter),
            Flat::Hole => {
                let needs_lines = self.hole_needs_lines(child)?;
                let outer = std::mem::replace(&mut self.in_hole, true);
                (Emit::Expr, ChildFinish::Hole { outer, needs_lines })
            }
        };
        self.later(move |this| {
            let doc = this.take_doc()?;
            let doc = this.finish_flat_child(child, doc, &finish)?;
            parts.push(this.budget, doc)?;
            if matches!(finish, ChildFinish::SpaceAfter) {
                this.push_space(&mut parts)?;
            }
            this.flat_next(children, parts, style)
        })?;
        self.emit(child, emit)
    }

    fn resume_flat(
        &mut self,
        children: std::vec::IntoIter<SignificantChild>,
        mut parts: Buffer<DocId>,
        style: Flat,
    ) -> Result<(), CompilerError> {
        self.later(move |this| {
            parts.push(this.budget, this.take_doc()?)?;
            this.flat_next(children, parts, style)
        })
    }

    /// Whether a hole's reading keeps its lines: it holds a block of two statements or more, or a multiline string.
    fn hole_needs_lines(&self, root: NodeId) -> Result<bool, CompilerError> {
        let mut pending = Buffer::from_records(self.budget, [root])?;
        while !pending.is_empty() {
            self.budget.work(1)?;
            let node = pending.pop().expect("a formatter work item");
            let children = &self.tree.node(node).children;
            if self.tree.kind(node) == N::StringExpr
                && let Some(first) = self.first_token(node)?
                && self.opens_multiline(first)?
            {
                return Ok(true);
            }
            if self.tree.kind(node) == N::Block {
                let mut count = 0;
                for child in children {
                    self.budget.work(1)?;
                    if matches!(child, Child::Node(_)) {
                        count += 1;
                    }
                    if count == 2 {
                        return Ok(true);
                    }
                }
            }
            for child in children {
                self.budget.work(1)?;
                if let Child::Node(child) = child {
                    pending.push_record(self.budget, *child)?;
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
    ) -> Result<DocId, CompilerError> {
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
                let flat = flatten(self.budget, scan::trim_end(self.budget, &rendered)?)?;
                self.arena.text(flat)
            }
        }
    }

    /// Whether a value has its own break points, so `=` needs none; a prefix defers to its operand.
    fn breaks_itself(&self, mut node: NodeId) -> Result<bool, CompilerError> {
        loop {
            self.budget.work(1)?;
            match self.tree.kind(node) {
                N::MatchExpr
                | N::IfExpr
                | N::ListExpr
                | N::MapExpr
                | N::TupleExpr
                | N::ParenExpr
                | N::CallExpr
                | N::Block => return Ok(true),
                N::UnaryExpr
                | N::RefExpr
                | N::TryExpr
                | N::SpawnExpr
                | N::ScopeExpr
                | N::SuperviseExpr => {
                    let children = self.significant_children(node)?;
                    let mut inner = None;
                    for child in children.iter().rev() {
                        self.budget.work(1)?;
                        if let SignificantChild::Node(node) = child {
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
