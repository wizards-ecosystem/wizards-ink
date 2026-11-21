use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::diagnostics::Applicability;
use crate::span::Span;
use crate::syntax::kind::NodeKind;
use crate::syntax::kind::NodeKind::{
    BinaryExpr, CallExpr, ErrorTree, FieldExpr, HoleExpr, IndexExpr, LiteralExpr, NameExpr,
    RangeExpr, ScopeExpr, SpawnExpr, SuperviseExpr, TryExpr, UnaryExpr,
};
use crate::syntax::token::TokenKind;

use super::driver::{Rule, Step, Work};
use super::{
    MAX_NESTING, MarkClosed, MarkOpened, PREFIX_POWER, Parser, SHIFT_POWER, T, continues_before,
    controls, infix_power, is_closer, literals, statements,
};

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

    /// Whether the current `<...>(` is a call suffix, read speculatively with the type parser; every mutation is restored.
    pub(super) fn type_application_ahead(&mut self) -> Result<bool, CompilerError> {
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

        self.meter.enter_speculation();
        let parsed = self.parse_rule(Rule::TypeArguments);
        self.meter.leave_speculation();
        parsed?;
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

    pub(super) fn raw_pointer_ahead(&self) -> Result<bool, CompilerError> {
        Ok(self.nth(1)? == T::Ident
            && self.spelled(self.text_at(1)?, "raw")?
            && self.nth(2)? == T::Ident
            && (self.spelled(self.text_at(2)?, "const")?
                || self.spelled(self.text_at(2)?, "mut")?))
    }

    fn expression_atom(&mut self, work: &mut Work<'_, '_>) -> Result<(), CompilerError> {
        match self.nth(0)? {
            T::Ident
                if self.spelled(self.current_text()?, "not")?
                    && starts_word_operand(self.nth(1)?) =>
            {
                self.not_word(work)?;
            }
            T::Amp if self.raw_pointer_ahead()? => self.raw_pointer_expression(work)?,
            T::Star => self.dereference(work)?,
            T::Loop | T::While | T::For => self.loop_as_value(work)?,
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
            T::Try | T::Spawn => self.try_or_spawn(work)?,
            T::Scope => {
                let mark = self.open()?;
                self.advance()?;
                work.schedule([Step::Parse(Rule::Block), Step::Close(mark, ScopeExpr)])?;
            }
            T::Supervise => {
                let mark = self.open()?;
                self.advance()?;
                if self.at(T::LBrace)? {
                    work.schedule([Step::Parse(Rule::Block), Step::Close(mark, SuperviseExpr)])?;
                } else {
                    work.schedule([
                        Step::Parse(Rule::Expression(0)),
                        Step::Parse(Rule::Block),
                        Step::Close(mark, SuperviseExpr),
                    ])?;
                }
            }
            T::Minus | T::Bang | T::Tilde => self.prefix_operator(work)?,
            T::Reserved | T::Opaque | T::Interface | T::Conform => {
                self.reserved_expression(work)?;
            }
            T::Return | T::Break | T::Continue => {
                work.push(Step::Statement(statements::Frame::Jump))?;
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
                    return self.finish_chain(chain, work);
                }
            }
        } else {
            self.skip_newlines()?;
        }
        let token = self.nth(0)?;
        match token {
            T::Dot | T::QuestionDot => {
                let mark = self.chain_mark(&chain, true)?;
                if self.nth(1)? == T::Ident {
                    self.path_colons()?;
                }
                self.advance()?;
                self.skip_newlines()?;
                self.member_name()?;
                work.push(after_suffix(chain, mark, FieldExpr))?;
            }
            T::LParen => {
                let mark = self.chain_mark(&chain, true)?;
                work.schedule([
                    Step::Literal(literals::Frame::Arguments),
                    after_suffix(chain, mark, CallExpr),
                ])?;
            }
            T::Lt if self.type_application_ahead()? => {
                let mark = self.chain_mark(&chain, true)?;
                work.schedule([
                    Step::Parse(Rule::TypeArguments),
                    Step::Literal(literals::Frame::Arguments),
                    after_suffix(chain, mark, CallExpr),
                ])?;
            }
            T::LBracket => self.index_suffix(chain, work)?,
            T::Question => self.question_suffix(chain, work)?,
            _ => self.infix_operator(chain, token, work)?,
        }
        Ok(())
    }

    fn not_word(&mut self, work: &mut Work<'_, '_>) -> Result<(), CompilerError> {
        let mark = self.open()?;
        let span = self.current_span()?;
        self.advance()?;
        let operand = self.current_span()?;
        self.word_operator(span, "!", Span::new(span.start, operand.start))?;
        Self::unary_operand(mark, work)
    }

    fn raw_pointer_expression(&mut self, work: &mut Work<'_, '_>) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.error_here(
            "no-pointers",
            format_args!(
                "Wizzy has no raw pointer expressions: pass a value itself, or \
                 pass `&name` to a parameter declared `inout`"
            ),
        )?;
        self.advance()?;
        self.advance()?;
        self.advance()?;
        Self::unary_operand(mark, work)
    }

    fn dereference(&mut self, work: &mut Work<'_, '_>) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.error_here(
            "no-pointers",
            format_args!(
                "Wizzy has no pointers to dereference: a name holds its value, \
                 and a function that changes its caller's value takes it \
                 `inout`"
            ),
        )?;
        self.advance()?;
        Self::unary_operand(mark, work)
    }

    fn loop_as_value(&mut self, work: &mut Work<'_, '_>) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.error_here(
            "no-loop-values",
            format_args!(
                "a loop is a statement and has no value: assign a `var` \
                 declared before the loop, or `return` the value from a \
                 function that holds the loop"
            ),
        )?;
        work.schedule([Step::Parse(Rule::Statement), Step::Close(mark, ErrorTree)])
    }

    fn try_or_spawn(&mut self, work: &mut Work<'_, '_>) -> Result<(), CompilerError> {
        let kind = if self.at(T::Try)? { TryExpr } else { SpawnExpr };
        let mark = self.open()?;
        self.advance()?;
        work.push(Step::Close(mark, kind))?;
        if self.at(T::Newline)? || self.at_eof()? {
            if kind == TryExpr {
                self.error_here(
                    "try-newline",
                    format_args!("`try` needs its operand on the same line"),
                )?;
            } else {
                self.error_here(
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
        Ok(())
    }

    fn prefix_operator(&mut self, work: &mut Work<'_, '_>) -> Result<(), CompilerError> {
        let mark = self.open()?;
        if !self.flush_right()? {
            let operator = self.current_text()?;
            self.error_here(
                "prefix-spacing",
                format_args!("prefix `{operator}` must be flush against its operand"),
            )?;
        }
        self.advance()?;
        Self::unary_operand(mark, work)
    }

    fn reserved_expression(&mut self, work: &mut Work<'_, '_>) -> Result<(), CompilerError> {
        let text = self.current_text()?;
        let diagnostic = self.reserved_diagnostic()?;
        self.push_diagnostic(diagnostic)?;
        let mark = self.open()?;
        self.advance()?;
        if (self.spelled(text, "defer")? || self.spelled(text, "unsafe")?)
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
                if self.spelled(text, "do")? {
                    ErrorTree
                } else {
                    NameExpr
                },
            )?)?;
        }
        Ok(())
    }

    fn continues_past_newlines(&self) -> Result<bool, CompilerError> {
        let mut ahead = 0;
        while self.nth(ahead)? == T::Newline {
            ahead += 1;
        }
        let kind = self.nth(ahead)?;
        if kind == T::Ident {
            let word = self.text_at(ahead)?;
            if (self.spelled(word, "and")? || self.spelled(word, "or")?)
                && starts_word_operand(self.nth(ahead + 1)?)
            {
                return Ok(true);
            }
        }
        Ok(continues_before(kind, self.flush_right_at(ahead)?))
    }

    fn finish_chain(&mut self, chain: Chain, work: &mut Work<'_, '_>) -> Result<(), CompilerError> {
        work.emit(match chain.refused {
            Some(mark) => self.close(mark, ErrorTree)?,
            None => chain.left,
        })
    }

    fn chain_mark(
        &mut self,
        chain: &Chain,
        deepens: bool,
    ) -> Result<Option<MarkOpened>, CompilerError> {
        if chain.refused.is_some() {
            return Ok(None);
        }
        self.depth += u32::from(deepens);
        Ok(Some(self.open_before(chain.left)?))
    }

    fn member_name(&mut self) -> Result<(), CompilerError> {
        if self.at(T::Var)? || self.at(T::Spawn)? {
            self.advance()?;
        } else {
            self.expect(T::Ident)?;
        }
        Ok(())
    }

    fn index_suffix(&mut self, chain: Chain, work: &mut Work<'_, '_>) -> Result<(), CompilerError> {
        let mark = self.chain_mark(&chain, true)?;
        self.advance()?;
        let saved = self.set_newlines(false)?;
        self.skip_newlines()?;
        work.schedule([
            Step::Parse(Rule::Expression(0)),
            Step::SkipNewlines,
            Step::Expect(T::RBracket),
            Step::RestoreNewlines(saved),
            after_suffix(chain, mark, IndexExpr),
        ])
    }

    fn question_suffix(
        &mut self,
        chain: Chain,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
        self.error_here(
            "bare-question",
            format_args!(
                "`?` marks an optional type; in an expression use `??`, `?.`, or prefix `try`"
            ),
        )?;
        let mark = self.chain_mark(&chain, false)?;
        self.advance()?;
        work.push(after_suffix(chain, mark, ErrorTree))?;
        if !self.at_eof()? && !is_closer(self.nth(0)?) {
            work.push(Step::Parse(Rule::Expression(0)))?;
        }
        Ok(())
    }

    fn infix_operator(
        &mut self,
        chain: Chain,
        token: TokenKind,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
        if matches!(token, T::Amp | T::Pipe) && self.nth(1)? == T::Eq && self.flush_right()? {
            return self.bit_assignment(chain, token, work);
        }
        if token == T::Gt && self.nth(1)? == T::Gt && self.flush_right()? {
            return self.flush_right_shift(chain, work);
        }
        let word = match token {
            T::Ident if self.spelled(self.current_text()?, "and")? => Some((T::AmpAmp, "&&")),
            T::Ident if self.spelled(self.current_text()?, "or")? => Some((T::PipePipe, "||")),
            _ => None,
        };
        let Some((left, right)) = infix_power(word.map_or(token, |(kind, _)| kind)) else {
            return self.finish_chain(chain, work);
        };
        if left < chain.min_power {
            return self.finish_chain(chain, work);
        }
        if let Some((_, canonical)) = word {
            let span = self.current_span()?;
            self.word_operator(span, canonical, span)?;
        }
        self.check_infix_operator(&chain, token)?;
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
        ])
    }

    /// `and`, `or` or `not`, names everywhere else, refused only where they read as the operator.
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
                "Wizzy writes `{text}` as `{canonical}`: the boolean operators \
                 are `&&`, `||` and `!`"
            ),
        )?;
        let replacement = self.meter.copy_text(canonical)?;
        // `not a == b` groups as `(not a) == b` here, unlike Python, so only the infix words are rewritten unattended.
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

    fn unary_operand(mark: MarkOpened, work: &mut Work<'_, '_>) -> Result<(), CompilerError> {
        work.schedule([
            Step::Parse(Rule::Expression(PREFIX_POWER)),
            Step::Close(mark, UnaryExpr),
        ])
    }

    fn bit_assignment(
        &mut self,
        chain: Chain,
        token: TokenKind,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
        if chain.min_power > 0 {
            return self.finish_chain(chain, work);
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
            after_suffix(chain, mark, BinaryExpr),
        ])
    }

    fn flush_right_shift(
        &mut self,
        chain: Chain,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
        let (left, right) = SHIFT_POWER;
        if left < chain.min_power {
            return self.finish_chain(chain, work);
        }
        let mark = self.chain_mark(&chain, true)?;
        self.advance()?;
        self.advance()?;
        self.skip_newlines()?;
        work.schedule([
            Step::Parse(Rule::Expression(right)),
            after_suffix(chain, mark, BinaryExpr),
        ])
    }

    fn check_infix_operator(
        &mut self,
        chain: &Chain,
        token: TokenKind,
    ) -> Result<(), CompilerError> {
        if is_comparison(token)
            && let Some(previous) = chain.left_comparison
            && !(ordering_direction(previous).is_some()
                && ordering_direction(previous) == ordering_direction(token))
        {
            self.error_here(
                "comparison-chain",
                format_args!(
                    "comparisons chain in one direction only, `a < b <= c` or \
                     `a > b >= c`: join any other pair with `&&`"
                ),
            )?;
        }
        if token == T::Minus && !self.flush_left()? && self.flush_right()? {
            self.error_here(
                "ambiguous-minus",
                format_args!(
                    "`-` flush against its right operand only reads as negation: \
                     write `a - b` for subtraction, or start a new line"
                ),
            )?;
        }
        Ok(())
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

fn after_suffix(chain: Chain, mark: Option<MarkOpened>, kind: NodeKind) -> Step {
    Step::Expression(Frame::AfterSuffix {
        chain,
        mark,
        kind,
        comparison: None,
    })
}

fn is_comparison(kind: TokenKind) -> bool {
    matches!(
        kind,
        T::EqEq | T::BangEq | T::Lt | T::LtEq | T::Gt | T::GtEq
    )
}

/// Whether an ordering operator ascends or descends; `None` for the rest, which never chain.
fn ordering_direction(kind: TokenKind) -> Option<bool> {
    match kind {
        T::Lt | T::LtEq => Some(true),
        T::Gt | T::GtEq => Some(false),
        _ => None,
    }
}
