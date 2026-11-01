use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{Budget, text_eq};
use crate::syntax::kind::NodeKind as N;
use crate::syntax::lexer::Lexed;
use crate::syntax::token::TokenKind as T;
use crate::syntax::tree::{Child, NodeId, SyntaxTree};

use super::buffer::Buffer;
use super::doc::DocId;
use super::sequence::{Delimited, Delimiters};
use super::walk::{Emit, Flat, Grouping};
use super::{Builder, SignificantChild, find_node, is_significant, is_type};

impl Builder<'_> {
    pub(super) fn emit_pattern(&mut self, node: NodeId) -> Result<(), CompilerError> {
        match self.tree.kind(node) {
            N::PathPat => self.emit_path(node, Emit::Pattern),
            N::TuplePat => self.emit_tuple(node, Emit::Pattern),
            N::LiteralPat | N::RangePat | N::RestPat => self.flat(node, Flat::Flush(Emit::Expr)),
            N::OrPat => self.flat(node, Flat::OrPattern),
            N::PatArg => self.flat(node, Flat::Labeled(Emit::Pattern)),
            _ => self.emit_verbatim(node),
        }
    }

    pub(super) fn emit_type(&mut self, node: NodeId) -> Result<(), CompilerError> {
        match self.tree.kind(node) {
            N::PathType => {
                if let Some(inner) =
                    option_path_inner(self.budget, self.tree, self.lexed, self.source, node)?
                    && !self.optional_needs_explicit_form(inner)?
                    && !self.type_path_has_comments(node)?
                {
                    self.emit_option_path(node, inner)
                } else {
                    self.emit_path(node, Emit::Type)
                }
            }
            N::TupleType => self.emit_delimited(node, Emit::Type),
            N::FnType => self.emit_fn_type(node),
            N::OptionalType => self.emit_optional(node),
            _ => self.emit_verbatim(node),
        }
    }

    pub(super) fn type_ref(&mut self, node: NodeId) -> Result<DocId, CompilerError> {
        self.walk(node, Emit::Type)
    }

    fn emit_path(&mut self, node: NodeId, emit: Emit) -> Result<(), CompilerError> {
        let mut parts = Buffer::new();
        let mut args = None;
        for child in self.significant_children(node)? {
            self.budget.work(1)?;
            match child {
                SignificantChild::Token(index) => self.push_token(&mut parts, index)?,
                SignificantChild::Node(node) => args = Some(node),
            }
        }
        let head = self.arena.concat(parts)?;
        let Some(args) = args else {
            return self.complete(head);
        };
        self.later(move |this| {
            let list = this.take_doc()?;
            this.complete_concat([head, list])
        })?;
        self.emit_delimited(args, emit)
    }

    fn optional_needs_explicit_form(&self, inner: NodeId) -> Result<bool, CompilerError> {
        Ok(self.tree.kind(inner) == N::FnType
            || semantic_optional_inner(self.budget, self.tree, self.lexed, self.source, inner)?
                .is_some())
    }

    fn type_path_has_comments(&self, node: NodeId) -> Result<bool, CompilerError> {
        let Some(first) = self.first_token(node)? else {
            return Ok(false);
        };
        let Some(last) = self.last_token(node)? else {
            return Ok(false);
        };
        self.has_comments(first, last)
    }

    fn emit_option_path(&mut self, node: NodeId, inner: NodeId) -> Result<(), CompilerError> {
        let head = self
            .significant_children(node)?
            .find_map(self.budget, |child| match child {
                SignificantChild::Token(index) => Some(*index),
                SignificantChild::Node(_) => None,
            })?
            .expect("Option path has a name");
        let args = find_node(self.budget, self.tree, node, |kind| kind == N::TypeArgList)?
            .expect("Option path has type arguments");
        let Delimited { open, close, .. } = self.split_delimited(args)?;
        let leading = self.skip(head)?;
        let before = self.skip(open.expect("type arguments have `<`"))?;
        self.later(move |this| {
            let inner = this.take_doc()?;
            let before_question = this.skip(close.expect("type arguments have `>`"))?;
            let question = this.arena.text("?")?;
            this.complete_concat([leading, before, inner, before_question, question])
        })?;
        self.emit(inner, Emit::Type)
    }

    fn emit_fn_type(&mut self, node: NodeId) -> Result<(), CompilerError> {
        let mut open = None;
        let mut close = None;
        let mut arrow = None;
        let mut keyword = None;
        let mut params = Buffer::new();
        let mut return_type = None;
        let mut row = None;
        for child in self.significant_children(node)? {
            self.budget.work(1)?;
            match child {
                SignificantChild::Token(index) => match self.kind(index) {
                    T::Fn => keyword = Some(index),
                    T::LParen => open = Some(index),
                    T::RParen => close = Some(index),
                    T::Arrow => arrow = Some(index),
                    _ => {}
                },
                SignificantChild::Node(node) if self.tree.kind(node) == N::UsesClause => {
                    row = Some(node)
                }
                SignificantChild::Node(node) if arrow.is_some() => return_type = Some(node),
                SignificantChild::Node(node) => params.push(self.budget, node)?,
            }
        }
        let mut parts = Buffer::new();
        if let Some(keyword) = keyword {
            self.push_token(&mut parts, keyword)?;
        }
        self.later(move |this| {
            parts.push(this.budget, this.take_doc()?)?;
            if let Some(arrow) = arrow {
                this.push_space_token(&mut parts, arrow)?;
                this.push_space(&mut parts)?;
            }
            this.later(move |this| {
                if return_type.is_some() {
                    parts.push(this.budget, this.take_doc()?)?;
                }
                if let Some(row) = row {
                    this.push_space(&mut parts)?;
                    parts.push(this.budget, this.uses_clause(row)?.0)?;
                }
                this.complete_parts(parts)
            })?;
            match return_type {
                Some(return_type) => this.emit(return_type, Emit::Type),
                None => Ok(()),
            }
        })?;
        self.emit_list(
            Delimiters::parens(open, close),
            params,
            Emit::Type,
            Grouping::Grouped,
        )
    }

    fn emit_optional(&mut self, node: NodeId) -> Result<(), CompilerError> {
        let Some(inner) = find_node(self.budget, self.tree, node, is_type)? else {
            return self.emit_verbatim(node);
        };
        let Some(question) = self
            .significant_children(node)?
            .find_map(self.budget, |child| match child {
                SignificantChild::Token(index) if self.kind(*index) == T::Question => Some(*index),
                _ => None,
            })?
        else {
            return self.emit_verbatim(node);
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
                return this.complete_concat([open, inner, before_close, close]);
            }
            let question = this.token(question)?;
            this.complete_concat([inner, question])
        })?;
        self.emit(inner, Emit::Type)
    }
}

