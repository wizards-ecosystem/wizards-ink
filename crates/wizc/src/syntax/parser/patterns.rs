use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::syntax::kind::NodeKind::{
    LiteralPat, OrPat, PatArg, PatArgList, PathPat, RangePat, RestPat, TuplePat,
};

use super::driver::{Rule, Step, Work};
use super::{Delimited, MarkOpened, Parser, T, next_len};

pub(super) struct PatternList {
    delimited: Delimited,
    arguments: bool,
}

pub(super) enum Frame {
    Atom,
    AfterAtom,
    Or(MarkOpened),
    List(PatternList),
    AfterElement(PatternList),
    EndList(PatternList),
}

impl<M: Budget> Parser<'_, '_, M> {
    pub(super) fn pattern_step(
        &mut self,
        frame: Frame,
        work: &mut Work<'_, M>,
    ) -> Result<(), CompilerError> {
        match frame {
            Frame::Atom => self.pattern_atom(work)?,
            Frame::AfterAtom => {
                if self.at(T::Pipe)? {
                    let mark = self.open_before(work.closed()?)?;
                    work.push(Step::Pattern(Frame::Or(mark)))?;
                }
            }
            Frame::Or(mark) => {
                if self.eat(T::Pipe)? {
                    self.skip_newlines()?;
                    work.schedule([Step::Pattern(Frame::Atom), Step::Pattern(Frame::Or(mark))])?;
                } else {
                    work.emit(self.close(mark, OrPat)?)?;
                }
            }
            Frame::List(list) => self.pattern_list(list, work)?,
            Frame::AfterElement(list) => {
                self.skip_newlines()?;
                let next = if self.eat(T::Comma)? {
                    Frame::List(list)
                } else {
                    Frame::EndList(list)
                };
                work.push(Step::Pattern(next))?;
            }
            Frame::EndList(list) => {
                let kind = if list.arguments { PatArgList } else { TuplePat };
                self.end_delimited(list.delimited, T::RParen, kind, work)?;
            }
        }
        Ok(())
    }

    fn pattern_atom(&mut self, work: &mut Work<'_, M>) -> Result<(), CompilerError> {
        match self.nth(0)? {
            _ if self.signed_int_width(0)? > 0 => {
                let mark = self.open()?;
                let ranged = matches!(
                    self.nth(self.signed_int_width(0)?)?,
                    T::DotDot | T::DotDotEq
                );
                self.signed_int()?;
                if ranged {
                    self.advance()?;
                    self.signed_int()?;
                }
                work.emit(self.close(mark, if ranged { RangePat } else { LiteralPat })?)?;
            }
            T::True | T::False => {
                let mark = self.open()?;
                self.advance()?;
                work.emit(self.close(mark, LiteralPat)?)?;
            }
            T::StringOpen => {
                let mark = self.open()?;
                work.schedule([Step::Parse(Rule::String), Step::Close(mark, LiteralPat)])?;
            }
            T::LParen => {
                self.open_pattern_list(false, work)?;
            }
            T::Ident => {
                let mark = self.open()?;
                self.advance()?;
                self.path_rest()?;
                work.push(Step::Close(mark, PathPat))?;
                if self.at(T::LParen)? {
                    self.open_pattern_list(true, work)?;
                }
            }
            word if word.is_word() => {
                let diagnostic = self.name_keyword_diagnostic()?;
                self.push_diagnostic(diagnostic)?;
                let mark = self.open()?;
                self.advance()?;
                work.emit(self.close(mark, PathPat)?)?;
            }
            _ => work.emit(
                self.advance_with_error("expected-pattern", format_args!("expected a pattern"))?,
            )?,
        }
        Ok(())
    }

    fn pattern_list(
        &mut self,
        list: PatternList,
        work: &mut Work<'_, M>,
    ) -> Result<(), CompilerError> {
        self.skip_newlines()?;
        if self.at(T::RParen)? || self.at_eof()? {
            return work.push(Step::Pattern(Frame::EndList(list)));
        }
        let arguments = list.arguments;
        work.push(Step::Pattern(Frame::AfterElement(list)))?;
        if arguments && self.at(T::DotDot)? {
            let rest = self.open()?;
            self.advance()?;
            return work.emit(self.close(rest, RestPat)?);
        }
        if arguments {
            let argument = self.open()?;
            self.argument_label()?;
            work.push(Step::Close(argument, PatArg))?;
        }
        work.push(Step::Parse(Rule::Pattern))
    }

    /// How many tokens the signed integer at `ahead` takes, or zero; a pattern has nothing to subtract from, so `-` is its sign.
    fn signed_int_width(&self, ahead: usize) -> Result<usize, CompilerError> {
        Ok(
            match (self.nth(ahead)?, self.nth(next_len(self.meter, ahead)?)?) {
                (T::Int, _) => 1,
                (T::Minus, T::Int) => 2,
                _ => 0,
            },
        )
    }

    fn signed_int(&mut self) -> Result<(), CompilerError> {
        self.eat(T::Minus)?;
        self.expect(T::Int)
    }

    fn open_pattern_list(
        &mut self,
        arguments: bool,
        work: &mut Work<'_, M>,
    ) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.advance()?;
        let delimited = self.enter_delimited(mark, false)?;
        work.push(Step::Pattern(Frame::List(PatternList {
            delimited,
            arguments,
        })))
    }
}
