use super::driver::{Rule, Step, Work};
use super::*;

pub(super) struct Chain {
    left: MarkClosed,
    min_power: u8,
    left_comparison: Option<TokenKind>,
    depth: u32,
    refused: Option<MarkOpened>,
}

pub(super) enum Frame {
    Atom,
    AfterAtom(u8),
    Chain(Chain),
    AfterSuffix {
        chain: Chain,
        mark: Option<MarkOpened>,
        kind: NodeKind,
        comparison: Option<TokenKind>,
    },
}

impl Parser<'_, '_, '_> {
    pub(super) fn expression_step(
        &mut self,
        frame: Frame,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
        match frame {
            Frame::Atom => self.expression_atom(work)?,
            Frame::AfterAtom(min_power) => work.push(Step::Expression(Frame::Chain(Chain {
                left: work.closed()?,
                min_power,
                left_comparison: None,
                depth: self.depth,
                refused: None,
            })))?,
            Frame::AfterSuffix {
                mut chain,
                mark,
                kind,
                comparison,
            } => {
                if let Some(mark) = mark {
                    chain.left = self.close(mark, kind)?;
                }
                chain.left_comparison = comparison;
                work.push(Step::Expression(Frame::Chain(chain)))?;
            }
            Frame::Chain(chain) => self.expression_chain(chain, work)?,
        }
        Ok(())
    }

    fn expression_atom(&mut self, work: &mut Work<'_, '_>) -> Result<(), CompilerError> {
        match self.nth(0)? {
            T::Ident
                if self.text_is(self.current_text()?, "not")?
                    && starts_word_operand(self.nth(1)?) =>
            {
                let mark = self.open()?;
                let span = self.current_span()?;
                self.advance()?;
                let operand = self.current_span()?;
                self.word_operator(span, "!", Span::new(span.start, operand.start))?;
                work.schedule([
                    Step::Parse(Rule::Expression(PREFIX_POWER)),
                    Step::Close(mark, UnaryExpr),
                ])?;
            }
            T::Amp if self.raw_pointer_ahead()? => {
                let mark = self.open()?;
                self.err_here(
                    "no-pointers",
                    format_args!("Wizzy has no raw pointer expressions: pass a value itself, or pass `&name` to a parameter declared `inout`"),
                )?;
                self.advance()?;
                self.advance()?;
                self.advance()?;
                work.schedule([
                    Step::Parse(Rule::Expression(PREFIX_POWER)),
                    Step::Close(mark, UnaryExpr),
                ])?;
            }
            T::Star => {
                let mark = self.open()?;
                self.err_here(
                    "no-pointers",
                    format_args!("Wizzy has no pointers to dereference: a name holds its value, and a function that changes its caller's value takes it `inout`"),
                )?;
                self.advance()?;
                work.schedule([
                    Step::Parse(Rule::Expression(PREFIX_POWER)),
                    Step::Close(mark, UnaryExpr),
                ])?;
            }
            T::Loop | T::While | T::For => {
                let mark = self.open()?;
                self.err_here(
                    "no-loop-values",
                    format_args!("a loop is a statement and has no value: assign a `var` declared before the loop, or `return` the value from a function that holds the loop"),
                )?;
                work.schedule([Step::Parse(Rule::Statement), Step::Close(mark, ErrorTree)])?;
            }
            T::Int | T::Float | T::True | T::False | T::Ident | T::Hole => {
                let kind = match self.nth(0)? {
                    T::Ident => NameExpr,
                    T::Hole => HoleExpr,
                    _ => LiteralExpr,
                };
                let mark = self.open()?;
                self.advance()?;
                work.emit(self.close(mark, kind)?)?;
            }
            T::Question => work.emit(self.advance_with_error(
                "bare-question",
                format_args!(
                    "`?` marks an optional type; in an expression use `??`, `?.`, or prefix `try`"
                ),
            )?)?,
            T::StringOpen => work.push(Step::Parse(Rule::String))?,
            T::LParen => work.push(Step::Literal(literals::Frame::Parenthesized))?,
            T::LBracket => work.push(Step::Literal(literals::Frame::Collection))?,
            T::LBrace => work.push(Step::Parse(Rule::Block))?,
            T::If => work.push(Step::Control(controls::Frame::If))?,
            T::Match => work.push(Step::Control(controls::Frame::Match))?,
            T::Fn => work.push(Step::Control(controls::Frame::Closure))?,
            T::Try | T::Spawn => {
                let kind = if self.at(T::Try)? { TryExpr } else { SpawnExpr };
                let mark = self.open()?;
                self.advance()?;
                work.push(Step::Close(mark, kind))?;
                if self.at(T::Newline)? || self.at_eof()? {
                    if kind == TryExpr {
                        self.err_here(
                            "try-newline",
                            format_args!("`try` needs its operand on the same line"),
                        )?;
                    } else {
                        self.err_here(
                            "spawn-newline",
                            format_args!("`spawn` needs its expression on the same line"),
                        )?;
                    }
                } else {
                    work.push(Step::Parse(Rule::Expression(if kind == TryExpr {
                        PREFIX_POWER
                    } else {
                        0
                    })))?;
                }
            }
            T::Scope => {
                let mark = self.open()?;
                self.advance()?;
                if self.at(T::Reserved)? && self.text_is(self.current_text()?, "deterministic")? {
                    self.advance()?;
                }
                work.schedule([Step::Parse(Rule::Block), Step::Close(mark, ScopeExpr)])?;
            }
            T::Minus | T::Bang | T::Tilde => {
                let mark = self.open()?;
                if !self.flush_right()? {
                    let operator = self.current_text()?;
                    self.err_here(
                        "prefix-spacing",
                        format_args!("prefix `{operator}` must be flush against its operand"),
                    )?;
                }
                self.advance()?;
                work.schedule([
                    Step::Parse(Rule::Expression(PREFIX_POWER)),
                    Step::Close(mark, UnaryExpr),
                ])?;
            }
            T::Reserved | T::Opaque | T::Interface | T::Conform => {
                let text = self.current_text()?;
                let diagnostic = self.reserved_diagnostic()?;
                self.push_diagnostic(diagnostic)?;
                let mark = self.open()?;
                self.advance()?;
                if (self.text_is(text, "defer")? || self.text_is(text, "unsafe")?)
                    && !self.at(T::Newline)?
                    && !self.at(T::RBrace)?
                    && !self.at_eof()?
                {
                    work.schedule([
                        Step::Parse(Rule::Expression(PREFIX_POWER)),
                        Step::Close(mark, ErrorTree),
                    ])?;
                } else {
                    work.emit(self.close(
                        mark,
                        if self.text_is(text, "do")? {
                            ErrorTree
                        } else {
                            NameExpr
                        },
                    )?)?;
                }
            }
            T::Return | T::Break | T::Continue => {
                work.push(Step::Statement(statements::Frame::Jump))?
            }
            _ => work.emit(self.advance_with_error(
                "expected-expression",
                format_args!("expected an expression"),
            )?)?,
        }
        Ok(())
    }

    fn expression_chain(
        &mut self,
        mut chain: Chain,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
        if chain.refused.is_none() && self.depth >= MAX_NESTING {
            self.too_deep()?;
            chain.refused = Some(self.open_before(chain.left)?);
            self.depth = chain.depth;
        }
        if self.newlines_significant {
            if self.at(T::Newline)? {
                if self.continues_past_newlines()? {
                    self.skip_newlines()?;
                } else {
                    self.finish_chain(chain, work)?;
                    return Ok(());
                }
            }
        } else {
            self.skip_newlines()?;
        }
        let token = self.nth(0)?;
        match token {
            T::Dot | T::QuestionDot if POSTFIX_POWER >= chain.min_power => {
                let mark = self.chain_mark(&chain, true)?;
                self.advance()?;
                self.skip_newlines()?;
                self.member_name()?;
                work.push(Step::Expression(Frame::AfterSuffix {
                    chain,
                    mark,
                    kind: FieldExpr,
                    comparison: None,
                }))?;
            }
            T::LParen if POSTFIX_POWER >= chain.min_power => {
                let mark = self.chain_mark(&chain, true)?;
                work.schedule([
                    Step::Literal(literals::Frame::Arguments),
                    Step::Expression(Frame::AfterSuffix {
                        chain,
                        mark,
                        kind: CallExpr,
                        comparison: None,
                    }),
                ])?;
            }
            T::Lt if POSTFIX_POWER >= chain.min_power && self.type_application_ahead()? => {
                let mark = self.chain_mark(&chain, true)?;
                work.schedule([
                    Step::Parse(Rule::TypeArguments),
                    Step::Literal(literals::Frame::Arguments),
                    Step::Expression(Frame::AfterSuffix {
                        chain,
                        mark,
                        kind: CallExpr,
                        comparison: None,
                    }),
                ])?;
            }
            T::LBracket if POSTFIX_POWER >= chain.min_power => {
                let mark = self.chain_mark(&chain, true)?;
                self.advance()?;
                let saved = self.set_newlines(false)?;
                self.skip_newlines()?;
                work.schedule([
                    Step::Parse(Rule::Expression(0)),
                    Step::SkipNewlines,
                    Step::Expect(T::RBracket),
                    Step::RestoreNewlines(saved),
                    Step::Expression(Frame::AfterSuffix {
                        chain,
                        mark,
                        kind: IndexExpr,
                        comparison: None,
                    }),
                ])?;
            }
            T::Question => {
                self.err_here(
                    "bare-question",format_args!("`?` marks an optional type; in an expression use `??`, `?.`, or prefix `try`"),
                )?;
                let mark = self.chain_mark(&chain, false)?;
                self.advance()?;
                work.push(Step::Expression(Frame::AfterSuffix {
                    chain,
                    mark,
                    kind: ErrorTree,
                    comparison: None,
                }))?;
                if !self.at_eof()? && !is_closer(self.nth(0)?) {
                    work.push(Step::Parse(Rule::Expression(0)))?;
                }
            }
            _ => {
                if matches!(token, T::Amp | T::Pipe)
                    && self.nth(1)? == T::Eq
                    && self.flush_right()?
                {
                    if chain.min_power > 0 {
                        self.finish_chain(chain, work)?;
                        return Ok(());
                    }
                    let mark = self.chain_mark(&chain, true)?;
                    let start = self.current_span()?.start;
                    self.advance()?;
                    let span = Span::new(start, self.current_span()?.end);
                    self.advance()?;
                    let operator = if token == T::Amp { "&" } else { "|" };
                    let diagnostic = self.meter.diagnostic(
                        "no-bit-assignment",
                        span,
                        format_args!(
                            "Wizzy has no compound bit assignment `{operator}=`: \
                             for a mutable name, write `name = name {operator} value`"
                        ),
                    )?;
                    self.push_diagnostic(diagnostic)?;
                    self.skip_newlines()?;
                    work.schedule([
                        Step::Parse(Rule::Expression(0)),
                        Step::Expression(Frame::AfterSuffix {
                            chain,
                            mark,
                            kind: BinaryExpr,
                            comparison: None,
                        }),
                    ])?;
                    return Ok(());
                }
                if token == T::Gt && self.nth(1)? == T::Gt && self.flush_right()? {
                    let (left, right) = SHIFT_POWER;
                    if left < chain.min_power {
                        self.finish_chain(chain, work)?;
                        return Ok(());
                    }
                    let mark = self.chain_mark(&chain, true)?;
                    self.advance()?;
                    self.advance()?;
                    self.skip_newlines()?;
                    work.schedule([
                        Step::Parse(Rule::Expression(right)),
                        Step::Expression(Frame::AfterSuffix {
                            chain,
                            mark,
                            kind: BinaryExpr,
                            comparison: None,
                        }),
                    ])?;
                    return Ok(());
                }
                let word = match token {
                    T::Ident if self.text_is(self.current_text()?, "and")? => {
                        Some((T::AmpAmp, "&&"))
                    }
                    T::Ident if self.text_is(self.current_text()?, "or")? => {
                        Some((T::PipePipe, "||"))
                    }
                    _ => None,
                };
                let Some((left, right)) = infix_power(word.map_or(token, |(kind, _)| kind)) else {
                    self.finish_chain(chain, work)?;
                    return Ok(());
                };
                if left < chain.min_power {
                    self.finish_chain(chain, work)?;
                    return Ok(());
                }
                if let Some((_, canonical)) = word {
                    let span = self.current_span()?;
                    self.word_operator(span, canonical, span)?;
                }
                if is_comparison(token)
                    && let Some(previous) = chain.left_comparison
                    && !(ordering_direction(previous).is_some()
                        && ordering_direction(previous) == ordering_direction(token))
                {
                    self.err_here(
                        "comparison-chain",
                        format_args!(
                            "comparisons chain in one direction only, `a < b <= c` or \
                             `a > b >= c`: join any other pair with `&&`"
                        ),
                    )?;
                }
                if token == T::Minus && !self.flush_left()? && self.flush_right()? {
                    self.err_here(
                        "ambiguous-minus",
                        format_args!(
                            "`-` flush against its right operand only reads as negation: \
                             write `a - b` for subtraction, or start a new line"
                        ),
                    )?;
                }
                let mark = self.chain_mark(&chain, true)?;
                self.advance()?;
                self.skip_newlines()?;
                let kind = if matches!(token, T::DotDot | T::DotDotEq) {
                    RangeExpr
                } else {
                    BinaryExpr
                };
                work.schedule([
                    Step::Parse(Rule::Expression(right)),
                    Step::Expression(Frame::AfterSuffix {
                        chain,
                        mark,
                        kind,
                        comparison: is_comparison(token).then_some(token),
                    }),
                ])?;
            }
        }
        Ok(())
    }

    fn finish_chain(&mut self, chain: Chain, work: &mut Work<'_, '_>) -> Result<(), CompilerError> {
        work.emit(match chain.refused {
            Some(mark) => self.close(mark, ErrorTree)?,
            None => chain.left,
        })?;
        Ok(())
    }

    fn chain_mark(
        &mut self,
        chain: &Chain,
        count: bool,
    ) -> Result<Option<MarkOpened>, CompilerError> {
        if chain.refused.is_some() {
            return Ok(None);
        }
        self.depth += u32::from(count);
        Ok(Some(self.open_before(chain.left)?))
    }
}
