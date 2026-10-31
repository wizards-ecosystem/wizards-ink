//! `wzi fmt`: one canonical style, no options.
//!
//! The formatter reads the lossless syntax tree and re-emits the program from
//! scratch: every layout decision is the formatter's, so two programs with the
//! same syntax always format identically. Comments and blank lines are the only
//! things carried across from the original text, taken from the raw token
//! stream as each significant token is emitted.
//!
//! Trailing comments get exactly one space and are never column-aligned:
//! alignment makes an edit to one line rewrite its neighbours, and this
//! toolchain rewrites `uses` clauses mechanically (docs/design/effects.md), so
//! comment churn would land in every effect diff.
//!
//! Two rewrites are about bytes rather than layout, and are named here because
//! nothing else would name them. A leading byte-order mark is removed: Wizzy
//! source is UTF-8 and a mark saying so is noise that breaks other tools. CRLF
//! and lone-CR line endings become LF. Both show up in `--check` like any other
//! change, so neither happens without being reported first.

mod buffer;
mod control;
mod doc;
mod expr;
mod sequence;
mod text;
mod types;
mod verify;
mod walk;

use crate::compiler_control::materialize::{
    Budget, RetirementPermit, append_text, copy_owned_text, copy_text, text_eq,
};
use crate::db::phase::scan;
use buffer::Buffer;
use doc::{Arena, DocId};
use text::{flatten, normalize_line_endings, sort_paths};
use verify::{find_node, option_path_inner, semantic_optional_inner, verify};

type FResult<T> = Result<T, CompilerError>;

use crate::RootDatabase;
use crate::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use crate::db::SourceFile;
use crate::diagnostics::Diagnostic;
use crate::syntax::kind::NodeKind as K;
use crate::syntax::lexer::Lexed;
use crate::syntax::parser::Parsed;
use crate::syntax::token::TokenKind as T;
use crate::syntax::tree::{Child, NodeId, SyntaxTree, is_trivia};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormatError {
    Diagnostics(Vec<Diagnostic>),
    Compiler(CompilerError),
}

impl From<CompilerError> for FormatError {
    fn from(error: CompilerError) -> Self {
        Self::Compiler(error)
    }
}

impl std::fmt::Display for FormatError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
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

/// The one column limit. Not configurable: see docs/design/tooling.md.
pub const MAX_WIDTH: usize = 90;

/// A width nothing reaches, used to render string-hole expressions flat when
/// they do not contain a block whose statements require newline separators.
///
/// Large rather than `usize::MAX` because [doc::Arena::render] measures in
/// `i64`: the maximum would overflow the subtraction that gives the remaining
/// columns, and a negative remainder reads as "nothing fits".
const FLAT_WIDTH: usize = 1 << 24;

/// Formats a source file. Refuses on lexical or syntax errors: a formatter that
/// guesses at broken input rewrites programs nobody wrote.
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

/// Formats a named file within a shared compiler request.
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

enum Kid {
    Tok(usize),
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

struct Builder<'a> {
    meter: &'a dyn Budget,
    source: &'a str,
    lexed: &'a Lexed,
    tree: &'a SyntaxTree,
    arena: Arena<'a>,
    cursor: usize,
    emitted_any: bool,
    /// Whether soft layout inside a string hole has to fit on one line.
    ///
    /// Most hole expressions are rendered flat. Match arms use commas there;
    /// multi-statement blocks keep the newlines required by their grammar.
    in_hole: bool,
    pending: Buffer<walk::Continuation<'a>>,
    completed: Buffer<walk::Built>,
}

impl<'a> Builder<'a> {
    // ---- raw token plumbing ----

    fn kind(&self, index: usize) -> T {
        self.lexed.tokens[index].kind
    }

