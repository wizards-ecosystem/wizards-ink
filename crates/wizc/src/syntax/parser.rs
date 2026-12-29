mod controls;
mod driver;
mod expressions;
mod foreign;
mod functions;
mod items;
mod literals;
mod materialize;
mod patterns;
mod statements;
mod types;

use NodeKind::ErrorTree;
use TokenKind as T;

use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{next_len, retire_owned_text, text_eq};
use crate::compiler_control::{CompilerError, CompilerUsage};
use crate::diagnostics::{Applicability, Diagnostic};
use crate::syntax::kind::NodeKind;
use crate::syntax::lexer::Lexed;
use crate::syntax::token::TokenKind;
use crate::syntax::tree::{SyntaxTree, is_trivia};
use wizir::span::Span;

use materialize::materialize_tree;

/// Shared budget for nested constructs and left-associated expression chains.
const MAX_NESTING: u32 = 256;

const PREFIX_POWER: u8 = 21;
const POSTFIX_POWER: u8 = 23;
/// `<<`, and `>>` written as two flush `>` tokens.
const SHIFT_POWER: (u8, u8) = (15, 16);

const REFUSED_WORDS: [(&str, &str, &str); 6] = [
    (
        "do",
        "no-do-while",
        "Wizzy has no `do while` loop: use `loop` with an internal `break`",
    ),
    (
        "where",
        "no-where-clause",
        "Wizzy has no `where` clauses: write bounds inline as `T: Ord`; match guards use `if`",
    ),
    (
        "defer",
        "no-defer",
        "Wizzy has no `defer`: a resource binding is closed automatically when its scope exits",
    ),
    (
        "trait",
        "no-user-traits",
        "Wizzy has no `trait` declarations: declare an `interface`, and `conform` each type to it explicitly",
    ),
    (
        "impl",
        "no-user-traits",
        "Wizzy has no `impl` blocks: a `conform` block supplies an interface's functions, which stay ordinary functions",
    ),
    (
        "unsafe",
        "no-unsafe",
        "Wizzy has no `unsafe` escape hatch: foreign authority belongs behind a component boundary or a generated native binding (ADR-0128, ADR-0195)",
    ),
];

