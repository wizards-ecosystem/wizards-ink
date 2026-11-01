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

struct Lexer<'source, 'meter, 'db> {
    meter: &'meter PhaseMeter<'db>,
    token_capacity: u64,
    diagnostic_capacity: u64,
    stack_capacity: u64,
    source: &'source str,
    position: u32,
    tokens: Vec<Token>,
    diagnostics: Vec<Diagnostic>,
    stack: Vec<Frame>,
}

impl<'source> Lexer<'source, '_, '_> {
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
                            format_args!("string literal is never closed"),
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
        self.emit_at(TokenKind::Eof, self.position)?;
        self.meter.nodes(1)?;
        Ok(Lexed {
            tokens: self.tokens,
            diagnostics: self.diagnostics,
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

    fn error_here(
        &mut self,
        code: &'static str,
        message: std::fmt::Arguments<'_>,
    ) -> Result<(), CompilerError> {
        self.error_span(code, Span::new(self.position, self.position), message)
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
            self.emit_at(kind, self.position)?;
            self.stack.pop();
        }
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
                    self.error_here(
                        "unterminated-string",
                        format_args!("string literal is never closed"),
                    )?;
                    self.reject_string_owners(true)?;
                    return Ok(());
                }
                Some('\r' | '\n') if !multiline => {
                    self.flush_text(start)?;
                    self.error_here(
                        "unterminated-string",
                        format_args!("string literal is never closed"),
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
                    return Ok(());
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
                    let brace = self.position;
                    self.bump()?;
                    self.emit(TokenKind::HoleOpen, brace)?;
                    self.reserve_frame()?;
                    self.stack.push(Frame::Hole { nesting: 0 });
                    return Ok(());
                }
                Some('}') if !raw => {
                    let brace = self.position;
                    self.bump()?;
                    self.error_span(
                        "stray-brace",
                        Span::new(brace, self.position),
                        format_args!("lone `}}` in a string: write `}}}}` for a literal brace"),
                    )?;
                }
                // A string whose opening quote was escaped closes on an
                // escaped quote too: the author escaped both, and reading the
                // second as text leaves the rest of the file inside a string.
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
                    if hidden(character).is_some() {
                        self.hidden_character(
                            at,
                            character,
                            if raw { Hides::RawText } else { Hides::Text },
                        )?;
                    }
                }
            }
        }
    }

    fn normal_token(&mut self) -> Result<(), CompilerError> {
        let start = self.position;
        let character = self.bump()?.expect("normal_token called at eof");

        match character {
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
                    if character == '(' {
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
                    if character == ')' {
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
                    let span = Span::new(start, self.position);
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
                    let span = Span::new(start, self.position);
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
                    let span = Span::new(start, self.position);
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
                    Span::new(start, self.position),
                    format_args!(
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
                let span = Span::new(start, self.position);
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
                    content_start: self.position,
                    line_starts: Vec::new(),
                    line_capacity: 0,
                });
            }
            '^' => self.emit(TokenKind::Caret, start)?,
            '~' => self.emit(TokenKind::Tilde, start)?,
            '\'' if self.quoted_label(start)? => {}
            '@' | '#' if self.attribute(start, character)? => {}
            '@' | '#' | '$' | '\'' | '`' | '\\' => {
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
                    '\\' => {
                        "a backslash never continues a line; it is an escape only inside a String"
                    }
                    _ => unreachable!(),
                };
                self.error_span(
                    "closed-punctuation",
                    Span::new(start, self.position),
                    format_args!("{message}"),
                )?;
                self.emit(TokenKind::Error, start)?;
            }
            _ if hidden(character).is_some() => {
                self.hidden_character(start, character, Hides::Code)?;
                self.emit(TokenKind::Error, start)?;
            }
            _ => {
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
                self.emit(TokenKind::Error, start)?;
            }
        }
        Ok(())
    }

    fn emit_at(&mut self, kind: TokenKind, at: u32) -> Result<(), CompilerError> {
        self.emit(kind, at)
    }

    fn peek(&self) -> Result<Option<char>, CompilerError> {
        scan::nth(self.meter, self.rest(), 0)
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

    fn peek2(&self) -> Result<Option<char>, CompilerError> {
        scan::nth(self.meter, self.rest(), 1)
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

    fn escape(&mut self) -> Result<(), CompilerError> {
        let start = self.position;
        self.bump()?;
        match self.bump()? {
            Some('n' | 't' | 'r' | '0' | '\\' | '"') => {}
            Some('u') if self.peek()? == Some('{') => {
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
                    // The brace this escape opened belongs to it however it
                    // ends, and leaving it behind made one mistake into two:
                    // `"\u{41x}"` reported the escape and then the `}` as a
                    // stray brace.
                    while matches!(self.peek()?, Some(character) if character != '}' && character != '"' && character != '\n')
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
                    // Only the digit count was checked, so a surrogate or a
                    // value above the last scalar lexed clean and then vanished
                    // from the string during lowering: `"\u{D800}"` and
                    // `"\u{110000}"` both ran and printed nothing at all.
                    self.error_span(
                        "invalid-escape",
                        Span::new(start, self.position),
                        format_args!(
                            "U+{} is not a character: the largest is U+10FFFF, and \
                             U+D800 to U+DFFF are halves of a surrogate pair",
                            uppercase
                        ),
                    )?;
                }
            }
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
        hides: Hides,
    ) -> Result<(), CompilerError> {
        let (what, does) = hidden(character).expect("only called on a hidden character");
        let span = Span::new(start, self.position);
        self.meter.work(1)?;
        let escape = self
            .meter
            .format_text(format_args!("\\u{{{:X}}}", character as u32))?;
        self.meter.work(1)?;
        let mut diagnostic = self.meter.diagnostic(
            "hidden-character",
            span,
            format_args!(
                "U+{:04X} is {what}, which {does}: the source reads differently from how it lexes",
                character as u32
            ),
        )?;
        let mut fixit_capacity = 0;
        match hides {
            Hides::Text => {
                self.meter.work(1)?;
                self.meter.fixit(
                    &mut diagnostic,
                    &mut fixit_capacity,
                    format_args!("write it as `\\u{{{:X}}}`", character as u32),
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

    fn comment(&mut self, start: u32) -> Result<(), CompilerError> {
        self.bump()?;
        let doc = self.peek()? == Some('/') && self.peek2()? != Some('/');
        while let Some(character) = self.peek()?
            && !matches!(character, '\n' | '\r')
        {
            let at = self.position;
            self.bump()?;
            if hidden(character).is_some() {
                self.hidden_character(at, character, Hides::Comment)?;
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
        let span = Span::new(start, self.position);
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
                Some(len) => (self.position + len, true),
                None => {
                    self.error_span(
                        "multiline-string-opener",
                        Span::new(start, self.position), format_args!("a triple-quoted string starts its content on the next line: put a newline after `\"\"\"`"),
                    )?;
                    (self.position, false)
                }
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

    fn ident(&mut self, start: u32) -> Result<(), CompilerError> {
        while matches!(self.peek()?, Some('a'..='z' | 'A'..='Z' | '0'..='9' | '_')) {
            self.bump()?;
        }
        let text = Span::new(start, self.position).text(self.source);
        // `raw` is an ordinary name everywhere except touching a quote, so
        // nothing loses the name and the prefix needs no keyword.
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
            self.open_string(start, false, true)?;
            return Ok(());
        }
        self.meter.lookup(text.len() as u64)?;
        match keyword(text) {
            Some(kind) => self.emit(kind, start)?,
            None if self.loop_label(start, self.position as usize, false)? => {}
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
            self.emit_at(TokenKind::HoleRejected, self.position)?;
            self.stack.pop();
        }
        Ok(())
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
        let mut end = from;
        while bytes
            .get(end)
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        {
            self.meter.work(1)?;
            end += 1;
        }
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
            while bytes
                .get(end)
                .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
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
            while let Some(&byte) = bytes.get(end) {
                self.meter.work(1)?;
                match byte {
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
        while (self.position as usize) < end {
            self.bump()?;
        }
        let shape = if character == '@' { "`@`" } else { "`#[...]`" };
        self.error_span(
            "closed-punctuation",
            Span::new(start, self.position),
            format_args!(
                "Wizzy has no attributes: diagnostics are answered in code, not suppressed with {shape}"
            ),
        )?;
        self.emit(TokenKind::Error, start)?;
        Ok(true)
    }

    fn digits(&mut self) -> Result<(), CompilerError> {
        while matches!(self.peek()?, Some('0'..='9' | '_')) {
            self.bump()?;
        }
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
        while (self.position as usize) < stop {
            self.bump()?;
        }
        let span = Span::new(start, self.position);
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
        let bytes = self.source.as_bytes();
        let mut end = at;
        while bytes
            .get(end)
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        {
            self.meter.work(1)?;
            end += 1;
        }
        Ok(matches!(
            keyword(&self.source[at..end]),
            Some(TokenKind::For | TokenKind::While | TokenKind::Loop)
        ))
    }

    fn peek3(&self) -> Result<Option<char>, CompilerError> {
        scan::nth(self.meter, self.rest(), 2)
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
        position: 0,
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

/// What a hidden character is and what it does to the text around it.
///
/// The bidirectional set is the nine controls of CVE-2021-42574. The zero-width
/// joiner and non-joiner are deliberately absent: an emoji sequence and a
/// Persian word are written with them.
fn hidden(character: char) -> Option<(&'static str, &'static str)> {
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
        // ADR-0138: viewers break the line here; the lexer never saw a newline.
        '\u{2028}' => Some(("a line separator", "renders as a line break")),
        '\u{2029}' => Some(("a paragraph separator", "renders as a line break")),
        '\u{115F}' | '\u{1160}' | '\u{3164}' | '\u{FFA0}' => Some(("a Hangul filler", NOTHING)),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
