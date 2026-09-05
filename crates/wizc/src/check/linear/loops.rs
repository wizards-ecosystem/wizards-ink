use super::driver::{Frame, Use, Work};
use super::*;

pub(super) struct LoopState {
    span: Span,
    body: ExprId,
    binder: bool,
    iterator: Option<u32>,
    before: HashMap<u32, Status>,
    zero_run: bool,
}

impl Walk<'_> {
    pub(super) fn start_loop(&mut self, kind: ast::LoopKind, span: Span, work: &mut Work) {
        let header = match &kind {
            ast::LoopKind::Iter {
                inout, iterable, ..
            } => Some((*iterable, if *inout { Use::Borrow } else { Use::Value })),
            ast::LoopKind::While { condition, .. } => Some((*condition, Use::Value)),
            ast::LoopKind::Infinite { .. } => None,
        };
        work.push(Frame::LoopBody { kind, span });
        if let Some((expr, usage)) = header {
            work.push(Frame::Expr(expr, usage));
        }
    }

    pub(super) fn start_loop_body(&mut self, kind: ast::LoopKind, span: Span, work: &mut Work) {
        let (body, binder, iterator, inout) = match &kind {
            ast::LoopKind::Iter {
                inout,
                pat,
                iterable,
                body,
            } => {
                let iterator = (!*inout)
                    .then(|| self.tables.linear_exprs.get(iterable).cloned())
                    .flatten()
                    .map(|ty| {
                        (
                            self.tables.iter_slots[iterable],
                            ty,
                            self.ast.expr(*iterable).span,
                        )
                    });
                (*body, Some(*pat), iterator, *inout)
            }
            ast::LoopKind::While { body, .. } | ast::LoopKind::Infinite { body } => {
                (*body, None, None, false)
            }
        };
        let floor = self.blocks.len();
        if let Some((slot, ty, at)) = &iterator {
            self.open_block();
            self.declare(*slot, *at, ty.clone());
        }
        if let ast::LoopKind::Iter {
            inout: false,
            iterable,
            ..
        } = kind
        {
            self.consume_result(iterable);
        }
        let before = self.state.clone();
        let continue_floor = self.blocks.len();
        if let Some(pattern) = binder {
            self.open_block();
            if inout {
                self.bind_borrowed(pattern);
            } else {
                self.bind_pattern(pattern);
            }
        }
        self.loop_floors.push((floor, continue_floor));
        self.break_states.push(Vec::new());
        work.schedule([
            Frame::Expr(body, Use::Value),
            Frame::Consume(body),
            Frame::LoopFinish(Box::new(LoopState {
                span,
                body,
                binder: binder.is_some(),
                iterator: iterator.map(|(slot, _, _)| slot),
                before,
                zero_run: !matches!(kind, ast::LoopKind::Infinite { .. }),
            })),
        ]);
    }

    pub(super) fn finish_loop(&mut self, state: LoopState, flow: Flow) {
        let LoopState {
            span,
            body,
            binder,
            iterator,
            before,
            zero_run,
        } = state;
        self.loop_floors.pop();
        let mut breaks = self.break_states.pop().expect("this loop's break states");
        if binder {
            self.leave_block(flow, self.ast.expr(body).span, None);
        }
        let repeatable = matches!(flow, Flow::Normal | Flow::Continue);
        let mut post = (zero_run || (!repeatable && breaks.is_empty())).then(|| before.clone());
        let mut flagged = Vec::new();
        if repeatable {
            let mut after = before.clone();
            for (slot, status) in &before {
                let Ownership::Live {
                    moved: before_moved,
                } = &status.ownership
                else {
                    continue;
                };
                let moved = match self.state.get(slot).map(|status| &status.ownership) {
                    Some(Ownership::Moved { at }) | Some(Ownership::Maybe { at }) => *at,
                    Some(Ownership::Live { moved }) if moved != before_moved => moved
                        .values()
                        .find(|at| !before_moved.values().any(|before| before == *at))
                        .copied()
                        .or_else(|| before_moved.values().next().copied())
                        .unwrap_or(status.name),
                    _ => continue,
                };
                after.get_mut(slot).expect("loop entry slot").ownership =
                    Ownership::Moved { at: moved };
                flagged.push((*slot, moved));
                self.diagnostics.push(Diagnostic::error(
                    "resource-moved-in-loop", moved,
                    "this linear value is moved inside a loop, so the next turn would move it again",
                ).with_fixit(
                    "move it after the loop, or create it inside the loop", Vec::new(),
                    crate::diagnostics::Applicability::MaybeIncorrect,
                ));
            }
            post = Some(match post {
                Some(state) => merge(state, after),
                None => after,
            });
        }
        for mut state in breaks.drain(..) {
            state.retain(|slot, _| before.contains_key(slot));
            post = Some(match post {
                Some(joined) => merge(joined, state),
                None => state,
            });
        }
        let mut post = post.expect("a loop exit joins at least one state");
        for (slot, at) in flagged {
            if let Some(status) = post.get_mut(&slot) {
                status.ownership = Ownership::Moved { at };
            }
        }
        self.state = post;
        self.record_unwind(span);
        if let Some(slot) = iterator {
            if let Some(status) = self.state.get_mut(&slot)
                && matches!(status.ownership, Ownership::Live { .. })
            {
                status.ownership = Ownership::Moved { at: span };
            }
            self.leave_block(Flow::Normal, span, None);
        }
    }
}
