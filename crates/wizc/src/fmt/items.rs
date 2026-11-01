use crate::compiler_control::materialize::append_text;
use crate::syntax::kind::NodeKind as K;
use crate::syntax::token::TokenKind as T;
use crate::syntax::tree::NodeId;

use super::buffer::Buffer;
use super::doc::DocId;
use super::sequence::{Delimited, Delimiters};
use super::text::sort_paths;
use super::walk::{Emit, Grouping};
use super::{Builder, FResult, Kid};

struct FnParts {
    signature: Buffer<DocId>,
    params_index: Option<usize>,
    uses: Option<NodeId>,
    body: Option<NodeId>,
}

impl Builder<'_> {
    pub(super) fn module(&mut self) -> FResult<DocId> {
        let items = self.child_nodes(self.tree.root)?;
        let mut pieces = self.walk_items(&items)?;
        let end = self.lexed.tokens.len();
        self.leading_pieces(end, &mut pieces)?;
        self.join_pieces(pieces)
    }

    pub(super) fn item(&mut self, node: NodeId) -> FResult<DocId> {
        match self.tree.kind(node) {
            K::ImportItem | K::EffectItem => self.dotted_path(node),
            K::StructItem => self.declaration_with_members(node, K::FieldDef, Emit::Field),
            K::EnumItem => self.declaration_with_members(node, K::VariantDef, Emit::Variant),
            K::FnItem => self.fn_item(node),
            K::ConstItem => self.const_item(node),
            K::TestItem => self.test_item(node),
            K::InterfaceItem => {
                self.declaration_with_members(node, K::RequirementItem, Emit::Requirement)
            }
            K::ConformItem => self.conform_item(node),
            _ => self.verbatim(node),
        }
    }

    pub(super) fn field_def(&mut self, node: NodeId) -> FResult<DocId> {
        let mut parts = Buffer::new();
        for kid in self.kids(node)? {
            self.meter.work(1)?;
            match kid {
                Kid::Token(index) => {
                    let kind = self.kind(index);
                    if kind == T::As {
                        self.push_space(&mut parts)?;
                    }
                    self.push_token(&mut parts, index)?;
                    if matches!(kind, T::Colon | T::As) {
                        self.push_space(&mut parts)?;
                    }
                }
                Kid::Node(inner) if self.tree.kind(inner) == K::StringExpr => {
                    let doc = self.expr(inner)?;
                    parts.push(self.meter, doc)?;
                }
                Kid::Node(inner) => {
                    let doc = self.type_ref(inner)?;
                    parts.push(self.meter, doc)?;
                }
            }
        }
        self.arena.concat(parts)
    }

    pub(super) fn variant_def(&mut self, node: NodeId) -> FResult<DocId> {
        let mut parts = Buffer::new();
        let mut payload: Buffer<NodeId> = Buffer::new();
        let mut open = None;
        let mut close = None;
        for kid in self.kids(node)? {
            self.meter.work(1)?;
            match kid {
                Kid::Token(index) => match self.kind(index) {
                    T::LParen => open = Some(index),
                    T::RParen => close = Some(index),
                    // The payload list owns its own commas.
                    T::Comma => {}
                    _ => self.push_token(&mut parts, index)?,
                },
                Kid::Node(inner) => payload.push(self.meter, inner)?,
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

    pub(super) fn fn_item(&mut self, node: NodeId) -> FResult<DocId> {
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
    /// The clause, and whether it ends on a comment, which nothing may follow on its line.
    pub(super) fn uses_clause(&mut self, node: NodeId) -> FResult<(DocId, bool)> {
        // A row in a function type keeps its parentheses: they tell its comma from a parameter's.
        let parenthesised = self.has_token(node, T::LParen)?;
        let mut parts = Buffer::new();
        let mut paths: Buffer<String> = Buffer::new();
        let mut stray: Buffer<String> = Buffer::new();
        for kid in self.kids(node)? {
            self.meter.work(1)?;
            match kid {
                Kid::Token(index) if self.kind(index) == T::Uses => {
                    self.uses_keyword(index, &mut parts)?;
                }
                Kid::Token(index) => self.consume_quietly(index, &mut stray)?,
                Kid::Node(path) => {
                    let text = self.effect_path_text(path, &mut stray)?;
                    paths.push(self.meter, text)?;
                }
            }
        }
        sort_paths(self.meter, &mut paths)?;
        let mut row = self.effect_row(&paths)?;
        let mut ends_on_comment = false;
        // A comment in the row goes last: among the paths it would swallow one, and past the `)`
        // whatever follows the type, so only a bare row, which ends its line, puts it outside.
        if parenthesised {
            self.push_stray_comments(stray, &mut row)?;
            let row = self.parenthesised_row(row)?;
            parts.push(self.meter, row)?;
        } else {
            let row = self.bare_row(row)?;
            parts.push(self.meter, row)?;
            ends_on_comment = !stray.is_empty();
            self.push_stray_comments(stray, &mut parts)?;
        }
        Ok((self.arena.concat(parts)?, ends_on_comment))
    }

    /// `T`, or `T: Ord + Hash`, or `I: Iterator<Int>`.
    pub(super) fn generic_param(&mut self, node: NodeId) -> FResult<DocId> {
        let mut parts = Buffer::new();
        for kid in self.kids(node)? {
            self.meter.work(1)?;
            match kid {
                Kid::Node(bound) => {
                    let doc = self.type_ref(bound)?;
                    parts.push(self.meter, doc)?;
                }
                Kid::Token(index) => match self.kind(index) {
                    T::Colon => self.push_token_space(&mut parts, index)?,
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
    fn dotted_path(&mut self, node: NodeId) -> FResult<DocId> {
        let mut parts = Buffer::new();
        let mut previous: Option<T> = None;
        let mut pending = Buffer::from_records(self.meter, self.kids(node)?.into_iter().rev())?;
        while !pending.is_empty() {
            self.meter.work(1)?;
            match pending.pop().expect("a formatter work item") {
                Kid::Token(index) => {
                    let kind = self.kind(index);
                    let doc = self.token(index)?;
                    if previous.is_some() && kind != T::Dot && previous != Some(T::Dot) {
                        self.push_space(&mut parts)?;
                    }
                    parts.push(self.meter, doc)?;
                    previous = Some(kind);
                }
                Kid::Node(inner) => {
                    pending.extend_records(self.meter, self.kids(inner)?.into_iter().rev())?;
                }
            }
        }
        self.arena.concat(parts)
    }

    /// The `{` goes out first: deferred past the members, their comments would be collected twice.
    fn declaration_with_members(&mut self, node: NodeId, member: K, emit: Emit) -> FResult<DocId> {
        let mut head = Buffer::new();
        let mut members = Buffer::new();
        let mut close = None;
        for kid in self.kids(node)? {
            self.meter.work(1)?;
            match kid {
                Kid::Token(index) => match self.kind(index) {
                    T::LBrace => self.push_space_token(&mut head, index)?,
                    T::RBrace => close = Some(index),
                    // Separator commas belong to the members; the cursor only moves forward.
                    T::Comma => {}
                    T::Pub | T::Opaque | T::Struct | T::Enum | T::Resource | T::Interface => {
                        self.push_token_space(&mut head, index)?;
                    }
                    _ => self.push_token(&mut head, index)?,
                },
                Kid::Node(inner) if self.tree.kind(inner) == member => {
                    members.push(self.meter, inner)?;
                }
                Kid::Node(inner) => {
                    let doc = self.generic_params(inner)?;
                    head.push(self.meter, doc)?;
                }
            }
        }
        let head = self.arena.concat(head)?;
        self.walk_braced(head, close, &members, emit, false)
    }

    fn const_item(&mut self, node: NodeId) -> FResult<DocId> {
        let mut parts = Buffer::new();
        let mut seen_eq = false;
        for kid in self.kids(node)? {
            self.meter.work(1)?;
            match kid {
                Kid::Token(index) => match self.kind(index) {
                    T::Pub | T::Let | T::Colon => self.push_token_space(&mut parts, index)?,
                    T::Eq => {
                        self.push_space_token(&mut parts, index)?;
                        seen_eq = true;
                    }
                    _ => self.push_token(&mut parts, index)?,
                },
                Kid::Node(inner) if seen_eq => {
                    let value = self.expr(inner)?;
                    let inner = self.hanging(value)?;
                    let doc = self.arena.group(inner)?;
                    parts.push(self.meter, doc)?;
                }
                Kid::Node(inner) => {
                    let doc = self.type_ref(inner)?;
                    parts.push(self.meter, doc)?;
                }
            }
        }
        self.arena.concat(parts)
    }

    fn test_item(&mut self, node: NodeId) -> FResult<DocId> {
        let mut parts = Buffer::new();
        for kid in self.kids(node)? {
            self.meter.work(1)?;
            match kid {
                Kid::Token(index) => self.push_token_space(&mut parts, index)?,
                Kid::Node(inner) if self.tree.kind(inner) == K::Block => {
                    let doc = self.block(inner, false)?;
                    parts.push(self.meter, doc)?;
                }
                Kid::Node(inner) => {
                    let doc = self.expr(inner)?;
                    parts.push(self.meter, doc)?;
                    self.push_space(&mut parts)?;
                }
            }
        }
        self.arena.concat(parts)
    }

    /// `conform Type<Params> to Interface<Args> {`, then functions with a blank line between each.
    fn conform_item(&mut self, node: NodeId) -> FResult<DocId> {
        let mut head = Buffer::new();
        let mut members = Buffer::new();
        let mut close = None;
        for kid in self.kids(node)? {
            self.meter.work(1)?;
            match kid {
                Kid::Token(index) => match self.kind(index) {
                    T::LBrace => self.push_space_token(&mut head, index)?,
                    T::RBrace => close = Some(index),
                    _ => self.push_token_space(&mut head, index)?,
                },
                Kid::Node(inner) => match self.tree.kind(inner) {
                    K::FnItem => members.push(self.meter, inner)?,
                    K::ConformTarget => {
                        let doc = self.conform_target(inner)?;
                        head.push(self.meter, doc)?;
                        self.push_space(&mut head)?;
                    }
                    _ => {
                        let doc = self.type_ref(inner)?;
                        head.push(self.meter, doc)?;
                    }
                },
            }
        }
        let head = self.arena.concat(head)?;
        self.walk_braced(head, close, &members, Emit::Item, true)
    }

    fn fn_parts(&mut self, node: NodeId) -> FResult<FnParts> {
        let mut signature = Buffer::new();
        let mut params_index = None;
        let mut uses = None;
        let mut body = None;
        let mut after_fn = false;
        for kid in self.kids(node)? {
            self.meter.work(1)?;
            match kid {
                Kid::Token(index) => match self.kind(index) {
                    T::Pub => self.push_token_space(&mut signature, index)?,
                    T::Fn => {
                        self.push_token_space(&mut signature, index)?;
                        after_fn = true;
                    }
                    T::Arrow => {
                        self.push_space_token(&mut signature, index)?;
                        self.push_space(&mut signature)?;
                    }
                    _ => self.push_token(&mut signature, index)?,
                },
                Kid::Node(inner) => match self.tree.kind(inner) {
                    K::GenericParamList => {
                        let doc = self.generic_params(inner)?;
                        signature.push(self.meter, doc)?;
                    }
                    K::ParamList => {
                        params_index = Some(signature.len());
                        let doc = self.param_list_in_signature(inner)?;
                        signature.push(self.meter, doc)?;
                    }
                    K::UsesClause => uses = Some(inner),
                    K::Block => body = Some(inner),
                    _ if after_fn => {
                        let doc = self.type_ref(inner)?;
                        signature.push(self.meter, doc)?;
                    }
                    _ => {
                        let doc = self.verbatim(inner)?;
                        signature.push(self.meter, doc)?;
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
    ) -> FResult<DocId> {
        let mut forced = false;
        for (index, doc) in signature.iter().enumerate() {
            self.meter.work(1)?;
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
    ) -> FResult<DocId> {
        // A comment on the signature's line stays about the signature, not the effects.
        let same_line = self.trailing_comment_or_nil()?;
        let (uses, ends_on_comment) = self.uses_clause(clause)?;
        // A comment after the clause joins the header, wherever a newline put it.
        let (trailing, below) = match self.trailing_comment_before_break()? {
            Some(comment) if ends_on_comment => (self.arena.nil()?, Some(comment)),
            Some(comment) => (comment, None),
            None => (self.arena.nil()?, None),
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
        let tail = match below {
            Some(comment) => {
                let line_end = self.arena.hardline()?;
                self.concat([line_end, comment, tail])?
            }
            None => tail,
        };
        let group = self.concat([signature, same_line, inner, tail])?;
        self.arena.group(group)
    }

    // An own-line comment before `uses` stays: nothing after it can be commented out.
    fn uses_keyword(&mut self, index: usize, parts: &mut Buffer<DocId>) -> FResult<()> {
        let mut before = Buffer::new();
        self.collect_comments(index, &mut before)?;
        for comment in before {
            self.meter.work(1)?;
            let text = self.arena.text(comment)?;
            parts.push(self.meter, text)?;
            let line_break = self.arena.hardline()?;
            parts.push(self.meter, line_break)?;
        }
        self.push_token(parts, index)
    }

    fn effect_path_text(&mut self, path: NodeId, stray: &mut Buffer<String>) -> FResult<String> {
        let mut text = String::new();
        let mut text_capacity = 0;
        for kid in self.kids(path)? {
            self.meter.work(1)?;
            if let Kid::Token(index) = kid {
                self.consume_quietly(index, stray)?;
                append_text(
                    self.meter,
                    &mut text,
                    &mut text_capacity,
                    self.token_text(index),
                )?;
            }
        }
        Ok(text)
    }

    fn effect_row(&mut self, paths: &[String]) -> FResult<Buffer<DocId>> {
        let mut row = Buffer::new();
        for (index, path) in paths.iter().enumerate() {
            self.meter.work(1)?;
            let text = self.arena.text(path)?;
            if index == 0 {
                row.push(self.meter, text)?;
            } else {
                let comma = self.arena.text(",")?;
                let line = self.arena.line()?;
                let entry = self.concat([comma, line, text])?;
                row.push(self.meter, entry)?;
            }
        }
        Ok(row)
    }

    fn push_stray_comments(
        &mut self,
        stray: Buffer<String>,
        parts: &mut Buffer<DocId>,
    ) -> FResult<()> {
        for (index, comment) in stray.into_iter().enumerate() {
            self.meter.work(1)?;
            let lead = if index == 0 {
                self.arena.soft_space()?
            } else {
                self.arena.hardline()?
            };
            let text = self.arena.text(comment)?;
            parts.push(self.meter, lead)?;
            parts.push(self.meter, text)?;
            let line_break = self.arena.break_parent()?;
            parts.push(self.meter, line_break)?;
        }
        Ok(())
    }

    fn generic_params(&mut self, node: NodeId) -> FResult<DocId> {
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
    fn conform_target(&mut self, node: NodeId) -> FResult<DocId> {
        let mut parts = Buffer::new();
        for kid in self.kids(node)? {
            self.meter.work(1)?;
            let doc = match kid {
                Kid::Token(index) => self.token(index)?,
                Kid::Node(inner) => self.generic_params(inner)?,
            };
            parts.push(self.meter, doc)?;
        }
        self.arena.concat(parts)
    }

    /// No group: in one, measuring stops at the next break and the return type breaks instead.
    fn param_list_in_signature(&mut self, node: NodeId) -> FResult<DocId> {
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

    fn parenthesised_row(&mut self, row: Buffer<DocId>) -> FResult<DocId> {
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
    fn bare_row(&mut self, mut row: Buffer<DocId>) -> FResult<DocId> {
        if row.is_empty() {
            return self.arena.text(" ");
        }
        let space = self.arena.text(" ")?;
        let head = row.remove(self.meter, 0)?;
        let rest = self.arena.concat(row)?;
        let rest = self.arena.indent(rest)?;
        let all = self.concat([space, head, rest])?;
        self.arena.group(all)
    }
}
