//! `wzi fmt` — one canonical style, no options.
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

mod control;
mod doc;
mod expr;
mod sequence;
mod types;
mod walk;

use doc::{Arena, DocId};

use crate::diagnostics::Diagnostic;
use crate::syntax::kind::NodeKind as K;
use crate::syntax::lexer::{self, Lexed};
use crate::syntax::parser;
use crate::syntax::token::TokenKind as T;
use crate::syntax::tree::{Child, NodeId, SyntaxTree, is_trivia};

/// The one column limit. Not configurable — see docs/design/tooling.md.
pub const MAX_WIDTH: usize = 90;

/// A width nothing reaches — used to render string-hole expressions flat when
/// they do not contain a block whose statements require newline separators.
///
/// Large rather than `usize::MAX` because [doc::Arena::render] measures in
/// `i64`: the maximum would overflow the subtraction that gives the remaining
/// columns, and a negative remainder reads as "nothing fits".
const FLAT_WIDTH: usize = 1 << 24;

/// Formats a source file. Refuses on lexical or syntax errors: a formatter that
/// guesses at broken input rewrites programs nobody wrote.
pub fn format(source: &str) -> Result<String, Vec<Diagnostic>> {
    #[cfg(feature = "stack-profile")]
    crate::stack_profile::sample("fmt.build");
    // An empty file is already in canonical form: adding a newline to nothing
    // is a change nobody asked for.
    if source.trim().is_empty() {
        return Ok(source.to_string());
    }
    let lexed = lexer::lex(source);
    let parsed = parser::parse(source, &lexed);
    let diagnostics = crate::syntax::diagnostics(&lexed, &parsed);
    if !diagnostics.is_empty() {
        return Err(diagnostics);
    }
    let mut builder = Builder {
        source,
        lexed: &lexed,
        tree: &parsed.tree,
        arena: Arena::default(),
        cursor: 0,
        emitted_any: false,
        in_hole: false,
        pending: Vec::new(),
        completed: Vec::new(),
    };
    let root = builder.module();
    let output = builder.arena.render(root, MAX_WIDTH);
    verify(source, &output)?;
    Ok(output)
}

/// The formatter's own safety net: re-read what it produced and refuse to hand
/// back anything that is not the same program with the same comments. A
/// formatter that can corrupt a file silently is worse than one that stops.
fn verify(source: &str, output: &str) -> Result<(), Vec<Diagnostic>> {
    let lexed = lexer::lex(output);
    let parsed = parser::parse(output, &lexed);
    let broken = !lexed.diagnostics.is_empty() || !parsed.diagnostics.is_empty();
    let same_shape = !broken && shape(source) == shape(output);
    let same_comments = comments(source) == comments(output);
    if broken || !same_shape || !same_comments {
        let reason = if broken {
            "the result does not parse"
        } else if !same_shape {
            "the result is a different program"
        } else {
            "a comment was moved or lost"
        };
        return Err(vec![Diagnostic::error(
            "fmt-unstable",
            crate::span::Span::new(0, 0),
            format!(
                "`wzi fmt` refused to rewrite this file: {reason}. This is a formatter bug — please report it with the file."
            ),
        )]);
    }
    Ok(())
}

/// A program's identity for formatting purposes: node kinds and significant
/// token text. Newlines and commas are interchangeable separators, so layout
/// may move them freely.
fn shape(source: &str) -> Vec<(K, String)> {
    let lexed = lexer::lex(source);
    let parsed = parser::parse(source, &lexed);
    let mut out = Vec::new();
    shape_of(&parsed.tree, &lexed, source, parsed.tree.root, &mut out);
    out
}

fn shape_of(
    tree: &SyntaxTree,
    lexed: &Lexed,
    source: &str,
    node: NodeId,
    out: &mut Vec<(K, String)>,
) {
    let mut pending = vec![(K::Module, Child::Node(node))];
    while let Some((kind, child)) = pending.pop() {
        let node = match child {
            Child::Node(node) => node,
            Child::Token(index) => {
                let token = lexed.tokens[index as usize];
                if is_trivia(token.kind) || matches!(token.kind, T::Newline | T::Eof | T::Comma) {
                    continue;
                }
                let text = token.span.text(source);
                out.push((
                    kind,
                    if token.kind == T::StringText {
                        normalize_line_endings(text)
                    } else {
                        text.to_string()
                    },
                ));
                continue;
            }
        };
        let kind = tree.kind(node);
        if let Some(inner) = semantic_optional_inner(tree, lexed, source, node) {
            out.push((K::OptionalType, String::new()));
            pending.push((K::OptionalType, Child::Node(inner)));
            continue;
        }
        out.push((kind, String::new()));
        if kind == K::UsesClause {
            // An effect row is a set: the formatter sorts and de-duplicates it, so
            // order and repetition are not part of the program.
            let mut paths: Vec<String> = tree
                .nodes_of(node, K::EffectPath)
                .map(|path| {
                    let mut text = String::new();
                    for child in &tree.node(path).children {
                        if let Child::Token(index) = child {
                            let token = lexed.tokens[*index as usize];
                            if !is_trivia(token.kind) {
                                text.push_str(token.span.text(source));
                            }
                        }
                    }
                    text
                })
                .collect();
            paths.sort();
            paths.dedup();
            for path in paths {
                out.push((K::EffectPath, path));
            }
            continue;
        }
        pending.extend(
            tree.node(node)
                .children
                .iter()
                .rev()
                .map(|child| (kind, *child)),
        );
    }
}

