use crate::compiler_control::CompilerError;
use crate::diagnostics::Applicability;
use crate::span::Span;
use crate::syntax::kind::NodeKind::{
    Arg, ArgList, ListExpr, MapEntry, MapExpr, ParenExpr, RefExpr, RejectedStringExpr,
    RejectedStringHole, StringExpr, StringHole, TupleExpr,
};

use super::driver::{Rule, Step, Work};
use super::{Event, MarkClosed, MarkOpened, POSTFIX_POWER, Parser, T, next_len};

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
            Frame::Parenthesized => self.parenthesized(work)?,
            Frame::ParenthesizedNext { mark, saved, tuple } => {
                self.parenthesized_next(mark, saved, tuple, work)?;
            }

            Frame::Collection => self.collection(work)?,
            Frame::CollectionFirst { mark, saved } => self.collection_first(mark, saved, work)?,
            Frame::ListNext { mark, saved } => self.list_next(mark, saved, work)?,
            Frame::MapNext { mark, saved } => self.map_next(mark, saved, work)?,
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
            Frame::ArgumentNext { mark, saved } => self.argument_next(mark, saved, work)?,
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
            Frame::StringNext { mark, rejected } => self.string_next(mark, rejected, work)?,
            Frame::StringAfterHole { mark, rejected } => {
                self.string_after_hole(mark, rejected, work)?;
            }

            Frame::Hole {
                mark,
                brace,
                saved,
                before,
            } => self.hole_end(mark, brace, saved, before, work)?,
        }
        Ok(())
    }

    pub(super) fn argument_label(&mut self) -> Result<(), CompilerError> {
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
        Ok(())
    }

    pub(super) fn string_expr(&mut self) -> Result<MarkClosed, CompilerError> {
        self.parse_rule(Rule::String)
    }

    fn parenthesized(&mut self, work: &mut Work<'_, '_>) -> Result<(), CompilerError> {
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

        Ok(())
    }

    fn parenthesized_next(
        &mut self,
        mark: MarkOpened,
        saved: bool,
        mut tuple: bool,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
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

        Ok(())
    }

    fn collection(&mut self, work: &mut Work<'_, '_>) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.advance()?;
        let saved = self.set_newlines(false)?;
        self.skip_newlines()?;
        if self.at(T::Colon)? {
            self.error_here(
                "map-entry-needs-a-key",
                format_args!("a map entry needs a key before `:`; an empty map is `Map<K, V>()`"),
            )?;
            self.skip_keyless_map(mark, saved, work)?;
        } else if self.at(T::RBracket)? {
            self.end_delimited(mark, saved, T::RBracket, ListExpr, work)?;
        } else {
            work.schedule([
                Step::Parse(Rule::Expression(0)),
                Step::Literal(Frame::CollectionFirst { mark, saved }),
            ])?;
        }

        Ok(())
    }

    fn collection_first(
        &mut self,
        mark: MarkOpened,
        saved: bool,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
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

        Ok(())
    }

    fn list_next(
        &mut self,
        mark: MarkOpened,
        saved: bool,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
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

        Ok(())
    }

    fn map_next(
        &mut self,
        mark: MarkOpened,
        saved: bool,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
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

        Ok(())
    }

    fn argument_next(
        &mut self,
        mark: MarkOpened,
        saved: bool,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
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
        self.argument_label()?;
        work.schedule([
            Step::Close(argument, Arg),
            Step::Literal(Frame::ArgumentAfter { mark, saved }),
        ])?;
        if self.at(T::Amp)? && !self.raw_pointer_ahead()? {
            let reference = self.open()?;
            if !self.flush_right()? {
                self.error_here(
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

        Ok(())
    }

    fn string_next(
        &mut self,
        mark: MarkOpened,
        rejected: bool,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
        match self.nth(0)? {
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
        }
        Ok(())
    }

    fn string_after_hole(
        &mut self,
        mark: MarkOpened,
        rejected: bool,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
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

        Ok(())
    }

    fn hole_end(
        &mut self,
        mark: MarkOpened,
        brace: Span,
        saved: bool,
        before: usize,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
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

        Ok(())
    }

    fn skip_keyless_map(
        &mut self,
        mark: MarkOpened,
        saved: bool,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
        let mut depth = 1usize;
        while !self.at_eof()? {
            match self.nth(0)? {
                T::HoleRejected | T::StringRejected => break,
                T::LBracket | T::LParen | T::LBrace => depth += 1,
                T::RBracket | T::RParen | T::RBrace if depth == 1 => break,
                T::RBracket | T::RParen | T::RBrace => depth -= 1,
                _ => {}
            }
            self.advance()?;
        }
        self.end_delimited(mark, saved, T::RBracket, MapExpr, work)
    }

    fn unparsed_hole(&mut self, brace: Span, before: usize) -> Result<(), CompilerError> {
        self.discard_diagnostics(before)?;
        let mut depth = 0u32;
        while !self.at_eof()? {
            match self.nth(0)? {
                T::HoleOpen => depth += 1,
                T::HoleClose | T::HoleRejected if depth == 0 => break,
                T::HoleClose | T::HoleRejected => depth -= 1,
                _ => {}
            }
            self.advance()?;
        }
        let opening = (brace, self.meter.copy_text("{{")?);
        let closing = if self.at(T::HoleClose)? {
            Some((self.current_span()?, self.meter.copy_text("}}")?))
        } else {
            None
        };
        let mut diagnostic = self.meter.diagnostic(
            "unparsed-hole",
            brace,
            format_args!(
                "this `{{` opens an interpolation hole, and what follows is not an expression"
            ),
        )?;
        self.meter.fixit(
            &mut diagnostic,
            &mut 0,
            format_args!("write `{{{{` and `}}}}` for literal braces"),
            std::iter::once(opening).chain(closing),
            Applicability::MaybeIncorrect,
        )?;
        self.push_diagnostic(diagnostic)?;
        if self.at(T::HoleClose)? || self.at(T::HoleRejected)? {
            let span = Span::new(brace.start, self.current_span()?.start);
            let required = next_len(self.meter, self.unparsed_holes.len())?;
            self.meter.nodes(1)?;
            self.meter
                .reserve_vec(&mut self.unparsed_holes, &mut self.hole_capacity, required)?;
            self.meter.work(1)?;
            self.unparsed_holes.push(span);
        }
        Ok(())
    }
}
