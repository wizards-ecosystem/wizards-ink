use crate::ast;
use crate::check::PatRes;
use crate::check::transaction::retire::{self, admit};
use crate::check::types::Ty;
use crate::compiler_control::CompilerError;
use wizir::ids::FnId;
use wizir::ids::{ExprId, PatId, Site};
use wizir::span::Span;

use super::driver::ClosureState;
use super::storage::{
    Ownership, Path, Result, State, Status, empty_drop_list, empty_path_list, push_drop, reverse,
};
use super::{Drop, Flow, Walk, budgeted_truncate, collect, owned_vec, push_scalar, storage};

impl<'budget> Walk<'budget> {
    /// A drop list never names a value that may have been moved: `refuse_maybe_moved` ran first.
    pub(super) fn admit_drop(&self, slot: u32, status: &Status<'budget>) -> Result<Drop> {
        if status.ownership.maybe_at(self.budget)?.is_some() {
            return Err(self.budget.stop_error(CompilerError::Invalidated));
        }
        let moved = match &status.ownership {
            Ownership::Live { moved } => moved.copied_paths(self.budget)?,
            Ownership::Borrowed | Ownership::Held => empty_path_list(self.budget)?,
            _ => return Err(self.budget.stop_error(CompilerError::Invalidated)),
        };
        let holds_resource =
            self.world
                .holds_resource_with_bounds_in(self.budget, status.ty, self.bounds)?;
        let ty = status.ty.copy_in(self.budget)?;
        admit(self.budget, 1, || Drop {
            slot,
            name: status.name,
            moved,
            ty,
            holds_resource,
        })
    }

    pub(super) fn open_block(&mut self) -> Result<()> {
        let start = self.block_slots.len();
        push_scalar(
            self.budget,
            &mut self.block_starts,
            &mut self.block_start_capacity,
            || start,
        )
    }

    pub(super) fn declare_pattern(&mut self, slot: u32, pat: PatId, ty: &'budget Ty) -> Result<()> {
        let pattern = self.ast.pat(pat);
        let wildcard = matches!(pattern.kind, ast::PatKind::Wildcard(_));
        self.declare_live(slot, pattern.span, ty, wildcard)
    }

    /// A temporary, an iterator or a spawned body's capture: owned, but no binding a position shows.
    pub(super) fn declare_temp(&mut self, slot: u32, at: Span, ty: &'budget Ty) -> Result<()> {
        self.declare_live(slot, at, ty, true)
    }

    fn declare_live(&mut self, slot: u32, name: Span, ty: &'budget Ty, temp: bool) -> Result<()> {
        if self.state.contains(self.budget, slot)? {
            return Ok(());
        }
        let mut status = Status::new(self.budget, name, ty, Ownership::live(self.budget)?)?;
        status.temp = temp;
        self.state.insert(self.budget, slot, status)?;
        push_scalar(
            self.budget,
            &mut self.block_slots,
            &mut self.block_slot_capacity,
            || slot,
        )
    }

    /// A copyable binding whose value may reach a channel joins its block's cleanup sequence.
    pub(super) fn declare_held(&mut self, slot: u32, name: Span, ty: &'budget Ty) -> Result<()> {
        if self.state.contains(self.budget, slot)? {
            return Ok(());
        }
        let status = Status::new(self.budget, name, ty, Ownership::held(self.budget)?)?;
        self.state.insert(self.budget, slot, status)?;
        push_scalar(
            self.budget,
            &mut self.block_slots,
            &mut self.block_slot_capacity,
            || slot,
        )
    }

