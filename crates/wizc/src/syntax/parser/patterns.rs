use super::driver::{Rule, Step, Work};
use super::*;

pub(super) enum Frame {
    Atom,
    AfterAtom,
    Or(MarkOpened),
    List {
        mark: MarkOpened,
        saved: bool,
        arguments: bool,
    },
    AfterElement {
        mark: MarkOpened,
        saved: bool,
        arguments: bool,
    },
    EndList {
        mark: MarkOpened,
        saved: bool,
        arguments: bool,
    },
}

impl Parser<'_, '_, '_> {
    pub(super) fn pattern_step(
        &mut self,
        frame: Frame,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
        match frame {
            Frame::Atom => match self.nth(0)? {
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
                    let mark = self.open()?;
                    self.advance()?;
                    let saved = self.set_newlines(false)?;
                    work.push(Step::Pattern(Frame::List {
                        mark,
                        saved,
                        arguments: false,
                    }))?;
                }
                T::Ident => {
                    let mark = self.open()?;
                    self.advance()?;
                    while self.at(T::Dot)? {
                        self.advance()?;
                        self.expect(T::Ident)?;
                    }
                    work.push(Step::Close(mark, PathPat))?;
                    if self.at(T::LParen)? {
                        let mark = self.open()?;
                        self.advance()?;
                        let saved = self.set_newlines(false)?;
                        work.push(Step::Pattern(Frame::List {
                            mark,
                            saved,
                            arguments: true,
                        }))?;
                    }
                }
                word if word.is_word() => {
                    let diagnostic = self.name_keyword_diagnostic()?;
                    self.push_diagnostic(diagnostic)?;
                    let mark = self.open()?;
                    self.advance()?;
                    work.emit(self.close(mark, PathPat)?)?;
                }
                _ => work.emit(self.advance_with_error(
                    "expected-pattern",
                    format_args!("expected a pattern"),
                )?)?,
            },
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
            Frame::List {
                mark,
                saved,
                arguments,
            } => {
                self.skip_newlines()?;
                if self.at(T::RParen)? || self.at_eof()? {
                    work.push(Step::Pattern(Frame::EndList {
                        mark,
                        saved,
                        arguments,
                    }))?;
                    return Ok(());
                }
                work.push(Step::Pattern(Frame::AfterElement {
                    mark,
                    saved,
                    arguments,
                }))?;
                if arguments && self.at(T::DotDot)? {
                    let rest = self.open()?;
                    self.advance()?;
                    work.emit(self.close(rest, RestPat)?)?;
                } else {
                    if arguments {
                        let argument = self.open()?;
                        if matches!(
                            self.nth(0)?,
                            T::Ident | T::Reserved | T::Opaque | T::Interface | T::Conform
                        ) && self.nth(1)? == T::Colon
                        {
                            if matches!(
                                self.nth(0)?,
                                T::Reserved | T::Opaque | T::Interface | T::Conform
                            ) {
                                let diagnostic = self.reserved_diagnostic()?;
                                self.push_diagnostic(diagnostic)?;
                            }
                            self.advance()?;
                            self.advance()?;
                            self.skip_newlines()?;
                        }
                        work.push(Step::Close(argument, PatArg))?;
                    }
                    work.push(Step::Parse(Rule::Pattern))?;
                }
            }
            Frame::AfterElement {
                mark,
                saved,
                arguments,
            } => {
                self.skip_newlines()?;
                if self.eat(T::Comma)? {
                    work.push(Step::Pattern(Frame::List {
                        mark,
                        saved,
                        arguments,
                    }))?;
                } else {
                    work.push(Step::Pattern(Frame::EndList {
                        mark,
                        saved,
                        arguments,
                    }))?;
                }
            }
            Frame::EndList {
                mark,
                saved,
                arguments,
            } => {
                self.expect(T::RParen)?;
                self.restore_newlines(saved)?;
                work.emit(self.close(mark, if arguments { PatArgList } else { TuplePat })?)?;
            }
        }
        Ok(())
    }
}
