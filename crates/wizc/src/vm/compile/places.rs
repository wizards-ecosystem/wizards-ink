use super::walk::Continuation;
use super::*;

impl<'a> Compiler<'a> {
    fn projection_steps(&self, expr: ExprId) -> (ExprId, Vec<ExprId>) {
        let module = self.module();
        let mut steps = Vec::new();
        let mut cursor = expr;
        loop {
            match &self.ast(module).expr(cursor).kind {
                ExprKind::Field { base, .. }
                    if !self.tables(module).name_res.contains_key(&cursor) =>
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

    pub(super) fn path_of(&mut self, expr: ExprId, next: Continuation<'a, (Reg, Vec<Proj>)>) {
        let (cursor, steps) = self.projection_steps(expr);
        self.after_temp(cursor, move |this, base| {
            this.projections(
                steps.into_iter(),
                Vec::new(),
                Box::new(move |this, projs| next(this, (base, projs))),
            );
        });
    }

    pub(super) fn place_of(&mut self, expr: ExprId, next: Continuation<'a, (Root, u32)>) {
        let (cursor, steps) = self.projection_steps(expr);
        let root = match self.tables(self.module()).name_res.get(&cursor).copied() {
            Some(NameRes::Local(slot)) => Root::Local(slot),
            Some(NameRes::Capture(index)) => Root::Capture(index),
            other => unreachable!("an assignable place roots at a binding, got {other:?}"),
        };
        self.projections(
            steps.into_iter(),
            Vec::new(),
            Box::new(move |this, projs| {
                let path = this.program.intern_path(projs);
                next(this, (root, path));
            }),
        );
    }

    fn projections(
        &mut self,
        mut steps: std::vec::IntoIter<ExprId>,
        mut projs: Vec<Proj>,
        next: Continuation<'a, Vec<Proj>>,
    ) {
        let module = self.module();
        for step in steps.by_ref() {
            match self.ast(module).expr(step).kind {
                ExprKind::Field { .. } => {
                    projs.push(Proj::Field(self.tables(module).field_res[&step]))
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

    pub(super) fn flatten_tuple_targets(&self, targets: &[ExprId]) -> Vec<(ExprId, Vec<Proj>)> {
        let module = self.module();
        let mut frames = vec![targets.iter().enumerate()];
        let mut path = Vec::new();
        let mut out = Vec::new();
        while let Some(frame) = frames.last_mut() {
            if let Some((index, target)) = frame.next() {
                path.push(Proj::Field(index as u32));
                if let ExprKind::Tuple(nested) = &self.ast(module).expr(*target).kind {
                    frames.push(nested.iter().enumerate());
                } else {
                    out.push((*target, path.clone()));
                    path.pop();
                }
            } else {
                frames.pop();
                path.pop();
            }
        }
        out
    }

    pub(super) fn clear_tuple_target_aliases(
        &mut self,
        mut targets: std::vec::IntoIter<ExprId>,
        stale: Reg,
        span: Span,
    ) {
        for target in targets.by_ref() {
            if !self
                .tables(self.module())
                .linear_exprs
                .contains_key(&target)
            {
                continue;
            }
            self.place_of(
                target,
                Box::new(move |this, (root, path)| {
                    this.emit(Op::TakePlace(stale, root, path), span);
                    this.emit(Op::Release(stale), span);
                    this.clear_tuple_target_aliases(targets, stale, span);
                }),
            );
            return;
        }
    }
}
