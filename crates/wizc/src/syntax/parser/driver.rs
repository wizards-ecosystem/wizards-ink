use super::*;

pub(super) enum Rule {
    Expression(u8),
    Block,
    Pattern,
    Type,
    TypeArguments,
    String,
    Statement,
    NestedIf,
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
    Pattern(patterns::Frame),
    Type(types::Frame),
}

pub(super) struct Work {
    steps: Vec<Step>,
    closed: Option<MarkClosed>,
}

impl Work {
    pub(super) fn push(&mut self, step: Step) {
        self.steps.push(step);
    }

    pub(super) fn schedule<const N: usize>(&mut self, steps: [Step; N]) {
        self.steps.extend(steps.into_iter().rev());
    }

    pub(super) fn emit(&mut self, closed: MarkClosed) {
        self.closed = Some(closed);
    }

    pub(super) fn closed(&self) -> MarkClosed {
        self.closed.expect("completed parser child")
    }
}

impl Parser<'_> {
    pub(super) fn parse_rule(&mut self, rule: Rule) -> MarkClosed {
        #[cfg(feature = "stack-profile")]
        crate::stack_profile::sample("syntax.parse");
        let mut work = Work {
            steps: vec![Step::Parse(rule)],
            closed: None,
        };
        while let Some(step) = work.steps.pop() {
            match step {
                Step::Parse(rule) => self.start_rule(rule, &mut work),
                Step::Close(mark, kind) => work.emit(self.close(mark, kind)),
                Step::RestoreNewlines(saved) => self.restore_nl(saved),
                Step::RestoreDepth(depth) => self.depth = depth,
                Step::Expect(token) => self.expect(token),
                Step::SkipNewlines => self.skip_newlines(),
                Step::Expression(frame) => self.expression_step(frame, &mut work),
                Step::Literal(frame) => self.literal_step(frame, &mut work),
                Step::Control(frame) => self.control_step(frame, &mut work),
                Step::Statement(frame) => self.statement_step(frame, &mut work),
                Step::Pattern(frame) => self.pattern_step(frame, &mut work),
                Step::Type(frame) => self.type_step(frame, &mut work),
            }
        }
        work.closed()
    }

    fn start_rule(&mut self, rule: Rule, work: &mut Work) {
        if matches!(
            rule,
            Rule::Expression(_) | Rule::Block | Rule::Pattern | Rule::Type | Rule::NestedIf
        ) {
            if self.depth >= MAX_NESTING {
                self.too_deep();
                let mark = self.open();
                self.skip_balanced(matches!(rule, Rule::Type));
                work.emit(self.close(mark, ErrorTree));
                return;
            }
            work.push(Step::RestoreDepth(self.depth));
            self.depth += 1;
        }
        match rule {
            Rule::Expression(min_bp) => work.schedule([
                Step::Expression(expressions::Frame::Atom),
                Step::Expression(expressions::Frame::AfterAtom(min_bp)),
            ]),
            Rule::Block => work.push(Step::Statement(statements::Frame::Block)),
            Rule::Statement => work.push(Step::Statement(statements::Frame::Start)),
            Rule::NestedIf => work.push(Step::Control(controls::Frame::If)),
            Rule::String => work.push(Step::Literal(literals::Frame::String)),
            Rule::Pattern => work.schedule([
                Step::Pattern(patterns::Frame::Atom),
                Step::Pattern(patterns::Frame::AfterAtom),
            ]),
            Rule::Type => work.schedule([
                Step::Type(types::Frame::Atom),
                Step::Type(types::Frame::Optional),
            ]),
            Rule::TypeArguments => {
                let mark = self.open();
                self.expect(T::Lt);
                let saved = self.set_nl(false);
                work.push(Step::Type(types::Frame::List {
                    mark,
                    saved,
                    kind: TypeArgList,
                }));
            }
        }
    }
}
