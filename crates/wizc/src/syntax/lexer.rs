#[cfg(test)]
mod metering_tests;

use crate::compiler_control::CompilerError;
use crate::db::phase::{PhaseMeter, scan};
use crate::diagnostics::{Applicability, Diagnostic};
use crate::span::Span;
use crate::syntax::token::{Token, TokenKind, keyword};

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Lexed {
    pub tokens: Vec<Token>,
    pub diagnostics: Vec<Diagnostic>,
}

// String literals nest through interpolation holes (spec 08): `"a{f("b")}c"`.
// Each frame is one nesting level; Hole tracks bracket depth so `}` at depth 0
// closes the hole and `:` at depth 0 starts a format spec.
enum Frame {
    /// `from_escape` marks a string opened by a `\"` inside a hole: a
    /// mistake already reported. Only such a string reads its own `\"` as the
    /// close, which is the best reading of a program that is certainly wrong
    /// and changes nothing about one that is not.
    Str {
        from_escape: bool,
        multiline: bool,
        /// `raw"..."`: no escapes, no holes, no brace doubling.
        raw: bool,
        opener_valid: bool,
        content_start: u32,
        line_starts: Vec<u32>,
        line_capacity: u64,
    },
    Hole {
        nesting: u32,
    },
}

/// Where a hidden character sat, which decides what the fix-it can offer.
#[derive(Clone, Copy)]
enum Hides {
    /// A plain string, where an escape spells the same character visibly.
    Text,
    /// A raw string, which has no escapes to offer.
    RawText,
    Comment,
    Code,
}

/// What a hidden character is and what it does to the text around it.
///
/// The bidirectional set is the nine controls of CVE-2021-42574. The zero-width
/// joiner and non-joiner are deliberately absent: an emoji sequence and a
/// Persian word are written with them.
fn hidden(c: char) -> Option<(&'static str, &'static str)> {
    const NOTHING: &str = "renders as nothing";
    match c {
        '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' => Some((
            "a bidirectional control character",
            "reorders the text around it",
        )),
        '\u{00AD}' => Some(("a soft hyphen", NOTHING)),
        '\u{200B}' => Some(("a zero-width space", NOTHING)),
        '\u{2060}' => Some(("a word joiner", NOTHING)),
        '\u{FEFF}' => Some(("a byte-order mark away from the start of the file", NOTHING)),
        '\u{2061}'..='\u{2064}' => Some(("an invisible operator", NOTHING)),
        // ADR-0138: viewers break the line here; the lexer never saw a newline.
        '\u{2028}' => Some(("a line separator", "renders as a line break")),
        '\u{2029}' => Some(("a paragraph separator", "renders as a line break")),
        '\u{115F}' | '\u{1160}' | '\u{3164}' | '\u{FFA0}' => Some(("a Hangul filler", NOTHING)),
        _ => None,
    }
}

pub(crate) fn lex_with_meter(source: &str, meter: &PhaseMeter<'_>) -> Result<Lexed, CompilerError> {
    meter.poll()?;
    u32::try_from(source.len()).map_err(|_| meter.overflow_error())?;
    let lexed = Lexer {
        source,
        meter,
        token_capacity: 0,
        diagnostic_capacity: 0,
        stack_capacity: 0,
        pos: 0,
        tokens: Vec::new(),
        diagnostics: Vec::new(),
        stack: Vec::new(),
    }
    .run()?;
    #[cfg(debug_assertions)]
    assert!(
        super::invariants::lexed(source, &lexed, meter)?,
        "lossless lexer invariant"
    );
    Ok(lexed)
}

struct Lexer<'s, 'm, 'db> {
    meter: &'m PhaseMeter<'db>,
    token_capacity: u64,
    diagnostic_capacity: u64,
    stack_capacity: u64,
    source: &'s str,
    pos: u32,
    tokens: Vec<Token>,
    diagnostics: Vec<Diagnostic>,
    stack: Vec<Frame>,
}

impl<'s> Lexer<'s, '_, '_> {
    fn run(mut self) -> Result<Lexed, CompilerError> {
        if scan::starts_with(self.meter, self.rest(), "\u{FEFF}")? {
            self.bump()?;
            self.emit(TokenKind::Whitespace, 0)?;
        }
        loop {
            self.meter.work(1)?;
            match self.stack.last() {
                Some(Frame::Str { .. }) => {
                    if self.at_eof() {
                        self.error_here(
                            "unterminated-string",
                            format_args!("{}", "string literal is never closed"),
                        )?;
                        self.reject_string_owners(true)?;
                        continue;
                    }
                    self.string_piece()?;
                }
                _ => {
                    if self.at_eof() {
                        if !self.stack.is_empty() {
                            self.reject_string_owners(true)?;
                        }
                        break;
                    }
                    self.normal_token()?;
                }
            }
        }
        self.emit_at(TokenKind::Eof, self.pos)?;
        self.meter.nodes(1)?;
        Ok(Lexed {
            tokens: self.tokens,
            diagnostics: self.diagnostics,
        })
    }