    pub(super) fn enter_fn(&mut self, id: FnId) -> Result<()> {
        self.open_block()?;
        self.budget.work(1)?;
        self.function = Some(id);
        let info = self.world.fn_info(id);
        if self.world.is_own_close(id) {
            self.closing = self.world.resource_of(&info.params[0].ty);
        }
        for (slot, param) in info.params.iter().enumerate() {
            self.budget.work(1)?;
            if (param.inout || param.read)
                && self
                    .world
                    .is_linear_in(self.budget, info.module, &param.ty, &info.bounds)?
            {
                let slot = u32::try_from(slot).map_err(|_| self.budget.overflow_error())?;
                let ownership = if param.read {
                    Ownership::read(self.budget)?
                } else {
                    Ownership::borrowed(self.budget)?
                };
                let status = Status::new(self.budget, param.span, &param.ty, ownership)?;
                self.state.insert(self.budget, slot, status)?;
                push_scalar(
                    self.budget,
                    &mut self.block_slots,
                    &mut self.block_slot_capacity,
                    || slot,
                )?;
            } else if param.inout || param.read {
                // The caller's place owns a lent value, so no cleanup here releases it.
            } else if slot == 0
                && self.closing.is_some()
                && matches!(self.ast.pat(param.pattern).kind, ast::PatKind::Wildcard(_))
            {
                self.report_fixit(
                    "resource-close-escape",
                    self.ast.pat(param.pattern).span,
                    "a resource's own `close` cannot ignore its argument: `_` would hand it straight back to this `close`",
                    "name the argument and take it apart with the resource's own constructor pattern",
                )?;
            } else {
                self.bind_pattern(param.pattern)?;
                self.discard_pattern(param.pattern, Site::Pat(param.pattern))?;
            }
        }
        Ok(())
    }

    pub(super) fn set_state(&mut self, state: State<'budget>) -> Result<()> {
        let old = std::mem::replace(&mut self.state, state);
        old.finish(self.budget)
    }

    pub(super) fn restore_outer(&mut self, outer: ClosureState<'budget>) -> Result<()> {
        let mut outer = outer;
        std::mem::swap(&mut self.read_loans, &mut outer.read_loans);
        retire::finish(self.budget, outer.read_loans, Ok(()))?;
        self.read_loan_capacity = outer.read_loan_capacity;
        std::mem::swap(&mut self.state, &mut outer.state);
        std::mem::swap(&mut self.block_starts, &mut outer.block_starts);
        std::mem::swap(&mut self.block_slots, &mut outer.block_slots);
        std::mem::swap(&mut self.loop_floors, &mut outer.loop_floors);
        std::mem::swap(&mut self.loop_exits, &mut outer.loop_exits);
        std::mem::swap(&mut self.restores, &mut outer.restores);
        outer.state.finish(self.budget)?;
        retire::finish(self.budget, outer.block_starts, Ok(()))?;
        retire::finish(self.budget, outer.block_slots, Ok(()))?;
        retire::finish(self.budget, outer.loop_floors, Ok(()))?;
        retire::finish(self.budget, outer.loop_exits, Ok(()))?;
        retire::finish(self.budget, outer.restores, Ok(()))?;
        self.block_start_capacity = outer.block_start_capacity;
        self.block_slot_capacity = outer.block_slot_capacity;
        self.loop_floor_capacity = outer.loop_floor_capacity;
        self.loop_exit_capacity = outer.loop_exit_capacity;
        self.open_loops = outer.open_loops;
        self.restore_capacity = outer.restore_capacity;
        self.closing = outer.closing;
        self.spawned = outer.spawned;
        self.owner = outer.owner;
        Ok(())
    }

    pub(super) fn own_result(&mut self, expr: ExprId, flow: Flow) -> Result<()> {
        if flow.diverges() {
            return Ok(());
        }
        let Some(slot) = self.linear_temp(expr)? else {
            return Ok(());
        };
        let ty = self
            .linear_ty(expr)?
            .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
        self.declare_temp(slot, self.expr_span(expr)?, ty)
    }

    pub(super) fn consume_result(&mut self, expr: ExprId) -> Result<()> {
        let Some(slot) = self.linear_temp(expr)? else {
            return Ok(());
        };
        if matches!(
            self.state
                .get(self.budget, slot)?
                .map(|status| &status.ownership),
            Some(Ownership::Live { .. })
        ) {
            self.take_path(
                slot,
                Path::new(self.budget)?,
                self.expr_span(expr)?,
                false,
                false,
            )?;
        }
        Ok(())
    }

    pub(super) fn discard_result(&mut self, expr: ExprId, at: Site) -> Result<()> {
        let Some(slot) = self.linear_temp(expr)? else {
            return Ok(());
        };
        self.discard_slots(&[slot], at)
    }

    pub(super) fn discard_pattern(&mut self, pat: wizir::ids::PatId, at: Site) -> Result<()> {
        let slots = self.pattern_wildcards(pat)?;
        let result = self.discard_slots(&slots, at);
        retire::finish(self.budget, slots, result)
    }

    pub(super) fn record_drops(&mut self, at: Site, floor: usize) -> Result<()> {
        let covered = self.record_drops_except(at, floor, &[])?;
        retire::finish(self.budget, covered, Ok(()))
    }