pub(super) fn semantic_optional_inner(
    budget: &dyn Budget,
    tree: &SyntaxTree,
    lexed: &Lexed,
    source: &str,
    node: NodeId,
) -> Result<Option<NodeId>, CompilerError> {
    budget.work(1)?;
    match tree.kind(node) {
        N::OptionalType => find_node(budget, tree, node, is_type),
        N::PathType => option_path_inner(budget, tree, lexed, source, node),
        _ => Ok(None),
    }
}

fn option_path_inner(
    budget: &dyn Budget,
    tree: &SyntaxTree,
    lexed: &Lexed,
    source: &str,
    node: NodeId,
) -> Result<Option<NodeId>, CompilerError> {
    budget.work(1)?;
    if tree.kind(node) != N::PathType {
        return Ok(None);
    }
    let mut head = None;
    for child in &tree.node(node).children {
        budget.work(1)?;
        let Child::Token(index) = child else { continue };
        let token = lexed.tokens[*index as usize];
        if !is_significant(token.kind) {
            continue;
        }
        if head.is_some() {
            return Ok(None);
        }
        if token.kind != T::Ident || !text_eq(budget, token.span.text(source), "Option")? {
            return Ok(None);
        }
        head = Some(*index);
    }
    if head.is_none() {
        return Ok(None);
    }
    let Some(args) = find_node(budget, tree, node, |kind| kind == N::TypeArgList)? else {
        return Ok(None);
    };
    let mut inner = None;
    for child in &tree.node(args).children {
        budget.work(1)?;
        let Child::Node(child) = child else { continue };
        if !is_type(tree.kind(*child)) {
            continue;
        }
        if inner.is_some() {
            return Ok(None);
        }
        inner = Some(*child);
    }
    Ok(inner)
}
