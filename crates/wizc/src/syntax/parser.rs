mod controls;
mod driver;
mod expressions;
mod items;
mod literals;
mod metering;
mod patterns;
mod statements;
mod types;

use crate::compiler_control::CompilerError;
use crate::db::phase::PhaseMeter;
use crate::diagnostics::{Applicability, Diagnostic};
use crate::span::Span;
use crate::syntax::kind::NodeKind;
use crate::syntax::lexer::Lexed;
use crate::syntax::token::TokenKind;
use crate::syntax::tree::{Child, Node, NodeId, SyntaxTree, is_trivia};

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Parsed {
    pub tree: SyntaxTree,
    pub diagnostics: Vec<Diagnostic>,
    /// Spans the parser read as code because a `{` said so, and then found
    /// were not an expression. Every lexical complaint inside one is about a
    /// reading the parser has retracted ([ADR-0047]).
    pub unparsed_holes: Vec<Span>,
}

pub(crate) fn parse_with_meter(
    source: &str,
    lexed: &Lexed,
    meter: &PhaseMeter<'_>,
) -> Result<Parsed, CompilerError> {
    meter.poll()?;
    meter.nodes(1)?;
    let mut sig = Vec::new();
    let mut sig_capacity = 0;
    for (index, token) in lexed.tokens.iter().enumerate() {
        meter.work(1)?;
        if !is_trivia(token.kind) && token.kind != TokenKind::Eof {
            let required = next_len(sig.len(), meter)?;
            meter.reserve_vec(&mut sig, &mut sig_capacity, required)?;
            meter.work(1)?;
            sig.push(index);
        }
    }
    let mut parser = Parser {
        meter,
        source,
        lexed,
        sig,
        pos: 0,
        events: Vec::new(),
        event_capacity: 0,
        diagnostics: Vec::new(),
        diagnostic_capacity: 0,
        unparsed_holes: Vec::new(),
        hole_capacity: 0,
        nl_significant: true,
        depth: 0,
        depth_refusals: 0,
        reported_too_deep: false,
    };
    parser.module()?;
    let tree = build_tree(lexed, &mut parser.events, meter)?;
    #[cfg(debug_assertions)]
    assert!(
        super::invariants::tree(source, lexed, &tree, meter)?,
        "lossless syntax-tree invariant"
    );
    meter.nodes(1)?;
    meter.poll()?;
    Ok(Parsed {
        tree,
        diagnostics: parser.diagnostics,
        unparsed_holes: parser.unparsed_holes,
    })
}

enum Event {
    Open {
        kind: NodeKind,
        /// Distance forward to the open event of a node that wraps this one.
        forward_parent: Option<u32>,
    },
    Close,
    Advance,
    /// An open event already emitted through a forward-parent link.
    Tombstone,
}

struct MarkOpened {
    index: usize,
}

#[derive(Clone, Copy)]
struct MarkClosed {
    index: usize,
}

struct Parser<'s, 'meter, 'db> {
    meter: &'meter PhaseMeter<'db>,
    source: &'s str,
    lexed: &'s Lexed,
    sig: Vec<usize>,
    pos: usize,
    events: Vec<Event>,
    event_capacity: u64,
    diagnostics: Vec<Diagnostic>,
    diagnostic_capacity: u64,
    unparsed_holes: Vec<Span>,
    hole_capacity: u64,
    nl_significant: bool,
    /// How deep the tree being built is right now.
    depth: u32,
    /// Monotonic, so an enclosing construct can tell that one of its children
    /// was refused even when a nested statement starts its own diagnostic.
    depth_refusals: u32,
    /// Whether this statement has already been refused for nesting too deep.
    reported_too_deep: bool,
}

/// Shared budget for nested constructs and left-associated expression chains.
const MAX_NESTING: u32 = 256;

use metering::{build_tree, next_len};

use NodeKind::*;
use TokenKind as T;

impl<'s> Parser<'s, '_, '_> {
    fn open(&mut self) -> Result<MarkOpened, CompilerError> {
        self.meter.nodes(1)?;
        self.push_event(Event::Open {
            kind: ErrorTree,
            forward_parent: None,
        })?;
        Ok(MarkOpened {
            index: self.events.len() - 1,
        })
    }

    fn close(&mut self, m: MarkOpened, kind: NodeKind) -> Result<MarkClosed, CompilerError> {
        self.meter.nodes(1)?;
        self.meter.work(1)?;
        match &mut self.events[m.index] {
            Event::Open { kind: slot, .. } => *slot = kind,
            Event::Close | Event::Advance | Event::Tombstone => {
                unreachable!("a mark starts at an open event")
            }
        }
        self.push_event(Event::Close)?;
        Ok(MarkClosed { index: m.index })
    }

    /// Wraps a finished node in a new one. The wrapper is linked forward from
    /// the outermost node already wrapping `m`, so no event moves.
    fn open_before(&mut self, m: MarkClosed) -> Result<MarkOpened, CompilerError> {
        self.meter.nodes(1)?;
        let mut outermost = m.index;
        loop {
            self.meter.work(1)?;
            match self.events[outermost] {
                Event::Open {
                    forward_parent: Some(distance),
                    ..
                } => outermost += distance as usize,
                Event::Open {
                    forward_parent: None,
                    ..
                } => break,
                Event::Close | Event::Advance | Event::Tombstone => {
                    unreachable!("a closed mark starts at an open event")
                }
            }
        }
        let index = self.events.len();
        let distance = u32::try_from(index - outermost).map_err(|_| self.meter.overflow_error())?;
        self.push_event(Event::Open {
            kind: ErrorTree,
            forward_parent: None,
        })?;
        match &mut self.events[outermost] {
            Event::Open { forward_parent, .. } => *forward_parent = Some(distance),
            Event::Close | Event::Advance | Event::Tombstone => {
                unreachable!("a closed mark starts at an open event")
            }
        }
        Ok(MarkOpened { index })
    }

    fn advance(&mut self) -> Result<(), CompilerError> {
        self.meter.work(1)?;
        debug_assert!(self.pos < self.sig.len());
        self.push_event(Event::Advance)?;
        self.pos += 1;
        Ok(())
    }

    fn nth(&self, n: usize) -> Result<TokenKind, CompilerError> {
        self.meter.work(1)?;
        let index = self
            .pos
            .checked_add(n)
            .ok_or_else(|| self.meter.overflow_error())?;
        Ok(self
            .sig
            .get(index)
            .map_or(T::Eof, |&i| self.lexed.tokens[i].kind))
    }

    fn at(&self, kind: TokenKind) -> Result<bool, CompilerError> {
        Ok(self.nth(0)? == kind)
    }

    fn at_eof(&self) -> Result<bool, CompilerError> {
        self.meter.work(1)?;
        Ok(self.pos >= self.sig.len())
    }

    fn eat(&mut self, kind: TokenKind) -> Result<bool, CompilerError> {
        Ok(if self.at(kind)? {
            self.advance()?;
            true
        } else {
            false
        })
    }

    fn expect(&mut self, kind: TokenKind) -> Result<(), CompilerError> {
        if self.eat(kind)? {
            return Ok(());
        }
        // A keyword where a name goes is the name the author meant to
        // write. Saying `expected an identifier` leaves them looking at a
        // word that plainly is one, so say which word and why, and take it,
        // so recovery keeps the surrounding construct intact.
        if kind == T::Ident && self.nth(0)? != T::Ident && self.nth(0)?.is_word() {
            let diagnostic = self.name_keyword_diagnostic()?;
            self.push_diagnostic(diagnostic)?;
            self.advance()?;
            return Ok(());
        }
        // Past the nesting bound the parser is no longer reading the program
        // that was written, so every token it expects after that is about its
        // own recovery. One breach produced 113 more sentences, every one of
        // them asking for a closing paren, which is the amplification the
        // bound exists to prevent, moved from the stack into the output.
        if self.reported_too_deep {
            return Ok(());
        }
        self.err_here("expected", format_args!("expected {}", token_name(kind)))?;
        Ok(())
    }

    fn skip_newlines(&mut self) -> Result<(), CompilerError> {
        while self.at(T::Newline)? {
            self.advance()?;
        }
        Ok(())
    }

    fn peek_past_newlines(&self) -> Result<TokenKind, CompilerError> {
        let mut n = 0;
        while self.nth(n)? == T::Newline {
            n += 1;
        }
        self.nth(n)
    }

    /// Whether the next line continues this one.
    fn continues_past_newlines(&self) -> Result<bool, CompilerError> {
        let mut ahead = 0;
        while self.nth(ahead)? == T::Newline {
            ahead += 1;
        }
        let kind = self.nth(ahead)?;
        if kind == T::Ident {
            let word = self.text_at(ahead)?;
            if (self.text_is(word, "and")? || self.text_is(word, "or")?)
                && starts_word_operand(self.nth(ahead + 1)?)
            {
                return Ok(true);
            }
        }
        Ok(continues_before(kind, self.flush_right_at(ahead)?))
    }

    fn flush_right_at(&self, ahead: usize) -> Result<bool, CompilerError> {
        self.meter.work(1)?;
        let index = self
            .pos
            .checked_add(ahead)
            .ok_or_else(|| self.meter.overflow_error())?;
        Ok(match self.sig.get(index) {
            Some(&i) => self.lexed.tokens.get(i + 1).is_some_and(|token| {
                !matches!(
                    token.kind,
                    T::Whitespace | T::Newline | T::Comment | T::DocComment | T::Eof
                )
            }),
            None => false,
        })
    }

