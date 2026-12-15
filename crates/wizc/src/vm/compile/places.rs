use crate::ast::ExprKind;
use crate::check::types::{Ty, display};
use crate::check::{IndexKind, NameRes};
use wizir::code::{Callee, Mode as OperandMode, Op, Operand, Proj, Reg, Root};
use wizir::ids::ExprId;
use wizir::numeric::IntKind;

use super::walk::Continuation;
use super::{At, Compiler};

impl<'checked> Compiler<'checked> {
    pub(super) fn intern_path(&mut self, path: Vec<Proj>) -> u32 {
        if let Some(index) = self.paths.get(&path) {
            return *index;
        }
        let index = self.program.paths.len() as u32;
        self.paths.insert(path.clone(), index);
        self.program.paths.push(path);
        index
    }

    pub(super) fn part_operand(&mut self, source: Reg, mode: OperandMode, part: Proj) -> Operand {
        let path = self.intern_path(vec![part]);
        Operand::at(Root::Local(source), path, mode)
    }

    /// Loads a field of a struct or tuple, or a payload of an enum value of a known variant.
    pub(super) fn emit_field(
        &mut self,
        dst: Reg,
        source: Reg,
        mode: OperandMode,
        part: Proj,
        at: At,
    ) -> usize {
        let operand = self.part_operand(source, mode, part);
        self.emit(Op::Load(dst, operand), at)
    }

    /// A linear place a `read` parameter borrows: a binding and its fields.
    pub(super) fn read_place(&self, expr: ExprId) -> bool {
        let (root, steps) = self.projection_steps(expr);
        matches!(
            self.tables(self.module()).name_resolutions.get(&root),
            Some(NameRes::Local(_) | NameRes::Capture(_))
        ) && steps.iter().all(|step| {
            matches!(
                self.ast(self.module()).expr(*step).kind,
                ExprKind::Field {
                    optional: false,
                    ..
                }
            )
        })
    }

    /// Whether a resource holds the place, so its `close` sees the place if a call that took it fails.
    pub(super) fn inside_resource(&self, expr: ExprId) -> bool {
        let module = self.module();
        let (_, steps) = self.projection_steps(expr);
        steps
            .into_iter()
            .any(|step| match self.ast(module).expr(step).kind {
                ExprKind::Field { base, .. } | ExprKind::Index { base, .. } => self
                    .checked
                    .world
                    .is_resource(&self.tables(module).expr_tys[&base]),
                _ => unreachable!("path step is a field or an index"),
            })
    }

    pub(super) fn binding_place(&self, expr: ExprId) -> bool {
        let (root, steps) = self.projection_steps(expr);
        matches!(
            self.tables(self.module()).name_resolutions.get(&root),
            Some(NameRes::Local(_) | NameRes::Capture(_))
        ) && steps.iter().all(|step| {
            !matches!(
                self.ast(self.module()).expr(*step).kind,
                ExprKind::Field { optional: true, .. }
            )
        })
    }

    pub(super) fn place_of(&mut self, expr: ExprId, next: Continuation<'checked, (Root, u32)>) {
        let at = self.at_expr(expr);
        self.guarded_place_of(
            expr,
            Box::new(move |this, (root, path, guards)| {
                this.emit_slot_guards(root, &guards, at);
                next(this, (root, path));
            }),
        );
    }

    /// The place, and the slot guards its domain hops need run before each access to it.
    pub(super) fn guarded_place_of(
        &mut self,
        expr: ExprId,
        next: Continuation<'checked, (Root, u32, Vec<SlotGuard>)>,
    ) {
        let (cursor, steps) = self.projection_steps(expr);
        let root = match self
            .tables(self.module())
            .name_resolutions
            .get(&cursor)
            .copied()
        {
            Some(NameRes::Local(slot)) => Root::Local(self.guard_view(slot).unwrap_or(slot)),
            Some(NameRes::Capture(index)) => self.capture_root(index),
            other => unreachable!("an assignable place roots at a binding, got {other:?}"),
        };
        self.projections(
            steps.into_iter(),
            (Vec::new(), Vec::new()),
            Box::new(move |this, (projs, guards)| {
                let path = this.intern_path(projs);
                next(this, (root, path, guards));
            }),
        );
    }

    /// How `a[h]` reaches a slot of the domain kind `kind` names: the path to the arena, and
    /// whether the index is a link ([ADR-0206]).
    pub(super) fn domain_hop(&self, kind: IndexKind) -> Option<(Vec<Proj>, bool)> {
        let domains = self.checked.world.domains?;
        match kind {
            IndexKind::Slot => Some((Vec::new(), false)),
            IndexKind::Node => Some((vec![Proj::Field(domains.nodes)], false)),
            IndexKind::Link => Some((vec![Proj::Field(domains.links)], true)),
            IndexKind::ListIndex | IndexKind::ListSlice | IndexKind::MapKey => None,
        }
    }

    /// The guard that finds the slot `handle` names in the arena at `domain`, which `base` wrote,
    /// and the path through that slot's value.
    pub(super) fn slot_guard(
        &mut self,
        index: ExprId,
        base: ExprId,
        mut domain: Vec<Proj>,
        handle: Reg,
        link: bool,
    ) -> (SlotGuard, Vec<Proj>) {
        let domains = self
            .checked
            .world
            .domains
            .expect("a domain index was checked against the prelude's domains");
        let module = self.module();
        let slot = self.temp();
        self.declare_value(slot, module, &Ty::Int);
        let span = self.ast(module).expr(base).span;
        let unit = &self.units[module.0 as usize - wizir::language::std_modules()];
        let written = unit
            .source
            .get(span.start as usize..span.end as usize)
            .expect("a span lies in its module's source");
        let ty = &self.tables(module).expr_tys[&base];
        let place = format!("{written}: {}", display(ty, &self.checked.world));
        let guard = SlotGuard {
            index,
            domain: domain.clone(),
            handle,
            slot,
            link,
            place,
        };
        // The payload of a live slot's `Some`.
        domain.extend([
            Proj::Field(domains.values),
            Proj::Index(slot),
            Proj::Payload(0, 0),
        ]);
        (guard, domain)
    }

