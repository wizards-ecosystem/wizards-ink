use std::collections::HashMap;

use crate::ast::ExprKind;
use crate::check::world::CleanupHold;
use wizir::code::{Access, Mode as OperandMode, Op, Operand, OwnershipClass, Reg, Rep};
use wizir::ids::ExprId;
use wizir::types::{branch_target, falls_through};

use super::{At, Compiler};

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
        let boundary = self.work.len();
        self.schedule_expr(expr, dst);
        while self.work.len() > boundary {
            match self.work.pop().expect("a compilation continuation") {
                Step::Expr(expr, dst) => {
                    let module = self.module();
                    let ty = self.tables(module).expr_tys.get(&expr);
                    let scalar = ty.and_then(|ty| self.scalar_of(ty));
                    let rep = ty.map(|ty| self.rep_of(ty));
                    let start = self.frame().code.len();
                    let diverges =
                        crate::check::never_yields(self.tables(module), self.ast(module), expr);
                    if diverges {
                        let call = matches!(
                            self.ast(module).expr(expr).kind,
                            ExprKind::Call { .. } | ExprKind::MethodCall { .. }
                        );
                        let at = self.at_expr(expr);
                        self.end_diverging(dst, at, call);
                    }
                    self.set_scalar_hint(dst, scalar);
                    let hold = match ty {
                        Some(ty) if dst >= self.frame().temps_start() => {
                            self.checked.world.cleanup_hold(&self.close(ty))
                        }
                        _ => CleanupHold::None,
                    };
                    let held = hold != CleanupHold::None;
                    *self.frame_mut().result_contexts.entry(dst).or_default() += 1;
                    if held {
                        *self.frame_mut().held_results.entry(dst).or_default() += 1;
                    }
                    self.defer(move |this| {
                        leave_context(&mut this.frame_mut().result_contexts, dst);
                        if held {
                            leave_context(&mut this.frame_mut().held_results, dst);
                            // An enclosing expression that writes the same register owns the value.
                            if !diverges && !this.frame().result_contexts.contains_key(&dst) {
                                this.evaluated_temp(dst, hold == CleanupHold::Lexical);
                            }
                        }
                        this.clear_scalar_hint(dst);
                        if let Some(rep) = rep {
                            this.narrow_final_writes(start, dst, rep);
                        }
                    });
                    self.expr_inner(expr, dst);
                }
                Step::Then(next) => next(self, ()),
            }
        }
    }

    /// `dst` keeps the class the paths that write it declare.
    pub(super) fn end_diverging(&mut self, dst: Reg, at: At, terminate: bool) {
        let declared = self
            .frame_mut()
            .ownership
            .get(dst as usize)
            .copied()
            .flatten()
            .unwrap_or(OwnershipClass::None);
        self.defer(move |this| {
            if terminate {
                this.emit(Op::Unreachable, at);
            }
            this.note_ownership(dst, declared);
        });
    }

    fn narrow_final_writes(&mut self, start: usize, dst: Reg, rep: Rep) {
        if rep == Rep::Any {
            return;
        }
        let tables = self.program.tables();
        let code = &self.frame().code;
        let mut jumps = HashMap::<usize, Vec<usize>>::new();
        let mut work = Vec::new();
        let mut writes = Vec::new();
        for (pc, &op) in code.iter().enumerate().skip(start) {
            if let Some(target) = branch_target(op).map(|target| target as usize)
                && (start..code.len()).contains(&target)
            {
                jumps.entry(target).or_default().push(pc);
            }
            let effects = op.effects(tables);
            let writes_dst =
                op.assigned_reg() == Some(dst) || effects.accesses.contains(&(dst, Access::Write));
            if writes_dst {
                writes.push(pc);
            }
            if writes_dst || effects.accesses.iter().any(|&(reg, _)| reg == dst) {
                work.push(pc);
            }
        }
        let mut later_access = vec![false; code.len() - start];
        while let Some(pc) = work.pop() {
            let fallthrough = pc
                .checked_sub(1)
                .filter(|&previous| previous >= start && falls_through(code[previous]));
            let incoming = jumps.get(&pc).into_iter().flatten().copied();
            for predecessor in fallthrough.into_iter().chain(incoming) {
                if !std::mem::replace(&mut later_access[predecessor - start], true) {
                    work.push(predecessor);
                }
            }
        }
        for pc in writes {
            if !later_access[pc - start] {
                self.narrow(pc, rep);
            }
        }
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
        let at = self.at_expr(expr);
        let ty = &self.tables(self.module()).expr_tys[&expr];
        let class = self.ownership_class(self.module(), ty, &self.frame().param_bounds);
        let rep = self.rep_of(ty);
        self.note_ownership(dst, class);
        self.place_of(
            expr,
            Box::new(move |this, (root, path)| {
                let pc = this.emit(
                    Op::Load(dst, Operand::at(root, path, OperandMode::Borrow)),
                    at,
                );
                this.narrow(pc, rep);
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