    fn at_past_newlines(&self, kind: TokenKind) -> Result<bool, CompilerError> {
        Ok(self.peek_past_newlines()? == kind)
    }

    fn cur_span(&self) -> Result<Span, CompilerError> {
        self.meter.work(1)?;
        Ok(match self.sig.get(self.pos) {
            Some(&i) => self.lexed.tokens[i].span,
            None => {
                let end =
                    u32::try_from(self.source.len()).map_err(|_| self.meter.overflow_error())?;
                Span::new(end, end)
            }
        })
    }

    /// Where the last token the parser took ends.
    fn sig_end(&self) -> Result<u32, CompilerError> {
        self.meter.work(1)?;
        Ok(
            match self.pos.checked_sub(1).and_then(|at| self.sig.get(at)) {
                Some(&i) => self.lexed.tokens[i].span.end,
                None => 0,
            },
        )
    }

    fn cur_text(&self) -> Result<&'s str, CompilerError> {
        let text = self.cur_span()?.text(self.source);
        Ok(text)
    }

    fn text_at(&self, ahead: usize) -> Result<&'s str, CompilerError> {
        self.meter.work(1)?;
        let index = self
            .pos
            .checked_add(ahead)
            .ok_or_else(|| self.meter.overflow_error())?;
        Ok(self
            .sig
            .get(index)
            .map_or("", |&i| self.lexed.tokens[i].span.text(self.source)))
    }

    fn raw_pointer_ahead(&self) -> Result<bool, CompilerError> {
        Ok(self.nth(1)? == T::Ident
            && self.text_is(self.text_at(1)?, "raw")?
            && self.nth(2)? == T::Ident
            && (self.text_is(self.text_at(2)?, "const")?
                || self.text_is(self.text_at(2)?, "mut")?))
    }

    /// The current token starts flush against the previous raw token.
    fn flush_left(&self) -> Result<bool, CompilerError> {
        self.meter.work(1)?;
        Ok({
            match self.sig.get(self.pos) {
                Some(&i) if i > 0 => !matches!(
                    self.lexed.tokens[i - 1].kind,
                    T::Whitespace | T::Newline | T::Comment | T::DocComment
                ),
                _ => false,
            }
        })
    }

    fn flush_right(&self) -> Result<bool, CompilerError> {
        self.flush_right_at(0)
    }

    fn err_here(
        &mut self,
        code: &'static str,
        message: std::fmt::Arguments<'_>,
    ) -> Result<(), CompilerError> {
        if self.at(T::Error)? {
            return Ok(());
        }
        let diagnostic = self.meter.diagnostic(code, self.cur_span()?, message)?;
        self.push_diagnostic(diagnostic)
    }

    fn advance_with_error(
        &mut self,
        code: &'static str,
        message: std::fmt::Arguments<'_>,
    ) -> Result<MarkClosed, CompilerError> {
        self.err_here(code, message)?;
        let m = self.open()?;
        if !self.at_eof()? && !is_closer(self.nth(0)?) {
            self.advance()?;
        }
        self.close(m, ErrorTree)
    }

    /// What a reserved word is reserved *for*, when that is decided.
    fn decided(&self, text: &str) -> Result<Option<&'static str>, CompilerError> {
        Ok(Some(match text {
            _ if self.text_is(text, "query")? => {
                "`query fn` is memoization the compiler guarantees, decided in ADR-0035"
            }
            _ if self.text_is(text, "requires")?
                || self.text_is(text, "ensures")?
                || self.text_is(text, "spec")? =>
            {
                "contracts and ghost code are the verification dial, ADR-0036"
            }
            _ if self.text_is(text, "fip")? => "`fip` is the inferred allocation badge, ADR-0032",
            _ if self.text_is(text, "component")? => {
                "a `component` is the isolated foreign boundary, ADR-0026 and ADR-0128"
            }
            _ if self.text_is(text, "shared")? => {
                "`Shared<T>` is acyclic-by-type shared state in the expert shared-memory module, ADR-0032 and ADR-0135, landing at M6"
            }
            _ if self.text_is(text, "actor")? => {
                "actors are the ordinary shared-service model, ADR-0135, landing at M6"
            }
            _ if self.text_is(text, "extern")? => {
                "foreign code crosses one of two declared boundaries, a Wasm component or a generated native binding (ADR-0128); a linked symbol is neither"
            }
            _ => return Ok(None),
        }))
    }

    fn reserved_error(&mut self) -> Result<MarkClosed, CompilerError> {
        let diagnostic = self.reserved_diagnostic()?;
        self.push_diagnostic(diagnostic)?;
        let m = self.open()?;
        self.advance()?;
        self.close(m, ErrorTree)
    }

    fn name_keyword_diagnostic(&mut self) -> Result<Diagnostic, CompilerError> {
        let kind = self.nth(0)?;
        if kind == T::Reserved {
            return self.reserved_diagnostic();
        }
        let text = self.cur_text()?;
        if matches!(kind, T::Interface | T::Conform) {
            return self.meter.diagnostic(
                "keyword-name",
                self.cur_span()?,
                format_args!(
                    "`{text}` is a keyword and cannot be used as a name: ADR-0133 took it for interfaces at M1"
                ),
            );
        }
        self.meter.diagnostic(
            "keyword-name",
            self.cur_span()?,
            format_args!("`{text}` is a keyword and cannot be used as a name"),
        )
    }

    fn reserved_diagnostic(&mut self) -> Result<Diagnostic, CompilerError> {
        if matches!(self.nth(0)?, T::Opaque | T::Interface | T::Conform) {
            return self.name_keyword_diagnostic();
        }
        let text = self.cur_text()?;
        let span = self.cur_span()?;
        match text {
        _ if self.text_is(text, "do")? => self.meter.diagnostic("no-do-while", span, format_args!("Wizzy has no `do while` loop: use `loop` with an internal `break`")),
        _ if self.text_is(text, "where")? => self.meter.diagnostic("no-where-clause", span, format_args!("Wizzy has no `where` clauses: write bounds inline as `T: Ord`; match guards use `if`")),
        _ if self.text_is(text, "defer")? => self.meter.diagnostic("no-defer", span, format_args!("Wizzy has no `defer`: a resource binding is closed automatically when its scope exits")),
        _ if self.text_is(text, "trait")? => self.meter.diagnostic("no-user-traits", span, format_args!("Wizzy has no `trait` declarations: declare an `interface`, and `conform` each type to it explicitly")),
        _ if self.text_is(text, "impl")? => self.meter.diagnostic("no-user-traits", span, format_args!("Wizzy has no `impl` blocks: a `conform` block supplies an interface's functions, which stay ordinary functions")),
        _ if self.text_is(text, "unsafe")? => self.meter.diagnostic("no-unsafe", span, format_args!("Wizzy has no `unsafe` escape hatch: foreign authority belongs behind a component boundary or a generated native binding (ADR-0128)")),
        _ => match self.decided(text)? {
            Some(what) => self.meter.diagnostic("reserved-word", span, format_args!("`{text}` is reserved: {what}")),
            None => self.meter.diagnostic("reserved-word", span, format_args!("`{text}` is reserved for a future version of Wizzy")),
        },
    }
    }

    /// `and` or `or` between operands, or `not` before one, which are names
    /// everywhere else and refused only where they read as the operator.
    fn word_operator(
        &mut self,
        word: Span,
        canonical: &str,
        edit: Span,
    ) -> Result<(), CompilerError> {
        let text = word.text(self.source);
        let mut diagnostic = self.meter.diagnostic(
            "no-word-operators",
            word,
            format_args!(
                "Wizzy writes `{text}` as `{canonical}`: the boolean operators are `&&`, `||` and `!`"
            ),
        )?;
        let replacement = self.meter.copy_text(canonical)?;
        // `not a == b` groups as `(not a) == b` here, which is not what Python
        // means by it, so only the infix words are rewritten unattended.
        let applicability = if canonical == "!" {
            Applicability::MaybeIncorrect
        } else {
            Applicability::MachineApplicable
        };
        self.meter.fixit(
            &mut diagnostic,
            &mut 0,
            format_args!("write `{canonical}`"),
            [(edit, replacement)],
            applicability,
        )?;
        self.push_diagnostic(diagnostic)
    }

    fn too_deep(&mut self) -> Result<(), CompilerError> {
        self.meter.work(1)?;
        self.depth_refusals = self.depth_refusals.saturating_add(1);
        if self.reported_too_deep {
            return Ok(());
        }
        self.reported_too_deep = true;
        let mut diagnostic = self.meter.diagnostic(
            "nesting-limit",
            self.cur_span()?,
            format_args!("this nests deeper than Wizzy reads"),
        )?;
        self.meter.fixit(
            &mut diagnostic,
            &mut 0,
            format_args!("give the inner part a name and use the name here"),
            [],
            Applicability::MaybeIncorrect,
        )?;
        self.push_diagnostic(diagnostic)
    }

    /// Consumes one construct, brackets matched, leaving the closer that
    /// belongs to whoever called down here.
    ///
    /// A construct is not always one token followed by brackets (`List<Int>`
    /// and `f(x)` both start with a name) so this stops only where nothing
    /// is about to open. Stopping at the name left `<Int>` behind, and every
    /// enclosing `>` then failed in turn: one refusal became 259 diagnostics.
    fn skip_balanced(&mut self, angles: bool) -> Result<(), CompilerError> {
        let opens = |kind: TokenKind| {
            matches!(kind, T::LParen | T::LBracket | T::LBrace) || (angles && kind == T::Lt)
        };
        let closes = |kind: TokenKind| {
            matches!(kind, T::RParen | T::RBracket | T::RBrace) || (angles && kind == T::Gt)
        };
        let mut open = 0u32;
        while !self.at_eof()? {
            let kind = self.nth(0)?;
            if opens(kind) {
                open += 1;
            } else if closes(kind) {
                if open == 0 {
                    return Ok(());
                }
                open -= 1;
            }
            self.advance()?;
            if open == 0 && !opens(self.nth(0)?) {
                return Ok(());
            }
        }
        Ok(())
    }

    // ---- module and items ----

    fn module(&mut self) -> Result<(), CompilerError> {
        let m = self.open()?;
        loop {
            self.skip_newlines()?;
            if self.at_eof()? {
                break;
            }
            let before = self.pos;
            self.item()?;
            if !self.at(T::Newline)? && !self.at_eof()? {
                self.err_here(
                    "expected",
                    format_args!("{}", "expected a newline after this item"),
                )?;
                self.sync_to_newline()?;
            }
            if self.pos == before {
                self.advance_with_error("expected-item", format_args!("{}", "expected an item"))?;
                if self.pos == before {
                    self.advance()?;
                }
            }
        }
        self.close(m, Module)?;
        Ok(())
    }

    fn sync_to_newline(&mut self) -> Result<(), CompilerError> {
        if self.at(T::Newline)? || self.at_eof()? {
            return Ok(());
        }
        let m = self.open()?;
        while !self.at(T::Newline)? && !self.at_eof()? {
            self.advance()?;
        }
        self.close(m, ErrorTree)?;
        Ok(())
    }

    fn item(&mut self) -> Result<(), CompilerError> {
        let after_pub = usize::from(self.at(T::Pub)?);
        let has_opaque = self.nth(after_pub)? == T::Opaque;
        let kind = self.nth(after_pub + usize::from(has_opaque))?;
        if has_opaque && !matches!(kind, T::Struct | T::Resource | T::Enum) {
            self.err_here(
                "opaque-item",
                format_args!(
                    "{}",
                    "`opaque` seals a `struct`, `enum`, or `resource` representation"
                ),
            )?;
            self.sync_to_newline()?;
            return Ok(());
        }
        match kind {
            T::Import => self.import_item()?,
            T::Struct | T::Resource => self.struct_item()?,
            T::Enum => self.enum_item()?,
            T::Fn => self.fn_item()?,
            T::Let => self.const_item()?,
            T::Test => self.test_item()?,
            T::Effect => self.effect_item()?,
            T::Interface => self.interface_item()?,
            T::Conform => self.conform_item()?,
            // A reserved word where an item goes names a whole construct Wizzy
            // does not have, so the whole construct is what is refused. Taking
            // only the word left `Foo {` to be reported as a missing newline
            // and the closing `}` as a bad item: one refusal, three sentences.
            T::Reserved => {
                let diagnostic = self.reserved_diagnostic()?;
                self.push_diagnostic(diagnostic)?;
                let m = self.open()?;
                self.advance()?;
                while !self.at(T::Newline)? && !self.at(T::LBrace)? && !self.at_eof()? {
                    self.advance()?;
                }
                if self.at(T::LBrace)? {
                    self.skip_balanced(false)?;
                }
                self.close(m, ErrorTree)?;
            }
            _ => {
                self.err_here(
                    "expected-item",
                    format_args!(
                        "{}",
                        "expected an item: `import`, `struct`, `enum`, `interface`, `conform`, `fn`, `let`, or `test`"
                    ),
                )?;
                self.sync_to_newline()?;
            }
        }
        Ok(())
    }

    fn import_item(&mut self) -> Result<(), CompilerError> {
        let m = self.open()?;
        self.expect(T::Import)?;
        self.expect(T::Ident)?;
        while self.at(T::Dot)? {
            if matches!(self.nth(1)?, T::Star | T::LBrace) {
                self.import_list()?;
                break;
            }
            self.advance()?;
            self.expect(T::Ident)?;
        }
        if self.at(T::As)? {
            let binding = self.open()?;
            self.advance()?;
            self.expect(T::Ident)?;
            self.close(binding, ImportBinding)?;
        }
        self.close(m, ImportItem)?;
        Ok(())
    }

    /// `.*` or `.{a, b}` after an import path. The import keeps the path
    /// before it, which is what removing the list leaves.
    fn import_list(&mut self) -> Result<(), CompilerError> {
        let m = self.open()?;
        let start = self.cur_span()?.start;
        self.advance()?;
        let glob = self.at(T::Star)?;
        if glob {
            self.advance()?;
        } else {
            self.skip_balanced(false)?;
        }
        let end = self.sig_end()?;
        let span = Span::new(start, end);
        let mut diagnostic = if glob {
            self.meter.diagnostic(
                "no-glob-imports",
                span,
                format_args!(
                    "Wizzy has no glob imports: import the module and qualify what it declares, `import std.fs` and then `fs.read_text(path)`"
                ),
            )?
        } else {
            self.meter.diagnostic(
                "no-glob-imports",
                span,
                format_args!(
                    "Wizzy has no selective imports: import the module and qualify what it declares, `import std.fs` and then `fs.read_text(path)`"
                ),
            )?
        };
        self.meter.fixit(
            &mut diagnostic,
            &mut 0,
            format_args!("import the module"),
            [(span, String::new())],
            Applicability::MaybeIncorrect,
        )?;
        self.push_diagnostic(diagnostic)?;
        self.close(m, ErrorTree)?;
        Ok(())
    }

    fn struct_item(&mut self) -> Result<(), CompilerError> {
        let m = self.open()?;
        self.eat(T::Pub)?;
        self.eat(T::Opaque)?;
        if !self.eat(T::Resource)? {
            self.expect(T::Struct)?;
        }
        self.expect(T::Ident)?;
        if self.at(T::Lt)? {
            self.generic_params()?;
        }
        self.expect(T::LBrace)?;
        loop {
            while self.at(T::Newline)? || self.at(T::Comma)? {
                self.advance()?;
            }
            if self.at(T::RBrace)? || self.at_eof()? {
                break;
            }
            let f = self.open()?;
            self.expect(T::Ident)?;
            self.expect(T::Colon)?;
            self.type_ref()?;
            self.external_name()?;
            self.close(f, FieldDef)?;
            if !self.at(T::Newline)? && !self.at(T::Comma)? && !self.at(T::RBrace)? {
                self.err_here(
                    "expected",
                    format_args!("{}", "expected a newline or `,` between fields"),
                )?;
                self.sync_to_newline()?;
            }
        }
        self.expect(T::RBrace)?;
        self.close(m, StructItem)?;
        Ok(())
    }

    /// `as "key"` after a field's type: the name a format writes it under.
    fn external_name(&mut self) -> Result<(), CompilerError> {
        if !self.eat(T::As)? {
            return Ok(());
        }
        if self.at(T::StringOpen)? {
            self.string_expr()?;
        } else {
            self.err_here(
                "expected",
                format_args!(
                    "{}",
                    "expected the field's external name as a string after `as`"
                ),
            )?;
        }
        Ok(())
    }

    fn enum_item(&mut self) -> Result<(), CompilerError> {
        let m = self.open()?;
        self.eat(T::Pub)?;
        self.eat(T::Opaque)?;
        self.expect(T::Enum)?;
        self.expect(T::Ident)?;
        if self.at(T::Lt)? {
            self.generic_params()?;
        }
        self.expect(T::LBrace)?;
        loop {
            while self.at(T::Newline)? || self.at(T::Comma)? {
                self.advance()?;
            }
            if self.at(T::RBrace)? || self.at_eof()? {
                break;
            }
            let v = self.open()?;
            self.expect(T::Ident)?;
            if self.at(T::LParen)? {
                self.advance()?;
                let saved = self.set_nl(false)?;
                loop {
                    self.skip_newlines()?;
                    if self.at(T::RParen)? || self.at_eof()? {
                        break;
                    }
                    if self.at(T::Ident)? && self.nth(1)? == T::Colon {
                        let f = self.open()?;
                        self.expect(T::Ident)?;
                        self.expect(T::Colon)?;
                        self.type_ref()?;
                        self.external_name()?;
                        self.close(f, FieldDef)?;
                    } else {
                        self.type_ref()?;
                    }
                    self.skip_newlines()?;
                    if !self.eat(T::Comma)? {
                        break;
                    }
                }
                self.expect(T::RParen)?;
                self.restore_nl(saved)?;
            }
            self.close(v, VariantDef)?;
            if !self.at(T::Newline)? && !self.at(T::Comma)? && !self.at(T::RBrace)? {
                self.err_here(
                    "expected",
                    format_args!("{}", "expected a newline or `,` between variants"),
                )?;
                self.sync_to_newline()?;
            }
        }
        self.expect(T::RBrace)?;
        self.close(m, EnumItem)?;
        Ok(())
    }

    fn fn_item(&mut self) -> Result<(), CompilerError> {
        let m = self.open()?;
        self.eat(T::Pub)?;
        self.expect(T::Fn)?;
        if !self.operator_name()? {
            self.expect(T::Ident)?;
        }
        if self.at(T::Lt)? {
            self.generic_params()?;
        }
        self.param_list()?;
        if self.at_past_newlines(T::Arrow)? {
            self.skip_newlines()?;
            self.advance()?;
            self.type_ref()?;
        }
        if self.at_past_newlines(T::Uses)? {
            self.skip_newlines()?;
            self.uses_clause()?;
        }
        if self.at_past_newlines(T::LBrace)? {
            self.skip_newlines()?;
        }
        self.block()?;
        self.close(m, FnItem)?;
        Ok(())
    }

    /// `fn +(...)` or `fn operator==(...)`: an operator declared as a function.
    /// The function is then read without a name, so its body is still checked.
    fn operator_name(&mut self) -> Result<bool, CompilerError> {
        let named = self.at(T::Ident)? && self.text_is(self.cur_text()?, "operator")?;
        let at = usize::from(named);
        let mut end = at;
        while is_operator_token(self.nth(end)?) {
            end += 1;
        }
        if end == at || self.nth(end)? != T::LParen {
            return Ok(false);
        }
        let m = self.open()?;
        let start = self.cur_span()?.start;
        for _ in 0..end {
            self.advance()?;
        }
        let diagnostic = self.meter.diagnostic(
            "no-operator-overloading",
            Span::new(start, self.sig_end()?),
            format_args!(
                "Wizzy has no operator overloading: operators are built in and never run user code, so name the function, `fn plus(a: Vector, b: Vector)`, and call it as `a.plus(b)`"
            ),
        )?;
        self.push_diagnostic(diagnostic)?;
        self.close(m, ErrorTree)?;
        Ok(true)
    }

    fn generic_params(&mut self) -> Result<(), CompilerError> {
        let m = self.open()?;
        self.expect(T::Lt)?;
        // Newlines inside the brackets are layout, not statement ends: the
        // formatter breaks a long parameter list across lines, and what it
        // writes has to be readable back.
        let saved = self.set_nl(false)?;
        loop {
            self.skip_newlines()?;
            let p = self.open()?;
            self.expect(T::Ident)?;
            if self.eat(T::Colon)? {
                loop {
                    self.bound()?;
                    if !self.eat(T::Plus)? {
                        break;
                    }
                }
            }
            self.close(p, GenericParam)?;
            if !self.eat(T::Comma)? {
                break;
            }
            self.skip_newlines()?;
            if self.at(T::Gt)? {
                break;
            }
        }
        self.skip_newlines()?;
        self.expect(T::Gt)?;
        self.restore_nl(saved)?;
        self.close(m, GenericParamList)?;
        Ok(())
    }

    /// A bound is written as a type: `Ord`, `Iterator<Int>`, `shapes.Describe`.
    /// A missing one is reported where it belongs, without taking the `>` or
    /// `+` that follows.
    fn bound(&mut self) -> Result<(), CompilerError> {
        if matches!(self.nth(0)?, T::Gt | T::Plus) {
            return self.err_here("expected-type", format_args!("{}", "expected a type"));
        }
        self.type_ref()?;
        Ok(())
    }

    fn param_list(&mut self) -> Result<(), CompilerError> {
        let m = self.open()?;
        self.expect(T::LParen)?;
        let saved = self.set_nl(false)?;
        loop {
            self.skip_newlines()?;
            if self.at(T::RParen)? || self.at_eof()? {
                break;
            }
            let p = self.open()?;
            self.pattern()?;
            self.expect(T::Colon)?;
            if !self.eat(T::Inout)? && self.at_read_mode()? {
                self.advance()?;
            }
            self.type_ref()?;
            if self.eat(T::Eq)? {
                self.skip_newlines()?;
                self.expr(0)?;
            }
            self.close(p, Param)?;
            self.skip_newlines()?;
            if !self.eat(T::Comma)? {
                break;
            }
        }
        self.expect(T::RParen)?;
        self.restore_nl(saved)?;
        self.close(m, ParamList)?;
        Ok(())
    }

    /// `read` is a parameter mode only where a type follows it.
    fn at_read_mode(&self) -> Result<bool, CompilerError> {
        Ok(self.at(T::Ident)?
            && self.text_is(self.cur_text()?, "read")?
            && matches!(self.nth(1)?, T::Ident | T::Fn | T::LParen))
    }

    fn uses_clause(&mut self) -> Result<(), CompilerError> {
        let m = self.open()?;
        self.expect(T::Uses)?;
        loop {
            self.effect_path()?;
            if !self.eat(T::Comma)? {
                break;
            }
            self.skip_newlines()?;
        }
        self.close(m, UsesClause)?;
        Ok(())
    }

    fn effect_path(&mut self) -> Result<(), CompilerError> {
        let e = self.open()?;
        self.expect(T::Ident)?;
        while self.at(T::Dot)? {
            self.advance()?;
            self.expect(T::Ident)?;
        }
        self.close(e, EffectPath)?;
        Ok(())
    }

    /// `effect ai`: a module declaring an effect its primitives carry. The
    /// compiler has no built-in effect list (docs/design/effects.md).
    fn effect_item(&mut self) -> Result<(), CompilerError> {
        let m = self.open()?;
        self.eat(T::Pub)?;
        self.expect(T::Effect)?;
        self.effect_path()?;
        self.close(m, EffectItem)?;
        Ok(())
    }

    /// The effect row of a function *type*. A bare row is one effect; more than
    /// one is parenthesised, because a bare comma here cannot be told from the
    /// comma between two parameters.
    fn type_uses_row(&mut self) -> Result<(), CompilerError> {
        let m = self.open()?;
        self.expect(T::Uses)?;
        if self.eat(T::LParen)? {
            let saved = self.set_nl(false)?;
            loop {
                self.skip_newlines()?;
                if self.at(T::RParen)? || self.at_eof()? {
                    break;
                }
                self.effect_path()?;
                self.skip_newlines()?;
                if !self.eat(T::Comma)? {
                    break;
                }
            }
            self.expect(T::RParen)?;
            self.restore_nl(saved)?;
        } else {
            self.effect_path()?;
        }
        self.close(m, UsesClause)?;
        Ok(())
    }

    fn const_item(&mut self) -> Result<(), CompilerError> {
        let m = self.open()?;
        self.eat(T::Pub)?;
        self.expect(T::Let)?;
        self.expect(T::Ident)?;
        if self.eat(T::Colon)? {
            self.type_ref()?;
        }
        self.expect(T::Eq)?;
        self.skip_newlines()?;
        self.expr(0)?;
        self.close(m, ConstItem)?;
        Ok(())
    }

    fn test_item(&mut self) -> Result<(), CompilerError> {
        let m = self.open()?;
        self.expect(T::Test)?;
        if self.at(T::StringOpen)? {
            self.string_expr()?;
        } else {
            self.err_here(
                "expected",
                format_args!("{}", "expected a test name string"),
            )?;
        }
        if self.at_past_newlines(T::LBrace)? {
            self.skip_newlines()?;
        }
        self.block()?;
        self.close(m, TestItem)?;
        Ok(())
    }

    fn block(&mut self) -> Result<MarkClosed, CompilerError> {
        self.parse_rule(driver::Rule::Block)
    }

    fn sync_stmt(&mut self) -> Result<(), CompilerError> {
        if self.at(T::Newline)? || self.at(T::RBrace)? || self.at_eof()? {
            return Ok(());
        }
        let m = self.open()?;
        while !self.at(T::Newline)? && !self.at(T::RBrace)? && !self.at_eof()? {
            self.advance()?;
        }
        self.close(m, ErrorTree)?;
        Ok(())
    }

    fn set_nl(&mut self, significant: bool) -> Result<bool, CompilerError> {
        self.meter.work(1)?;
        Ok(std::mem::replace(&mut self.nl_significant, significant))
    }

    fn restore_nl(&mut self, saved: bool) -> Result<(), CompilerError> {
        self.meter.work(1)?;
        self.nl_significant = saved;
        Ok(())
    }

    fn expr(&mut self, min_bp: u8) -> Result<MarkClosed, CompilerError> {
        self.parse_rule(driver::Rule::Expression(min_bp))
    }

    fn member_name(&mut self) -> Result<(), CompilerError> {
        if self.at(T::Var)? {
            self.advance()?;
        } else {
            self.expect(T::Ident)?;
        }
        Ok(())
    }

    fn unparsed_hole(&mut self, brace: Span, before: usize) -> Result<(), CompilerError> {
        self.discard_diagnostics(before)?;
        let mut depth = 0u32;
        while !self.at_eof()? {
            match self.nth(0)? {
                T::HoleOpen => depth += 1,
                T::HoleClose if depth == 0 => break,
                T::HoleClose => depth -= 1,
                _ => {}
            }
            self.advance()?;
        }
        let opening = (brace, self.meter.copy_text("{{")?);
        let closing = if self.at(T::HoleClose)? {
            Some((self.cur_span()?, self.meter.copy_text("}}")?))
        } else {
            None
        };
        let mut diagnostic = self.meter.diagnostic(
            "unparsed-hole",
            brace,
            format_args!(
                "this `{{` opens an interpolation hole, and what follows is not an expression"
            ),
        )?;
        self.meter.fixit(
            &mut diagnostic,
            &mut 0,
            format_args!("write `{{{{` and `}}}}` for literal braces"),
            std::iter::once(opening).chain(closing),
            Applicability::MaybeIncorrect,
        )?;
        self.push_diagnostic(diagnostic)?;
        if self.at(T::HoleClose)? {
            let span = Span::new(brace.start, self.cur_span()?.start);
            let required = next_len(self.unparsed_holes.len(), self.meter)?;
            self.meter.nodes(1)?;
            self.meter
                .reserve_vec(&mut self.unparsed_holes, &mut self.hole_capacity, required)?;
            self.meter.work(1)?;
            self.unparsed_holes.push(span);
        }
        Ok(())
    }

    fn string_expr(&mut self) -> Result<MarkClosed, CompilerError> {
        self.parse_rule(driver::Rule::String)
    }

    fn pattern(&mut self) -> Result<MarkClosed, CompilerError> {
        self.parse_rule(driver::Rule::Pattern)
    }

    /// How many tokens the signed integer at `n` takes, or zero.
    ///
    /// A pattern has nothing to subtract from, so a `-` here is the number's
    /// sign. Reading it as anything else is why `match t { -5..=5 => .. }`
    /// used to be a syntax error in a language whose `Int` is signed.
    fn signed_int_width(&self, n: usize) -> Result<usize, CompilerError> {
        Ok(match (self.nth(n)?, self.nth(next_len(n, self.meter)?)?) {
            (T::Int, _) => 1,
            (T::Minus, T::Int) => 2,
            _ => 0,
        })
    }

    fn signed_int(&mut self) -> Result<(), CompilerError> {
        self.eat(T::Minus)?;
        self.expect(T::Int)?;
        Ok(())
    }

    fn type_ref(&mut self) -> Result<MarkClosed, CompilerError> {
        self.parse_rule(driver::Rule::Type)
    }

    /// Whether the current `<...>(` is the call suffix rather than comparison.
    ///
    /// The speculative read uses the type parser itself, so expression and type
    /// application cannot grow subtly different grammars. Every parser mutation is
    /// restored before the real parse.
    fn type_application_ahead(&mut self) -> Result<bool, CompilerError> {
        if !self.at(T::Lt)? {
            return Ok(false);
        }
        self.meter.nodes(1)?;
        let pos = self.pos;
        let events = self.events.len();
        let diagnostics = self.diagnostics.len();
        let nl_significant = self.nl_significant;
        let depth = self.depth;
        let depth_refusals = self.depth_refusals;
        let reported_too_deep = self.reported_too_deep;

        self.type_arg_list()?;
        let valid = self.diagnostics.len() == diagnostics
            && self.depth_refusals == depth_refusals
            && self.at(T::LParen)?;

        self.pos = pos;
        self.meter.work((self.events.len() - events) as u64)?;
        self.events.truncate(events);
        self.discard_diagnostics(diagnostics)?;
        self.nl_significant = nl_significant;
        self.depth = depth;
        self.depth_refusals = depth_refusals;
        self.reported_too_deep = reported_too_deep;
        Ok(valid)
    }

    fn type_arg_list(&mut self) -> Result<MarkClosed, CompilerError> {
        self.parse_rule(driver::Rule::TypeArguments)
    }
}

