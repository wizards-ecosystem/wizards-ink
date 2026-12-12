use std::collections::HashMap;
use std::ops::Range;

use crate::ast;
use crate::check::PatRes;
use crate::check::types::Ty;
use wizir::code::{
    CleanupDrop, Decomposition, Mode as OperandMode, Op, Operand, OwnershipClass, Place, Proj, Reg,
    Root, local_place,
};
use wizir::ids::{EnumId, StructId};
use wizir::ids::{PatId, Site};
use wizir::numeric::Exact;

use super::{At, Compiler, moved_or_copied};

#[derive(Clone, Copy)]
enum Mode {
    Test { bindings: bool },
    Bind,
}

#[derive(Clone, Copy)]
struct Subject {
    root: Reg,
    path: u32,
}

impl Subject {
    fn whole(root: Reg) -> Self {
        Self { root, path: 0 }
    }

    fn operand(self, mode: OperandMode) -> Operand {
        Operand::at(Root::Local(self.root), self.path, mode)
    }
}

enum Step<'alternatives> {
    Visit(PatId, Subject),
    Project(PatId, Subject, u32),
    Release(u32),
    Dispose(Reg, Vec<Vec<u32>>),
    Alternative(Alternative<'alternatives>),
    BindAlternative(BindAlternative<'alternatives>),
}

struct Alternative<'alternatives> {
    alternatives: &'alternatives [PatId],
    index: usize,
    value: Subject,
    start: usize,
    hits: Vec<usize>,
    selector: Option<Reg>,
}

struct BindAlternative<'alternatives> {
    pat: PatId,
    alternatives: &'alternatives [PatId],
    index: usize,
    value: Subject,
    selector: Reg,
    skip: Option<usize>,
    hits: Vec<usize>,
}

struct PatternWalk<'fails, 'alternatives> {
    pending: Vec<Step<'alternatives>>,
    fails: &'fails mut Vec<usize>,
    at: At,
    mode: Mode,
    discarded: Option<Wildcards>,
}

#[derive(Clone, Copy, Default)]
struct DiscardPosition {
    linear: Option<Reg>,
    resource: Option<Reg>,
}

impl DiscardPosition {
    fn slots(self) -> [(Option<Reg>, OwnershipClass); 2] {
        [
            (self.linear, OwnershipClass::Linear),
            (self.resource, OwnershipClass::Resource),
        ]
    }
}

struct Wildcards {
    positions: Vec<DiscardPosition>,
    ranges: HashMap<PatId, Range<usize>>,
}

