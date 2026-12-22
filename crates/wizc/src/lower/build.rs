use TokenKind as T;

use crate::ast::{Expr, ExprKind, Item, Pat, PatKind, TypeId, TypeRef, TypeRefKind};
use crate::compiler_control::CompilerError;
use crate::db::phase::PhaseMeter;
use crate::syntax::kind::NodeKind;
use crate::syntax::lexer::Lexed;
use crate::syntax::token::{Token, TokenKind};
use crate::syntax::tree::is_trivia;
use crate::syntax::tree::{Child, NodeId};
use wizir::expr::BinOp;
use wizir::ids::{ClosureId, ExprId, PatId};
use wizir::span::Span;

use super::{Lowerer, token_binop};

#[derive(Default)]
pub(super) struct Capacities {
    items: u64,
    exprs: u64,
    pats: u64,
    types: u64,
    pub(super) diagnostics: u64,
    pub(super) pending: u64,
    pub(super) completed: u64,
    closures: [u64; 2],
    pub(super) cut_short: u64,
    pub(super) parenthesized: u64,
}

pub(super) struct Children<'lexed, 'meter, 'db> {
    meter: &'meter PhaseMeter<'db>,
    lexed: &'lexed Lexed,
    remaining: std::slice::Iter<'lexed, Child>,
}

impl Children<'_, '_, '_> {
    pub(super) fn next_node(&mut self) -> Result<Option<NodeId>, CompilerError> {
        for child in self.remaining.by_ref() {
            self.meter.work(1)?;
            if let Child::Node(node) = child {
                return Ok(Some(*node));
            }
        }
        self.meter.poll()?;
        Ok(None)
    }

    pub(super) fn next_token(&mut self) -> Result<Option<Token>, CompilerError> {
        for child in self.remaining.by_ref() {
            self.meter.work(1)?;
            if let Child::Token(index) = child {
                self.meter.work(1)?;
                let token = self.lexed.tokens[*index as usize];
                if !is_trivia(token.kind) {
                    return Ok(Some(token));
                }
            }
        }
        self.meter.poll()?;
        Ok(None)
    }
}

