mod controls;
mod driver;
mod expressions;
mod functions;
mod items;
mod literals;
mod metering;
mod patterns;
mod statements;
mod types;

use NodeKind::*;
use TokenKind as T;

use crate::compiler_control::CompilerError;
use crate::db::phase::PhaseMeter;
use crate::diagnostics::{Applicability, Diagnostic};
use crate::span::Span;
use crate::syntax::kind::NodeKind;
use crate::syntax::lexer::Lexed;
use crate::syntax::token::TokenKind;
use crate::syntax::tree::{Child, Node, NodeId, SyntaxTree, is_trivia};

use metering::{materialize_tree, next_len};

/// Shared budget for nested constructs and left-associated expression chains.
const MAX_NESTING: u32 = 256;

const PREFIX_POWER: u8 = 21;
const POSTFIX_POWER: u8 = 23;
/// `<<`, and `>>` written as two flush `>` tokens.
const SHIFT_POWER: (u8, u8) = (15, 16);

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Parsed {
    pub tree: SyntaxTree,
    pub diagnostics: Vec<Diagnostic>,
    /// Spans the parser read as code because a `{` said so, and then found
    /// were not an expression. Every lexical complaint inside one is about a
    /// reading the parser has retracted ([ADR-0047]).
    pub unparsed_holes: Vec<Span>,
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

struct Parser<'source, 'meter, 'db> {
    meter: &'meter PhaseMeter<'db>,
    source: &'source str,
    lexed: &'source Lexed,
    significant: Vec<usize>,
    position: usize,
    events: Vec<Event>,
    event_capacity: u64,
    diagnostics: Vec<Diagnostic>,
    diagnostic_capacity: u64,
    unparsed_holes: Vec<Span>,
    hole_capacity: u64,
    newlines_significant: bool,
    /// How deep the tree being built is right now.
    depth: u32,
    /// Monotonic, so an enclosing construct can tell that one of its children
    /// was refused even when a nested statement starts its own diagnostic.
    depth_refusals: u32,
    /// Whether this statement has already been refused for nesting too deep.
    reported_too_deep: bool,
}

impl<'source> Parser<'source, '_, '_> {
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

    fn close(&mut self, mark: MarkOpened, kind: NodeKind) -> Result<MarkClosed, CompilerError> {
        self.meter.nodes(1)?;
        self.meter.work(1)?;
        match &mut self.events[mark.index] {
            Event::Open { kind: slot, .. } => *slot = kind,
            Event::Close | Event::Advance | Event::Tombstone => {
                unreachable!("a mark starts at an open event")
            }
        }
        self.push_event(Event::Close)?;
        Ok(MarkClosed { index: mark.index })
    }

    /// Wraps a finished node in a new one. The wrapper is linked forward from
    /// the outermost node already wrapping `mark`, so no event moves.
    fn open_before(&mut self, mark: MarkClosed) -> Result<MarkOpened, CompilerError> {
        self.meter.nodes(1)?;
        let mut outermost = mark.index;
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
        debug_assert!(self.position < self.significant.len());
        self.push_event(Event::Advance)?;
        self.position += 1;
        Ok(())
    }

    fn nth(&self, ahead: usize) -> Result<TokenKind, CompilerError> {
        self.meter.work(1)?;
        let index = self
            .position
            .checked_add(ahead)
            .ok_or_else(|| self.meter.overflow_error())?;
        Ok(self
            .significant
            .get(index)
            .map_or(T::Eof, |&index| self.lexed.tokens[index].kind))
    }

    fn at(&self, kind: TokenKind) -> Result<bool, CompilerError> {
        Ok(self.nth(0)? == kind)
    }