impl<'checked> Compiler<'checked> {
    pub(super) fn pattern(
        &mut self,
        pat: PatId,
        value: Reg,
        fails: &mut Vec<usize>,
        at: At,
        bindings: bool,
    ) {
        let mut pending = vec![pat];
        while let Some(pat) = pending.pop() {
            if bindings
                && let Some(&PatRes::Binding(slot)) =
                    self.frame_tables().pattern_resolutions.get(&pat)
                && self.guard_view(slot).is_none()
                && self
                    .frame_tables()
                    .bodies
                    .get(&self.frame().body)
                    .is_some_and(|body| body.cells.contains(&slot))
            {
                let view = self.temp();
                self.frame_mut().guard_cells.push((slot, view));
            }
            match &self.ast(self.module()).pat(pat).kind {
                ast::PatKind::Or(parts) => {
                    if self.pattern_binds(pat) {
                        let selector = self.temp();
                        self.frame_mut().pattern_alternatives.insert(pat, selector);
                        self.emit(Op::Int(selector, 0), at);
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
        self.walk_pattern(pat, value, fails, at, Mode::Test { bindings }, None);
    }

    pub(super) fn bind(&mut self, pat: PatId, value: Reg, at: At) {
        let mark = self.mark();
        let discarded = self.wildcard_layout(pat);
        let start = self.here() as usize;
        let discarded = self.walk_pattern(pat, value, &mut Vec::new(), at, Mode::Bind, discarded);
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
                    .push(wizir::memory::Acquisition {
                        pc,
                        reg,
                        binding: true,
                    });
            }
        }
        if let Some(discarded) = discarded {
            let entries = discarded
                .positions
                .iter()
                .rev()
                .flat_map(|position| position.slots())
                .filter_map(|(reg, class)| {
                    reg.map(|reg| CleanupDrop::intact(reg, class == OwnershipClass::Resource))
                })
                .collect();
            self.emit_cleanup(entries, self.at(Site::Pat(pat)));
            self.release(mark);
        } else {
            self.abandon(Site::Pat(pat));
        }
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

    fn walk_pattern(
        &mut self,
        pat: PatId,
        value: Reg,
        fails: &mut Vec<usize>,
        at: At,
        mode: Mode,
        discarded: Option<Wildcards>,
    ) -> Option<Wildcards> {
        let mut walk = PatternWalk {
            pending: vec![Step::Visit(pat, Subject::whole(value))],
            fails,
            at,
            mode,
            discarded,
        };
        while let Some(step) = walk.pending.pop() {
            match step {
                Step::Visit(pat, value) => self.visit_pattern(&mut walk, pat, value),
                Step::Project(pat, value, index) => {
                    self.project_pattern(&mut walk, pat, value, index);
                }
                Step::Release(mark) => self.release(mark),
                Step::Dispose(value, moved) => self.dispose_residue(value, moved, at),
                Step::Alternative(alternative) => self.after_alternative(&mut walk, alternative),
                Step::BindAlternative(alternative) => {
                    self.after_bind_alternative(&mut walk, alternative);
                }
            }
        }
        walk.discarded
    }

    fn visit_pattern(&mut self, walk: &mut PatternWalk<'_, 'checked>, pat: PatId, value: Subject) {
        let (at, mode) = (walk.at, walk.mode);
        let module = self.module();
        let kind = &self.ast(module).pat(pat).kind;
        match kind {
            ast::PatKind::Missing(_) => unreachable!("missing pattern survived checking"),
            // A copyable part a wildcard matches stays with the value it was read from ([ADR-0209]).
            ast::PatKind::Wildcard(_) if matches!(mode, Mode::Bind) && self.wildcard_owns(pat) => {
                self.bind_wildcard(walk, pat, value);
            }
            ast::PatKind::Wildcard(_) => {}
            ast::PatKind::Tuple(elements) => self.tuple_pattern(walk, pat, value, elements),
            ast::PatKind::Path { .. } => match self.tables(module).pattern_resolutions.get(&pat) {
                Some(PatRes::Binding(_)) => self.store_pattern_binding(pat, value, at, mode),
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
            _ if matches!(mode, Mode::Bind) => self.store_pattern_binding(pat, value, at, mode),
            ast::PatKind::LitInt(literal) => {
                let mark = self.mark();
                let value = self.look_at_pattern(pat, value, at);
                let expected = self.temp();
                let same = self.temp();
                self.emit_int(expected, *literal, self.pat_ty(pat), at);
                self.equality_test(walk, same, value, expected);
                self.release(mark);
            }
            ast::PatKind::LitBool(literal) => {
                let mark = self.mark();
                let value = self.look_at_pattern(pat, value, at);
                let expected = self.temp();
                let same = self.temp();
                self.emit(Op::Bool(expected, *literal), at);
                self.equality_test(walk, same, value, expected);
                self.release(mark);
            }
            ast::PatKind::LitStr(text) => {
                let mark = self.mark();
                let value = self.look_at_pattern(pat, value, at);
                let pool = self.program.intern_string(text);
                let expected = self.temp();
                let same = self.temp();
                self.emit(Op::Str(expected, pool), at);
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
        value: Subject,
        index: u32,
    ) {
        let (at, mode) = (walk.at, walk.mode);
        if let Mode::Test { bindings } = mode {
            if bindings || self.pattern_needs_test(pat) {
                let mut path = self.program.paths[value.path as usize].clone();
                path.push(Proj::Field(index));
                let subject = Subject {
                    path: self.intern_path(path),
                    ..value
                };
                walk.pending.push(Step::Visit(pat, subject));
            }
            return;
        }
        let part = self.temp();
        let operand_mode = moved_or_copied(self.frame_tables().linear_pat(pat));
        let source = self.field_operand(value.root, operand_mode, index);
        self.load_pattern_part(pat, part, source, at);
        walk.pending.push(Step::Visit(pat, Subject::whole(part)));
    }

    fn look_at_pattern(&mut self, pat: PatId, value: Subject, at: At) -> Reg {
        if value.path == 0 {
            return value.root;
        }
        let part = self.temp();
        self.load_pattern_part(pat, part, value.operand(OperandMode::Borrow), at);
        part
    }

    fn load_pattern_part(&mut self, pat: PatId, dst: Reg, source: Operand, at: At) {
        let module = self.module();
        let ty = self.tables(module).pat_tys.get(&pat);
        let scalar = ty.and_then(|ty| self.scalar_of(ty));
        let ownership = ty.map_or(OwnershipClass::None, |ty| {
            self.ownership_class(module, ty, &self.frame().param_bounds)
        });
        let source = if scalar.is_some() && source.mode == OperandMode::Borrow {
            Operand {
                mode: OperandMode::Copy,
                ..source
            }
        } else {
            source
        };
        self.note_ownership(dst, ownership);
        self.set_scalar_hint(dst, scalar);
        let pc = self.emit(Op::Load(dst, source), at);
        if source.place.path != 0
            && let Some(ty) = ty
        {
            self.note_field(pc, ty);
        }
    }

    fn after_alternative(
        &mut self,
        walk: &mut PatternWalk<'_, 'checked>,
        alternative: Alternative<'checked>,
    ) {
        let at = walk.at;
        let Alternative {
            alternatives,
            index,
            value,
            start,
            mut hits,
            selector,
        } = alternative;
        if let Some(selector) = selector {
            self.emit(Op::Int(selector, index as i64), at);
        }
        if index + 1 == alternatives.len() {
            let body = self.here();
            for hit in hits {
                self.patch(hit, body);
            }
        } else {
            let alt_fails = walk.fails.split_off(start);
            hits.push(self.emit(Op::Jump(0), at));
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
        let at = walk.at;
        let BindAlternative {
            pat,
            alternatives,
            index,
            value,
            selector,
            skip,
            mut hits,
        } = alternative;
        if let Some(discarded) = &walk.discarded
            && let Some(range) = discarded.ranges.get(&pat)
        {
            let end = discarded
                .ranges
                .get(&alternatives[index])
                .map_or(range.start, |choice| choice.end);
            for position in &discarded.positions[end..range.end] {
                for (slot, class) in position.slots() {
                    self.empty_discard(slot, class, at);
                }
            }
        }
        if let Some(skip) = skip {
            hits.push(self.emit(Op::Jump(0), at));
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
                .then(|| self.selector_skip(selector, next_index, at));
            walk.pending.push(Step::BindAlternative(BindAlternative {
                pat,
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

    fn bind_wildcard(&mut self, walk: &PatternWalk<'_, 'checked>, pat: PatId, value: Subject) {
        let found = walk.discarded.as_ref().and_then(|discarded| {
            discarded
                .ranges
                .get(&pat)
                .map(|range| discarded.positions[range.start])
        });
        if let Some(position) = found {
            let held = self.wildcard_class(pat);
            for (slot, class) in position.slots() {
                if class == held {
                    let slot = slot.expect("a wildcard has a position for its class");
                    self.emit(Op::Load(slot, value.operand(OperandMode::Move)), walk.at);
                } else {
                    self.empty_discard(slot, class, walk.at);
                }
            }
        } else {
            self.store_pattern_binding(pat, value, walk.at, walk.mode);
        }
    }

    fn empty_discard(&mut self, reg: Option<Reg>, class: OwnershipClass, at: At) {
        if let Some(reg) = reg {
            self.note_ownership(reg, class);
            self.emit(Op::None(reg), at);
        }
    }

    fn wildcard_class(&self, pat: PatId) -> OwnershipClass {
        let module = self.module();
        self.pat_ty(pat).map_or(OwnershipClass::None, |ty| {
            self.ownership_class(module, ty, &self.frame().param_bounds)
        })
    }

    fn pattern_children(&self, pat: PatId) -> Vec<PatId> {
        let module = self.module();
        match &self.ast(module).pat(pat).kind {
            ast::PatKind::Tuple(parts) | ast::PatKind::Or(parts) => parts.clone(),
            ast::PatKind::Path { .. } => match self.tables(module).pattern_resolutions.get(&pat) {
                Some(PatRes::Struct { fields, .. } | PatRes::Variant { fields, .. }) => {
                    fields.iter().map(|&(_, pat)| pat).collect()
                }
                _ => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    /// Each alternative writes the same disposal positions. Absent owners use an empty option.
    fn wildcard_layout(&mut self, pat: PatId) -> Option<Wildcards> {
        let module = self.module();
        let mut nodes = vec![pat];
        let mut index = 0;
        let mut has_choice = false;
        while let Some(&node) = nodes.get(index) {
            has_choice |= matches!(self.ast(module).pat(node).kind, ast::PatKind::Or(_));
            nodes.extend(self.pattern_children(node));
            index += 1;
        }
        if !has_choice {
            return None;
        }
        let mut widths = HashMap::new();
        let mut choices = false;
        for node in nodes.into_iter().rev() {
            let parts = self.pattern_children(node);
            let children = parts.iter().filter_map(|part| widths.get(part).copied());
            let width = match &self.ast(module).pat(node).kind {
                ast::PatKind::Wildcard(_) => usize::from(self.wildcard_class(node).is_linear()),
                ast::PatKind::Or(_) => {
                    let width = children.max().unwrap_or(0);
                    choices |= width > 0;
                    width
                }
                _ => children.sum(),
            };
            if width > 0 {
                widths.insert(node, width);
            }
        }
        if !choices {
            return None;
        }
        let mut positions = vec![DiscardPosition::default(); widths[&pat]];
        let mut ranges = HashMap::new();
        let mut pending = vec![(pat, 0)];
        while let Some((node, start)) = pending.pop() {
            let Some(&width) = widths.get(&node) else {
                continue;
            };
            ranges.insert(node, start..start + width);
            let same_start = matches!(self.ast(module).pat(node).kind, ast::PatKind::Or(_));
            if matches!(self.ast(module).pat(node).kind, ast::PatKind::Wildcard(_)) {
                let slot = if self.wildcard_class(node) == OwnershipClass::Resource {
                    &mut positions[start].resource
                } else {
                    &mut positions[start].linear
                };
                slot.get_or_insert_with(|| self.temp());
            }
            let mut next = start;
            for child in self.pattern_children(node) {
                pending.push((child, next));
                if !same_start {
                    next += widths.get(&child).copied().unwrap_or(0);
                }
            }
        }
        Some(Wildcards { positions, ranges })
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

    fn store_pattern_binding(&mut self, pat: PatId, value: Subject, at: At, mode: Mode) {
        if matches!(mode, Mode::Test { bindings: false }) {
            return;
        }
        if let Some(PatRes::Binding(slot)) =
            self.tables(self.module()).pattern_resolutions.get(&pat)
        {
            let slot = *slot;
            if matches!(mode, Mode::Test { .. }) {
                let view = self.guard_view(slot).unwrap_or(slot);
                self.load_pattern_part(pat, view, value.operand(OperandMode::Borrow), at);
            } else {
                let operand_mode = moved_or_copied(self.frame_tables().linear_pat(pat));
                self.emit(
                    Op::Store(
                        Place {
                            root: Root::Local(slot),
                            path: 0,
                        },
                        value.operand(operand_mode),
                    ),
                    at,
                );
            }
        }
    }

    fn tuple_pattern(
        &mut self,
        walk: &mut PatternWalk<'_, 'checked>,
        pat: PatId,
        value: Subject,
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
            walk.pending.push(Step::Dispose(value.root, moved));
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
        value: Subject,
        (enumeration, variant): (EnumId, u32),
        fields: &[(u32, PatId)],
    ) {
        let (at, mode) = (walk.at, walk.mode);
        walk.pending.push(Step::Release(self.mark()));
        if matches!(mode, Mode::Test { .. }) {
            let value = self.look_at_pattern(pat, value, at);
            let test = self.temp();
            self.emit(Op::IsVariant(test, value, enumeration, variant), at);
            walk.fails.push(self.emit(Op::JumpIfFalse(test, 0), at));
        } else if self.frame_tables().linear_pat(pat) {
            let moved = fields
                .iter()
                .filter(|(_, sub)| self.frame_tables().linear_pat(*sub))
                .map(|(index, _)| vec![*index])
                .collect();
            walk.pending.push(Step::Dispose(value.root, moved));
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
        mut value: Subject,
        id: StructId,
        fields: &[(u32, PatId)],
    ) {
        let (at, mode) = (walk.at, walk.mode);
        walk.pending.push(Step::Release(self.mark()));
        if matches!(mode, Mode::Bind) {
            if self.checked.world.struct_info(id).resource {
                value = Subject::whole(self.decompose_resource(pat, value.root, id, at));
            }
            if self.frame().ownership[value.root as usize].is_some_and(OwnershipClass::is_linear) {
                let moved = fields
                    .iter()
                    .filter(|(_, pat)| self.frame_tables().linear_pat(*pat))
                    .map(|(index, _)| vec![*index])
                    .collect();
                walk.pending.push(Step::Dispose(value.root, moved));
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
        value: Subject,
        alternatives: &'checked [PatId],
    ) {
        let at = walk.at;
        if !self.pattern_binds(pat) {
            return;
        }
        if let Some(&first) = alternatives.first() {
            let selector = self.frame().pattern_alternatives[&pat];
            let skip = (alternatives.len() > 1).then(|| self.selector_skip(selector, 0, at));
            walk.pending.push(Step::BindAlternative(BindAlternative {
                pat,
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
        let at = walk.at;
        self.emit(Op::Eq(same, value, expected), at);
        walk.fails.push(self.emit(Op::JumpIfFalse(same, 0), at));
    }

    fn range_pattern(
        &mut self,
        walk: &mut PatternWalk<'_, 'checked>,
        pat: PatId,
        value: Subject,
        (lo, hi): (Exact, Exact),
        inclusive: bool,
    ) {
        let at = walk.at;
        let mark = self.mark();
        let value = self.look_at_pattern(pat, value, at);
        let bound = self.temp();
        let test = self.temp();
        self.emit_int(bound, lo, self.pat_ty(pat), at);
        self.emit(Op::Ge(test, value, bound), at);
        walk.fails.push(self.emit(Op::JumpIfFalse(test, 0), at));
        self.emit_int(bound, hi, self.pat_ty(pat), at);
        let op = if inclusive {
            Op::Le(test, value, bound)
        } else {
            Op::Lt(test, value, bound)
        };
        self.emit(op, at);
        walk.fails.push(self.emit(Op::JumpIfFalse(test, 0), at));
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

    fn selector_skip(&mut self, selector: Reg, index: usize, at: At) -> usize {
        let expected = self.temp();
        let equal = self.temp();
        self.emit(Op::Int(expected, index as i64), at);
        self.emit(Op::Eq(equal, selector, expected), at);
        self.emit(Op::JumpIfFalse(equal, 0), at)
    }

    /// Into a register of its own, so the matched one keeps its class on a later arm's path.
    fn decompose_resource(&mut self, pat: PatId, value: Reg, id: StructId, at: At) -> Reg {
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
        let fields = self.temp();
        self.note_ownership(fields, product);
        self.emit(
            Op::Decompose(
                fields,
                Operand::local(value, OperandMode::Move),
                index as u32,
            ),
            at,
        );
        fields
    }
}