impl<'meter, 'db> Lowerer<'_, 'meter, 'db> {
    pub(super) fn children(
        &self,
        node: NodeId,
    ) -> Result<Children<'_, 'meter, 'db>, CompilerError> {
        self.meter.work(1)?;
        Ok(Children {
            meter: self.meter,
            lexed: self.lexed,
            remaining: self.tree.node(node).children.iter(),
        })
    }

    pub(super) fn kind(&self, node: NodeId) -> Result<NodeKind, CompilerError> {
        self.meter.work(1)?;
        Ok(self.tree.kind(node))
    }

    pub(super) fn nodes(
        &self,
        node: NodeId,
        predicate: impl Fn(NodeKind) -> bool,
    ) -> Result<Vec<NodeId>, CompilerError> {
        let mut children = self.children(node)?;
        let mut nodes = Vec::new();
        let mut capacity = 0;
        while let Some(child) = children.next_node()? {
            if predicate(self.kind(child)?) {
                push(self.meter, &mut nodes, &mut capacity, child)?;
            }
        }
        Ok(nodes)
    }

    pub(super) fn node_of(
        &self,
        node: NodeId,
        kind: NodeKind,
    ) -> Result<Option<NodeId>, CompilerError> {
        self.first_node(node, |child| child == kind)
    }

    pub(super) fn first_node(
        &self,
        node: NodeId,
        predicate: impl Fn(NodeKind) -> bool,
    ) -> Result<Option<NodeId>, CompilerError> {
        let mut children = self.children(node)?;
        while let Some(child) = children.next_node()? {
            if predicate(self.kind(child)?) {
                return Ok(Some(child));
            }
        }
        Ok(None)
    }

    pub(super) fn token_of(
        &self,
        node: NodeId,
        kind: TokenKind,
    ) -> Result<Option<Token>, CompilerError> {
        self.find_token(node, |token| token.kind == kind)
    }

    pub(super) fn find_token(
        &self,
        node: NodeId,
        predicate: impl Fn(&Token) -> bool,
    ) -> Result<Option<Token>, CompilerError> {
        let mut children = self.children(node)?;
        while let Some(token) = children.next_token()? {
            if predicate(&token) {
                return Ok(Some(token));
            }
        }
        Ok(None)
    }

    /// A binary expression's operator; `>>` is the one written as two tokens.
    pub(super) fn binary_op(&self, node: NodeId) -> Result<Option<BinOp>, CompilerError> {
        let mut children = self.children(node)?;
        while let Some(token) = children.next_token()? {
            let Some(op) = token_binop(token.kind) else {
                continue;
            };
            if matches!(op, BinOp::BitAnd | BinOp::BitOr)
                && let Some(next) = children.next_token()?
                && next.kind == T::Eq
                && token.span.end == next.span.start
            {
                return Ok(None);
            }
            if op == BinOp::Gt
                && let Some(next) = children.next_token()?
                && next.kind == T::Gt
            {
                return Ok(Some(BinOp::Shr));
            }
            return Ok(Some(op));
        }
        Ok(None)
    }

    pub(super) fn error(
        &mut self,
        code: &'static str,
        span: Span,
        message: std::fmt::Arguments<'_>,
    ) -> Result<(), CompilerError> {
        let diagnostic = self.meter.diagnostic(code, span, message)?;
        push(
            self.meter,
            &mut self.diagnostics,
            &mut self.capacity.diagnostics,
            diagnostic,
        )
    }

    /// A list its `)` did not close has its own syntax error.
    pub(super) fn refuse_one_tuple(
        &mut self,
        node: NodeId,
        span: Span,
        written: &str,
    ) -> Result<(), CompilerError> {
        if self.token_of(node, T::RParen)?.is_none() {
            return Ok(());
        }
        self.error(
            "one-tuple",
            span,
            format_args!(
                "a one-element tuple does not exist: write the {written} without parentheses"
            ),
        )
    }

    pub(super) fn alloc_expr(
        &mut self,
        kind: ExprKind,
        span: Span,
    ) -> Result<ExprId, CompilerError> {
        self.meter.work(1)?;
        self.meter.nodes(1)?;
        let index =
            u32::try_from(self.module.exprs.len()).map_err(|_| self.meter.overflow_error())?;
        let closure = if matches!(kind, ExprKind::Closure { .. }) {
            let next = self
                .next_closure
                .checked_add(1)
                .ok_or_else(|| self.meter.overflow_error())?;
            let id = ClosureId::new(self.closure_owner, self.next_closure);
            self.module
                .reserve_closure_metadata(self.meter, &mut self.capacity.closures)?;
            self.meter.nodes(2)?;
            self.meter.lookup(4)?;
            // Owner tag, owner ordinal and closure ordinal.
            self.meter.lookup(9)?;
            Some((id, next))
        } else {
            None
        };
        push(
            self.meter,
            &mut self.module.exprs,
            &mut self.capacity.exprs,
            Expr { kind, span },
        )?;
        let expr = ExprId(index);
        if let Some((id, next)) = closure {
            self.next_closure = next;
            self.module.record_closure(expr, id);
        }
        Ok(expr)
    }

    pub(super) fn alloc_pat(&mut self, kind: PatKind, span: Span) -> Result<PatId, CompilerError> {
        self.meter.work(1)?;
        self.meter.nodes(1)?;
        let index =
            u32::try_from(self.module.pats.len()).map_err(|_| self.meter.overflow_error())?;
        push(
            self.meter,
            &mut self.module.pats,
            &mut self.capacity.pats,
            Pat { kind, span },
        )?;
        Ok(PatId(index))
    }

    pub(super) fn alloc_type(
        &mut self,
        kind: TypeRefKind,
        span: Span,
    ) -> Result<TypeId, CompilerError> {
        self.meter.work(1)?;
        self.meter.nodes(1)?;
        let index =
            u32::try_from(self.module.types.len()).map_err(|_| self.meter.overflow_error())?;
        push(
            self.meter,
            &mut self.module.types,
            &mut self.capacity.types,
            TypeRef { kind, span },
        )?;
        Ok(TypeId(index))
    }

    pub(super) fn push_item(&mut self, item: Item) -> Result<(), CompilerError> {
        push(
            self.meter,
            &mut self.module.items,
            &mut self.capacity.items,
            item,
        )
    }
}

pub(super) fn collect<T>(
    meter: &PhaseMeter<'_>,
    values: impl IntoIterator<Item = T>,
) -> Result<Vec<T>, CompilerError> {
    let mut collected = Vec::new();
    let mut capacity = 0;
    for value in values {
        meter.work(1)?;
        push(meter, &mut collected, &mut capacity, value)?;
    }
    Ok(collected)
}

pub(super) fn push<T>(
    meter: &PhaseMeter<'_>,
    values: &mut Vec<T>,
    capacity: &mut u64,
    value: T,
) -> Result<(), CompilerError> {
    let required = values
        .len()
        .checked_add(1)
        .ok_or_else(|| meter.overflow_error())?;
    meter.reserve_vec(values, capacity, required)?;
    values.push(value);
    Ok(())
}

pub(super) fn split<T>(
    meter: &PhaseMeter<'_>,
    values: &mut Vec<T>,
    start: usize,
) -> Result<Vec<T>, CompilerError> {
    let count = values
        .len()
        .checked_sub(start)
        .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
    let mut tail = Vec::new();
    meter.reserve_vec(&mut tail, &mut 0, count)?;
    meter.work(count as u64)?;
    tail.extend(values.drain(start..));
    Ok(tail)
}