const PREFIX_BP: u8 = 21;
const POSTFIX_BP: u8 = 23;
/// `<<`, and `>>` written as two flush `>` tokens.
const SHIFT_BP: (u8, u8) = (15, 16);

/// Whether a line ending in this token continues onto the next
/// ([spec/01](../../../../docs/spec/01-lexical.md) rule 2: a binary operator,
/// `=`, `=>` or `,`).
///
/// Public because `wzi repl` has to ask the same question the parser does. A
/// session decides where an entry ends, and deciding it by any rule but this
/// one makes the REPL a second language.
pub fn continues_after(kind: TokenKind) -> bool {
    infix_bp(kind).is_some()
        || matches!(
            kind,
            T::Eq
                | T::FatArrow
                | T::Comma
                | T::Arrow
                | T::PlusEq
                | T::MinusEq
                | T::StarEq
                | T::SlashEq
                | T::PercentEq
                | T::Dot
                | T::QuestionDot
        )
}

/// Whether a line starting with this token continues the one before it
/// ([spec/01](../../../../docs/spec/01-lexical.md) rule 3).
///
/// Every infix operator except `..` and `..=`, which are excluded because `..`
/// can begin something: it is the rest-pattern marker, and a struct pattern
/// separates its fields by newlines ([ADR-0096]). `flush_right` is whether the
/// token touches what follows it, which is what tells negation from
/// subtraction; nothing else in the set has a prefix reading.
pub fn continues_before(kind: TokenKind, flush_right: bool) -> bool {
    if kind == T::Minus {
        return !flush_right;
    }
    matches!(kind, T::Dot | T::QuestionDot)
        || (infix_bp(kind).is_some() && !matches!(kind, T::DotDot | T::DotDotEq))
}

