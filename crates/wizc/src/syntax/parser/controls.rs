use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::diagnostics::Applicability;
use crate::span::Span;
use crate::syntax::kind::NodeKind::{
    ClosureExpr, ErrorTree, IfExpr, MatchArm, MatchExpr, MatchGuard, Param, ParamList,
};

use super::driver::{Rule, Step, Work};
use super::{Delimited, MAX_NESTING, MarkOpened, Parser, T};

pub(super) struct ClosureHead {
    mark: MarkOpened,
    params: MarkOpened,
    saved_newlines: bool,
}

pub(super) enum Frame {
    If,
    IfElse { mark: MarkOpened, refusals: u32 },
    IfClose { mark: MarkOpened, refusals: u32 },
    RefuseIf,
    RefuseNext,
    RefuseAfter,
    Match,
    MatchBody(MarkOpened),
    MatchNext(Delimited),
    MatchGuard { mark: MarkOpened, first: usize },
    MatchValue { mark: MarkOpened, first: usize },
    MatchArmValue(MarkOpened),
    MatchAfter { delimited: Delimited, before: usize },
    Closure,
    ClosureNext(ClosureHead),
    ClosureType,
    ClosureAfter(ClosureHead),
    ClosureReturn(ClosureHead),
}

impl<M: Budget> Parser<'_, '_, M> {
    pub(super) fn control_step(
        &mut self,
        frame: Frame,
        work: &mut Work<'_, M>,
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
                let delimited = self.enter_delimited(mark, true)?;
                work.push(Step::Control(Frame::MatchNext(delimited)))?;
            }
            Frame::MatchNext(delimited) => self.match_next(delimited, work)?,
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
            Frame::MatchArmValue(mark) => self.match_arm_value(mark, work)?,
            Frame::MatchAfter { delimited, before } => {
                self.match_after(delimited, before, work)?;
            }
            Frame::Closure => self.closure(work)?,
            Frame::ClosureNext(closure) => self.closure_next(closure, work)?,
            Frame::ClosureType => {
                if self.annotation_colon()? {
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
        work: &mut Work<'_, M>,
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

    fn refuse_after(&mut self, work: &mut Work<'_, M>) -> Result<(), CompilerError> {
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
        delimited: Delimited,
        work: &mut Work<'_, M>,
    ) -> Result<(), CompilerError> {
        self.skip_separators()?;
        if self.at_block_end()? {
            self.end_delimited(delimited, T::RBrace, MatchExpr, work)?;
        } else {
            let before = self.position;
            let arm = self.open()?;
            work.schedule([
                Step::Parse(Rule::Pattern),
                Step::Control(Frame::MatchGuard {
                    mark: arm,
                    first: before,
                }),
                Step::Control(Frame::MatchAfter { delimited, before }),
            ])?;
        }
        Ok(())
    }

    fn match_value(
        &mut self,
        mark: MarkOpened,
        first: usize,
        work: &mut Work<'_, M>,
    ) -> Result<(), CompilerError> {
        if !self.eat(T::FatArrow)? {
            self.swallowed_arrow(first)?;
            self.expect(T::FatArrow)?;
            self.sync_statement()?;
            work.emit(self.close(mark, MatchArm)?)?;
            return Ok(());
        }
        self.skip_newlines()?;
        if self.at(T::LBrace)? {
            return work.schedule([Step::Parse(Rule::Block), Step::Close(mark, MatchArm)]);
        }
        work.schedule([
            Step::Parse(Rule::Expression(0)),
            Step::Control(Frame::MatchArmValue(mark)),
        ])
    }

    /// An arm's value followed by `=` is an assignment, which only a block arm holds: it is refused whole.
    fn match_arm_value(
        &mut self,
        mark: MarkOpened,
        work: &mut Work<'_, M>,
    ) -> Result<(), CompilerError> {
        if !matches!(
            self.nth(0)?,
            T::Eq | T::PlusEq | T::MinusEq | T::StarEq | T::SlashEq | T::PercentEq
        ) {
            return work.emit(self.close(mark, MatchArm)?);
        }
        let assignment = self.open_before(work.closed()?)?;
        self.error_here(
            "expected",
            format_args!(
                "an assignment is a statement, not a value, so it cannot be a match arm: \
                 write the arm as a block, `pattern => {{ place = value }}`"
            ),
        )?;
        self.advance()?;
        self.skip_newlines()?;
        work.schedule([
            Step::Parse(Rule::Expression(0)),
            Step::Close(assignment, ErrorTree),
            Step::Close(mark, MatchArm),
        ])
    }

    fn match_after(
        &mut self,
        delimited: Delimited,
        before: usize,
        work: &mut Work<'_, M>,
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
        work.push(Step::Control(Frame::MatchNext(delimited)))
    }

    fn closure(&mut self, work: &mut Work<'_, M>) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.expect(T::Fn)?;
        let params = self.open()?;
        self.expect(T::LParen)?;
        let saved_newlines = self.set_newlines(false)?;
        work.push(Step::Control(Frame::ClosureNext(ClosureHead {
            mark,
            params,
            saved_newlines,
        })))
    }

    fn closure_next(
        &mut self,
        closure: ClosureHead,
        work: &mut Work<'_, M>,
    ) -> Result<(), CompilerError> {
        self.skip_newlines()?;
        if self.at(T::RParen)? || self.at_eof()? {
            work.push(Step::Control(Frame::ClosureReturn(closure)))?;
        } else {
            let parameter = self.open()?;
            work.schedule([
                Step::Control(Frame::ClosureType),
                Step::Close(parameter, Param),
                Step::Control(Frame::ClosureAfter(closure)),
            ])?;
            if !self.annotated_name()? {
                work.push(Step::Parse(Rule::Pattern))?;
            }
        }
        Ok(())
    }

    fn closure_return(
        &mut self,
        closure: ClosureHead,
        work: &mut Work<'_, M>,
    ) -> Result<(), CompilerError> {
        self.expect(T::RParen)?;
        self.restore_newlines(closure.saved_newlines)?;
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
