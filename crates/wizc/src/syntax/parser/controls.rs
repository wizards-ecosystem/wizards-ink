use super::driver::{Rule, Step, Work};
use super::*;

pub(super) enum Frame {
    If,
    IfElse {
        mark: MarkOpened,
        refusals: u32,
    },
    IfClose {
        mark: MarkOpened,
        refusals: u32,
    },
    RefuseIf,
    RefuseNext,
    RefuseAfter,
    Match,
    MatchBody(MarkOpened),
    MatchNext {
        mark: MarkOpened,
        saved: bool,
    },
    MatchAfter {
        mark: MarkOpened,
        saved: bool,
        before: usize,
    },
    MatchGuard {
        mark: MarkOpened,
        first: usize,
    },
    MatchValue {
        mark: MarkOpened,
        first: usize,
    },
    Closure,
    ClosureNext {
        mark: MarkOpened,
        params: MarkOpened,
        saved: bool,
    },
    ClosureType,
    ClosureAfter {
        mark: MarkOpened,
        params: MarkOpened,
        saved: bool,
    },
    ClosureReturn {
        mark: MarkOpened,
        params: MarkOpened,
        saved: bool,
    },
}

impl Parser<'_, '_, '_> {
    pub(super) fn control_step(
        &mut self,
        frame: Frame,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
        match frame {
            Frame::If => {
                let refusals = self.depth_refusals;
                let mark = self.open()?;
                self.expect(T::If)?;
                work.schedule([
                    Step::Parse(Rule::Condition),
                    Step::Parse(Rule::Block),
                    Step::Control(Frame::IfElse { mark, refusals }),
                ])?;
            }
            Frame::IfElse { mark, refusals } => {
                if !self.at(T::Else)? && self.at_past_newlines(T::Else)? {
                    let after_block = self.current_span()?.start;
                    self.skip_newlines()?;
                    let at_else = self.current_span()?;
                    let mut diagnostic = self.meter.diagnostic(
                        "else-on-its-own-line",
                        at_else,
                        format_args!(
                            "`else` continues the line its `}}` is on: write `}} else {{`"
                        ),
                    )?;
                    self.meter.fixit(
                        &mut diagnostic,
                        &mut 0,
                        format_args!("bring it up to the closing brace"),
                        [(
                            Span::new(after_block, at_else.start),
                            self.meter.copy_text(" ")?,
                        )],
                        Applicability::MachineApplicable,
                    )?;
                    self.push_diagnostic(diagnostic)?;
                }
                work.push(Step::Control(Frame::IfClose { mark, refusals }))?;
                if self.eat(T::Else)? {
                    if self.at(T::If)? {
                        if self.depth_refusals != refusals {
                            work.push(Step::Control(Frame::RefuseIf))?;
                        } else if self.depth >= MAX_NESTING - 1 {
                            self.too_deep()?;
                            work.push(Step::Control(Frame::RefuseIf))?;
                        } else {
                            work.push(Step::Parse(Rule::NestedIf))?;
                        }
                    } else {
                        work.push(Step::Parse(Rule::Block))?;
                    }
                }
            }
            Frame::IfClose { mark, refusals } => {
                work.emit(self.close(
                    mark,
                    if self.depth_refusals == refusals {
                        IfExpr
                    } else {
                        ErrorTree
                    },
                )?)?;
            }
            Frame::RefuseIf => {
                let mark = self.open()?;
                let depth = std::mem::replace(&mut self.depth, 0);
                work.schedule([
                    Step::Control(Frame::RefuseNext),
                    Step::RestoreDepth(depth),
                    Step::Close(mark, ErrorTree),
                ])?;
            }
            Frame::RefuseNext => {
                self.expect(T::If)?;
                work.schedule([
                    Step::Parse(Rule::Condition),
                    Step::Parse(Rule::Block),
                    Step::Control(Frame::RefuseAfter),
                ])?;
            }
            Frame::RefuseAfter => {
                if !self.at(T::Else)? && self.at_past_newlines(T::Else)? {
                    self.skip_newlines()?;
                }
                if self.eat(T::Else)? {
                    if self.at(T::If)? {
                        work.push(Step::Control(Frame::RefuseNext))?;
                    } else {
                        work.push(Step::Parse(Rule::Block))?;
                    }
                }
            }
            Frame::Match => {
                let mark = self.open()?;
                self.expect(T::Match)?;
                work.schedule([
                    Step::Parse(Rule::Expression(0)),
                    Step::Control(Frame::MatchBody(mark)),
                ])?;
            }
            Frame::MatchBody(mark) => {
                self.expect(T::LBrace)?;
                let saved = self.set_newlines(true)?;
                work.push(Step::Control(Frame::MatchNext { mark, saved }))?;
            }
            Frame::MatchNext { mark, saved } => {
                while self.at(T::Newline)? || self.at(T::Comma)? {
                    self.advance()?;
                }
                if matches!(
                    self.nth(0)?,
                    T::RBrace | T::HoleRejected | T::StringRejected
                ) || self.at_eof()?
                {
                    self.expect(T::RBrace)?;
                    self.restore_newlines(saved)?;
                    work.emit(self.close(mark, MatchExpr)?)?;
                } else {
                    let before = self.position;
                    let arm = self.open()?;
                    work.schedule([
                        Step::Parse(Rule::Pattern),
                        Step::Control(Frame::MatchGuard {
                            mark: arm,
                            first: before,
                        }),
                        Step::Control(Frame::MatchAfter {
                            mark,
                            saved,
                            before,
                        }),
                    ])?;
                }
            }
            Frame::MatchGuard { mark, first } => {
                work.push(Step::Control(Frame::MatchValue { mark, first }))?;
                if self.at(T::If)? {
                    let guard = self.open()?;
                    self.advance()?;
                    work.schedule([
                        Step::Parse(Rule::Expression(0)),
                        Step::Close(guard, MatchGuard),
                    ])?;
                }
            }
            Frame::MatchValue { mark, first } => {
                if !self.eat(T::FatArrow)? {
                    self.swallowed_arrow(first)?;
                    self.expect(T::FatArrow)?;
                    self.sync_statement()?;
                    work.emit(self.close(mark, MatchArm)?)?;
                    return Ok(());
                }
                self.skip_newlines()?;
                let rule = if self.at(T::LBrace)? {
                    Rule::Block
                } else {
                    Rule::Expression(0)
                };
                work.schedule([Step::Parse(rule), Step::Close(mark, MatchArm)])?;
            }
            Frame::MatchAfter {
                mark,
                saved,
                before,
            } => {
                if !matches!(
                    self.nth(0)?,
                    T::Newline | T::HoleRejected | T::StringRejected
                ) && !self.at(T::Comma)?
                    && !self.at(T::RBrace)?
                    && !self.at_eof()?
                {
                    self.err_here(
                        "expected",
                        format_args!("expected a newline or `,` between match arms"),
                    )?;
                    self.sync_statement()?;
                }
                if self.position == before
                    && !matches!(self.nth(0)?, T::HoleRejected | T::StringRejected)
                {
                    self.advance()?;
                }
                work.push(Step::Control(Frame::MatchNext { mark, saved }))?;
            }
            Frame::Closure => {
                let mark = self.open()?;
                self.expect(T::Fn)?;
                let params = self.open()?;
                self.expect(T::LParen)?;
                let saved = self.set_newlines(false)?;
                work.push(Step::Control(Frame::ClosureNext {
                    mark,
                    params,
                    saved,
                }))?;
            }
            Frame::ClosureNext {
                mark,
                params,
                saved,
            } => {
                self.skip_newlines()?;
                if self.at(T::RParen)? || self.at_eof()? {
                    work.push(Step::Control(Frame::ClosureReturn {
                        mark,
                        params,
                        saved,
                    }))?;
                } else {
                    let parameter = self.open()?;
                    work.schedule([
                        Step::Parse(Rule::Pattern),
                        Step::Control(Frame::ClosureType),
                        Step::Close(parameter, Param),
                        Step::Control(Frame::ClosureAfter {
                            mark,
                            params,
                            saved,
                        }),
                    ])?;
                }
            }
            Frame::ClosureType => {
                if self.eat(T::Colon)? {
                    work.push(Step::Parse(Rule::Type))?;
                }
            }
            Frame::ClosureAfter {
                mark,
                params,
                saved,
            } => {
                self.skip_newlines()?;
                if self.eat(T::Comma)? {
                    work.push(Step::Control(Frame::ClosureNext {
                        mark,
                        params,
                        saved,
                    }))?;
                } else {
                    work.push(Step::Control(Frame::ClosureReturn {
                        mark,
                        params,
                        saved,
                    }))?;
                }
            }
            Frame::ClosureReturn {
                mark,
                params,
                saved,
            } => {
                self.expect(T::RParen)?;
                self.restore_newlines(saved)?;
                self.close(params, ParamList)?;
                work.schedule([Step::Parse(Rule::Block), Step::Close(mark, ClosureExpr)])?;
                if self.eat(T::Arrow)? {
                    work.push(Step::Parse(Rule::Type))?;
                }
            }
        }
        Ok(())
    }
}

impl Parser<'_, '_, '_> {
    /// A string pattern whose hole read the arm's `=>` as code: the refusal
    /// names the hole, since lowering never sees an arm the parser refused.
    fn swallowed_arrow(&mut self, first: usize) -> Result<(), CompilerError> {
        if self
            .significant
            .get(first)
            .map(|&i| self.lexed.tokens[i].kind)
            != Some(T::StringOpen)
        {
            return Ok(());
        }
        let mut depth = 0u32;
        let mut hole = false;
        for index in first..self.position {
            self.meter.work(1)?;
            let token = self.lexed.tokens[self.significant[index]];
            match token.kind {
                T::StringOpen => depth += 1,
                T::HoleOpen => hole = true,
                T::StringClose | T::StringRejected => {
                    depth -= 1;
                    if depth == 0 {
                        if hole {
                            let start = self.lexed.tokens[self.significant[first]].span.start;
                            let diagnostic = self.meter.diagnostic(
                                "pattern-string-hole",
                                Span::new(start, token.span.end),
                                format_args!("string patterns are literal: no `{{}}` holes"),
                            )?;
                            self.push_diagnostic(diagnostic)?;
                        }
                        return Ok(());
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}
