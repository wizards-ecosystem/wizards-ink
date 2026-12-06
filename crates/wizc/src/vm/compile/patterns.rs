use crate::ast::{self, PatId};
use crate::check::PatRes;
use crate::check::types::{EnumId, StructId, Ty};
use crate::numeric::Exact;
use crate::span::Span;
use crate::vm::code::{
    Decomposition, Mode as OperandMode, Op, Operand, OwnershipClass, Place, Reg, Root, local_place,
};

use super::{Compiler, moved_or_copied, scalar_type};

#[derive(Clone, Copy)]
enum Mode {
    Test { bindings: bool },
    Bind,
}

enum Step<'alternatives> {
    Visit(PatId, Reg),
    Project(PatId, Reg, u32),
    Release(u32),
    Dispose(Reg, Vec<Vec<u32>>),
    Alternative(Alternative<'alternatives>),
    BindAlternative(BindAlternative<'alternatives>),
}

struct Alternative<'alternatives> {
    alternatives: &'alternatives [PatId],
    index: usize,
    value: Reg,
    start: usize,
    hits: Vec<usize>,
    selector: Option<Reg>,
}

struct BindAlternative<'alternatives> {
    alternatives: &'alternatives [PatId],
    index: usize,
    value: Reg,
    selector: Reg,
    skip: Option<usize>,
    hits: Vec<usize>,
}

struct PatternWalk<'fails, 'alternatives> {
    pending: Vec<Step<'alternatives>>,
    fails: &'fails mut Vec<usize>,
    span: Span,
    mode: Mode,
}

