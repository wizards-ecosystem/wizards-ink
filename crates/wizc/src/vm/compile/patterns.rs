use super::*;
use crate::vm::code::{Mode as OperandMode, Operand, Place};

#[derive(Clone, Copy)]
enum Mode {
    Test,
    Bind,
}

enum Step<'a> {
    Visit(PatId, Reg),
    Project(PatId, Reg, u32),
    Release(u32),
    Alternative {
        alternatives: &'a [PatId],
        index: usize,
        value: Reg,
        start: usize,
        hits: Vec<usize>,
    },
}

impl<'a> Compiler<'a> {
    pub(super) fn initialize_wildcards(&mut self, pat: PatId, span: Span) {
        let module = self.module();
        let mut pending = vec![pat];
        while let Some(pat) = pending.pop() {
            match &self.ast(module).pat(pat).kind {
                ast::PatKind::Wildcard(_) => {
                    if let Some(PatRes::Binding(slot)) = self.tables(module).pat_res.get(&pat) {
                        let mark = self.mark();
                        let unit = self.temp();
                        self.emit(Op::Unit(unit), span);
                        self.emit(
                            Op::Store(
                                Place {
                                    root: Root::Local(*slot),
                                    path: 0,
                                },
                                Operand::local(unit, OperandMode::Copy),
                            ),
                            span,
                        );
                        self.release(mark);
                    }
                }
                ast::PatKind::Tuple(parts) | ast::PatKind::Or(parts) => {
                    pending.extend(parts.iter().rev().copied())
                }
                ast::PatKind::Path {
                    args: Some(args), ..
                } => pending.extend(args.args.iter().rev().map(|arg| arg.pat)),
                _ => {}
            }
        }
    }

    pub(super) fn pattern(&mut self, pat: PatId, value: Reg, fails: &mut Vec<usize>, span: Span) {
        self.pattern_walk(pat, value, fails, span, Mode::Test);
    }

    pub(super) fn bind(&mut self, pat: PatId, value: Reg, span: Span) {
        self.pattern_walk(pat, value, &mut Vec::new(), span, Mode::Bind);
    }

