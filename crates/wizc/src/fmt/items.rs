use std::vec::IntoIter;

use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::append_text;
use crate::syntax::kind::NodeKind as N;
use crate::syntax::token::TokenKind as T;
use crate::syntax::tree::NodeId;

use super::buffer::Buffer;
use super::doc::DocId;
use super::sequence::{Delimited, Delimiters};
use super::text::sort_paths;
use super::walk::{Emit, Grouping};
use super::{Builder, SignificantChild};

struct FnParts {
    signature: Buffer<DocId>,
    params_index: Option<usize>,
    uses: Option<NodeId>,
    body: Option<NodeId>,
}

impl Builder<'_> {
    pub(super) fn module(&mut self) -> Result<DocId, CompilerError> {
        let items = self.child_nodes(self.tree.root)?;
        let mut pieces = self.walk_items(&items)?;
        let end = self.lexed.tokens.len();
        self.leading_pieces(end, &mut pieces)?;
        self.join_pieces(pieces)
    }

    pub(super) fn item(&mut self, node: NodeId) -> Result<DocId, CompilerError> {
        match self.tree.kind(node) {
            N::ImportItem | N::EffectItem => self.dotted_path(node),
            N::StructItem => self.declaration_with_members(node, N::FieldDef, Emit::Field),
            N::EnumItem => self.declaration_with_members(node, N::VariantDef, Emit::Variant),
            N::FnItem => self.fn_item(node),
            N::ConstItem => self.const_item(node),
            N::TestItem => self.test_item(node),
            N::InterfaceItem => {
                self.declaration_with_members(node, N::RequirementItem, Emit::Requirement)
            }
            N::ConformItem => self.conform_item(node),
            N::ForeignItem => self.foreign_item(node),
            _ => self.verbatim(node),
        }
    }

    pub(super) fn field_def(&mut self, node: NodeId) -> Result<DocId, CompilerError> {
        let mut parts = Buffer::new();
        for child in self.significant_children(node)? {
            self.budget.work(1)?;
            match child {
                SignificantChild::Token(index) => {
                    let kind = self.kind(index);
                    if kind == T::As {
                        self.push_space(&mut parts)?;
                    }
                    self.push_token(&mut parts, index)?;
                    if matches!(kind, T::Colon | T::As) {
                        self.push_space(&mut parts)?;
                    }
                }
                SignificantChild::Node(inner) if self.tree.kind(inner) == N::StringExpr => {
                    let doc = self.expr(inner)?;
                    parts.push(self.budget, doc)?;
                }
                SignificantChild::Node(inner) => {
                    let doc = self.type_ref(inner)?;
                    parts.push(self.budget, doc)?;
                }
            }
        }
        self.arena.concat(parts)
    }

    pub(super) fn variant_def(&mut self, node: NodeId) -> Result<DocId, CompilerError> {
        let mut parts = Buffer::new();
        let mut payload: Buffer<NodeId> = Buffer::new();
        let mut open = None;
        let mut close = None;
        for child in self.significant_children(node)? {
            self.budget.work(1)?;
            match child {
                SignificantChild::Token(index) => match self.kind(index) {
                    T::LParen => open = Some(index),
                    T::RParen => close = Some(index),
                    // The payload list owns its own commas.
                    T::Comma => {}
                    _ => self.push_token(&mut parts, index)?,
                },
                SignificantChild::Node(inner) => payload.push(self.budget, inner)?,
            }
        }
        let name = self.arena.concat(parts)?;
        if open.is_none() {
            return Ok(name);
        }
        let list = self.walk_list(
            Delimiters::parens(open, close),
            &payload,
            Emit::Payload,
            Grouping::Grouped,
        )?;
        self.concat([name, list])
    }

    pub(super) fn fn_item(&mut self, node: NodeId) -> Result<DocId, CompilerError> {
        let parts = self.fn_parts(node)?;
        let signature = self.grouped_signature(parts.signature, parts.params_index)?;
        let head = match parts.uses {
            Some(clause) => self.signature_with_uses(signature, clause, parts.body.is_some())?,
            None if parts.body.is_none() => signature,
            None => {
                let space = self.arena.text(" ")?;
                self.concat([signature, space])?
            }
        };
        let block = match parts.body {
            Some(block) => self.block(block, true)?,
            None => self.arena.nil()?,
        };
        self.concat([head, block])
    }

    /// Effects are sorted, so `wzi fmt` and `wzi fix` spell one set alike (docs/design/effects.md).
    /// The clause, and when it ends on a comment, the row's other comments, which go below it.
    pub(super) fn uses_clause(
        &mut self,
        node: NodeId,
    ) -> Result<(DocId, Option<IntoIter<String>>), CompilerError> {
        // A row in a function type keeps its parentheses: they tell its comma from a parameter's.
        let parenthesised = self.has_token(node, T::LParen)?;
        let mut parts = Buffer::new();
        let mut paths: Buffer<String> = Buffer::new();
        let mut stray: Buffer<String> = Buffer::new();
        for child in self.significant_children(node)? {
            self.budget.work(1)?;
            match child {
                SignificantChild::Token(index) if self.kind(index) == T::Uses => {
                    self.uses_keyword(index, &mut parts)?;
                }
                SignificantChild::Token(index) => self.consume_quietly(index, &mut stray)?,
                SignificantChild::Node(path) => {
                    let text = self.effect_path_text(path, &mut stray)?;
                    paths.push(self.budget, text)?;
                }
            }
        }
        sort_paths(self.budget, &mut paths)?;
        let mut row = self.effect_row(&paths)?;
        let mut below = None;
        // A comment among the paths would swallow one. A `)` can have more of its line after it,
        // so a comment goes inside; a bare row ends its line, so one goes after and the rest below.
        if parenthesised {
            for (index, comment) in stray.into_iter().enumerate() {
                self.budget.work(1)?;
                let lead = if index == 0 {
                    self.arena.soft_space()?
                } else {
                    self.arena.hardline()?
                };
                self.push_row_comment(lead, comment, &mut row)?;
            }
            let row = self.parenthesised_row(row)?;
            parts.push(self.budget, row)?;
        } else {
            let row = self.bare_row(row)?;
            parts.push(self.budget, row)?;
            let mut stray = stray.into_iter();
            if let Some(comment) = stray.next() {
                self.budget.work(1)?;
                let lead = self.arena.soft_space()?;
                self.push_row_comment(lead, comment, &mut parts)?;
                below = Some(stray);
            }
        }
        Ok((self.arena.concat(parts)?, below))
    }

    /// `T`, or `T: Ord + Hash`, or `I: Iterator<Int>`.
    pub(super) fn generic_param(&mut self, node: NodeId) -> Result<DocId, CompilerError> {
        let mut parts = Buffer::new();
        for child in self.significant_children(node)? {
            self.budget.work(1)?;
            match child {
                SignificantChild::Node(bound) => {
                    let doc = self.type_ref(bound)?;
                    parts.push(self.budget, doc)?;
                }
                SignificantChild::Token(index) => match self.kind(index) {
                    T::Colon | T::Resource => self.push_token_space(&mut parts, index)?,
                    T::Plus => {
                        self.push_space_token(&mut parts, index)?;
                        self.push_space(&mut parts)?;
                    }
                    _ => self.push_token(&mut parts, index)?,
                },
            }
        }
        self.arena.concat(parts)
    }

    /// `import std.fs`, `pub effect fs.read`: keywords spaced, dots flush.
    fn dotted_path(&mut self, node: NodeId) -> Result<DocId, CompilerError> {
        let mut parts = Buffer::new();
        let mut previous: Option<T> = None;
        let mut pending = Buffer::from_records(
            self.budget,
            self.significant_children(node)?.into_iter().rev(),
        )?;
        while !pending.is_empty() {
            self.budget.work(1)?;
            match pending.pop().expect("a formatter work item") {
                SignificantChild::Token(index) => {
                    let kind = self.kind(index);
                    let doc = self.token(index)?;
                    if previous.is_some() && kind != T::Dot && previous != Some(T::Dot) {
                        self.push_space(&mut parts)?;
                    }
                    parts.push(self.budget, doc)?;
                    previous = Some(kind);
                }
                SignificantChild::Node(inner) => {
                    pending.extend_records(
                        self.budget,
                        self.significant_children(inner)?.into_iter().rev(),
                    )?;
                }
            }
        }
        self.arena.concat(parts)
    }

    /// The `{` goes out first: deferred past the members, their comments would be collected twice.
    fn declaration_with_members(
        &mut self,
        node: NodeId,
        member: N,
        emit: Emit,
    ) -> Result<DocId, CompilerError> {
        let mut head = Buffer::new();
        let mut members = Buffer::new();
        let mut close = None;
        for child in self.significant_children(node)? {
            self.budget.work(1)?;
            match child {
                SignificantChild::Token(index) => match self.kind(index) {
                    T::LBrace => self.push_space_token(&mut head, index)?,
                    T::RBrace => close = Some(index),
                    // Separator commas belong to the members; the cursor only moves forward.
                    T::Comma => {}
                    T::Pub | T::Opaque | T::Struct | T::Enum | T::Resource | T::Interface => {
                        self.push_token_space(&mut head, index)?;
                    }
                    _ => self.push_token(&mut head, index)?,
                },
                SignificantChild::Node(inner) if self.tree.kind(inner) == member => {
                    members.push(self.budget, inner)?;
                }
                SignificantChild::Node(inner) => {
                    let doc = self.generic_params(inner)?;
                    head.push(self.budget, doc)?;
                }
            }
        }
        let head = self.arena.concat(head)?;
        self.walk_braced(head, close, &members, emit, false)
    }

    fn foreign_item(&mut self, node: NodeId) -> Result<DocId, CompilerError> {
        let mut head = Buffer::new();
        let mut lines = Buffer::new();
        let mut close = None;
        for child in self.significant_children(node)? {
            self.budget.work(1)?;
            match child {
                SignificantChild::Token(index) => match self.kind(index) {
                    T::LBrace => self.push_space_token(&mut head, index)?,
                    T::RBrace => close = Some(index),
                    _ => self.push_token_space(&mut head, index)?,
                },
                SignificantChild::Node(inner) if self.tree.kind(inner) == N::StringExpr => {
                    let doc = self.expr(inner)?;
                    head.push(self.budget, doc)?;
                }
                SignificantChild::Node(inner) => lines.push(self.budget, inner)?,
            }
        }
        let head = self.arena.concat(head)?;
        self.walk_braced(head, close, &lines, Emit::Foreign, false)
    }

    pub(super) fn foreign_line(&mut self, node: NodeId) -> Result<DocId, CompilerError> {
        match self.tree.kind(node) {
            N::ForeignMember => self.foreign_member(node),
            N::ForeignClause => self.foreign_clause(node),
            N::MemberClause => {
                let indent = self.arena.text("    ")?;
                let clause = self.foreign_clause(node)?;
                self.concat([indent, clause])
            }
            N::UsesClause => {
                let indent = self.arena.text("    ")?;
                let (uses, _) = self.uses_clause(node)?;
                self.concat([indent, uses])
            }
            _ => self.verbatim(node),
        }
    }

    fn foreign_clause(&mut self, node: NodeId) -> Result<DocId, CompilerError> {
        let mut parts = Buffer::new();
        for child in self.significant_children(node)? {
            self.budget.work(1)?;
            match child {
                SignificantChild::Token(index) => self.push_token(&mut parts, index)?,
                SignificantChild::Node(inner) => {
                    self.push_space(&mut parts)?;
                    let doc = if self.tree.kind(inner) == N::ClauseWord {
                        self.clause_word(inner)?
                    } else {
                        self.expr(inner)?
                    };
                    parts.push(self.budget, doc)?;
                }
            }
        }
        self.arena.concat(parts)
    }

    fn clause_word(&mut self, node: NodeId) -> Result<DocId, CompilerError> {
        let mut parts = Buffer::new();
        for child in self.significant_children(node)? {
            self.budget.work(1)?;
            if let SignificantChild::Token(index) = child {
                self.push_token(&mut parts, index)?;
            }
        }
        self.arena.concat(parts)
    }

    fn foreign_member(&mut self, node: NodeId) -> Result<DocId, CompilerError> {
        let mut head = Buffer::new();
        let mut methods = Buffer::new();
        let mut close = None;
        let mut braced = false;
        for child in self.significant_children(node)? {
            self.budget.work(1)?;
            match child {
                SignificantChild::Token(index) => match self.kind(index) {
                    T::Fn | T::Import | T::Resource => self.push_token_space(&mut head, index)?,
                    T::Arrow => {
                        self.push_space_token(&mut head, index)?;
                        self.push_space(&mut head)?;
                    }
                    T::LBrace => {
                        braced = true;
                        self.push_space_token(&mut head, index)?;
                    }
                    T::RBrace => close = Some(index),
                    _ => self.push_token(&mut head, index)?,
                },
                SignificantChild::Node(inner) => match self.tree.kind(inner) {
                    N::ParamList => {
                        let doc = self.param_list_in_signature(inner)?;
                        head.push(self.budget, doc)?;
                    }
                    N::UsesClause => {
                        self.push_space(&mut head)?;
                        let (uses, _) = self.uses_clause(inner)?;
                        head.push(self.budget, uses)?;
                    }
                    N::ForeignMember => methods.push(self.budget, inner)?,
                    _ => {
                        let doc = self.type_ref(inner)?;
                        head.push(self.budget, doc)?;
                    }
                },
            }
        }
        let head = self.arena.concat(head)?;
        if braced {
            return self.walk_braced(head, close, &methods, Emit::Foreign, false);
        }
        self.arena.group(head)
    }

    fn const_item(&mut self, node: NodeId) -> Result<DocId, CompilerError> {
        let mut parts = Buffer::new();
        let mut seen_eq = false;
        for child in self.significant_children(node)? {
            self.budget.work(1)?;
            match child {
                SignificantChild::Token(index) => match self.kind(index) {
                    T::Pub | T::Let | T::Colon => self.push_token_space(&mut parts, index)?,
                    T::Eq => {
                        self.push_space_token(&mut parts, index)?;
                        seen_eq = true;
                    }
                    _ => self.push_token(&mut parts, index)?,
                },
                SignificantChild::Node(inner) if seen_eq => {
                    let value = self.expr(inner)?;
                    let inner = self.hanging(value)?;
                    let doc = self.arena.group(inner)?;
                    parts.push(self.budget, doc)?;
                }
                SignificantChild::Node(inner) => {
                    let doc = self.type_ref(inner)?;
                    parts.push(self.budget, doc)?;
                }
            }
        }
        self.arena.concat(parts)
    }

    fn test_item(&mut self, node: NodeId) -> Result<DocId, CompilerError> {
        let mut parts = Buffer::new();
        for child in self.significant_children(node)? {
            self.budget.work(1)?;
            match child {
                SignificantChild::Token(index) => self.push_token_space(&mut parts, index)?,
                SignificantChild::Node(inner) if self.tree.kind(inner) == N::Block => {
                    let doc = self.block(inner, false)?;
                    parts.push(self.budget, doc)?;
                }
                SignificantChild::Node(inner) if self.tree.kind(inner) == N::ParamList => {
                    let doc = self.param_list_in_signature(inner)?;
                    let doc = self.arena.group(doc)?;
                    parts.push(self.budget, doc)?;
                    self.push_space(&mut parts)?;
                }
                SignificantChild::Node(inner) => {
                    let doc = self.expr(inner)?;
                    parts.push(self.budget, doc)?;
                    self.push_space(&mut parts)?;
                }
            }
        }
        self.arena.concat(parts)
    }

    /// `conform Type<Params> to Interface<Args> {`, then functions with a blank line between each.
    fn conform_item(&mut self, node: NodeId) -> Result<DocId, CompilerError> {
        let mut head = Buffer::new();
        let mut members = Buffer::new();
        let mut close = None;
        for child in self.significant_children(node)? {
            self.budget.work(1)?;
            match child {
                SignificantChild::Token(index) => match self.kind(index) {
                    T::LBrace => self.push_space_token(&mut head, index)?,
                    T::RBrace => close = Some(index),
                    _ => self.push_token_space(&mut head, index)?,
                },
                SignificantChild::Node(inner) => match self.tree.kind(inner) {
                    N::FnItem => members.push(self.budget, inner)?,
                    N::ConformTarget => {
                        let doc = self.conform_target(inner)?;
                        head.push(self.budget, doc)?;
                        self.push_space(&mut head)?;
                    }
                    _ => {
                        let doc = self.type_ref(inner)?;
                        head.push(self.budget, doc)?;
                    }
                },
            }
        }
        let head = self.arena.concat(head)?;
        self.walk_braced(head, close, &members, Emit::Item, true)
    }

    fn fn_parts(&mut self, node: NodeId) -> Result<FnParts, CompilerError> {
        let mut signature = Buffer::new();
        let mut params_index = None;
        let mut uses = None;
        let mut body = None;
        for child in self.significant_children(node)? {
            self.budget.work(1)?;
            match child {
                SignificantChild::Token(index) => match self.kind(index) {
                    T::Pub | T::Fn => self.push_token_space(&mut signature, index)?,
                    T::Arrow => {
                        self.push_space_token(&mut signature, index)?;
                        self.push_space(&mut signature)?;
                    }
                    _ => self.push_token(&mut signature, index)?,
                },
                SignificantChild::Node(inner) => match self.tree.kind(inner) {
                    N::GenericParamList => {
                        let doc = self.generic_params(inner)?;
                        signature.push(self.budget, doc)?;
                    }
                    N::ParamList => {
                        params_index = Some(signature.len());
                        let doc = self.param_list_in_signature(inner)?;
                        signature.push(self.budget, doc)?;
                    }
                    N::UsesClause => uses = Some(inner),
                    N::Block => body = Some(inner),
                    _ => {
                        let doc = self.type_ref(inner)?;
                        signature.push(self.budget, doc)?;
                    }
                },
            }
        }
        Ok(FnParts {
            signature,
            params_index,
            uses,
            body,
        })
    }

    // One group breaks at the parameters; if something else must break, they decide alone.
    fn grouped_signature(
        &mut self,
        mut signature: Buffer<DocId>,
        params_index: Option<usize>,
    ) -> Result<DocId, CompilerError> {
        let mut forced = false;
        for (index, doc) in signature.iter().enumerate() {
            self.budget.work(1)?;
            if Some(index) != params_index && self.arena.must_break(*doc) {
                forced = true;
                break;
            }
        }
        if let Some(params_index) = params_index.filter(|_| forced) {
            signature[params_index] = self.arena.group(signature[params_index])?;
            return self.arena.concat(signature);
        }
        let all = self.arena.concat(signature)?;
        self.arena.group(all)
    }

    fn signature_with_uses(
        &mut self,
        signature: DocId,
        clause: NodeId,
        has_body: bool,
    ) -> Result<DocId, CompilerError> {
        // A comment on the signature's line stays about the signature, not the effects.
        let same_line = self.trailing_comment_or_nil()?;
        let (uses, stray_below) = self.uses_clause(clause)?;
        // A comment after the clause joins the header, wherever a newline put it.
        let trailing = self.trailing_comment_before_break()?;
        let mut below = Buffer::new();
        let trailing = match (stray_below, trailing) {
            (Some(stray), trailing) => {
                for comment in stray {
                    self.budget.work(1)?;
                    let lead = self.arena.hardline()?;
                    self.push_row_comment(lead, comment, &mut below)?;
                }
                if let Some(comment) = trailing {
                    let line_end = self.arena.hardline()?;
                    below.push(self.budget, line_end)?;
                    below.push(self.budget, comment)?;
                }
                self.arena.nil()?
            }
            (None, Some(comment)) => comment,
            (None, None) => self.arena.nil()?,
        };
        let line = self.arena.line()?;
        let inner = self.concat([line, uses, trailing])?;
        let inner = self.arena.indent(inner)?;
        // A requirement has no body, so no break is owed after the clause.
        let tail = if has_body {
            self.arena.line()?
        } else {
            self.arena.nil()?
        };
        let tail = if below.is_empty() {
            tail
        } else {
            below.push(self.budget, tail)?;
            self.arena.concat(below)?
        };
        let group = self.concat([signature, same_line, inner, tail])?;
        self.arena.group(group)
    }

    // An own-line comment before `uses` stays: nothing after it can be commented out.
    fn uses_keyword(
        &mut self,
        index: usize,
        parts: &mut Buffer<DocId>,
    ) -> Result<(), CompilerError> {
        let mut before = Buffer::new();
        self.collect_comments(index, &mut before)?;
        for comment in before {
            self.budget.work(1)?;
            let text = self.arena.text(comment)?;
            parts.push(self.budget, text)?;
            let line_break = self.arena.hardline()?;
            parts.push(self.budget, line_break)?;
        }
        self.push_token(parts, index)
    }

    fn effect_path_text(
        &mut self,
        path: NodeId,
        stray: &mut Buffer<String>,
    ) -> Result<String, CompilerError> {
        let mut text = String::new();
        let mut text_capacity = 0;
        for child in self.significant_children(path)? {
            self.budget.work(1)?;
            if let SignificantChild::Token(index) = child {
                self.consume_quietly(index, stray)?;
                append_text(
                    self.budget,
                    &mut text,
                    &mut text_capacity,
                    self.token_text(index),
                )?;
            }
        }
        Ok(text)
    }

    fn effect_row(&mut self, paths: &[String]) -> Result<Buffer<DocId>, CompilerError> {
        let mut row = Buffer::new();
        for (index, path) in paths.iter().enumerate() {
            self.budget.work(1)?;
            let text = self.arena.text(path)?;
            if index == 0 {
                row.push(self.budget, text)?;
            } else {
                let comma = self.arena.text(",")?;
                let line = self.arena.line()?;
                let entry = self.concat([comma, line, text])?;
                row.push(self.budget, entry)?;
            }
        }
        Ok(row)
    }

    fn push_row_comment(
        &mut self,
        lead: DocId,
        comment: String,
        parts: &mut Buffer<DocId>,
    ) -> Result<(), CompilerError> {
        let text = self.arena.text(comment)?;
        parts.push(self.budget, lead)?;
        parts.push(self.budget, text)?;
        let line_break = self.arena.break_parent()?;
        parts.push(self.budget, line_break)
    }

    fn parenthesised_row(&mut self, row: Buffer<DocId>) -> Result<DocId, CompilerError> {
        if row.is_empty() {
            return self.arena.text(" ()");
        }
        let row = self.arena.concat(row)?;
        let open = self.arena.text(" (")?;
        let softline = self.arena.softline()?;
        let inner = self.concat([softline, row])?;
        let inner = self.arena.indent(inner)?;
        let softline = self.arena.softline()?;
        let close = self.arena.text(")")?;
        let all = self.concat([open, inner, softline, close])?;
        self.arena.group(all)
    }

    // Spec 01: a line continues after a comma, not after `uses`, so the first path stays.
    fn bare_row(&mut self, mut row: Buffer<DocId>) -> Result<DocId, CompilerError> {
        if row.is_empty() {
            return self.arena.text(" ");
        }
        let space = self.arena.text(" ")?;
        let head = row.remove(self.budget, 0)?;
        let rest = self.arena.concat(row)?;
        let rest = self.arena.indent(rest)?;
        let all = self.concat([space, head, rest])?;
        self.arena.group(all)
    }

    fn generic_params(&mut self, node: NodeId) -> Result<DocId, CompilerError> {
        let Delimited {
            open,
            close,
            elements,
        } = self.split_delimited(node)?;
        self.walk_list(
            Delimiters::angles(open, close),
            &elements,
            Emit::GenericParam,
            Grouping::Grouped,
        )
    }

    /// `Pair<T: Describe>`: the conforming type's path, flush, and its parameters.
    fn conform_target(&mut self, node: NodeId) -> Result<DocId, CompilerError> {
        let mut parts = Buffer::new();
        for child in self.significant_children(node)? {
            self.budget.work(1)?;
            let doc = match child {
                SignificantChild::Token(index) => self.token(index)?,
                SignificantChild::Node(inner) => self.generic_params(inner)?,
            };
            parts.push(self.budget, doc)?;
        }
        self.arena.concat(parts)
    }

    /// No group: in one, measuring stops at the next break and the return type breaks instead.
    fn param_list_in_signature(&mut self, node: NodeId) -> Result<DocId, CompilerError> {
        let Delimited {
            open,
            close,
            elements,
        } = self.split_delimited(node)?;
        self.walk_list(
            Delimiters::parens(open, close),
            &elements,
            Emit::Param,
            Grouping::Ungrouped,
        )
    }
}
