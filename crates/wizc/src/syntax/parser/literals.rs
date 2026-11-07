use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::diagnostics::Applicability;
use crate::span::Span;
use crate::syntax::kind::NodeKind::{
    Arg, ArgList, ListExpr, MapEntry, MapExpr, ParenExpr, RefExpr, RejectedStringExpr,
    RejectedStringHole, StringExpr, StringHole, TupleExpr,
};

use super::driver::{Rule, Step, Work};
use super::{Delimited, Event, MarkClosed, MarkOpened, POSTFIX_POWER, Parser, T, next_len};

pub(super) enum Frame {
    Parenthesized,
    ParenthesizedNext {
        delimited: Delimited,
        tuple: bool,
    },
    Collection,
    CollectionFirst(Delimited),
    ListNext(Delimited),
    MapNext(Delimited),
    MapValue(MarkOpened),
    Arguments,
    ArgumentNext(Delimited),
    ArgumentAfter(Delimited),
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
        saved_newlines: bool,
        diagnostics_kept: usize,
        entered: usize,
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
            Frame::ParenthesizedNext { delimited, tuple } => {
                self.parenthesized_next(delimited, tuple, work)?;
            }
            Frame::Collection => self.collection(work)?,
            Frame::CollectionFirst(delimited) => self.collection_first(delimited, work)?,
            Frame::ListNext(delimited) => self.list_next(delimited, work)?,
            Frame::MapNext(delimited) => self.map_next(delimited, work)?,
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
                let delimited = self.enter_delimited(mark, false)?;
                work.push(Step::Literal(Frame::ArgumentNext(delimited)))?;
            }
            Frame::ArgumentNext(delimited) => self.argument_next(delimited, work)?,
            Frame::ArgumentAfter(delimited) => {
                self.skip_newlines()?;
                if self.eat(T::Comma)? {
                    work.push(Step::Literal(Frame::ArgumentNext(delimited)))?;
                } else {
                    self.end_delimited(delimited, T::RParen, ArgList, work)?;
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
                saved_newlines,
                diagnostics_kept,
                entered,
            } => {
                let kept = (diagnostics_kept, entered);
                self.hole_end(mark, brace, saved_newlines, kept, work)?;
            }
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
        let delimited = self.enter_delimited(mark, false)?;
        self.skip_newlines()?;
        if self.at(T::RParen)? {
            self.end_delimited(delimited, T::RParen, TupleExpr, work)?;
        } else {
            work.schedule([
                Step::Parse(Rule::Expression(0)),
                Step::Literal(Frame::ParenthesizedNext {
                    delimited,
                    tuple: false,
                }),
            ])?;
        }
        Ok(())
    }

    fn parenthesized_next(
        &mut self,
        delimited: Delimited,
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
                    Step::Literal(Frame::ParenthesizedNext { delimited, tuple }),
                ])?;
                return Ok(());
            }
        }
        self.end_delimited(
            delimited,
            T::RParen,
            if tuple { TupleExpr } else { ParenExpr },
            work,
        )
    }

    fn collection(&mut self, work: &mut Work<'_, '_>) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.advance()?;
        let delimited = self.enter_delimited(mark, false)?;
        self.skip_newlines()?;
        if self.at(T::Colon)? {
            self.error_here(
                "map-entry-needs-a-key",
                format_args!("a map entry needs a key before `:`; an empty map is `Map<K, V>()`"),
            )?;
            self.skip_keyless_map(delimited, work)?;
        } else if self.at(T::RBracket)? {
            self.end_delimited(delimited, T::RBracket, ListExpr, work)?;
        } else {
            work.schedule([
                Step::Parse(Rule::Expression(0)),
                Step::Literal(Frame::CollectionFirst(delimited)),
            ])?;
        }
        Ok(())
    }

    fn collection_first(
        &mut self,
        delimited: Delimited,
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
                Step::Literal(Frame::MapNext(delimited)),
            ])?;
        } else {
            work.push(Step::Literal(Frame::ListNext(delimited)))?;
        }
        Ok(())
    }

    fn list_next(
        &mut self,
        delimited: Delimited,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
        self.skip_newlines()?;
        if self.eat(T::Comma)? {
            self.skip_newlines()?;
            if !self.at(T::RBracket)? {
                work.schedule([
                    Step::Parse(Rule::Expression(0)),
                    Step::Literal(Frame::ListNext(delimited)),
                ])?;
                return Ok(());
            }
        }
        self.end_delimited(delimited, T::RBracket, ListExpr, work)
    }

    fn map_next(
        &mut self,
        delimited: Delimited,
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
                    Step::Literal(Frame::MapNext(delimited)),
                ])?;
                return Ok(());
            }
        }
        self.end_delimited(delimited, T::RBracket, MapExpr, work)
    }

    fn argument_next(
        &mut self,
        delimited: Delimited,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
        self.skip_newlines()?;
        if self.at(T::RParen)? || self.at_eof()? {
            self.end_delimited(delimited, T::RParen, ArgList, work)?;
            return Ok(());
        }
        let argument = self.open()?;
        if self.eat(T::DotDot)? {
            work.schedule([
                Step::Close(argument, Arg),
                Step::Literal(Frame::ArgumentAfter(delimited)),
            ])?;
            work.push(Step::Parse(Rule::Expression(0)))?;
            return Ok(());
        }
        self.argument_label()?;
        work.schedule([
            Step::Close(argument, Arg),
            Step::Literal(Frame::ArgumentAfter(delimited)),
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
                let saved_newlines = self.set_newlines(false)?;
                self.skip_newlines()?;
                let diagnostics_kept = self.diagnostics.len();
                let entered = self.entered_holes.len();
                let required = next_len(self.meter, entered)?;
                self.meter.reserve_vec(
                    &mut self.entered_holes,
                    &mut self.entered_capacity,
                    required,
                )?;
                self.entered_holes.push(brace.start);
                self.meter.enter_speculation();
                work.schedule([
                    Step::Parse(Rule::Expression(0)),
                    Step::Literal(Frame::Hole {
                        mark: hole,
                        brace,
                        saved_newlines,
                        diagnostics_kept,
                        entered,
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
        work.push(Step::Literal(Frame::StringNext { mark, rejected }))
    }

    fn hole_end(
        &mut self,
        mark: MarkOpened,
        brace: Span,
        saved_newlines: bool,
        (diagnostics_kept, entered): (usize, usize),
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
        let formatted = self.at(T::FormatSpec)?;
        if formatted {
            self.advance()?;
        }
        let rejected = !self.at(T::HoleClose)?;
        let unparsed = rejected && !(formatted && self.at(T::HoleRejected)?);
        self.meter.leave_speculation();
        if unparsed {
            self.unparsed_hole(brace, diagnostics_kept, entered)?;
        } else {
            self.charge_kept_diagnostics(diagnostics_kept)?;
        }
        if rejected && self.at(T::HoleRejected)? {
            self.advance()?;
        } else {
            self.expect(T::HoleClose)?;
        }
        self.restore_newlines(saved_newlines)?;
        work.emit(self.close(
            mark,
            if rejected {
                RejectedStringHole
            } else {
                StringHole
            },
        )?)
    }

    fn skip_keyless_map(
        &mut self,
        delimited: Delimited,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
        let mut depth = 1usize;
        let mut braces = 0usize;
        let mut holes = 0usize;
        while !self.at_eof()? {
            match self.nth(0)? {
                T::HoleRejected | T::StringRejected => break,
                // The close of the hole this map is read in belongs to that hole.
                T::HoleClose if holes == 0 => break,
                T::HoleClose => holes -= 1,
                T::HoleOpen => holes += 1,
                T::LBracket | T::LParen => depth += 1,
                T::LBrace => braces += 1,
                T::RBracket | T::RParen if depth == 1 => break,
                T::RBracket | T::RParen => depth -= 1,
                T::RBrace if braces == 0 => break,
                T::RBrace => braces -= 1,
                _ => {}
            }
            self.advance()?;
        }
        self.end_delimited(delimited, T::RBracket, MapExpr, work)
    }

    fn unparsed_hole(
        &mut self,
        brace: Span,
        diagnostics_kept: usize,
        entered: usize,
    ) -> Result<(), CompilerError> {
        self.discard_diagnostics(diagnostics_kept)?;
        let first_unparsed = self.unparsed_holes.len();
        // Every hole opened inside this one goes unparsed with it: those already read are still entered, and
        // an inner hole that went unparsed itself took its own off.
        for index in entered..self.entered_holes.len() {
            let nested = self.entered_holes[index];
            self.record_unparsed(nested)?;
        }
        self.meter.work(1)?;
        self.entered_holes.truncate(entered);
        let mut depth = 0u32;
        while !self.at_eof()? {
            match self.nth(0)? {
                T::HoleOpen => {
                    depth += 1;
                    let nested = self.current_span()?.start;
                    self.record_unparsed(nested)?;
                }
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
        if !(self.at(T::HoleClose)? || self.at(T::HoleRejected)?) {
            self.meter.work(1)?;
            self.unparsed_holes.truncate(first_unparsed);
        }
        Ok(())
    }

    fn record_unparsed(&mut self, brace: u32) -> Result<(), CompilerError> {
        let required = next_len(self.meter, self.unparsed_holes.len())?;
        self.meter.nodes(1)?;
        self.meter
            .reserve_vec(&mut self.unparsed_holes, &mut self.hole_capacity, required)?;
        self.meter.work(1)?;
        self.unparsed_holes.push(brace);
        Ok(())
    }
}
