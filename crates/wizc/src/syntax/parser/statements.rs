use crate::compiler_control::CompilerError;
use crate::syntax::kind::NodeKind::{
    AssertStmt, AssignStmt, Block, BreakStmt, ContinueStmt, ErrorTree, ExprStmt, ForStmt, LetStmt,
    LoopStmt, ReturnStmt, WhileStmt,
};

use super::driver::{Rule, Step, Work};
use super::{MarkClosed, MarkOpened, Parser, T, is_closer};

pub(super) enum Frame {
    Block,
    BlockNext {
        mark: MarkOpened,
        saved: bool,
    },
    BlockAfter {
        mark: MarkOpened,
        saved: bool,
        before: usize,
    },
    Start,
    BindingType(MarkOpened),
    BindingValue(MarkOpened),
    ForCollection {
        mark: MarkOpened,
        inout: bool,
    },
    LoopBody(MarkOpened),
    AssertMessage(MarkOpened),
    Assignment(MarkOpened),
    Jump,
}

impl Parser<'_, '_, '_> {
    pub(super) fn statement_step(
        &mut self,
        frame: Frame,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
        match frame {
            Frame::Block => {
                let mark = self.open()?;
                self.expect(T::LBrace)?;
                let saved = self.set_newlines(true)?;
                work.push(Step::Statement(Frame::BlockNext { mark, saved }))?;
            }
            Frame::BlockNext { mark, saved } => self.block_next(mark, saved, work)?,
            Frame::BlockAfter {
                mark,
                saved,
                before,
            } => self.block_after(mark, saved, before, work)?,
            Frame::Start => self.statement_start(work)?,
            Frame::BindingType(mark) => {
                work.push(Step::Statement(Frame::BindingValue(mark)))?;
                if self.eat(T::Colon)? {
                    work.push(Step::Parse(Rule::Type))?;
                }
            }
            Frame::BindingValue(mark) => {
                self.expect(T::Eq)?;
                self.skip_newlines()?;
                work.schedule([Step::Parse(Rule::Expression(0)), Step::Close(mark, LetStmt)])?;
            }
            Frame::ForCollection { mark, inout } => self.for_collection(mark, inout, work)?,
            Frame::LoopBody(mark) => {
                work.push(Step::Close(mark, LoopStmt))?;
                if self.at(T::LBrace)? {
                    work.push(Step::Parse(Rule::Block))?;
                } else {
                    self.expect(T::LBrace)?;
                }
            }
            Frame::AssertMessage(mark) => {
                work.push(Step::Close(mark, AssertStmt))?;
                if self.eat(T::Comma)? {
                    self.skip_newlines()?;
                    work.push(Step::Parse(Rule::Expression(0)))?;
                }
            }
            Frame::Assignment(mark) => {
                if matches!(
                    self.nth(0)?,
                    T::Eq | T::PlusEq | T::MinusEq | T::StarEq | T::SlashEq | T::PercentEq
                ) {
                    self.advance()?;
                    self.skip_newlines()?;
                    work.schedule([
                        Step::Parse(Rule::Expression(0)),
                        Step::Close(mark, AssignStmt),
                    ])?;
                } else {
                    work.emit(self.close(mark, ExprStmt)?)?;
                }
            }
            Frame::Jump => self.jump(work)?,
        }
        Ok(())
    }

    pub(super) fn sync_statement(&mut self) -> Result<(), CompilerError> {
        if self.at_statement_end()? {
            return Ok(());
        }
        let mark = self.open()?;
        while !self.at_statement_end()? {
            self.advance()?;
        }
        self.close(mark, ErrorTree)?;
        Ok(())
    }

    pub(super) fn block(&mut self) -> Result<MarkClosed, CompilerError> {
        self.parse_rule(Rule::Block)
    }

    fn block_next(
        &mut self,
        mark: MarkOpened,
        saved: bool,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
        self.skip_newlines()?;
        if self.at_block_end()? {
            self.end_delimited(mark, saved, T::RBrace, Block, work)?;
        } else {
            work.schedule([
                Step::Parse(Rule::Statement),
                Step::Statement(Frame::BlockAfter {
                    mark,
                    saved,
                    before: self.position,
                }),
            ])?;
        }

        Ok(())
    }

    fn block_after(
        &mut self,
        mark: MarkOpened,
        saved: bool,
        before: usize,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
        if !self.at_statement_end()? {
            self.error_here(
                "expected",
                format_args!("expected a newline to end the statement"),
            )?;
            self.sync_statement()?;
        }
        if self.position == before {
            self.sync_statement()?;
            if self.position == before && !self.at_rejected()? {
                self.advance()?;
            }
        }
        work.push(Step::Statement(Frame::BlockNext { mark, saved }))?;

        Ok(())
    }

    fn statement_start(&mut self, work: &mut Work<'_, '_>) -> Result<(), CompilerError> {
        self.reported_too_deep = false;
        match self.nth(0)? {
            T::Fn if self.nth(1)? == T::Ident => {
                work.push(Step::Parse(Rule::Function { rejected: true }))?;
            }
            T::Let | T::Var => {
                let mark = self.open()?;
                self.advance()?;
                work.schedule([
                    Step::Parse(Rule::Pattern),
                    Step::Statement(Frame::BindingType(mark)),
                ])?;
            }
            T::For => {
                let mark = self.open()?;
                self.advance()?;
                let inout = self.eat(T::Inout)?;
                work.schedule([
                    Step::Parse(Rule::Pattern),
                    Step::Statement(Frame::ForCollection { mark, inout }),
                ])?;
            }
            T::While => self.while_statement(work)?,
            T::Loop => self.loop_statement(work)?,
            T::Break | T::Continue | T::Return => work.push(Step::Statement(Frame::Jump))?,
            T::Assert => {
                let mark = self.open()?;
                self.advance()?;
                work.schedule([
                    Step::Parse(Rule::Expression(0)),
                    Step::Statement(Frame::AssertMessage(mark)),
                ])?;
            }
            T::Reserved if self.spelled(self.current_text()?, "do")? => {
                work.emit(self.reserved_error()?)?;
            }
            _ => {
                let mark = self.open()?;
                work.schedule([
                    Step::Parse(Rule::Expression(0)),
                    Step::Statement(Frame::Assignment(mark)),
                ])?;
            }
        }

        Ok(())
    }

    fn for_collection(
        &mut self,
        mark: MarkOpened,
        inout: bool,
        work: &mut Work<'_, '_>,
    ) -> Result<(), CompilerError> {
        self.expect(T::In)?;
        if inout {
            if self.at(T::Amp)? {
                if !self.flush_right()? {
                    self.error_here(
                        "amp-spacing",
                        format_args!("`&` must be flush against the collection it mutates"),
                    )?;
                }
                self.advance()?;
            } else {
                self.error_here(
                    "inout-needs-ref",
                    format_args!("mutating iteration needs `&` before its collection place"),
                )?;
            }
        }
        work.schedule([
            Step::Parse(Rule::Expression(0)),
            Step::Parse(Rule::Block),
            Step::Close(mark, ForStmt),
        ])?;

        Ok(())
    }

    fn jump(&mut self, work: &mut Work<'_, '_>) -> Result<(), CompilerError> {
        let mark = self.open()?;
        let kind = match self.nth(0)? {
            T::Break => BreakStmt,
            T::Continue => ContinueStmt,
            _ => ReturnStmt,
        };
        self.advance()?;
        work.push(Step::Close(mark, kind))?;
        if kind == ReturnStmt && !self.at(T::Newline)? && !self.at(T::RBrace)? && !self.at_eof()? {
            work.push(Step::Parse(Rule::Expression(0)))?;
        } else if kind != ReturnStmt
            && !self.at(T::Newline)?
            && !self.at(T::Comma)?
            && !self.at_eof()?
            && !is_closer(self.nth(0)?)
        {
            if kind == ContinueStmt {
                self.error_here(
                    "no-loop-values",
                    format_args!(
                        "`continue` carries no value: it starts the next pass of the nearest loop"
                    ),
                )?;
            } else {
                self.error_here(
                            "no-loop-values",
                            format_args!("`break` carries no value: a loop is a statement, so assign a `var` declared before the loop, or `return` the value from a function that holds the loop"),
                        )?;
            }
            let value = self.open()?;
            work.schedule([
                Step::Parse(Rule::Expression(0)),
                Step::Close(value, ErrorTree),
            ])?;
        }

        Ok(())
    }

    fn while_statement(&mut self, work: &mut Work<'_, '_>) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.advance()?;
        work.schedule([Step::Parse(Rule::Block), Step::Close(mark, WhileStmt)])?;
        if self.at(T::LBrace)? {
            self.error_here(
                "while-needs-condition",
                format_args!(
                    "`while` needs a `Bool` condition or `let PAT = EXPR` before its block"
                ),
            )?;
        } else {
            work.push(Step::Parse(Rule::Condition))?;
        }

        Ok(())
    }

    fn loop_statement(&mut self, work: &mut Work<'_, '_>) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.advance()?;
        work.push(Step::Statement(Frame::LoopBody(mark)))?;
        if !self.at(T::LBrace)? {
            self.error_here(
                "loop-has-condition",
                format_args!(
                    "`loop` takes no condition: use `while condition` for a pre-test loop"
                ),
            )?;
            if !self.at_eof()? {
                work.push(Step::Parse(Rule::Expression(0)))?;
            }
        }

        Ok(())
    }
}
