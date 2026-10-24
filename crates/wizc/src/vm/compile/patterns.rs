use super::*;
use crate::vm::code::{Mode as OperandMode, Operand, Place};

#[derive(Clone, Copy)]
enum Mode {
    Test { bindings: bool },
    Bind,
}

enum Step<'a> {
    Visit(PatId, Reg),
    Project(PatId, Reg, u32),
    Release(u32),
    Dispose(Reg, Vec<Vec<u32>>),
    Alternative {
        alternatives: &'a [PatId],
        index: usize,
        value: Reg,
        start: usize,
        hits: Vec<usize>,
        selector: Option<Reg>,
    },
    BindAlternative {
        alternatives: &'a [PatId],
        index: usize,
        value: Reg,
        selector: Reg,
        skip: Option<usize>,
        hits: Vec<usize>,
    },
}

impl<'a> Compiler<'a> {
    fn pattern_needs_test(&self, pat: PatId) -> bool {
        let mut pending = vec![pat];
        while let Some(pat) = pending.pop() {
            if matches!(
                self.tables(self.module()).pat_res.get(&pat),
                Some(PatRes::Variant { .. })
            ) {
                return true;
            }
            match &self.ast(self.module()).pat(pat).kind {
                ast::PatKind::Missing(_) => unreachable!("missing pattern survived checking"),
                ast::PatKind::Wildcard(_) => {}
                ast::PatKind::Tuple(parts) | ast::PatKind::Or(parts) => {
                    pending.extend(parts.iter().copied())
                }
                ast::PatKind::Path {
                    args: Some(args), ..
                } => pending.extend(args.args.iter().map(|arg| arg.pat)),
                ast::PatKind::Path { .. } => {}
                _ => return true,
            }
        }
        false
    }

    fn pattern_has_bindings(&self, pat: PatId) -> bool {
        let mut pending = vec![pat];
        while let Some(pat) = pending.pop() {
            if matches!(
                self.tables(self.module()).pat_res.get(&pat),
                Some(PatRes::Binding(_))
            ) {
                return true;
            }
            match &self.ast(self.module()).pat(pat).kind {
                ast::PatKind::Tuple(parts) | ast::PatKind::Or(parts) => {
                    pending.extend(parts.iter().copied())
                }
                ast::PatKind::Path {
                    args: Some(args), ..
                } => pending.extend(args.args.iter().map(|arg| arg.pat)),
                _ => {}
            }
        }
        false
    }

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

    pub(super) fn pattern(
        &mut self,
        pat: PatId,
        value: Reg,
        fails: &mut Vec<usize>,
        span: Span,
        bindings: bool,
    ) {
        let mut pending = vec![pat];
        while let Some(pat) = pending.pop() {
            match &self.ast(self.module()).pat(pat).kind {
                ast::PatKind::Or(parts) => {
                    if self.pattern_has_bindings(pat) {
                        let selector = self.temp();
                        self.frame().pattern_alternatives.insert(pat, selector);
                        self.emit(Op::Int(selector, 0), span);
                    }
                    pending.extend(parts.iter().rev().copied());
                }
                ast::PatKind::Tuple(parts) => pending.extend(parts.iter().rev().copied()),
                ast::PatKind::Path {
                    args: Some(args), ..
                } => pending.extend(args.args.iter().rev().map(|arg| arg.pat)),
                _ => {}
            }
        }
        self.pattern_walk(pat, value, fails, span, Mode::Test { bindings });
    }

