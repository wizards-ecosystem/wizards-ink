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
    MatchGuard(MarkOpened),
    MatchValue(MarkOpened),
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
                    Step::Parse(Rule::Expression(0)),
                    Step::Parse(Rule::Block),
                    Step::Control(Frame::IfElse { mark, refusals }),
                ])?;
            }
            Frame::IfElse { mark, refusals } => {
                if !self.at(T::Else)? && self.at_past_newlines(T::Else)? {
                    let after_block = self.cur_span()?.start;
                    self.skip_newlines()?;
                    let at_else = self.cur_span()?;
                    let mut diagnostic = self.meter.diagnostic(
                        "else-on-its-own-line",
                        at_else,
                        format_args!(
                            "{}",
                            "`else` continues the line its `}` is on — write `} else {`"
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
                    Step::Parse(Rule::Expression(0)),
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
                let saved = self.set_nl(true)?;
                work.push(Step::Control(Frame::MatchNext { mark, saved }))?;
            }
            Frame::MatchNext { mark, saved } => {
                while self.at(T::Newline)? || self.at(T::Comma)? {
                    self.advance()?;
                }
                if self.at(T::RBrace)? || self.at_eof()? {
                    self.expect(T::RBrace)?;
                    self.restore_nl(saved)?;
                    work.emit(self.close(mark, MatchExpr)?)?;
                } else {
                    let before = self.pos;
                    let arm = self.open()?;
                    work.schedule([
                        Step::Parse(Rule::Pattern),
                        Step::Control(Frame::MatchGuard(arm)),
                        Step::Control(Frame::MatchAfter {
                            mark,
                            saved,
                            before,
                        }),
                    ])?;
                }
            }
            Frame::MatchGuard(mark) => {
                work.push(Step::Control(Frame::MatchValue(mark)))?;
                if self.at(T::If)? {
                    let guard = self.open()?;
                    self.advance()?;
                    work.schedule([
                        Step::Parse(Rule::Expression(0)),
                        Step::Close(guard, MatchGuard),
                    ])?;
                }
            }
            Frame::MatchValue(mark) => {
                self.expect(T::FatArrow)?;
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
                if !self.at(T::Newline)?
                    && !self.at(T::Comma)?
                    && !self.at(T::RBrace)?
                    && !self.at_eof()?
                {
                    self.err_here(
                        "expected",
                        format_args!("{}", "expected a newline or `,` between match arms"),
                    )?;
                    self.sync_stmt()?;
                }
                if self.pos == before {
                    self.advance()?;
                }
                work.push(Step::Control(Frame::MatchNext { mark, saved }))?;
            }
            Frame::Closure => {
                let mark = self.open()?;
                self.expect(T::Fn)?;
                let params = self.open()?;
                self.expect(T::LParen)?;
                let saved = self.set_nl(false)?;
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
                self.restore_nl(saved)?;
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
