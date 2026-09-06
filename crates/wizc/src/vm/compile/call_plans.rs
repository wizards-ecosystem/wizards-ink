use super::*;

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

    pub(super) fn emit_pending(&mut self, op: Op, span: Span, pending: &[CleanupDrop]) -> usize {
        let plan = self.program.intern_cleanup(pending.to_vec());
        let pc = self.emit(op, span);
        self.frame().pending_call_drops[pc] = Some(plan);
        pc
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
            Op::Move(dst, src)
        } else {
            Op::Dup(dst, src)
        };
        self.emit_pending(op, span, pending);
        for drop in pending {
            if drop.slot == src {
                drop.slot = dst;
            }
        }
    }
}
