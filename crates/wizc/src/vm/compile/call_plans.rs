use super::*;
use crate::vm::code::{Mode as OperandMode, Operand};

#[cfg(test)]
mod tests;

impl Compiler<'_> {
    pub(super) fn call_plan(&self, expr: ExprId) -> Vec<CleanupDrop> {
        self.tables(self.module())
            .pre_call_drops
            .get(&expr)
            .into_iter()
            .flatten()
            .map(|drop| CleanupDrop {
                slot: drop.slot,
                moved: drop.moved.clone(),
            })
            .collect()
    }

    pub(super) fn writeback_plan(&mut self, expr: ExprId, ordinal: u32) -> u32 {
        let entries = self
            .tables(self.module())
            .writeback_drops
            .get(&(expr, ordinal))
            .expect("checked writeback delivery state")
            .iter()
            .map(|drop| CleanupDrop {
                slot: drop.slot,
                moved: drop.moved.clone(),
            })
            .collect();
        self.intern_plan(CleanupPlan {
            vacancies: Vec::new(),
            entries,
            kind: PlanKind::Scope,
        })
    }

    pub(super) fn intern_plan(&mut self, plan: CleanupPlan) -> u32 {
        if let Some(index) = self.plans.get(&plan) {
            return *index;
        }
        let index = self.program.cleanups.len() as u32;
        self.program.cleanups.push(plan.clone());
        self.plans.insert(plan, index);
        index
    }

    /// The checker's unwind plan at `span`, entry zero when it names none.
    pub(super) fn scope_plan(&mut self, span: Span) -> u32 {
        if let Some(plan) = self.frame().span_plans.get(&span) {
            return *plan;
        }
        let module = self.module();
        let plan = match self.tables(module).unwind_drops.get(&span) {
            Some(drops) => {
                let entries = drops
                    .iter()
                    .map(|drop| CleanupDrop {
                        slot: drop.slot,
                        moved: drop.moved.clone(),
                    })
                    .collect();
                self.intern_plan(CleanupPlan {
                    vacancies: Vec::new(),
                    entries,
                    kind: PlanKind::Scope,
                })
            }
            None => 0,
        };
        self.frame().span_plans.insert(span, plan);
        plan
    }

    pub(super) fn emit_pending(&mut self, op: Op, span: Span, pending: &[CleanupDrop]) -> usize {
        let resume = self.scope_plan(span);
        let plan = self.intern_plan(CleanupPlan {
            vacancies: Vec::new(),
            entries: pending.to_vec(),
            kind: PlanKind::PendingCall { resume },
        });
        self.emit_planned(op, span, plan)
    }

    pub(super) fn seat_call_arg(
        &mut self,
        pending: &mut [CleanupDrop],
        dst: Reg,
        src: Reg,
        move_value: bool,
        span: Span,
    ) {
        if dst == src {
            return;
        }
        let owned = pending.iter().any(|drop| drop.slot == src);
        let op = if owned || move_value {
            Op::Assign(dst, Operand::local(src, OperandMode::Move))
        } else {
            Op::Assign(dst, Operand::local(src, OperandMode::Copy))
        };
        self.emit_pending(op, span, pending);
        for drop in pending {
            if drop.slot == src {
                drop.slot = dst;
            }
        }
    }
}
