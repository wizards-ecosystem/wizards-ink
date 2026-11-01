//! `wzi fmt`: one canonical style, no options, re-emitted from the lossless syntax tree.
//! Only comments and blank lines carry over; a byte-order mark goes and line endings become LF.

mod buffer;
mod control;
mod doc;
mod expressions;
mod sequence;
mod text;
mod types;
mod verify;
mod walk;

use std::fmt;

use crate::RootDatabase;
use crate::compiler_control::materialize::{
    Budget, RetirementPermit, append_text, copy_owned_text, copy_text, text_eq,
};
use crate::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use crate::db::SourceFile;
use crate::db::phase::scan;
use crate::diagnostics::Diagnostic;
use crate::syntax::kind::NodeKind as K;
use crate::syntax::lexer::Lexed;
use crate::syntax::parser::Parsed;
use crate::syntax::token::TokenKind as T;
use crate::syntax::tree::{Child, NodeId, SyntaxTree, is_trivia};

use buffer::Buffer;
use doc::{Arena, DocId};
use text::{flatten, normalize_line_endings, sort_paths};
use verify::{find_node, option_path_inner, semantic_optional_inner, verify};

/// The one column limit. Not configurable: see docs/design/tooling.md.
pub const MAX_WIDTH: usize = 90;

/// A width nothing reaches, kept below `usize::MAX` because rendering subtracts in `i64`.
const FLAT_WIDTH: usize = 1 << 24;

type FResult<T> = Result<T, CompilerError>;

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum FormatError {
    Diagnostics(Vec<Diagnostic>),
    Compiler(CompilerError),
}

impl From<CompilerError> for FormatError {
    fn from(error: CompilerError) -> Self {
        Self::Compiler(error)
    }
}

impl fmt::Display for FormatError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Diagnostics(diagnostics) => write!(
                formatter,
                "source cannot be formatted ({} diagnostics)",
                diagnostics.len()
            ),
            Self::Compiler(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for FormatError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Diagnostics(_) => None,
            Self::Compiler(error) => Some(error),
        }
    }
}

enum Kid {
    Token(usize),
    Node(NodeId),
}

struct Comment {
    text: String,
    own_line: bool,
    blank_before: bool,
}

struct Gap {
    comments: Buffer<Comment>,
    /// Newlines between the last comment (or the previous token) and the target.
    newlines: usize,
}

struct Piece {
    doc: DocId,
    blank_before: bool,
}

struct Builder<'meter> {
    meter: &'meter dyn Budget,
    source: &'meter str,
    lexed: &'meter Lexed,
    tree: &'meter SyntaxTree,
    arena: Arena<'meter>,
    cursor: usize,
    emitted_any: bool,
    /// Whether layout is inside a string hole, where match arms take commas instead of lines.
    in_hole: bool,
    pending: Buffer<walk::Continuation<'meter>>,
    completed: Buffer<walk::Built>,
}

impl<'meter> Builder<'meter> {
    fn kind(&self, index: usize) -> T {
        self.lexed.tokens[index].kind
    }