fn starts_word_operand(kind: TokenKind) -> bool {
    matches!(
        kind,
        T::Ident
            | T::Int
            | T::Float
            | T::True
            | T::False
            | T::StringOpen
            | T::Hole
            | T::Bang
            | T::Try
    )
}

fn infix_bp(kind: TokenKind) -> Option<(u8, u8)> {
    Some(match kind {
        // Loosest, and its right side is parsed at 0: the bounds of a range
        // are whole expressions, so `a + 1..b * 2` is the range anyone reading
        // it expects.
        T::DotDot | T::DotDotEq => (1, 0),
        T::QuestionQuestion => (1, 2),
        T::PipePipe => (3, 4),
        T::AmpAmp => (5, 6),
        T::EqEq | T::BangEq | T::Lt | T::LtEq | T::Gt | T::GtEq => (7, 8),
        T::Pipe => (9, 10),
        T::Caret => (11, 12),
        T::Amp => (13, 14),
        T::LtLt => SHIFT_BP,
        T::Plus | T::Minus => (17, 18),
        T::Star | T::Slash | T::Percent => (19, 20),
        _ => return None,
    })
}

fn is_cmp(kind: TokenKind) -> bool {
    matches!(
        kind,
        T::EqEq | T::BangEq | T::Lt | T::LtEq | T::Gt | T::GtEq
    )
}

