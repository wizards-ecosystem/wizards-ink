use super::driver::{Rule, Step, Work};
use super::*;

pub(super) enum Frame {
    Parenthesized,
    ParenthesizedNext {
        mark: MarkOpened,
        saved: bool,
        tuple: bool,
    },
    Collection,
    CollectionFirst {
        mark: MarkOpened,
        saved: bool,
    },
    ListNext {
        mark: MarkOpened,
        saved: bool,
    },
    MapNext {
        mark: MarkOpened,
        saved: bool,
    },
    MapValue(MarkOpened),
    Arguments,
    ArgumentNext {
        mark: MarkOpened,
        saved: bool,
    },
    ArgumentAfter {
        mark: MarkOpened,
        saved: bool,
    },
    String,
    StringNext {
        mark: MarkOpened,
        rejected: bool,
    },
    StringAfterHole {
        mark: MarkOpened,
        rejected: bool,
    },
    Hole {
        mark: MarkOpened,
        brace: Span,
        saved: bool,
        before: usize,
    },
}

impl Parser<'_, '_, '_> {
    pub(super) fn literal_step(
        &mut self,
        frame: Frame,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
        match frame {
            Frame::Parenthesized => {
                let mark = self.open()?;
                self.advance()?;
                let saved = self.set_newlines(false)?;
                self.skip_newlines()?;
                if self.at(T::RParen)? {
                    self.end_delimited(mark, saved, T::RParen, TupleExpr, work)?;
                } else {
                    work.schedule([
                        Step::Parse(Rule::Expression(0)),
                        Step::Literal(Frame::ParenthesizedNext {
                            mark,
                            saved,
                            tuple: false,
                        }),
                    ])?;
                }
            }
            Frame::ParenthesizedNext {
                mark,
                saved,
                mut tuple,
            } => {
                self.skip_newlines()?;
                if self.eat(T::Comma)? {
                    tuple = true;
                    self.skip_newlines()?;
                    if !self.at(T::RParen)? {
                        work.schedule([
                            Step::Parse(Rule::Expression(0)),
                            Step::Literal(Frame::ParenthesizedNext { mark, saved, tuple }),
                        ])?;
                        return Ok(());
                    }
                }
                self.end_delimited(
                    mark,
                    saved,
                    T::RParen,
                    if tuple { TupleExpr } else { ParenExpr },
                    work,
                )?;
            }
            Frame::Collection => {
                let mark = self.open()?;
                self.advance()?;
                let saved = self.set_newlines(false)?;
                self.skip_newlines()?;
                if self.at(T::Colon)? {
                    self.err_here(
                        "map-entry-needs-a-key",
                        format_args!(
                            "a map entry needs a key before `:`; an empty map is `Map<K, V>()`"
                        ),
                    )?;
                    let mut depth = 1usize;
                    while !self.at_eof()? {
                        match self.nth(0)? {
                            T::HoleRejected | T::StringRejected => break,
                            T::LBracket | T::LParen | T::LBrace => depth += 1,
                            T::RBracket | T::RParen if depth == 1 => break,
                            T::RBrace => break,
                            T::RBracket | T::RParen => depth -= 1,
                            _ => {}
                        }
                        self.advance()?;
                    }
                    self.end_delimited(mark, saved, T::RBracket, MapExpr, work)?;
                } else if self.at(T::RBracket)? {
                    self.end_delimited(mark, saved, T::RBracket, ListExpr, work)?;
                } else {
                    work.schedule([
                        Step::Parse(Rule::Expression(0)),
                        Step::Literal(Frame::CollectionFirst { mark, saved }),
                    ])?;
                }
            }
            Frame::CollectionFirst { mark, saved } => {
                self.skip_newlines()?;
                if self.at(T::Colon)? {
                    let entry = self.open_before(work.closed()?)?;
                    self.advance()?;
                    self.skip_newlines()?;
                    work.schedule([
                        Step::Parse(Rule::Expression(0)),
                        Step::Close(entry, MapEntry),
                        Step::Literal(Frame::MapNext { mark, saved }),
                    ])?;
                } else {
                    work.push(Step::Literal(Frame::ListNext { mark, saved }))?;
                }
            }
            Frame::ListNext { mark, saved } => {
                self.skip_newlines()?;
                if self.eat(T::Comma)? {
                    self.skip_newlines()?;
                    if !self.at(T::RBracket)? {
                        work.schedule([
                            Step::Parse(Rule::Expression(0)),
                            Step::Literal(Frame::ListNext { mark, saved }),
                        ])?;
                        return Ok(());
                    }
                }
                self.end_delimited(mark, saved, T::RBracket, ListExpr, work)?;
            }
            Frame::MapNext { mark, saved } => {
                self.skip_newlines()?;
                if self.eat(T::Comma)? {
                    self.skip_newlines()?;
                    if !self.at(T::RBracket)? {
                        let entry = self.open()?;
                        work.schedule([
                            Step::Parse(Rule::Expression(0)),
                            Step::Literal(Frame::MapValue(entry)),
                            Step::Literal(Frame::MapNext { mark, saved }),
                        ])?;
                        return Ok(());
                    }
                }
                self.end_delimited(mark, saved, T::RBracket, MapExpr, work)?;
            }
            Frame::MapValue(mark) => {
                self.expect(T::Colon)?;
                self.skip_newlines()?;
                work.schedule([
                    Step::Parse(Rule::Expression(0)),
                    Step::Close(mark, MapEntry),
                ])?;
            }
            Frame::Arguments => {
                let mark = self.open()?;
                self.expect(T::LParen)?;
                let saved = self.set_newlines(false)?;
                work.push(Step::Literal(Frame::ArgumentNext { mark, saved }))?;
            }
            Frame::ArgumentNext { mark, saved } => {
                self.skip_newlines()?;
                if self.at(T::RParen)? || self.at_eof()? {
                    self.end_delimited(mark, saved, T::RParen, ArgList, work)?;
                    return Ok(());
                }
                let argument = self.open()?;
                if self.eat(T::DotDot)? {
                    work.schedule([
                        Step::Close(argument, Arg),
                        Step::Literal(Frame::ArgumentAfter { mark, saved }),
                    ])?;
                    work.push(Step::Parse(Rule::Expression(0)))?;
                    return Ok(());
                }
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
                work.schedule([
                    Step::Close(argument, Arg),
                    Step::Literal(Frame::ArgumentAfter { mark, saved }),
                ])?;
                if self.at(T::Amp)? && !self.raw_pointer_ahead()? {
                    let reference = self.open()?;
                    if !self.flush_right()? {
                        self.err_here(
                            "amp-spacing",
                            format_args!("`&` must be flush against the argument it mutates"),
                        )?;
                    }
                    self.advance()?;
                    work.schedule([
                        Step::Parse(Rule::Expression(POSTFIX_POWER)),
                        Step::Close(reference, RefExpr),
                    ])?;
                } else {
                    work.push(Step::Parse(Rule::Expression(0)))?;
                }
            }
            Frame::ArgumentAfter { mark, saved } => {
                self.skip_newlines()?;
                if self.eat(T::Comma)? {
                    work.push(Step::Literal(Frame::ArgumentNext { mark, saved }))?;
                } else {
                    self.end_delimited(mark, saved, T::RParen, ArgList, work)?;
                }
            }
            Frame::String => {
                let mark = self.open()?;
                self.expect(T::StringOpen)?;
                work.push(Step::Literal(Frame::StringNext {
                    mark,
                    rejected: false,
                }))?;
            }
            Frame::StringNext { mark, rejected } => match self.nth(0)? {
                T::StringText => {
                    self.advance()?;
                    work.push(Step::Literal(Frame::StringNext { mark, rejected }))?;
                }
                T::HoleOpen => {
                    let hole = self.open()?;
                    let brace = self.current_span()?;
                    self.advance()?;
                    let saved = self.set_newlines(false)?;
                    self.skip_newlines()?;
                    let before = self.diagnostics.len();
                    work.schedule([
                        Step::Parse(Rule::Expression(0)),
                        Step::Literal(Frame::Hole {
                            mark: hole,
                            brace,
                            saved,
                            before,
                        }),
                        Step::Literal(Frame::StringAfterHole { mark, rejected }),
                    ])?;
                }
                T::StringClose => {
                    self.advance()?;
                    work.emit(self.close(
                        mark,
                        if rejected {
                            RejectedStringExpr
                        } else {
                            StringExpr
                        },
                    )?)?;
                }
                T::StringRejected => {
                    self.advance()?;
                    work.emit(self.close(mark, RejectedStringExpr)?)?;
                }
                _ => work.emit(self.close(mark, RejectedStringExpr)?)?,
            },
            Frame::StringAfterHole { mark, rejected } => {
                let child = work.closed()?;
                self.meter.work(1)?;
                let rejected = rejected
                    || matches!(
                        self.events[child.index],
                        Event::Open {
                            kind: RejectedStringHole,
                            ..
                        }
                    );
                work.push(Step::Literal(Frame::StringNext { mark, rejected }))?;
            }
            Frame::Hole {
                mark,
                brace,
                saved,
                before,
            } => {
                let formatted = self.at(T::FormatSpec)?;
                if formatted {
                    self.advance()?;
                }
                let rejected = !self.at(T::HoleClose)?;
                if rejected && !(formatted && self.at(T::HoleRejected)?) {
                    self.unparsed_hole(brace, before)?;
                }
                if rejected && self.at(T::HoleRejected)? {
                    self.advance()?;
                } else {
                    self.expect(T::HoleClose)?;
                }
                self.restore_newlines(saved)?;
                work.emit(self.close(
                    mark,
                    if rejected {
                        RejectedStringHole
                    } else {
                        StringHole
                    },
                )?)?;
            }
        }
        Ok(())
    }

    fn end_delimited(
        &mut self,
        mark: MarkOpened,
        saved: bool,
        closer: T,
        kind: NodeKind,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
        self.expect(closer)?;
        self.restore_newlines(saved)?;
        work.emit(self.close(mark, kind)?)?;
        Ok(())
    }
}
