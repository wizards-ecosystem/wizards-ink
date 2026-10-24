use super::driver::{Rule, Step, Work};
use super::*;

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
                let saved = self.set_nl(true)?;
                work.push(Step::Statement(Frame::BlockNext { mark, saved }))?;
            }
            Frame::BlockNext { mark, saved } => {
                self.skip_newlines()?;
                if matches!(
                    self.nth(0)?,
                    T::RBrace | T::HoleRejected | T::StringRejected
                ) || self.at_eof()?
                {
                    self.expect(T::RBrace)?;
                    self.restore_nl(saved)?;
                    work.emit(self.close(mark, Block)?)?;
                } else {
                    work.schedule([
                        Step::Parse(Rule::Statement),
                        Step::Statement(Frame::BlockAfter {
                            mark,
                            saved,
                            before: self.pos,
                        }),
                    ])?;
                }
            }
            Frame::BlockAfter {
                mark,
                saved,
                before,
            } => {
                if !matches!(
                    self.nth(0)?,
                    T::Newline | T::HoleRejected | T::StringRejected
                ) && !self.at(T::RBrace)?
                    && !self.at_eof()?
                {
                    self.err_here(
                        "expected",
                        format_args!("{}", "expected a newline to end the statement"),
                    )?;
                    self.sync_stmt()?;
                }
                if self.pos == before {
                    self.sync_stmt()?;
                    if self.pos == before
                        && !matches!(self.nth(0)?, T::HoleRejected | T::StringRejected)
                    {
                        self.advance()?;
                    }
                }
                work.push(Step::Statement(Frame::BlockNext { mark, saved }))?;
            }
            Frame::Start => {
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
                    T::While => {
                        let mark = self.open()?;
                        self.advance()?;
                        work.schedule([Step::Parse(Rule::Block), Step::Close(mark, WhileStmt)])?;
                        if self.at(T::LBrace)? {
                            self.err_here(
                                "while-needs-condition",
                                format_args!(
                                    "{}",
                                    "`while` needs a `Bool` condition or `let PAT = EXPR` before its block"
                                ),
                            )?;
                        } else {
                            work.push(Step::Parse(Rule::Condition))?;
                        }
                    }
                    T::Loop => {
                        let mark = self.open()?;
                        self.advance()?;
                        work.push(Step::Statement(Frame::LoopBody(mark)))?;
                        if !self.at(T::LBrace)? {
                            self.err_here("loop-has-condition",format_args!("{}", "`loop` takes no condition: use `while condition` for a pre-test loop"))?;
                            if !self.at_eof()? {
                                work.push(Step::Parse(Rule::Expression(0)))?;
                            }
                        }
                    }
                    T::Break | T::Continue | T::Return => {
                        work.push(Step::Statement(Frame::Jump))?
                    }
                    T::Assert => {
                        let mark = self.open()?;
                        self.advance()?;
                        work.schedule([
                            Step::Parse(Rule::Expression(0)),
                            Step::Statement(Frame::AssertMessage(mark)),
                        ])?;
                    }
                    T::Reserved if self.text_is(self.cur_text()?, "do")? => {
                        work.emit(self.reserved_error()?)?
                    }
                    _ => {
                        let mark = self.open()?;
                        work.schedule([
                            Step::Parse(Rule::Expression(0)),
                            Step::Statement(Frame::Assignment(mark)),
                        ])?;
                    }
                }
            }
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
            Frame::ForCollection { mark, inout } => {
                self.expect(T::In)?;
                if inout {
                    if self.at(T::Amp)? {
                        if !self.flush_right()? {
                            self.err_here(
                                "amp-spacing",
                                format_args!(
                                    "{}",
                                    "`&` must be flush against the collection it mutates"
                                ),
                            )?;
                        }
                        self.advance()?;
                    } else {
                        self.err_here(
                            "inout-needs-ref",
                            format_args!(
                                "{}",
                                "mutating iteration needs `&` before its collection place"
                            ),
                        )?;
                    }
                }
                work.schedule([
                    Step::Parse(Rule::Expression(0)),
                    Step::Parse(Rule::Block),
                    Step::Close(mark, ForStmt),
                ])?;
            }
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
            Frame::Jump => {
                let mark = self.open()?;
                let kind = match self.nth(0)? {
                    T::Break => BreakStmt,
                    T::Continue => ContinueStmt,
                    _ => ReturnStmt,
                };
                self.advance()?;
                work.push(Step::Close(mark, kind))?;
                if kind == ReturnStmt
                    && !self.at(T::Newline)?
                    && !self.at(T::RBrace)?
                    && !self.at_eof()?
                {
                    work.push(Step::Parse(Rule::Expression(0)))?;
                } else if kind != ReturnStmt
                    && !self.at(T::Newline)?
                    && !self.at(T::Comma)?
                    && !self.at_eof()?
                    && !is_closer(self.nth(0)?)
                {
                    if kind == ContinueStmt {
                        self.err_here(
                            "no-loop-values",
                            format_args!(
                                "{}",
                                "`continue` carries no value: it starts the next pass of the nearest loop"
                            ),
                        )?;
                    } else {
                        self.err_here(
                            "no-loop-values",
                            format_args!(
                                "{}",
                                "`break` carries no value: a loop is a statement, so assign a `var` declared before the loop, or `return` the value from a function that holds the loop"
                            ),
                        )?;
                    }
                    let value = self.open()?;
                    work.schedule([
                        Step::Parse(Rule::Expression(0)),
                        Step::Close(value, ErrorTree),
                    ])?;
                }
            }
        }
        Ok(())
    }
}
