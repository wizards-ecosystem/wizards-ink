use crate::compiler_control::CompilerError;
use crate::diagnostics::Applicability;
use crate::span::Span;
use crate::syntax::kind::NodeKind::{
    ClosureExpr, ErrorTree, IfExpr, MatchArm, MatchExpr, MatchGuard, Param, ParamList,
};

use super::driver::{Rule, Step, Work};
use super::{MAX_NESTING, MarkOpened, Parser, T};

pub(super) struct ClosureHead {
    mark: MarkOpened,
    params: MarkOpened,
    saved: bool,
}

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
    ClosureNext(ClosureHead),
    ClosureType,
    ClosureAfter(ClosureHead),
    ClosureReturn(ClosureHead),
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
            Frame::IfElse { mark, refusals } => self.if_else(mark, refusals, work)?,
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
            Frame::RefuseAfter => self.refuse_after(work)?,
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
            Frame::MatchNext { mark, saved } => self.match_next(mark, saved, work)?,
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
            Frame::MatchValue { mark, first } => self.match_value(mark, first, work)?,
            Frame::MatchAfter {
                mark,
                saved,
                before,
            } => self.match_after(mark, saved, before, work)?,
            Frame::Closure => self.closure(work)?,
            Frame::ClosureNext(closure) => self.closure_next(closure, work)?,
            Frame::ClosureType => {
                if self.eat(T::Colon)? {
                    work.push(Step::Parse(Rule::Type))?;
                }
            }
            Frame::ClosureAfter(closure) => {
                self.skip_newlines()?;
                let next = if self.eat(T::Comma)? {
                    Frame::ClosureNext(closure)
                } else {
                    Frame::ClosureReturn(closure)
                };
                work.push(Step::Control(next))?;
            }
            Frame::ClosureReturn(closure) => self.closure_return(closure, work)?,
        }
        Ok(())
    }

    fn if_else(
        &mut self,
        mark: MarkOpened,
        refusals: u32,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
        if !self.at(T::Else)? && self.at_past_newlines(T::Else)? {
            self.else_on_its_own_line()?;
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

        Ok(())
    }

    fn refuse_after(&mut self, work: &mut Work<'_, '_>) -> Result<(), CompilerError> {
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

        Ok(())
    }

    fn match_next(
        &mut self,
        mark: MarkOpened,
        saved: bool,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
        self.skip_separators()?;
        if self.at_block_end()? {
            self.end_delimited(mark, saved, T::RBrace, MatchExpr, work)?;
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

        Ok(())
    }

    fn match_value(
        &mut self,
        mark: MarkOpened,
        first: usize,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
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

        Ok(())
    }

    fn match_after(
        &mut self,
        mark: MarkOpened,
        saved: bool,
        before: usize,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
        if !matches!(
            self.nth(0)?,
            T::Newline | T::HoleRejected | T::StringRejected
        ) && !self.at(T::Comma)?
            && !self.at(T::RBrace)?
            && !self.at_eof()?
        {
            self.error_here(
                "expected",
                format_args!("expected a newline or `,` between match arms"),
            )?;
            self.sync_statement()?;
        }
        if self.position == before && !self.at_rejected()? {
            self.advance()?;
        }
        work.push(Step::Control(Frame::MatchNext { mark, saved }))?;

        Ok(())
    }

    fn closure(&mut self, work: &mut Work<'_, '_>) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.expect(T::Fn)?;
        let params = self.open()?;
        self.expect(T::LParen)?;
        let saved = self.set_newlines(false)?;
        work.push(Step::Control(Frame::ClosureNext(ClosureHead {
            mark,
            params,
            saved,
        })))?;

        Ok(())
    }

    fn closure_next(
        &mut self,
        closure: ClosureHead,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
        self.skip_newlines()?;
        if self.at(T::RParen)? || self.at_eof()? {
            work.push(Step::Control(Frame::ClosureReturn(closure)))?;
        } else {
            let parameter = self.open()?;
            work.schedule([
                Step::Parse(Rule::Pattern),
                Step::Control(Frame::ClosureType),
                Step::Close(parameter, Param),
                Step::Control(Frame::ClosureAfter(closure)),
            ])?;
        }

        Ok(())
    }

    fn closure_return(
        &mut self,
        closure: ClosureHead,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
        self.expect(T::RParen)?;
        self.restore_newlines(closure.saved)?;
        self.close(closure.params, ParamList)?;
        work.schedule([
            Step::Parse(Rule::Block),
            Step::Close(closure.mark, ClosureExpr),
        ])?;
        if self.eat(T::Arrow)? {
            work.push(Step::Parse(Rule::Type))?;
        }

        Ok(())
    }

    fn else_on_its_own_line(&mut self) -> Result<(), CompilerError> {
        let after_block = self.current_span()?.start;
        let block_end = self.significant[self.position - 1];
        self.skip_newlines()?;
        let at_else = self.current_span()?;
        let gap = &self.lexed.tokens[block_end + 1..self.significant[self.position]];
        let mut commented = false;
        for token in gap {
            self.meter.work(1)?;
            commented |= matches!(token.kind, T::Comment | T::DocComment);
        }
        let mut diagnostic = self.meter.diagnostic(
            "else-on-its-own-line",
            at_else,
            format_args!("`else` continues the line its `}}` is on: write `}} else {{`"),
        )?;
        if !commented {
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
        }
        self.push_diagnostic(diagnostic)
    }

    /// A string pattern whose hole read the arm's `=>` as code: the refusal names the hole.
    fn swallowed_arrow(&mut self, first: usize) -> Result<(), CompilerError> {
        if self
            .significant
            .get(first)
            .map(|&token| self.lexed.tokens[token].kind)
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
                        return if hole {
                            self.pattern_string_hole(first, token.span.end)
                        } else {
                            Ok(())
                        };
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn pattern_string_hole(&mut self, first: usize, end: u32) -> Result<(), CompilerError> {
        let start = self.lexed.tokens[self.significant[first]].span.start;
        let diagnostic = self.meter.diagnostic(
            "pattern-string-hole",
            Span::new(start, end),
            format_args!("string patterns are literal: no `{{}}` holes"),
        )?;
        self.push_diagnostic(diagnostic)
    }
}