fn semantic_optional_inner(
    tree: &SyntaxTree,
    lexed: &Lexed,
    source: &str,
    node: NodeId,
) -> Option<NodeId> {
    match tree.kind(node) {
        K::OptionalType => tree
            .child_nodes(node)
            .find(|child| is_type(tree.kind(*child))),
        K::PathType => option_path_inner(tree, lexed, source, node),
        _ => None,
    }
}

fn option_path_inner(
    tree: &SyntaxTree,
    lexed: &Lexed,
    source: &str,
    node: NodeId,
) -> Option<NodeId> {
    if tree.kind(node) != K::PathType {
        return None;
    }
    let mut direct_tokens = tree.node(node).children.iter().filter_map(|child| {
        let Child::Token(index) = child else {
            return None;
        };
        let token = lexed.tokens[*index as usize];
        (!is_trivia(token.kind) && !matches!(token.kind, T::Newline | T::Eof)).then_some(token)
    });
    let head = direct_tokens.next()?;
    if head.kind != T::Ident || head.span.text(source) != "Option" || direct_tokens.next().is_some()
    {
        return None;
    }
    let args = tree.node_of(node, K::TypeArgList)?;
    let mut types = tree
        .child_nodes(args)
        .filter(|child| is_type(tree.kind(*child)));
    let inner = types.next()?;
    types.next().is_none().then_some(inner)
}

fn comments(source: &str) -> Vec<String> {
    lexer::lex(source)
        .tokens
        .iter()
        .filter(|t| matches!(t.kind, T::Comment | T::DocComment))
        .map(|t| t.span.text(source).trim_end().to_string())
        .collect()
}

fn normalize_line_endings(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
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
    comments: Vec<Comment>,
    /// Newlines between the last comment (or the previous token) and the target.
    newlines: usize,
}

struct Piece {
    doc: DocId,
    blank_before: bool,
}

struct Builder<'a> {
    source: &'a str,
    lexed: &'a Lexed,
    tree: &'a SyntaxTree,
    arena: Arena,
    cursor: usize,
    emitted_any: bool,
    /// Whether soft layout inside a string hole has to fit on one line.
    ///
    /// Most hole expressions are rendered flat. Match arms use commas there;
    /// multi-statement blocks keep the newlines required by their grammar.
    in_hole: bool,
    pending: Vec<walk::Continuation<'a>>,
    completed: Vec<walk::Built>,
}

impl<'a> Builder<'a> {
    // ---- raw token plumbing ----

    fn kind(&self, index: usize) -> T {
        self.lexed.tokens[index].kind
    }

