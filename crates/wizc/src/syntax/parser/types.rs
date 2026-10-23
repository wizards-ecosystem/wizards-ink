use super::driver::{Rule, Step, Work};
use super::*;

pub(super) enum Frame {
    Atom,
    Optional,
    List {
        mark: MarkOpened,
        saved: bool,
        kind: NodeKind,
    },
    AfterElement {
        mark: MarkOpened,
        saved: bool,
        kind: NodeKind,
    },
    EndList {
        mark: MarkOpened,
        saved: bool,
        kind: NodeKind,
    },
    FunctionReturn(MarkOpened),
}

impl Parser<'_, '_, '_> {
    pub(super) fn type_step(
        &mut self,
        frame: Frame,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
        match frame {
            Frame::Atom => match self.nth(0)? {
                T::Fn | T::LParen => {
                    let mark = self.open()?;
                    let kind = if self.eat(T::Fn)? { FnType } else { TupleType };
                    self.expect(T::LParen)?;
                    let saved = self.set_nl(false)?;
                    work.push(Step::Type(Frame::List { mark, saved, kind }))?;
                }
                T::Ident => {
                    let mark = self.open()?;
                    self.advance()?;
                    while self.at(T::Dot)? {
                        self.advance()?;
                        self.expect(T::Ident)?;
                    }
                    work.push(Step::Close(mark, PathType))?;
                    if self.at(T::Lt)? {
                        work.push(Step::Parse(Rule::TypeArguments))?;
                    }
                }
                T::Reserved | T::Opaque | T::Interface | T::Conform => {
                    work.emit(self.reserved_error()?)?
                }
                T::Star | T::Amp => {
                    let mark = self.open()?;
                    if self.at(T::Star)? {
                        self.err_here(
                            "no-pointers",
                            format_args!(
                                "{}",
                                "Wizzy has no pointer types: a parameter the function changes is written `name: inout T`, and foreign memory stays behind a component boundary or a generated native binding (ADR-0128)"
                            ),
                        )?;
                    } else {
                        self.err_here(
                            "no-pointers",
                            format_args!(
                                "{}",
                                "Wizzy has no reference types: a parameter the function changes is written `name: inout T`, and every other value is passed as itself"
                            ),
                        )?;
                    }
                    self.advance()?;
                    while matches!(self.nth(0)?, T::Star | T::Amp)
                        || (self.at(T::Ident)?
                            && (self.text_is(self.cur_text()?, "const")?
                                || self.text_is(self.cur_text()?, "mut")?)
                            && matches!(
                                self.nth(1)?,
                                T::Ident | T::LParen | T::Fn | T::Star | T::Amp
                            ))
                    {
                        self.advance()?;
                    }
                    work.schedule([Step::Parse(Rule::Type), Step::Close(mark, ErrorTree)])?;
                }
                _ => work.emit(self.advance_with_error(
                    "expected-type",
                    format_args!("{}", "expected a type"),
                )?)?,
            },
            Frame::Optional => {
                let mut ty = work.closed()?;
                while self.eat(T::Question)? {
                    let optional = self.open_before(ty)?;
                    ty = self.close(optional, OptionalType)?;
                }
                if self.at(T::QuestionQuestion)? {
                    self.err_here(
                        "optional-type-nesting",format_args!("{}", "`??` is the or-else operator, not two optional-type suffixes: write the outer layer as `Option<T?>`"),
                    )?;
                    self.advance()?;
                }
                work.emit(ty)?;
            }
            Frame::List { mark, saved, kind } => {
                self.skip_newlines()?;
                let closer = if kind == TypeArgList {
                    T::Gt
                } else {
                    T::RParen
                };
                if self.at(closer)? || self.at_eof()? {
                    work.push(Step::Type(Frame::EndList { mark, saved, kind }))?;
                } else {
                    work.schedule([
                        Step::Parse(Rule::Type),
                        Step::Type(Frame::AfterElement { mark, saved, kind }),
                    ])?;
                }
            }
            Frame::AfterElement { mark, saved, kind } => {
                self.skip_newlines()?;
                if self.eat(T::Comma)? {
                    work.push(Step::Type(Frame::List { mark, saved, kind }))?;
                } else {
                    work.push(Step::Type(Frame::EndList { mark, saved, kind }))?;
                }
            }
            Frame::EndList { mark, saved, kind } => {
                self.expect(if kind == TypeArgList {
                    T::Gt
                } else {
                    T::RParen
                })?;
                self.restore_nl(saved)?;
                if kind == FnType {
                    work.push(Step::Type(Frame::FunctionReturn(mark)))?;
                    if self.eat(T::Arrow)? {
                        work.push(Step::Parse(Rule::Type))?;
                    }
                } else {
                    work.emit(self.close(mark, kind)?)?;
                }
            }
            Frame::FunctionReturn(mark) => {
                if self.at(T::Uses)? {
                    self.type_uses_row()?;
                }
                work.emit(self.close(mark, FnType)?)?;
            }
        }
        Ok(())
    }
}
