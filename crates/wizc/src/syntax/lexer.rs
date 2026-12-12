use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::next_len;
use crate::db::phase::scan;
use crate::diagnostics::{Applicability, Diagnostic};
use crate::level::Level;
use crate::syntax::token::{Token, TokenKind, keyword_at};
use wizir::span::Span;

/// A keyword following a selector names a member. In particular, the standard
/// library's `env.var` keeps its spelling when the binding keyword changes.
pub(crate) fn after_selector(tokens: &[Token]) -> bool {
    tokens
        .iter()
        .rev()
        .find(|token| !super::tree::is_trivia(token.kind) && token.kind != TokenKind::Newline)
        .is_some_and(|token| matches!(token.kind, TokenKind::Dot | TokenKind::QuestionDot))
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Lexed {
    pub tokens: Vec<Token>,
    pub diagnostics: Vec<Diagnostic>,
    /// Each diagnostic made inside an interpolation hole, by its index, with the brace of the innermost
    /// hole open when it was made: an unparsed hole retracts it.
    pub holes: Vec<(u32, u32)>,
    /// Each hole's brace, in order, with the brace of the hole it is nested in.
    pub hole_parents: Vec<(u32, Option<u32>)>,
    pub level: Level,
}

// Spec 08: holes nest. At `Hole` depth 0 a `}` closes the hole and a `:` starts a format spec.
enum Frame {
    Str {
        /// Opened by a `\"` inside a hole, a mistake already reported; only such a string closes on `\"`.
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
        brace: u32,
    },
}

/// Where a hidden character sat, which decides what the fix-it can offer.
#[derive(Clone, Copy)]
enum HiddenIn {
    Text,
    RawText,
    Comment,
    Code,
}

struct Lexer<'source, 'meter, M> {
    meter: &'meter M,
    token_capacity: u64,
    diagnostic_capacity: u64,
    stack_capacity: u64,
    source: &'source str,
    level: Level,
    position: u32,
    tokens: Vec<Token>,
    diagnostics: Vec<Diagnostic>,
    holes: Vec<(u32, u32)>,
    hole_capacity: u64,
    hole_parents: Vec<(u32, Option<u32>)>,
    parent_capacity: u64,
    stack: Vec<Frame>,
}

impl<'source, M: Budget> Lexer<'source, '_, M> {
    fn run(mut self) -> Result<Lexed, CompilerError> {
        if scan::starts_with(self.meter, self.rest(), "\u{FEFF}")? {
            self.bump()?;
            self.emit(TokenKind::Whitespace, 0)?;
        }
        loop {
            self.meter.work(1)?;
            if let Some(Frame::Str { .. }) = self.stack.last() {
                if self.at_eof() {
                    self.unterminated_string(true)?;
                    continue;
                }
                self.string_piece()?;
            } else {
                if self.at_eof() {
                    if !self.stack.is_empty() {
                        self.reject_string_owners(true)?;
                    }
                    break;
                }
                self.normal_token()?;
            }
        }
        self.emit(TokenKind::Eof, self.position)?;
        self.meter.nodes(1)?;
        Ok(Lexed {
            tokens: self.tokens,
            diagnostics: self.diagnostics,
            holes: self.holes,
            hole_parents: self.hole_parents,
            level: self.level,
        })
    }

    fn rest(&self) -> &'source str {
        &self.source[self.position as usize..]
    }

    fn bump(&mut self) -> Result<Option<char>, CompilerError> {
        let Some(character) = self.peek()? else {
            return Ok(None);
        };
        self.meter.work(1)?;
        self.position += character.len_utf8() as u32;
        Ok(Some(character))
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
            span: Span::new(start, self.position),
        });
        Ok(())
    }

    fn at_eof(&self) -> bool {
        self.position as usize >= self.source.len()
    }

    fn unterminated_string(&mut self, eof: bool) -> Result<(), CompilerError> {
        self.error_here(
            "unterminated-string",
            format_args!("string literal is never closed"),
        )?;
        self.reject_string_owners(eof)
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
        let start = self.position;
        loop {
            self.meter.work(1)?;
            match self.peek()? {
                None => {
                    self.flush_text(start)?;
                    return self.unterminated_string(true);
                }
                Some('\r' | '\n') if !multiline => {
                    self.flush_text(start)?;
                    return self.unterminated_string(false);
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
                    return self.close_multiline_string();
                }
                Some('"') if !multiline => {
                    self.flush_text(start)?;
                    let quote = self.position;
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
                    return self.open_hole();
                }
                Some('}') if !raw => {
                    self.stray_brace()?;
                }
                // Reading the second escaped quote as text leaves the rest of the file inside a string.
                Some('\\') if self.peek2()? == Some('"') && from_escape => {
                    self.flush_text(start)?;
                    let quote = self.position;
                    self.escaped_quote(quote)?;
                    self.bump()?;
                    self.bump()?;
                    self.emit(TokenKind::StringClose, quote)?;
                    self.stack.pop();
                    return Ok(());
                }
                Some('\\') if !raw => self.escape()?,
                Some(character) => {
                    let at = self.position;
                    self.bump()?;
                    if let Some(found) = hidden(character) {
                        self.hidden_character(
                            at,
                            character,
                            found,
                            if raw {
                                HiddenIn::RawText
                            } else {
                                HiddenIn::Text
                            },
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
            self.emit(kind, self.position)?;
            self.stack.pop();
        }
    }

    fn normal_token(&mut self) -> Result<(), CompilerError> {
        let start = self.position;
        let character = self.bump()?.expect("normal_token called at eof");

        match character {
            // A lone CR ends a line too: statements are newline-terminated.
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
            '"' => self.open_string(start, false)?,
            'a'..='z' | 'A'..='Z' | '_' => self.ident(start)?,
            '0'..='9' => self.number(start)?,
            '{' => self.open_bracket(TokenKind::LBrace, start)?,
            '}' => self.close_brace(start)?,
            '(' => self.open_bracket(TokenKind::LParen, start)?,
            '[' => self.open_bracket(TokenKind::LBracket, start)?,
            ')' => self.close_bracket(TokenKind::RParen, start)?,
            ']' => self.close_bracket(TokenKind::RBracket, start)?,
            ':' => self.colon(start)?,
            '+' => self.plus(start)?,
            '-' => self.minus(start)?,
            '*' if self.peek()? == Some('/') => self.stray_block_comment_close(start)?,
            '*' => self.one_or_two(start, '=', TokenKind::Star, TokenKind::StarEq)?,
            '/' => self.one_or_two(start, '=', TokenKind::Slash, TokenKind::SlashEq)?,
            '%' => self.one_or_two(start, '=', TokenKind::Percent, TokenKind::PercentEq)?,
            '=' => self.equals(start)?,
            '!' => self.one_or_two(start, '=', TokenKind::Bang, TokenKind::BangEq)?,
            '<' if self.peek()? == Some('<') => self.bump_emit(TokenKind::LtLt, start)?,
            '<' => self.one_or_two(start, '=', TokenKind::Lt, TokenKind::LtEq)?,
            '>' => self.one_or_two(start, '=', TokenKind::Gt, TokenKind::GtEq)?,
            '&' => self.one_or_two(start, '&', TokenKind::Amp, TokenKind::AmpAmp)?,
            '|' => self.one_or_two(start, '|', TokenKind::Pipe, TokenKind::PipePipe)?,
            '?' => self.question(start)?,
            '.' => self.dot(start)?,
            ',' => self.emit(TokenKind::Comma, start)?,
            ';' => self.semicolon(start)?,

            // Skipping the `\` lets the string it guards lex normally, so one mistake draws one error.
            '\\' if self.peek()? == Some('"')
                && matches!(self.stack.last(), Some(Frame::Hole { .. })) =>
            {
                self.escaped_string_open(start)?;
            }
            '^' => self.emit(TokenKind::Caret, start)?,
            '~' => self.emit(TokenKind::Tilde, start)?,
            '\'' if self.quoted_label(start)? => {}
            '@' | '#' if self.attribute(start, character)? => {}
            '@' | '#' | '$' | '\'' | '`' | '\\' => self.closed_punctuation(start, character)?,
            _ if let Some(found) = hidden(character) => {
                self.hidden_character(start, character, found, HiddenIn::Code)?;
                self.emit(TokenKind::Error, start)?;
            }
            _ => self.invalid_character(start, character)?,
        }
        Ok(())
    }

    fn peek(&self) -> Result<Option<char>, CompilerError> {
        scan::nth(self.meter, self.rest(), 0)
    }

    fn error_here(
        &mut self,
        code: &'static str,
        message: std::fmt::Arguments<'_>,
    ) -> Result<(), CompilerError> {
        self.error_span(code, Span::new(self.position, self.position), message)
    }

    fn flush_text(&mut self, start: u32) -> Result<(), CompilerError> {
        if self.position > start {
            self.emit(TokenKind::StringText, start)?;
        }
        Ok(())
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
        line_starts.push(self.position);
        Ok(())
    }

    fn close_multiline_string(&mut self) -> Result<(), CompilerError> {
        let quote = self.position;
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
        Ok(())
    }

    fn peek2(&self) -> Result<Option<char>, CompilerError> {
        scan::nth(self.meter, self.rest(), 1)
    }

    fn open_hole(&mut self) -> Result<(), CompilerError> {
        let brace = self.position;
        self.bump()?;
        self.emit(TokenKind::HoleOpen, brace)?;
        let parent = self.hole();
        let required = next_len(self.meter, self.hole_parents.len())?;
        self.meter
            .reserve_vec(&mut self.hole_parents, &mut self.parent_capacity, required)?;
        self.hole_parents.push((brace, parent));
        self.reserve_frame()?;
        self.stack.push(Frame::Hole { nesting: 0, brace });
        Ok(())
    }

    fn stray_brace(&mut self) -> Result<(), CompilerError> {
        let brace = self.position;
        self.bump()?;
        self.error_span(
            "stray-brace",
            Span::new(brace, self.position),
            format_args!("lone `}}` in a string: write `}}}}` for a literal brace"),
        )
    }

    /// `\"` where a bare `"` was meant, at `start`.
    fn escaped_quote(&mut self, start: u32) -> Result<(), CompilerError> {
        self.refused_extra_text(
            "escaped-quote-in-hole",
            Span::new(start, start + 1),
            format_args!("a `{{}}` hole holds code, and a string in code needs no escape"),
            format_args!("remove the `\\`"),
        )
    }

    fn escape(&mut self) -> Result<(), CompilerError> {
        let start = self.position;
        self.bump()?;
        match self.bump()? {
            Some('n' | 't' | 'r' | '0' | '\\' | '"') => {}
            Some('u') if self.peek()? == Some('{') => self.unicode_escape(start)?,
            Some(character) => {
                self.meter.work(1)?;
                self.error_span(
                    "invalid-escape",
                    Span::new(start, self.position),
                    format_args!("`\\{character}` is not a string escape"),
                )?;
            }
            None => self.error_span(
                "invalid-escape",
                Span::new(start, self.position),
                format_args!("string ends inside an escape"),
            )?,
        }
        Ok(())
    }

    /// Refused wherever it sits ([ADR-0124]); the fix depends on where.
    fn hidden_character(
        &mut self,
        start: u32,
        character: char,
        (what, does): (&str, &str),
        hidden_in: HiddenIn,
    ) -> Result<(), CompilerError> {
        let span = Span::new(start, self.position);
        self.meter.work(1)?;
        let escape = self
            .meter
            .format_text(format_args!("\\u{{{:X}}}", character as u32))?;
        self.meter.work(1)?;
        let mut diagnostic = self.diagnostic(
            "hidden-character",
            span,
            format_args!(
                "U+{:04X} is {what}, which {does}: the source reads differently from how it lexes",
                character as u32
            ),
        )?;
        let mut fixit_capacity = 0;
        match hidden_in {
            HiddenIn::Text => {
                self.meter.work(1)?;
                self.meter.fixit(
                    &mut diagnostic,
                    &mut fixit_capacity,
                    format_args!("write it as `\\u{{{:X}}}`", character as u32),
                    [(span, escape)],
                    Applicability::MachineApplicable,
                )?;
            }
            HiddenIn::RawText => self.meter.fixit(
                &mut diagnostic,
                &mut fixit_capacity,
                format_args!("a raw string has no escapes: write `{escape}` in a plain string"),
                [],
                Applicability::MaybeIncorrect,
            )?,
            HiddenIn::Comment => self.meter.fixit(
                &mut diagnostic,
                &mut fixit_capacity,
                format_args!("remove it, or name it in words"),
                [(span, String::new())],
                Applicability::MaybeIncorrect,
            )?,
            HiddenIn::Code => {}
        }
        self.push_diagnostic(diagnostic)
    }

    fn comment(&mut self, start: u32) -> Result<(), CompilerError> {
        self.bump()?;
        let doc = self.peek()? == Some('/') && self.peek2()? != Some('/');
        while let Some(character) = self.peek()?
            && !matches!(character, '\n' | '\r')
        {
            let at = self.position;
            self.bump()?;
            if let Some(found) = hidden(character) {
                self.hidden_character(at, character, found, HiddenIn::Comment)?;
            }
        }
        self.emit(
            if doc {
                TokenKind::DocComment
            } else {
                TokenKind::Comment
            },
            start,
        )
    }

    /// `/* ... */`, taken as a comment: it is trivia, so one mistake stays one diagnostic.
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
        let span = Span::new(start, self.position);
        let message = if closed {
            "Wizzy has no block comments: a comment is `//` to the end of the line"
        } else {
            "Wizzy has no block comments, and this one has no `*/`: everything after it is inside it"
        };
        let mut diagnostic =
            self.diagnostic("no-block-comments", span, format_args!("{message}"))?;
        let text = span.text(self.source);
        let rest = self.rest();
        let after = scan::trim(self.meter, &rest[..scan::line_end(self.meter, rest, 0)?])?;
        // `//` runs to the end of the line, so it can stand for the comment only where no code follows.
        if closed
            && scan::line_end(self.meter, text, 0)? == text.len()
            && (after.is_empty() || scan::starts_with(self.meter, after, "//")?)
        {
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

    /// The opening `"` is consumed; `start` is where the token begins, the `raw` of a raw string.
    fn open_string(&mut self, start: u32, raw: bool) -> Result<(), CompilerError> {
        let multiline = scan::starts_with(self.meter, self.rest(), "\"\"")?;
        if multiline {
            self.bump()?;
            self.bump()?;
        }
        self.emit(TokenKind::StringOpen, start)?;
        let (content_start, opener_valid) = if multiline {
            if let Some(len) = self.line_ending_len()? {
                (self.position + len, true)
            } else {
                self.error_span(
                    "multiline-string-opener",
                    Span::new(start, self.position),
                    format_args!(
                        "a triple-quoted string starts its content on the next line: \
                         put a newline after `\"\"\"`"
                    ),
                )?;
                (self.position, false)
            }
        } else {
            (self.position, true)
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
            from_escape: false,
            multiline,
            raw,
            opener_valid,
            content_start,
            line_starts,
            line_capacity,
        });
        Ok(())
    }

    fn ident(&mut self, start: u32) -> Result<(), CompilerError> {
        while matches!(self.peek()?, Some('a'..='z' | 'A'..='Z' | '0'..='9' | '_')) {
            self.bump()?;
        }
        let text = Span::new(start, self.position).text(self.source);
        // `raw` is an ordinary name except touching a quote, so the prefix needs no keyword.
        if text.len() == 3
            && scan::starts_with(self.meter, text, "raw")?
            && let Some(gap) = self.raw_string_gap()?
        {
            if gap > 0 {
                self.raw_prefix_gap(self.position, gap)?;
            }
            for _ in 0..=gap {
                self.bump()?;
            }
            self.open_string(start, true)?;
            return Ok(());
        }
        self.meter.lookup(text.len() as u64)?;
        match keyword_at(text, self.level) {
            Some(TokenKind::Reserved) if text == "var" => self.var_at_level(start)?,
            Some(kind) => self.emit(kind, start)?,
            None if self.loop_label(start, self.position as usize, false)? => {}
            None => self.emit(TokenKind::Ident, start)?,
        }
        Ok(())
    }

    // A dot joins the number only before a digit: `1..10` and `1.doubled()` lex as Int, then `..` or `.`.
    fn number(&mut self, start: u32) -> Result<(), CompilerError> {
        if self.source.as_bytes()[start as usize] == b'0'
            && let Some(prefix @ ('x' | 'b')) = self.peek()?
        {
            return self.radix_number(start, prefix);
        }
        self.digits()?;
        let mut float = self.peek()? == Some('.') && matches!(self.peek2()?, Some('0'..='9'));
        if float {
            self.bump()?;
            self.digits()?;
        }
        if self.at_exponent()? {
            self.bump()?;
            if matches!(self.peek()?, Some('+' | '-')) {
                self.bump()?;
            }
            self.digits()?;
            float = true;
        }
        self.emit(
            if float {
                TokenKind::Float
            } else {
                TokenKind::Int
            },
            start,
        )
    }

    fn open_bracket(&mut self, kind: TokenKind, start: u32) -> Result<(), CompilerError> {
        if let Some(Frame::Hole { nesting, .. }) = self.stack.last_mut() {
            *nesting += 1;
        }
        self.emit(kind, start)
    }

    fn close_brace(&mut self, start: u32) -> Result<(), CompilerError> {
        match self.stack.last_mut() {
            Some(Frame::Hole { nesting, .. }) if *nesting == 0 => {
                self.stack.pop();
                self.emit(TokenKind::HoleClose, start)?;
            }
            Some(Frame::Hole { nesting, .. }) => {
                *nesting -= 1;
                self.emit(TokenKind::RBrace, start)?;
            }
            _ => self.emit(TokenKind::RBrace, start)?,
        }
        Ok(())
    }

    fn close_bracket(&mut self, kind: TokenKind, start: u32) -> Result<(), CompilerError> {
        if let Some(Frame::Hole { nesting, .. }) = self.stack.last_mut() {
            *nesting = nesting.saturating_sub(1);
        }
        self.emit(kind, start)
    }

    fn colon(&mut self, start: u32) -> Result<(), CompilerError> {
        if matches!(self.stack.last(), Some(Frame::Hole { nesting: 0, .. })) {
            self.format_spec(start)?;
        } else if self.peek()? == Some(':') {
            self.bump()?;
            self.refused_spelling(
                start,
                "no-path-colons",
                format_args!("Wizzy paths are written with `.`: `std.io`, not `std::io`"),
                format_args!("write `.`"),
                ".",
                Some(TokenKind::Dot),
            )?;
        } else {
            self.emit(TokenKind::Colon, start)?;
        }
        Ok(())
    }

    fn plus(&mut self, start: u32) -> Result<(), CompilerError> {
        match self.peek()? {
            Some('+') => self.refused_doubled_sign(
                start,
                "no-increment",
                format_args!("Wizzy has no ++ operator"),
                format_args!("write `+= 1`"),
                " += 1",
            )?,
            Some('=') => self.bump_emit(TokenKind::PlusEq, start)?,
            _ => self.emit(TokenKind::Plus, start)?,
        }
        Ok(())
    }

    fn minus(&mut self, start: u32) -> Result<(), CompilerError> {
        match self.peek()? {
            Some('-') => self.refused_doubled_sign(
                start,
                "no-decrement",
                format_args!("Wizzy has no -- operator"),
                format_args!("write `-= 1`"),
                " -= 1",
            )?,
            Some('=') => self.bump_emit(TokenKind::MinusEq, start)?,
            Some('>') => self.bump_emit(TokenKind::Arrow, start)?,
            _ => self.emit(TokenKind::Minus, start)?,
        }
        Ok(())
    }

    fn stray_block_comment_close(&mut self, start: u32) -> Result<(), CompilerError> {
        self.bump()?;
        self.error_span(
            "no-block-comments",
            Span::new(start, self.position),
            format_args!("Wizzy has no block comments: remove this `*/`; comments use `//`"),
        )?;
        self.emit(TokenKind::Error, start)
    }

    fn one_or_two(
        &mut self,
        start: u32,
        second: char,
        one: TokenKind,
        two: TokenKind,
    ) -> Result<(), CompilerError> {
        if self.peek()? == Some(second) {
            self.bump()?;
            self.emit(two, start)
        } else {
            self.emit(one, start)
        }
    }

    fn equals(&mut self, start: u32) -> Result<(), CompilerError> {
        match self.peek()? {
            Some('=') => self.bump_emit(TokenKind::EqEq, start)?,
            Some('>') => self.bump_emit(TokenKind::FatArrow, start)?,
            _ => self.emit(TokenKind::Eq, start)?,
        }
        Ok(())
    }

    fn bump_emit(&mut self, kind: TokenKind, start: u32) -> Result<(), CompilerError> {
        self.bump()?;
        self.emit(kind, start)
    }

    fn question(&mut self, start: u32) -> Result<(), CompilerError> {
        match self.peek()? {
            // `???` wins over `??`.
            Some('?') if self.peek2()? == Some('?') => {
                self.bump()?;
                self.bump()?;
                self.emit(TokenKind::Hole, start)?;
            }
            Some('?') => self.bump_emit(TokenKind::QuestionQuestion, start)?,
            Some('.') => self.bump_emit(TokenKind::QuestionDot, start)?,
            _ => self.emit(TokenKind::Question, start)?,
        }
        Ok(())
    }

    fn dot(&mut self, start: u32) -> Result<(), CompilerError> {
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
        Ok(())
    }

    fn semicolon(&mut self, start: u32) -> Result<(), CompilerError> {
        let rest = self.rest();
        let after = scan::trim(self.meter, &rest[..scan::line_end(self.meter, rest, 0)?])?;
        // Removed before more code on its line, it would join two statements.
        let ends_statement = after.is_empty()
            || scan::starts_with(self.meter, after, "//")?
            || scan::starts_with(self.meter, after, "}")?;
        let span = Span::new(start, self.position);
        if ends_statement {
            self.refused_extra_text(
                "no-semicolons",
                span,
                format_args!("Wizzy has no semicolons"),
                format_args!("remove it: statements end at newlines"),
            )?;
        } else {
            let mut diagnostic = self.diagnostic(
                "no-semicolons",
                span,
                format_args!("Wizzy has no semicolons"),
            )?;
            self.meter.fixit(
                &mut diagnostic,
                &mut 0,
                format_args!("remove it, and start what follows on a new line"),
                [],
                Applicability::MaybeIncorrect,
            )?;
            self.push_diagnostic(diagnostic)?;
        }
        self.emit(TokenKind::Error, start)
    }

    fn escaped_string_open(&mut self, start: u32) -> Result<(), CompilerError> {
        self.escaped_quote(start)?;
        self.bump()?;
        self.emit(TokenKind::StringOpen, start)?;
        self.reserve_frame()?;
        self.stack.push(Frame::Str {
            from_escape: true,
            multiline: false,
            raw: false,
            opener_valid: true,
            content_start: self.position,
            line_starts: Vec::new(),
            line_capacity: 0,
        });
        Ok(())
    }

    /// `'outer` where a quote would otherwise open a Char literal.
    fn quoted_label(&mut self, start: u32) -> Result<bool, CompilerError> {
        let bytes = self.source.as_bytes();
        let from = self.position as usize;
        if !bytes
            .get(from)
            .is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'_')
        {
            return Ok(false);
        }
        let end = self.name_end(from)?;
        if bytes.get(end) == Some(&b'\'') {
            return Ok(false);
        }
        self.loop_label(start, end, true)
    }

    /// `@name(...)` or `#[...]`, read to its end so the refusal is one token.
    fn attribute(&mut self, start: u32, character: char) -> Result<bool, CompilerError> {
        let bytes = self.source.as_bytes();
        let from = self.position as usize;
        let mut end = from;
        if character == '@' {
            end = self.name_end(from)?;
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
            end = self.attribute_arguments_end(end)?;
        }

        let end = end.min(bytes.len());
        while (self.position as usize) < end {
            self.bump()?;
        }
        let shape = if character == '@' { "`@`" } else { "`#[...]`" };
        self.error_span(
            "closed-punctuation",
            Span::new(start, self.position),
            format_args!(
                "Wizzy has no attributes: diagnostics are answered in code, \
                 not suppressed with {shape}"
            ),
        )?;
        self.emit(TokenKind::Error, start)?;
        Ok(true)
    }

    fn closed_punctuation(&mut self, start: u32, character: char) -> Result<(), CompilerError> {
        let message = match character {
            '@' => {
                "Wizzy has no attributes: diagnostics are answered in code, not suppressed with `@`"
            }
            '#' => "comments start with `//`; `#` has no syntax in Wizzy",
            '$' => "string interpolation is `{expression}`, without `$`",
            '\'' => "Wizzy has no Char literals: use a one-character String like `\"x\"`",
            '`' => {
                "backticks quote neither strings nor identifiers: use `raw\"...\"` for a raw String or a canonical name"
            }
            '\\' => "a backslash never continues a line; it is an escape only inside a String",
            _ => unreachable!("only closed punctuation reaches here"),
        };
        self.error_span(
            "closed-punctuation",
            Span::new(start, self.position),
            format_args!("{message}"),
        )?;
        self.emit(TokenKind::Error, start)
    }

    fn invalid_character(&mut self, start: u32, character: char) -> Result<(), CompilerError> {
        self.meter.work(1)?;
        if character.is_control() {
            self.error_span(
                "invalid-character",
                Span::new(start, self.position),
                format_args!(
                    "the control character U+{:04X} is not part of Wizzy's syntax",
                    character as u32
                ),
            )?;
        } else {
            self.error_span(
                "invalid-character",
                Span::new(start, self.position),
                format_args!("`{character}` is not part of Wizzy's syntax"),
            )?;
        }
        self.emit(TokenKind::Error, start)
    }

    fn error_span(
        &mut self,
        code: &'static str,
        span: Span,
        message: std::fmt::Arguments<'_>,
    ) -> Result<(), CompilerError> {
        let diagnostic = self.diagnostic(code, span, message)?;
        self.push_diagnostic(diagnostic)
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
        let starts = self.sorted_line_starts(content_start, line_starts)?;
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
            self.error_span(
                "multiline-string-indent",
                Span::new(start, start + leading.max(1)),
                format_args!(
                    "every nonblank line in a triple-quoted string must begin with \
                     the closing delimiter's indentation"
                ),
            )?;
        }
        Ok(())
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

    // A level that writes `cell` still reads `var` as a binding, so the fix is the only change recovery needs.
    fn var_at_level(&mut self, start: u32) -> Result<(), CompilerError> {
        if after_selector(&self.tokens) {
            return self.emit(TokenKind::Var, start);
        }
        let span = Span::new(start, self.position);
        let mut diagnostic = self.diagnostic(
            "var-at-level",
            span,
            format_args!(
                "at language level `{}`, a mutable binding is written `cell`",
                self.level
            ),
        )?;
        let replacement = self.meter.copy_text("cell")?;
        self.meter.fixit(
            &mut diagnostic,
            &mut 0,
            format_args!("write `cell`"),
            [(span, replacement)],
            Applicability::MachineApplicable,
        )?;
        self.push_diagnostic(diagnostic)?;
        self.emit(TokenKind::Var, start)
    }

    fn refused_extra_text(
        &mut self,
        code: &'static str,
        span: Span,
        message: std::fmt::Arguments<'_>,
        fix: std::fmt::Arguments<'_>,
    ) -> Result<(), CompilerError> {
        let mut diagnostic = self.diagnostic(code, span, message)?;
        let mut fixit_capacity = 0;
        self.meter.fixit(
            &mut diagnostic,
            &mut fixit_capacity,
            fix,
            [(span, String::new())],
            Applicability::MachineApplicable,
        )?;
        self.push_diagnostic(diagnostic)
    }

    fn unicode_escape(&mut self, start: u32) -> Result<(), CompilerError> {
        self.bump()?;
        let from = self.position;
        while matches!(self.peek()?, Some(character) if character.is_ascii_hexdigit()) {
            self.bump()?;
        }
        let hex = &self.source[from as usize..self.position as usize];
        let digits = hex.len();
        let closed = self.peek()? == Some('}');
        if closed {
            self.bump()?;
        } else {
            // The brace belongs to this escape however it ends, or `"\u{41x}"` also reports a stray `}`.
            while matches!(self.peek()?, Some(character) if !matches!(character, '}' | '"' | '\n' | '\r'))
            {
                self.bump()?;
            }
            if self.peek()? == Some('}') {
                self.bump()?;
            }
        }
        if !closed || digits == 0 || digits > 6 {
            self.error_span(
                "invalid-escape",
                Span::new(start, self.position),
                format_args!("`\\u` escape must be \\u{{1 to 6 hex digits}}"),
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
            self.error_span(
                "invalid-escape",
                Span::new(start, self.position),
                format_args!(
                    "U+{uppercase} is not a character: the largest is U+10FFFF, and \
                     U+D800 to U+DFFF are halves of a surrogate pair"
                ),
            )?;
        }
        Ok(())
    }

    /// The brace of the innermost open hole.
    fn hole(&self) -> Option<u32> {
        self.stack.iter().rev().find_map(|frame| match frame {
            Frame::Hole { brace, .. } => Some(*brace),
            Frame::Str { .. } => None,
        })
    }

    /// A diagnostic inside a hole is a speculation until the parser keeps the hole.
    fn diagnostic(
        &self,
        code: &'static str,
        span: Span,
        message: std::fmt::Arguments<'_>,
    ) -> Result<Diagnostic, CompilerError> {
        if self.hole().is_none() {
            return self.meter.diagnostic(code, span, message);
        }
        self.meter.enter_speculation();
        let diagnostic = self.meter.diagnostic(code, span, message);
        self.meter.leave_speculation();
        diagnostic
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
        if let Some(brace) = self.hole() {
            let index =
                u32::try_from(self.diagnostics.len()).map_err(|_| self.meter.overflow_error())?;
            let made = next_len(self.meter, self.holes.len())?;
            self.meter
                .reserve_vec(&mut self.holes, &mut self.hole_capacity, made)?;
            self.holes.push((index, brace));
        }
        self.diagnostics.push(diagnostic);
        Ok(())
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

    /// How far past `raw` the opening quote of a raw string sits, if it does.
    fn raw_string_gap(&self) -> Result<Option<u32>, CompilerError> {
        let rest = self.rest();
        let gap = scan::indentation(self.meter, rest)?;
        Ok(scan::starts_with(self.meter, &rest[gap..], "\"")?.then_some(gap as u32))
    }

    /// `raw "text"`, where the prefix must touch its quote.
    fn raw_prefix_gap(&mut self, at: u32, gap: u32) -> Result<(), CompilerError> {
        self.refused_extra_text(
            "raw-prefix-touches-quote",
            Span::new(at, at + gap),
            format_args!("a raw string's `raw` touches its opening quote"),
            format_args!("remove the space"),
        )
    }

    /// A loop label, taken as trivia; a bare name after `break` is one only once that label was refused.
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
        while (self.position as usize) < stop {
            self.bump()?;
        }
        let span = Span::new(start, self.position);
        match jump.filter(|_| refers) {
            Some(kind) => self.error_span(
                "no-loop-labels",
                span,
                format_args!(
                    "`{}` takes no label: it applies to the nearest loop, and \
                     leaving an outer loop is a `return` from a function that \
                     holds the loops",
                    if kind == TokenKind::Break {
                        "break"
                    } else {
                        "continue"
                    }
                ),
            )?,
            None => self.error_span(
                "no-loop-labels",
                span,
                format_args!(
                    "Wizzy has no loop labels: `break` and `continue` apply to the \
                     nearest loop, and leaving an outer loop is a `return` from a \
                     function that holds the loops"
                ),
            )?,
        }
        self.emit(TokenKind::Comment, start)?;
        Ok(true)
    }

    /// `0x` and `0b` integers: every letter and digit after the prefix belongs to the literal.
    fn radix_number(&mut self, start: u32, prefix: char) -> Result<(), CompilerError> {
        self.bump()?;
        let (radix, what) = if prefix == 'x' {
            (16, "hexadecimal")
        } else {
            (2, "binary")
        };
        let mut digits = 0usize;
        while let Some(character @ ('a'..='z' | 'A'..='Z' | '0'..='9' | '_')) = self.peek()? {
            let at = self.position;
            self.bump()?;
            if character == '_' {
                continue;
            }
            if character.is_digit(radix) {
                digits += 1;
            } else {
                self.error_span(
                    "malformed-int-literal",
                    Span::new(at, self.position),
                    format_args!("`{character}` is not a {what} digit"),
                )?;
            }
        }
        if digits == 0 {
            self.error_span(
                "malformed-int-literal",
                Span::new(start, self.position),
                format_args!("`0{prefix}` needs at least one {what} digit after it"),
            )?;
        }
        self.emit(TokenKind::Int, start)
    }

    fn digits(&mut self) -> Result<(), CompilerError> {
        while matches!(self.peek()?, Some('0'..='9' | '_')) {
            self.bump()?;
        }
        Ok(())
    }

    /// Whether an `e` here starts an exponent: only when digits follow, optionally through one sign.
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

    fn format_spec(&mut self, start: u32) -> Result<(), CompilerError> {
        while !matches!(self.peek()?, None | Some('}' | '\n' | '\r' | '"')) {
            self.bump()?;
        }
        let closed = self.peek()? == Some('}');
        if !closed {
            self.error_span(
                "unterminated-format-spec",
                Span::new(start, self.position),
                format_args!("format spec is never closed by `}}`"),
            )?;
        }
        self.emit(TokenKind::FormatSpec, start)?;
        if !closed {
            self.emit(TokenKind::HoleRejected, self.position)?;
            self.stack.pop();
        }
        Ok(())
    }

    /// A spelling lexes as what it stands for, so the rest of the file reads as intended; only the parser knows where
    /// its fix is certain.
    fn refused_spelling(
        &mut self,
        start: u32,
        code: &'static str,
        message: std::fmt::Arguments<'_>,
        fix: std::fmt::Arguments<'_>,
        replacement: &str,
        stands_for: Option<TokenKind>,
    ) -> Result<(), CompilerError> {
        let span = Span::new(start, self.position);
        let mut diagnostic = self.diagnostic(code, span, message)?;
        let mut fixit_capacity = 0;
        let replacement = self.meter.copy_text(replacement)?;
        self.meter.fixit(
            &mut diagnostic,
            &mut fixit_capacity,
            fix,
            [(span, replacement)],
            Applicability::MaybeIncorrect,
        )?;
        self.push_diagnostic(diagnostic)?;
        self.emit(stands_for.unwrap_or(TokenKind::Error), start)
    }

    fn refused_doubled_sign(
        &mut self,
        start: u32,
        code: &'static str,
        message: std::fmt::Arguments<'_>,
        fix: std::fmt::Arguments<'_>,
        replacement: &str,
    ) -> Result<(), CompilerError> {
        self.bump()?;
        self.refused_spelling(start, code, message, fix, replacement, None)
    }

    fn name_end(&self, from: usize) -> Result<usize, CompilerError> {
        let bytes = self.source.as_bytes();
        let mut end = from;
        while bytes
            .get(end)
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        {
            self.meter.work(1)?;
            end += 1;
        }
        Ok(end)
    }

    fn attribute_arguments_end(&self, from: usize) -> Result<usize, CompilerError> {
        let bytes = self.source.as_bytes();
        let mut end = from;
        let mut depth = 0u32;
        while let Some(&byte) = bytes.get(end) {
            self.meter.work(1)?;
            match byte {
                b'\n' | b'\r' => break,
                b'(' | b'[' => depth += 1,
                b')' | b']' => depth -= 1,
                b'"' => {
                    end = self.attribute_string_end(end + 1)?;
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
        Ok(end)
    }

    fn sorted_line_starts(
        &self,
        content_start: u32,
        line_starts: &[u32],
    ) -> Result<Vec<u32>, CompilerError> {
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
        Ok(starts)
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
                .find(|character: char| !(character.is_ascii_alphanumeric() || character == '_'))
                .unwrap_or(text.len());
            self.meter.work(end as u64)?;
            if &text[..end] == name {
                return Ok(true);
            }
        }
        Ok(false)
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
        let end = self.name_end(at)?;
        Ok(matches!(
            keyword_at(&self.source[at..end], self.level),
            Some(TokenKind::For | TokenKind::While | TokenKind::Loop)
        ))
    }

    fn peek3(&self) -> Result<Option<char>, CompilerError> {
        scan::nth(self.meter, self.rest(), 2)
    }

    fn attribute_string_end(&self, from: usize) -> Result<usize, CompilerError> {
        let bytes = self.source.as_bytes();
        let mut end = from;
        while let Some(&inner) = bytes.get(end) {
            self.meter.work(1)?;
            match inner {
                b'\n' | b'\r' | b'"' => break,
                b'\\' => end += 1,
                _ => {}
            }
            end += 1;
        }
        Ok(end)
    }
}

pub(crate) fn lex_with<M: Budget>(
    source: &str,
    level: Level,
    meter: &M,
) -> Result<Lexed, CompilerError> {
    meter.poll()?;
    u32::try_from(source.len()).map_err(|_| meter.overflow_error())?;
    let lexed = Lexer {
        source,
        level,
        meter,
        token_capacity: 0,
        diagnostic_capacity: 0,
        stack_capacity: 0,
        position: 0,
        tokens: Vec::new(),
        diagnostics: Vec::new(),
        holes: Vec::new(),
        hole_capacity: 0,
        hole_parents: Vec::new(),
        parent_capacity: 0,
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

/// What a hidden character is and does; zero-width joiners stay out, since emoji and Persian need them.
pub(crate) fn hidden(character: char) -> Option<(&'static str, &'static str)> {
    const NOTHING: &str = "renders as nothing";
    match character {
        '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' => Some((
            "a bidirectional control character",
            "reorders the text around it",
        )),
        '\u{00AD}' => Some(("a soft hyphen", NOTHING)),
        '\u{200B}' => Some(("a zero-width space", NOTHING)),
        '\u{2060}' => Some(("a word joiner", NOTHING)),
        '\u{FEFF}' => Some(("a byte-order mark away from the start of the file", NOTHING)),
        '\u{2061}'..='\u{2064}' => Some(("an invisible operator", NOTHING)),
        // Viewers break the line here; the lexer never saw a newline ([ADR-0138]).
        '\u{2028}' => Some(("a line separator", "renders as a line break")),
        '\u{2029}' => Some(("a paragraph separator", "renders as a line break")),
        '\u{115F}' | '\u{1160}' | '\u{3164}' | '\u{FFA0}' => Some(("a Hangul filler", NOTHING)),
        _ => None,
    }
}