const DECIDED_WORDS: [(&str, &str); 9] = [
    (
        "query",
        "`query fn` is memoization the compiler guarantees, decided in ADR-0035",
    ),
    (
        "requires",
        "contracts and ghost code are the verification dial, ADR-0036",
    ),
    (
        "ensures",
        "contracts and ghost code are the verification dial, ADR-0036",
    ),
    (
        "spec",
        "contracts and ghost code are the verification dial, ADR-0036",
    ),
    ("fip", "`fip` is the inferred allocation badge, ADR-0032"),
    (
        "component",
        "a `component` is the isolated foreign boundary, declared as `component name from \"artifact.wasm\" { ... }` at the head of an item (ADR-0026, ADR-0128, ADR-0196)",
    ),
    (
        "shared",
        "`Shared<T>` is acyclic-by-type shared state in the expert shared-memory module, ADR-0032 and ADR-0135",
    ),
    (
        "actor",
        "actors are the ordinary shared-service model, ADR-0135",
    ),
    (
        "extern",
        "foreign code crosses one of two declared boundaries, a Wasm component or a generated native binding (ADR-0128, ADR-0195); a linked symbol is neither",
    ),
];

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Parsed {
    pub tree: SyntaxTree,
    pub diagnostics: Vec<Diagnostic>,
    /// The braces, in order, of holes read as code and found not to be an expression; the lexical
    /// complaints made inside them, and inside the holes the lexer nests in them, are retracted ([ADR-0047]).
    pub unparsed_holes: Vec<u32>,
    /// Where a `::` was read as a path's `.` or a binding's `:`, in order: the parse refuses it with the fix that
    /// position makes certain, and the lexer's uncertain refusal is retracted.
    pub reread_colons: Vec<u32>,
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

struct Delimited {
    mark: MarkOpened,
    saved_newlines: bool,
}

#[derive(Clone, Copy)]
struct MarkClosed {
    index: usize,
}

/// What a reading has recorded beyond the tree: a reading given up keeps none of its diagnostics or retractions.
#[derive(Clone, Copy)]
struct Records {
    diagnostics: usize,
    unparsed_holes: usize,
    reread_colons: usize,
}

/// Everything a speculative reading can change, so restoring it gives the parser back as it was.
#[derive(Clone, Copy)]
struct Checkpoint {
    records: Records,
    position: usize,
    events: usize,
    uncertain_colons: Option<usize>,
    newlines_significant: bool,
    depth: u32,
    deepest_type: u32,
    depth_refusals: u32,
    reported_too_deep: bool,
}

struct Parser<'source, 'meter, M> {
    meter: &'meter M,
    source: &'source str,
    lexed: &'source Lexed,
    significant: Vec<usize>,
    position: usize,
    events: Vec<Event>,
    event_capacity: u64,
    diagnostics: Vec<Diagnostic>,
    diagnostic_capacity: u64,
    unparsed_holes: Vec<u32>,
    hole_capacity: u64,
    reread_colons: Vec<u32>,
    colon_capacity: u64,
    uncertain_colons: Option<usize>,
    newlines_significant: bool,
    depth: u32,
    /// The deepest level the type being read has reached, so a `?` suffix nests above all it wraps, as `Option<...>` does.
    deepest_type: u32,
    /// Monotonic, so an enclosing construct sees a child's refusal even after a nested statement resets `reported_too_deep`.
    depth_refusals: u32,
    reported_too_deep: bool,
}

impl<'source, M: Budget> Parser<'source, '_, M> {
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

    fn push_event(&mut self, event: Event) -> Result<(), CompilerError> {
        self.meter.nodes(1)?;
        self.meter.work(1)?;
        let required = next_len(self.meter, self.events.len())?;
        self.meter
            .reserve_vec(&mut self.events, &mut self.event_capacity, required)?;
        self.events.push(event);
        Ok(())
    }

    #[expect(
        clippy::needless_pass_by_value,
        reason = "taking the mark is what stops it closing twice"
    )]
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

    /// Wraps a finished node; the wrapper links forward from its outermost wrapper, so no event moves.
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
        // A keyword where a name goes is the name the author meant: name the word and take it, so recovery keeps the construct.
        if kind == T::Ident && self.nth(0)? != T::Ident && self.nth(0)?.is_word() {
            let diagnostic = self.name_keyword_diagnostic()?;
            self.push_diagnostic(diagnostic)?;
            self.advance()?;
            return Ok(());
        }
        // Past the nesting bound every expectation is about recovery, and reporting it would amplify one breach.
        if self.reported_too_deep {
            return Ok(());
        }
        self.error_here("expected", format_args!("expected {}", token_name(kind)))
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
        if let Some(&index) = self.significant.get(self.position) {
            return Ok(self.lexed.tokens[index].span);
        }
        let end = u32::try_from(self.source.len()).map_err(|_| self.meter.overflow_error())?;
        Ok(Span::new(end, end))
    }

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

    /// Whether the current token starts flush against the previous raw token.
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

    fn error_here(
        &mut self,
        code: &'static str,
        message: std::fmt::Arguments<'_>,
    ) -> Result<(), CompilerError> {
        if self.at(T::Error)? {
            return Ok(());
        }
        let span = self.current_span()?;
        for previous in self.diagnostics.iter().rev() {
            self.meter.work(1)?;
            if previous.span != span {
                break;
            }
            if previous.code == code && previous.labels.is_empty() && previous.fixits.is_empty() {
                let rendered = self.meter.format_text(message)?;
                let repeated = text_eq(self.meter, &previous.message, &rendered)?;
                retire_owned_text(self.meter, rendered)?;
                if repeated {
                    return Ok(());
                }
            }
        }
        let diagnostic = self.meter.diagnostic(code, span, message)?;
        self.push_diagnostic(diagnostic)
    }

    fn advance_with_error(
        &mut self,
        code: &'static str,
        message: std::fmt::Arguments<'_>,
    ) -> Result<MarkClosed, CompilerError> {
        self.error_here(code, message)?;
        let mark = self.open()?;
        if self.at(T::StringOpen)? {
            self.pass_string()?;
        } else if !self.at_eof()? && !is_closer(self.nth(0)?) {
            self.advance()?;
        }
        self.close(mark, ErrorTree)
    }

    /// Passes a string whole, through its own close or rejection, so recovery never reads its insides as code.
    fn pass_string(&mut self) -> Result<(), CompilerError> {
        let mut open = 0u32;
        while !self.at_eof()? {
            match self.nth(0)? {
                T::StringOpen | T::HoleOpen => open += 1,
                T::StringClose | T::StringRejected | T::HoleClose | T::HoleRejected => {
                    open = open.saturating_sub(1);
                }
                _ => {}
            }
            self.advance()?;
            if open == 0 {
                break;
            }
        }
        Ok(())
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
                    "`{text}` is a keyword and cannot be used as a name: it declares interfaces \
                     and their conformances"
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
        for (word, code, message) in REFUSED_WORDS {
            if self.spelled(text, word)? {
                return self.meter.diagnostic(code, span, format_args!("{message}"));
            }
        }
        for (word, purpose) in DECIDED_WORDS {
            if self.spelled(text, word)? {
                return self.meter.diagnostic(
                    "reserved-word",
                    span,
                    format_args!("`{text}` is reserved: {purpose}"),
                );
            }
        }
        self.meter.diagnostic(
            "reserved-word",
            span,
            format_args!("`{text}` is reserved for a future version of Wizzy"),
        )
    }

    fn too_deep(&mut self) -> Result<(), CompilerError> {
        self.meter.work(1)?;
        let first = self.depth_refusals == 0;
        self.depth_refusals = self.depth_refusals.saturating_add(1);
        self.reported_too_deep = true;
        if !first {
            return Ok(());
        }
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

    /// Consumes one construct up to the caller's closer, stopping only where nothing opens: `List<Int>` and `f(x)` start with a name.
    fn skip_balanced(&mut self, angles: bool) -> Result<(), CompilerError> {
        let opens = |kind: TokenKind| {
            matches!(kind, T::LParen | T::LBracket | T::LBrace) || (angles && kind == T::Lt)
        };
        let closes = |kind: TokenKind| {
            matches!(kind, T::RParen | T::RBracket | T::RBrace) || (angles && kind == T::Gt)
        };
        let mut open = 0u32;
        let mut holes = 0u32;
        while !self.at_eof()? {
            let kind = self.nth(0)?;
            // Inside a hole nested in what is skipped, only its own close counts.
            if holes > 0 {
                if self.at_final_rejection()? {
                    return Ok(());
                }
                match kind {
                    T::HoleOpen => holes += 1,
                    T::HoleClose | T::HoleRejected => holes -= 1,
                    _ => {}
                }
                self.advance()?;
                continue;
            }
            if matches!(kind, T::HoleRejected | T::StringRejected) {
                return Ok(());
            }
            // The close of a hole this is read in belongs to that hole.
            match kind {
                T::HoleClose => return Ok(()),
                T::HoleOpen => holes += 1,
                _ => {}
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

    fn path_rest(&mut self) -> Result<(), CompilerError> {
        while self.at(T::Dot)? {
            if self.nth(1)? == T::Ident {
                self.path_colons()?;
            }
            self.advance()?;
            self.expect(T::Ident)?;
        }
        Ok(())
    }

    fn colons_at(&self, ahead: usize) -> Result<bool, CompilerError> {
        Ok(self.nth(ahead)? == T::Dot && self.spelled(self.text_at(ahead)?, "::")?)
    }

    /// `::` flush after a name means `.`, unless the name starts an argument or a list element, where it may be a label.
    fn path_colons(&mut self) -> Result<(), CompilerError> {
        let after_name = self
            .position
            .checked_sub(1)
            .and_then(|at| self.significant.get(at))
            .is_some_and(|&token| self.lexed.tokens[token].kind == T::Ident);
        if !self.colons_at(0)?
            || !after_name
            || !self.flush_left()?
            || !self.flush_right()?
            || self.uncertain_colons == Some(self.position)
        {
            return Ok(());
        }
        self.refuse_colons(
            format_args!("Wizzy paths are written with `.`: `std.io`, not `std::io`"),
            format_args!("write `.`"),
            ".",
        )
    }

    /// `name::Type` where a binding names its type: the name is the whole pattern. A capitalized name starts a
    /// variant's path instead.
    fn annotated_name(&mut self) -> Result<bool, CompilerError> {
        if !self.at(T::Ident)?
            || !self.colons_at(1)?
            || self
                .current_text()?
                .starts_with(|character: char| character.is_ascii_uppercase())
        {
            return Ok(false);
        }
        let mark = self.open()?;
        self.advance()?;
        self.close(mark, NodeKind::PathPat)?;
        Ok(true)
    }

    /// The `:` before a binding's type, which `::` here can only mean.
    fn annotation_colon(&mut self) -> Result<bool, CompilerError> {
        if self.eat(T::Colon)? {
            return Ok(true);
        }
        if !self.colons_at(0)? {
            return Ok(false);
        }
        self.refuse_colons(
            format_args!("a binding's type follows one `:`, as in `count: Int`"),
            format_args!("write `:`"),
            ":",
        )?;
        self.advance()?;
        Ok(true)
    }

    fn note_uncertain_colons(&mut self) -> Result<(), CompilerError> {
        if self.at(T::Ident)? && self.colons_at(1)? {
            self.uncertain_colons = Some(self.position + 1);
        }
        Ok(())
    }

    fn expect_annotation_colon(&mut self) -> Result<(), CompilerError> {
        if self.annotation_colon()? {
            Ok(())
        } else {
            self.expect(T::Colon)
        }
    }

    fn refuse_colons(
        &mut self,
        message: std::fmt::Arguments<'_>,
        fix: std::fmt::Arguments<'_>,
        replacement: &str,
    ) -> Result<(), CompilerError> {
        let span = self.current_span()?;
        let mut diagnostic = self.meter.diagnostic("no-path-colons", span, message)?;
        let replacement = self.meter.copy_text(replacement)?;
        self.meter.fixit(
            &mut diagnostic,
            &mut 0,
            fix,
            [(span, replacement)],
            Applicability::MachineApplicable,
        )?;
        self.push_diagnostic(diagnostic)?;
        let required = next_len(self.meter, self.reread_colons.len())?;
        self.meter
            .reserve_vec(&mut self.reread_colons, &mut self.colon_capacity, required)?;
        self.reread_colons.push(span.start);
        Ok(())
    }

    fn skip_separators(&mut self) -> Result<(), CompilerError> {
        while self.at(T::Newline)? || self.at(T::Comma)? {
            self.advance()?;
        }
        Ok(())
    }

    /// A rejection the lexer made at the end of the source closes every owner still open, so a skip stops there.
    fn at_final_rejection(&self) -> Result<bool, CompilerError> {
        Ok(self.at_rejected()? && self.current_span()?.start as usize >= self.source.len())
    }

    fn at_rejected(&self) -> Result<bool, CompilerError> {
        Ok(matches!(self.nth(0)?, T::HoleRejected | T::StringRejected))
    }

    // A `HoleClose` reached here closes the hole the block is read in, which no statement crosses.
    fn at_block_end(&self) -> Result<bool, CompilerError> {
        Ok(matches!(
            self.nth(0)?,
            T::RBrace | T::HoleClose | T::HoleRejected | T::StringRejected
        ) || self.at_eof()?)
    }

    fn at_statement_end(&self) -> Result<bool, CompilerError> {
        Ok(matches!(
            self.nth(0)?,
            T::Newline | T::HoleClose | T::HoleRejected | T::StringRejected
        ) || self.at(T::RBrace)?
            || self.at_eof()?)
    }

    fn spelled(&self, text: &str, word: &str) -> Result<bool, CompilerError> {
        self.meter.work(1)?;
        if text.len() != word.len() {
            return Ok(false);
        }
        for index in 0..text.len() {
            self.meter.work(1)?;
            if text.as_bytes()[index] != word.as_bytes()[index] {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn push_diagnostic(&mut self, diagnostic: Diagnostic) -> Result<(), CompilerError> {
        self.meter.work(1)?;
        let required = next_len(self.meter, self.diagnostics.len())?;
        self.meter.reserve_vec(
            &mut self.diagnostics,
            &mut self.diagnostic_capacity,
            required,
        )?;
        self.diagnostics.push(diagnostic);
        Ok(())
    }

    fn records(&self) -> Records {
        Records {
            diagnostics: self.diagnostics.len(),
            unparsed_holes: self.unparsed_holes.len(),
            reread_colons: self.reread_colons.len(),
        }
    }

    fn forget(&mut self, records: Records) -> Result<(), CompilerError> {
        let Records {
            diagnostics,
            unparsed_holes,
            reread_colons,
        } = records;
        self.meter
            .work((self.diagnostics.len() - diagnostics) as u64)?;
        for diagnostic in &self.diagnostics[diagnostics..] {
            self.meter.work(diagnostic.fixits.len() as u64)?;
            for fixit in &diagnostic.fixits {
                self.meter.work(fixit.edits.len() as u64)?;
            }
        }
        self.diagnostics.truncate(diagnostics);
        self.meter
            .work((self.unparsed_holes.len() - unparsed_holes) as u64)?;
        self.unparsed_holes.truncate(unparsed_holes);
        self.meter
            .work((self.reread_colons.len() - reread_colons) as u64)?;
        self.reread_colons.truncate(reread_colons);
        Ok(())
    }

    // Destructured whole, so a field added to the parser cannot compile until it is placed here.
    fn checkpoint(&self) -> Checkpoint {
        let Self {
            meter: _,
            source: _,
            lexed: _,
            significant: _,
            position,
            events,
            event_capacity: _,
            diagnostics: _,
            diagnostic_capacity: _,
            unparsed_holes: _,
            hole_capacity: _,
            reread_colons: _,
            colon_capacity: _,
            uncertain_colons,
            newlines_significant,
            depth,
            deepest_type,
            depth_refusals,
            reported_too_deep,
        } = self;
        Checkpoint {
            records: self.records(),
            position: *position,
            events: events.len(),
            uncertain_colons: *uncertain_colons,
            newlines_significant: *newlines_significant,
            depth: *depth,
            deepest_type: *deepest_type,
            depth_refusals: *depth_refusals,
            reported_too_deep: *reported_too_deep,
        }
    }

    fn restore(&mut self, checkpoint: Checkpoint) -> Result<(), CompilerError> {
        let Checkpoint {
            records,
            position,
            events,
            uncertain_colons,
            newlines_significant,
            depth,
            deepest_type,
            depth_refusals,
            reported_too_deep,
        } = checkpoint;
        self.meter.work((self.events.len() - events) as u64)?;
        self.events.truncate(events);
        self.forget(records)?;
        self.position = position;
        self.uncertain_colons = uncertain_colons;
        self.newlines_significant = newlines_significant;
        self.depth = depth;
        self.deepest_type = deepest_type;
        self.depth_refusals = depth_refusals;
        self.reported_too_deep = reported_too_deep;
        Ok(())
    }

    fn charge_kept_diagnostics(&self, keep: usize) -> Result<(), CompilerError> {
        let kept = self.diagnostics.len() - keep;
        if kept == 0 || self.meter.speculating() {
            return Ok(());
        }
        self.meter.charge(CompilerUsage {
            diagnostics: u64::try_from(kept).map_err(|_| self.meter.overflow_error())?,
            ..CompilerUsage::default()
        })
    }
}

/// A piece of a signature that the language tables write as text.
#[derive(Clone, Copy)]
pub(crate) enum Fragment {
    Generic,
    Parameter,
    Type,
}

impl<M: Budget> Parser<'_, '_, M> {
    /// The fragment under a `Module` root, read by the rule a function reads it with; anything after it is refused.
    fn fragment(&mut self, fragment: Fragment) -> Result<(), CompilerError> {
        let mark = self.open()?;
        match fragment {
            Fragment::Generic => self.generic_param()?,
            Fragment::Parameter => {
                let parameter = self.open()?;
                self.passing()?;
                self.type_ref()?;
                self.close(parameter, NodeKind::Param)?;
            }
            Fragment::Type => {
                self.type_ref()?;
            }
        }
        if !self.at_eof()? {
            self.error_here("expected", format_args!("expected the end of the text"))?;
            let rest = self.open()?;
            while !self.at_eof()? {
                self.advance()?;
            }
            self.close(rest, ErrorTree)?;
        }
        self.close(mark, NodeKind::Module)?;
        Ok(())
    }
}

pub(crate) fn parse_with<M: Budget>(
    source: &str,
    lexed: &Lexed,
    meter: &M,
) -> Result<Parsed, CompilerError> {
    parse_rooted(source, lexed, meter, |parser| parser.module())
}

pub(crate) fn parse_fragment<M: Budget>(
    source: &str,
    lexed: &Lexed,
    meter: &M,
    fragment: Fragment,
) -> Result<Parsed, CompilerError> {
    parse_rooted(source, lexed, meter, |parser| parser.fragment(fragment))
}

fn parse_rooted<'source, M: Budget>(
    source: &'source str,
    lexed: &'source Lexed,
    meter: &M,
    root: impl FnOnce(&mut Parser<'source, '_, M>) -> Result<(), CompilerError>,
) -> Result<Parsed, CompilerError> {
    meter.poll()?;
    meter.nodes(1)?;
    let mut significant = Vec::new();
    let mut significant_capacity = 0;
    for (index, token) in lexed.tokens.iter().enumerate() {
        meter.work(1)?;
        if !is_trivia(token.kind) && token.kind != TokenKind::Eof {
            let required = next_len(meter, significant.len())?;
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
        reread_colons: Vec::new(),
        colon_capacity: 0,
        uncertain_colons: None,
        newlines_significant: true,
        depth: 0,
        deepest_type: 0,
        depth_refusals: 0,
        reported_too_deep: false,
    };
    root(&mut parser)?;
    let tree = materialize_tree(lexed, &mut parser.events, meter)?;
    #[cfg(debug_assertions)]
    assert!(
        super::invariants::tree(source, lexed, &tree, meter)?,
        "lossless syntax-tree invariant"
    );
    meter.nodes(1)?;
    let mut unparsed_holes = parser.unparsed_holes;
    let holes = u64::try_from(unparsed_holes.len()).map_err(|_| meter.overflow_error())?;
    meter.sort(
        holes,
        holes.checked_mul(4).ok_or_else(|| meter.overflow_error())?,
    )?;
    unparsed_holes.sort_unstable();
    let mut reread_colons = parser.reread_colons;
    let colons = u64::try_from(reread_colons.len()).map_err(|_| meter.overflow_error())?;
    meter.sort(
        colons,
        colons
            .checked_mul(4)
            .ok_or_else(|| meter.overflow_error())?,
    )?;
    reread_colons.sort_unstable();
    meter.poll()?;
    let parsed = Parsed {
        tree,
        diagnostics: parser.diagnostics,
        unparsed_holes,
        reread_colons,
    };
    charge_kept_hole_diagnostics(lexed, &parsed, meter)?;
    Ok(parsed)
}

/// The lexer made its diagnostics inside holes as a speculation: those in a hole this parse keeps are charged now.
fn charge_kept_hole_diagnostics<M: Budget>(
    lexed: &Lexed,
    parsed: &Parsed,
    meter: &M,
) -> Result<(), CompilerError> {
    if meter.speculating() {
        return Ok(());
    }
    let kept = super::diagnostics::kept_in_holes(meter, lexed, parsed)?;
    if kept == 0 {
        return Ok(());
    }
    meter.charge(CompilerUsage {
        diagnostics: u64::try_from(kept).map_err(|_| meter.overflow_error())?,
        ..CompilerUsage::default()
    })
}

/// Whether a line ending in this token continues onto the next ([spec/01](../../../../docs/spec/01-lexical.md) rule 2); `wzi repl` asks the same question.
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

/// Whether a line starting with this token continues the one before it ([spec/01](../../../../docs/spec/01-lexical.md) rule 3); `..` can begin a rest pattern, and `flush_right` tells negation from subtraction.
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

fn infix_power(kind: TokenKind) -> Option<(u8, u8)> {
    Some(match kind {
        // Loosest, with its right side parsed at 0: range bounds are whole expressions.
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