    /// Finds each guard's slot in its domain as it is now, or panics with the stale handle.
    pub(super) fn emit_slot_guards(&mut self, root: Root, guards: &[SlotGuard], at: At) {
        let module = self.module();
        for guard in guards {
            let domains = self
                .checked
                .world
                .domains
                .expect("a slot guard comes from the prelude's domains");
            let mark = self.mark();
            let window = self.temps(4);
            let mut tag = guard.domain.clone();
            tag.push(Proj::Field(domains.tag));
            let tag = self.intern_path(tag);
            let mut marks = guard.domain.clone();
            marks.push(Proj::Field(domains.marks));
            let marks = self.intern_path(marks);
            self.declare_value(window, module, &Ty::Fixed(IntKind::U32));
            self.emit(
                Op::Load(window, Operand::at(root, tag, OperandMode::Copy)),
                at,
            );
            self.declare_value(window + 1, module, &Ty::List(Box::new(Ty::Int)));
            self.emit(
                Op::Load(window + 1, Operand::at(root, marks, OperandMode::Copy)),
                at,
            );
            self.copy_ownership(window + 2, guard.handle);
            self.emit(
                Op::Assign(window + 2, Operand::local(guard.handle, OperandMode::Copy)),
                at,
            );
            self.declare_value(window + 3, module, &Ty::Str);
            let place = self.program.intern_string(&guard.place);
            self.emit(Op::Str(window + 3, place), at);
            let locate = self.helper_at(
                guard.index,
                if guard.link {
                    domains.link_slot_of
                } else {
                    domains.slot_of
                },
                true,
            );
            // Each guard writes the slot again; each write takes its declaration.
            self.declare_value(guard.slot, module, &Ty::Int);
            self.emit_pending(
                Op::Call(guard.slot, Callee::Fn(locate), window, 4, 0),
                at,
                &[],
            );
            self.release(mark);
        }
    }

    pub(super) fn flatten_tuple_targets(&self, targets: &[ExprId]) -> Vec<(ExprId, Vec<Proj>)> {
        let module = self.module();
        let mut frames = vec![targets.iter().enumerate()];
        let mut path = Vec::new();
        let mut targets_with_paths = Vec::new();
        while let Some(frame) = frames.last_mut() {
            if let Some((index, target)) = frame.next() {
                path.push(Proj::Field(index as u32));
                if let ExprKind::Tuple(nested) = &self.ast(module).expr(*target).kind {
                    frames.push(nested.iter().enumerate());
                } else {
                    targets_with_paths.push((*target, path.clone()));
                    path.pop();
                }
            } else {
                frames.pop();
                path.pop();
            }
        }
        targets_with_paths
    }

    fn projection_steps(&self, expr: ExprId) -> (ExprId, Vec<ExprId>) {
        let module = self.module();
        let mut steps = Vec::new();
        let mut cursor = expr;
        loop {
            match &self.ast(module).expr(cursor).kind {
                ExprKind::Field { base, .. }
                    if !self.tables(module).name_resolutions.contains_key(&cursor) =>
                {
                    steps.push(cursor);
                    cursor = *base;
                }
                ExprKind::Index { base, .. } => {
                    steps.push(cursor);
                    cursor = *base;
                }
                _ => break,
            }
        }
        steps.reverse();
        (cursor, steps)
    }

    fn projections(
        &mut self,
        mut steps: std::vec::IntoIter<ExprId>,
        (mut projs, mut guards): (Vec<Proj>, Vec<SlotGuard>),
        next: Continuation<'checked, (Vec<Proj>, Vec<SlotGuard>)>,
    ) {
        let module = self.module();
        for step in steps.by_ref() {
            match self.ast(module).expr(step).kind {
                ExprKind::Field { .. } => {
                    projs.push(Proj::Field(self.tables(module).field_resolutions[&step]));
                }
                ExprKind::Index { base, index } => {
                    let kind = self.tables(module).index_kind[&step];
                    let hop = self.domain_hop(kind);
                    self.after_temp(index, move |this, index| {
                        if let Some((prefix, link)) = hop {
                            projs.extend(prefix);
                            let (guard, path) = this.slot_guard(step, base, projs, index, link);
                            guards.push(guard);
                            projs = path;
                        } else {
                            projs.push(match kind {
                                IndexKind::ListIndex => Proj::Index(index),
                                IndexKind::MapKey => Proj::Key(index),
                                IndexKind::ListSlice => Proj::Slice(index),
                                IndexKind::Slot | IndexKind::Node | IndexKind::Link => {
                                    unreachable!("a domain index is a hop")
                                }
                            });
                        }
                        this.projections(steps, (projs, guards), next);
                    });
                    return;
                }
                _ => unreachable!("path step is a field or an index"),
            }
        }
        self.defer(move |this| next(this, (projs, guards)));
    }
}

/// A domain hop of a place: the handle in `handle` names `slot` of the arena at `domain` once the
/// guard runs, and `place` is the text a stale handle's panic names.
#[derive(Clone)]
pub(super) struct SlotGuard {
    /// The index expression, which discovery keys the guard's instance by.
    index: ExprId,
    domain: Vec<Proj>,
    handle: Reg,
    slot: Reg,
    link: bool,
    place: String,
}