/// Whether an ordering operator ascends (`<`, `<=`) or descends (`>`, `>=`);
/// `None` for the rest, which never chain.
fn ordering_direction(kind: TokenKind) -> Option<bool> {
    match kind {
        T::Lt | T::LtEq => Some(true),
        T::Gt | T::GtEq => Some(false),
        _ => None,
    }
}

fn is_operator_token(kind: TokenKind) -> bool {
    infix_bp(kind).is_some()
        || matches!(
            kind,
            T::Bang
                | T::Tilde
                | T::LBracket
                | T::RBracket
                | T::PlusEq
                | T::MinusEq
                | T::StarEq
                | T::SlashEq
                | T::PercentEq
        )
}

fn is_closer(kind: TokenKind) -> bool {
    matches!(
        kind,
        T::RParen
            | T::RBracket
            | T::RBrace
            | T::Comma
            | T::Newline
            | T::FatArrow
            | T::Colon
            | T::HoleClose
            | T::StringClose
    )
}

fn token_name(kind: TokenKind) -> &'static str {
    match kind {
        T::Ident => "an identifier",
        T::Int => "an integer",
        T::Newline => "a newline",
        T::Eq => "`=`",
        T::Colon => "`:`",
        T::Comma => "`,`",
        T::Arrow => "`->`",
        T::FatArrow => "`=>`",
        T::LParen => "`(`",
        T::RParen => "`)`",
        T::LBracket => "`[`",
        T::RBracket => "`]`",
        T::LBrace => "`{`",
        T::RBrace => "`}`",
        T::Lt => "`<`",
        T::Gt => "`>`",
        T::In => "`in`",
        T::If => "`if`",
        T::Fn => "`fn`",
        T::For => "`for`",
        T::While => "`while`",
        T::Loop => "`loop`",
        T::Let => "`let`",
        T::Import => "`import`",
        T::As => "`as`",
        T::Struct => "`struct`",
        T::Resource => "`resource`",
        T::Opaque => "`opaque`",
        T::Interface => "`interface`",
        T::Conform => "`conform`",
        T::Enum => "`enum`",
        T::Match => "`match`",
        T::Test => "`test`",
        T::Uses => "`uses`",
        T::StringOpen => "a string",
        T::StringClose => "the end of the string",
        T::HoleClose => "`}` closing the interpolation hole",
        _ => "a token",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn lex(source: &str) -> Lexed {
        crate::syntax::lex(source)
            .expect("lexer test admitted")
            .as_ref()
            .clone()
    }

    fn parse(source: &str, _lexed: &Lexed) -> Parsed {
        crate::syntax::parse(source)
            .expect("parser test admitted")
            .as_ref()
            .clone()
    }

    fn parse_ok(source: &str) -> Parsed {
        let lexed = lex(source);
        assert_eq!(lexed.diagnostics, vec![], "lex errors for {source:?}");
        let parsed = parse(source, &lexed);
        assert_eq!(parsed.diagnostics, vec![], "parse errors for {source:?}");
        assert_eq!(parsed.tree.reconstruct(&lexed, source), source, "lossless");
        parsed
    }

    /// The losslessness contract, for a file that does not parse.
    fn reconstructs(source: &str) {
        let lexed = lex(source);
        let parsed = parse(source, &lexed);
        assert_eq!(parsed.tree.reconstruct(&lexed, source), source, "lossless");
    }

    #[test]
    fn a_token_nobody_can_read_still_holds_its_place() {
        // It used to be trivia, which meant the tree simply did not have it:
        // `f(1, @)` reached the checker as `f(1)`, and the reader was told
        // about an argument they had written.
        reconstructs("fn main() {\n    let xs = [1, @, 3]\n}\n");
        reconstructs("fn f(a: Int, b: Int) {\n}\n\nfn main() {\n    f(1, @)\n}\n");
        assert_eq!(
            parse_codes("fn main() {\n    let xs = [1, @, 3]\n}\n"),
            Vec::<&str>::new(),
            "the lexer reports the character; the parser does not report it again"
        );
    }

    #[test]
    fn bit_operators_parse_beside_generic_closers_and_inout_markers() {
        parse_ok("fn f(n: Int) -> Int {\n    n >> 2\n}\n");
        parse_ok("fn f(n: Int) -> Int {\n    n << 2 | n & 1 ^ ~n\n}\n");
        parse_ok("fn f(xs: List<List<Int>>) -> List<List<Int>> {\n    xs\n}\n");
        parse_ok(
            "fn f(xs: Map<Int, List<Set<Int>>>) -> Int {\n    g<List<List<Int>>>(xs) >> 1\n}\n",
        );
        parse_ok("fn f(xs: List<Int>) {\n    sort(&xs)\n    let b = g(xs.len() & 1)\n}\n");
        parse_ok(
            "fn f(n: Int) -> Bool {\n    match n {\n        1 | 2 => n & 1 == 1\n        _ => false\n    }\n}\n",
        );
        parse_ok("fn f(n: Int) -> Int {\n    n\n        << 2\n        | 1\n}\n");
        assert_eq!(
            parse_codes("fn f(n: Int) -> Bool {\n    n > >2\n}\n").first(),
            Some(&"expected-expression")
        );
        assert_eq!(
            parse_codes("fn f(n: Int) -> Int {\n    ~ n\n}\n"),
            ["prefix-spacing"]
        );
    }

    #[test]
    fn shut_words_teach_the_language_mechanism() {
        assert_eq!(
            parse_codes("fn f<T>(x: T) {\n    defer x\n}\n"),
            vec!["no-defer"]
        );
        assert_eq!(
            parse_codes("struct Query {\n    where: Int\n}\n"),
            vec!["no-where-clause"]
        );
        assert_eq!(
            parse_codes("trait Visible {\n}\nimpl Visible {\n}\nunsafe"),
            vec!["no-user-traits", "no-user-traits", "no-unsafe"]
        );
    }

    /// The closed constructs of G-055 that the parser refuses, each once and
    /// with the spelling Wizzy has, read so the construct around it survives.
    #[test]
    fn the_closed_syntax_teaches_its_replacement() {
        fn refused(source: &str) -> Diagnostic {
            let lexed = lex(source);
            assert_eq!(lexed.diagnostics, vec![], "{source:?}");
            let parsed = parse(source, &lexed);
            assert_eq!(parsed.tree.reconstruct(&lexed, source), source, "lossless");
            assert_eq!(
                parsed.diagnostics.len(),
                1,
                "{source:?}: {:?}",
                parsed.diagnostics
            );
            parsed.diagnostics[0].clone()
        }
        let fixed = |source: &str, applicability: Applicability| {
            let diagnostic = refused(source);
            assert_eq!(diagnostic.code, "no-word-operators", "{source:?}");
            let fixit = &diagnostic.fixits[0];
            assert_eq!(fixit.applicability, applicability, "{source:?}");
            crate::diagnostics::apply(source, &fixit.edits)
                .expect("edit application succeeds")
                .expect("the edit applies")
        };
        assert_eq!(
            fixed(
                "fn f(a: Bool, b: Bool) -> Bool {\n    a and b\n}\n",
                Applicability::MachineApplicable
            ),
            "fn f(a: Bool, b: Bool) -> Bool {\n    a && b\n}\n"
        );
        assert_eq!(
            fixed(
                "fn f(a: Bool, b: Bool) -> Bool {\n    a or\n        b\n}\n",
                Applicability::MachineApplicable
            ),
            "fn f(a: Bool, b: Bool) -> Bool {\n    a ||\n        b\n}\n"
        );
        assert_eq!(
            fixed(
                "fn f(a: Bool) -> Bool {\n    not a\n}\n",
                Applicability::MaybeIncorrect
            ),
            "fn f(a: Bool) -> Bool {\n    !a\n}\n"
        );
        assert_eq!(
            refused("fn f(a: Bool) -> Bool {\n    a and b\n}\n").message,
            "Wizzy writes `and` as `&&`: the boolean operators are `&&`, `||` and `!`"
        );
        for (word, punctuation) in [("and", "&&"), ("or", "||")] {
            let source =
                format!("fn f(a: Bool, b: Bool) -> Bool {{\n    a\n        {word} b\n}}\n");
            let rewritten = fixed(&source, Applicability::MachineApplicable);
            assert_eq!(rewritten, source.replace(word, punctuation));
            parse_ok(&rewritten);
        }
        parse_ok("fn f(and: Int, or: Int) -> Int {\n    let not = and + or\n    not(not)\n}\n");

        for (source, code, message) in [
            (
                "fn f() {\n    loop {\n        break 1\n    }\n}\n",
                "no-loop-values",
                "`break` carries no value: a loop is a statement, so assign a `var` declared before the loop, or `return` the value from a function that holds the loop",
            ),
            (
                "fn f() {\n    loop {\n        continue 1\n    }\n}\n",
                "no-loop-values",
                "`continue` carries no value: it starts the next pass of the nearest loop",
            ),
            (
                "fn f() {\n    let x = while true {\n    }\n}\n",
                "no-loop-values",
                "a loop is a statement and has no value: assign a `var` declared before the loop, or `return` the value from a function that holds the loop",
            ),
            (
                "import std.fs.*\n",
                "no-glob-imports",
                "Wizzy has no glob imports: import the module and qualify what it declares, `import std.fs` and then `fs.read_text(path)`",
            ),
            (
                "import std.fs.{read_text, write_text}\n",
                "no-glob-imports",
                "Wizzy has no selective imports: import the module and qualify what it declares, `import std.fs` and then `fs.read_text(path)`",
            ),
            (
                "fn *(a: Int, b: Int) -> Int {\n    a\n}\n",
                "no-operator-overloading",
                "Wizzy has no operator overloading: operators are built in and never run user code, so name the function, `fn plus(a: Vector, b: Vector)`, and call it as `a.plus(b)`",
            ),
            (
                "fn f(p: *const Int) {\n}\n",
                "no-pointers",
                "Wizzy has no pointer types: a parameter the function changes is written `name: inout T`, and foreign memory stays behind a component boundary or a generated native binding (ADR-0128)",
            ),
            (
                "fn f(p: &mut Int) {\n}\n",
                "no-pointers",
                "Wizzy has no reference types: a parameter the function changes is written `name: inout T`, and every other value is passed as itself",
            ),
            (
                "fn f(p: Int) -> Int {\n    *p\n}\n",
                "no-pointers",
                "Wizzy has no pointers to dereference: a name holds its value, and a function that changes its caller's value takes it `inout`",
            ),
        ] {
            let diagnostic = refused(source);
            assert_eq!(
                (diagnostic.code, diagnostic.message.as_str()),
                (code, message),
                "{source:?}"
            );
        }

        let glob = refused("import std.fs.*\n");
        let repaired = crate::diagnostics::apply("import std.fs.*\n", &glob.fixits[0].edits)
            .expect("edit application succeeds")
            .expect("the edit applies");
        assert_eq!(repaired, "import std.fs\n");
        assert_eq!(parse_codes("fn <T>(x: T) {\n}\n"), vec!["expected"]);
    }

    #[test]
    fn opaque_in_a_name_position_is_an_ordinary_keyword_name_error() {
        let source = include_str!(
            "../../tests/fixtures/embedded/syntax-errors/type-syntax/opaque_is_a_keyword_not_a_name-01.wzi"
        );
        let lexed = lex(source);
        let parsed = parse(source, &lexed);
        assert!(!parsed.diagnostics.is_empty());
        assert!(
            parsed
                .diagnostics
                .iter()
                .all(|diagnostic| diagnostic.code == "keyword-name"),
            "{:?}",
            parsed.diagnostics
        );
        assert!(parsed.diagnostics.iter().all(|diagnostic| {
            diagnostic.message == "`opaque` is a keyword and cannot be used as a name"
        }));
        assert_eq!(parsed.tree.reconstruct(&lexed, source), source);
    }

    #[test]
    fn nesting_is_bounded_and_the_file_survives_it() {
        let deep = format!(
            "fn main() {{\n    let xs = {}1{}\n}}\n\nfn later() {{\n}}\n",
            "[".repeat(300),
            "]".repeat(300)
        );
        assert_eq!(parse_codes(&deep), vec!["nesting-limit"]);
        reconstructs(&deep);
    }

    #[test]
    fn nested_grammar_uses_the_default_thread_stack() {
        std::thread::spawn(|| {
            for (prefix, suffix, count) in [("[", "]", 240), ("(", ")", 240), ("f(", ")", 120)] {
                parse_ok(&format!(
                    "fn main() {{\n    {}0{}\n}}\n",
                    prefix.repeat(count),
                    suffix.repeat(count)
                ));
            }
            parse_ok(&format!(
                "fn f(value: {}Int{}) {{}}\n",
                "List<".repeat(240),
                ">".repeat(240)
            ));
            parse_ok(&format!(
                "fn f({}value{}: Int) {{}}\n",
                "(".repeat(240),
                ")".repeat(240)
            ));
            parse_ok(&format!(
                "fn main() {{ f<{}Int{}>(0) }}\n",
                "List<".repeat(240),
                ">".repeat(240)
            ));
            parse_ok(&format!(
                "fn main() {{ {}{{ 0 }} }}\n",
                "if true { 0 } else ".repeat(200)
            ));
            parse_ok(&format!(
                "fn main() {{ {}0{} }}\n",
                "while true { ".repeat(200),
                " }".repeat(200)
            ));
        })
        .join()
        .expect("nested grammar parses on the default stack");
    }

    #[test]
    fn grammar_continuations_preserve_mixed_contexts_and_following_items() {
        std::thread::spawn(|| {
            let mut expression = "0".to_string();
            for level in 0..80 {
                expression = match level % 8 {
                    0 => format!("({expression})"),
                    1 => format!("[\"key\": {expression}]"),
                    2 => format!("f(value: {expression})"),
                    3 => format!("if true {{ {expression} }} else {{ 0 }}"),
                    4 => format!("match 0 {{ _ if true => {expression} }}"),
                    5 => format!("fn((value): (Int)) -> Int {{ {expression} }}"),
                    6 => format!("\"value {{{expression}}}\""),
                    _ => format!("match 0 {{ \"{{{expression}}}\" => 0 }}"),
                };
            }
            let source = format!("fn main() {{\n    {expression}\n}}\nfn later() {{ 1 }}\n");
            let parsed = parse_ok(&source);
            assert_eq!(
                parsed
                    .tree
                    .nodes
                    .iter()
                    .filter(|node| node.kind == FnItem)
                    .count(),
                2
            );
        })
        .join()
        .expect("mixed grammar contexts resume on the default stack");
    }

    fn parse_codes(source: &str) -> Vec<&'static str> {
        let lexed = lex(source);
        parse(source, &lexed)
            .diagnostics
            .into_iter()
            .map(|d| d.code)
            .collect()
    }

    #[test]
    fn items_parse() {
        let parsed = parse_ok("import std.fs as files\n");
        let import = parsed
            .tree
            .node_of(parsed.tree.root, ImportItem)
            .expect("an import");
        assert!(parsed.tree.node_of(import, ImportBinding).is_some());
        parse_ok("pub struct Point {\n    x: Float\n    y: Float\n}\n");
        parse_ok("enum Shape {\n    Circle(Float)\n    Rect(Float, Float)\n    Empty\n}\n");
        parse_ok("let LIMIT = 100\n");
        parse_ok("fn main() uses io {\n    print(\"hi\")\n}\n");
        parse_ok("test \"adds\" {\n    assert 1 + 1 == 2\n}\n");
    }

    /// Both declarations parse into their own nodes, losslessly.
    #[test]
    fn interface_and_conform_declarations_parse_into_their_own_nodes() {
        let source = "pub interface Sink<Item> {\n    /// Takes one item.\n    fn take(sink: inout Self, item: Item) uses io\n    fn count(sink: Self) -> Int\n}\n\nconform shapes.Buffer<T: Show> to Sink<T> {\n    pub fn take(buffer: inout Buffer<T>, item: T) uses io {\n        print(\"{item}\")\n    }\n\n    fn count(buffer: Buffer<T>) -> Int {\n        0\n    }\n}\n";
        let parsed = parse_ok(source);
        let tree = &parsed.tree;
        let interface = tree
            .node_of(tree.root, InterfaceItem)
            .expect("an interface");
        assert!(tree.node_of(interface, GenericParamList).is_some());
        let requirements: Vec<_> = tree.nodes_of(interface, RequirementItem).collect();
        assert_eq!(requirements.len(), 2);
        assert!(tree.node_of(requirements[0], UsesClause).is_some());
        assert!(tree.node_of(requirements[0], Block).is_none());
        let conform = tree.node_of(tree.root, ConformItem).expect("a conformance");
        let target = tree.node_of(conform, ConformTarget).expect("its type");
        let params = tree
            .node_of(target, GenericParamList)
            .expect("its parameters");
        let param = tree.node_of(params, GenericParam).expect("a parameter");
        assert!(tree.node_of(param, PathType).is_some(), "a bound is a type");
        assert!(tree.node_of(conform, PathType).is_some());
        assert_eq!(tree.nodes_of(conform, FnItem).count(), 2);
    }

    /// A bound is read as a type, so an interface bound has its shape: a path,
    /// and arguments. A missing bound does not take the `>` or `+` after it.
    #[test]
    fn a_bound_is_written_as_a_type() {
        let parsed = parse_ok(
            "fn total<I: Iterator<Int>, T: shapes.Describe + Show>(items: I, value: T) {\n}\n",
        );
        let tree = &parsed.tree;
        let function = tree.node_of(tree.root, FnItem).expect("a function");
        let params = tree
            .node_of(function, GenericParamList)
            .expect("parameters");
        let bounds: Vec<usize> = tree
            .nodes_of(params, GenericParam)
            .map(|param| tree.nodes_of(param, PathType).count())
            .collect();
        assert_eq!(bounds, vec![1, 2]);
        for source in ["fn f<T: >() {\n}\n", "fn f<T: + Ord>() {\n}\n"] {
            reconstructs(source);
            assert_eq!(parse_codes(source), vec!["expected-type"], "{source}");
        }
    }

    #[test]
    fn a_malformed_interface_or_conformance_is_one_refusal_per_mistake() {
        for (source, expected) in [
            (
                "interface Describe {\n    fn describe(value: Self) -> String {\n        \"x\"\n    }\n}\n",
                vec!["requirement-body"],
            ),
            (
                "interface Describe {\n    let limit = 3\n    fn describe(value: Self) -> String\n}\n",
                vec!["expected-requirement"],
            ),
            (
                "conform Point to Describe {\n    let limit = 3\n}\n",
                vec!["expected-implementation"],
            ),
            (
                "pub conform Point to Describe {\n}\n",
                vec!["pub-conformance"],
            ),
            ("conform Point Describe {\n}\n", vec!["expected"]),
        ] {
            reconstructs(source);
            let codes = parse_codes(source);
            for code in codes.iter().filter(|code| **code != "expected") {
                assert!(crate::explain::explain(code).is_some(), "`{code}`");
            }
            assert_eq!(codes, expected, "{source}");
        }
    }

    #[test]
    fn an_import_without_as_parses_and_is_reported_by_lowering() {
        parse_ok("import std.fs\n");
        assert_eq!(parse_codes("import std.fs as\n"), vec!["expected"]);
    }

    /// A line beginning with an operator that cannot begin an expression
    /// continues the one before it ([ADR-0096]). `..` is excluded because it
    /// opens a rest-pattern, and a flush `-` is negation.
    #[test]
    fn a_leading_operator_continues_its_line() {
        for operator in [
            "&&", "||", "??", "==", "!=", "<", "<=", ">", ">=", "+", "*", "/", "%",
        ] {
            parse_ok(&format!(
                "fn f() {{\n    let x = a\n        {operator} b\n}}\n"
            ));
        }
        parse_ok("fn f() {\n    let x = a\n        - b\n}\n");
        // Flush against its operand, `-b` is negation, so the line before it
        // has already ended and the statement is `-b`.
        assert_eq!(
            parse_codes("fn f() {\n    let x = a\n        -b\n}\n"),
            Vec::<&str>::new()
        );
        assert!(
            parse_codes("fn f() {\n    let x = a\n        ..b\n}\n")
                .contains(&"expected-expression"),
            "`..` opens a rest-pattern and must not continue a line"
        );
        // The rest-pattern spelling the exclusion protects.
        parse_ok(
            "fn f(u: User) -> Int {\n    match u {\n        User(id: n,\n            ..) => n\n    }\n}\n",
        );

        let source = "fn f() {\n    let x = a\n        -";
        let lexed = lex(source);
        let parsed = parse(source, &lexed);
        assert_eq!(
            parsed
                .tree
                .nodes
                .iter()
                .filter(|node| node.kind == ExprStmt)
                .count(),
            0,
            "the synthetic EOF is not an operand touching `-`"
        );
    }

    #[test]
    fn fn_signature_forms() {
        parse_ok("fn f(a: Int, b: inout List<Int>, c: Int = 3) -> Int {\n    a\n}\n");
        parse_ok("fn optional(a: Int?, b: List<String?>?) -> Int? {\n    a\n}\n");
        parse_ok(
            "fn load(path: String) -> Result<List<String>, fs.Error>\n    uses fs.read\n{\n    try fs.read_text(path)\n}\n",
        );
        parse_ok("fn swap_pair<A, B>(p: Pair<A, B>) -> Pair<B, A> {\n    p\n}\n");
    }

    #[test]
    fn question_is_specific_to_optional_types() {
        assert_eq!(
            parse_codes("fn f() {\n    let x = a ? b\n}\n"),
            vec!["bare-question"]
        );
        assert_eq!(
            parse_codes("fn f(x: Int??) {\n}\n"),
            vec!["optional-type-nesting"]
        );
    }

    #[test]
    fn statement_termination_and_continuation() {
        parse_ok(
            "fn f() {\n    let total = price +\n        tax\n    let x = raw\n        .trim()\n        .to_lower()\n}\n",
        );
        parse_ok(
            "fn f() {\n    let x = raw.\n        trim().\n        to_lower()\n    let y = user?.\n        address?.\n        city\n    let z = user\n        ?.address\n        ?.city\n}\n",
        );
        parse_ok("fn f() {\n    let p = Point(\n        x: 1.0,\n        y: 2.0,\n    )\n}\n");
    }

    #[test]
    fn loop_forms_have_one_spelling_each() {
        parse_ok("fn f() {\n    for user in users {\n        print(user)\n    }\n}\n");
        parse_ok(
            "fn f() {\n    for inout user in &users {\n        user.active = true\n    }\n}\n",
        );
        parse_ok("fn f() {\n    for i in 0..10 {\n        print(\"{i}\")\n    }\n}\n");
        parse_ok("fn f() {\n    while count < limit {\n        count += 1\n    }\n}\n");
        parse_ok("fn f() {\n    loop {\n        break\n    }\n}\n");
        parse_ok("fn f() {\n    for (k, v) in pairs {\n        continue\n    }\n}\n");
        assert_eq!(
            parse_codes("fn f() {\n    for inout x in xs {\n    }\n}\n"),
            vec!["inout-needs-ref"]
        );
        assert_eq!(
            parse_codes("fn f() {\n    for inout x in & xs {\n    }\n}\n"),
            vec!["amp-spacing"]
        );
    }

    #[test]
    fn an_unclosed_for_head_stops_at_eof() {
        for source in [
            "fn f() {\n    for (x in xs\n}\n",
            "fn f() {\n    for [x in xs\n}\n",
        ] {
            let codes = parse_codes(source);
            assert!(codes.contains(&"expected"), "{codes:?}");
            reconstructs(source);
        }
    }

    #[test]
    fn expressions() {
        parse_ok(
            "fn f() {\n    let a = counts[w] ?? 0\n    let b = user?.nickname ?? \"anon\"\n    let c = (n % 3, n % 5)\n    (a, b) = (b, a)\n    xs[i] = xs[j - 1]\n    heal(&party.members[i])\n    reverse(&xs[2..8])\n}\n",
        );
        parse_ok(
            "fn f() {\n    let evens = numbers.filter(fn(n) { n % 2 == 0 })\n    let inc = fn(n: Int) -> Int { n + 1 }\n}\n",
        );
        parse_ok(
            "fn f() {\n    let m = [\"a\": 1, \"b\": 2]\n    var e = Map<String, Int>()\n    let xs = [1, 2, 3]\n    let empty: List<Int> = []\n}\n",
        );
    }

    #[test]
    fn type_application_is_a_call_suffix_and_not_a_spacing_rule() {
        for source in [
            "fn f() {\n    let _ = identity<Int>(1)\n}\n",
            "fn f() {\n    let _ = identity < List<Int> > ([])\n}\n",
            "fn f() {\n    let _ = Choice.Value<Map<String, Int>>(Map<String, Int>())\n}\n",
            "fn f() {\n    let _ = apply<fn(Int) -> Int>(identity)\n}\n",
        ] {
            parse_ok(source);
        }

        for source in [
            "fn f() {\n    let _ = left < right\n}\n",
            "fn f() {\n    let _ = left < right && high > low\n}\n",
            "fn f() {\n    let _ = (left < right) == (high > low)\n}\n",
        ] {
            parse_ok(source);
        }

        assert!(!parse_codes("fn f() {\n    let _ = identity<Int>\n}\n").is_empty());
    }

    #[test]
    fn match_forms() {
        parse_ok(
            "fn f(n: Int) -> String {\n    match (n % 3, n % 5) {\n        (0, 0) => \"FizzBuzz\"\n        (0, _) => \"Fizz\"\n        _ => \"{n}\"\n    }\n}\n",
        );
        parse_ok(
            "fn f(age: Int) -> Int {\n    match age {\n        0..=4 => 0\n        6 | 7 => 1\n        x if x >= 65 => 6\n        _ => 12\n    }\n}\n",
        );
        parse_ok(
            "fn f(u: User) {\n    match u {\n        User(name, age, ..) => print(name)\n        Shape.Circle(r) => print(\"{r}\")\n        Err(ConfigError.BadPort(raw)) => print(raw)\n    }\n}\n",
        );
    }

    #[test]
    fn strings_with_holes() {
        parse_ok(
            "fn f() {\n    print(\"Hello {user.name}, {count + 1} items at {price:.2}\")\n    print(\"words: {text.split(\", \").len()}\")\n}\n",
        );
    }

    #[test]
    fn malformed_loop_shapes_are_rejected_once() {
        for (source, code) in [
            ("fn f() {\n    while {\n    }\n}\n", "while-needs-condition"),
            (
                "fn f() {\n    loop x < 3 {\n    }\n}\n",
                "loop-has-condition",
            ),
        ] {
            assert_eq!(parse_codes(source), vec![code], "{source}");
            reconstructs(source);
        }
    }

    #[test]
    fn for_requires_an_iteration_header() {
        for source in [
            "fn f() {\n    for x < 3 {\n    }\n}\n",
            "fn f() {\n    for {\n    }\n}\n",
        ] {
            let lexed = lex(source);
            let parsed = parse(source, &lexed);
            assert!(!parsed.diagnostics.is_empty(), "{source}");
            assert!(
                parsed
                    .diagnostics
                    .iter()
                    .all(|diagnostic| diagnostic.fixits.is_empty()),
                "{source}: {:?}",
                parsed.diagnostics
            );
            assert_eq!(parsed.tree.reconstruct(&lexed, source), source, "lossless");
        }
    }

    #[test]
    fn a_let_condition_tests_an_if_or_a_while() {
        for (source, owner) in [
            (
                "fn f() {\n    if let Some(x) = y { x } else { 0 }\n}\n",
                IfExpr,
            ),
            (
                "fn f() {\n    if c { 1 } else if let Ok(x) = r { x } else { 0 }\n}\n",
                IfExpr,
            ),
            (
                "fn f() {\n    while let Some(top) =\n        q.pop() {\n    }\n}\n",
                WhileStmt,
            ),
        ] {
            let parsed = parse_ok(source);
            let tree = &parsed.tree;
            let owners: Vec<_> = (0..tree.nodes.len() as u32)
                .map(NodeId)
                .filter(|&id| tree.node_of(id, LetCondition).is_some())
                .map(|id| tree.kind(id))
                .collect();
            assert_eq!(owners, [owner], "{source}");
        }
        assert_eq!(
            parse_codes("fn f() {\n    if let Some(x) y {\n    }\n}\n").first(),
            Some(&"expected")
        );
        assert_eq!(
            parse_codes("fn f() {\n    let x = let y = 1\n}\n").first(),
            Some(&"expected-expression")
        );
    }

    #[test]
    fn ordering_chains_run_in_one_direction() {
        for chain in [
            "a < b < c",
            "a <= b < c <= d",
            "a > b >= c",
            "a >= b > c >= d",
        ] {
            let source = format!("fn f() {{\n    let x = {chain}\n}}\n");
            assert_eq!(parse_codes(&source), Vec::<&str>::new(), "{chain}");
        }
        for chain in [
            "a < b > c",
            "a <= b >= c",
            "a == b == c",
            "a < b == c",
            "a != b < c",
            "a > b <= c",
        ] {
            let source = format!("fn f() {{\n    let x = {chain}\n}}\n");
            assert_eq!(parse_codes(&source), vec!["comparison-chain"], "{chain}");
        }
        assert_eq!(
            parse_codes("fn f() {\n    let x = (a < b) < c && c < d\n}\n"),
            Vec::<&str>::new()
        );
    }

    #[test]
    fn ambiguous_minus_rejected() {
        assert!(parse_codes("fn f() {\n    let x = a -c\n}\n").contains(&"ambiguous-minus"));
        assert_eq!(
            parse_codes("fn f() {\n    let x = a - c\n}\n"),
            Vec::<&str>::new()
        );
        assert_eq!(
            parse_codes("fn f() {\n    let x = a-c\n}\n"),
            Vec::<&str>::new()
        );
    }

    #[test]
    fn bare_try_at_line_end_rejected() {
        assert!(
            parse_codes("fn f() {\n    let x = try\n        parse(y)\n}\n")
                .contains(&"try-newline")
        );
    }

    #[test]
    fn deterministic_is_a_keyword_only_after_scope() {
        assert!(parse_codes("fn f() {\n    scope deterministic {\n    }\n}\n").is_empty());
        assert_eq!(
            parse_codes("fn f() {\n    let deterministic = 1\n}\n"),
            vec!["reserved-word"]
        );
        assert!(
            parse_codes("fn f() {\n    scope\n    deterministic {\n    }\n}\n")
                .contains(&"expected")
        );
    }

    #[test]
    fn newline_ends_statement_before_paren() {
        // `f` then `(x)` on the next line is two statements, not a call.
        let source = "fn g() {\n    let a = f\n    (x)\n}\n";
        let lexed = lex(source);
        let parsed = parse(source, &lexed);
        assert_eq!(parsed.diagnostics, vec![]);
        let tree = &parsed.tree;
        let root = tree.root;
        let f = tree.node_of(root, FnItem).unwrap();
        let block = tree.node_of(f, Block).unwrap();
        assert_eq!(tree.child_nodes(block).count(), 2);
    }

    /// A header may wrap before `->`, `uses`, or `{`: the formatter's own
    /// output does, for a signature too long for one line. Nothing inside a
    /// body may, because nothing inside a body has a header to wrap.
    #[test]
    fn only_an_item_header_wraps_before_its_brace() {
        for source in [
            "fn f()\n{\n}\n",
            "fn f()\n    -> Int\n{\n    1\n}\n",
            "fn f() -> Int\n    uses io\n{\n    1\n}\n",
            "test \"t\"\n{\n}\n",
        ] {
            assert_eq!(parse_codes(source), Vec::<&str>::new(), "{source:?}");
        }
        for source in [
            "fn f() {\n    scope\n    {\n    }\n}\n",
            "fn f() {\n    if true\n    {\n    }\n}\n",
            "fn f() {\n    for x in xs\n    {\n    }\n}\n",
            "fn f() {\n    match x\n    {\n    }\n}\n",
        ] {
            assert!(
                parse_codes(source).contains(&"expected"),
                "{source:?} was accepted"
            );
        }
    }
}