    pub(super) fn live_drops(&mut self, excluded: &[u32]) -> Result<storage::DropList> {
        let mut live = empty_drop_list(self.budget)?;
        for index in 0..self.block_slots.len() {
            self.budget.work(1)?;
            let slot = self.block_slots[index];
            if excluded.binary_search(&slot).is_ok() {
                continue;
            }
            self.refuse_maybe_moved(slot)?;
            let Some(status) = self.state.get(self.budget, slot)? else {
                continue;
            };
            if matches!(
                status.ownership,
                Ownership::Live { .. } | Ownership::Borrowed | Ownership::Held
            ) {
                push_drop(self.budget, &mut live, self.admit_drop(slot, status)?)?;
            }
        }
        reverse(self.budget, &mut live)?;
        Ok(live)
    }

    pub(super) fn record_unwind(&mut self, at: Site) -> Result<()> {
        self.record_unwind_except(at, &[])
    }

    pub(super) fn leave_block(
        &mut self,
        flow: Flow,
        at: Site,
        outgoing: Option<ExprId>,
    ) -> Result<()> {
        self.observe_within(self.site_span(at)?)?;
        if flow == Flow::Normal {
            let mut excluded = owned_vec(self.budget)?;
            let mut capacity = 0;
            if let Some(slot) = outgoing
                .map(|expr| self.linear_temp(expr))
                .transpose()?
                .flatten()
            {
                push_scalar(self.budget, &mut excluded, &mut capacity, || slot)?;
            }
            let mut covered = self.record_drops_except(
                at,
                self.block_starts
                    .len()
                    .checked_sub(1)
                    .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?,
                &excluded,
            )?;
            let mut covered_capacity = crate::compiler_control::logical_capacity_growth(
                0,
                u64::try_from(covered.len()).map_err(|_| self.budget.overflow_error())?,
            )
            .ok_or_else(|| self.budget.overflow_error())?;
            for slot in &excluded {
                push_scalar(self.budget, &mut covered, &mut covered_capacity, || *slot)?;
            }
            self.budget.sort(
                u64::try_from(covered.len()).map_err(|_| self.budget.overflow_error())?,
                4,
            )?;
            self.budget.poll()?;
            covered.sort_unstable();
            self.record_unwind_except(at, &covered)?;
            retire::finish(self.budget, excluded, Ok(()))?;
            retire::finish(self.budget, covered, Ok(()))?;
        }
        let start = self
            .block_starts
            .last()
            .copied()
            .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
        for index in start..self.block_slots.len() {
            self.budget.work(1)?;
            self.state.remove(self.budget, self.block_slots[index])?;
        }
        let count = self.block_slots.len() - start;
        budgeted_truncate(
            self.budget,
            &mut self.block_slots,
            start,
            u64::try_from(count).map_err(|_| self.budget.overflow_error())?,
        )?;
        let last = self.block_starts.len() - 1;
        budgeted_truncate(self.budget, &mut self.block_starts, last, 1)
    }

    fn discard_slots(&mut self, slots: &[u32], at: Site) -> Result<()> {
        let mut drops = empty_drop_list(self.budget)?;
        for slot in slots {
            self.budget.work(1)?;
            let Some(status) = self.state.get(self.budget, *slot)? else {
                continue;
            };
            if !matches!(status.ownership, Ownership::Live { .. }) {
                continue;
            }
            push_drop(self.budget, &mut drops, self.admit_drop(*slot, status)?)?;
        }
        reverse(self.budget, &mut drops)?;
        if drops.is_empty() {
            retire::finish(self.budget, drops, Ok(()))?;
        } else {
            self.drops.append(self.budget, (self.owner, at), drops)?;
        }
        for slot in slots {
            self.budget.work(1)?;
            let live = matches!(
                self.state
                    .get(self.budget, *slot)?
                    .map(|status| &status.ownership),
                Some(Ownership::Live { .. })
            );
            if live {
                let next = Ownership::moved(self.budget, self.site_span(at)?)?;
                self.state
                    .get_mut(self.budget, *slot)?
                    .expect("known linear slot")
                    .replace_ownership(self.budget, next)?;
            }
        }
        Ok(())
    }