    pub(super) fn bind(&mut self, pat: PatId, value: Reg, span: Span) {
        let start = self.here() as usize;
        self.pattern_walk(pat, value, &mut Vec::new(), span, Mode::Bind);
        let discarded = self.ast(self.module()).pat(pat).span;
        let end = self.here() as usize;
        for pc in start..end {
            if let Op::Store(
                Place {
                    root: Root::Local(reg),
                    path: 0,
                },
                source,
            ) = self.frames.last().expect("binding body").code[pc]
                && source.place
                    != (Place {
                        root: Root::Local(reg),
                        path: 0,
                    })
            {
                self.frame()
                    .acquisitions
                    .push(super::super::memory::Acquisition {
                        pc,
                        reg,
                        binding: true,
                    });
            }
        }
        self.abandon(discarded);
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
                    if matches!(mode, Mode::Test { bindings: false })
                        && !self.pattern_needs_test(pat)
                    {
                        continue;
                    }
                    let part = self.temp();
                    let ty = self.tables(module).pat_tys.get(&pat);
                    let scalar = ty.and_then(scalar_type);
                    let ownership = ty
                        .map(|ty| {
                            self.ownership_class(
                                module,
                                ty,
                                &self.frames.last().expect("a pattern body").param_bounds,
                            )
                        })
                        .unwrap_or(OwnershipClass::None);
                    self.note_ownership(part, ownership);
                    self.set_scalar_hint(part, scalar);
                    let operand_mode = match mode {
                        Mode::Test { .. } => OperandMode::Borrow,
                        Mode::Bind if self.tables(module).linear_pats.contains_key(&pat) => {
                            OperandMode::Move
                        }
                        Mode::Bind => OperandMode::Copy,
                    };
                    self.emit_field(part, value, operand_mode, index, span);
                    pending.push(Step::Visit(pat, part));
                    continue;
                }
                Step::Dispose(value, moved) => {
                    self.dispose_residue(value, moved, span);
                    continue;
                }
                Step::Release(mark) => {
                    if matches!(mode, Mode::Bind) {
                        self.release(mark);
                    }
                    continue;
                }
                Step::Alternative {
                    alternatives,
                    index,
                    value,
                    start,
                    mut hits,
                    selector,
                } => {
                    if let Some(selector) = selector {
                        self.emit(Op::Int(selector, index as i64), span);
                    }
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
                            selector,
                        });
                        pending.push(Step::Visit(alternatives[index + 1], value));
                    }
                    continue;
                }
                Step::BindAlternative {
                    alternatives,
                    index,
                    value,
                    selector,
                    skip,
                    mut hits,
                } => {
                    if let Some(skip) = skip {
                        hits.push(self.emit(Op::Jump(0), span));
                        let next = self.here();
                        self.patch(skip, next);
                    }
                    if index + 1 == alternatives.len() {
                        let end = self.here();
                        for hit in hits {
                            self.patch(hit, end);
                        }
                    } else {
                        let next_index = index + 1;
                        let skip = if next_index + 1 < alternatives.len() {
                            let expected = self.temp();
                            let equal = self.temp();
                            self.emit(Op::Int(expected, next_index as i64), span);
                            self.emit(Op::Eq(equal, selector, expected), span);
                            Some(self.emit(Op::JumpIfFalse(equal, 0), span))
                        } else {
                            None
                        };
                        pending.push(Step::BindAlternative {
                            alternatives,
                            index: next_index,
                            value,
                            selector,
                            skip,
                            hits,
                        });
                        pending.push(Step::Visit(alternatives[next_index], value));
                    }
                    continue;
                }
            };
            let kind = &self.ast(module).pat(pat).kind;
            match kind {
                ast::PatKind::Missing(_) => unreachable!("missing pattern survived checking"),
                ast::PatKind::Wildcard(_) => self.store_pattern_binding(pat, value, span, mode),
                ast::PatKind::Tuple(elems) => {
                    pending.push(Step::Release(self.mark()));
                    if matches!(mode, Mode::Bind)
                        && self.tables(module).linear_pats.contains_key(&pat)
                    {
                        let moved = elems
                            .iter()
                            .enumerate()
                            .filter(|(_, pat)| self.tables(module).linear_pats.contains_key(pat))
                            .map(|(index, _)| vec![index as u32])
                            .collect();
                        pending.push(Step::Dispose(value, moved));
                    }
                    pending.extend(
                        elems
                            .iter()
                            .enumerate()
                            .rev()
                            .map(|(index, &elem)| Step::Project(elem, value, index as u32)),
                    );
                }
                ast::PatKind::Path { .. } => match self.tables(module).pat_res.get(&pat) {
                    Some(PatRes::Binding(_)) => self.store_pattern_binding(pat, value, span, mode),
                    Some(PatRes::Variant {
                        enm,
                        variant,
                        fields,
                    }) => {
                        let fields = fields.clone();
                        pending.push(Step::Release(self.mark()));
                        if matches!(mode, Mode::Test { .. }) {
                            let test = self.temp();
                            self.emit(Op::IsVariant(test, value, *enm, *variant), span);
                            fails.push(self.emit(Op::JumpIfFalse(test, 0), span));
                        } else if self.tables(module).linear_pats.contains_key(&pat) {
                            let moved = fields
                                .iter()
                                .filter(|(_, sub)| {
                                    self.tables(module).linear_pats.contains_key(sub)
                                })
                                .map(|(index, _)| vec![*index])
                                .collect();
                            pending.push(Step::Dispose(value, moved));
                        }
                        pending.extend(
                            fields
                                .iter()
                                .rev()
                                .map(|&(index, sub)| Step::Project(sub, value, index)),
                        );
                    }
                    Some(PatRes::Struct { id, fields }) => {
                        let id = *id;
                        let fields = fields.clone();
                        pending.push(Step::Release(self.mark()));
                        if matches!(mode, Mode::Bind) {
                            if self.checked.world.struct_info(id).is_resource {
                                let args = match self.tables(module).pat_tys.get(&pat) {
                                    Some(Ty::Struct(_, args)) => args,
                                    _ => unreachable!(
                                        "a checked struct pattern has its nominal type"
                                    ),
                                };
                                let bounds =
                                    &self.frames.last().expect("a pattern body").param_bounds;
                                let product_fields = self
                                    .checked
                                    .world
                                    .struct_info(id)
                                    .fields
                                    .iter()
                                    .map(|(_, ty)| {
                                        self.ownership_class(module, &ty.instantiate(args), bounds)
                                    })
                                    .collect();
                                let declaration = Decomposition {
                                    nominal: id,
                                    fields: product_fields,
                                };
                                let product = declaration.product();
                                let index = self
                                    .program
                                    .decompositions
                                    .iter()
                                    .position(|old| *old == declaration)
                                    .unwrap_or_else(|| {
                                        self.program.decompositions.push(declaration);
                                        self.program.decompositions.len() - 1
                                    });
                                self.note_ownership(value, product);
                                self.emit(
                                    Op::Decompose(
                                        value,
                                        Operand::local(value, OperandMode::Move),
                                        index as u32,
                                    ),
                                    span,
                                );
                            }
                            if self.frames.last().expect("a pattern body").ownership[value as usize]
                                == OwnershipClass::Linear
                            {
                                let moved = fields
                                    .iter()
                                    .filter(|(_, pat)| {
                                        self.tables(module).linear_pats.contains_key(pat)
                                    })
                                    .map(|(index, _)| vec![*index])
                                    .collect();
                                pending.push(Step::Dispose(value, moved));
                            }
                        }
                        pending.extend(
                            fields
                                .iter()
                                .rev()
                                .map(|&(index, pat)| Step::Project(pat, value, index)),
                        );
                    }
                    _ => {}
                },
                ast::PatKind::Or(alternatives) if matches!(mode, Mode::Bind) => {
                    if !self.pattern_has_bindings(pat) {
                        continue;
                    }
                    if let Some(&first) = alternatives.first() {
                        let selector = self
                            .frames
                            .last()
                            .expect("a pattern body")
                            .pattern_alternatives[&pat];
                        let skip = if alternatives.len() > 1 {
                            let expected = self.temp();
                            let equal = self.temp();
                            self.emit(Op::Int(expected, 0), span);
                            self.emit(Op::Eq(equal, selector, expected), span);
                            Some(self.emit(Op::JumpIfFalse(equal, 0), span))
                        } else {
                            None
                        };
                        pending.push(Step::BindAlternative {
                            alternatives,
                            index: 0,
                            value,
                            selector,
                            skip,
                            hits: Vec::new(),
                        });
                        pending.push(Step::Visit(first, value));
                    }
                }
                _ if matches!(mode, Mode::Bind) => {
                    self.store_pattern_binding(pat, value, span, mode)
                }
                ast::PatKind::LitInt(n) => {
                    let mark = self.mark();
                    let expected = self.temp();
                    let same = self.temp();
                    self.emit_int(expected, *n, self.pat_ty(pat), span);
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
                    self.emit_int(bound, *lo, self.pat_ty(pat), span);
                    self.emit(Op::Ge(test, value, bound), span);
                    fails.push(self.emit(Op::JumpIfFalse(test, 0), span));
                    self.emit_int(bound, *hi, self.pat_ty(pat), span);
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
                        let selector = self
                            .frames
                            .last()
                            .expect("a pattern body")
                            .pattern_alternatives
                            .get(&pat)
                            .copied();
                        pending.push(Step::Alternative {
                            alternatives,
                            index: 0,
                            value,
                            start: fails.len(),
                            hits: Vec::new(),
                            selector,
                        });
                        pending.push(Step::Visit(first, value));
                    }
                }
            }
        }
    }

    fn store_pattern_binding(&mut self, pat: PatId, value: Reg, span: Span, mode: Mode) {
        if matches!(mode, Mode::Test { bindings: false }) {
            return;
        }
        if let Some(PatRes::Binding(slot)) = self.tables(self.module()).pat_res.get(&pat) {
            let slot = *slot;
            if matches!(mode, Mode::Test { .. }) {
                self.emit(
                    Op::Load(slot, Operand::local(value, OperandMode::Borrow)),
                    span,
                );
            } else {
                let operand_mode = if self.tables(self.module()).linear_pats.contains_key(&pat) {
                    OperandMode::Move
                } else {
                    OperandMode::Copy
                };
                self.emit(
                    Op::Store(
                        Place {
                            root: Root::Local(slot),
                            path: 0,
                        },
                        Operand::local(value, operand_mode),
                    ),
                    span,
                );
            }
        }
    }
}
