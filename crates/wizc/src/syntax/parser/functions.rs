use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::syntax::kind::NodeKind::{
    EffectPath, ErrorTree, FnItem, GenericParam, GenericParamList, Param, ParamList,
    RejectedFunction, UsesClause,
};
use crate::syntax::token::TokenKind;
use wizir::span::Span;

use super::driver::{Rule, Step, Work};
use super::{Delimited, Parser, T, infix_power};

pub(super) enum Frame {
    Start { rejected: bool },
    Return,
    Body,
    Parameters,
    ParameterNext(Delimited),
    ParameterType,
    ParameterDefault,
    ParameterAfter(Delimited),
}

impl<M: Budget> Parser<'_, '_, M> {
    pub(super) fn function_step(
        &mut self,
        frame: Frame,
        work: &mut Work<'_, M>,
    ) -> Result<(), CompilerError> {
        match frame {
            Frame::Start { rejected } => self.function_start(rejected, work)?,
            Frame::Return => {
                if self.at_past_newlines(T::Arrow)? {
                    self.skip_newlines()?;
                    self.advance()?;
                    work.push(Step::Parse(Rule::Type))?;
                }
            }
            Frame::Body => {
                if self.at_past_newlines(T::Uses)? {
                    self.skip_newlines()?;
                    self.uses_clause()?;
                }
                if self.at_past_newlines(T::LBrace)? {
                    self.skip_newlines()?;
                }
            }
            Frame::Parameters => {
                let mark = self.open()?;
                self.expect(T::LParen)?;
                let delimited = self.enter_delimited(mark, false)?;
                work.push(Step::Function(Frame::ParameterNext(delimited)))?;
            }
            Frame::ParameterNext(delimited) => {
                self.skip_newlines()?;
                if self.at(T::RParen)? || self.at_eof()? {
                    self.end_delimited(delimited, T::RParen, ParamList, work)?;
                } else {
                    let parameter = self.open()?;
                    work.schedule([
                        Step::Function(Frame::ParameterType),
                        Step::Function(Frame::ParameterDefault),
                        Step::Close(parameter, Param),
                        Step::Function(Frame::ParameterAfter(delimited)),
                    ])?;
                    if !self.annotated_name()? {
                        work.push(Step::Parse(Rule::Pattern))?;
                    }
                }
            }
            Frame::ParameterType => {
                self.expect_annotation_colon()?;
                self.passing()?;
                work.push(Step::Parse(Rule::Type))?;
            }
            Frame::ParameterDefault => {
                if self.eat(T::Eq)? {
                    self.skip_newlines()?;
                    work.push(Step::Parse(Rule::Expression(0)))?;
                }
            }
            Frame::ParameterAfter(delimited) => {
                self.skip_newlines()?;
                let another =
                    self.at(T::Ident)? && (self.nth(1)? == T::Colon || self.colons_at(1)?);
                if self.eat(T::Comma)? {
                    work.push(Step::Function(Frame::ParameterNext(delimited)))?;
                } else if another {
                    self.expect(T::Comma)?;
                    work.push(Step::Function(Frame::ParameterNext(delimited)))?;
                } else {
                    self.end_delimited(delimited, T::RParen, ParamList, work)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn fn_item(&mut self) -> Result<(), CompilerError> {
        self.parse_rule(Rule::Function { rejected: false })?;
        Ok(())
    }

    pub(super) fn optional_generic_params(&mut self) -> Result<(), CompilerError> {
        if self.at(T::Lt)? {
            self.generic_params()?;
        }
        Ok(())
    }

    pub(super) fn uses_clause(&mut self) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.expect(T::Uses)?;
        loop {
            self.effect_path()?;
            if !self.eat(T::Comma)? {
                break;
            }
            self.skip_newlines()?;
        }
        self.close(mark, UsesClause)?;
        Ok(())
    }

    pub(super) fn effect_path(&mut self) -> Result<(), CompilerError> {
        let effect = self.open()?;
        self.expect(T::Ident)?;
        self.path_rest()?;
        self.close(effect, EffectPath)?;
        Ok(())
    }

    fn function_start(
        &mut self,
        rejected: bool,
        work: &mut Work<'_, M>,
    ) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.eat(T::Pub)?;
        let start = self.current_span()?;
        self.expect(T::Fn)?;
        if rejected {
            let name = self.current_span()?;
            self.expect(T::Ident)?;
            let diagnostic = self.meter.diagnostic(
                "local-named-function",
                Span::new(start.start, name.end),
                format_args!(
                    "named functions are declared at module scope; a local \
                     function value uses `let name = fn(...) {{ ... }}`"
                ),
            )?;
            self.push_diagnostic(diagnostic)?;
        } else if !self.operator_name()? {
            self.expect(T::Ident)?;
        }
        self.optional_generic_params()?;
        work.schedule([
            Step::Parse(Rule::Parameters),
            Step::Function(Frame::Return),
            Step::Function(Frame::Body),
            Step::Parse(Rule::Block),
            Step::Close(mark, if rejected { RejectedFunction } else { FnItem }),
        ])
    }

    pub(super) fn passing(&mut self) -> Result<(), CompilerError> {
        if !self.eat(T::Inout)? && (self.at_read_mode()? || self.at_transfer_mode()?) {
            self.advance()?;
        }
        Ok(())
    }

    fn at_read_mode(&self) -> Result<bool, CompilerError> {
        Ok(self.at(T::Ident)?
            && self.spelled(self.current_text()?, "read")?
            && matches!(self.nth(1)?, T::Ident | T::Fn | T::LParen))
    }

    fn at_transfer_mode(&self) -> Result<bool, CompilerError> {
        Ok(self.at(T::Ident)?
            && self.spelled(self.current_text()?, "transfer")?)
    }

    fn generic_params(&mut self) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.expect(T::Lt)?;
        // The formatter breaks a long parameter list across lines, and its output has to read back.
        let saved = self.set_newlines(false)?;
        loop {
            self.skip_newlines()?;
            self.generic_param()?;
            if !self.eat(T::Comma)? {
                break;
            }
            self.skip_newlines()?;
            if self.at(T::Gt)? {
                break;
            }
        }
        self.skip_newlines()?;
        self.expect(T::Gt)?;
        self.restore_newlines(saved)?;
        self.close(mark, GenericParamList)?;
        Ok(())
    }

    pub(super) fn generic_param(&mut self) -> Result<(), CompilerError> {
        let parameter = self.open()?;
        self.eat(T::Resource)?;
        self.expect(T::Ident)?;
        if self.annotation_colon()? {
            loop {
                self.bound()?;
                if !self.eat(T::Plus)? {
                    break;
                }
            }
        }
        self.close(parameter, GenericParam)?;
        Ok(())
    }

    /// `fn +(...)` or `fn operator==(...)`, then read without a name so the body is still checked.
    fn operator_name(&mut self) -> Result<bool, CompilerError> {
        let named = self.at(T::Ident)? && self.spelled(self.current_text()?, "operator")?;
        let at = usize::from(named);
        let mut end = at;
        while is_operator_token(self.nth(end)?) {
            end += 1;
        }
        if end == at || self.nth(end)? != T::LParen {
            return Ok(false);
        }
        let mark = self.open()?;
        let start = self.current_span()?.start;
        for _ in 0..end {
            self.advance()?;
        }
        let diagnostic = self.meter.diagnostic(
            "no-operator-overloading",
            Span::new(start, self.previous_token_end()?),
            format_args!(
                "Wizzy has no operator overloading: operators are built in and \
                 never run user code, so name the function, `fn plus(a: \
                 Vector, b: Vector)`, and call it as `a.plus(b)`"
            ),
        )?;
        self.push_diagnostic(diagnostic)?;
        self.close(mark, ErrorTree)?;
        Ok(true)
    }

    /// A bound, written as a type; a missing one is reported without taking the `>` or `+` after it.
    fn bound(&mut self) -> Result<(), CompilerError> {
        if matches!(self.nth(0)?, T::Gt | T::Plus) {
            return self.error_here("expected-type", format_args!("expected a type"));
        }
        self.type_ref()?;
        Ok(())
    }
}

fn is_operator_token(kind: TokenKind) -> bool {
    infix_power(kind).is_some()
        || matches!(
            kind,
            T::Bang
                | T::Tilde
                | T::LBracket
                | T::RBracket
                | T::PlusEq
                | T::MinusEq
                | T::StarEq
                | T::SlashEq
                | T::PercentEq
        )
}