    fn token_text(&self, index: usize) -> &'a str {
        self.lexed.tokens[index].span.text(self.source)
    }

    /// Significant children in source order: trivia and newlines are dropped,
    /// because layout is regenerated rather than copied.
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
                    Kid::Tok(*index as usize)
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
            Some(index) => self.tok(index),
            None => match default {
                Some(text) => self.arena.text(text),
                None => self.arena.nil(),
            },
        }
    }

    fn leading_doc(&mut self, child: NodeId) -> FResult<DocId> {
        match self.first_tok(child)? {
            Some(index) => self.gap_doc(index),
            None => self.arena.nil(),
        }
    }

    fn first_tok(&self, node: NodeId) -> FResult<Option<usize>> {
        Ok({
            let mut pending = Buffer::from_records(self.meter, [Child::Node(node)])?;
            while !pending.is_empty() {
                self.meter.work(1)?;
                let child = pending.pop().expect("a formatter work item");
                match child {
                    Child::Token(t) => {
                        let kind = self.kind(t as usize);
                        if !is_trivia(kind) && kind != T::Newline && kind != T::Eof {
                            return Ok(Some(t as usize));
                        }
                    }
                    Child::Node(n) => pending.extend_records(
                        self.meter,
                        self.tree.node(n).children.iter().rev().copied(),
                    )?,
                }
            }
            None
        })
    }

    /// Consumes raw tokens up to `target`, collecting the comments and blank
    /// lines between them.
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

    /// Emits one token, preceded by whatever comments sit in front of it.
    fn tok(&mut self, index: usize) -> FResult<DocId> {
        Ok({
            self.meter.work(1)?;
            let leading = self.gap_doc(index)?;
            // Never rewind: emitting out of source order would re-collect, and so
            // duplicate, comments that were already consumed.
            self.cursor = self.cursor.max(index + 1);
            self.emitted_any = true;
            let text = self.token_text(index);
            let doc = self.arena.text(text)?;
            self.arena
                .concat(Buffer::from_iter(self.meter, [leading, doc])?)?
        })
    }

    /// Consumes a token without emitting its text (canonical separators are
    /// re-emitted by the caller), keeping any comments in front of it.
    fn skip(&mut self, index: usize) -> FResult<DocId> {
        Ok({
            self.meter.work(1)?;
            let leading = self.gap_doc(index)?;
            // Never rewind: emitting out of source order would re-collect, and so
            // duplicate, comments that were already consumed.
            self.cursor = self.cursor.max(index + 1);
            self.emitted_any = true;
            leading
        })
    }

    /// Comments that land in the middle of a construct rather than between the
    /// elements of a sequence. Whether a space or a break belongs in front is a
    /// property of the *output* line, not the input, so the layout engine
    /// decides it (`soft_space` / `hardline`).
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
                        let brk = self.arena.hardline()?;
                        parts.push(self.meter, brk)?;
                    }
                } else {
                    let space = self.arena.soft_space()?;
                    parts.push(self.meter, space)?;
                }
                let text = self.arena.text(comment.text)?;
                let nl = self.arena.hardline()?;
                parts.push(self.meter, text)?;
                parts.push(self.meter, nl)?;
            }
            self.arena.concat(parts)?
        })
    }

    /// Comments sitting just before a closing delimiter, kept inside it.
    /// The comments between what was last emitted and `target`, or `None`
    /// when there are none, which is what tells an empty pair of brackets
    /// holding a comment from one holding nothing at all.
    fn closing_comments(&mut self, target: usize) -> FResult<Option<DocId>> {
        Ok({
            let gap = self.gap(target)?;
            if gap.comments.is_empty() {
                return Ok(None);
            }
            let mut parts = Buffer::new();
            for comment in gap.comments {
                self.meter.work(1)?;
                let brk = if comment.blank_before {
                    self.arena.blank()?
                } else {
                    self.arena.hardline()?
                };
                let text = self.arena.text(comment.text)?;
                parts.push(self.meter, brk)?;
                parts.push(self.meter, text)?;
            }
            Some(self.arena.concat(parts)?)
        })
    }

    /// Own-line comments in front of `target`, as sequence pieces.
    fn leading_pieces(&mut self, target: usize, pieces: &mut Buffer<Piece>) -> FResult<usize> {
        Ok({
            let gap = self.gap(target)?;
            for comment in gap.comments {
                self.meter.work(1)?;
                let text = self.arena.text(comment.text)?;
                // A comment runs to the end of its line, so nothing holding one can
                // be laid out flat. Carried as bare text it said nothing about
                // that, and a block whose only comment was a leading one still
                // measured as fitting: the separator broke the line anyway and the
                // closing brace stayed on it, giving `if c { // note` and then
                // `x } else { 0 }`.
                let brk = self.arena.break_parent()?;
                let doc = self
                    .arena
                    .concat(Buffer::from_iter(self.meter, [text, brk])?)?;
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

    /// A comment on the same line as what was just emitted, and the end of
    /// that line.
    ///
    /// A separator comma between the two is skipped: which separator the author
    /// used is a layout choice, and it must not decide what a comment
    /// documents.
    ///
    /// The line ending is the whole point. A `//` comment runs to the end of
    /// its line, so whatever a caller emitted after this went *inside* it:
    /// `break_parent` breaks the enclosing groups but does not end anything.
    /// That is how a separator comma, a chain's next link, and a binary
    /// operator all came to be commented out.
    ///
    /// `None` when there is no comment, so a caller can tell "nothing here"
    /// from "a line was ended": the difference decides whether it still owes a
    /// line break of its own.
    fn trailing_comment(&mut self) -> FResult<Option<DocId>> {
        Ok({
            let Some(comment) = self.trailing_comment_before_break()? else {
                return Ok(None);
            };
            let nl = self.arena.hardline()?;
            Some(
                self.arena
                    .concat(Buffer::from_iter(self.meter, [comment, nl])?)?,
            )
        })
    }

    /// The same comment, for a caller whose very next act is a line break of
    /// its own. Ending the line twice leaves a blank one.
    fn trailing_comment_before_break(&mut self) -> FResult<Option<DocId>> {
        let mut index = self.cursor;
        let mut passed_comma = false;
        loop {
            self.meter.work(1)?;
            match self.lexed.tokens.get(index).map(|t| t.kind) {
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
                    let brk = self.arena.break_parent()?;
                    return Ok(Some(
                        self.arena
                            .concat(Buffer::from_iter(self.meter, [space, text, brk])?)?,
                    ));
                }
                _ => return Ok(None),
            }
        }
    }

    fn join_pieces(&mut self, pieces: Buffer<Piece>) -> FResult<DocId> {
        Ok({
            let mut parts = Buffer::new();
            for (i, piece) in pieces.into_iter().enumerate() {
                self.meter.work(1)?;
                if i > 0 {
                    // A soft break rather than a hard one: a piece that already
                    // ended its own line (one ending in a comment, say) would
                    // otherwise be followed by a blank one.
                    let sep = if piece.blank_before {
                        self.arena.blank()?
                    } else {
                        self.arena.hardline()?
                    };
                    parts.push(self.meter, sep)?;
                }
                parts.push(self.meter, piece.doc)?;
            }
            self.arena.concat(parts)?
        })
    }

    /// One newline-separated sequence: statements, items, fields, arms.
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

    // ---- module and items ----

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
    /// Spacing follows the previous *significant* token, never the raw one:
    /// whitespace in the input must not survive into the output.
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
                Kid::Tok(index) => {
                    let kind = self.kind(index);
                    let doc = self.tok(index)?;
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
    /// Tokens are emitted strictly in source order: deferring the `{` past the
    /// members would let their comments be collected twice, once into the header.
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
                    Kid::Tok(index) => match self.kind(index) {
                        T::LBrace => {
                            let space = self.arena.text(" ")?;
                            head.push(self.meter, space)?;
                            let doc = self.tok(index)?;
                            head.push(self.meter, doc)?;
                        }
                        T::RBrace => close = Some(index),
                        // Separator commas belong to the members; leaving them
                        // unconsumed keeps the cursor moving forward only.
                        T::Comma => {}
                        T::Pub | T::Opaque | T::Struct | T::Enum | T::Resource | T::Interface => {
                            let doc = self.tok(index)?;
                            head.push(self.meter, doc)?;
                            let space = self.arena.text(" ")?;
                            head.push(self.meter, space)?;
                        }
                        _ => {
                            let doc = self.tok(index)?;
                            head.push(self.meter, doc)?;
                        }
                    },
                    Kid::Node(n) if self.tree.kind(n) == member => members.push(self.meter, n)?,
                    Kid::Node(n) => {
                        let doc = self.generic_params(n)?;
                        head.push(self.meter, doc)?;
                    }
                }
            }
            let head = self.arena.concat(head)?;
            self.braced_block(head, close, &members, emit, false)?
        })
    }

    /// `interface Name<Params> {`, then one requirement per line.
    fn interface_item(&mut self, node: NodeId) -> FResult<DocId> {
        self.declaration_with_members(node, K::RequirementItem, walk::Emit::Requirement)
    }

    /// `conform Type<Params> to Interface<Args> {`, then its functions laid out
    /// as items are: a blank line between each.
    fn conform_item(&mut self, node: NodeId) -> FResult<DocId> {
        Ok({
            let mut head = Buffer::new();
            let mut members = Buffer::new();
            let mut close = None;
            for kid in self.kids(node)? {
                self.meter.work(1)?;
                match kid {
                    Kid::Tok(index) => match self.kind(index) {
                        T::LBrace => {
                            let space = self.arena.text(" ")?;
                            head.push(self.meter, space)?;
                            let doc = self.tok(index)?;
                            head.push(self.meter, doc)?;
                        }
                        T::RBrace => close = Some(index),
                        _ => {
                            let doc = self.tok(index)?;
                            head.push(self.meter, doc)?;
                            let space = self.arena.text(" ")?;
                            head.push(self.meter, space)?;
                        }
                    },
                    Kid::Node(n) => match self.tree.kind(n) {
                        K::FnItem => members.push(self.meter, n)?,
                        K::ConformTarget => {
                            let doc = self.conform_target(n)?;
                            head.push(self.meter, doc)?;
                            let space = self.arena.text(" ")?;
                            head.push(self.meter, space)?;
                        }
                        _ => {
                            let doc = self.type_ref(n)?;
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
                    Kid::Tok(index) => self.tok(index)?,
                    Kid::Node(n) => self.generic_params(n)?,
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
                    Kid::Tok(index) => {
                        let kind = self.kind(index);
                        if kind == T::As {
                            let space = self.arena.text(" ")?;
                            parts.push(self.meter, space)?;
                        }
                        let doc = self.tok(index)?;
                        parts.push(self.meter, doc)?;
                        if matches!(kind, T::Colon | T::As) {
                            let space = self.arena.text(" ")?;
                            parts.push(self.meter, space)?;
                        }
                    }
                    Kid::Node(n) if self.tree.kind(n) == K::StringExpr => {
                        let doc = self.expr(n, false)?;
                        parts.push(self.meter, doc)?;
                    }
                    Kid::Node(n) => {
                        let doc = self.type_ref(n)?;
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
                    Kid::Tok(index) => match self.kind(index) {
                        T::LParen => open = Some(index),
                        T::RParen => close = Some(index),
                        // The payload list owns its own commas.
                        T::Comma => {}
                        _ => {
                            let doc = self.tok(index)?;
                            parts.push(self.meter, doc)?;
                        }
                    },
                    Kid::Node(n) => payload.push(self.meter, n)?,
                }
            }
            let name = self.arena.concat(parts)?;
            if open.is_none() {
                return Ok(name);
            }
            let list =
                self.comma_list(Delims::parens(open, close), &payload, walk::Emit::Payload)?;
            self.arena
                .concat(Buffer::from_iter(self.meter, [name, list])?)?
        })
    }

    fn fn_item(&mut self, node: NodeId) -> FResult<DocId> {
        Ok({
            let mut sig = Buffer::new();
            let mut params_at = None;
            let mut uses = None;
            let mut body = None;
            let mut after_fn = false;
            for kid in self.kids(node)? {
                self.meter.work(1)?;
                match kid {
                    Kid::Tok(index) => match self.kind(index) {
                        T::Pub => {
                            let doc = self.tok(index)?;
                            sig.push(self.meter, doc)?;
                            let space = self.arena.text(" ")?;
                            sig.push(self.meter, space)?;
                        }
                        T::Fn => {
                            let doc = self.tok(index)?;
                            sig.push(self.meter, doc)?;
                            let space = self.arena.text(" ")?;
                            sig.push(self.meter, space)?;
                            after_fn = true;
                        }
                        T::Arrow => {
                            let space = self.arena.text(" ")?;
                            sig.push(self.meter, space)?;
                            let doc = self.tok(index)?;
                            sig.push(self.meter, doc)?;
                            let space = self.arena.text(" ")?;
                            sig.push(self.meter, space)?;
                        }
                        _ => {
                            let doc = self.tok(index)?;
                            sig.push(self.meter, doc)?;
                        }
                    },
                    Kid::Node(n) => match self.tree.kind(n) {
                        K::GenericParamList => {
                            let doc = self.generic_params(n)?;
                            sig.push(self.meter, doc)?;
                        }
                        K::ParamList => {
                            params_at = Some(sig.len());
                            let doc = self.param_list_in_signature(n)?;
                            sig.push(self.meter, doc)?;
                        }
                        K::UsesClause => uses = Some(n),
                        K::Block => body = Some(n),
                        _ if after_fn => {
                            let doc = self.type_ref(n)?;
                            sig.push(self.meter, doc)?;
                        }
                        _ => {
                            let doc = self.verbatim(n)?;
                            sig.push(self.meter, doc)?;
                        }
                    },
                }
            }
            // The signature decides as one, so it breaks where a signature should
            // break: at its parameters. Unless something else in it *must* break (
            // a comment carries a hard line) in which case the parameters are not
            // the reason and must not be the casualty, and get their decision back.
            let mut forced = false;
            for (i, doc) in sig.iter().enumerate() {
                self.meter.work(1)?;
                if Some(i) != params_at && self.arena.must_break(*doc) {
                    forced = true;
                    break;
                }
            }
            let sig = match params_at.filter(|_| forced) {
                Some(at) => {
                    sig[at] = self.arena.group(sig[at])?;
                    self.arena.concat(sig)?
                }
                None => {
                    let all = self.arena.concat(sig)?;
                    self.arena.group(all)?
                }
            };
            let head = match uses {
                Some(clause) => {
                    // A comment on the signature's own line is about the
                    // signature. It used to be swept into the clause and re-emitted
                    // after the effect row, where the same words are a remark about
                    // the effects instead.
                    let same_line = match self.trailing_comment_before_break()? {
                        Some(doc) => doc,
                        None => self.arena.nil()?,
                    };
                    let uses_doc = self.uses_clause(clause)?;
                    // A comment after the clause is part of the header, so that it
                    // lands in the same place whether or not the author's newline
                    // put it inside the clause's own node.
                    let trailing = match self.trailing_comment_before_break()? {
                        Some(doc) => doc,
                        None => self.arena.nil()?,
                    };
                    let line = self.arena.line()?;
                    let inner = self
                        .arena
                        .concat(Buffer::from_iter(self.meter, [line, uses_doc, trailing])?)?;
                    let inner = self.arena.indent(inner)?;
                    // A requirement has no body, so nothing follows the clause
                    // that a break would have to make room for.
                    let tail = if body.is_some() {
                        self.arena.line()?
                    } else {
                        self.arena.nil()?
                    };
                    let group = self.arena.concat(Buffer::from_iter(
                        self.meter,
                        [sig, same_line, inner, tail],
                    )?)?;
                    self.arena.group(group)?
                }
                None if body.is_none() => sig,
                None => {
                    let space = self.arena.text(" ")?;
                    self.arena
                        .concat(Buffer::from_iter(self.meter, [sig, space])?)?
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

    /// Effects are sorted, so the formatter and `wzi fix` can never disagree
    /// about how one effect set is spelled (docs/design/effects.md).
    fn uses_clause(&mut self, node: NodeId) -> FResult<DocId> {
        Ok({
            // An effect row inside a function *type* keeps its parentheses: they are
            // what tells its comma from the comma between two parameters.
            let parenthesised = self
                .kids(node)?
                .find_map(self.meter, |kid| {
                    matches!(kid, Kid::Tok(index) if self.kind(*index) == T::LParen).then_some(())
                })?
                .is_some();
            let mut parts = Buffer::new();
            let mut paths: Buffer<String> = Buffer::new();
            let mut stray: Buffer<String> = Buffer::new();
            for kid in self.kids(node)? {
                self.meter.work(1)?;
                match kid {
                    Kid::Tok(index) => match self.kind(index) {
                        T::Uses => {
                            // A comment on its own line before `uses` stays before
                            // it: there is nothing after it on that line to comment
                            // out, which is the only reason the ones inside the row
                            // have to move.
                            let mut before = Buffer::new();
                            self.collect_comments(index, &mut before)?;
                            for comment in before {
                                self.meter.work(1)?;
                                let text = self.arena.text(comment)?;
                                parts.push(self.meter, text)?;
                                let brk = self.arena.hardline()?;
                                parts.push(self.meter, brk)?;
                            }
                            let doc = self.tok(index)?;
                            parts.push(self.meter, doc)?;
                        }
                        _ => self.consume_quietly(index, &mut stray)?,
                    },
                    Kid::Node(path) => {
                        let mut text = String::new();
                        let mut text_capacity = 0;
                        for kid in self.kids(path)? {
                            self.meter.work(1)?;
                            if let Kid::Tok(index) = kid {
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
            // A comma list like any other, rather than one text node with no break
            // in it. An effect row is the one construct a *machine* grows (`wzi
            // fix` maintains it and `wzi merge` resolves a conflict to the union)
            // so it is the one most likely to arrive too wide, and it was the only
            // thing the formatter emitted past 90 columns.
            let rendered = if paths.is_empty() {
                self.arena.text(if parenthesised { " ()" } else { " " })?
            } else {
                // One document per path, so the two shapes below can put the first
                // one where each of them needs it.
                let mut row: Buffer<DocId> = Buffer::new();
                for (i, path) in paths.iter().enumerate() {
                    self.meter.work(1)?;
                    let text = self.arena.text(path)?;
                    if i == 0 {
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
                    let sl = self.arena.softline()?;
                    let inner = self
                        .arena
                        .concat(Buffer::from_iter(self.meter, [sl, row])?)?;
                    let inner = self.arena.indent(inner)?;
                    let sl = self.arena.softline()?;
                    let close = self.arena.text(")")?;
                    let all = self
                        .arena
                        .concat(Buffer::from_iter(self.meter, [open, inner, sl, close])?)?;
                    self.arena.group(all)?
                } else {
                    // The first path stays on the `uses` line. spec/01 continues a
                    // line that ends with a comma, and `uses` is not one, so a
                    // break straight after the keyword ends the clause instead, and
                    // the result does not parse.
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
            // A comment inside an effect row goes after the whole row: dropping it
            // in the middle would comment out the rest of the clause.
            for (i, comment) in stray.into_iter().enumerate() {
                self.meter.work(1)?;
                let lead = if i == 0 {
                    self.arena.soft_space()?
                } else {
                    self.arena.hardline()?
                };
                let text = self.arena.text(comment)?;
                parts.push(self.meter, lead)?;
                parts.push(self.meter, text)?;
                let brk = self.arena.break_parent()?;
                parts.push(self.meter, brk)?;
            }
            self.arena.concat(parts)?
        })
    }

    fn collect_comments(&mut self, target: usize, out: &mut Buffer<String>) -> FResult<()> {
        let gap = self.gap(target)?;
        out.extend(self.meter, gap.comments.into_iter().map(|c| c.text))?;
        Ok(())
    }

    fn consume_quietly(&mut self, index: usize, out: &mut Buffer<String>) -> FResult<()> {
        self.collect_comments(index, out)?;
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
                    Kid::Tok(index) => match self.kind(index) {
                        T::Pub | T::Let => {
                            let doc = self.tok(index)?;
                            parts.push(self.meter, doc)?;
                            let space = self.arena.text(" ")?;
                            parts.push(self.meter, space)?;
                        }
                        T::Colon => {
                            let doc = self.tok(index)?;
                            parts.push(self.meter, doc)?;
                            let space = self.arena.text(" ")?;
                            parts.push(self.meter, space)?;
                        }
                        T::Eq => {
                            let space = self.arena.text(" ")?;
                            parts.push(self.meter, space)?;
                            let doc = self.tok(index)?;
                            parts.push(self.meter, doc)?;
                            seen_eq = true;
                        }
                        _ => {
                            let doc = self.tok(index)?;
                            parts.push(self.meter, doc)?;
                        }
                    },
                    Kid::Node(n) => {
                        if seen_eq {
                            let value = self.expr(n, false)?;
                            let line = self.arena.line()?;
                            let inner = self
                                .arena
                                .concat(Buffer::from_iter(self.meter, [line, value])?)?;
                            let inner = self.arena.indent(inner)?;
                            let doc = self.arena.group(inner)?;
                            parts.push(self.meter, doc)?;
                        } else {
                            let doc = self.type_ref(n)?;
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
                    Kid::Tok(index) => {
                        let doc = self.tok(index)?;
                        parts.push(self.meter, doc)?;
                        let space = self.arena.text(" ")?;
                        parts.push(self.meter, space)?;
                    }
                    Kid::Node(n) => match self.tree.kind(n) {
                        K::Block => {
                            let doc = self.block(n, false, false)?;
                            parts.push(self.meter, doc)?;
                        }
                        _ => {
                            let doc = self.expr(n, false)?;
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
                Delims::angles(open, close),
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
                    Kid::Tok(index) => index,
                    Kid::Node(bound) => {
                        let doc = self.type_ref(bound)?;
                        parts.push(self.meter, doc)?;
                        continue;
                    }
                };
                match self.kind(index) {
                    T::Colon => {
                        let doc = self.tok(index)?;
                        parts.push(self.meter, doc)?;
                        let space = self.arena.text(" ")?;
                        parts.push(self.meter, space)?;
                    }
                    T::Plus => {
                        let space = self.arena.text(" ")?;
                        parts.push(self.meter, space)?;
                        let doc = self.tok(index)?;
                        parts.push(self.meter, doc)?;
                        let space = self.arena.text(" ")?;
                        parts.push(self.meter, space)?;
                    }
                    _ => {
                        let doc = self.tok(index)?;
                        parts.push(self.meter, doc)?;
                    }
                }
            }
            self.arena.concat(parts)?
        })
    }

    // ---- blocks and statements ----

    /// `head` + `{ ... }` where the braced part holds a newline-separated
    /// sequence (struct fields, enum variants, requirements, or a conformance's
    /// functions, which take the blank line items take).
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

    /// A block. `inline_allowed` permits `{ expr }` on one line when the block
    /// holds exactly one expression statement and it fits; `value_tail` marks
    /// blocks whose final expression is their value, so an `if` there is an
    /// expression rather than a statement.
    fn block(&mut self, node: NodeId, inline_allowed: bool, value_tail: bool) -> FResult<DocId> {
        self.walk(node, walk::Emit::Block(inline_allowed, value_tail, true))
    }

    /// Whether a statement is a control-flow form that always takes its own lines.
    fn stmt_is_control(&self, node: NodeId) -> FResult<bool> {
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

    /// Whether a value already carries its own break points, so putting it
    /// after `=` needs no second one. A prefix keeps whatever its operand had:
    /// `spawn f(x)` breaks exactly where `f(x)` would.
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

    // ---- expressions ----

    fn expr(&mut self, node: NodeId, stmt_pos: bool) -> FResult<DocId> {
        self.walk(node, walk::Emit::Expr(stmt_pos))
    }

    /// Tokens with no spacing between them: names, literals, dotted paths.
    fn tokens_flush(&mut self, node: NodeId) -> FResult<DocId> {
        Ok({
            let mut parts = Buffer::new();
            for kid in self.kids(node)? {
                self.meter.work(1)?;
                match kid {
                    Kid::Tok(index) => {
                        let doc = self.tok(index)?;
                        parts.push(self.meter, doc)?;
                    }
                    Kid::Node(n) => {
                        let doc = self.verbatim(n)?;
                        parts.push(self.meter, doc)?;
                    }
                }
            }
            self.arena.concat(parts)?
        })
    }

    /// A signature's parameter list, without a group of its own.
    ///
    /// A signature too long for one line breaks at its parameters, and in its
    /// own group the list never got the chance: measuring it stops at the
    /// first break anything after it could take, so
    /// `fn f(a: A, b: B) -> Result<T, E>` reported that the parameters fitted
    /// and broke the return type instead. [Self::fn_item] gives the group
    /// back when something else in the signature has to break anyway.
    fn param_list_in_signature(&mut self, node: NodeId) -> FResult<DocId> {
        Ok({
            let (open, close, params) = self.split_delimited(node)?;
            self.comma_list_inner(Delims::parens(open, close), &params, walk::Emit::Param)?
        })
    }

    fn last_tok(&self, node: NodeId) -> FResult<Option<usize>> {
        Ok({
            let mut pending = Buffer::from_records(self.meter, [Child::Node(node)])?;
            while !pending.is_empty() {
                self.meter.work(1)?;
                let child = pending.pop().expect("a formatter work item");
                match child {
                    Child::Token(t) => {
                        let kind = self.kind(t as usize);
                        if !is_trivia(kind) && kind != T::Newline && kind != T::Eof {
                            return Ok(Some(t as usize));
                        }
                    }
                    Child::Node(n) => pending
                        .extend_records(self.meter, self.tree.node(n).children.iter().copied())?,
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

    // ---- types ----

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
            let Some(first) = self.first_tok(node)? else {
                return Ok(false);
            };
            let Some(last) = self.last_tok(node)? else {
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

    // ---- shared delimiter machinery ----

    /// Splits a delimited node into its opening token, closing token, and
    /// element nodes; separator commas stay in the token stream for `comma_list`.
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
                    Kid::Tok(index) => match self.kind(index) {
                        T::LParen | T::LBracket | T::Lt if open.is_none() => open = Some(index),
                        T::RParen | T::RBracket | T::Gt => close = Some(index),
                        _ => {}
                    },
                    Kid::Node(n) => elements.push(self.meter, n)?,
                }
            }
            (open, close, elements)
        })
    }

    /// `open a, b, c close`: flat when it fits, one element per line with a
    /// trailing comma when it does not.
    fn comma_list(
        &mut self,
        delims: Delims,
        elements: &[NodeId],
        emit: walk::Emit,
    ) -> FResult<DocId> {
        self.walk_list(delims, elements, emit, true)
    }

    /// The list without a group of its own, for a caller that owns the
    /// decision to break it.
    fn comma_list_inner(
        &mut self,
        delims: Delims,
        elements: &[NodeId],
        emit: walk::Emit,
    ) -> FResult<DocId> {
        self.walk_list(delims, elements, emit, false)
    }

    /// The comma that separates the element just emitted from the next one, if
    /// the author wrote one.
    fn next_comma(&self) -> FResult<Option<usize>> {
        let mut index = self.cursor;
        loop {
            self.meter.work(1)?;
            match self.lexed.tokens.get(index).map(|t| t.kind) {
                Some(T::Whitespace) | Some(T::Newline) => index += 1,
                Some(T::Comma) => return Ok(Some(index)),
                _ => return Ok(None),
            }
        }
    }

    /// Last resort: emit a node's tokens with single spaces. Reached only by
    /// node kinds the formatter has no rule for, which the parser never
    /// produces for a clean program.
    fn verbatim(&mut self, node: NodeId) -> FResult<DocId> {
        let mut pending =
            Buffer::from_records(self.meter, [(self.kids(node)?.into_iter(), Buffer::new())])?;
        loop {
            self.meter.work(1)?;
            let (kids, parts) = pending.last_mut().expect("a verbatim frame");
            let doc = match kids.next() {
                Some(Kid::Tok(index)) => self.tok(index)?,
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

/// The brackets around a comma-separated list, and whether its final comma is
/// load-bearing (a one-element tuple: `(x,)` is not `(x)`).
#[derive(Clone, Copy)]
struct Delims {
    open: Option<usize>,
    close: Option<usize>,
    open_text: &'static str,
    close_text: &'static str,
    keep_trailing_comma: bool,
}

impl Delims {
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

    fn keeping_comma(mut self, keep: bool) -> Self {
        self.keep_trailing_comma = keep;
        self
    }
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
mod metering_tests;

#[cfg(test)]
mod tests;
