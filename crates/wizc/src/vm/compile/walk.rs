use std::collections::HashMap;

use crate::ast::{ExprId, ExprKind};
use crate::check::world::CleanupHold;
use crate::span::Span;
use crate::vm::code::{Mode as OperandMode, Op, Operand, OwnershipClass, Reg};

use super::{Compiler, scalar_type};

fn leave_context(contexts: &mut HashMap<Reg, u32>, dst: Reg) {
    let count = contexts
        .get_mut(&dst)
        .expect("an expression result context");
    *count -= 1;
    if *count == 0 {
        contexts.remove(&dst);
    }
}

pub(super) type Continuation<'this, T = ()> = Box<dyn FnOnce(&mut Compiler<'this>, T) + 'this>;

pub(super) enum Step<'continuation> {
    Expr(ExprId, Reg),
    Then(Continuation<'continuation>),
}

impl<'checked> Compiler<'checked> {
    pub(super) fn walk_expr(&mut self, expr: ExprId, dst: Reg) {
        #[cfg(feature = "stack-profile")]
        crate::stack_profile::sample("vm.compile");
        let boundary = self.work.len();
        self.schedule_expr(expr, dst);
        while self.work.len() > boundary {
            match self.work.pop().expect("a compilation continuation") {
                Step::Expr(expr, dst) => {
                    let module = self.module();
                    let ty = self.tables(module).expr_tys.get(&expr);
                    let scalar = ty.and_then(scalar_type);
                    if crate::check::never_yields(self.tables(module), self.ast(module), expr) {
                        let node = self.ast(module).expr(expr);
                        let call = matches!(
                            node.kind,
                            ExprKind::Call { .. } | ExprKind::MethodCall { .. }
                        );
                        self.end_diverging(dst, node.span, call);
                    }
                    self.set_scalar_hint(dst, scalar);
                    let held = dst >= self.frame().temps_start()
                        && ty.is_some_and(|ty| {
                            self.checked.world.cleanup_hold(ty) != CleanupHold::None
                        });
                    *self.frame_mut().result_contexts.entry(dst).or_default() += 1;
                    if held {
                        *self.frame_mut().held_results.entry(dst).or_default() += 1;
                    }
                    self.defer(move |this| {
                        leave_context(&mut this.frame_mut().result_contexts, dst);
                        if held {
                            leave_context(&mut this.frame_mut().held_results, dst);
                        }
                        this.clear_scalar_hint(dst);
                    });
                    self.expr_inner(expr, dst);
                }
                Step::Then(next) => next(self, ()),
            }
        }
    }

    /// `dst` keeps the class the paths that write it declare.
    pub(super) fn end_diverging(&mut self, dst: Reg, span: Span, terminate: bool) {
        let declared = self
            .frame_mut()
            .ownership
            .get(dst as usize)
            .copied()
            .flatten()
            .unwrap_or(OwnershipClass::None);
        self.defer(move |this| {
            if terminate {
                this.emit(Op::Unreachable, span);
            }
            this.note_ownership(dst, declared);
        });
    }

    pub(super) fn defer(&mut self, next: impl FnOnce(&mut Self) + 'checked) {
        self.work
            .push(Step::Then(Box::new(move |this, ()| next(this))));
    }

    pub(super) fn schedule_expr(&mut self, expr: ExprId, dst: Reg) {
        self.work.push(Step::Expr(expr, dst));
    }

    pub(super) fn after_expr(
        &mut self,
        expr: ExprId,
        dst: Reg,
        next: impl FnOnce(&mut Self) + 'checked,
    ) {
        self.defer(next);
        self.schedule_expr(expr, dst);
    }

    pub(super) fn after_temp(
        &mut self,
        expr: ExprId,
        next: impl FnOnce(&mut Self, Reg) + 'checked,
    ) {
        let dst = self
            .frame_tables()
            .linear_temp(expr)
            .unwrap_or_else(|| self.temp());
        self.after_expr(expr, dst, move |this| next(this, dst));
    }

    pub(super) fn after_read_expr(
        &mut self,
        expr: ExprId,
        dst: Reg,
        next: impl FnOnce(&mut Self) + 'checked,
    ) {
        if self.source_mode(expr) == OperandMode::Move && self.binding_place(expr) {
            self.borrow_place(expr, dst, next);
        } else {
            self.after_expr(expr, dst, next);
        }
    }

    pub(super) fn borrow_place(
        &mut self,
        expr: ExprId,
        dst: Reg,
        next: impl FnOnce(&mut Self) + 'checked,
    ) {
        let span = self.expr_span(expr);
        let ty = &self.tables(self.module()).expr_tys[&expr];
        let class = self.ownership_class(self.module(), ty, &self.frame().param_bounds);
        self.note_ownership(dst, class);
        self.place_of(
            expr,
            Box::new(move |this, (root, path)| {
                this.emit(
                    Op::Load(dst, Operand::at(root, path, OperandMode::Borrow)),
                    span,
                );
                next(this);
            }),
        );
    }

    pub(super) fn after_read(
        &mut self,
        expr: ExprId,
        next: impl FnOnce(&mut Self, Reg) + 'checked,
    ) {
        if self.source_mode(expr) == OperandMode::Move && self.binding_place(expr) {
            let dst = self.temp();
            self.after_read_expr(expr, dst, move |this| next(this, dst));
        } else {
            self.after_temp(expr, next);
        }
    }

    pub(super) fn expr_values(
        &mut self,
        mut expressions: std::vec::IntoIter<ExprId>,
        mut values: Vec<Reg>,
        next: Continuation<'checked, Vec<Reg>>,
    ) {
        if let Some(expr) = expressions.next() {
            self.after_temp(expr, move |this, value| {
                values.push(value);
                this.expr_values(expressions, values, next);
            });
        } else {
            self.defer(move |this| next(this, values));
        }
    }
}
