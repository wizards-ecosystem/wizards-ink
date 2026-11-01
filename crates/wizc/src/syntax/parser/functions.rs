use super::driver::{Rule, Step, Work};
use super::*;

pub(super) enum Frame {
    Start { rejected: bool },
    Return,
    Body,
    Parameters,
    ParameterNext { mark: MarkOpened, saved: bool },
    ParameterType,
    ParameterDefault,
    ParameterAfter { mark: MarkOpened, saved: bool },
}

impl Parser<'_, '_, '_> {
    pub(super) fn function_step(
        &mut self,
        frame: Frame,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
        match frame {
            Frame::Start { rejected } => {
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
                        format_args!("named functions are declared at module scope; a local function value uses `let name = fn(...) {{ ... }}`"),
                    )?;
                    self.push_diagnostic(diagnostic)?;
                } else if !self.operator_name()? {
                    self.expect(T::Ident)?;
                }
                if self.at(T::Lt)? {
                    self.generic_params()?;
                }
                work.schedule([
                    Step::Parse(Rule::Parameters),
                    Step::Function(Frame::Return),
                    Step::Function(Frame::Body),
                    Step::Parse(Rule::Block),
                    Step::Close(mark, if rejected { RejectedFunction } else { FnItem }),
                ])?;
            }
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
                let saved = self.set_newlines(false)?;
                work.push(Step::Function(Frame::ParameterNext { mark, saved }))?;
            }
            Frame::ParameterNext { mark, saved } => {
                self.skip_newlines()?;
                if self.at(T::RParen)? || self.at_eof()? {
                    self.expect(T::RParen)?;
                    self.restore_newlines(saved)?;
                    work.emit(self.close(mark, ParamList)?)?;
                } else {
                    let parameter = self.open()?;
                    work.schedule([
                        Step::Parse(Rule::Pattern),
                        Step::Function(Frame::ParameterType),
                        Step::Function(Frame::ParameterDefault),
                        Step::Close(parameter, Param),
                        Step::Function(Frame::ParameterAfter { mark, saved }),
                    ])?;
                }
            }
            Frame::ParameterType => {
                self.expect(T::Colon)?;
                if !self.eat(T::Inout)? && self.at_read_mode()? {
                    self.advance()?;
                }
                work.push(Step::Parse(Rule::Type))?;
            }
            Frame::ParameterDefault => {
                if self.eat(T::Eq)? {
                    self.skip_newlines()?;
                    work.push(Step::Parse(Rule::Expression(0)))?;
                }
            }
            Frame::ParameterAfter { mark, saved } => {
                self.skip_newlines()?;
                if self.eat(T::Comma)? {
                    work.push(Step::Function(Frame::ParameterNext { mark, saved }))?;
                } else {
                    self.expect(T::RParen)?;
                    self.restore_newlines(saved)?;
                    work.emit(self.close(mark, ParamList)?)?;
                }
            }
        }
        Ok(())
    }
}
