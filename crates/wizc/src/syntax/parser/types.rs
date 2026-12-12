use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::syntax::kind::NodeKind;
use crate::syntax::kind::NodeKind::{
    ErrorTree, FnType, OptionalType, PathType, TupleType, TypeArgList, UsesClause,
};

use super::driver::{Rule, Step, Work};
use super::{MAX_NESTING, MarkClosed, MarkOpened, Parser, T};

pub(super) struct TypeList {
    pub(super) mark: MarkOpened,
    pub(super) saved_newlines: bool,
    pub(super) kind: NodeKind,
}

impl TypeList {
    fn closer(&self) -> T {
        if self.kind == TypeArgList {
            T::Gt
        } else {
            T::RParen
        }
    }
}

pub(super) enum Frame {
    Atom,
    /// The `?` suffixes, each a level above the deepest the type reached; `outer` is the enclosing type's deepest.
    Optional {
        outer: u32,
    },
    List(TypeList),
    AfterElement(TypeList),
    EndList(TypeList),
    FunctionReturn(MarkOpened),
}

impl<M: Budget> Parser<'_, '_, M> {
    pub(super) fn type_step(
        &mut self,
        frame: Frame,
        work: &mut Work<'_, M>,
    ) -> Result<(), CompilerError> {
        match frame {
            Frame::Atom => self.type_atom(work)?,
            Frame::Optional { outer } => {
                let mut ty = work.closed()?;
                self.depth = self.deepest_type;
                while self.at(T::Question)? {
                    if self.depth >= MAX_NESTING {
                        self.too_deep()?;
                        let refused = self.open_before(ty)?;
                        while self.eat(T::Question)? {}
                        ty = self.close(refused, ErrorTree)?;
                        break;
                    }
                    self.depth += 1;
                    self.advance()?;
                    let optional = self.open_before(ty)?;
                    ty = self.close(optional, OptionalType)?;
                }
                self.deepest_type = outer.max(self.depth);
                if self.at(T::QuestionQuestion)? {
                    self.error_here(
                        "optional-type-nesting",
                        format_args!(
                            "`??` is the or-else operator, not two optional-type suffixes: \
                             write the outer layer as `Option<T?>`"
                        ),
                    )?;
                    let refused = self.open_before(ty)?;
                    self.advance()?;
                    ty = self.close(refused, ErrorTree)?;
                }
                work.emit(ty)?;
            }
            Frame::List(list) => {
                self.skip_newlines()?;
                if self.at(list.closer())? || self.at_eof()? {
                    work.push(Step::Type(Frame::EndList(list)))?;
                } else {
                    work.schedule([
                        Step::Parse(Rule::Type),
                        Step::Type(Frame::AfterElement(list)),
                    ])?;
                }
            }
            Frame::AfterElement(list) => {
                self.skip_newlines()?;
                let next = if self.eat(T::Comma)? {
                    Frame::List(list)
                } else {
                    Frame::EndList(list)
                };
                work.push(Step::Type(next))?;
            }
            Frame::EndList(list) => {
                self.expect(list.closer())?;
                self.restore_newlines(list.saved_newlines)?;
                if list.kind == FnType {
                    work.push(Step::Type(Frame::FunctionReturn(list.mark)))?;
                    if self.eat(T::Arrow)? {
                        work.push(Step::Parse(Rule::Type))?;
                    }
                } else {
                    work.emit(self.close(list.mark, list.kind)?)?;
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

    pub(super) fn type_ref(&mut self) -> Result<MarkClosed, CompilerError> {
        self.parse_rule(Rule::Type)
    }

    fn type_atom(&mut self, work: &mut Work<'_, M>) -> Result<(), CompilerError> {
        match self.nth(0)? {
            T::Fn | T::LParen => {
                let mark = self.open()?;
                let kind = if self.eat(T::Fn)? { FnType } else { TupleType };
                self.expect(T::LParen)?;
                let saved_newlines = self.set_newlines(false)?;
                work.push(Step::Type(Frame::List(TypeList {
                    mark,
                    saved_newlines,
                    kind,
                })))?;
            }
            T::Ident => {
                let mark = self.open()?;
                self.advance()?;
                self.path_rest()?;
                work.push(Step::Close(mark, PathType))?;
                if self.at(T::Lt)? {
                    work.push(Step::Parse(Rule::TypeArguments))?;
                }
            }
            T::Reserved | T::Opaque | T::Interface | T::Conform => {
                work.emit(self.reserved_error()?)?;
            }
            T::Star | T::Amp => self.pointer_type(work)?,
            _ => work
                .emit(self.advance_with_error("expected-type", format_args!("expected a type"))?)?,
        }
        Ok(())
    }

    /// The effect row of a function type: several effects are parenthesised, because a bare comma reads as the next parameter.
    fn type_uses_row(&mut self) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.expect(T::Uses)?;
        if self.eat(T::LParen)? {
            let saved = self.set_newlines(false)?;
            loop {
                self.skip_newlines()?;
                if self.at(T::RParen)? || self.at_eof()? {
                    break;
                }
                self.effect_path()?;
                self.skip_newlines()?;
                if !self.eat(T::Comma)? {
                    break;
                }
            }
            self.expect(T::RParen)?;
            self.restore_newlines(saved)?;
        } else {
            self.effect_path()?;
        }
        self.close(mark, UsesClause)?;
        Ok(())
    }

    fn pointer_type(&mut self, work: &mut Work<'_, M>) -> Result<(), CompilerError> {
        let mark = self.open()?;
        if self.at(T::Star)? {
            self.error_here(
                "no-pointers",
                format_args!(
                    "Wizzy has no pointer types: a parameter the function changes \
                     is written `name: inout T`, and foreign memory stays behind a \
                     component boundary or a generated native binding (ADR-0128)"
                ),
            )?;
        } else {
            self.error_here(
                "no-pointers",
                format_args!(
                    "Wizzy has no reference types: a parameter the function \
                     changes is written `name: inout T`, and every other value is \
                     passed as itself"
                ),
            )?;
        }
        self.advance()?;
        while matches!(self.nth(0)?, T::Star | T::Amp)
            || (self.at(T::Ident)?
                && (self.spelled(self.current_text()?, "const")?
                    || self.spelled(self.current_text()?, "mut")?)
                && matches!(
                    self.nth(1)?,
                    T::Ident | T::LParen | T::Fn | T::Star | T::Amp
                ))
        {
            self.advance()?;
        }
        work.schedule([Step::Parse(Rule::Type), Step::Close(mark, ErrorTree)])
    }
}
