use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::syntax::kind::NodeKind::{
    AssertStmt, AssignStmt, Block, BreakStmt, ContinueStmt, ErrorTree, ExprStmt, ForStmt, LetStmt,
    LoopStmt, ReturnStmt, WhileStmt,
};

use super::driver::{Rule, Step, Work};
use super::{Delimited, MarkClosed, MarkOpened, Parser, T, is_closer};

pub(super) enum Frame {
    Block,
    BlockNext(Delimited),
    BlockAfter {
        delimited: Delimited,
        before: usize,
    },
    Start,
    BindingType(MarkOpened),
    BindingValue(MarkOpened),
    ForCollection {
        mark: MarkOpened,
        refused_inout: Option<MarkOpened>,
    },
    LoopBody(MarkOpened),
    AssertMessage(MarkOpened),
    Assignment(MarkOpened),
    Jump,
}

impl<M: Budget> Parser<'_, '_, M> {
    pub(super) fn statement_step(
        &mut self,
        frame: Frame,
        work: &mut Work<'_, M>,
    ) -> Result<(), CompilerError> {
        match frame {
            Frame::Block => {
                let mark = self.open()?;
                self.expect(T::LBrace)?;
                let delimited = self.enter_delimited(mark, true)?;
                work.push(Step::Statement(Frame::BlockNext(delimited)))?;
            }
            Frame::BlockNext(delimited) => self.block_next(delimited, work)?,
            Frame::BlockAfter { delimited, before } => {
                self.block_after(delimited, before, work)?;
            }
            Frame::Start => self.statement_start(work)?,
            Frame::BindingType(mark) => {
                work.push(Step::Statement(Frame::BindingValue(mark)))?;
                if self.annotation_colon()? {
                    work.push(Step::Parse(Rule::Type))?;
                }
            }
            Frame::BindingValue(mark) => {
                self.expect(T::Eq)?;
                self.skip_newlines()?;
                work.schedule([Step::Parse(Rule::Expression(0)), Step::Close(mark, LetStmt)])?;
            }
            Frame::ForCollection {
                mark,
                refused_inout,
            } => self.for_collection(mark, refused_inout, work)?,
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
        // A hole inside the skipped statement is passed whole; only the statement's own end stops it.
        let mut holes = 0u32;
        while holes > 0 || !self.at_statement_end()? {
            if self.at_eof()? || self.at_final_rejection()? {
                break;
            }
            match self.nth(0)? {
                T::HoleOpen => holes += 1,
                T::HoleClose | T::HoleRejected if holes > 0 => holes -= 1,
                _ => {}
            }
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
        delimited: Delimited,
        work: &mut Work<'_, M>,
    ) -> Result<(), CompilerError> {
        self.skip_newlines()?;
        if self.at_block_end()? {
            self.end_delimited(delimited, T::RBrace, Block, work)?;
        } else {
            work.schedule([
                Step::Parse(Rule::Statement),
                Step::Statement(Frame::BlockAfter {
                    delimited,
                    before: self.position,
                }),
            ])?;
        }
        Ok(())
    }

    fn block_after(
        &mut self,
        delimited: Delimited,
        before: usize,
        work: &mut Work<'_, M>,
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
        work.push(Step::Statement(Frame::BlockNext(delimited)))
    }

    fn statement_start(&mut self, work: &mut Work<'_, M>) -> Result<(), CompilerError> {
        self.reported_too_deep = false;
        match self.nth(0)? {
            T::Fn if self.nth(1)? == T::Ident => {
                work.push(Step::Parse(Rule::Function { rejected: true }))?;
            }
            T::Let | T::Var => {
                let mark = self.open()?;
                self.advance()?;
                work.push(Step::Statement(Frame::BindingType(mark)))?;
                if !self.annotated_name()? {
                    work.push(Step::Parse(Rule::Pattern))?;
                }
            }
            T::For => {
                let refused_inout = if self.nth(1)? == T::Inout {
                    Some(self.open()?)
                } else {
                    None
                };
                let mark = self.open()?;
                self.advance()?;
                if refused_inout.is_some() {
                    self.error_here(
                        "no-for-inout",
                        format_args!(
                            "`for inout` is not part of Wizzy: loop over the indices and write \
                             the element, `for i in 0..xs.len() {{ xs[i] *= 2 }}`"
                        ),
                    )?;
                    self.advance()?;
                }
                self.note_uncertain_colons()?;
                work.schedule([
                    Step::Parse(Rule::Pattern),
                    Step::Statement(Frame::ForCollection {
                        mark,
                        refused_inout,
                    }),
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
        refused_inout: Option<MarkOpened>,
        work: &mut Work<'_, M>,
    ) -> Result<(), CompilerError> {
        self.expect(T::In)?;
        let Some(statement) = refused_inout else {
            return work.schedule([
                Step::Parse(Rule::Expression(0)),
                Step::Parse(Rule::Block),
                Step::Close(mark, ForStmt),
            ]);
        };
        if self.at(T::Amp)? {
            self.advance()?;
        }
        // Lowered as unreadable, so the refused loop's binder and list raise nothing more.
        work.schedule([
            Step::Parse(Rule::Expression(0)),
            Step::Parse(Rule::Block),
            Step::Close(mark, ErrorTree),
            Step::Close(statement, ExprStmt),
        ])
    }

    fn jump(&mut self, work: &mut Work<'_, M>) -> Result<(), CompilerError> {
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
                    format_args!(
                        "`break` carries no value: a loop is a statement, so assign a \
                         `var` declared before the loop, or `return` the value from a \
                         function that holds the loop"
                    ),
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

    fn while_statement(&mut self, work: &mut Work<'_, M>) -> Result<(), CompilerError> {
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

    fn loop_statement(&mut self, work: &mut Work<'_, M>) -> Result<(), CompilerError> {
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