    fn at_eof(&self) -> Result<bool, CompilerError> {
        self.meter.work(1)?;
        Ok(self.position >= self.significant.len())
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
        let mut ahead = 0;
        while self.nth(ahead)? == T::Newline {
            ahead += 1;
        }
        self.nth(ahead)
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
            .position
            .checked_add(ahead)
            .ok_or_else(|| self.meter.overflow_error())?;
        Ok(match self.significant.get(index) {
            Some(&index) => self.lexed.tokens.get(index + 1).is_some_and(|token| {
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

    fn current_span(&self) -> Result<Span, CompilerError> {
        self.meter.work(1)?;
        Ok(match self.significant.get(self.position) {
            Some(&index) => self.lexed.tokens[index].span,
            None => {
                let end =
                    u32::try_from(self.source.len()).map_err(|_| self.meter.overflow_error())?;
                Span::new(end, end)
            }
        })
    }

    /// Where the last token the parser took ends.
    fn previous_token_end(&self) -> Result<u32, CompilerError> {
        self.meter.work(1)?;
        Ok(
            match self
                .position
                .checked_sub(1)
                .and_then(|at| self.significant.get(at))
            {
                Some(&index) => self.lexed.tokens[index].span.end,
                None => 0,
            },
        )
    }

    fn current_text(&self) -> Result<&'source str, CompilerError> {
        let text = self.current_span()?.text(self.source);
        Ok(text)
    }

    fn text_at(&self, ahead: usize) -> Result<&'source str, CompilerError> {
        self.meter.work(1)?;
        let index = self
            .position
            .checked_add(ahead)
            .ok_or_else(|| self.meter.overflow_error())?;
        Ok(self
            .significant
            .get(index)
            .map_or("", |&index| self.lexed.tokens[index].span.text(self.source)))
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
            match self.significant.get(self.position) {
                Some(&index) if index > 0 => !matches!(
                    self.lexed.tokens[index - 1].kind,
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
        let diagnostic = self.meter.diagnostic(code, self.current_span()?, message)?;
        self.push_diagnostic(diagnostic)
    }

    fn advance_with_error(
        &mut self,
        code: &'static str,
        message: std::fmt::Arguments<'_>,
    ) -> Result<MarkClosed, CompilerError> {
        self.err_here(code, message)?;
        let mark = self.open()?;
        if !self.at_eof()? && !is_closer(self.nth(0)?) {
            self.advance()?;
        }
        self.close(mark, ErrorTree)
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
        let mark = self.open()?;
        self.advance()?;
        self.close(mark, ErrorTree)
    }

    fn name_keyword_diagnostic(&mut self) -> Result<Diagnostic, CompilerError> {
        let kind = self.nth(0)?;
        if kind == T::Reserved {
            return self.reserved_diagnostic();
        }
        let text = self.current_text()?;
        if matches!(kind, T::Interface | T::Conform) {
            return self.meter.diagnostic(
                "keyword-name",
                self.current_span()?,
                format_args!(
                    "`{text}` is a keyword and cannot be used as a name: ADR-0133 took it for interfaces at M1"
                ),
            );
        }
        self.meter.diagnostic(
            "keyword-name",
            self.current_span()?,
            format_args!("`{text}` is a keyword and cannot be used as a name"),
        )
    }

    fn reserved_diagnostic(&mut self) -> Result<Diagnostic, CompilerError> {
        if matches!(self.nth(0)?, T::Opaque | T::Interface | T::Conform) {
            return self.name_keyword_diagnostic();
        }
        let text = self.current_text()?;
        let span = self.current_span()?;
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
            self.current_span()?,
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
    /// and `field(x)` both start with a name) so this stops only where nothing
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
            if matches!(kind, T::HoleRejected | T::StringRejected) {
                return Ok(());
            }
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

    fn module(&mut self) -> Result<(), CompilerError> {
        let mark = self.open()?;
        loop {
            self.skip_newlines()?;
            if self.at_eof()? {
                break;
            }
            let before = self.position;
            self.item()?;
            if !self.at(T::Newline)? && !self.at_eof()? {
                self.err_here(
                    "expected",
                    format_args!("expected a newline after this item"),
                )?;
                self.sync_to_newline()?;
            }
            if self.position == before {
                self.advance_with_error("expected-item", format_args!("expected an item"))?;
                if self.position == before {
                    self.advance()?;
                }
            }
        }
        self.close(mark, Module)?;
        Ok(())
    }

    fn sync_to_newline(&mut self) -> Result<(), CompilerError> {
        if self.at(T::Newline)? || self.at_eof()? {
            return Ok(());
        }
        let mark = self.open()?;
        while !self.at(T::Newline)? && !self.at_eof()? {
            self.advance()?;
        }
        self.close(mark, ErrorTree)?;
        Ok(())
    }

    fn item(&mut self) -> Result<(), CompilerError> {
        let after_pub = usize::from(self.at(T::Pub)?);
        let has_opaque = self.nth(after_pub)? == T::Opaque;
        let kind = self.nth(after_pub + usize::from(has_opaque))?;
        if has_opaque && !matches!(kind, T::Struct | T::Resource | T::Enum) {
            self.err_here(
                "opaque-item",
                format_args!("`opaque` seals a `struct`, `enum`, or `resource` representation"),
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
                let mark = self.open()?;
                self.advance()?;
                while !self.at(T::Newline)? && !self.at(T::LBrace)? && !self.at_eof()? {
                    self.advance()?;
                }
                if self.at(T::LBrace)? {
                    self.skip_balanced(false)?;
                }
                self.close(mark, ErrorTree)?;
            }
            _ => {
                self.err_here(
                    "expected-item",
                    format_args!("expected an item: `import`, `struct`, `enum`, `interface`, `conform`, `fn`, `let`, or `test`"),
                )?;
                self.sync_to_newline()?;
            }
        }
        Ok(())
    }

    fn import_item(&mut self) -> Result<(), CompilerError> {
        let mark = self.open()?;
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
        self.close(mark, ImportItem)?;
        Ok(())
    }

    /// `.*` or `.{a, b}` after an import path. The import keeps the path
    /// before it, which is what removing the list leaves.
    fn import_list(&mut self) -> Result<(), CompilerError> {
        let mark = self.open()?;
        let start = self.current_span()?.start;
        self.advance()?;
        let glob = self.at(T::Star)?;
        if glob {
            self.advance()?;
        } else {
            self.skip_balanced(false)?;
        }
        let end = self.previous_token_end()?;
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
        self.close(mark, ErrorTree)?;
        Ok(())
    }

    fn struct_item(&mut self) -> Result<(), CompilerError> {
        let mark = self.open()?;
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
            let field = self.open()?;
            self.expect(T::Ident)?;
            self.expect(T::Colon)?;
            self.type_ref()?;
            self.external_name()?;
            self.close(field, FieldDef)?;
            if !self.at(T::Newline)? && !self.at(T::Comma)? && !self.at(T::RBrace)? {
                self.err_here(
                    "expected",
                    format_args!("expected a newline or `,` between fields"),
                )?;
                self.sync_to_newline()?;
            }
        }
        self.expect(T::RBrace)?;
        self.close(mark, StructItem)?;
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
                format_args!("expected the field's external name as a string after `as`"),
            )?;
        }
        Ok(())
    }

    fn enum_item(&mut self) -> Result<(), CompilerError> {
        let mark = self.open()?;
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
            let variant = self.open()?;
            self.expect(T::Ident)?;
            if self.at(T::LParen)? {
                self.advance()?;
                let saved = self.set_newlines(false)?;
                loop {
                    self.skip_newlines()?;
                    if self.at(T::RParen)? || self.at_eof()? {
                        break;
                    }
                    if self.at(T::Ident)? && self.nth(1)? == T::Colon {
                        let field = self.open()?;
                        self.expect(T::Ident)?;
                        self.expect(T::Colon)?;
                        self.type_ref()?;
                        self.external_name()?;
                        self.close(field, FieldDef)?;
                    } else {
                        self.type_ref()?;
                    }
                    self.skip_newlines()?;
                    if !self.eat(T::Comma)? {
                        break;
                    }
                }
                self.expect(T::RParen)?;
                self.restore_newlines(saved)?;
            }
            self.close(variant, VariantDef)?;
            if !self.at(T::Newline)? && !self.at(T::Comma)? && !self.at(T::RBrace)? {
                self.err_here(
                    "expected",
                    format_args!("expected a newline or `,` between variants"),
                )?;
                self.sync_to_newline()?;
            }
        }
        self.expect(T::RBrace)?;
        self.close(mark, EnumItem)?;
        Ok(())
    }

    fn fn_item(&mut self) -> Result<(), CompilerError> {
        self.parse_rule(driver::Rule::Function { rejected: false })?;
        Ok(())
    }

    /// `fn +(...)` or `fn operator==(...)`: an operator declared as a function.
    /// The function is then read without a name, so its body is still checked.
    fn operator_name(&mut self) -> Result<bool, CompilerError> {
        let named = self.at(T::Ident)? && self.text_is(self.current_text()?, "operator")?;
        let at = usize::from(named);
        let mut end = at;
        while is_operator_token(self.nth(end)?) {
            end += 1;
        }
        if end == at || self.nth(end)? != T::LParen {
            return Ok(false);
        }
        let mark = self.open()?;
        let start = self.current_span()?.start;
        for _ in 0..end {
            self.advance()?;
        }
        let diagnostic = self.meter.diagnostic(
            "no-operator-overloading",
            Span::new(start, self.previous_token_end()?),
            format_args!(
                "Wizzy has no operator overloading: operators are built in and never run user code, so name the function, `fn plus(a: Vector, b: Vector)`, and call it as `a.plus(b)`"
            ),
        )?;
        self.push_diagnostic(diagnostic)?;
        self.close(mark, ErrorTree)?;
        Ok(true)
    }

    fn generic_params(&mut self) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.expect(T::Lt)?;
        // Newlines inside the brackets are layout, not statement ends: the
        // formatter breaks a long parameter list across lines, and what it
        // writes has to be readable back.
        let saved = self.set_newlines(false)?;
        loop {
            self.skip_newlines()?;
            let parameter = self.open()?;
            self.expect(T::Ident)?;
            if self.eat(T::Colon)? {
                loop {
                    self.bound()?;
                    if !self.eat(T::Plus)? {
                        break;
                    }
                }
            }
            self.close(parameter, GenericParam)?;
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
        self.restore_newlines(saved)?;
        self.close(mark, GenericParamList)?;
        Ok(())
    }

    /// A bound is written as a type: `Ord`, `Iterator<Int>`, `shapes.Describe`.
    /// A missing one is reported where it belongs, without taking the `>` or
    /// `+` that follows.
    fn bound(&mut self) -> Result<(), CompilerError> {
        if matches!(self.nth(0)?, T::Gt | T::Plus) {
            return self.err_here("expected-type", format_args!("expected a type"));
        }
        self.type_ref()?;
        Ok(())
    }

    fn param_list(&mut self) -> Result<(), CompilerError> {
        self.parse_rule(driver::Rule::Parameters)?;
        Ok(())
    }

    fn at_read_mode(&self) -> Result<bool, CompilerError> {
        Ok(self.at(T::Ident)?
            && self.text_is(self.current_text()?, "read")?
            && matches!(self.nth(1)?, T::Ident | T::Fn | T::LParen))
    }

    fn uses_clause(&mut self) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.expect(T::Uses)?;
        loop {
            self.effect_path()?;
            if !self.eat(T::Comma)? {
                break;
            }
            self.skip_newlines()?;
        }
        self.close(mark, UsesClause)?;
        Ok(())
    }

    fn effect_path(&mut self) -> Result<(), CompilerError> {
        let effect = self.open()?;
        self.expect(T::Ident)?;
        while self.at(T::Dot)? {
            self.advance()?;
            self.expect(T::Ident)?;
        }
        self.close(effect, EffectPath)?;
        Ok(())
    }

    /// `effect ai`: a module declaring an effect its primitives carry. The
    /// compiler has no built-in effect list (docs/design/effects.md).
    fn effect_item(&mut self) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.eat(T::Pub)?;
        self.expect(T::Effect)?;
        self.effect_path()?;
        self.close(mark, EffectItem)?;
        Ok(())
    }