    fn pattern_walk(
        &mut self,
        pat: PatId,
        value: Reg,
        fails: &mut Vec<usize>,
        span: Span,
        mode: Mode,
    ) {
        let module = self.module();
        let mut pending = vec![Step::Visit(pat, value)];
        while let Some(step) = pending.pop() {
            let (pat, value) = match step {
                Step::Visit(pat, value) => (pat, value),
                Step::Project(pat, value, index) => {
                    let part = self.temp();
                    let scalar = self.tables(module).pat_tys.get(&pat).and_then(scalar_type);
                    self.set_scalar_hint(part, scalar);
                    self.emit(
                        Op::Project(part, Operand::local(value, OperandMode::Copy), index),
                        span,
                    );
                    pending.push(Step::Visit(pat, part));
                    continue;
                }
                Step::Release(mark) => {
                    self.release(mark);
                    continue;
                }
                Step::Alternative {
                    alternatives,
                    index,
                    value,
                    start,
                    mut hits,
                } => {
                    if index + 1 == alternatives.len() {
                        let body = self.here();
                        for hit in hits {
                            self.patch(hit, body);
                        }
                    } else {
                        let alt_fails = fails.split_off(start);
                        hits.push(self.emit(Op::Jump(0), span));
                        let next = self.here();
                        for fail in alt_fails {
                            self.patch(fail, next);
                        }
                        pending.push(Step::Alternative {
                            alternatives,
                            index: index + 1,
                            value,
                            start,
                            hits,
                        });
                        pending.push(Step::Visit(alternatives[index + 1], value));
                    }
                    continue;
                }
            };
            let kind = &self.ast(module).pat(pat).kind;
            match kind {
                ast::PatKind::Missing => {}
                ast::PatKind::Wildcard(_) => self.store_pattern_binding(pat, value, span),
                ast::PatKind::Tuple(elems) => {
                    pending.push(Step::Release(self.mark()));
                    pending.extend(
                        elems
                            .iter()
                            .enumerate()
                            .rev()
                            .map(|(index, &elem)| Step::Project(elem, value, index as u32)),
                    );
                }
                ast::PatKind::Path { args, .. } => {
                    match self.tables(module).pat_res.get(&pat) {
                        Some(PatRes::Binding(slot)) => {
                            self.emit(
                                Op::Store(
                                    Place {
                                        root: Root::Local(*slot),
                                        path: 0,
                                    },
                                    Operand::local(value, OperandMode::Copy),
                                ),
                                span,
                            );
                        }
                        Some(PatRes::Variant { enm, variant }) if matches!(mode, Mode::Test) => {
                            pending.push(Step::Release(self.mark()));
                            let test = self.temp();
                            self.emit(Op::IsVariant(test, value, *enm, *variant), span);
                            fails.push(self.emit(Op::JumpIfFalse(test, 0), span));
                            if let Some(args) = args {
                                pending.extend(args.args.iter().enumerate().rev().map(
                                    |(index, arg)| Step::Project(arg.pat, value, index as u32),
                                ));
                            }
                        }
                        Some(PatRes::Struct { fields, .. }) => {
                            pending.push(Step::Release(self.mark()));
                            pending.extend(
                                fields
                                    .iter()
                                    .rev()
                                    .map(|&(index, pat)| Step::Project(pat, value, index)),
                            );
                        }
                        _ => {}
                    }
                }
                _ if matches!(mode, Mode::Bind) => self.store_pattern_binding(pat, value, span),
                ast::PatKind::LitInt(n) => {
                    let mark = self.mark();
                    let expected = self.temp();
                    let same = self.temp();
                    self.emit(Op::Int(expected, *n), span);
                    self.emit(Op::Eq(same, value, expected), span);
                    fails.push(self.emit(Op::JumpIfFalse(same, 0), span));
                    self.release(mark);
                }
                ast::PatKind::LitBool(b) => {
                    let mark = self.mark();
                    let expected = self.temp();
                    let same = self.temp();
                    self.emit(Op::Bool(expected, *b), span);
                    self.emit(Op::Eq(same, value, expected), span);
                    fails.push(self.emit(Op::JumpIfFalse(same, 0), span));
                    self.release(mark);
                }
                ast::PatKind::LitStr(text) => {
                    let mark = self.mark();
                    let pool = self.program.intern_string(text);
                    let expected = self.temp();
                    let same = self.temp();
                    self.emit(Op::Str(expected, pool), span);
                    self.emit(Op::Eq(same, value, expected), span);
                    fails.push(self.emit(Op::JumpIfFalse(same, 0), span));
                    self.release(mark);
                }
                ast::PatKind::Range { lo, hi, inclusive } => {
                    let mark = self.mark();
                    let bound = self.temp();
                    let test = self.temp();
                    self.emit(Op::Int(bound, *lo), span);
                    self.emit(Op::Ge(test, value, bound), span);
                    fails.push(self.emit(Op::JumpIfFalse(test, 0), span));
                    self.emit(Op::Int(bound, *hi), span);
                    let op = if *inclusive {
                        Op::Le(test, value, bound)
                    } else {
                        Op::Lt(test, value, bound)
                    };
                    self.emit(op, span);
                    fails.push(self.emit(Op::JumpIfFalse(test, 0), span));
                    self.release(mark);
                }
                ast::PatKind::Or(alternatives) => {
                    if let Some(&first) = alternatives.first() {
                        pending.push(Step::Alternative {
                            alternatives,
                            index: 0,
                            value,
                            start: fails.len(),
                            hits: Vec::new(),
                        });
                        pending.push(Step::Visit(first, value));
                    }
                }
            }
        }
    }

    fn store_pattern_binding(&mut self, pat: PatId, value: Reg, span: Span) {
        if let Some(PatRes::Binding(slot)) = self.tables(self.module()).pat_res.get(&pat) {
            self.emit(
                Op::Store(
                    Place {
                        root: Root::Local(*slot),
                        path: 0,
                    },
                    Operand::local(value, OperandMode::Copy),
                ),
                span,
            );
        }
    }
}
