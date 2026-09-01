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

mod doc;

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
    let kind = tree.kind(node);
    if let Some(inner) = semantic_optional_inner(tree, lexed, source, node) {
        out.push((K::OptionalType, String::new()));
        shape_of(tree, lexed, source, inner, out);
        return;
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
        return;
    }
    for child in &tree.node(node).children {
        match child {
            Child::Token(index) => {
                let token = lexed.tokens[*index as usize];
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
            }
            Child::Node(inner) => shape_of(tree, lexed, source, *inner, out),
        }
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
        for child in &self.tree.node(node).children {
            match child {
                Child::Token(t) => {
                    let kind = self.kind(*t as usize);
                    if !is_trivia(kind) && kind != T::Newline && kind != T::Eof {
                        return Some(*t as usize);
                    }
                }
                Child::Node(n) => {
                    if let Some(found) = self.first_tok(*n) {
                        return Some(found);
                    }
                }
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
        emit: fn(&mut Self, NodeId, bool) -> DocId,
        blank_between: bool,
        tail_flag: bool,
    ) -> Vec<Piece> {
        let mut pieces: Vec<Piece> = Vec::new();
        let mut prev_element: Option<K> = None;
        let last = elements.len().saturating_sub(1);
        for (index, &element) in elements.iter().enumerate() {
            let Some(first) = self.first_tok(element) else {
                continue;
            };
            // Consecutive imports read as one block, so they are not separated.
            let separate = blank_between
                && !(prev_element == Some(K::ImportItem)
                    && self.tree.kind(element) == K::ImportItem);
            let before = pieces.len();
            let newlines = self.leading_pieces(first, &mut pieces);
            let commented = pieces.len() > before;
            if separate && prev_element.is_some() && commented {
                pieces[before].blank_before = true;
            }
            let doc = emit(self, element, tail_flag && index == last);
            // The sequence puts a line between pieces, so the comment's own is
            // the one that would be doubled.
            let doc = match self.trailing_comment() {
                Some(trailing) => self.arena.concat(vec![doc, trailing]),
                None => doc,
            };
            let blank = !pieces.is_empty()
                && (newlines >= 2 || (separate && prev_element.is_some() && !commented));
            pieces.push(Piece {
                doc,
                blank_before: blank,
            });
            prev_element = Some(self.tree.kind(element));
        }
        pieces
    }

    // ---- module and items ----

    fn module(&mut self) -> DocId {
        let root = self.tree.root;
        let items: Vec<NodeId> = self.tree.child_nodes(root).collect();
        let mut pieces = self.sequence(&items, Self::item, true, false);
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
        for kid in self.kids(node) {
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
                Kid::Node(inner) => self.dotted_path_into(inner, parts, previous),
            }
        }
    }

    fn struct_item(&mut self, node: NodeId) -> DocId {
        self.declaration_with_members(node, K::FieldDef, Self::field_def)
    }

    /// `struct`/`enum`: a header, then newline-separated members in braces.
    /// Tokens are emitted strictly in source order — deferring the `{` past the
    /// members would let their comments be collected twice, once into the header.
    fn declaration_with_members(
        &mut self,
        node: NodeId,
        member: K,
        emit: fn(&mut Self, NodeId, bool) -> DocId,
    ) -> DocId {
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
        self.declaration_with_members(node, K::VariantDef, Self::variant_def)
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
        let list = self.comma_list(Delims::parens(open, close), &payload, Self::type_ref);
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
        self.comma_list(Delims::angles(open, close), &params, Self::generic_param)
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
        emit: fn(&mut Self, NodeId, bool) -> DocId,
    ) -> DocId {
        let mut pieces = self.sequence(elements, emit, false, false);
        if let Some(close) = close {
            self.leading_pieces(close, &mut pieces);
        }
        let close_doc = match close {
            Some(close) => self.tok(close),
            None => self.arena.nil(),
        };
        if pieces.is_empty() {
            return self.arena.concat(vec![head, close_doc]);
        }
        let body = self.join_pieces(pieces);
        let nl = self.arena.hardline();
        let body = self.arena.concat(vec![nl, body]);
        let body = self.arena.indent(body);
        let nl = self.arena.hardline();
        self.arena.concat(vec![head, body, nl, close_doc])
    }

    /// A block. `inline_allowed` permits `{ expr }` on one line when the block
    /// holds exactly one expression statement and it fits; `value_tail` marks
    /// blocks whose final expression is their value, so an `if` there is an
    /// expression rather than a statement.
    fn block(&mut self, node: NodeId, inline_allowed: bool, value_tail: bool) -> DocId {
        self.block_grouped(node, inline_allowed, value_tail, true)
    }

    fn block_grouped(
        &mut self,
        node: NodeId,
        inline_allowed: bool,
        value_tail: bool,
        group_inline: bool,
    ) -> DocId {
        let kids = self.kids(node);
        let mut open = None;
        let mut close = None;
        let mut stmts = Vec::new();
        for kid in kids {
            match kid {
                Kid::Tok(index) => match self.kind(index) {
                    T::LBrace => open = Some(index),
                    T::RBrace => close = Some(index),
                    _ => {}
                },
                Kid::Node(n) => stmts.push(n),
            }
        }
        let open_doc = match open {
            Some(open) => self.tok(open),
            None => self.arena.nil(),
        };
        let inline = inline_allowed
            && stmts.len() == 1
            && self.tree.kind(stmts[0]) == K::ExprStmt
            && !self.stmt_is_control(stmts[0]);
        let mut pieces = self.sequence(&stmts, Self::stmt, false, value_tail);
        if let Some(close) = close {
            self.leading_pieces(close, &mut pieces);
        }
        let close_doc = match close {
            Some(close) => self.tok(close),
            None => self.arena.nil(),
        };
        if pieces.is_empty() {
            return self.arena.concat(vec![open_doc, close_doc]);
        }
        let body = self.join_pieces(pieces);
        if inline {
            let open_line = self.arena.line();
            let inner = self.arena.concat(vec![open_line, body]);
            let inner = self.arena.indent(inner);
            let close_line = self.arena.line();
            let all = self
                .arena
                .concat(vec![open_doc, inner, close_line, close_doc]);
            return if group_inline {
                self.arena.group(all)
            } else {
                all
            };
        }
        let nl = self.arena.hardline();
        let inner = self.arena.concat(vec![nl, body]);
        let inner = self.arena.indent(inner);
        // Soft, so a last statement that already ended its own line — one
        // carrying a trailing comment — is not followed by a blank one.
        let nl = self.arena.hardline();
        self.arena.concat(vec![open_doc, inner, nl, close_doc])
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

    fn stmt(&mut self, node: NodeId, tail: bool) -> DocId {
        match self.tree.kind(node) {
            K::LetStmt => self.let_stmt(node),
            K::AssignStmt => self.assign_stmt(node),
            K::ForStmt | K::WhileStmt | K::LoopStmt => self.loop_stmt(node),
            K::ReturnStmt => self.keyword_stmt(node),
            K::AssertStmt => self.assert_stmt(node),
            K::BreakStmt | K::ContinueStmt => self.keyword_stmt(node),
            K::ExprStmt => {
                let kids = self.kids(node);
                match kids.into_iter().next() {
                    Some(Kid::Node(inner)) => self.expr(inner, !tail),
                    _ => self.verbatim(node),
                }
            }
            _ => self.verbatim(node),
        }
    }

    fn let_stmt(&mut self, node: NodeId) -> DocId {
        let mut parts = Vec::new();
        let mut seen_eq = false;
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => match self.kind(index) {
                    T::Let | T::Var => {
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
                    let doc = if seen_eq {
                        self.assigned_value(n)
                    } else if is_type(self.tree.kind(n)) {
                        self.type_ref(n)
                    } else {
                        self.pattern(n)
                    };
                    parts.push(doc);
                }
            }
        }
        self.arena.concat(parts)
    }

    /// The right-hand side of `=`: stays on the line if it fits, otherwise
    /// starts an indented continuation.
    fn assigned_value(&mut self, node: NodeId) -> DocId {
        let value = self.expr(node, false);
        if self.breaks_itself(node) {
            let space = self.arena.text(" ");
            return self.arena.concat(vec![space, value]);
        }
        let line = self.arena.line();
        let inner = self.arena.concat(vec![line, value]);
        let inner = self.arena.indent(inner);
        self.arena.group(inner)
    }

    /// Whether a value already carries its own break points, so putting it
    /// after `=` needs no second one. A prefix keeps whatever its operand had:
    /// `spawn f(x)` breaks exactly where `f(x)` would.
    fn breaks_itself(&self, node: NodeId) -> bool {
        match self.tree.kind(node) {
            K::MatchExpr
            | K::IfExpr
            | K::ListExpr
            | K::MapExpr
            | K::TupleExpr
            | K::ParenExpr
            | K::CallExpr
            | K::Block => true,
            K::UnaryExpr | K::RefExpr | K::TryExpr | K::SpawnExpr | K::ScopeExpr => self
                .kids(node)
                .into_iter()
                .filter_map(|kid| match kid {
                    Kid::Node(inner) => Some(inner),
                    Kid::Tok(_) => None,
                })
                .next_back()
                .is_some_and(|inner| self.breaks_itself(inner)),
            _ => false,
        }
    }

    fn assign_stmt(&mut self, node: NodeId) -> DocId {
        let mut parts = Vec::new();
        let mut seen_op = false;
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => {
                    let space = self.arena.text(" ");
                    parts.push(space);
                    let doc = self.tok(index);
                    parts.push(doc);
                    seen_op = true;
                }
                Kid::Node(n) => {
                    let doc = if seen_op {
                        self.assigned_value(n)
                    } else {
                        self.expr(n, false)
                    };
                    parts.push(doc);
                }
            }
        }
        self.arena.concat(parts)
    }

    fn loop_stmt(&mut self, node: NodeId) -> DocId {
        let mut parts = Vec::new();
        let mut body: Option<NodeId> = None;
        let mut flush_next = false;
        let kids = self.kids(node);
        let last_block = kids
            .iter()
            .rposition(|kid| matches!(kid, Kid::Node(n) if self.tree.kind(*n) == K::Block));
        for (i, kid) in kids.into_iter().enumerate() {
            match kid {
                Kid::Tok(index) => match self.kind(index) {
                    T::For | T::While | T::Loop => {
                        let doc = self.tok(index);
                        parts.push(doc);
                    }
                    T::In | T::Inout | T::Amp => {
                        let space = self.arena.text(" ");
                        parts.push(space);
                        let doc = self.tok(index);
                        parts.push(doc);
                        flush_next = self.kind(index) == T::Amp;
                    }
                    _ => {
                        let doc = self.tok(index);
                        parts.push(doc);
                    }
                },
                Kid::Node(n) => {
                    if Some(i) == last_block {
                        body = Some(n);
                        continue;
                    }
                    if !flush_next {
                        let space = self.arena.text(" ");
                        parts.push(space);
                    }
                    flush_next = false;
                    let doc = if is_pattern(self.tree.kind(n)) {
                        self.pattern(n)
                    } else {
                        self.expr(n, false)
                    };
                    parts.push(doc);
                }
            }
        }
        if let Some(body) = body {
            let space = self.arena.text(" ");
            parts.push(space);
            let doc = self.block(body, false, false);
            parts.push(doc);
        }
        self.arena.concat(parts)
    }

    fn keyword_stmt(&mut self, node: NodeId) -> DocId {
        let mut parts = Vec::new();
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => {
                    let doc = self.tok(index);
                    parts.push(doc);
                }
                Kid::Node(n) => {
                    let space = self.arena.text(" ");
                    parts.push(space);
                    let doc = self.expr(n, false);
                    parts.push(doc);
                }
            }
        }
        self.arena.concat(parts)
    }

    fn assert_stmt(&mut self, node: NodeId) -> DocId {
        let mut parts = Vec::new();
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => match self.kind(index) {
                    T::Comma => {
                        let doc = self.skip(index);
                        parts.push(doc);
                        let comma = self.arena.text(",");
                        parts.push(comma);
                    }
                    _ => {
                        let doc = self.tok(index);
                        parts.push(doc);
                    }
                },
                Kid::Node(n) => {
                    let space = self.arena.text(" ");
                    parts.push(space);
                    let doc = self.expr(n, false);
                    parts.push(doc);
                }
            }
        }
        self.arena.concat(parts)
    }

    // ---- expressions ----

    fn expr(&mut self, node: NodeId, stmt_pos: bool) -> DocId {
        match self.tree.kind(node) {
            K::NameExpr | K::LiteralExpr => self.tokens_flush(node),
            K::StringExpr => self.string_expr(node),
            K::ParenExpr => self.paren_expr(node),
            K::TupleExpr => self.tuple_expr(node),
            K::ListExpr => self.list_expr(node),
            K::MapExpr => self.map_expr(node),
            K::UnaryExpr => self.unary_expr(node),
            K::RefExpr => self.unary_expr(node),
            K::BinaryExpr => self.binary_expr(node),
            K::RangeExpr => self.range_expr(node),
            K::TryExpr | K::SpawnExpr | K::ScopeExpr => self.keyword_expr(node),
            K::ReturnStmt | K::BreakStmt | K::ContinueStmt => self.keyword_stmt(node),
            K::FieldExpr | K::CallExpr | K::IndexExpr => self.postfix_chain(node),
            K::IfExpr => self.if_expr(node, stmt_pos),
            K::MatchExpr => self.match_expr(node),
            K::ClosureExpr => self.closure_expr(node),
            K::Block => self.block(node, false, true),
            _ => self.verbatim(node),
        }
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

    fn paren_expr(&mut self, node: NodeId) -> DocId {
        let mut open = self.arena.nil();
        let mut close = None;
        let mut inner = Vec::new();
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => match self.kind(index) {
                    T::RParen => close = Some(index),
                    T::LParen if inner.is_empty() => open = self.tok(index),
                    _ => {
                        let doc = self.tok(index);
                        inner.push(doc);
                    }
                },
                Kid::Node(n) => {
                    let doc = self.expr(n, false);
                    inner.push(doc);
                }
            }
        }
        // Comments just before the closer sit inside it, one level in, the way
        // they do in every other bracketed construct. Without the indent a
        // comment alone in a pair of parentheses came out level with them.
        let trailing_inside = close
            .and_then(|index| self.closing_comments(index))
            .unwrap_or_else(|| self.arena.nil());
        let close_doc = match close {
            Some(index) => self.tok(index),
            None => self.arena.nil(),
        };
        let lead = self.arena.softline();
        let mut body = vec![lead];
        body.append(&mut inner);
        body.push(trailing_inside);
        let body = self.arena.concat(body);
        let body = self.arena.indent(body);
        let sl = self.arena.softline();
        let all = self.arena.concat(vec![open, body, sl, close_doc]);
        self.arena.group(all)
    }

    fn tuple_expr(&mut self, node: NodeId) -> DocId {
        let (open, close, elements) = self.split_delimited(node);
        let single = elements.len() == 1;
        self.comma_list(
            Delims::parens(open, close).keeping_comma(single),
            &elements,
            Self::expr_value,
        )
    }

    fn list_expr(&mut self, node: NodeId) -> DocId {
        let (open, close, elements) = self.split_delimited(node);
        self.comma_list(Delims::brackets(open, close), &elements, Self::expr_value)
    }

    fn type_arg_list_expr(&mut self, node: NodeId) -> DocId {
        let (open, close, types) = self.split_delimited(node);
        self.comma_list(Delims::angles(open, close), &types, Self::type_ref)
    }

    fn map_expr(&mut self, node: NodeId) -> DocId {
        let (open, close, elements) = self.split_delimited(node);
        self.comma_list(Delims::brackets(open, close), &elements, Self::map_entry)
    }

    fn map_entry(&mut self, node: NodeId) -> DocId {
        let mut parts = Vec::new();
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => {
                    let doc = self.tok(index);
                    parts.push(doc);
                    let space = self.arena.text(" ");
                    parts.push(space);
                }
                Kid::Node(n) => {
                    let doc = self.expr(n, false);
                    parts.push(doc);
                }
            }
        }
        self.arena.concat(parts)
    }

    fn expr_value(&mut self, node: NodeId) -> DocId {
        self.expr(node, false)
    }

    fn unary_expr(&mut self, node: NodeId) -> DocId {
        let mut parts = Vec::new();
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => {
                    let doc = self.tok(index);
                    parts.push(doc);
                }
                Kid::Node(n) => {
                    let doc = self.expr(n, false);
                    parts.push(doc);
                }
            }
        }
        self.arena.concat(parts)
    }

    /// `a && b` breaks with the operator **leading** its line ([ADR-0096]),
    /// which is the form the parser accepts and the one a reader can add a
    /// conjunct to without touching the line above.
    fn binary_expr(&mut self, node: NodeId) -> DocId {
        let kids = self.kids(node);
        let mut lhs = None;
        let mut op = Vec::new();
        let mut rhs = None;
        for kid in kids {
            match kid {
                Kid::Node(n) if lhs.is_none() => lhs = Some(n),
                Kid::Node(n) => rhs = Some(n),
                Kid::Tok(index) => op.push(index),
            }
        }
        let mut head = Vec::new();
        if let Some(lhs) = lhs {
            let doc = self.expr(lhs, false);
            head.push(doc);
        }
        let mut operator = Vec::new();
        for index in op {
            let doc = self.tok(index);
            operator.push(doc);
        }
        let Some(rhs) = rhs else {
            let mut parts = head;
            for doc in operator {
                let space = self.arena.text(" ");
                parts.push(space);
                parts.push(doc);
            }
            return self.arena.concat(parts);
        };
        let value = self.expr(rhs, false);
        let line = self.arena.line();
        let space = self.arena.text(" ");
        let mut tail = vec![line];
        tail.extend(operator);
        tail.push(space);
        tail.push(value);
        let tail = self.arena.concat(tail);
        let tail = self.arena.indent(tail);
        let head = self.arena.concat(head);
        let all = self.arena.concat(vec![head, tail]);
        self.arena.group(all)
    }

    fn range_expr(&mut self, node: NodeId) -> DocId {
        self.unary_expr(node)
    }

    /// A keyword and the expression it takes: `try e`, `spawn e`, `scope { }`.
    fn keyword_expr(&mut self, node: NodeId) -> DocId {
        let mut parts = Vec::new();
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => {
                    let doc = self.tok(index);
                    parts.push(doc);
                    let space = self.arena.text(" ");
                    parts.push(space);
                }
                Kid::Node(n) => {
                    let doc = self.expr(n, false);
                    parts.push(doc);
                }
            }
        }
        self.arena.concat(parts)
    }

    /// `a.b(c)?.d[0]` — a chain of two or more links breaks leading-dot style.
    fn postfix_chain(&mut self, node: NodeId) -> DocId {
        let mut spine = Vec::new();
        let mut base = node;
        while matches!(
            self.tree.kind(base),
            K::FieldExpr | K::CallExpr | K::IndexExpr
        ) {
            let Some(Kid::Node(inner)) = self.kids(base).into_iter().next() else {
                break;
            };
            spine.push(base);
            base = inner;
        }
        if spine.is_empty() {
            // A postfix node whose first child is not the receiver: nothing to
            // chain, so fall back to plain token order.
            return self.tokens_flush(node);
        }
        spine.reverse();
        let base_doc = self.expr(base, false);

        let mut links: Vec<(bool, DocId)> = Vec::new();
        let last_link = spine.len() - 1;
        for (link_index, link) in spine.into_iter().enumerate() {
            let mut parts = Vec::new();
            let mut pending_dot = None;
            // Whether a line may be broken before this link.
            let mut is_dot = false;
            for (i, kid) in self.kids(link).into_iter().enumerate() {
                if i == 0 {
                    continue; // the base, already emitted
                }
                match kid {
                    Kid::Tok(index) => {
                        if matches!(self.kind(index), T::Dot | T::QuestionDot) {
                            is_dot = true;
                            let leading = self.gap_doc(index);
                            let token = self.tok(index);
                            pending_dot = Some((leading, token));
                            continue;
                        }
                        if let Some((leading, dot)) = pending_dot.take() {
                            let between = self.gap_doc(index);
                            parts.extend([leading, between, dot]);
                        }
                        let doc = self.tok(index);
                        parts.push(doc);
                    }
                    Kid::Node(n) => {
                        if let Some((leading, dot)) = pending_dot.take() {
                            let between = self
                                .first_tok(n)
                                .map(|index| self.gap_doc(index))
                                .unwrap_or_else(|| self.arena.nil());
                            parts.extend([leading, between, dot]);
                        }
                        let doc = match self.tree.kind(n) {
                            K::ArgList => self.arg_list(n),
                            K::TypeArgList => self.type_arg_list_expr(n),
                            _ => self.expr(n, false),
                        };
                        parts.push(doc);
                    }
                }
            }
            if let Some((leading, dot)) = pending_dot {
                parts.extend([leading, dot]);
            }
            // A comment between two links belongs to the earlier one, not to
            // the next `.`. A comment after the *last* link is not the chain's
            // to place: the construct around it still has a comma or a closing
            // bracket to emit, and both belong before the comment rather than
            // inside it.
            if link_index < last_link
                && let Some(trailing) = self.trailing_comment()
            {
                parts.push(trailing);
            }
            let doc = self.arena.concat(parts);
            links.push((is_dot, doc));
        }

        let dots = links.iter().filter(|(is_dot, _)| *is_dot).count();
        if dots < 2 {
            // One link is not laid out as a chain, because one link never
            // breaks for width. A comment in front of a *dot* breaks the line
            // anyway, and `.map(..)` flush under its own receiver is not what a
            // continuation looks like anywhere else. A comment inside a call's
            // arguments is the argument list's business, not the chain's.
            let indent_tail = links
                .iter()
                .any(|&(is_dot, doc)| is_dot && self.arena.must_break(doc));
            let mut parts = Vec::new();
            for (_, doc) in links {
                parts.push(doc);
            }
            let tail = self.arena.concat(parts);
            let tail = if indent_tail {
                self.arena.indent(tail)
            } else {
                tail
            };
            return self.arena.concat(vec![base_doc, tail]);
        }
        let mut parts = Vec::new();
        for (is_dot, doc) in links {
            if is_dot {
                let sl = self.arena.softline();
                parts.push(sl);
            }
            parts.push(doc);
        }
        let tail = self.arena.concat(parts);
        let tail = self.arena.indent(tail);
        let all = self.arena.concat(vec![base_doc, tail]);
        self.arena.group(all)
    }

    fn arg_list(&mut self, node: NodeId) -> DocId {
        let (open, close, args) = self.split_delimited(node);
        self.comma_list(Delims::parens(open, close), &args, Self::arg)
    }

    fn arg(&mut self, node: NodeId) -> DocId {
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
                    let doc = self.expr(n, false);
                    parts.push(doc);
                }
            }
        }
        self.arena.concat(parts)
    }

    /// An `if` with no `else` has no value, so it is always laid out as a
    /// statement — that is the syntactic form of "this result is unused".
    fn if_expr(&mut self, node: NodeId, stmt_pos: bool) -> DocId {
        self.if_expr_grouped(node, stmt_pos, true)
    }

    // An `else if` contributes its branch breaks to the outer chain's group.
    fn if_expr_grouped(&mut self, node: NodeId, stmt_pos: bool, group: bool) -> DocId {
        let stmt_pos = stmt_pos
            || !self
                .kids(node)
                .iter()
                .any(|kid| matches!(kid, Kid::Tok(index) if self.kind(*index) == T::Else));
        let mut parts = Vec::new();
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => match self.kind(index) {
                    T::If => {
                        let doc = self.tok(index);
                        parts.push(doc);
                        let space = self.arena.text(" ");
                        parts.push(space);
                    }
                    T::Else => {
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
                },
                Kid::Node(n) => match self.tree.kind(n) {
                    K::Block => {
                        let doc = self.block_grouped(n, !stmt_pos, !stmt_pos, false);
                        parts.push(doc);
                    }
                    K::IfExpr => {
                        let doc = self.if_expr_grouped(n, stmt_pos, false);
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
        let doc = self.arena.concat(parts);
        if group { self.arena.group(doc) } else { doc }
    }

    fn match_expr(&mut self, node: NodeId) -> DocId {
        let mut head = Vec::new();
        let mut arms = Vec::new();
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
                    // Separator commas belong to the arms.
                    T::Comma => {}
                    _ => {
                        let doc = self.tok(index);
                        head.push(doc);
                    }
                },
                Kid::Node(n) if self.tree.kind(n) == K::MatchArm => arms.push(n),
                Kid::Node(n) => {
                    let space = self.arena.text(" ");
                    head.push(space);
                    let doc = self.expr(n, false);
                    head.push(doc);
                }
            }
        }
        let head = self.arena.concat(head);
        if self.in_hole {
            let mut parts = vec![head];
            for (index, &arm) in arms.iter().enumerate() {
                if index > 0 {
                    let comma = self.arena.text(",");
                    parts.push(comma);
                }
                let space = self.arena.text(" ");
                parts.push(space);
                let doc = self.match_arm(arm, false);
                parts.push(doc);
            }
            let space = self.arena.text(" ");
            parts.push(space);
            let close_doc = match close {
                Some(index) => self.tok(index),
                None => self.arena.text("}"),
            };
            parts.push(close_doc);
            return self.arena.concat(parts);
        }
        self.braced_block(head, close, &arms, Self::match_arm)
    }

    fn match_arm(&mut self, node: NodeId, _tail: bool) -> DocId {
        let kids = self.kids(node);
        let mut head = Vec::new();
        let mut body = None;
        let mut seen_arrow = false;
        for kid in kids {
            match kid {
                Kid::Tok(index) => {
                    let space = self.arena.text(" ");
                    head.push(space);
                    let doc = self.tok(index);
                    head.push(doc);
                    seen_arrow = true;
                }
                Kid::Node(n) if seen_arrow => body = Some(n),
                Kid::Node(n) => match self.tree.kind(n) {
                    K::MatchGuard => {
                        let doc = self.match_guard(n);
                        head.push(doc);
                    }
                    _ => {
                        let doc = self.pattern(n);
                        head.push(doc);
                    }
                },
            }
        }
        let head = self.arena.concat(head);
        let Some(body) = body else { return head };
        // A body that opens with a brace of its own stays on the `=>` line and
        // takes its own lines from there. A nested `match` used to go through
        // the group below instead, where its hard break always fired — so it
        // dropped to the next line and gained an indent, while an `if` or a
        // block beside it did not. Three shapes, one meaning, and nothing a
        // reader could recover from the code.
        if matches!(self.tree.kind(body), K::Block | K::MatchExpr) {
            let space = self.arena.text(" ");
            let doc = self.expr(body, false);
            return self.arena.concat(vec![head, space, doc]);
        }
        let value = self.expr(body, false);
        let line = self.arena.line();
        let tail = self.arena.concat(vec![line, value]);
        let tail = self.arena.indent(tail);
        let all = self.arena.concat(vec![head, tail]);
        self.arena.group(all)
    }

    fn match_guard(&mut self, node: NodeId) -> DocId {
        let mut parts = Vec::new();
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => {
                    let space = self.arena.text(" ");
                    parts.push(space);
                    let doc = self.tok(index);
                    parts.push(doc);
                }
                Kid::Node(n) => {
                    let space = self.arena.text(" ");
                    parts.push(space);
                    let doc = self.expr(n, false);
                    parts.push(doc);
                }
            }
        }
        self.arena.concat(parts)
    }

    fn closure_expr(&mut self, node: NodeId) -> DocId {
        let mut parts = Vec::new();
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => match self.kind(index) {
                    T::Arrow => {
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
                },
                Kid::Node(n) => match self.tree.kind(n) {
                    K::ParamList => {
                        let doc = self.param_list(n);
                        parts.push(doc);
                    }
                    K::Block => {
                        let space = self.arena.text(" ");
                        parts.push(space);
                        let doc = self.block(n, true, true);
                        parts.push(doc);
                    }
                    _ => {
                        let doc = self.type_ref(n);
                        parts.push(doc);
                    }
                },
            }
        }
        self.arena.concat(parts)
    }

    fn param_list(&mut self, node: NodeId) -> DocId {
        let (open, close, params) = self.split_delimited(node);
        self.comma_list(Delims::parens(open, close), &params, Self::param)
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
        self.comma_list_inner(Delims::parens(open, close), &params, Self::param)
    }

    fn param(&mut self, node: NodeId) -> DocId {
        let mut parts = Vec::new();
        let mut seen_eq = false;
        let mut seen_colon = false;
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => match self.kind(index) {
                    T::Colon => {
                        let doc = self.tok(index);
                        parts.push(doc);
                        let space = self.arena.text(" ");
                        parts.push(space);
                        seen_colon = true;
                    }
                    T::Inout => {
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
                        let space = self.arena.text(" ");
                        parts.push(space);
                        seen_eq = true;
                    }
                    _ => {
                        let doc = self.tok(index);
                        parts.push(doc);
                    }
                },
                Kid::Node(n) => {
                    let doc = if seen_eq {
                        self.expr(n, false)
                    } else if !seen_colon {
                        self.pattern(n)
                    } else {
                        self.type_ref(n)
                    };
                    parts.push(doc);
                }
            }
        }
        self.arena.concat(parts)
    }

    fn string_expr(&mut self, node: NodeId) -> DocId {
        if let (Some(first), Some(last)) = (self.first_tok(node), self.last_tok(node))
            && self.kind(first) == T::StringOpen
            && self.token_text(first).ends_with("\"\"\"")
        {
            let leading = self.gap_doc(first);
            let span = crate::span::Span::new(
                self.lexed.tokens[first].span.start,
                self.lexed.tokens[last].span.end,
            );
            self.cursor = self.cursor.max(last + 1);
            self.emitted_any = true;
            let text = normalize_line_endings(span.text(self.source));
            let block = self.arena.verbatim_block(text);
            return self.arena.concat(vec![leading, block]);
        }
        // A comment inside a hole cannot be re-laid-out without putting a line
        // break inside the literal, so such a literal is copied verbatim.
        if let (Some(first), Some(last)) = (self.first_tok(node), self.last_tok(node))
            && (first..=last).any(|index| matches!(self.kind(index), T::Comment | T::DocComment))
        {
            let leading = self.gap_doc(first);
            let span = crate::span::Span::new(
                self.lexed.tokens[first].span.start,
                self.lexed.tokens[last].span.end,
            );
            self.cursor = self.cursor.max(last + 1);
            self.emitted_any = true;
            let text = self.arena.text(span.text(self.source).to_string());
            return self.arena.concat(vec![leading, text]);
        }
        let mut parts = Vec::new();
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => {
                    let doc = self.tok(index);
                    parts.push(doc);
                }
                Kid::Node(n) => {
                    let doc = self.string_hole(n);
                    parts.push(doc);
                }
            }
        }
        self.arena.concat(parts)
    }

    fn last_tok(&self, node: NodeId) -> Option<usize> {
        let mut found = None;
        for child in &self.tree.node(node).children {
            match child {
                Child::Token(t) => {
                    let kind = self.kind(*t as usize);
                    if !is_trivia(kind) && kind != T::Newline && kind != T::Eof {
                        found = Some(*t as usize);
                    }
                }
                Child::Node(n) => {
                    if let Some(inner) = self.last_tok(*n) {
                        found = Some(inner);
                    }
                }
            }
        }
        found
    }

    /// A `{expr:spec}` hole. Soft layout is flat; a multi-statement block keeps
    /// the newlines that separate its statements.
    fn string_hole(&mut self, node: NodeId) -> DocId {
        let mut parts = Vec::new();
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => {
                    let doc = self.tok(index);
                    parts.push(doc);
                }
                Kid::Node(n) => {
                    let needs_lines = self.hole_needs_lines(n);
                    let outer = std::mem::replace(&mut self.in_hole, true);
                    let inner = self.expr(n, false);
                    self.in_hole = outer;
                    let doc = if needs_lines {
                        inner
                    } else {
                        let rendered = self.arena.render(inner, FLAT_WIDTH);
                        self.arena.text(flatten(rendered.trim_end()))
                    };
                    parts.push(doc);
                }
            }
        }
        self.arena.concat(parts)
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

    // ---- patterns ----

    fn pattern(&mut self, node: NodeId) -> DocId {
        match self.tree.kind(node) {
            K::PathPat => self.path_pat(node),
            K::TuplePat => {
                let (open, close, elements) = self.split_delimited(node);
                let single = elements.len() == 1;
                self.comma_list(
                    Delims::parens(open, close).keeping_comma(single),
                    &elements,
                    Self::pattern,
                )
            }
            K::LiteralPat => self.tokens_flush_pat(node),
            K::RangePat => self.tokens_flush_pat(node),
            K::OrPat => self.or_pat(node),
            K::RestPat => self.tokens_flush_pat(node),
            K::PatArg => self.pat_arg(node),
            _ => self.verbatim(node),
        }
    }

    fn tokens_flush_pat(&mut self, node: NodeId) -> DocId {
        let mut parts = Vec::new();
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => {
                    let doc = self.tok(index);
                    parts.push(doc);
                }
                Kid::Node(n) => {
                    let doc = self.expr(n, false);
                    parts.push(doc);
                }
            }
        }
        self.arena.concat(parts)
    }

    fn path_pat(&mut self, node: NodeId) -> DocId {
        let mut parts = Vec::new();
        let mut args: Option<NodeId> = None;
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => {
                    let doc = self.tok(index);
                    parts.push(doc);
                }
                Kid::Node(n) => args = Some(n),
            }
        }
        let head = self.arena.concat(parts);
        let Some(args) = args else { return head };
        let (open, close, items) = self.split_delimited(args);
        let list = self.comma_list(Delims::parens(open, close), &items, Self::pattern);
        self.arena.concat(vec![head, list])
    }

    fn pat_arg(&mut self, node: NodeId) -> DocId {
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
                    let doc = self.pattern(n);
                    parts.push(doc);
                }
            }
        }
        self.arena.concat(parts)
    }

    fn or_pat(&mut self, node: NodeId) -> DocId {
        let mut parts = Vec::new();
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => {
                    let space = self.arena.text(" ");
                    parts.push(space);
                    let doc = self.tok(index);
                    parts.push(doc);
                    let space = self.arena.text(" ");
                    parts.push(space);
                }
                Kid::Node(n) => {
                    let doc = self.pattern(n);
                    parts.push(doc);
                }
            }
        }
        self.arena.concat(parts)
    }

    // ---- types ----

    fn type_ref(&mut self, node: NodeId) -> DocId {
        match self.tree.kind(node) {
            K::PathType => self.path_type(node),
            K::TupleType => {
                let (open, close, elements) = self.split_delimited(node);
                self.comma_list(Delims::parens(open, close), &elements, Self::type_ref)
            }
            K::FnType => self.fn_type(node),
            K::OptionalType => self.optional_type(node),
            _ => self.verbatim(node),
        }
    }

    fn optional_type(&mut self, node: NodeId) -> DocId {
        let kids = self.kids(node);
        let inner = kids.iter().find_map(|kid| match kid {
            Kid::Node(inner) if is_type(self.tree.kind(*inner)) => Some(*inner),
            _ => None,
        });
        let question = kids.iter().find_map(|kid| match kid {
            Kid::Tok(index) if self.kind(*index) == T::Question => Some(*index),
            _ => None,
        });
        let (Some(inner), Some(question)) = (inner, question) else {
            return self.verbatim(node);
        };
        if self.optional_needs_explicit_form(inner) {
            let open = self.arena.text("Option<");
            let inner = self.type_ref(inner);
            let before_close = self.skip(question);
            let close = self.arena.text(">");
            return self.arena.concat(vec![open, inner, before_close, close]);
        }
        let inner = self.type_ref(inner);
        let question = self.tok(question);
        self.arena.concat(vec![inner, question])
    }

    fn path_type(&mut self, node: NodeId) -> DocId {
        if let Some(inner) = option_path_inner(self.tree, self.lexed, self.source, node)
            && !self.optional_needs_explicit_form(inner)
            && !self.type_path_has_comments(node)
        {
            let head = self
                .kids(node)
                .into_iter()
                .find_map(|kid| match kid {
                    Kid::Tok(index) => Some(index),
                    Kid::Node(_) => None,
                })
                .expect("Option path has a name");
            let args = self
                .tree
                .node_of(node, K::TypeArgList)
                .expect("Option path has type arguments");
            let (open, close, _) = self.split_delimited(args);
            let leading = self.skip(head);
            let before_inner = self.skip(open.expect("type arguments have `<`"));
            let inner = self.type_ref(inner);
            let before_question = self.skip(close.expect("type arguments have `>`"));
            let question = self.arena.text("?");
            return self.arena.concat(vec![
                leading,
                before_inner,
                inner,
                before_question,
                question,
            ]);
        }
        let mut parts = Vec::new();
        let mut args = None;
        for kid in self.kids(node) {
            match kid {
                Kid::Tok(index) => {
                    let doc = self.tok(index);
                    parts.push(doc);
                }
                Kid::Node(n) => args = Some(n),
            }
        }
        let head = self.arena.concat(parts);
        let Some(args) = args else { return head };
        let (open, close, items) = self.split_delimited(args);
        let list = self.comma_list(Delims::angles(open, close), &items, Self::type_ref);
        self.arena.concat(vec![head, list])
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

    fn fn_type(&mut self, node: NodeId) -> DocId {
        let kids = self.kids(node);
        let mut open = None;
        let mut close = None;
        let mut arrow = None;
        let mut fn_tok = None;
        let mut params = Vec::new();
        let mut ret = None;
        let mut row = None;
        let mut after_arrow = false;
        for kid in kids {
            match kid {
                Kid::Tok(index) => match self.kind(index) {
                    T::Fn => fn_tok = Some(index),
                    T::LParen => open = Some(index),
                    T::RParen => close = Some(index),
                    T::Arrow => {
                        arrow = Some(index);
                        after_arrow = true;
                    }
                    _ => {}
                },
                Kid::Node(n) if self.tree.kind(n) == K::UsesClause => row = Some(n),
                Kid::Node(n) => {
                    if after_arrow {
                        ret = Some(n);
                    } else {
                        params.push(n);
                    }
                }
            }
        }
        let mut parts = Vec::new();
        if let Some(index) = fn_tok {
            let doc = self.tok(index);
            parts.push(doc);
        }
        let list = self.comma_list(Delims::parens(open, close), &params, Self::type_ref);
        parts.push(list);
        if let Some(index) = arrow {
            let space = self.arena.text(" ");
            parts.push(space);
            let doc = self.tok(index);
            parts.push(doc);
            let space = self.arena.text(" ");
            parts.push(space);
        }
        if let Some(ret) = ret {
            let doc = self.type_ref(ret);
            parts.push(doc);
        }
        if let Some(row) = row {
            let space = self.arena.text(" ");
            parts.push(space);
            let doc = self.uses_clause(row);
            parts.push(doc);
        }
        self.arena.concat(parts)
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
    fn comma_list(
        &mut self,
        delims: Delims,
        elements: &[NodeId],
        emit: fn(&mut Self, NodeId) -> DocId,
    ) -> DocId {
        let inner = self.comma_list_inner(delims, elements, emit);
        self.arena.group(inner)
    }

    /// The list without a group of its own, for a caller that owns the
    /// decision to break it.
    fn comma_list_inner(
        &mut self,
        delims: Delims,
        elements: &[NodeId],
        emit: fn(&mut Self, NodeId) -> DocId,
    ) -> DocId {
        let Delims {
            open,
            close,
            open_text,
            close_text,
            keep_trailing_comma,
        } = delims;
        let open_doc = match open {
            Some(index) => self.tok(index),
            None => self.arena.text(open_text),
        };
        if elements.is_empty() {
            // Empty of elements is not empty of comments, and one written
            // between the brackets belongs between them, one level in.
            let inside = close.and_then(|index| self.closing_comments(index));
            let close_doc = match close {
                Some(index) => self.tok(index),
                None => self.arena.text(close_text),
            };
            return match inside {
                Some(inside) => {
                    let inside = self.arena.indent(inside);
                    let sl = self.arena.softline();
                    self.arena.concat(vec![open_doc, inside, sl, close_doc])
                }
                None => self.arena.concat(vec![open_doc, close_doc]),
            };
        }

        let last = elements.len() - 1;
        let mut parts = Vec::new();
        // A trailing comment ends its own line, so the separator that would
        // normally start the next element's would leave a blank one.
        let mut ended_line = false;
        for (i, &element) in elements.iter().enumerate() {
            if i > 0 && !std::mem::take(&mut ended_line) {
                let line = self.arena.line();
                parts.push(line);
            }
            let mut piece = Vec::new();
            if let Some(first) = self.first_tok(element) {
                let leading = self.gap_doc(first);
                piece.push(leading);
            }
            let doc = emit(self, element);
            piece.push(doc);
            let comma = self.next_comma();
            if let Some(index) = comma {
                let dropped = self.skip(index);
                piece.push(dropped);
            }
            let sep = if i < last || keep_trailing_comma {
                self.arena.text(",")
            } else {
                self.arena.if_break(",", "")
            };
            piece.push(sep);
            // After the separator, never before it: the comma belongs to the
            // element and a `//` comment swallows whatever follows it on the
            // line. The last element's line is ended by the closer's own
            // softline, so ending it here as well would leave a blank one.
            let trailing = if i == last {
                self.trailing_comment_before_break()
            } else {
                self.trailing_comment()
            };
            if let Some(trailing) = trailing {
                piece.push(trailing);
                ended_line = i < last;
            }
            let piece = self.arena.concat(piece);
            parts.push(piece);
        }
        let body = self.arena.concat(parts);
        // Comments just before the closer stay inside it, at member indent.
        let trailing_inside = close
            .and_then(|index| self.closing_comments(index))
            .unwrap_or_else(|| self.arena.nil());
        let sl = self.arena.softline();
        let body = self.arena.concat(vec![sl, body, trailing_inside]);
        let body = self.arena.indent(body);
        let sl = self.arena.softline();
        let close_doc = match close {
            Some(index) => self.tok(index),
            None => self.arena.text(close_text),
        };
        self.arena.concat(vec![open_doc, body, sl, close_doc])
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
        let mut parts = Vec::new();
        let mut first = true;
        for kid in self.kids(node) {
            let doc = match kid {
                Kid::Tok(index) => self.tok(index),
                Kid::Node(n) => self.verbatim(n),
            };
            if !first {
                let space = self.arena.text(" ");
                parts.push(space);
            }
            parts.push(doc);
            first = false;
        }
        self.arena.concat(parts)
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