    /// The effect row of a function *type*. A bare row is one effect; more than
    /// one is parenthesised, because a bare comma here cannot be told from the
    /// comma between two parameters.
    fn type_uses_row(&mut self) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.expect(T::Uses)?;
        if self.eat(T::LParen)? {
            let saved = self.set_newlines(false)?;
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
            self.restore_newlines(saved)?;
        } else {
            self.effect_path()?;
        }
        self.close(mark, UsesClause)?;
        Ok(())
    }

    fn const_item(&mut self) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.eat(T::Pub)?;
        self.expect(T::Let)?;
        self.expect(T::Ident)?;
        if self.eat(T::Colon)? {
            self.type_ref()?;
        }
        self.expect(T::Eq)?;
        self.skip_newlines()?;
        self.expr(0)?;
        self.close(mark, ConstItem)?;
        Ok(())
    }

    fn test_item(&mut self) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.expect(T::Test)?;
        if self.at(T::StringOpen)? {
            self.string_expr()?;
        } else {
            self.err_here("expected", format_args!("expected a test name string"))?;
        }
        if self.at_past_newlines(T::LBrace)? {
            self.skip_newlines()?;
        }
        self.block()?;
        self.close(mark, TestItem)?;
        Ok(())
    }

    fn block(&mut self) -> Result<MarkClosed, CompilerError> {
        self.parse_rule(driver::Rule::Block)
    }

    fn sync_statement(&mut self) -> Result<(), CompilerError> {
        if matches!(
            self.nth(0)?,
            T::Newline | T::HoleRejected | T::StringRejected
        ) || self.at(T::RBrace)?
            || self.at_eof()?
        {
            return Ok(());
        }
        let mark = self.open()?;
        while !matches!(
            self.nth(0)?,
            T::Newline | T::HoleRejected | T::StringRejected
        ) && !self.at(T::RBrace)?
            && !self.at_eof()?
        {
            self.advance()?;
        }
        self.close(mark, ErrorTree)?;
        Ok(())
    }

    fn set_newlines(&mut self, significant: bool) -> Result<bool, CompilerError> {
        self.meter.work(1)?;
        Ok(std::mem::replace(
            &mut self.newlines_significant,
            significant,
        ))
    }

    fn restore_newlines(&mut self, saved: bool) -> Result<(), CompilerError> {
        self.meter.work(1)?;
        self.newlines_significant = saved;
        Ok(())
    }

    fn expr(&mut self, min_power: u8) -> Result<MarkClosed, CompilerError> {
        self.parse_rule(driver::Rule::Expression(min_power))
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
                T::HoleClose | T::HoleRejected if depth == 0 => break,
                T::HoleClose | T::HoleRejected => depth -= 1,
                _ => {}
            }
            self.advance()?;
        }
        let opening = (brace, self.meter.copy_text("{{")?);
        let closing = if self.at(T::HoleClose)? {
            Some((self.current_span()?, self.meter.copy_text("}}")?))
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
        if self.at(T::HoleClose)? || self.at(T::HoleRejected)? {
            let span = Span::new(brace.start, self.current_span()?.start);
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

    /// How many tokens the signed integer at `ahead` takes, or zero.
    ///
    /// A pattern has nothing to subtract from, so a `-` here is the number's
    /// sign. Reading it as anything else is why `match t { -5..=5 => .. }`
    /// used to be a syntax error in a language whose `Int` is signed.
    fn signed_int_width(&self, ahead: usize) -> Result<usize, CompilerError> {
        Ok(
            match (self.nth(ahead)?, self.nth(next_len(ahead, self.meter)?)?) {
                (T::Int, _) => 1,
                (T::Minus, T::Int) => 2,
                _ => 0,
            },
        )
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
        let position = self.position;
        let events = self.events.len();
        let diagnostics = self.diagnostics.len();
        let newlines_significant = self.newlines_significant;
        let depth = self.depth;
        let depth_refusals = self.depth_refusals;
        let reported_too_deep = self.reported_too_deep;

        self.type_arg_list()?;
        let valid = self.diagnostics.len() == diagnostics
            && self.depth_refusals == depth_refusals
            && self.at(T::LParen)?;

        self.position = position;
        self.meter.work((self.events.len() - events) as u64)?;
        self.events.truncate(events);
        self.discard_diagnostics(diagnostics)?;
        self.newlines_significant = newlines_significant;
        self.depth = depth;
        self.depth_refusals = depth_refusals;
        self.reported_too_deep = reported_too_deep;
        Ok(valid)
    }

    fn type_arg_list(&mut self) -> Result<MarkClosed, CompilerError> {
        self.parse_rule(driver::Rule::TypeArguments)
    }
}

pub(crate) fn parse_with_meter(
    source: &str,
    lexed: &Lexed,
    meter: &PhaseMeter<'_>,
) -> Result<Parsed, CompilerError> {
    meter.poll()?;
    meter.nodes(1)?;
    let mut significant = Vec::new();
    let mut significant_capacity = 0;
    for (index, token) in lexed.tokens.iter().enumerate() {
        meter.work(1)?;
        if !is_trivia(token.kind) && token.kind != TokenKind::Eof {
            let required = next_len(significant.len(), meter)?;
            meter.reserve_vec(&mut significant, &mut significant_capacity, required)?;
            meter.work(1)?;
            significant.push(index);
        }
    }
    let mut parser = Parser {
        meter,
        source,
        lexed,
        significant,
        position: 0,
        events: Vec::new(),
        event_capacity: 0,
        diagnostics: Vec::new(),
        diagnostic_capacity: 0,
        unparsed_holes: Vec::new(),
        hole_capacity: 0,
        newlines_significant: true,
        depth: 0,
        depth_refusals: 0,
        reported_too_deep: false,
    };
    parser.module()?;
    let tree = materialize_tree(lexed, &mut parser.events, meter)?;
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

/// Whether a line ending in this token continues onto the next
/// ([spec/01](../../../../docs/spec/01-lexical.md) rule 2: a binary operator,
/// `=`, `=>` or `,`).
///
/// Public because `wzi repl` has to ask the same question the parser does. A
/// session decides where an entry ends, and deciding it by any rule but this
/// one makes the REPL a second language.
pub fn continues_after(kind: TokenKind) -> bool {
    infix_power(kind).is_some()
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
        || (infix_power(kind).is_some() && !matches!(kind, T::DotDot | T::DotDotEq))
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
            | T::HoleRejected
            | T::StringClose
            | T::StringRejected
    )
}

fn is_operator_token(kind: TokenKind) -> bool {
    infix_power(kind).is_some()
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

fn infix_power(kind: TokenKind) -> Option<(u8, u8)> {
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
        T::LtLt => SHIFT_POWER,
        T::Plus | T::Minus => (17, 18),
        T::Star | T::Slash | T::Percent => (19, 20),
        _ => return None,
    })
}

fn is_comparison(kind: TokenKind) -> bool {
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

#[cfg(test)]
mod tests;
