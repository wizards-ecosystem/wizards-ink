use crate::ast::{ExprId, Site};
use crate::check::world::CleanupHold;
use crate::vm::code::{CleanupDrop, CleanupPlan, Op, Operand, OwnershipClass, Reg};
use crate::vm::memory::register_holds_resource;

use super::{At, Compiler, moved_or_copied};

impl Compiler<'_> {
    pub(super) fn pre_call_drops(&self, expr: ExprId) -> Vec<CleanupDrop> {
        self.frame_tables()
            .pre_call_drops(expr)
            .into_iter()
            .flatten()
            .filter_map(|drop| self.owner_drop(drop))
            .collect()
    }

    pub(super) fn writeback_plan(&mut self, expr: ExprId, ordinal: u32) -> u32 {
        let tables = self.frame_tables();
        let entries = match tables.writeback_drops(expr, ordinal) {
            Some(drops) => drops
                .iter()
                .filter_map(|drop| self.owner_drop(drop))
                .collect(),
            // A call after a statement that diverged is compiled but never reached.
            None if tables.pre_call_drops(expr).is_none() => Vec::new(),
            None => panic!("checked writeback delivery state"),
        };
        self.intern_plan(CleanupPlan::scope(entries))
    }

    /// A checker owner as a plan entry: a slot kept by a shadow is cleaned through it ([ADR-0209]).
    /// In an instance a checker owner whose type there is neither linear nor held to its block's end
    /// is no owner.
    pub(super) fn owner_drop(&self, drop: &crate::check::linear::Drop) -> Option<CleanupDrop> {
        let mut entry = CleanupDrop::from(drop);
        if let Some(theta) = self
            .instancing
            .theta
            .as_deref()
            .filter(|theta| !theta.is_empty())
        {
            let ty = drop.ty.instantiate(theta);
            let class = self.ownership_of_closed(self.module(), &ty, &self.frame().param_bounds);
            if !class.is_linear() && self.checked.world.cleanup_hold(&ty) == CleanupHold::None {
                return None;
            }
            entry.holds_resource = class == OwnershipClass::Resource;
        }
        if let Some(Some(shadow)) = self.frame().shadows.get(drop.slot as usize) {
            entry.slot = *shadow;
        }
        Some(entry)
    }

    pub(super) fn owner(&self, reg: Reg) -> CleanupDrop {
        CleanupDrop::intact(
            reg,
            register_holds_resource(&self.frame().slot_ownership, reg),
        )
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

    /// The checker's unwind plan at `site`, entry zero when it names none.
    pub(super) fn scope_plan(&mut self, site: Option<Site>) -> u32 {
        let Some(site) = site else {
            return 0;
        };
        if let Some(plan) = self.frame_mut().site_plans.get(&site) {
            return *plan;
        }
        let plan = match self.frame_tables().unwind_drops(self.frame().body, site) {
            Some(drops) => {
                let entries = drops
                    .iter()
                    .filter_map(|drop| self.owner_drop(drop))
                    .collect();
                self.intern_plan(CleanupPlan::scope(entries))
            }
            None => 0,
        };
        self.frame_mut().site_plans.insert(site, plan);
        plan
    }

    pub(super) fn emit_pending(&mut self, op: Op, at: At, pending: &[CleanupDrop]) -> usize {
        let resume = self.scope_plan(at.site);
        let plan = self.intern_plan(CleanupPlan::pending_call(pending.to_vec(), resume));
        self.emit_planned(op, at, plan)
    }

    pub(super) fn seat_call_arg(
        &mut self,
        pending: &mut [CleanupDrop],
        dst: Reg,
        src: Reg,
        move_value: bool,
        at: At,
    ) {
        if dst == src {
            return;
        }
        let owned = pending.iter().any(|drop| drop.slot == src);
        let mode = moved_or_copied(owned || move_value);
        self.emit_pending(Op::Assign(dst, Operand::local(src, mode)), at, pending);
        for drop in pending {
            if drop.slot == src {
                drop.slot = dst;
            }
        }
    }
}