    fn pattern_wildcards(&self, pat: wizir::ids::PatId) -> Result<Vec<u32>> {
        let nodes = collect::pattern_nodes(self.budget, self.ast, pat)?;
        let mut slots = owned_vec(self.budget)?;
        let mut capacity = 0;
        for pat in &nodes {
            self.budget.work(1)?;
            self.budget.lookup(4)?;
            self.budget.lookup(4)?;
            if matches!(self.ast.pat(*pat).kind, ast::PatKind::Wildcard(_))
                && self.linear_pat(*pat).is_some()
                && let Some(PatRes::Binding(slot)) = self.tables.pattern_resolutions.get(pat)
            {
                push_scalar(self.budget, &mut slots, &mut capacity, || *slot)?;
            }
        }
        retire::finish(self.budget, nodes, Ok(()))?;
        Ok(slots)
    }

    fn record_drops_except(
        &mut self,
        at: Site,
        floor: usize,
        excluded: &[u32],
    ) -> Result<Vec<u32>> {
        self.budget.work(1)?;
        let start = *self
            .block_starts
            .get(floor)
            .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
        let mut live = empty_drop_list(self.budget)?;
        let mut covered = owned_vec(self.budget)?;
        let mut covered_capacity = 0;
        let mut own_argument = false;
        for index in start..self.block_slots.len() {
            self.budget.work(1)?;
            let slot = self.block_slots[index];
            if excluded.binary_search(&slot).is_ok() {
                continue;
            }
            self.refuse_maybe_moved(slot)?;
            let Some(status) = self.state.get(self.budget, slot)? else {
                continue;
            };
            match status.ownership {
                Ownership::Held => {}
                Ownership::Live { .. } => {
                    own_argument |=
                        self.closing.is_some() && (slot == 0 || self.retiring == Some(slot));
                }
                _ => continue,
            }
            push_drop(self.budget, &mut live, self.admit_drop(slot, status)?)?;
            push_scalar(self.budget, &mut covered, &mut covered_capacity, || slot)?;
        }
        if own_argument {
            retire::finish(self.budget, live, Ok(()))?;
            retire::finish(self.budget, covered, Ok(()))?;
            self.report_fixit(
                "resource-close-escape",
                self.site_span(at)?,
                "a resource's own `close` leaves its argument live here, and cleanup would hand it back to this `close`",
                "take it apart with the resource's own constructor pattern on every path",
            )?;
            return owned_vec(self.budget);
        }
        reverse(self.budget, &mut live)?;
        if live.is_empty() {
            retire::finish(self.budget, live, Ok(()))?;
        } else {
            self.drops.append(self.budget, (self.owner, at), live)?;
        }
        self.budget.sort(
            u64::try_from(covered.len()).map_err(|_| self.budget.overflow_error())?,
            4,
        )?;
        self.budget.poll()?;
        covered.sort_unstable();
        Ok(covered)
    }

    /// A value that may have been moved can be neither used nor cleaned up, so any drop list that would
    /// hold it refuses it once; it then counts as moved.
    fn refuse_maybe_moved(&mut self, slot: u32) -> Result<()> {
        let at = match self.state.get(self.budget, slot)? {
            Some(status) => status.ownership.maybe_at(self.budget)?,
            None => None,
        };
        let Some(at) = at else {
            return Ok(());
        };
        self.report_maybe_moved(slot, at)?;
        let status = self
            .state
            .get_mut(self.budget, slot)?
            .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
        if let Ownership::Live { moved } = &mut status.ownership {
            return moved.settle(self.budget);
        }
        let next = Ownership::moved(self.budget, at)?;
        status.replace_ownership(self.budget, next)
    }

    fn report_maybe_moved(&mut self, slot: u32, at: Span) -> Result<()> {
        if slot == 0 && self.closing.is_some() {
            return self.report_fixit(
                "resource-close-escape",
                at,
                "a resource's own `close` takes its argument apart on some paths only; \
                 on the others cleanup would hand it back to this `close`",
                "take it apart with the resource's own constructor pattern on every path",
            );
        }
        self.report_fixit(
            "resource-not-consumed",
            at,
            "a linear value is moved on some paths and not others",
            "move it on every path, or move the consuming operation outside the branch",
        )
    }

    fn record_unwind_except(&mut self, at: Site, excluded: &[u32]) -> Result<()> {
        let live = self.live_drops(excluded)?;
        if live.is_empty() {
            retire::finish(self.budget, live, Ok(()))?;
            self.unwind_drops.remove(self.budget, (self.owner, at))
        } else {
            self.unwind_drops.set(self.budget, (self.owner, at), live)
        }
    }
}
