use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::syntax::kind::NodeKind;
use crate::syntax::kind::NodeKind::{ErrorTree, LetCondition, TypeArgList};

use super::{
    Delimited, MAX_NESTING, MarkClosed, MarkOpened, Parser, T, controls, expressions, functions,
    literals, next_len, patterns, statements, types,
};

#[derive(Clone, Copy)]
pub(super) enum Rule {
    Expression(u8),
    Block,
    Pattern,
    Type,
    TypeArguments,
    String,
    Statement,
    Function {
        rejected: bool,
    },
    Parameters,
    NestedIf,
    /// The test of an `if` or a `while`: a `Bool` or `let PAT = EXPR`.
    Condition,
}

pub(super) enum Step {
    Parse(Rule),
    Close(MarkOpened, NodeKind),
    RestoreNewlines(bool),
    RestoreDepth(u32),
    Expect(T),
    SkipNewlines,
    Expression(expressions::Frame),
    Literal(literals::Frame),
    Control(controls::Frame),
    Statement(statements::Frame),
    Function(functions::Frame),
    Pattern(patterns::Frame),
    Type(types::Frame),
}

pub(super) struct Work<'meter, M> {
    meter: &'meter M,
    steps: Vec<Step>,
    capacity: u64,
    closed: Option<MarkClosed>,
}

impl<M: Budget> Work<'_, M> {
    pub(super) fn push(&mut self, step: Step) -> Result<(), CompilerError> {
        self.meter.nodes(1)?;
        self.meter.work(1)?;
        let required = next_len(self.meter, self.steps.len())?;
        self.meter
            .reserve_vec(&mut self.steps, &mut self.capacity, required)?;
        self.steps.push(step);
        Ok(())
    }

    pub(super) fn schedule<const N: usize>(
        &mut self,
        steps: [Step; N],
    ) -> Result<(), CompilerError> {
        self.meter.nodes(N as u64)?;
        self.meter.work(N as u64)?;
        let required = self
            .steps
            .len()
            .checked_add(N)
            .ok_or_else(|| self.meter.overflow_error())?;
        self.meter
            .reserve_vec(&mut self.steps, &mut self.capacity, required)?;
        self.steps.extend(steps.into_iter().rev());
        Ok(())
    }

    pub(super) fn emit(&mut self, closed: MarkClosed) -> Result<(), CompilerError> {
        self.meter.work(1)?;
        self.closed = Some(closed);
        Ok(())
    }

    pub(super) fn closed(&self) -> Result<MarkClosed, CompilerError> {
        self.meter.nodes(1)?;
        self.meter.work(1)?;
        Ok(self.closed.expect("completed parser child"))
    }
}

impl<M: Budget> Parser<'_, '_, M> {
    pub(super) fn parse_rule(&mut self, rule: Rule) -> Result<MarkClosed, CompilerError> {
        self.meter.nodes(1)?;
        let mut work = Work {
            meter: self.meter,
            steps: Vec::new(),
            capacity: 0,
            closed: None,
        };
        work.push(Step::Parse(rule))?;
        while !work.steps.is_empty() {
            self.meter.work(1)?;
            let step = work.steps.pop().expect("pending parser step");
            match step {
                Step::Parse(rule) => self.start_rule(rule, &mut work)?,
                Step::Close(mark, kind) => work.emit(self.close(mark, kind)?)?,
                Step::RestoreNewlines(saved) => self.restore_newlines(saved)?,
                Step::RestoreDepth(depth) => self.depth = depth,
                Step::Expect(token) => self.expect(token)?,
                Step::SkipNewlines => self.skip_newlines()?,
                Step::Expression(frame) => self.expression_step(frame, &mut work)?,
                Step::Literal(frame) => self.literal_step(frame, &mut work)?,
                Step::Control(frame) => self.control_step(frame, &mut work)?,
                Step::Statement(frame) => self.statement_step(frame, &mut work)?,
                Step::Function(frame) => self.function_step(frame, &mut work)?,
                Step::Pattern(frame) => self.pattern_step(frame, &mut work)?,
                Step::Type(frame) => self.type_step(frame, &mut work)?,
            }
        }
        work.closed()
    }

    pub(super) fn enter_delimited(
        &mut self,
        mark: MarkOpened,
        newlines_significant: bool,
    ) -> Result<Delimited, CompilerError> {
        let saved_newlines = self.set_newlines(newlines_significant)?;
        Ok(Delimited {
            mark,
            saved_newlines,
        })
    }

    pub(super) fn end_delimited(
        &mut self,
        delimited: Delimited,
        closer: T,
        kind: NodeKind,
        work: &mut Work<'_, M>,
    ) -> Result<(), CompilerError> {
        self.expect(closer)?;
        self.restore_newlines(delimited.saved_newlines)?;
        work.emit(self.close(delimited.mark, kind)?)
    }

    fn start_rule(&mut self, rule: Rule, work: &mut Work<'_, M>) -> Result<(), CompilerError> {
        if matches!(
            rule,
            Rule::Expression(_) | Rule::Block | Rule::Pattern | Rule::Type | Rule::NestedIf
        ) {
            if self.depth >= MAX_NESTING {
                self.too_deep()?;
                let mark = self.open()?;
                self.skip_balanced(matches!(rule, Rule::Type))?;
                work.emit(self.close(mark, ErrorTree)?)?;
                return Ok(());
            }
            work.push(Step::RestoreDepth(self.depth))?;
            self.depth += 1;
        }
        match rule {
            Rule::Expression(min_power) => work.schedule([
                Step::Expression(expressions::Frame::Atom),
                Step::Expression(expressions::Frame::AfterAtom(min_power)),
            ])?,
            Rule::Block => work.push(Step::Statement(statements::Frame::Block))?,
            Rule::Statement => work.push(Step::Statement(statements::Frame::Start))?,
            Rule::Function { rejected } => {
                work.push(Step::Function(functions::Frame::Start { rejected }))?;
            }
            Rule::Parameters => work.push(Step::Function(functions::Frame::Parameters))?,
            Rule::NestedIf => work.push(Step::Control(controls::Frame::If))?,
            Rule::Condition => {
                if self.at(T::Let)? {
                    let mark = self.open()?;
                    self.advance()?;
                    work.schedule([
                        Step::Parse(Rule::Pattern),
                        Step::Expect(T::Eq),
                        Step::SkipNewlines,
                        Step::Parse(Rule::Expression(0)),
                        Step::Close(mark, LetCondition),
                    ])?;
                } else {
                    work.push(Step::Parse(Rule::Expression(0)))?;
                }
            }
            Rule::String => work.push(Step::Literal(literals::Frame::String))?,
            Rule::Pattern => work.schedule([
                Step::Pattern(patterns::Frame::Atom),
                Step::Pattern(patterns::Frame::AfterAtom),
            ])?,
            Rule::Type => {
                let outer = std::mem::replace(&mut self.deepest_type, self.depth);
                work.schedule([
                    Step::Type(types::Frame::Atom),
                    Step::Type(types::Frame::Optional { outer }),
                ])?;
            }
            Rule::TypeArguments => {
                let mark = self.open()?;
                self.expect(T::Lt)?;
                let saved_newlines = self.set_newlines(false)?;
                work.push(Step::Type(types::Frame::List(types::TypeList {
                    mark,
                    saved_newlines,
                    kind: TypeArgList,
                })))?;
            }
        }
        Ok(())
    }
}