    fn token_text(&self, index: usize) -> &'a str {
        self.lexed.tokens[index].span.text(self.source)
    }

    /// Significant children in source order — trivia and newlines are dropped,
    /// because layout is regenerated rather than copied.
    fn kids(&self, node: NodeId) -> Vec<Kid> {
        self.tree
            .node(node)
            .children
            .iter()
            .filter_map(|child| match child {
                Child::Token(t) => {
                    let kind = self.kind(*t as usize);
                    (!is_trivia(kind) && kind != T::Newline && kind != T::Eof)
                        .then_some(Kid::Tok(*t as usize))
                }
                Child::Node(n) => Some(Kid::Node(*n)),
            })
            .collect()
    }

    fn first_tok(&self, node: NodeId) -> Option<usize> {
        let mut pending = vec![Child::Node(node)];
        while let Some(child) = pending.pop() {
            match child {
                Child::Token(t) => {
                    let kind = self.kind(t as usize);
                    if !is_trivia(kind) && kind != T::Newline && kind != T::Eof {
                        return Some(t as usize);
                    }
                }
                Child::Node(n) => pending.extend(self.tree.node(n).children.iter().rev().copied()),
            }
        }
        None
    }

    /// Consumes raw tokens up to `target`, collecting the comments and blank
    /// lines between them.
    fn gap(&mut self, target: usize) -> Gap {
        let mut comments = Vec::new();
        let mut newlines = 0usize;
        while self.cursor < target {
            let index = self.cursor;
            self.cursor += 1;
            match self.kind(index) {
                T::Newline => newlines += 1,
                T::Comment | T::DocComment => {
                    comments.push(Comment {
                        text: self.token_text(index).trim_end().to_string(),
                        own_line: newlines > 0 || !self.emitted_any,
                        blank_before: newlines >= 2,
                    });
                    newlines = 0;
                }
                _ => {}
            }
        }
        Gap { comments, newlines }
    }

    /// Emits one token, preceded by whatever comments sit in front of it.
    fn tok(&mut self, index: usize) -> DocId {
        let leading = self.gap_doc(index);
        // Never rewind: emitting out of source order would re-collect, and so
        // duplicate, comments that were already consumed.
        self.cursor = self.cursor.max(index + 1);
        self.emitted_any = true;
        let text = self.token_text(index).to_string();
        let doc = self.arena.text(text);
        self.arena.concat(vec![leading, doc])
    }

    /// Consumes a token without emitting its text (canonical separators are
    /// re-emitted by the caller), keeping any comments in front of it.
    fn skip(&mut self, index: usize) -> DocId {
        let leading = self.gap_doc(index);
        // Never rewind: emitting out of source order would re-collect, and so
        // duplicate, comments that were already consumed.
        self.cursor = self.cursor.max(index + 1);
        self.emitted_any = true;
        leading
    }

    /// Comments that land in the middle of a construct rather than between the
    /// elements of a sequence. Whether a space or a break belongs in front is a
    /// property of the *output* line, not the input, so the layout engine
    /// decides it (`soft_space` / `hardline`).
    fn gap_doc(&mut self, target: usize) -> DocId {
        let gap = self.gap(target);
        self.comment_docs(gap)
    }

    fn comment_docs(&mut self, gap: Gap) -> DocId {
        if gap.comments.is_empty() {
            return self.arena.nil();
        }
        let mut parts = Vec::new();
        for comment in gap.comments {
            if comment.own_line {
                if comment.blank_before {
                    let blank = self.arena.blank();
                    parts.push(blank);
                } else {
                    let brk = self.arena.hardline();
                    parts.push(brk);
                }
            } else {
                let space = self.arena.soft_space();
                parts.push(space);
            }
            let text = self.arena.text(comment.text);
            let nl = self.arena.hardline();
            parts.push(text);
            parts.push(nl);
        }
        self.arena.concat(parts)
    }

    /// Comments sitting just before a closing delimiter, kept inside it.
    /// The comments between what was last emitted and `target`, or `None`
    /// when there are none — which is what tells an empty pair of brackets
    /// holding a comment from one holding nothing at all.
    fn closing_comments(&mut self, target: usize) -> Option<DocId> {
        let gap = self.gap(target);
        if gap.comments.is_empty() {
            return None;
        }
        let mut parts = Vec::new();
        for comment in gap.comments {
            let brk = if comment.blank_before {
                self.arena.blank()
            } else {
                self.arena.hardline()
            };
            let text = self.arena.text(comment.text);
            parts.push(brk);
            parts.push(text);
        }
        Some(self.arena.concat(parts))
    }

    /// Own-line comments in front of `target`, as sequence pieces.
    fn leading_pieces(&mut self, target: usize, pieces: &mut Vec<Piece>) -> usize {
        let gap = self.gap(target);
        for comment in gap.comments {
            let text = self.arena.text(comment.text);
            // A comment runs to the end of its line, so nothing holding one can
            // be laid out flat. Carried as bare text it said nothing about
            // that, and a block whose only comment was a leading one still
            // measured as fitting: the separator broke the line anyway and the
            // closing brace stayed on it, giving `if c { // note` and then
            // `x } else { 0 }`.
            let brk = self.arena.break_parent();
            let doc = self.arena.concat(vec![text, brk]);
            pieces.push(Piece {
                doc,
                blank_before: comment.blank_before,
            });
        }
        gap.newlines
    }

    /// A comment on the same line as what was just emitted, and the end of
    /// that line.
    ///
    /// A separator comma between the two is skipped: which separator the author
    /// used is a layout choice, and it must not decide what a comment
    /// documents.
    ///
    /// The line ending is the whole point. A `//` comment runs to the end of
    /// its line, so whatever a caller emitted after this went *inside* it —
    /// `break_parent` breaks the enclosing groups but does not end anything.
    /// That is how a separator comma, a chain's next link, and a binary
    /// operator all came to be commented out.
    ///
    /// `None` when there is no comment, so a caller can tell "nothing here"
    /// from "a line was ended" — the difference decides whether it still owes a
    /// line break of its own.
    fn trailing_comment(&mut self) -> Option<DocId> {
        let comment = self.trailing_comment_before_break()?;
        let nl = self.arena.hardline();
        Some(self.arena.concat(vec![comment, nl]))
    }

    /// The same comment, for a caller whose very next act is a line break of
    /// its own. Ending the line twice leaves a blank one.
    fn trailing_comment_before_break(&mut self) -> Option<DocId> {
        let mut index = self.cursor;
        let mut passed_comma = false;
        loop {
            match self.lexed.tokens.get(index).map(|t| t.kind) {
                Some(T::Whitespace) => index += 1,
                Some(T::Comma) if !passed_comma => {
                    passed_comma = true;
                    index += 1;
                }
                Some(T::Comment) | Some(T::DocComment) => {
                    let text = self.token_text(index).trim_end().to_string();
                    self.cursor = index + 1;
                    let space = self.arena.soft_space();
                    let text = self.arena.text(text);
                    let brk = self.arena.break_parent();
                    return Some(self.arena.concat(vec![space, text, brk]));
                }
                _ => return None,
            }
        }
    }

    fn join_pieces(&mut self, pieces: Vec<Piece>) -> DocId {
        let mut parts = Vec::new();
        for (i, piece) in pieces.into_iter().enumerate() {
            if i > 0 {
                // A soft break rather than a hard one: a piece that already
                // ended its own line — one ending in a comment, say — would
                // otherwise be followed by a blank one.
                let sep = if piece.blank_before {
                    self.arena.blank()
                } else {
                    self.arena.hardline()
                };
                parts.push(sep);
            }
            parts.push(piece.doc);
        }
        self.arena.concat(parts)
    }

    /// One newline-separated sequence: statements, items, fields, arms.
    /// `tail_flag` marks the final element as a block's value-producing tail.
    fn sequence(
        &mut self,
        elements: &[NodeId],
        emit: walk::Emit,
        blank_between: bool,
        tail_flag: bool,
    ) -> Vec<Piece> {
        self.walk_sequence(elements, emit, blank_between, tail_flag)
    }

    // ---- module and items ----

    fn module(&mut self) -> DocId {
        let root = self.tree.root;
        let items: Vec<NodeId> = self.tree.child_nodes(root).collect();
        let mut pieces = self.sequence(&items, walk::Emit::Item, true, false);
        let end = self.lexed.tokens.len();
        self.leading_pieces(end, &mut pieces);
        self.join_pieces(pieces)
    }

    fn item(&mut self, node: NodeId, _tail: bool) -> DocId {
        match self.tree.kind(node) {
            K::ImportItem | K::EffectItem => self.dotted_path(node),
            K::StructItem => self.struct_item(node),
            K::EnumItem => self.enum_item(node),
            K::FnItem => self.fn_item(node),
            K::ConstItem => self.const_item(node),
            K::TestItem => self.test_item(node),
            _ => self.verbatim(node),
        }
    }

    /// `import std.fs as fs`, `pub effect fs.read`: keywords spaced, dots flush.
    /// Spacing follows the previous *significant* token, never the raw one —
    /// whitespace in the input must not survive into the output.
    fn dotted_path(&mut self, node: NodeId) -> DocId {
        let mut parts = Vec::new();
        let mut previous: Option<T> = None;
        self.dotted_path_into(node, &mut parts, &mut previous);
        self.arena.concat(parts)
    }

    fn dotted_path_into(&mut self, node: NodeId, parts: &mut Vec<DocId>, previous: &mut Option<T>) {
        let mut pending: Vec<_> = self.kids(node).into_iter().rev().collect();
        while let Some(kid) = pending.pop() {
            match kid {
                Kid::Tok(index) => {
                    let kind = self.kind(index);
                    let doc = self.tok(index);
                    if previous.is_some() && kind != T::Dot && *previous != Some(T::Dot) {
                        let space = self.arena.text(" ");
                        parts.push(space);
                    }
                    parts.push(doc);
                    *previous = Some(kind);
                }
                Kid::Node(inner) => pending.extend(self.kids(inner).into_iter().rev()),
            }
        }
    }

    fn struct_item(&mut self, node: NodeId) -> DocId {
        self.declaration_with_members(node, K::FieldDef, walk::Emit::Field)
    }

    /// `struct`/`enum`: a header, then newline-separated members in braces.
    /// Tokens are emitted strictly in source order — deferring the `{` past the
    /// members would let their comments be collected twice, once into the header.
    fn declaration_with_members(&mut self, node: NodeId, member: K, emit: walk::Emit) -> DocId {
        let mut head = Vec::new();
        let mut members = Vec::new();
        let mut close = None;
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => match self.kind(index) {
                    T::LBrace => {
                        let space = self.arena.text(" ");
                        head.push(space);
                        let doc = self.tok(index);
                        head.push(doc);
                    }
                    T::RBrace => close = Some(index),
                    // Separator commas belong to the members; leaving them
                    // unconsumed keeps the cursor moving forward only.
                    T::Comma => {}
                    T::Pub | T::Opaque | T::Struct | T::Enum | T::Resource => {
                        let doc = self.tok(index);
                        head.push(doc);
                        let space = self.arena.text(" ");
                        head.push(space);
                    }
                    _ => {
                        let doc = self.tok(index);
                        head.push(doc);
                    }
                },
                Kid::Node(n) if self.tree.kind(n) == member => members.push(n),
                Kid::Node(n) => {
                    let doc = self.generic_params(n);
                    head.push(doc);
                }
            }
        }
        let head = self.arena.concat(head);
        self.braced_block(head, close, &members, emit)
    }

    fn field_def(&mut self, node: NodeId, _tail: bool) -> DocId {
        let mut parts = Vec::new();
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => {
                    let is_colon = self.kind(index) == T::Colon;
                    let doc = self.tok(index);
                    parts.push(doc);
                    if is_colon {
                        let space = self.arena.text(" ");
                        parts.push(space);
                    }
                }
                Kid::Node(n) => {
                    let doc = self.type_ref(n);
                    parts.push(doc);
                }
            }
        }
        self.arena.concat(parts)
    }

    fn enum_item(&mut self, node: NodeId) -> DocId {
        self.declaration_with_members(node, K::VariantDef, walk::Emit::Variant)
    }

    fn variant_def(&mut self, node: NodeId, _tail: bool) -> DocId {
        let kids = self.kids(node);
        let mut parts = Vec::new();
        let mut payload: Vec<NodeId> = Vec::new();
        let mut open = None;
        let mut close = None;
        for kid in kids {
            match kid {
                Kid::Tok(index) => match self.kind(index) {
                    T::LParen => open = Some(index),
                    T::RParen => close = Some(index),
                    // The payload list owns its own commas.
                    T::Comma => {}
                    _ => {
                        let doc = self.tok(index);
                        parts.push(doc);
                    }
                },
                Kid::Node(n) => payload.push(n),
            }
        }
        let name = self.arena.concat(parts);
        if open.is_none() {
            return name;
        }
        let list = self.comma_list(Delims::parens(open, close), &payload, walk::Emit::Type);
        self.arena.concat(vec![name, list])
    }

    fn fn_item(&mut self, node: NodeId) -> DocId {
        let mut sig = Vec::new();
        let mut params_at = None;
        let mut uses = None;
        let mut body = None;
        let mut after_fn = false;
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => match self.kind(index) {
                    T::Pub => {
                        let doc = self.tok(index);
                        sig.push(doc);
                        let space = self.arena.text(" ");
                        sig.push(space);
                    }
                    T::Fn => {
                        let doc = self.tok(index);
                        sig.push(doc);
                        let space = self.arena.text(" ");
                        sig.push(space);
                        after_fn = true;
                    }
                    T::Arrow => {
                        let space = self.arena.text(" ");
                        sig.push(space);
                        let doc = self.tok(index);
                        sig.push(doc);
                        let space = self.arena.text(" ");
                        sig.push(space);
                    }
                    _ => {
                        let doc = self.tok(index);
                        sig.push(doc);
                    }
                },
                Kid::Node(n) => match self.tree.kind(n) {
                    K::GenericParamList => {
                        let doc = self.generic_params(n);
                        sig.push(doc);
                    }
                    K::ParamList => {
                        params_at = Some(sig.len());
                        let doc = self.param_list_in_signature(n);
                        sig.push(doc);
                    }
                    K::UsesClause => uses = Some(n),
                    K::Block => body = Some(n),
                    _ if after_fn => {
                        let doc = self.type_ref(n);
                        sig.push(doc);
                    }
                    _ => {
                        let doc = self.verbatim(n);
                        sig.push(doc);
                    }
                },
            }
        }
        // The signature decides as one, so it breaks where a signature should
        // break: at its parameters. Unless something else in it *must* break —
        // a comment carries a hard line — in which case the parameters are not
        // the reason and must not be the casualty, and get their decision back.
        let forced = sig
            .iter()
            .enumerate()
            .any(|(i, doc)| Some(i) != params_at && self.arena.must_break(*doc));
        let sig = match params_at.filter(|_| forced) {
            Some(at) => {
                sig[at] = self.arena.group(sig[at]);
                self.arena.concat(sig)
            }
            None => {
                let all = self.arena.concat(sig);
                self.arena.group(all)
            }
        };
        let head = match uses {
            Some(clause) => {
                // A comment on the signature's own line is about the
                // signature. It used to be swept into the clause and re-emitted
                // after the effect row, where the same words are a remark about
                // the effects instead.
                let same_line = self
                    .trailing_comment_before_break()
                    .unwrap_or_else(|| self.arena.nil());
                let uses_doc = self.uses_clause(clause);
                // A comment after the clause is part of the header, so that it
                // lands in the same place whether or not the author's newline
                // put it inside the clause's own node.
                let trailing = self
                    .trailing_comment_before_break()
                    .unwrap_or_else(|| self.arena.nil());
                let line = self.arena.line();
                let inner = self.arena.concat(vec![line, uses_doc, trailing]);
                let inner = self.arena.indent(inner);
                let tail = self.arena.line();
                let group = self.arena.concat(vec![sig, same_line, inner, tail]);
                self.arena.group(group)
            }
            None => {
                let space = self.arena.text(" ");
                self.arena.concat(vec![sig, space])
            }
        };
        let block = match body {
            Some(block) => self.block(block, false, true),
            None => self.arena.nil(),
        };
        self.arena.concat(vec![head, block])
    }

    /// Effects are sorted, so the formatter and `wzi fix` can never disagree
    /// about how one effect set is spelled (docs/design/effects.md).
    fn uses_clause(&mut self, node: NodeId) -> DocId {
        // An effect row inside a function *type* keeps its parentheses: they are
        // what tells its comma from the comma between two parameters.
        let parenthesised = self
            .kids(node)
            .iter()
            .any(|kid| matches!(kid, Kid::Tok(index) if self.kind(*index) == T::LParen));
        let mut parts = Vec::new();
        let mut paths: Vec<String> = Vec::new();
        let mut stray: Vec<String> = Vec::new();
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => match self.kind(index) {
                    T::Uses => {
                        // A comment on its own line before `uses` stays before
                        // it: there is nothing after it on that line to comment
                        // out, which is the only reason the ones inside the row
                        // have to move.
                        let mut before = Vec::new();
                        self.collect_comments(index, &mut before);
                        for comment in before {
                            let text = self.arena.text(comment);
                            parts.push(text);
                            let brk = self.arena.hardline();
                            parts.push(brk);
                        }
                        let doc = self.tok(index);
                        parts.push(doc);
                    }
                    _ => self.consume_quietly(index, &mut stray),
                },
                Kid::Node(path) => {
                    let mut text = String::new();
                    for kid in self.kids(path) {
                        if let Kid::Tok(index) = kid {
                            self.collect_comments(index, &mut stray);
                            self.cursor = self.cursor.max(index + 1);
                            self.emitted_any = true;
                            text.push_str(self.token_text(index));
                        }
                    }
                    paths.push(text);
                }
            }
        }
        paths.sort();
        paths.dedup();
        // A comma list like any other, rather than one text node with no break
        // in it. An effect row is the one construct a *machine* grows — `wzi
        // fix` maintains it and `wzi merge` resolves a conflict to the union —
        // so it is the one most likely to arrive too wide, and it was the only
        // thing the formatter emitted past 90 columns.
        let rendered = if paths.is_empty() {
            self.arena.text(if parenthesised { " ()" } else { " " })
        } else {
            // One document per path, so the two shapes below can put the first
            // one where each of them needs it.
            let mut row: Vec<DocId> = Vec::new();
            for (i, path) in paths.iter().enumerate() {
                let text = self.arena.text(path.clone());
                if i == 0 {
                    row.push(text);
                } else {
                    let comma = self.arena.text(",");
                    let line = self.arena.line();
                    row.push(self.arena.concat(vec![comma, line, text]));
                }
            }
            if parenthesised {
                let row = self.arena.concat(row.clone());
                let open = self.arena.text(" (");
                let sl = self.arena.softline();
                let inner = self.arena.concat(vec![sl, row]);
                let inner = self.arena.indent(inner);
                let sl = self.arena.softline();
                let close = self.arena.text(")");
                let all = self.arena.concat(vec![open, inner, sl, close]);
                self.arena.group(all)
            } else {
                // The first path stays on the `uses` line. spec/01 continues a
                // line that ends with a comma, and `uses` is not one — so a
                // break straight after the keyword ends the clause instead, and
                // the result does not parse.
                let space = self.arena.text(" ");
                let head = row.remove(0);
                let rest = self.arena.concat(row);
                let rest = self.arena.indent(rest);
                let all = self.arena.concat(vec![space, head, rest]);
                self.arena.group(all)
            }
        };
        parts.push(rendered);
        // A comment inside an effect row goes after the whole row: dropping it
        // in the middle would comment out the rest of the clause.
        for (i, comment) in stray.into_iter().enumerate() {
            let lead = if i == 0 {
                self.arena.soft_space()
            } else {
                self.arena.hardline()
            };
            let text = self.arena.text(comment);
            parts.push(lead);
            parts.push(text);
            let brk = self.arena.break_parent();
            parts.push(brk);
        }
        self.arena.concat(parts)
    }

    fn collect_comments(&mut self, target: usize, out: &mut Vec<String>) {
        let gap = self.gap(target);
        out.extend(gap.comments.into_iter().map(|c| c.text));
    }

    fn consume_quietly(&mut self, index: usize, out: &mut Vec<String>) {
        self.collect_comments(index, out);
        self.cursor = self.cursor.max(index + 1);
        self.emitted_any = true;
    }

    fn const_item(&mut self, node: NodeId) -> DocId {
        let mut parts = Vec::new();
        let mut seen_eq = false;
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => match self.kind(index) {
                    T::Pub | T::Let => {
                        let doc = self.tok(index);
                        parts.push(doc);
                        let space = self.arena.text(" ");
                        parts.push(space);
                    }
                    T::Colon => {
                        let doc = self.tok(index);
                        parts.push(doc);
                        let space = self.arena.text(" ");
                        parts.push(space);
                    }
                    T::Eq => {
                        let space = self.arena.text(" ");
                        parts.push(space);
                        let doc = self.tok(index);
                        parts.push(doc);
                        seen_eq = true;
                    }
                    _ => {
                        let doc = self.tok(index);
                        parts.push(doc);
                    }
                },
                Kid::Node(n) => {
                    if seen_eq {
                        let value = self.expr(n, false);
                        let line = self.arena.line();
                        let inner = self.arena.concat(vec![line, value]);
                        let inner = self.arena.indent(inner);
                        let doc = self.arena.group(inner);
                        parts.push(doc);
                    } else {
                        let doc = self.type_ref(n);
                        parts.push(doc);
                    }
                }
            }
        }
        self.arena.concat(parts)
    }

    fn test_item(&mut self, node: NodeId) -> DocId {
        let mut parts = Vec::new();
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => {
                    let doc = self.tok(index);
                    parts.push(doc);
                    let space = self.arena.text(" ");
                    parts.push(space);
                }
                Kid::Node(n) => match self.tree.kind(n) {
                    K::Block => {
                        let doc = self.block(n, false, false);
                        parts.push(doc);
                    }
                    _ => {
                        let doc = self.expr(n, false);
                        parts.push(doc);
                        let space = self.arena.text(" ");
                        parts.push(space);
                    }
                },
            }
        }
        self.arena.concat(parts)
    }

    fn generic_params(&mut self, node: NodeId) -> DocId {
        let (open, close, params) = self.split_delimited(node);
        self.comma_list(
            Delims::angles(open, close),
            &params,
            walk::Emit::GenericParam,
        )
    }

    /// `T`, or `T: Ord + Hash`.
    fn generic_param(&mut self, node: NodeId) -> DocId {
        let mut parts = Vec::new();
        for kid in self.kids(node) {
            let Kid::Tok(index) = kid else { continue };
            match self.kind(index) {
                T::Colon => {
                    let doc = self.tok(index);
                    parts.push(doc);
                    let space = self.arena.text(" ");
                    parts.push(space);
                }
                T::Plus => {
                    let space = self.arena.text(" ");
                    parts.push(space);
                    let doc = self.tok(index);
                    parts.push(doc);
                    let space = self.arena.text(" ");
                    parts.push(space);
                }
                _ => {
                    let doc = self.tok(index);
                    parts.push(doc);
                }
            }
        }
        self.arena.concat(parts)
    }

    // ---- blocks and statements ----

    /// `head` + `{ ... }` where the braced part holds a newline-separated
    /// sequence (struct fields, enum variants).
    fn braced_block(
        &mut self,
        head: DocId,
        close: Option<usize>,
        elements: &[NodeId],
        emit: walk::Emit,
    ) -> DocId {
        self.walk_braced(head, close, elements, emit)
    }

    /// A block. `inline_allowed` permits `{ expr }` on one line when the block
    /// holds exactly one expression statement and it fits; `value_tail` marks
    /// blocks whose final expression is their value, so an `if` there is an
    /// expression rather than a statement.
    fn block(&mut self, node: NodeId, inline_allowed: bool, value_tail: bool) -> DocId {
        self.walk(node, walk::Emit::Block(inline_allowed, value_tail, true))
    }

    /// Whether a statement is a control-flow form that always takes its own lines.
    fn stmt_is_control(&self, node: NodeId) -> bool {
        let Some(Kid::Node(inner)) = self.kids(node).into_iter().next() else {
            return false;
        };
        matches!(
            self.tree.kind(inner),
            K::MatchExpr | K::Block | K::ForStmt | K::WhileStmt | K::LoopStmt | K::IfExpr
        )
    }

    /// Whether a value already carries its own break points, so putting it
    /// after `=` needs no second one. A prefix keeps whatever its operand had:
    /// `spawn f(x)` breaks exactly where `f(x)` would.
    fn breaks_itself(&self, mut node: NodeId) -> bool {
        loop {
            match self.tree.kind(node) {
                K::MatchExpr
                | K::IfExpr
                | K::ListExpr
                | K::MapExpr
                | K::TupleExpr
                | K::ParenExpr
                | K::CallExpr
                | K::Block => return true,
                K::UnaryExpr | K::RefExpr | K::TryExpr | K::SpawnExpr | K::ScopeExpr => {
                    let Some(inner) = self
                        .kids(node)
                        .into_iter()
                        .filter_map(|kid| match kid {
                            Kid::Node(inner) => Some(inner),
                            Kid::Tok(_) => None,
                        })
                        .next_back()
                    else {
                        return false;
                    };
                    node = inner;
                }
                _ => return false,
            }
        }
    }

    // ---- expressions ----

    fn expr(&mut self, node: NodeId, stmt_pos: bool) -> DocId {
        self.walk(node, walk::Emit::Expr(stmt_pos))
    }

    /// Tokens with no spacing between them — names, literals, dotted paths.
    fn tokens_flush(&mut self, node: NodeId) -> DocId {
        let mut parts = Vec::new();
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => {
                    let doc = self.tok(index);
                    parts.push(doc);
                }
                Kid::Node(n) => {
                    let doc = self.verbatim(n);
                    parts.push(doc);
                }
            }
        }
        self.arena.concat(parts)
    }

    /// A signature's parameter list, without a group of its own.
    ///
    /// A signature too long for one line breaks at its parameters, and in its
    /// own group the list never got the chance: measuring it stops at the
    /// first break anything after it could take, so
    /// `fn f(a: A, b: B) -> Result<T, E>` reported that the parameters fitted
    /// and broke the return type instead. [Self::fn_item] gives the group
    /// back when something else in the signature has to break anyway.
    fn param_list_in_signature(&mut self, node: NodeId) -> DocId {
        let (open, close, params) = self.split_delimited(node);
        self.comma_list_inner(Delims::parens(open, close), &params, walk::Emit::Param)
    }

    fn last_tok(&self, node: NodeId) -> Option<usize> {
        let mut pending = vec![Child::Node(node)];
        while let Some(child) = pending.pop() {
            match child {
                Child::Token(t) => {
                    let kind = self.kind(t as usize);
                    if !is_trivia(kind) && kind != T::Newline && kind != T::Eof {
                        return Some(t as usize);
                    }
                }
                Child::Node(n) => pending.extend(self.tree.node(n).children.iter().copied()),
            }
        }
        None
    }

    fn hole_needs_lines(&self, root: NodeId) -> bool {
        let mut pending = vec![root];
        while let Some(node) = pending.pop() {
            let children = &self.tree.node(node).children;
            if self.tree.kind(node) == K::Block
                && children
                    .iter()
                    .filter(|child| matches!(child, Child::Node(_)))
                    .nth(1)
                    .is_some()
            {
                return true;
            }
            pending.extend(children.iter().filter_map(|child| match child {
                Child::Node(inner) => Some(*inner),
                Child::Token(_) => None,
            }));
        }
        false
    }

    // ---- types ----

    fn type_ref(&mut self, node: NodeId) -> DocId {
        self.walk(node, walk::Emit::Type)
    }

    fn optional_needs_explicit_form(&self, inner: NodeId) -> bool {
        self.tree.kind(inner) == K::FnType
            || semantic_optional_inner(self.tree, self.lexed, self.source, inner).is_some()
    }

    fn type_path_has_comments(&self, node: NodeId) -> bool {
        let Some(first) = self.first_tok(node) else {
            return false;
        };
        let Some(last) = self.last_tok(node) else {
            return false;
        };
        (first..=last).any(|index| matches!(self.kind(index), T::Comment | T::DocComment))
    }

    // ---- shared delimiter machinery ----

    /// Splits a delimited node into its opening token, closing token, and
    /// element nodes; separator commas stay in the token stream for `comma_list`.
    fn split_delimited(&self, node: NodeId) -> (Option<usize>, Option<usize>, Vec<NodeId>) {
        let mut open = None;
        let mut close = None;
        let mut elements = Vec::new();
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => match self.kind(index) {
                    T::LParen | T::LBracket | T::Lt if open.is_none() => open = Some(index),
                    T::RParen | T::RBracket | T::Gt => close = Some(index),
                    _ => {}
                },
                Kid::Node(n) => elements.push(n),
            }
        }
        (open, close, elements)
    }

    /// `open a, b, c close` — flat when it fits, one element per line with a
    /// trailing comma when it does not.
    fn comma_list(&mut self, delims: Delims, elements: &[NodeId], emit: walk::Emit) -> DocId {
        self.walk_list(delims, elements, emit, true)
    }

    /// The list without a group of its own, for a caller that owns the
    /// decision to break it.
    fn comma_list_inner(&mut self, delims: Delims, elements: &[NodeId], emit: walk::Emit) -> DocId {
        self.walk_list(delims, elements, emit, false)
    }

    /// The comma that separates the element just emitted from the next one, if
    /// the author wrote one.
    fn next_comma(&self) -> Option<usize> {
        let mut index = self.cursor;
        loop {
            match self.lexed.tokens.get(index).map(|t| t.kind) {
                Some(T::Whitespace) | Some(T::Newline) => index += 1,
                Some(T::Comma) => return Some(index),
                _ => return None,
            }
        }
    }

    /// Last resort: emit a node's tokens with single spaces. Reached only by
    /// node kinds the formatter has no rule for, which the parser never
    /// produces for a clean program.
    fn verbatim(&mut self, node: NodeId) -> DocId {
        let mut pending = vec![(self.kids(node).into_iter(), Vec::new())];
        loop {
            let (kids, parts) = pending.last_mut().expect("a verbatim frame");
            let doc = match kids.next() {
                Some(Kid::Tok(index)) => self.tok(index),
                Some(Kid::Node(inner)) => {
                    pending.push((self.kids(inner).into_iter(), Vec::new()));
                    continue;
                }
                None => {
                    let (_, parts) = pending.pop().expect("a completed verbatim frame");
                    let doc = self.arena.concat(parts);
                    let Some((_, parts)) = pending.last_mut() else {
                        return doc;
                    };
                    if !parts.is_empty() {
                        parts.push(self.arena.text(" "));
                    }
                    parts.push(doc);
                    continue;
                }
            };
            if !parts.is_empty() {
                let space = self.arena.text(" ");
                parts.push(space);
            }
            parts.push(doc);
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
mod tests;

/// One line, from something rendered over several.
///
/// A width nothing reaches still does not stop a *hard* line — a nested `if` or
/// `match` takes its own lines whatever the width — and a newline is followed by
/// the indentation the next line starts with. Replacing only the newline left
/// that indentation behind, so `else { if` came back as `else {     if`: five
/// spaces inside a string literal, put there by the formatter.
///
/// Only the run of spaces immediately after a newline is removed, which is
/// exactly what the renderer wrote. Spaces inside a nested string literal are
/// preceded by its opening quote, never by a newline, so they are left alone.
fn flatten(rendered: &str) -> String {
    let mut out = String::with_capacity(rendered.len());
    let mut chars = rendered.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\n' {
            out.push(c);
            continue;
        }
        while chars.peek() == Some(&' ') {
            chars.next();
        }
        out.push(' ');
    }
    out
}
