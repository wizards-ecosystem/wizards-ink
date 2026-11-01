use crate::ast::{ExprId, ExprKind};
use crate::check::{IndexKind, NameRes};
use crate::span::Span;
use crate::vm::code::{Mode as OperandMode, Op, Operand, Proj, Reg, Root};

use super::Compiler;
use super::walk::Continuation;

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

    pub(super) fn field_operand(&mut self, source: Reg, mode: OperandMode, field: u32) -> Operand {
        let path = self.intern_path(vec![Proj::Field(field)]);
        Operand::at(Root::Local(source), path, mode)
    }

    pub(super) fn emit_field(
        &mut self,
        dst: Reg,
        source: Reg,
        mode: OperandMode,
        field: u32,
        span: Span,
    ) -> usize {
        let operand = self.field_operand(source, mode, field);
        self.emit(Op::Load(dst, operand), span)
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
        let (cursor, steps) = self.projection_steps(expr);
        let root = match self
            .tables(self.module())
            .name_resolutions
            .get(&cursor)
            .copied()
        {
            Some(NameRes::Local(slot)) => Root::Local(slot),
            Some(NameRes::Capture(index)) => self.capture_root(index),
            other => unreachable!("an assignable place roots at a binding, got {other:?}"),
        };
        self.projections(
            steps.into_iter(),
            Vec::new(),
            Box::new(move |this, projs| {
                let path = this.intern_path(projs);
                next(this, (root, path));
            }),
        );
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
        mut projs: Vec<Proj>,
        next: Continuation<'checked, Vec<Proj>>,
    ) {
        let module = self.module();
        for step in steps.by_ref() {
            match self.ast(module).expr(step).kind {
                ExprKind::Field { .. } => {
                    projs.push(Proj::Field(self.tables(module).field_resolutions[&step]));
                }
                ExprKind::Index { index, .. } => {
                    let kind = self.tables(module).index_kind[&step];
                    self.after_temp(index, move |this, index| {
                        projs.push(match kind {
                            IndexKind::ListIndex => Proj::Index(index),
                            IndexKind::MapKey => Proj::Key(index),
                            IndexKind::ListSlice => Proj::Slice(index),
                        });
                        this.projections(steps, projs, next);
                    });
                    return;
                }
                _ => unreachable!("path step is a field or an index"),
            }
        }
        self.defer(move |this| next(this, projs));
    }
}