impl<'checked> Compiler<'checked> {
    pub(super) fn initialize_wildcards(&mut self, pat: PatId, span: Span) {
        let module = self.module();
        let mut pending = vec![pat];
        while let Some(pat) = pending.pop() {
            match &self.ast(module).pat(pat).kind {
                ast::PatKind::Wildcard(_) => {
                    if let Some(&PatRes::Binding(slot)) =
                        self.tables(module).pattern_resolutions.get(&pat)
                    {
                        self.store_unit(slot, span);
                    }
                }
                ast::PatKind::Tuple(parts) | ast::PatKind::Or(parts) => {
                    pending.extend(parts.iter().rev().copied());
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
                    if self.pattern_binds(pat) {
                        let selector = self.temp();
                        self.frame_mut().pattern_alternatives.insert(pat, selector);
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
            if let Op::Store(local_place!(reg), source) = self.frame().code[pc]
                && source.place
                    != (Place {
                        root: Root::Local(reg),
                        path: 0,
                    })
            {
                self.frame_mut()
                    .acquisitions
                    .push(crate::vm::memory::Acquisition {
                        pc,
                        reg,
                        binding: true,
                    });
            }
        }
        self.abandon(discarded);
    }

    fn store_unit(&mut self, slot: Reg, span: Span) {
        let mark = self.mark();
        let unit = self.temp();
        self.emit(Op::Unit(unit), span);
        let place = Place {
            root: Root::Local(slot),
            path: 0,
        };
        self.emit(
            Op::Store(place, Operand::local(unit, OperandMode::Copy)),
            span,
        );
        self.release(mark);
    }

    /// Whether binding this pattern names a binding or takes a resource apart.
    fn pattern_binds(&self, pat: PatId) -> bool {
        let mut pending = vec![pat];
        while let Some(pat) = pending.pop() {
            match self.tables(self.module()).pattern_resolutions.get(&pat) {
                Some(PatRes::Binding(_)) => return true,
                Some(PatRes::Struct { id, .. }) if self.checked.world.struct_info(*id).resource => {
                    return true;
                }
                _ => {}
            }
            match &self.ast(self.module()).pat(pat).kind {
                ast::PatKind::Tuple(parts) | ast::PatKind::Or(parts) => {
                    pending.extend(parts.iter().copied());
                }
                ast::PatKind::Path {
                    args: Some(args), ..
                } => pending.extend(args.args.iter().map(|arg| arg.pat)),
                _ => {}
            }
        }
        false
    }

    fn pattern_walk(
        &mut self,
        pat: PatId,
        value: Reg,
        fails: &mut Vec<usize>,
        span: Span,
        mode: Mode,
    ) {
        let mut walk = PatternWalk {
            pending: vec![Step::Visit(pat, value)],
            fails,
            span,
            mode,
        };
        while let Some(step) = walk.pending.pop() {
            match step {
                Step::Visit(pat, value) => self.visit_pattern(&mut walk, pat, value),
                Step::Project(pat, value, index) => {
                    self.project_pattern(&mut walk, pat, value, index);
                }
                Step::Release(mark) => {
                    if matches!(mode, Mode::Bind) {
                        self.release(mark);
                    }
                }
                Step::Dispose(value, moved) => self.dispose_residue(value, moved, span),
                Step::Alternative(alternative) => self.after_alternative(&mut walk, alternative),
                Step::BindAlternative(alternative) => {
                    self.after_bind_alternative(&mut walk, alternative);
                }
            }
        }
    }

    fn visit_pattern(&mut self, walk: &mut PatternWalk<'_, 'checked>, pat: PatId, value: Reg) {
        let (span, mode) = (walk.span, walk.mode);
        let module = self.module();
        let kind = &self.ast(module).pat(pat).kind;
        match kind {
            ast::PatKind::Missing(_) => unreachable!("missing pattern survived checking"),
            // A copyable part a wildcard matches stays with the value it was read from ([ADR-0209]).
            ast::PatKind::Wildcard(_) if !self.wildcard_owns(pat) => {}
            ast::PatKind::Wildcard(_) => self.store_pattern_binding(pat, value, span, mode),
            ast::PatKind::Tuple(elements) => self.tuple_pattern(walk, pat, value, elements),
            ast::PatKind::Path { .. } => match self.tables(module).pattern_resolutions.get(&pat) {
                Some(PatRes::Binding(_)) => self.store_pattern_binding(pat, value, span, mode),
                Some(PatRes::Variant {
                    enumeration,
                    variant,
                    fields,
                }) => self.variant_pattern(walk, pat, value, (*enumeration, *variant), fields),
                Some(PatRes::Struct { id, fields }) => {
                    self.struct_pattern(walk, pat, value, *id, fields);
                }
                _ => {}
            },
            ast::PatKind::Or(alternatives) if matches!(mode, Mode::Bind) => {
                self.bind_alternatives(walk, pat, value, alternatives);
            }
            _ if matches!(mode, Mode::Bind) => self.store_pattern_binding(pat, value, span, mode),
            ast::PatKind::LitInt(literal) => {
                let mark = self.mark();
                let expected = self.temp();
                let same = self.temp();
                self.emit_int(expected, *literal, self.pat_ty(pat), span);
                self.equality_test(walk, same, value, expected);
                self.release(mark);
            }
            ast::PatKind::LitBool(literal) => {
                let mark = self.mark();
                let expected = self.temp();
                let same = self.temp();
                self.emit(Op::Bool(expected, *literal), span);
                self.equality_test(walk, same, value, expected);
                self.release(mark);
            }
            ast::PatKind::LitStr(text) => {
                let mark = self.mark();
                let pool = self.program.intern_string(text);
                let expected = self.temp();
                let same = self.temp();
                self.emit(Op::Str(expected, pool), span);
                self.equality_test(walk, same, value, expected);
                self.release(mark);
            }
            ast::PatKind::Range { lo, hi, inclusive } => {
                self.range_pattern(walk, pat, value, (*lo, *hi), *inclusive);
            }
            ast::PatKind::Or(alternatives) => {
                if let Some(&first) = alternatives.first() {
                    let selector = self.frame().pattern_alternatives.get(&pat).copied();
                    walk.pending.push(Step::Alternative(Alternative {
                        alternatives,
                        index: 0,
                        value,
                        start: walk.fails.len(),
                        hits: Vec::new(),
                        selector,
                    }));
                    walk.pending.push(Step::Visit(first, value));
                }
            }
        }
    }

    fn project_pattern(
        &mut self,
        walk: &mut PatternWalk<'_, 'checked>,
        pat: PatId,
        value: Reg,
        index: u32,
    ) {
        let (span, mode) = (walk.span, walk.mode);
        let module = self.module();
        if matches!(mode, Mode::Test { bindings: false }) && !self.pattern_needs_test(pat) {
            return;
        }
        let part = self.temp();
        let ty = self.tables(module).pat_tys.get(&pat);
        let scalar = ty.and_then(scalar_type);
        let ownership = ty.map_or(OwnershipClass::None, |ty| {
            self.ownership_class(module, ty, &self.frame().param_bounds)
        });
        self.note_ownership(part, ownership);
        self.set_scalar_hint(part, scalar);
        let operand_mode = match mode {
            Mode::Test { .. } => OperandMode::Borrow,
            Mode::Bind if self.frame_tables().linear_pat(pat) => OperandMode::Move,
            Mode::Bind => OperandMode::Copy,
        };
        self.emit_field(part, value, operand_mode, index, span);
        walk.pending.push(Step::Visit(pat, part));
    }

    fn after_alternative(
        &mut self,
        walk: &mut PatternWalk<'_, 'checked>,
        alternative: Alternative<'checked>,
    ) {
        let span = walk.span;
        let Alternative {
            alternatives,
            index,
            value,
            start,
            mut hits,
            selector,
        } = alternative;
        if let Some(selector) = selector {
            self.emit(Op::Int(selector, index as i64), span);
        }
        if index + 1 == alternatives.len() {
            let body = self.here();
            for hit in hits {
                self.patch(hit, body);
            }
        } else {
            let alt_fails = walk.fails.split_off(start);
            hits.push(self.emit(Op::Jump(0), span));
            let next = self.here();
            for fail in alt_fails {
                self.patch(fail, next);
            }
            walk.pending.push(Step::Alternative(Alternative {
                alternatives,
                index: index + 1,
                value,
                start,
                hits,
                selector,
            }));
            walk.pending
                .push(Step::Visit(alternatives[index + 1], value));
        }
    }

    fn after_bind_alternative(
        &mut self,
        walk: &mut PatternWalk<'_, 'checked>,
        alternative: BindAlternative<'checked>,
    ) {
        let span = walk.span;
        let BindAlternative {
            alternatives,
            index,
            value,
            selector,
            skip,
            mut hits,
        } = alternative;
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
            let skip = (next_index + 1 < alternatives.len())
                .then(|| self.selector_skip(selector, next_index, span));
            walk.pending.push(Step::BindAlternative(BindAlternative {
                alternatives,
                index: next_index,
                value,
                selector,
                skip,
                hits,
            }));
            walk.pending
                .push(Step::Visit(alternatives[next_index], value));
        }
    }

    /// Whether a wildcard's slot owns a value its cleanup closes: a linear one, or one of a
    /// `resource` type parameter.
    fn wildcard_owns(&self, pat: PatId) -> bool {
        match self.tables(self.module()).pattern_resolutions.get(&pat) {
            Some(PatRes::Binding(slot)) => {
                self.frame_tables().linear_pat(pat)
                    || self
                        .frame()
                        .slot_ownership
                        .get(*slot as usize)
                        .is_some_and(|class| class.is_linear())
            }
            _ => false,
        }
    }

    fn store_pattern_binding(&mut self, pat: PatId, value: Reg, span: Span, mode: Mode) {
        if matches!(mode, Mode::Test { bindings: false }) {
            return;
        }
        if let Some(PatRes::Binding(slot)) =
            self.tables(self.module()).pattern_resolutions.get(&pat)
        {
            let slot = *slot;
            if matches!(mode, Mode::Test { .. }) {
                self.emit(
                    Op::Load(slot, Operand::local(value, OperandMode::Borrow)),
                    span,
                );
            } else {
                let operand_mode = moved_or_copied(self.frame_tables().linear_pat(pat));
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

    fn tuple_pattern(
        &mut self,
        walk: &mut PatternWalk<'_, 'checked>,
        pat: PatId,
        value: Reg,
        elements: &[PatId],
    ) {
        let mode = walk.mode;
        walk.pending.push(Step::Release(self.mark()));
        if matches!(mode, Mode::Bind) && self.frame_tables().linear_pat(pat) {
            let moved = elements
                .iter()
                .enumerate()
                .filter(|(_, pat)| self.frame_tables().linear_pat(**pat))
                .map(|(index, _)| vec![index as u32])
                .collect();
            walk.pending.push(Step::Dispose(value, moved));
        }
        walk.pending.extend(
            elements
                .iter()
                .enumerate()
                .rev()
                .map(|(index, &element)| Step::Project(element, value, index as u32)),
        );
    }

    fn variant_pattern(
        &mut self,
        walk: &mut PatternWalk<'_, 'checked>,
        pat: PatId,
        value: Reg,
        (enumeration, variant): (EnumId, u32),
        fields: &[(u32, PatId)],
    ) {
        let (span, mode) = (walk.span, walk.mode);
        walk.pending.push(Step::Release(self.mark()));
        if matches!(mode, Mode::Test { .. }) {
            let test = self.temp();
            self.emit(Op::IsVariant(test, value, enumeration, variant), span);
            walk.fails.push(self.emit(Op::JumpIfFalse(test, 0), span));
        } else if self.frame_tables().linear_pat(pat) {
            let moved = fields
                .iter()
                .filter(|(_, sub)| self.frame_tables().linear_pat(*sub))
                .map(|(index, _)| vec![*index])
                .collect();
            walk.pending.push(Step::Dispose(value, moved));
        }
        walk.pending.extend(
            fields
                .iter()
                .rev()
                .map(|&(index, sub)| Step::Project(sub, value, index)),
        );
    }

    fn struct_pattern(
        &mut self,
        walk: &mut PatternWalk<'_, 'checked>,
        pat: PatId,
        value: Reg,
        id: StructId,
        fields: &[(u32, PatId)],
    ) {
        let (span, mode) = (walk.span, walk.mode);
        walk.pending.push(Step::Release(self.mark()));
        if matches!(mode, Mode::Bind) {
            if self.checked.world.struct_info(id).resource {
                self.decompose_resource(pat, value, id, span);
            }
            if self.frame().ownership[value as usize].is_some_and(OwnershipClass::is_linear) {
                let moved = fields
                    .iter()
                    .filter(|(_, pat)| self.frame_tables().linear_pat(*pat))
                    .map(|(index, _)| vec![*index])
                    .collect();
                walk.pending.push(Step::Dispose(value, moved));
            }
        }
        walk.pending.extend(
            fields
                .iter()
                .rev()
                .map(|&(index, pat)| Step::Project(pat, value, index)),
        );
    }

    fn bind_alternatives(
        &mut self,
        walk: &mut PatternWalk<'_, 'checked>,
        pat: PatId,
        value: Reg,
        alternatives: &'checked [PatId],
    ) {
        let span = walk.span;
        if !self.pattern_binds(pat) {
            return;
        }
        if let Some(&first) = alternatives.first() {
            let selector = self.frame().pattern_alternatives[&pat];
            let skip = (alternatives.len() > 1).then(|| self.selector_skip(selector, 0, span));
            walk.pending.push(Step::BindAlternative(BindAlternative {
                alternatives,
                index: 0,
                value,
                selector,
                skip,
                hits: Vec::new(),
            }));
            walk.pending.push(Step::Visit(first, value));
        }
    }

    fn equality_test(
        &mut self,
        walk: &mut PatternWalk<'_, 'checked>,
        same: Reg,
        value: Reg,
        expected: Reg,
    ) {
        let span = walk.span;
        self.emit(Op::Eq(same, value, expected), span);
        walk.fails.push(self.emit(Op::JumpIfFalse(same, 0), span));
    }

    fn range_pattern(
        &mut self,
        walk: &mut PatternWalk<'_, 'checked>,
        pat: PatId,
        value: Reg,
        (lo, hi): (Exact, Exact),
        inclusive: bool,
    ) {
        let span = walk.span;
        let mark = self.mark();
        let bound = self.temp();
        let test = self.temp();
        self.emit_int(bound, lo, self.pat_ty(pat), span);
        self.emit(Op::Ge(test, value, bound), span);
        walk.fails.push(self.emit(Op::JumpIfFalse(test, 0), span));
        self.emit_int(bound, hi, self.pat_ty(pat), span);
        let op = if inclusive {
            Op::Le(test, value, bound)
        } else {
            Op::Lt(test, value, bound)
        };
        self.emit(op, span);
        walk.fails.push(self.emit(Op::JumpIfFalse(test, 0), span));
        self.release(mark);
    }

    fn pattern_needs_test(&self, pat: PatId) -> bool {
        let mut pending = vec![pat];
        while let Some(pat) = pending.pop() {
            if matches!(
                self.tables(self.module()).pattern_resolutions.get(&pat),
                Some(PatRes::Variant { .. })
            ) {
                return true;
            }
            match &self.ast(self.module()).pat(pat).kind {
                ast::PatKind::Missing(_) => unreachable!("missing pattern survived checking"),
                ast::PatKind::Tuple(parts) | ast::PatKind::Or(parts) => {
                    pending.extend(parts.iter().copied());
                }
                ast::PatKind::Path {
                    args: Some(args), ..
                } => pending.extend(args.args.iter().map(|arg| arg.pat)),
                ast::PatKind::Wildcard(_) | ast::PatKind::Path { .. } => {}
                _ => return true,
            }
        }
        false
    }

    fn selector_skip(&mut self, selector: Reg, index: usize, span: Span) -> usize {
        let expected = self.temp();
        let equal = self.temp();
        self.emit(Op::Int(expected, index as i64), span);
        self.emit(Op::Eq(equal, selector, expected), span);
        self.emit(Op::JumpIfFalse(equal, 0), span)
    }

    fn decompose_resource(&mut self, pat: PatId, value: Reg, id: StructId, span: Span) {
        let module = self.module();
        let Some(Ty::Struct(_, args)) = self.tables(module).pat_tys.get(&pat) else {
            unreachable!("a checked struct pattern has its nominal type")
        };
        let bounds = &self.frame().param_bounds;
        let product_fields = self
            .checked
            .world
            .struct_info(id)
            .fields
            .iter()
            .map(|(_, ty)| self.ownership_class(module, &ty.instantiate(args), bounds))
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
}