    fn token_text(&self, index: usize) -> &'meter str {
        self.lexed.tokens[index].span.text(self.source)
    }

    /// Significant children in source order; layout is regenerated, not copied.
    fn kids(&self, node: NodeId) -> FResult<Buffer<Kid>> {
        let mut kids = Buffer::new();
        for child in &self.tree.node(node).children {
            self.meter.work(1)?;
            let kid = match child {
                Child::Token(index) => {
                    let kind = self.kind(*index as usize);
                    if is_trivia(kind) || matches!(kind, T::Newline | T::Eof) {
                        continue;
                    }
                    Kid::Token(*index as usize)
                }
                Child::Node(node) => Kid::Node(*node),
            };
            kids.push(self.meter, kid)?;
        }
        Ok(kids)
    }

    fn node_of(&self, node: NodeId, kind: K) -> FResult<Option<NodeId>> {
        find_node(self.meter, self.tree, node, |found| found == kind)
    }

    fn child_nodes(&self, node: NodeId) -> FResult<Buffer<NodeId>> {
        let mut nodes = Buffer::new();
        for child in &self.tree.node(node).children {
            self.meter.work(1)?;
            if let Child::Node(child) = child {
                nodes.push(self.meter, *child)?;
            }
        }
        Ok(nodes)
    }

    fn closing_doc(&mut self, close: Option<usize>) -> FResult<DocId> {
        if let Some(close) = close
            && let Some(doc) = self.closing_comments(close)?
        {
            return Ok(doc);
        }
        self.arena.nil()
    }

    fn token_or(&mut self, index: Option<usize>, default: Option<&str>) -> FResult<DocId> {
        match index {
            Some(index) => self.token(index),
            None => match default {
                Some(text) => self.arena.text(text),
                None => self.arena.nil(),
            },
        }
    }

    fn leading_doc(&mut self, child: NodeId) -> FResult<DocId> {
        match self.first_token(child)? {
            Some(index) => self.gap_doc(index),
            None => self.arena.nil(),
        }
    }

    fn first_token(&self, node: NodeId) -> FResult<Option<usize>> {
        Ok({
            let mut pending = Buffer::from_records(self.meter, [Child::Node(node)])?;
            while !pending.is_empty() {
                self.meter.work(1)?;
                let child = pending.pop().expect("a formatter work item");
                match child {
                    Child::Token(token) => {
                        let kind = self.kind(token as usize);
                        if !is_trivia(kind) && kind != T::Newline && kind != T::Eof {
                            return Ok(Some(token as usize));
                        }
                    }
                    Child::Node(inner) => pending.extend_records(
                        self.meter,
                        self.tree.node(inner).children.iter().rev().copied(),
                    )?,
                }
            }
            None
        })
    }

    /// Consumes raw tokens up to `target`, collecting the comments and blank lines between.
    fn gap(&mut self, target: usize) -> FResult<Gap> {
        Ok({
            let mut comments = Buffer::new();
            let mut newlines = 0usize;
            while self.cursor < target {
                self.meter.work(1)?;
                let index = self.cursor;
                self.cursor += 1;
                match self.kind(index) {
                    T::Newline => newlines += 1,
                    T::Comment | T::DocComment => {
                        comments.push_record(
                            self.meter,
                            Comment {
                                text: copy_text(
                                    self.meter,
                                    scan::trim_end(self.meter, self.token_text(index))?,
                                )?,
                                own_line: newlines > 0 || !self.emitted_any,
                                blank_before: newlines >= 2,
                            },
                        )?;
                        newlines = 0;
                    }
                    _ => {}
                }
            }
            Gap { comments, newlines }
        })
    }

    fn token(&mut self, index: usize) -> FResult<DocId> {
        Ok({
            self.meter.work(1)?;
            let leading = self.gap_doc(index)?;
            // Never rewind: re-collecting would duplicate comments already consumed.
            self.cursor = self.cursor.max(index + 1);
            self.emitted_any = true;
            let text = self.token_text(index);
            let doc = self.arena.text(text)?;
            self.arena
                .concat(Buffer::from_iter(self.meter, [leading, doc])?)?
        })
    }

    /// Consumes a token the caller re-emits canonically, keeping the comments in front of it.
    fn skip(&mut self, index: usize) -> FResult<DocId> {
        Ok({
            self.meter.work(1)?;
            let leading = self.gap_doc(index)?;
            // Never rewind: re-collecting would duplicate comments already consumed.
            self.cursor = self.cursor.max(index + 1);
            self.emitted_any = true;
            leading
        })
    }

    /// Comments mid-construct; the output line decides on a space or a break, so layout does.
    fn gap_doc(&mut self, target: usize) -> FResult<DocId> {
        Ok({
            let gap = self.gap(target)?;
            self.comment_docs(gap)?
        })
    }

    fn comment_docs(&mut self, gap: Gap) -> FResult<DocId> {
        Ok({
            if gap.comments.is_empty() {
                return self.arena.nil();
            }
            let mut parts = Buffer::new();
            for comment in gap.comments {
                self.meter.work(1)?;
                if comment.own_line {
                    if comment.blank_before {
                        let blank = self.arena.blank()?;
                        parts.push(self.meter, blank)?;
                    } else {
                        let line_break = self.arena.hardline()?;
                        parts.push(self.meter, line_break)?;
                    }
                } else {
                    let space = self.arena.soft_space()?;
                    parts.push(self.meter, space)?;
                }
                let text = self.arena.text(comment.text)?;
                let line_end = self.arena.hardline()?;
                parts.push(self.meter, text)?;
                parts.push(self.meter, line_end)?;
            }
            self.arena.concat(parts)?
        })
    }

    /// Comments before a closing delimiter, or `None`, which tells `( // note )` from `()`.
    fn closing_comments(&mut self, target: usize) -> FResult<Option<DocId>> {
        Ok({
            let gap = self.gap(target)?;
            if gap.comments.is_empty() {
                return Ok(None);
            }
            let mut parts = Buffer::new();
            for comment in gap.comments {
                self.meter.work(1)?;
                let line_break = if comment.blank_before {
                    self.arena.blank()?
                } else {
                    self.arena.hardline()?
                };
                let text = self.arena.text(comment.text)?;
                parts.push(self.meter, line_break)?;
                parts.push(self.meter, text)?;
            }
            Some(self.arena.concat(parts)?)
        })
    }

    fn leading_pieces(&mut self, target: usize, pieces: &mut Buffer<Piece>) -> FResult<usize> {
        Ok({
            let gap = self.gap(target)?;
            for comment in gap.comments {
                self.meter.work(1)?;
                let text = self.arena.text(comment.text)?;
                // A comment runs to the end of its line, so what holds one cannot measure as flat.
                let line_break = self.arena.break_parent()?;
                let doc = self
                    .arena
                    .concat(Buffer::from_iter(self.meter, [text, line_break])?)?;
                pieces.push_record(
                    self.meter,
                    Piece {
                        doc,
                        blank_before: comment.blank_before,
                    },
                )?;
            }
            gap.newlines
        })
    }

    /// A same-line comment and the end of its line, so nothing a caller emits next lands inside it.
    fn trailing_comment(&mut self) -> FResult<Option<DocId>> {
        Ok({
            let Some(comment) = self.trailing_comment_before_break()? else {
                return Ok(None);
            };
            let line_end = self.arena.hardline()?;
            Some(
                self.arena
                    .concat(Buffer::from_iter(self.meter, [comment, line_end])?)?,
            )
        })
    }

    /// The same comment, for a caller about to break the line: ending it twice leaves a blank one.
    fn trailing_comment_before_break(&mut self) -> FResult<Option<DocId>> {
        let mut index = self.cursor;
        let mut passed_comma = false;
        loop {
            self.meter.work(1)?;
            match self.lexed.tokens.get(index).map(|token| token.kind) {
                Some(T::Whitespace) => index += 1,
                Some(T::Comma) if !passed_comma => {
                    passed_comma = true;
                    index += 1;
                }
                Some(T::Comment) | Some(T::DocComment) => {
                    let text = copy_text(
                        self.meter,
                        scan::trim_end(self.meter, self.token_text(index))?,
                    )?;
                    self.cursor = index + 1;
                    let space = self.arena.soft_space()?;
                    let text = self.arena.text(text)?;
                    let line_break = self.arena.break_parent()?;
                    return Ok(Some(self.arena.concat(Buffer::from_iter(
                        self.meter,
                        [space, text, line_break],
                    )?)?));
                }
                _ => return Ok(None),
            }
        }
    }

    fn join_pieces(&mut self, pieces: Buffer<Piece>) -> FResult<DocId> {
        Ok({
            let mut parts = Buffer::new();
            for (index, piece) in pieces.into_iter().enumerate() {
                self.meter.work(1)?;
                if index > 0 {
                    let separator = if piece.blank_before {
                        self.arena.blank()?
                    } else {
                        self.arena.hardline()?
                    };
                    parts.push(self.meter, separator)?;
                }
                parts.push(self.meter, piece.doc)?;
            }
            self.arena.concat(parts)?
        })
    }

    /// `tail_flag` marks the final element as a block's value-producing tail.
    fn sequence(
        &mut self,
        elements: &[NodeId],
        emit: walk::Emit,
        blank_between: bool,
        tail_flag: bool,
    ) -> FResult<Buffer<Piece>> {
        self.walk_sequence(elements, emit, blank_between, tail_flag)
    }

    fn module(&mut self) -> FResult<DocId> {
        Ok({
            let root = self.tree.root;
            let items = self.child_nodes(root)?;
            let mut pieces = self.sequence(&items, walk::Emit::Item, true, false)?;
            let end = self.lexed.tokens.len();
            self.leading_pieces(end, &mut pieces)?;
            self.join_pieces(pieces)?
        })
    }

    fn item(&mut self, node: NodeId, _tail: bool) -> FResult<DocId> {
        Ok({
            match self.tree.kind(node) {
                K::ImportItem | K::EffectItem => self.dotted_path(node)?,
                K::StructItem => self.struct_item(node)?,
                K::EnumItem => self.enum_item(node)?,
                K::FnItem => self.fn_item(node)?,
                K::ConstItem => self.const_item(node)?,
                K::TestItem => self.test_item(node)?,
                K::InterfaceItem => self.interface_item(node)?,
                K::ConformItem => self.conform_item(node)?,
                _ => self.verbatim(node)?,
            }
        })
    }

    /// `import std.fs`, `pub effect fs.read`: keywords spaced, dots flush.
    fn dotted_path(&mut self, node: NodeId) -> FResult<DocId> {
        Ok({
            let mut parts = Buffer::new();
            let mut previous: Option<T> = None;
            self.dotted_path_into(node, &mut parts, &mut previous)?;
            self.arena.concat(parts)?
        })
    }

    fn dotted_path_into(
        &mut self,
        node: NodeId,
        parts: &mut Buffer<DocId>,
        previous: &mut Option<T>,
    ) -> FResult<()> {
        let mut pending = Buffer::from_records(self.meter, self.kids(node)?.into_iter().rev())?;
        while !pending.is_empty() {
            self.meter.work(1)?;
            let kid = pending.pop().expect("a formatter work item");
            match kid {
                Kid::Token(index) => {
                    let kind = self.kind(index);
                    let doc = self.token(index)?;
                    if previous.is_some() && kind != T::Dot && *previous != Some(T::Dot) {
                        let space = self.arena.text(" ")?;
                        parts.push(self.meter, space)?;
                    }
                    parts.push(self.meter, doc)?;
                    *previous = Some(kind);
                }
                Kid::Node(inner) => {
                    pending.extend_records(self.meter, self.kids(inner)?.into_iter().rev())?
                }
            }
        }
        Ok(())
    }

    fn struct_item(&mut self, node: NodeId) -> FResult<DocId> {
        self.declaration_with_members(node, K::FieldDef, walk::Emit::Field)
    }

    /// `struct`/`enum`: a header, then newline-separated members in braces.
    /// The `{` goes out first: deferred past the members, their comments would be collected twice.
    fn declaration_with_members(
        &mut self,
        node: NodeId,
        member: K,
        emit: walk::Emit,
    ) -> FResult<DocId> {
        Ok({
            let mut head = Buffer::new();
            let mut members = Buffer::new();
            let mut close = None;
            for kid in self.kids(node)? {
                self.meter.work(1)?;
                match kid {
                    Kid::Token(index) => match self.kind(index) {
                        T::LBrace => {
                            let space = self.arena.text(" ")?;
                            head.push(self.meter, space)?;
                            let doc = self.token(index)?;
                            head.push(self.meter, doc)?;
                        }
                        T::RBrace => close = Some(index),
                        // Separator commas belong to the members; the cursor only moves forward.
                        T::Comma => {}
                        T::Pub | T::Opaque | T::Struct | T::Enum | T::Resource | T::Interface => {
                            let doc = self.token(index)?;
                            head.push(self.meter, doc)?;
                            let space = self.arena.text(" ")?;
                            head.push(self.meter, space)?;
                        }
                        _ => {
                            let doc = self.token(index)?;
                            head.push(self.meter, doc)?;
                        }
                    },
                    Kid::Node(inner) if self.tree.kind(inner) == member => {
                        members.push(self.meter, inner)?
                    }
                    Kid::Node(inner) => {
                        let doc = self.generic_params(inner)?;
                        head.push(self.meter, doc)?;
                    }
                }
            }
            let head = self.arena.concat(head)?;
            self.braced_block(head, close, &members, emit, false)?
        })
    }

    fn interface_item(&mut self, node: NodeId) -> FResult<DocId> {
        self.declaration_with_members(node, K::RequirementItem, walk::Emit::Requirement)
    }

    /// `conform Type<Params> to Interface<Args> {`, then functions with a blank line between each.
    fn conform_item(&mut self, node: NodeId) -> FResult<DocId> {
        Ok({
            let mut head = Buffer::new();
            let mut members = Buffer::new();
            let mut close = None;
            for kid in self.kids(node)? {
                self.meter.work(1)?;
                match kid {
                    Kid::Token(index) => match self.kind(index) {
                        T::LBrace => {
                            let space = self.arena.text(" ")?;
                            head.push(self.meter, space)?;
                            let doc = self.token(index)?;
                            head.push(self.meter, doc)?;
                        }
                        T::RBrace => close = Some(index),
                        _ => {
                            let doc = self.token(index)?;
                            head.push(self.meter, doc)?;
                            let space = self.arena.text(" ")?;
                            head.push(self.meter, space)?;
                        }
                    },
                    Kid::Node(inner) => match self.tree.kind(inner) {
                        K::FnItem => members.push(self.meter, inner)?,
                        K::ConformTarget => {
                            let doc = self.conform_target(inner)?;
                            head.push(self.meter, doc)?;
                            let space = self.arena.text(" ")?;
                            head.push(self.meter, space)?;
                        }
                        _ => {
                            let doc = self.type_ref(inner)?;
                            head.push(self.meter, doc)?;
                        }
                    },
                }
            }
            let head = self.arena.concat(head)?;
            self.braced_block(head, close, &members, walk::Emit::Item, true)?
        })
    }

    /// `Pair<T: Describe>`: the conforming type's path, flush, and its parameters.
    fn conform_target(&mut self, node: NodeId) -> FResult<DocId> {
        Ok({
            let mut parts = Buffer::new();
            for kid in self.kids(node)? {
                self.meter.work(1)?;
                let doc = match kid {
                    Kid::Token(index) => self.token(index)?,
                    Kid::Node(inner) => self.generic_params(inner)?,
                };
                parts.push(self.meter, doc)?;
            }
            self.arena.concat(parts)?
        })
    }

    fn field_def(&mut self, node: NodeId, _tail: bool) -> FResult<DocId> {
        Ok({
            let mut parts = Buffer::new();
            for kid in self.kids(node)? {
                self.meter.work(1)?;
                match kid {
                    Kid::Token(index) => {
                        let kind = self.kind(index);
                        if kind == T::As {
                            let space = self.arena.text(" ")?;
                            parts.push(self.meter, space)?;
                        }
                        let doc = self.token(index)?;
                        parts.push(self.meter, doc)?;
                        if matches!(kind, T::Colon | T::As) {
                            let space = self.arena.text(" ")?;
                            parts.push(self.meter, space)?;
                        }
                    }
                    Kid::Node(inner) if self.tree.kind(inner) == K::StringExpr => {
                        let doc = self.expr(inner, false)?;
                        parts.push(self.meter, doc)?;
                    }
                    Kid::Node(inner) => {
                        let doc = self.type_ref(inner)?;
                        parts.push(self.meter, doc)?;
                    }
                }
            }
            self.arena.concat(parts)?
        })
    }

    fn enum_item(&mut self, node: NodeId) -> FResult<DocId> {
        self.declaration_with_members(node, K::VariantDef, walk::Emit::Variant)
    }

    fn variant_def(&mut self, node: NodeId, _tail: bool) -> FResult<DocId> {
        Ok({
            let kids = self.kids(node)?;
            let mut parts = Buffer::new();
            let mut payload: Buffer<NodeId> = Buffer::new();
            let mut open = None;
            let mut close = None;
            for kid in kids {
                self.meter.work(1)?;
                match kid {
                    Kid::Token(index) => match self.kind(index) {
                        T::LParen => open = Some(index),
                        T::RParen => close = Some(index),
                        // The payload list owns its own commas.
                        T::Comma => {}
                        _ => {
                            let doc = self.token(index)?;
                            parts.push(self.meter, doc)?;
                        }
                    },
                    Kid::Node(inner) => payload.push(self.meter, inner)?,
                }
            }
            let name = self.arena.concat(parts)?;
            if open.is_none() {
                return Ok(name);
            }
            let list = self.comma_list(
                Delimiters::parens(open, close),
                &payload,
                walk::Emit::Payload,
            )?;
            self.arena
                .concat(Buffer::from_iter(self.meter, [name, list])?)?
        })
    }

    fn fn_item(&mut self, node: NodeId) -> FResult<DocId> {
        Ok({
            let mut signature = Buffer::new();
            let mut params_at = None;
            let mut uses = None;
            let mut body = None;
            let mut after_fn = false;
            for kid in self.kids(node)? {
                self.meter.work(1)?;
                match kid {
                    Kid::Token(index) => match self.kind(index) {
                        T::Pub => {
                            let doc = self.token(index)?;
                            signature.push(self.meter, doc)?;
                            let space = self.arena.text(" ")?;
                            signature.push(self.meter, space)?;
                        }
                        T::Fn => {
                            let doc = self.token(index)?;
                            signature.push(self.meter, doc)?;
                            let space = self.arena.text(" ")?;
                            signature.push(self.meter, space)?;
                            after_fn = true;
                        }
                        T::Arrow => {
                            let space = self.arena.text(" ")?;
                            signature.push(self.meter, space)?;
                            let doc = self.token(index)?;
                            signature.push(self.meter, doc)?;
                            let space = self.arena.text(" ")?;
                            signature.push(self.meter, space)?;
                        }
                        _ => {
                            let doc = self.token(index)?;
                            signature.push(self.meter, doc)?;
                        }
                    },
                    Kid::Node(inner) => match self.tree.kind(inner) {
                        K::GenericParamList => {
                            let doc = self.generic_params(inner)?;
                            signature.push(self.meter, doc)?;
                        }
                        K::ParamList => {
                            params_at = Some(signature.len());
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
            // One group breaks at the parameters; if something else must break, they decide alone.
            let mut forced = false;
            for (index, doc) in signature.iter().enumerate() {
                self.meter.work(1)?;
                if Some(index) != params_at && self.arena.must_break(*doc) {
                    forced = true;
                    break;
                }
            }
            let signature = match params_at.filter(|_| forced) {
                Some(params_index) => {
                    signature[params_index] = self.arena.group(signature[params_index])?;
                    self.arena.concat(signature)?
                }
                None => {
                    let all = self.arena.concat(signature)?;
                    self.arena.group(all)?
                }
            };
            let head = match uses {
                Some(clause) => {
                    // A comment on the signature's line stays about the signature, not the effects.
                    let same_line = match self.trailing_comment_before_break()? {
                        Some(doc) => doc,
                        None => self.arena.nil()?,
                    };
                    let uses_doc = self.uses_clause(clause)?;
                    // A comment after the clause joins the header, wherever a newline put it.
                    let trailing = match self.trailing_comment_before_break()? {
                        Some(doc) => doc,
                        None => self.arena.nil()?,
                    };
                    let line = self.arena.line()?;
                    let inner = self
                        .arena
                        .concat(Buffer::from_iter(self.meter, [line, uses_doc, trailing])?)?;
                    let inner = self.arena.indent(inner)?;
                    // A requirement has no body, so no break is owed after the clause.
                    let tail = if body.is_some() {
                        self.arena.line()?
                    } else {
                        self.arena.nil()?
                    };
                    let group = self.arena.concat(Buffer::from_iter(
                        self.meter,
                        [signature, same_line, inner, tail],
                    )?)?;
                    self.arena.group(group)?
                }
                None if body.is_none() => signature,
                None => {
                    let space = self.arena.text(" ")?;
                    self.arena
                        .concat(Buffer::from_iter(self.meter, [signature, space])?)?
                }
            };
            let block = match body {
                Some(block) => self.block(block, false, true)?,
                None => self.arena.nil()?,
            };
            self.arena
                .concat(Buffer::from_iter(self.meter, [head, block])?)?
        })
    }

    /// Effects are sorted, so `wzi fmt` and `wzi fix` spell one set alike (docs/design/effects.md).
    fn uses_clause(&mut self, node: NodeId) -> FResult<DocId> {
        Ok({
            // A row in a function type keeps its parentheses: they tell its comma from a parameter's.
            let parenthesised = self
                .kids(node)?
                .find_map(self.meter, |kid| {
                    matches!(kid, Kid::Token(index) if self.kind(*index) == T::LParen).then_some(())
                })?
                .is_some();
            let mut parts = Buffer::new();
            let mut paths: Buffer<String> = Buffer::new();
            let mut stray: Buffer<String> = Buffer::new();
            for kid in self.kids(node)? {
                self.meter.work(1)?;
                match kid {
                    Kid::Token(index) => match self.kind(index) {
                        T::Uses => {
                            // An own-line comment before `uses` stays: nothing after it can be commented out.
                            let mut before = Buffer::new();
                            self.collect_comments(index, &mut before)?;
                            for comment in before {
                                self.meter.work(1)?;
                                let text = self.arena.text(comment)?;
                                parts.push(self.meter, text)?;
                                let line_break = self.arena.hardline()?;
                                parts.push(self.meter, line_break)?;
                            }
                            let doc = self.token(index)?;
                            parts.push(self.meter, doc)?;
                        }
                        _ => self.consume_quietly(index, &mut stray)?,
                    },
                    Kid::Node(path) => {
                        let mut text = String::new();
                        let mut text_capacity = 0;
                        for kid in self.kids(path)? {
                            self.meter.work(1)?;
                            if let Kid::Token(index) = kid {
                                self.collect_comments(index, &mut stray)?;
                                self.cursor = self.cursor.max(index + 1);
                                self.emitted_any = true;
                                append_text(
                                    self.meter,
                                    &mut text,
                                    &mut text_capacity,
                                    self.token_text(index),
                                )?;
                            }
                        }
                        paths.push(self.meter, text)?;
                    }
                }
            }
            sort_paths(self.meter, &mut paths)?;
            let rendered = if paths.is_empty() {
                self.arena.text(if parenthesised { " ()" } else { " " })?
            } else {
                let mut row: Buffer<DocId> = Buffer::new();
                for (index, path) in paths.iter().enumerate() {
                    self.meter.work(1)?;
                    let text = self.arena.text(path)?;
                    if index == 0 {
                        row.push(self.meter, text)?;
                    } else {
                        let comma = self.arena.text(",")?;
                        let line = self.arena.line()?;
                        row.push(
                            self.meter,
                            self.arena
                                .concat(Buffer::from_iter(self.meter, [comma, line, text])?)?,
                        )?;
                    }
                }
                if parenthesised {
                    let row = self.arena.concat(row)?;
                    let open = self.arena.text(" (")?;
                    let softline = self.arena.softline()?;
                    let inner = self
                        .arena
                        .concat(Buffer::from_iter(self.meter, [softline, row])?)?;
                    let inner = self.arena.indent(inner)?;
                    let softline = self.arena.softline()?;
                    let close = self.arena.text(")")?;
                    let all = self.arena.concat(Buffer::from_iter(
                        self.meter,
                        [open, inner, softline, close],
                    )?)?;
                    self.arena.group(all)?
                } else {
                    // Spec 01: a line continues after a comma, not after `uses`, so the first path stays.
                    let space = self.arena.text(" ")?;
                    let head = row.remove(self.meter, 0)?;
                    let rest = self.arena.concat(row)?;
                    let rest = self.arena.indent(rest)?;
                    let all = self
                        .arena
                        .concat(Buffer::from_iter(self.meter, [space, head, rest])?)?;
                    self.arena.group(all)?
                }
            };
            parts.push(self.meter, rendered)?;
            // A comment inside the row goes after it: in the middle it would swallow the clause.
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
            self.arena.concat(parts)?
        })
    }

    fn collect_comments(&mut self, target: usize, comments: &mut Buffer<String>) -> FResult<()> {
        let gap = self.gap(target)?;
        comments.extend(
            self.meter,
            gap.comments.into_iter().map(|comment| comment.text),
        )?;
        Ok(())
    }

    fn consume_quietly(&mut self, index: usize, comments: &mut Buffer<String>) -> FResult<()> {
        self.collect_comments(index, comments)?;
        self.cursor = self.cursor.max(index + 1);
        self.emitted_any = true;
        Ok(())
    }

    fn const_item(&mut self, node: NodeId) -> FResult<DocId> {
        Ok({
            let mut parts = Buffer::new();
            let mut seen_eq = false;
            for kid in self.kids(node)? {
                self.meter.work(1)?;
                match kid {
                    Kid::Token(index) => match self.kind(index) {
                        T::Pub | T::Let => {
                            let doc = self.token(index)?;
                            parts.push(self.meter, doc)?;
                            let space = self.arena.text(" ")?;
                            parts.push(self.meter, space)?;
                        }
                        T::Colon => {
                            let doc = self.token(index)?;
                            parts.push(self.meter, doc)?;
                            let space = self.arena.text(" ")?;
                            parts.push(self.meter, space)?;
                        }
                        T::Eq => {
                            let space = self.arena.text(" ")?;
                            parts.push(self.meter, space)?;
                            let doc = self.token(index)?;
                            parts.push(self.meter, doc)?;
                            seen_eq = true;
                        }
                        _ => {
                            let doc = self.token(index)?;
                            parts.push(self.meter, doc)?;
                        }
                    },
                    Kid::Node(inner) => {
                        if seen_eq {
                            let value = self.expr(inner, false)?;
                            let line = self.arena.line()?;
                            let inner = self
                                .arena
                                .concat(Buffer::from_iter(self.meter, [line, value])?)?;
                            let inner = self.arena.indent(inner)?;
                            let doc = self.arena.group(inner)?;
                            parts.push(self.meter, doc)?;
                        } else {
                            let doc = self.type_ref(inner)?;
                            parts.push(self.meter, doc)?;
                        }
                    }
                }
            }
            self.arena.concat(parts)?
        })
    }

    fn test_item(&mut self, node: NodeId) -> FResult<DocId> {
        Ok({
            let mut parts = Buffer::new();
            for kid in self.kids(node)? {
                self.meter.work(1)?;
                match kid {
                    Kid::Token(index) => {
                        let doc = self.token(index)?;
                        parts.push(self.meter, doc)?;
                        let space = self.arena.text(" ")?;
                        parts.push(self.meter, space)?;
                    }
                    Kid::Node(inner) => match self.tree.kind(inner) {
                        K::Block => {
                            let doc = self.block(inner, false, false)?;
                            parts.push(self.meter, doc)?;
                        }
                        _ => {
                            let doc = self.expr(inner, false)?;
                            parts.push(self.meter, doc)?;
                            let space = self.arena.text(" ")?;
                            parts.push(self.meter, space)?;
                        }
                    },
                }
            }
            self.arena.concat(parts)?
        })
    }

    fn generic_params(&mut self, node: NodeId) -> FResult<DocId> {
        Ok({
            let (open, close, params) = self.split_delimited(node)?;
            self.comma_list(
                Delimiters::angles(open, close),
                &params,
                walk::Emit::GenericParam,
            )?
        })
    }

    /// `T`, or `T: Ord + Hash`, or `I: Iterator<Int>`.
    fn generic_param(&mut self, node: NodeId) -> FResult<DocId> {
        Ok({
            let mut parts = Buffer::new();
            for kid in self.kids(node)? {
                self.meter.work(1)?;
                let index = match kid {
                    Kid::Token(index) => index,
                    Kid::Node(bound) => {
                        let doc = self.type_ref(bound)?;
                        parts.push(self.meter, doc)?;
                        continue;
                    }
                };
                match self.kind(index) {
                    T::Colon => {
                        let doc = self.token(index)?;
                        parts.push(self.meter, doc)?;
                        let space = self.arena.text(" ")?;
                        parts.push(self.meter, space)?;
                    }
                    T::Plus => {
                        let space = self.arena.text(" ")?;
                        parts.push(self.meter, space)?;
                        let doc = self.token(index)?;
                        parts.push(self.meter, doc)?;
                        let space = self.arena.text(" ")?;
                        parts.push(self.meter, space)?;
                    }
                    _ => {
                        let doc = self.token(index)?;
                        parts.push(self.meter, doc)?;
                    }
                }
            }
            self.arena.concat(parts)?
        })
    }

    /// `head` + `{ ... }` around newline-separated members.
    fn braced_block(
        &mut self,
        head: DocId,
        close: Option<usize>,
        elements: &[NodeId],
        emit: walk::Emit,
        blank_between: bool,
    ) -> FResult<DocId> {
        self.walk_braced(head, close, elements, emit, blank_between)
    }

    /// `inline_allowed` permits `{ expr }` on one line for a single expression statement that fits;
    /// `value_tail` makes the final expression the block's value, so an `if` there is an expression.
    fn block(&mut self, node: NodeId, inline_allowed: bool, value_tail: bool) -> FResult<DocId> {
        self.walk(
            node,
            walk::Emit::Block(inline_allowed, value_tail, walk::Grouping::Grouped),
        )
    }

    /// Whether a statement is a control-flow form that always takes its own lines.
    fn statement_is_control(&self, node: NodeId) -> FResult<bool> {
        Ok({
            let Some(Kid::Node(inner)) = self.kids(node)?.into_iter().next() else {
                return Ok(false);
            };
            matches!(
                self.tree.kind(inner),
                K::MatchExpr | K::Block | K::ForStmt | K::WhileStmt | K::LoopStmt | K::IfExpr
            )
        })
    }

    /// Whether a value carries its own break points, so `=` needs none; a prefix defers to its operand.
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

    fn expr(&mut self, node: NodeId, statement: bool) -> FResult<DocId> {
        self.walk(node, walk::Emit::Expr(statement))
    }

    fn tokens_flush(&mut self, node: NodeId) -> FResult<DocId> {
        Ok({
            let mut parts = Buffer::new();
            for kid in self.kids(node)? {
                self.meter.work(1)?;
                match kid {
                    Kid::Token(index) => {
                        let doc = self.token(index)?;
                        parts.push(self.meter, doc)?;
                    }
                    Kid::Node(inner) => {
                        let doc = self.verbatim(inner)?;
                        parts.push(self.meter, doc)?;
                    }
                }
            }
            self.arena.concat(parts)?
        })
    }

    /// A signature's parameters without a group of their own: in one, measuring stops at the first
    /// later break, so the list would report that it fits and the return type would break instead.
    fn param_list_in_signature(&mut self, node: NodeId) -> FResult<DocId> {
        Ok({
            let (open, close, params) = self.split_delimited(node)?;
            self.comma_list_inner(Delimiters::parens(open, close), &params, walk::Emit::Param)?
        })
    }

    fn last_token(&self, node: NodeId) -> FResult<Option<usize>> {
        Ok({
            let mut pending = Buffer::from_records(self.meter, [Child::Node(node)])?;
            while !pending.is_empty() {
                self.meter.work(1)?;
                let child = pending.pop().expect("a formatter work item");
                match child {
                    Child::Token(token) => {
                        let kind = self.kind(token as usize);
                        if !is_trivia(kind) && kind != T::Newline && kind != T::Eof {
                            return Ok(Some(token as usize));
                        }
                    }
                    Child::Node(inner) => pending.extend_records(
                        self.meter,
                        self.tree.node(inner).children.iter().copied(),
                    )?,
                }
            }
            None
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

    fn type_ref(&mut self, node: NodeId) -> FResult<DocId> {
        self.walk(node, walk::Emit::Type)
    }

    fn optional_needs_explicit_form(&self, inner: NodeId) -> FResult<bool> {
        Ok({
            self.tree.kind(inner) == K::FnType
                || semantic_optional_inner(self.meter, self.tree, self.lexed, self.source, inner)?
                    .is_some()
        })
    }

    fn type_path_has_comments(&self, node: NodeId) -> FResult<bool> {
        Ok({
            let Some(first) = self.first_token(node)? else {
                return Ok(false);
            };
            let Some(last) = self.last_token(node)? else {
                return Ok(false);
            };
            self.has_comments(first, last)?
        })
    }

    fn has_comments(&self, first: usize, last: usize) -> FResult<bool> {
        for index in first..=last {
            self.meter.work(1)?;
            if matches!(self.kind(index), T::Comment | T::DocComment) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// A delimited node's open, close and elements; separator commas stay in the token stream.
    fn split_delimited(
        &self,
        node: NodeId,
    ) -> FResult<(Option<usize>, Option<usize>, Buffer<NodeId>)> {
        Ok({
            let mut open = None;
            let mut close = None;
            let mut elements = Buffer::new();
            for kid in self.kids(node)? {
                self.meter.work(1)?;
                match kid {
                    Kid::Token(index) => match self.kind(index) {
                        T::LParen | T::LBracket | T::Lt if open.is_none() => open = Some(index),
                        T::RParen | T::RBracket | T::Gt => close = Some(index),
                        _ => {}
                    },
                    Kid::Node(inner) => elements.push(self.meter, inner)?,
                }
            }
            (open, close, elements)
        })
    }

    /// `open a, b, c close`: flat when it fits, else one element per line with a trailing comma.
    fn comma_list(
        &mut self,
        delimiters: Delimiters,
        elements: &[NodeId],
        emit: walk::Emit,
    ) -> FResult<DocId> {
        self.walk_list(delimiters, elements, emit, true)
    }

    /// The list without a group of its own, for a caller that owns the decision to break it.
    fn comma_list_inner(
        &mut self,
        delimiters: Delimiters,
        elements: &[NodeId],
        emit: walk::Emit,
    ) -> FResult<DocId> {
        self.walk_list(delimiters, elements, emit, false)
    }

    fn next_comma(&self) -> FResult<Option<usize>> {
        let mut index = self.cursor;
        loop {
            self.meter.work(1)?;
            match self.lexed.tokens.get(index).map(|token| token.kind) {
                Some(T::Whitespace) | Some(T::Newline) => index += 1,
                Some(T::Comma) => return Ok(Some(index)),
                _ => return Ok(None),
            }
        }
    }

    /// Single-spaced tokens for node kinds without a rule, which a clean parse never produces.
    fn verbatim(&mut self, node: NodeId) -> FResult<DocId> {
        let mut pending =
            Buffer::from_records(self.meter, [(self.kids(node)?.into_iter(), Buffer::new())])?;
        loop {
            self.meter.work(1)?;
            let (kids, parts) = pending.last_mut().expect("a verbatim frame");
            let doc = match kids.next() {
                Some(Kid::Token(index)) => self.token(index)?,
                Some(Kid::Node(inner)) => {
                    pending
                        .push_record(self.meter, (self.kids(inner)?.into_iter(), Buffer::new()))?;
                    continue;
                }
                None => {
                    let (_, parts) = pending.pop().expect("a completed verbatim frame");
                    let doc = self.arena.concat(parts)?;
                    let Some((_, parts)) = pending.last_mut() else {
                        return Ok(doc);
                    };
                    if !parts.is_empty() {
                        parts.push(self.meter, self.arena.text(" ")?)?;
                    }
                    parts.push(self.meter, doc)?;
                    continue;
                }
            };
            if !parts.is_empty() {
                let space = self.arena.text(" ")?;
                parts.push(self.meter, space)?;
            }
            parts.push(self.meter, doc)?;
        }
    }
}

/// The brackets around a comma list, and whether its final comma counts: `(x,)` is not `(x)`.
#[derive(Clone, Copy)]
struct Delimiters {
    open: Option<usize>,
    close: Option<usize>,
    open_text: &'static str,
    close_text: &'static str,
    keep_trailing_comma: bool,
}

impl Delimiters {
    fn parens(open: Option<usize>, close: Option<usize>) -> Self {
        Self {
            open,
            close,
            open_text: "(",
            close_text: ")",
            keep_trailing_comma: false,
        }
    }

    fn brackets(open: Option<usize>, close: Option<usize>) -> Self {
        Self {
            open,
            close,
            open_text: "[",
            close_text: "]",
            keep_trailing_comma: false,
        }
    }

    fn angles(open: Option<usize>, close: Option<usize>) -> Self {
        Self {
            open,
            close,
            open_text: "<",
            close_text: ">",
            keep_trailing_comma: false,
        }
    }

    #[must_use]
    fn keeping_comma(mut self, keep: bool) -> Self {
        self.keep_trailing_comma = keep;
        self
    }
}

/// The canonical text of a source file, refused on lexical or syntax errors.
pub fn format(source: &str) -> Result<String, FormatError> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let db = RootDatabase::default();
    let result = format_with_request(&request, &db, source);
    request.try_publish()?;
    result
}

pub(crate) fn format_with_request(
    request: &CompilerRequest,
    db: &RootDatabase,
    source: &str,
) -> Result<String, FormatError> {
    format_file_with_request(request, db, "<format>", source)
}

/// The canonical text of a named file within a shared compiler request.
pub fn format_file_with_request(
    request: &CompilerRequest,
    db: &RootDatabase,
    path: &str,
    source: &str,
) -> Result<String, FormatError> {
    db.with_database(|db| format_file_in(request, db, path, source))
}

fn format_file_in(
    request: &CompilerRequest,
    db: &dyn crate::db::Db,
    path: &str,
    source: &str,
) -> Result<String, FormatError> {
    #[cfg(feature = "stack-profile")]
    crate::stack_profile::sample("fmt.build");
    request.admit_source(path, source)?;
    request.control().work(1)?;
    request.control().work(2)?;
    let input = SourceFile::new(
        request,
        db,
        request.control().copy_text(path)?,
        request.control().copy_text(source)?,
    )?;
    let lexed = request.lex(db, input)?;
    let parsed = request.parse(db, input)?;
    let meter = request.control();
    if scan::trim(meter, source)?.is_empty() {
        meter.work(u64::from(!source.is_empty()))?;
        return Ok(copy_owned_text(meter, source)?);
    }
    let diagnostics = crate::syntax::diagnostics_with_budget(meter, &lexed, &parsed)?;
    if !diagnostics.is_empty() {
        return Err(FormatError::Diagnostics(diagnostics));
    }
    let mut builder = Builder {
        meter,
        source,
        lexed: &lexed,
        tree: &parsed.tree,
        arena: Arena::new(meter),
        cursor: 0,
        emitted_any: false,
        in_hole: false,
        pending: Buffer::new(),
        completed: Buffer::new(),
    };
    let root = builder.module()?;
    let output = RetirementPermit::new(meter, 1)?
        .try_create(|| builder.arena.render(root, MAX_WIDTH))?
        .into_inner();
    request.admit_source(path, &output)?;
    meter.work(1)?;
    meter.work(2)?;
    let formatted = SourceFile::new(
        request,
        db,
        request.control().copy_text(path)?,
        request.control().copy_text(&output)?,
    )?;
    let output_lexed = request.lex(db, formatted)?;
    let output_parsed = request.parse(db, formatted)?;
    verify(
        meter,
        source,
        &lexed,
        &parsed,
        &output,
        &output_lexed,
        &output_parsed,
    )?;
    Ok(output)
}

fn is_type(kind: K) -> bool {
    matches!(
        kind,
        K::PathType | K::TupleType | K::FnType | K::OptionalType
    )
}

fn is_pattern(kind: K) -> bool {
    matches!(
        kind,
        K::PathPat | K::TuplePat | K::LiteralPat | K::RangePat | K::OrPat | K::RestPat
    )
}

#[cfg(test)]
mod tests;