    fn rest(&self) -> &'s str {
        &self.source[self.pos as usize..]
    }

    fn at_eof(&self) -> bool {
        self.pos as usize >= self.source.len()
    }

    fn peek(&self) -> Result<Option<char>, CompilerError> {
        scan::nth(self.meter, self.rest(), 0)
    }

    fn peek2(&self) -> Result<Option<char>, CompilerError> {
        scan::nth(self.meter, self.rest(), 1)
    }

    fn peek3(&self) -> Result<Option<char>, CompilerError> {
        scan::nth(self.meter, self.rest(), 2)
    }

    fn line_ending_len(&self) -> Result<Option<u32>, CompilerError> {
        if scan::starts_with(self.meter, self.rest(), "\r\n")? {
            Ok(Some(2))
        } else if matches!(self.peek()?, Some('\r' | '\n')) {
            Ok(Some(1))
        } else {
            Ok(None)
        }
    }

    fn bump(&mut self) -> Result<Option<char>, CompilerError> {
        let Some(c) = self.peek()? else {
            return Ok(None);
        };
        self.meter.work(1)?;
        self.pos += c.len_utf8() as u32;
        Ok(Some(c))
    }

    fn emit(&mut self, kind: TokenKind, start: u32) -> Result<(), CompilerError> {
        self.meter.work(1)?;
        self.meter.nodes(1)?;
        let required = self
            .tokens
            .len()
            .checked_add(1)
            .ok_or_else(|| self.meter.overflow_error())?;
        self.meter
            .reserve_vec(&mut self.tokens, &mut self.token_capacity, required)?;
        self.tokens.push(Token {
            kind,
            span: Span::new(start, self.pos),
        });
        Ok(())
    }

    fn emit_at(&mut self, kind: TokenKind, at: u32) -> Result<(), CompilerError> {
        self.emit(kind, at)
    }

    fn reserve_frame(&mut self) -> Result<(), CompilerError> {
        self.meter.nodes(1)?;
        let required = self
            .stack
            .len()
            .checked_add(1)
            .ok_or_else(|| self.meter.overflow_error())?;
        self.meter
            .reserve_vec(&mut self.stack, &mut self.stack_capacity, required)
    }

    fn push_diagnostic(&mut self, diagnostic: Diagnostic) -> Result<(), CompilerError> {
        let required = self
            .diagnostics
            .len()
            .checked_add(1)
            .ok_or_else(|| self.meter.overflow_error())?;
        self.meter.reserve_vec(
            &mut self.diagnostics,
            &mut self.diagnostic_capacity,
            required,
        )?;
        self.diagnostics.push(diagnostic);
        Ok(())
    }

    fn error_span(
        &mut self,
        code: &'static str,
        span: Span,
        message: std::fmt::Arguments<'_>,
    ) -> Result<(), CompilerError> {
        let diagnostic = self.meter.diagnostic(code, span, message)?;
        self.push_diagnostic(diagnostic)
    }

    fn error_here(
        &mut self,
        code: &'static str,
        message: std::fmt::Arguments<'_>,
    ) -> Result<(), CompilerError> {
        self.error_span(code, Span::new(self.pos, self.pos), message)
    }

    fn normal_token(&mut self) -> Result<(), CompilerError> {
        let start = self.pos;
        let c = self.bump()?.expect("normal_token called at eof");

        match c {
            // A line ends at LF, at CRLF, or at a lone CR. Statements are
            // newline-terminated, so which byte sequences end a line decides
            // what the program *is*, and a lone CR read as whitespace turned a
            // whole file into one line, which reported a baffling error about
            // the first statement and nothing about the rest.
            '\r' => {
                if self.peek()? == Some('\n') {
                    self.bump()?;
                }
                self.emit(TokenKind::Newline, start)?;
            }
            '\n' => self.emit(TokenKind::Newline, start)?,
            ' ' | '\t' => {
                while matches!(self.peek()?, Some(' ' | '\t')) {
                    self.bump()?;
                }
                self.emit(TokenKind::Whitespace, start)?;
            }
            '/' if self.peek()? == Some('/') => self.comment(start)?,
            '/' if self.peek()? == Some('*') => self.block_comment(start)?,
            '"' => self.open_string(start, false, false)?,
            'a'..='z' | 'A'..='Z' | '_' => self.ident(start)?,
            '0'..='9' => self.number(start)?,
            '{' => {
                if let Some(Frame::Hole { nesting }) = self.stack.last_mut() {
                    *nesting += 1;
                }
                self.emit(TokenKind::LBrace, start)?;
            }
            '}' => match self.stack.last_mut() {
                Some(Frame::Hole { nesting }) if *nesting == 0 => {
                    self.stack.pop();
                    self.emit(TokenKind::HoleClose, start)?;
                }
                Some(Frame::Hole { nesting }) => {
                    *nesting -= 1;
                    self.emit(TokenKind::RBrace, start)?;
                }
                _ => self.emit(TokenKind::RBrace, start)?,
            },
            '(' | '[' => {
                if let Some(Frame::Hole { nesting }) = self.stack.last_mut() {
                    *nesting += 1;
                }
                self.emit(
                    if c == '(' {
                        TokenKind::LParen
                    } else {
                        TokenKind::LBracket
                    },
                    start,
                )?;
            }
            ')' | ']' => {
                if let Some(Frame::Hole { nesting }) = self.stack.last_mut() {
                    *nesting = nesting.saturating_sub(1);
                }
                self.emit(
                    if c == ')' {
                        TokenKind::RParen
                    } else {
                        TokenKind::RBracket
                    },
                    start,
                )?;
            }
            ':' => {
                if matches!(self.stack.last(), Some(Frame::Hole { nesting: 0 })) {
                    self.format_spec(start)?;
                } else if self.peek()? == Some(':') {
                    self.bump()?;
                    // Held shut rather than merely unused: a reserved token
                    // earns its reservation by giving a good error, which is
                    // how a shut spelling teaches its replacement. It used to
                    // reach the parser and come back as "expected a newline
                    // to end the statement", which names neither the token
                    // nor the fix.
                    let span = Span::new(start, self.pos);
                    let mut diagnostic = self.meter.diagnostic(
                        "no-path-colons",
                        span,
                        format_args!("Wizzy paths are written with `.`: `std.io`, not `std::io`"),
                    )?;
                    let mut fixit_capacity = 0;
                    let replacement = self.meter.copy_text(".")?;
                    self.meter.fixit(
                        &mut diagnostic,
                        &mut fixit_capacity,
                        format_args!("write `.`"),
                        [(span, replacement)],
                        Applicability::MachineApplicable,
                    )?;
                    self.push_diagnostic(diagnostic)?;
                    self.emit(TokenKind::Error, start)?;
                } else {
                    self.emit(TokenKind::Colon, start)?;
                }
            }
            '+' => match self.peek()? {
                Some('+') => {
                    self.bump()?;
                    let span = Span::new(start, self.pos);
                    let mut diagnostic = self.meter.diagnostic(
                        "no-increment",
                        span,
                        format_args!("Wizzy has no ++ operator"),
                    )?;
                    let mut fixit_capacity = 0;
                    let replacement = self.meter.copy_text(" += 1")?;
                    self.meter.fixit(
                        &mut diagnostic,
                        &mut fixit_capacity,
                        format_args!("write `+= 1`"),
                        [(span, replacement)],
                        Applicability::MaybeIncorrect,
                    )?;
                    self.push_diagnostic(diagnostic)?;
                    self.emit(TokenKind::Error, start)?;
                }
                Some('=') => {
                    self.bump()?;
                    self.emit(TokenKind::PlusEq, start)?;
                }
                _ => self.emit(TokenKind::Plus, start)?,
            },
            '-' => match self.peek()? {
                Some('-') => {
                    self.bump()?;
                    let span = Span::new(start, self.pos);
                    let mut diagnostic = self.meter.diagnostic(
                        "no-decrement",
                        span,
                        format_args!("Wizzy has no -- operator"),
                    )?;
                    let mut fixit_capacity = 0;
                    let replacement = self.meter.copy_text(" -= 1")?;
                    self.meter.fixit(
                        &mut diagnostic,
                        &mut fixit_capacity,
                        format_args!("write `-= 1`"),
                        [(span, replacement)],
                        Applicability::MaybeIncorrect,
                    )?;
                    self.push_diagnostic(diagnostic)?;
                    self.emit(TokenKind::Error, start)?;
                }
                Some('=') => {
                    self.bump()?;
                    self.emit(TokenKind::MinusEq, start)?;
                }
                Some('>') => {
                    self.bump()?;
                    self.emit(TokenKind::Arrow, start)?;
                }
                _ => self.emit(TokenKind::Minus, start)?,
            },
            '*' if self.peek()? == Some('/') => {
                self.bump()?;
                self.error_span(
                    "no-block-comments",
                    Span::new(start, self.pos),
                    format_args!(
                        "{}",
                        "Wizzy has no block comments: remove this `*/`; comments use `//`"
                    ),
                )?;
                self.emit(TokenKind::Error, start)?;
            }
            '*' => self.maybe_eq(start, TokenKind::Star, TokenKind::StarEq)?,
            '/' => self.maybe_eq(start, TokenKind::Slash, TokenKind::SlashEq)?,
            '%' => self.maybe_eq(start, TokenKind::Percent, TokenKind::PercentEq)?,
            '=' => match self.peek()? {
                Some('=') => {
                    self.bump()?;
                    self.emit(TokenKind::EqEq, start)?;
                }
                Some('>') => {
                    self.bump()?;
                    self.emit(TokenKind::FatArrow, start)?;
                }
                _ => self.emit(TokenKind::Eq, start)?,
            },
            '!' => self.maybe_eq(start, TokenKind::Bang, TokenKind::BangEq)?,
            '<' if self.peek()? == Some('<') => {
                self.bump()?;
                self.emit(TokenKind::LtLt, start)?;
            }
            '<' => self.maybe_eq(start, TokenKind::Lt, TokenKind::LtEq)?,
            '>' => self.maybe_eq(start, TokenKind::Gt, TokenKind::GtEq)?,
            '&' => {
                if self.peek()? == Some('&') {
                    self.bump()?;
                    self.emit(TokenKind::AmpAmp, start)?;
                } else {
                    self.emit(TokenKind::Amp, start)?;
                }
            }
            '|' => {
                if self.peek()? == Some('|') {
                    self.bump()?;
                    self.emit(TokenKind::PipePipe, start)?;
                } else {
                    self.emit(TokenKind::Pipe, start)?;
                }
            }
            '?' => match self.peek()? {
                // `???` is a typed hole, and it has to win over `??` here or
                // the third `?` would be a bare one.
                Some('?') if self.peek2()? == Some('?') => {
                    self.bump()?;
                    self.bump()?;
                    self.emit(TokenKind::Hole, start)?;
                }
                Some('?') => {
                    self.bump()?;
                    self.emit(TokenKind::QuestionQuestion, start)?;
                }
                Some('.') => {
                    self.bump()?;
                    self.emit(TokenKind::QuestionDot, start)?;
                }
                _ => self.emit(TokenKind::Question, start)?,
            },
            '.' => {
                if self.peek()? == Some('.') {
                    self.bump()?;
                    if self.peek()? == Some('=') {
                        self.bump()?;
                        self.emit(TokenKind::DotDotEq, start)?;
                    } else {
                        self.emit(TokenKind::DotDot, start)?;
                    }
                } else {
                    self.emit(TokenKind::Dot, start)?;
                }
            }
            ',' => self.emit(TokenKind::Comma, start)?,
            ';' => {
                let span = Span::new(start, self.pos);
                let mut diagnostic = self.meter.diagnostic(
                    "no-semicolons",
                    span,
                    format_args!("Wizzy has no semicolons"),
                )?;
                let mut fixit_capacity = 0;
                let replacement = String::new();
                self.meter.fixit(
                    &mut diagnostic,
                    &mut fixit_capacity,
                    format_args!("remove it: statements end at newlines"),
                    [(span, replacement)],
                    Applicability::MachineApplicable,
                )?;
                self.push_diagnostic(diagnostic)?;
                self.emit(TokenKind::Error, start)?;
            }
            // Inside a hole you are writing code, not string text, so a quote
            // needs no escape, but every interpolation that came before this
            // one made escaping it a habit. Skipping the `\` rather than
            // marking it lets the string it guards lex normally: the same
            // mistake used to draw six errors, five of them about the wreckage
            // of the first.
            '\\' if self.peek()? == Some('"')
                && matches!(self.stack.last(), Some(Frame::Hole { .. })) =>
            {
                self.escaped_quote(start)?;
                self.bump()?;
                self.emit(TokenKind::StringOpen, start)?;
                self.reserve_frame()?;
                self.stack.push(Frame::Str {
                    from_escape: true,
                    multiline: false,
                    raw: false,
                    opener_valid: true,
                    content_start: self.pos,
                    line_starts: Vec::new(),
                    line_capacity: 0,
                });
            }
            '^' => self.emit(TokenKind::Caret, start)?,
            '~' => self.emit(TokenKind::Tilde, start)?,
            '\'' if self.quoted_label(start)? => {}
            '@' | '#' if self.attribute(start, c)? => {}
            '@' | '#' | '$' | '\'' | '`' | '\\' => {
                let message = match c {
                    '@' => {
                        "Wizzy has no attributes: diagnostics are answered in code, not suppressed with `@`"
                    }
                    '#' => "comments start with `//`; `#` has no syntax in Wizzy",
                    '$' => "string interpolation is `{expression}`, without `$`",
                    '\'' => "Wizzy has no Char literals: use a one-character String like `\"x\"`",
                    '`' => {
                        "backticks quote neither strings nor identifiers: use `raw\"...\"` for a raw String or a canonical name"
                    }
                    '\\' => {
                        "a backslash never continues a line; it is an escape only inside a String"
                    }
                    _ => unreachable!(),
                };
                self.error_span(
                    "closed-punctuation",
                    Span::new(start, self.pos),
                    format_args!("{}", message),
                )?;
                self.emit(TokenKind::Error, start)?;
            }
            _ if hidden(c).is_some() => {
                self.hidden_character(start, c, Hides::Code)?;
                self.emit(TokenKind::Error, start)?;
            }
            _ => {
                self.meter.work(1)?;
                if c.is_control() {
                    self.error_span(
                        "invalid-character",
                        Span::new(start, self.pos),
                        format_args!(
                            "the control character U+{:04X} is not part of Wizzy's syntax",
                            c as u32
                        ),
                    )?;
                } else {
                    self.error_span(
                        "invalid-character",
                        Span::new(start, self.pos),
                        format_args!("`{c}` is not part of Wizzy's syntax"),
                    )?;
                }
                self.emit(TokenKind::Error, start)?;
            }
        }
        Ok(())
    }

    /// Refused wherever it sits ([ADR-0124]); the fix depends on where.
    fn hidden_character(&mut self, start: u32, c: char, hides: Hides) -> Result<(), CompilerError> {
        let (what, does) = hidden(c).expect("only called on a hidden character");
        let span = Span::new(start, self.pos);
        self.meter.work(1)?;
        let escape = self
            .meter
            .format_text(format_args!("\\u{{{:X}}}", c as u32))?;
        self.meter.work(1)?;
        let mut diagnostic = self.meter.diagnostic(
            "hidden-character",
            span,
            format_args!(
                "U+{:04X} is {what}, which {does}: the source reads differently from how it lexes",
                c as u32
            ),
        )?;
        let mut fixit_capacity = 0;
        match hides {
            Hides::Text => {
                self.meter.work(1)?;
                self.meter.fixit(
                    &mut diagnostic,
                    &mut fixit_capacity,
                    format_args!("write it as `\\u{{{:X}}}`", c as u32),
                    [(span, escape)],
                    Applicability::MachineApplicable,
                )?;
            }
            Hides::RawText => self.meter.fixit(
                &mut diagnostic,
                &mut fixit_capacity,
                format_args!("a raw string has no escapes: write `{escape}` in a plain string"),
                [],
                Applicability::MaybeIncorrect,
            )?,
            Hides::Comment => self.meter.fixit(
                &mut diagnostic,
                &mut fixit_capacity,
                format_args!("remove it, or name it in words"),
                [(span, String::new())],
                Applicability::MaybeIncorrect,
            )?,
            Hides::Code => {}
        }
        self.push_diagnostic(diagnostic)
    }

    /// `/* ... */`, which Wizzy does not have.
    ///
    /// Every language a newcomer arrives from has it, so it needs an answer
    /// rather than the pair of arithmetic operators `/*` otherwise lexes as.
    /// The text is taken as a comment: it is trivia, so nothing downstream
    /// sees it and one mistake stays one diagnostic.
    fn block_comment(&mut self, start: u32) -> Result<(), CompilerError> {
        self.bump()?;
        let closed = loop {
            self.meter.work(1)?;
            match self.bump()? {
                None => break false,
                Some('*') if self.peek()? == Some('/') => {
                    self.bump()?;
                    break true;
                }
                Some(_) => {}
            }
        };
        let span = Span::new(start, self.pos);
        let message = if closed {
            "Wizzy has no block comments: a comment is `//` to the end of the line"
        } else {
            "Wizzy has no block comments, and this one has no `*/`: everything after it is inside it"
        };
        let mut diagnostic =
            self.meter
                .diagnostic("no-block-comments", span, format_args!("{message}"))?;
        let text = span.text(self.source);
        if closed && scan::line_end(self.meter, text, 0)? == text.len() {
            let inner = scan::trim(self.meter, &text[2..text.len() - 2])?;
            let replacement = self.meter.format_text(format_args!("// {inner}"))?;
            let mut fixit_capacity = 0;
            self.meter.fixit(
                &mut diagnostic,
                &mut fixit_capacity,
                format_args!("write `//`"),
                [(span, replacement)],
                Applicability::MachineApplicable,
            )?;
        }
        self.push_diagnostic(diagnostic)?;
        self.emit(TokenKind::Comment, start)
    }

    /// `'outer` where a quote would otherwise open a Char literal.
    fn quoted_label(&mut self, start: u32) -> Result<bool, CompilerError> {
        let bytes = self.source.as_bytes();
        let from = self.pos as usize;
        if !bytes
            .get(from)
            .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
        {
            return Ok(false);
        }
        let mut end = from;
        while bytes
            .get(end)
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            self.meter.work(1)?;
            end += 1;
        }
        if bytes.get(end) == Some(&b'\'') {
            return Ok(false);
        }
        self.loop_label(start, end, true)
    }

    /// A loop label, quoted (`'outer: loop`, `break 'outer`) or bare
    /// (`outer: loop`, `continue outer`), whose name ends at `name_end`.
    ///
    /// Taken as trivia, like a block comment, so the loop or the jump around it
    /// reads as written and one mistake stays one diagnostic. A bare name after
    /// `break` is a label only once a label of that name was refused, since
    /// otherwise it reads as the loop value it would be anywhere else.
    fn loop_label(
        &mut self,
        start: u32,
        name_end: usize,
        quoted: bool,
    ) -> Result<bool, CompilerError> {
        let bytes = self.source.as_bytes();
        let name = &self.source[start as usize + usize::from(quoted)..name_end];
        let jump = self
            .tokens
            .iter()
            .rev()
            .find(|token| !matches!(token.kind, TokenKind::Whitespace | TokenKind::Comment))
            .map(|token| token.kind)
            .filter(|kind| matches!(kind, TokenKind::Break | TokenKind::Continue));
        let refers = match jump {
            Some(TokenKind::Break) if !quoted => self.label_declared(name)?,
            Some(_) => true,
            None => false,
        };
        let mut colon = name_end;
        let declares = !refers && {
            colon = self.skip_blanks(colon)?;
            bytes.get(colon) == Some(&b':')
                && bytes.get(colon + 1) != Some(&b':')
                && self.loop_keyword_at(colon + 1)?
        };
        if !refers && !declares {
            return Ok(false);
        }
        let stop = if declares { colon + 1 } else { name_end };
        while (self.pos as usize) < stop {
            self.bump()?;
        }
        let span = Span::new(start, self.pos);
        match jump.filter(|_| refers) {
            Some(kind) => self.error_span(
                "no-loop-labels",
                span,
                format_args!(
                    "`{}` takes no label: it applies to the nearest loop, and leaving an outer loop is a `return` from a function that holds the loops",
                    if kind == TokenKind::Break { "break" } else { "continue" }
                ),
            )?,
            None => self.error_span(
                "no-loop-labels",
                span,
                format_args!(
                    "Wizzy has no loop labels: `break` and `continue` apply to the nearest loop, and leaving an outer loop is a `return` from a function that holds the loops"
                ),
            )?,
        }
        self.emit(TokenKind::Comment, start)?;
        Ok(true)
    }

    fn skip_blanks(&self, mut at: usize) -> Result<usize, CompilerError> {
        while matches!(self.source.as_bytes().get(at), Some(b' ' | b'\t')) {
            self.meter.work(1)?;
            at += 1;
        }
        Ok(at)
    }

    /// Whether `for`, `while` or `loop` starts at `at`, after any blanks.
    fn loop_keyword_at(&self, at: usize) -> Result<bool, CompilerError> {
        let at = self.skip_blanks(at)?;
        let bytes = self.source.as_bytes();
        let mut end = at;
        while bytes
            .get(end)
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            self.meter.work(1)?;
            end += 1;
        }
        Ok(matches!(
            keyword(&self.source[at..end]),
            Some(TokenKind::For | TokenKind::While | TokenKind::Loop)
        ))
    }

    fn label_declared(&self, name: &str) -> Result<bool, CompilerError> {
        for diagnostic in &self.diagnostics {
            self.meter.work(1)?;
            if diagnostic.code != "no-loop-labels" {
                continue;
            }
            let text = diagnostic.span.text(self.source);
            let text = text.strip_prefix('\'').unwrap_or(text);
            let end = text
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(text.len());
            self.meter.work(end as u64)?;
            if &text[..end] == name {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// `@name(...)` or `#[...]`, read to its end so the refusal is one token.
    fn attribute(&mut self, start: u32, c: char) -> Result<bool, CompilerError> {
        let bytes = self.source.as_bytes();
        let from = self.pos as usize;
        let mut end = from;
        if c == '@' {
            while bytes
                .get(end)
                .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
            {
                self.meter.work(1)?;
                end += 1;
            }
            if end == from {
                return Ok(false);
            }
        } else {
            if bytes.get(end) == Some(&b'!') {
                end += 1;
            }
            if bytes.get(end) != Some(&b'[') {
                return Ok(false);
            }
        }
        if matches!(bytes.get(end), Some(b'(' | b'[')) {
            let mut depth = 0u32;
            while let Some(&b) = bytes.get(end) {
                self.meter.work(1)?;
                match b {
                    b'\n' | b'\r' => break,
                    b'(' | b'[' => depth += 1,
                    b')' | b']' => depth -= 1,
                    b'"' => {
                        end += 1;
                        while let Some(&inner) = bytes.get(end) {
                            self.meter.work(1)?;
                            match inner {
                                b'\n' | b'\r' | b'"' => break,
                                b'\\' => end += 1,
                                _ => {}
                            }
                            end += 1;
                        }
                        if bytes.get(end) != Some(&b'"') {
                            break;
                        }
                    }
                    _ => {}
                }
                end += 1;
                if depth == 0 {
                    break;
                }
            }
        }
        let end = end.min(bytes.len());
        while (self.pos as usize) < end {
            self.bump()?;
        }
        let shape = if c == '@' { "`@`" } else { "`#[...]`" };
        self.error_span(
            "closed-punctuation",
            Span::new(start, self.pos),
            format_args!(
                "Wizzy has no attributes: diagnostics are answered in code, not suppressed with {shape}"
            ),
        )?;
        self.emit(TokenKind::Error, start)?;
        Ok(true)
    }

    /// `raw "text"`, where the prefix must touch its quote.
    fn raw_prefix_gap(&mut self, at: u32, gap: u32) -> Result<(), CompilerError> {
        let span = Span::new(at, at + gap);
        let mut diagnostic = self.meter.diagnostic(
            "raw-prefix-touches-quote",
            span,
            format_args!("a raw string's `raw` touches its opening quote"),
        )?;
        let mut fixit_capacity = 0;
        self.meter.fixit(
            &mut diagnostic,
            &mut fixit_capacity,
            format_args!("remove the space"),
            [(span, String::new())],
            Applicability::MachineApplicable,
        )?;
        self.push_diagnostic(diagnostic)
    }

    /// `\"` where a bare `"` was meant, at `start`.
    fn escaped_quote(&mut self, start: u32) -> Result<(), CompilerError> {
        let span = Span::new(start, start + 1);
        let mut diagnostic = self.meter.diagnostic(
            "escaped-quote-in-hole",
            span,
            format_args!("a `{{}}` hole holds code, and a string in code needs no escape"),
        )?;
        let mut fixit_capacity = 0;
        self.meter.fixit(
            &mut diagnostic,
            &mut fixit_capacity,
            format_args!("remove the `\\`"),
            [(span, String::new())],
            Applicability::MachineApplicable,
        )?;
        self.push_diagnostic(diagnostic)
    }

    fn maybe_eq(
        &mut self,
        start: u32,
        plain: TokenKind,
        with_eq: TokenKind,
    ) -> Result<(), CompilerError> {
        if self.peek()? == Some('=') {
            self.bump()?;
            self.emit(with_eq, start)?;
        } else {
            self.emit(plain, start)?;
        }
        Ok(())
    }

    fn comment(&mut self, start: u32) -> Result<(), CompilerError> {
        self.bump()?;
        let doc = self.peek()? == Some('/') && self.peek2()? != Some('/');
        while let Some(c) = self.peek()?
            && !matches!(c, '\n' | '\r')
        {
            let at = self.pos;
            self.bump()?;
            if hidden(c).is_some() {
                self.hidden_character(at, c, Hides::Comment)?;
            }
        }
        self.emit(
            if doc {
                TokenKind::DocComment
            } else {
                TokenKind::Comment
            },
            start,
        )?;
        Ok(())
    }

    /// The opening `"` is consumed; `start` is where the token begins, which
    /// is the `raw` of a raw string.
    fn open_string(
        &mut self,
        start: u32,
        from_escape: bool,
        raw: bool,
    ) -> Result<(), CompilerError> {
        let multiline = scan::starts_with(self.meter, self.rest(), "\"\"")?;
        if multiline {
            self.bump()?;
            self.bump()?;
        }
        self.emit(TokenKind::StringOpen, start)?;
        let (content_start, opener_valid) = if multiline {
            match self.line_ending_len()? {
                Some(len) => (self.pos + len, true),
                None => {
                    self.error_span(
                        "multiline-string-opener",
                        Span::new(start, self.pos), format_args!("{}", "a triple-quoted string starts its content on the next line: put a newline after `\"\"\"`"),
                    )?;
                    (self.pos, false)
                }
            }
        } else {
            (self.pos, true)
        };
        let mut line_starts = Vec::new();
        let mut line_capacity = 0;
        if multiline {
            self.meter
                .reserve_vec(&mut line_starts, &mut line_capacity, 1)?;
            self.meter.work(1)?;
            line_starts.push(content_start);
        }
        self.reserve_frame()?;
        self.stack.push(Frame::Str {
            from_escape,
            multiline,
            raw,
            opener_valid,
            content_start,
            line_starts,
            line_capacity,
        });
        Ok(())
    }

    /// How far past `raw` the opening quote of a raw string sits, if it does.
    fn raw_string_gap(&self) -> Result<Option<u32>, CompilerError> {
        let rest = self.rest();
        let gap = scan::indentation(self.meter, rest)?;
        Ok(scan::starts_with(self.meter, &rest[gap..], "\"")?.then_some(gap as u32))
    }

    fn ident(&mut self, start: u32) -> Result<(), CompilerError> {
        while matches!(self.peek()?, Some('a'..='z' | 'A'..='Z' | '0'..='9' | '_')) {
            self.bump()?;
        }
        let text = Span::new(start, self.pos).text(self.source);
        // `raw` is an ordinary name everywhere except touching a quote, so
        // nothing loses the name and the prefix needs no keyword.
        if text.len() == 3
            && scan::starts_with(self.meter, text, "raw")?
            && let Some(gap) = self.raw_string_gap()?
        {
            if gap > 0 {
                self.raw_prefix_gap(self.pos, gap)?;
            }
            for _ in 0..=gap {
                self.bump()?;
            }
            self.open_string(start, false, true)?;
            return Ok(());
        }
        self.meter.lookup(text.len() as u64)?;
        match keyword(text) {
            Some(kind) => self.emit(kind, start)?,
            None if self.loop_label(start, self.pos as usize, false)? => {}
            None => self.emit(TokenKind::Ident, start)?,
        }
        Ok(())
    }

    // A dot joins the number only when a digit follows, so `1.5` is a Float
    // while `1..10` and `1.doubled()` lex as Int, then `..` / `.`.
    fn number(&mut self, start: u32) -> Result<(), CompilerError> {
        if self.source.as_bytes()[start as usize] == b'0'
            && let Some(prefix @ ('x' | 'b')) = self.peek()?
        {
            return self.radix_number(start, prefix);
        }
        self.digits()?;
        let mut is_float = self.peek()? == Some('.') && matches!(self.peek2()?, Some('0'..='9'));
        if is_float {
            self.bump()?;
            self.digits()?;
        }
        if self.at_exponent()? {
            self.bump()?;
            if matches!(self.peek()?, Some('+' | '-')) {
                self.bump()?;
            }
            self.digits()?;
            is_float = true;
        }
        self.emit(
            if is_float {
                TokenKind::Float
            } else {
                TokenKind::Int
            },
            start,
        )?;
        Ok(())
    }

    /// `0x` hexadecimal and `0b` binary integers. Every letter and digit after
    /// the prefix belongs to the literal, so a stray one is reported here
    /// rather than read as a name glued to a number.
    fn radix_number(&mut self, start: u32, prefix: char) -> Result<(), CompilerError> {
        self.bump()?;
        let (radix, what) = if prefix == 'x' {
            (16, "hexadecimal")
        } else {
            (2, "binary")
        };
        let mut digits = 0usize;
        while let Some(c @ ('a'..='z' | 'A'..='Z' | '0'..='9' | '_')) = self.peek()? {
            let at = self.pos;
            self.bump()?;
            if c == '_' {
                continue;
            }
            if c.is_digit(radix) {
                digits += 1;
            } else {
                self.error_span(
                    "malformed-int-literal",
                    Span::new(at, self.pos),
                    format_args!("`{c}` is not a {what} digit"),
                )?;
            }
        }
        if digits == 0 {
            self.error_span(
                "malformed-int-literal",
                Span::new(start, self.pos),
                format_args!("`0{prefix}` needs at least one {what} digit after it"),
            )?;
        }
        self.emit(TokenKind::Int, start)?;
        Ok(())
    }

    /// Whether an `e` here starts an exponent rather than a name.
    ///
    /// It does only when digits follow, optionally through one sign, which is
    /// what keeps `1.doubled()` and `5.each(f)` reading as calls: an `e`
    /// with no digits behind it is the start of an identifier.
    fn at_exponent(&self) -> Result<bool, CompilerError> {
        if !matches!(self.peek()?, Some('e' | 'E')) {
            return Ok(false);
        }
        Ok(match self.peek2()? {
            Some('0'..='9') => true,
            Some('+' | '-') => matches!(self.peek3()?, Some('0'..='9')),
            _ => false,
        })
    }

    fn digits(&mut self) -> Result<(), CompilerError> {
        while matches!(self.peek()?, Some('0'..='9' | '_')) {
            self.bump()?;
        }
        Ok(())
    }

    fn string_piece(&mut self) -> Result<(), CompilerError> {
        let (multiline, from_escape, raw) = match self.stack.last() {
            Some(Frame::Str {
                multiline,
                from_escape,
                raw,
                ..
            }) => (*multiline, *from_escape, *raw),
            _ => unreachable!("string_piece called outside a string"),
        };
        let start = self.pos;
        loop {
            self.meter.work(1)?;
            match self.peek()? {
                None => {
                    self.flush_text(start)?;
                    self.error_here(
                        "unterminated-string",
                        format_args!("{}", "string literal is never closed"),
                    )?;
                    self.reject_string_owners(true)?;
                    return Ok(());
                }
                Some('\r' | '\n') if !multiline => {
                    self.flush_text(start)?;
                    self.error_here(
                        "unterminated-string",
                        format_args!("{}", "string literal is never closed"),
                    )?;
                    self.reject_string_owners(false)?;
                    return Ok(());
                }
                Some('\r') => {
                    self.bump()?;
                    if self.peek()? == Some('\n') {
                        self.bump()?;
                    }
                    self.record_string_line_start()?;
                }
                Some('\n') => {
                    self.bump()?;
                    self.record_string_line_start()?;
                }
                Some('"') if multiline && scan::starts_with(self.meter, self.rest(), "\"\"\"")? => {
                    self.flush_text(start)?;
                    let quote = self.pos;
                    self.bump()?;
                    self.bump()?;
                    self.bump()?;
                    self.emit(TokenKind::StringClose, quote)?;
                    let frame = self.stack.pop().expect("multiline string frame");
                    let Frame::Str {
                        opener_valid,
                        content_start,
                        line_starts,
                        ..
                    } = frame
                    else {
                        unreachable!("multiline close belongs to a string")
                    };
                    if opener_valid {
                        self.validate_multiline_string(content_start, &line_starts, quote)?;
                    }
                    return Ok(());
                }
                Some('"') if !multiline => {
                    self.flush_text(start)?;
                    let quote = self.pos;
                    self.bump()?;
                    self.emit(TokenKind::StringClose, quote)?;
                    self.stack.pop();
                    return Ok(());
                }
                Some('{') if !raw && self.peek2()? == Some('{') => {
                    self.bump()?;
                    self.bump()?;
                }
                Some('}') if !raw && self.peek2()? == Some('}') => {
                    self.bump()?;
                    self.bump()?;
                }
                Some('{') if !raw => {
                    self.flush_text(start)?;
                    let brace = self.pos;
                    self.bump()?;
                    self.emit(TokenKind::HoleOpen, brace)?;
                    self.reserve_frame()?;
                    self.stack.push(Frame::Hole { nesting: 0 });
                    return Ok(());
                }
                Some('}') if !raw => {
                    let brace = self.pos;
                    self.bump()?;
                    self.error_span(
                        "stray-brace",
                        Span::new(brace, self.pos),
                        format_args!("{}", "lone `}` in a string: write `}}` for a literal brace"),
                    )?;
                }
                // A string whose opening quote was escaped closes on an
                // escaped quote too: the author escaped both, and reading the
                // second as text leaves the rest of the file inside a string.
                Some('\\') if self.peek2()? == Some('"') && from_escape => {
                    self.flush_text(start)?;
                    let quote = self.pos;
                    self.escaped_quote(quote)?;
                    self.bump()?;
                    self.bump()?;
                    self.emit(TokenKind::StringClose, quote)?;
                    self.stack.pop();
                    return Ok(());
                }
                Some('\\') if !raw => self.escape()?,
                Some(c) => {
                    let at = self.pos;
                    self.bump()?;
                    if hidden(c).is_some() {
                        self.hidden_character(
                            at,
                            c,
                            if raw { Hides::RawText } else { Hides::Text },
                        )?;
                    }
                }
            }
        }
    }

    fn reject_string_owners(&mut self, eof: bool) -> Result<(), CompilerError> {
        loop {
            self.meter.work(1)?;
            let kind = match self.stack.last() {
                None => return Ok(()),
                Some(Frame::Str {
                    multiline: true, ..
                }) if !eof => return Ok(()),
                Some(Frame::Str { .. }) => TokenKind::StringRejected,
                Some(Frame::Hole { .. }) => TokenKind::HoleRejected,
            };
            self.emit_at(kind, self.pos)?;
            self.stack.pop();
        }
    }

    fn record_string_line_start(&mut self) -> Result<(), CompilerError> {
        let Some(Frame::Str {
            multiline: true,
            line_starts,
            line_capacity,
            ..
        }) = self.stack.last_mut()
        else {
            return Ok(());
        };
        self.meter.work(1)?;
        let required = line_starts
            .len()
            .checked_add(1)
            .ok_or_else(|| self.meter.overflow_error())?;
        self.meter
            .reserve_vec(line_starts, line_capacity, required)?;
        line_starts.push(self.pos);
        Ok(())
    }

    fn validate_multiline_string(
        &mut self,
        content_start: u32,
        line_starts: &[u32],
        close: u32,
    ) -> Result<(), CompilerError> {
        let close_line = scan::line_start(self.meter, self.source, close as usize)? as u32;
        let indent = &self.source[close_line as usize..close as usize];
        if scan::indentation(self.meter, indent)? != indent.len() {
            self.error_span(
                "multiline-string-closer",
                Span::new(close, close + 3),
                format_args!(
                    "the closing `\"\"\"` starts its line: put only indentation before it"
                ),
            )?;
            return Ok(());
        }
        let mut starts = Vec::new();
        let mut capacity = 0;
        let required = line_starts
            .len()
            .checked_add(1)
            .ok_or_else(|| self.meter.overflow_error())?;
        self.meter
            .reserve_vec(&mut starts, &mut capacity, required)?;
        self.meter.work(1)?;
        starts.push(content_start);
        self.meter.work(
            (line_starts.len() as u64)
                .checked_mul(4)
                .ok_or_else(|| self.meter.overflow_error())?,
        )?;
        starts.extend_from_slice(line_starts);
        let count = starts.len() as u64;
        self.meter.work(count)?;
        self.meter.sort(
            count,
            count
                .checked_mul(4)
                .ok_or_else(|| self.meter.overflow_error())?,
        )?;
        starts.sort_unstable();
        let mut retained = 0;
        for index in 0..starts.len() {
            self.meter.work(1)?;
            if retained != 0 {
                self.meter.work(1)?;
                if starts[retained - 1] == starts[index] {
                    continue;
                }
            }
            self.meter.work(1)?;
            starts[retained] = starts[index];
            retained += 1;
        }
        starts.truncate(retained);
        for start in starts {
            self.meter.work(1)?;
            if start >= close_line {
                continue;
            }
            let end =
                (scan::line_end(self.meter, self.source, start as usize)? as u32).min(close_line);
            let line = &self.source[start as usize..end as usize];
            if scan::indentation(self.meter, line)? == line.len()
                || scan::starts_with(self.meter, line, indent)?
            {
                continue;
            }
            let leading = scan::indentation(self.meter, line)? as u32;
            self.error_span("multiline-string-indent", Span::new(start, start + leading.max(1)),
                format_args!("every nonblank line in a triple-quoted string must begin with the closing delimiter's indentation"))?;
        }
        Ok(())
    }

    fn flush_text(&mut self, start: u32) -> Result<(), CompilerError> {
        if self.pos > start {
            self.emit(TokenKind::StringText, start)?;
        }
        Ok(())
    }

    fn escape(&mut self) -> Result<(), CompilerError> {
        let start = self.pos;
        self.bump()?;
        match self.bump()? {
            Some('n' | 't' | 'r' | '0' | '\\' | '"') => {}
            Some('u') if self.peek()? == Some('{') => {
                self.bump()?;
                let from = self.pos;
                while matches!(self.peek()?, Some(c) if c.is_ascii_hexdigit()) {
                    self.bump()?;
                }
                let hex = &self.source[from as usize..self.pos as usize];
                let digits = hex.len();
                let closed = self.peek()? == Some('}');
                if closed {
                    self.bump()?;
                } else {
                    // The brace this escape opened belongs to it however it
                    // ends, and leaving it behind made one mistake into two:
                    // `"\u{41x}"` reported the escape and then the `}` as a
                    // stray brace.
                    while matches!(self.peek()?, Some(c) if c != '}' && c != '"' && c != '\n') {
                        self.bump()?;
                    }
                    if self.peek()? == Some('}') {
                        self.bump()?;
                    }
                }
                if !closed || digits == 0 || digits > 6 {
                    self.error_span(
                        "invalid-escape",
                        Span::new(start, self.pos),
                        format_args!("{}", "`\\u` escape must be \\u{1 to 6 hex digits}"),
                    )?;
                } else {
                    self.meter.work(hex.len() as u64)?;
                    self.meter.work(1)?;
                    let scalar = u32::from_str_radix(hex, 16).ok().and_then(char::from_u32);
                    if scalar.is_some() {
                        return Ok(());
                    }
                    let mut uppercase = self.meter.copy_text(hex)?;
                    self.meter.work(hex.len() as u64)?;
                    uppercase.make_ascii_uppercase();
                    // Only the digit count was checked, so a surrogate or a
                    // value above the last scalar lexed clean and then vanished
                    // from the string during lowering: `"\u{D800}"` and
                    // `"\u{110000}"` both ran and printed nothing at all.
                    self.error_span(
                        "invalid-escape",
                        Span::new(start, self.pos),
                        format_args!(
                            "U+{} is not a character: the largest is U+10FFFF, and \
                             U+D800 to U+DFFF are halves of a surrogate pair",
                            uppercase
                        ),
                    )?;
                }
            }
            Some(c) => {
                self.meter.work(1)?;
                self.error_span(
                    "invalid-escape",
                    Span::new(start, self.pos),
                    format_args!("`\\{c}` is not a string escape"),
                )?;
            }
            None => self.error_span(
                "invalid-escape",
                Span::new(start, self.pos),
                format_args!("string ends inside an escape"),
            )?,
        }
        Ok(())
    }

    fn format_spec(&mut self, start: u32) -> Result<(), CompilerError> {
        while !matches!(self.peek()?, None | Some('}' | '\n' | '\r' | '"')) {
            self.bump()?;
        }
        let closed = self.peek()? == Some('}');
        if !closed {
            self.error_span(
                "unterminated-format-spec",
                Span::new(start, self.pos),
                format_args!("{}", "format spec is never closed by `}`"),
            )?;
        }
        self.emit(TokenKind::FormatSpec, start)?;
        if !closed {
            self.emit_at(TokenKind::HoleRejected, self.pos)?;
            self.stack.pop();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lex(source: &str) -> Lexed {
        crate::syntax::lex(source).unwrap().as_ref().clone()
    }
    use crate::syntax::token::TokenKind::*;

    fn kinds(source: &str) -> Vec<TokenKind> {
        let lexed = lex(source);
        assert_eq!(
            lexed.diagnostics,
            vec![],
            "unexpected diagnostics for {source:?}"
        );
        lexed
            .tokens
            .into_iter()
            .map(|t| t.kind)
            .filter(|k| !matches!(k, Whitespace | Newline | Eof))
            .collect()
    }

    fn codes(source: &str) -> Vec<&'static str> {
        lex(source)
            .diagnostics
            .into_iter()
            .map(|d| d.code)
            .collect()
    }

    #[test]
    fn keywords_and_idents() {
        assert_eq!(kinds("let count = fizzbuzz"), vec![Let, Ident, Eq, Ident]);
        assert_eq!(
            kinds("import std.fs as files"),
            vec![Import, Ident, Dot, Ident, As, Ident]
        );
        assert_eq!(
            kinds("while do loop trait"),
            vec![While, Reserved, Loop, Reserved]
        );
    }

    #[test]
    fn numbers_and_dots() {
        assert_eq!(kinds("1_000 3.14"), vec![Int, Float]);
        assert_eq!(kinds("1..10"), vec![Int, DotDot, Int]);
        assert_eq!(kinds("1..=100"), vec![Int, DotDotEq, Int]);
        assert_eq!(kinds("5.doubled()"), vec![Int, Dot, Ident, LParen, RParen]);
    }

    #[test]
    fn exponents_are_floats_and_names_are_not() {
        assert_eq!(kinds("1.0e16 1e-9 2.5E+3 7e0"), vec![Float; 4]);
        // An exponent makes a Float of a literal with no point at all.
        assert_eq!(kinds("1e9"), vec![Float]);
        // No digits after the `e`, so it is the start of a name.
        assert_eq!(
            kinds("5.each(f)"),
            vec![Int, Dot, Ident, LParen, Ident, RParen]
        );
        assert_eq!(kinds("1e"), vec![Int, Ident]);
        assert_eq!(kinds("1e+"), vec![Int, Ident, Plus]);
        // The range operator is not an exponent, and neither is a field.
        assert_eq!(kinds("1e1..2e1"), vec![Float, DotDot, Float]);
        assert_eq!(
            kinds("1.0e2.round()"),
            vec![Float, Dot, Ident, LParen, RParen]
        );
    }

    #[test]
    fn operators() {
        assert_eq!(
            kinds("a ?? b?.c T?"),
            vec![
                Ident,
                QuestionQuestion,
                Ident,
                QuestionDot,
                Ident,
                Ident,
                Question,
            ]
        );
        assert_eq!(kinds("x += 1"), vec![Ident, PlusEq, Int]);
        assert_eq!(
            kinds("a -> b => c"),
            vec![Ident, Arrow, Ident, FatArrow, Ident]
        );
        assert_eq!(kinds("0 | 1 || x"), vec![Int, Pipe, Int, PipePipe, Ident]);
    }

    #[test]
    fn plain_string() {
        assert_eq!(
            kinds(r#""hello \n {{x}}""#),
            vec![StringOpen, StringText, StringClose]
        );
    }

    #[test]
    fn a_raw_string_has_no_holes_and_no_escapes() {
        assert_eq!(
            kinds(r#"raw"{x} \n""#),
            vec![StringOpen, StringText, StringClose]
        );
        assert_eq!(
            kinds("raw\"\"\"\n{x} \n and a lone \" here\n\"\"\""),
            vec![StringOpen, StringText, StringClose]
        );
        // The name is a name everywhere else, including right before a string
        // that is not its own.
        assert_eq!(
            kinds(r#"let raw = "{x}""#),
            vec![
                Let,
                Ident,
                Eq,
                StringOpen,
                HoleOpen,
                Ident,
                HoleClose,
                StringClose
            ]
        );
    }

    #[test]
    fn a_raw_prefix_touches_its_quote() {
        assert_eq!(codes(r#"raw  "{""#), vec!["raw-prefix-touches-quote"]);
        // Reported, then read as what it plainly is, so the brace does not
        // open a hole and the rest of the file lexes as written.
        assert_eq!(
            lex(r#"raw  "{""#)
                .tokens
                .into_iter()
                .map(|t| t.kind)
                .filter(|k| !matches!(k, Whitespace | Newline | Eof))
                .collect::<Vec<_>>(),
            vec![StringOpen, StringText, StringClose]
        );
    }

    #[test]
    fn interpolation() {
        assert_eq!(
            kinds(r#""hi {name}, {count + 1}!""#),
            vec![
                StringOpen,
                StringText,
                HoleOpen,
                Ident,
                HoleClose,
                StringText,
                HoleOpen,
                Ident,
                Plus,
                Int,
                HoleClose,
                StringText,
                StringClose
            ]
        );
    }

    #[test]
    fn format_specs() {
        assert_eq!(
            kinds(r#""{price:.2}""#),
            vec![
                StringOpen,
                HoleOpen,
                Ident,
                FormatSpec,
                HoleClose,
                StringClose
            ]
        );
    }

    #[test]
    fn nested_string_in_hole() {
        assert_eq!(
            kinds(r#""words: {text.split(", ").len()}""#),
            vec![
                StringOpen,
                StringText,
                HoleOpen,
                Ident,
                Dot,
                Ident,
                LParen,
                StringOpen,
                StringText,
                StringClose,
                RParen,
                Dot,
                Ident,
                LParen,
                RParen,
                HoleClose,
                StringClose
            ]
        );
    }

    #[test]
    fn braces_inside_hole() {
        assert_eq!(
            kinds(r#""{if x { 1 } else { 2 }}""#),
            vec![
                StringOpen,
                HoleOpen,
                If,
                Ident,
                LBrace,
                Int,
                RBrace,
                Else,
                LBrace,
                Int,
                RBrace,
                HoleClose,
                StringClose
            ]
        );
    }

    #[test]
    fn reserved_tokens_diagnose() {
        assert_eq!(codes("x++"), vec!["no-increment"]);
        assert_eq!(codes("x--"), vec!["no-decrement"]);
        assert_eq!(codes("let x = 1;"), vec!["no-semicolons"]);
        assert!(codes("a ? b").is_empty());
        // `::` is held shut rather than merely unused, so it says so and
        // carries the `.` that was meant.
        assert_eq!(codes("import std::io"), vec!["no-path-colons"]);
        let held = lex("import std::io");
        let fixit = held.diagnostics[0].fixits.first().expect("a fix-it");
        assert_eq!(fixit.edits[0].replacement, ".");
        assert_eq!(fixit.applicability, Applicability::MachineApplicable);

        for source in ["@", "#", "$", "'", "`", "\\"] {
            assert_eq!(codes(source), vec!["closed-punctuation"], "{source:?}");
        }
        assert_eq!(
            lex("`").diagnostics[0].message,
            "backticks quote neither strings nor identifiers: use `raw\"...\"` for a raw String or a canonical name"
        );
        assert_eq!(codes("*/"), vec!["no-block-comments"]);
    }

    /// An attribute is one refused token, whatever its arguments hold, so the
    /// line after it reads as written.
    #[test]
    fn an_attribute_is_one_token_and_one_diagnostic() {
        let attribute =
            "Wizzy has no attributes: diagnostics are answered in code, not suppressed with `@`";
        let bracketed = "Wizzy has no attributes: diagnostics are answered in code, not suppressed with `#[...]`";
        for (source, message) in [
            ("@", attribute),
            ("@inline", attribute),
            ("@deprecated(\"use (other) instead\")", attribute),
            ("#[test]", bracketed),
            ("#![allow(dead_code)]", bracketed),
            ("#[doc = \"a ] b\"]", bracketed),
        ] {
            let lexed = lex(source);
            let messages: Vec<_> = lexed
                .diagnostics
                .iter()
                .map(|d| d.message.as_str())
                .collect();
            assert_eq!(messages, vec![message], "{source:?}");
            assert_eq!(lexed.diagnostics[0].code, "closed-punctuation");
            let kinds: Vec<_> = lexed.tokens.iter().map(|t| t.kind).collect();
            assert_eq!(kinds, vec![Error, Eof], "{source:?}");
        }
        assert_eq!(
            lex("# note").diagnostics[0].message,
            "comments start with `//`; `#` has no syntax in Wizzy"
        );
    }

    /// A loop label is trivia with one diagnostic, so the loop and the jump
    /// read as written; a quote anywhere else is still the Char-literal mistake.
    #[test]
    fn a_loop_label_is_refused_and_read_past() {
        let declared = "Wizzy has no loop labels: `break` and `continue` apply to the nearest loop, and leaving an outer loop is a `return` from a function that holds the loops";
        let broken = "`break` takes no label: it applies to the nearest loop, and leaving an outer loop is a `return` from a function that holds the loops";
        let continued = "`continue` takes no label: it applies to the nearest loop, and leaving an outer loop is a `return` from a function that holds the loops";
        for (source, messages, rest) in [
            (
                "'outer: loop {}",
                vec![declared],
                vec![Loop, LBrace, RBrace],
            ),
            (
                "outer : while x {}",
                vec![declared],
                vec![While, Ident, LBrace, RBrace],
            ),
            ("break 'outer", vec![broken], vec![Break]),
            ("continue 'outer", vec![continued], vec![Continue]),
            ("continue outer", vec![continued], vec![Continue]),
            (
                "outer: for x in xs {\n break outer\n}",
                vec![declared, broken],
                vec![For, Ident, In, Ident, LBrace, Break, RBrace],
            ),
            ("break outer", vec![], vec![Break, Ident]),
            ("x: Int", vec![], vec![Ident, Colon, Ident]),
            (
                "std::io",
                vec!["Wizzy paths are written with `.`: `std.io`, not `std::io`"],
                vec![Ident, Error, Ident],
            ),
        ] {
            let lexed = lex(source);
            let found: Vec<_> = lexed
                .diagnostics
                .iter()
                .map(|d| d.message.as_str())
                .collect();
            assert_eq!(found, messages, "{source:?}");
            let kinds: Vec<_> = lexed
                .tokens
                .iter()
                .map(|t| t.kind)
                .filter(|k| !matches!(k, Whitespace | Newline | Comment | Eof))
                .collect();
            assert_eq!(kinds, rest, "{source:?}");
        }
        assert_eq!(
            lex("let c = 'x'").diagnostics[0].message,
            "Wizzy has no Char literals: use a one-character String like `\"x\"`"
        );
    }

    #[test]
    fn bit_operators_and_radix_literals_lex() {
        assert_eq!(
            kinds("a << 2 ^ ~b & c | d >> e"),
            vec![
                Ident, LtLt, Int, Caret, Tilde, Ident, Amp, Ident, Pipe, Ident, Gt, Gt, Ident
            ]
        );
        assert_eq!(kinds("0xff_FF 0b1010 0 0.5"), vec![Int, Int, Int, Float]);
        assert!(codes("0x7fff_ffff 0b0 0x0").is_empty());
        assert_eq!(codes("0x"), vec!["malformed-int-literal"]);
        assert_eq!(codes("0b102"), vec!["malformed-int-literal"]);
        assert_eq!(codes("0xfg"), vec!["malformed-int-literal"]);
        assert_eq!(codes("0b_"), vec!["malformed-int-literal"]);
        assert_eq!(
            lex("0xfz").diagnostics[0].message,
            "`z` is not a hexadecimal digit"
        );
        assert_eq!(
            lex("0b").diagnostics[0].message,
            "`0b` needs at least one binary digit after it"
        );
    }

    #[test]
    fn string_errors() {
        assert_eq!(codes(r#""\q""#), vec!["invalid-escape"]);
        assert_eq!(codes("\"open\n"), vec!["unterminated-string"]);
        assert_eq!(codes(r#""a } b""#), vec!["stray-brace"]);
    }

    #[test]
    fn comments() {
        let lexed = lex("// note\n/// doc\nfn");
        let kinds: Vec<_> = lexed.tokens.iter().map(|t| t.kind).collect();
        assert!(kinds.contains(&Comment));
        assert!(kinds.contains(&DocComment));
    }

    /// Two literals that render identically on every terminal and in every
    /// diff viewer used to compare unequal with no diagnostic anywhere.
    #[test]
    fn a_hidden_character_is_refused_wherever_it_sits() {
        // A bidirectional override in a comment, the CVE-2021-42574 shape.
        assert_eq!(
            codes("// \u{202E}cba\u{2066}\n"),
            vec!["hidden-character", "hidden-character"]
        );
        assert_eq!(codes("/// doc \u{2069}\n"), vec!["hidden-character"]);
        // A zero-width space in a string: `"ad\u{200B}min"` is not `"admin"`.
        let lexed = lex("let a = \"ad\u{200B}min\"\n");
        assert_eq!(
            lexed.diagnostics.iter().map(|d| d.code).collect::<Vec<_>>(),
            vec!["hidden-character"]
        );
        let fix = &lexed.diagnostics[0].fixits[0];
        assert_eq!(fix.edits[0].replacement, "\\u{200B}");
        assert_eq!(fix.applicability, Applicability::MachineApplicable);
        // A raw string has no escape to offer, so the fix is advice only.
        let lexed = lex("let a = raw\"ad\u{2060}min\"\n");
        assert_eq!(lexed.diagnostics[0].code, "hidden-character");
        assert!(lexed.diagnostics[0].fixits[0].edits.is_empty());
        // Between tokens, and a BOM anywhere but the start.
        assert_eq!(codes("let\u{200B} a = 1\n"), vec!["hidden-character"]);
        assert_eq!(
            codes("let a = \"ad\u{00AD}min\"\n"),
            vec!["hidden-character"]
        );
        assert_eq!(codes("let a = 1\n\u{FEFF}"), vec!["hidden-character"]);
        // ADR-0138: a line separator in a comment reads as two lines and lexes
        // as one, and a Hangul filler renders as a blank inside a literal or
        // between tokens.
        assert_eq!(
            codes("// note\u{2028}let evil = 1\n"),
            vec!["hidden-character"]
        );
        assert_eq!(
            codes("let a = \"ad\u{2029}min\"\n"),
            vec!["hidden-character"]
        );
        assert_eq!(
            codes("let a = \"ad\u{3164}min\"\n"),
            vec!["hidden-character"]
        );
        assert_eq!(codes("let\u{115F} a = 1\n"), vec!["hidden-character"]);
        assert_eq!(codes("let\u{2028} a = 1\n"), vec!["hidden-character"]);
        // What is legitimately part of text stays: a joiner in an emoji
        // sequence, a non-joiner in Persian, and a right-to-left mark.
        assert_eq!(
            codes("let a = \"\u{1F468}\u{200D}\u{1F469} \u{0645}\u{200C}\u{06CC} \u{200F}\"\n"),
            Vec::<&str>::new()
        );
    }

    #[test]
    fn a_raw_control_character_is_named_by_its_code_point() {
        let lexed = lex("let a = 1 \u{1b}\n");
        assert_eq!(lexed.diagnostics[0].code, "invalid-character");
        assert!(lexed.diagnostics[0].message.contains("U+001B"));
        assert!(!lexed.diagnostics[0].message.contains('\u{1b}'));
    }

    #[test]
    fn leading_bom_is_trivia() {
        let lexed = lex("\u{FEFF}let a = 1\n");
        assert_eq!(lexed.diagnostics, vec![]);
        assert_eq!(lexed.tokens[0].kind, Whitespace);
    }

    #[test]
    fn a_line_ends_at_lf_at_crlf_or_at_cr() {
        for source in [
            "let a = 1\nlet b = 2\n",
            "let a = 1\r\nlet b = 2\r\n",
            "let a = 1\rlet b = 2\r",
        ] {
            let lexed = lex(source);
            assert_eq!(lexed.diagnostics, vec![], "{source:?}");
            assert_eq!(
                lexed.tokens.iter().filter(|t| t.kind == Newline).count(),
                2,
                "{source:?}"
            );
        }
    }

    /// A comment and an unterminated string each run to the end of their line,
    /// so each has to agree with the rest of the lexer about where that is.
    #[test]
    fn a_cr_ends_a_comment_and_an_unclosed_string() {
        let lexed = lex("let a = 1 // note\rlet b = 2\r");
        assert_eq!(lexed.diagnostics, vec![]);
        assert_eq!(lexed.tokens.iter().filter(|t| t.kind == Let).count(), 2);

        let lexed = lex("let a = \"open\rlet b = 2\r");
        assert_eq!(lexed.diagnostics.len(), 1);
        assert_eq!(lexed.diagnostics[0].code, "unterminated-string");
        assert_eq!(lexed.tokens.iter().filter(|t| t.kind == Let).count(), 2);
    }

    /// Escaping a quote inside a hole is the habit every other interpolation
    /// taught, and it used to draw six errors: five about the wreckage of the
    /// first.
    #[test]
    fn an_escaped_quote_in_a_hole_is_one_error_each_and_nothing_else() {
        let lexed = lex("let s = \"{f(\\\"a\\\")}\"\nlet t = 1\n");
        let codes: Vec<&str> = lexed.diagnostics.iter().map(|d| d.code).collect();
        assert_eq!(codes, vec!["escaped-quote-in-hole"; 2]);
        assert!(lexed.diagnostics.iter().all(|d| !d.fixits.is_empty()));
        // The rest of the file lexed as written rather than as string text.
        assert_eq!(lexed.tokens.iter().filter(|t| t.kind == Let).count(), 2);
    }

    /// And a nested string's own escape is untouched: inside one, the author
    /// is writing string text again.
    #[test]
    fn a_nested_string_still_escapes_its_own_quotes() {
        let lexed = lex("let s = \"{f(\"a\\\"b\")}\"\n");
        assert_eq!(lexed.diagnostics, vec![]);
    }

    /// `/*` is two arithmetic operators to a lexer that has never heard of
    /// block comments, so it must be told about them first.
    #[test]
    fn a_block_comment_says_so_and_stops_there() {
        let lexed = lex("let a = 1\n/* a note */\nlet b = 2\n");
        let codes: Vec<&str> = lexed.diagnostics.iter().map(|d| d.code).collect();
        assert_eq!(codes, vec!["no-block-comments"]);
        assert_eq!(
            lexed.diagnostics[0].fixits[0].edits[0].replacement,
            "// a note"
        );
        // Trivia, so nothing after it is affected.
        assert_eq!(lexed.tokens.iter().filter(|t| t.kind == Let).count(), 2);

        // Several lines: no fix-it, because its result is not on screen.
        let lexed = lex("/* one\n   two */\nlet a = 1\n");
        assert_eq!(lexed.diagnostics.len(), 1);
        assert!(lexed.diagnostics[0].fixits.is_empty());

        // And one that never closes says that instead.
        let lexed = lex("let a = 1\n/* never\n");
        assert_eq!(lexed.diagnostics.len(), 1);
        assert!(lexed.diagnostics[0].message.contains("no `*/`"));
    }

    /// A format spec that runs to the closing quote ends its hole there.
    ///
    /// Leaving the hole open handed that quote to the code lexer, which opened
    /// a second string with it and swallowed the rest of the file: one missing
    /// `}` drew ten diagnostics, nine about the wreckage.
    #[test]
    fn an_unclosed_format_spec_ends_its_hole() {
        let lexed = lex("let s = \"{n:.2\"\nlet t = 1\n");
        let codes: Vec<&str> = lexed.diagnostics.iter().map(|d| d.code).collect();
        assert_eq!(codes, vec!["unterminated-format-spec"]);
        // The string closed where its quote is, so the next line is code.
        assert_eq!(lexed.tokens.iter().filter(|t| t.kind == Let).count(), 2);
        assert_eq!(
            lexed
                .tokens
                .iter()
                .filter(|t| t.kind == StringClose)
                .count(),
            1
        );
        // And the stream still rebuilds the source: the inserted close is
        // zero-width.
        let rebuilt: String = lexed
            .tokens
            .iter()
            .map(|t| &"let s = \"{n:.2\"\nlet t = 1\n"[t.span.start as usize..t.span.end as usize])
            .collect();
        assert_eq!(rebuilt, "let s = \"{n:.2\"\nlet t = 1\n");
    }
}
