//! `wzi fmt`: one canonical style, no options, re-emitted from the lossless syntax tree.
//! Only comments and blank lines carry over; a byte-order mark goes and line endings become LF.

mod buffer;
mod comments;
mod control;
mod doc;
mod expressions;
mod items;
mod sequence;
mod text;
mod types;
mod verify;
mod walk;

use std::fmt;
use std::sync::Arc;

use crate::RootDatabase;
use crate::compiler_control::materialize::{Budget, RetirementPermit, copy_owned_text};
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
use verify::{ParsedText, verify};
use walk::{Built, Continuation, Emit};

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

#[derive(Clone, Copy)]
enum Edge {
    First,
    Last,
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
    pending: Buffer<Continuation<'meter>>,
    completed: Buffer<Built>,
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
                    if !is_significant(self.kind(*index as usize)) {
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

    fn has_token(&self, node: NodeId, kind: T) -> FResult<bool> {
        Ok(self
            .kids(node)?
            .find_map(self.meter, |kid| {
                matches!(kid, Kid::Token(index) if self.kind(*index) == kind).then_some(())
            })?
            .is_some())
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

    fn token_or(&mut self, index: Option<usize>, default: Option<&str>) -> FResult<DocId> {
        match index {
            Some(index) => self.token(index),
            None => match default {
                Some(text) => self.arena.text(text),
                None => self.arena.nil(),
            },
        }
    }

    fn first_token(&self, node: NodeId) -> FResult<Option<usize>> {
        self.edge_token(node, Edge::First)
    }

    fn last_token(&self, node: NodeId) -> FResult<Option<usize>> {
        self.edge_token(node, Edge::Last)
    }

    fn edge_token(&self, node: NodeId, edge: Edge) -> FResult<Option<usize>> {
        let mut pending = Buffer::from_records(self.meter, [Child::Node(node)])?;
        while !pending.is_empty() {
            self.meter.work(1)?;
            match pending.pop().expect("a formatter work item") {
                Child::Token(token) => {
                    if is_significant(self.kind(token as usize)) {
                        return Ok(Some(token as usize));
                    }
                }
                Child::Node(inner) => {
                    let children = self.tree.node(inner).children.iter().copied();
                    match edge {
                        Edge::First => pending.extend_records(self.meter, children.rev())?,
                        Edge::Last => pending.extend_records(self.meter, children)?,
                    }
                }
            }
        }
        Ok(None)
    }

    fn token(&mut self, index: usize) -> FResult<DocId> {
        let leading = self.skip(index)?;
        let text = self.token_text(index);
        let doc = self.arena.text(text)?;
        self.concat([leading, doc])
    }

    /// Consumes a token the caller re-emits canonically, keeping the comments in front of it.
    fn skip(&mut self, index: usize) -> FResult<DocId> {
        self.meter.work(1)?;
        let leading = self.gap_doc(index)?;
        self.advance_past(index);
        Ok(leading)
    }

    // Never rewind: re-collecting would duplicate comments already consumed.
    fn advance_past(&mut self, index: usize) {
        self.cursor = self.cursor.max(index + 1);
        self.emitted_any = true;
    }

    fn push_space(&mut self, parts: &mut Buffer<DocId>) -> FResult<()> {
        let space = self.arena.text(" ")?;
        parts.push(self.meter, space)
    }

    fn push_token(&mut self, parts: &mut Buffer<DocId>, index: usize) -> FResult<()> {
        let doc = self.token(index)?;
        parts.push(self.meter, doc)
    }

    fn push_token_space(&mut self, parts: &mut Buffer<DocId>, index: usize) -> FResult<()> {
        self.push_token(parts, index)?;
        self.push_space(parts)
    }

    fn push_space_token(&mut self, parts: &mut Buffer<DocId>, index: usize) -> FResult<()> {
        self.push_space(parts)?;
        self.push_token(parts, index)
    }

    fn concat<const N: usize>(&mut self, docs: [DocId; N]) -> FResult<DocId> {
        let docs = Buffer::from_iter(self.meter, docs)?;
        self.arena.concat(docs)
    }

    /// `doc` on a line of its own when its group breaks, indented.
    fn hanging(&mut self, doc: DocId) -> FResult<DocId> {
        let line = self.arena.line()?;
        let inner = self.concat([line, doc])?;
        self.arena.indent(inner)
    }

    fn expr(&mut self, node: NodeId) -> FResult<DocId> {
        self.walk(node, Emit::Expr)
    }

    fn tokens_flush(&mut self, node: NodeId) -> FResult<DocId> {
        let mut parts = Buffer::new();
        for kid in self.kids(node)? {
            self.meter.work(1)?;
            match kid {
                Kid::Token(index) => self.push_token(&mut parts, index)?,
                Kid::Node(inner) => {
                    let doc = self.verbatim(inner)?;
                    parts.push(self.meter, doc)?;
                }
            }
        }
        self.arena.concat(parts)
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
                        self.push_space(parts)?;
                    }
                    parts.push(self.meter, doc)?;
                    continue;
                }
            };
            if !parts.is_empty() {
                self.push_space(parts)?;
            }
            parts.push(self.meter, doc)?;
        }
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

fn is_significant(kind: T) -> bool {
    !is_trivia(kind) && !matches!(kind, T::Newline | T::Eof)
}

fn format_file_in(
    request: &CompilerRequest,
    db: &dyn crate::db::Db,
    path: &str,
    source: &str,
) -> Result<String, FormatError> {
    #[cfg(feature = "stack-profile")]
    crate::stack_profile::sample("fmt.build");
    let (lexed, parsed) = admitted_parse(request, db, path, source)?;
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
    let (output_lexed, output_parsed) = admitted_parse(request, db, path, &output)?;
    verify(
        meter,
        &ParsedText {
            source,
            lexed: &lexed,
            parsed: &parsed,
        },
        &ParsedText {
            source: &output,
            lexed: &output_lexed,
            parsed: &output_parsed,
        },
    )?;
    Ok(output)
}

fn admitted_parse(
    request: &CompilerRequest,
    db: &dyn crate::db::Db,
    path: &str,
    text: &str,
) -> Result<(Arc<Lexed>, Arc<Parsed>), FormatError> {
    request.admit_source(path, text)?;
    request.control().work(1)?;
    request.control().work(2)?;
    let file = SourceFile::new(
        request,
        db,
        request.control().copy_text(path)?,
        request.control().copy_text(text)?,
    )?;
    let lexed = request.lex(db, file)?;
    let parsed = request.parse(db, file)?;
    Ok((lexed, parsed))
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

fn find_node(
    budget: &dyn Budget,
    tree: &SyntaxTree,
    node: NodeId,
    keep: impl Fn(K) -> bool,
) -> FResult<Option<NodeId>> {
    for child in &tree.node(node).children {
        budget.work(1)?;
        if let Child::Node(child) = child
            && keep(tree.kind(*child))
        {
            return Ok(Some(*child));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests;
