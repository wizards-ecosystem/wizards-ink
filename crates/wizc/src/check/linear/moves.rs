use crate::ast::{self, ExprKind};
use crate::check::transaction::retire::{self, Retirement, add, admit};
use crate::check::types::Ty;
use crate::check::world::CleanupHold;
use crate::check::{NameRes, PatRes};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{reserve_next, reserve_vec};
use wizir::ids::{ExprId, Site};
use wizir::span::Span;

use super::storage::{
    Move, MovedPaths, Ownership, Path, Result, State, Status, empty_drop_list, push_drop,
};
use super::{Flow, PlaceRoot, Walk, collect, driver, owned_vec, pop_scalar, push_scalar};

enum MergeAction {
    TakeRight { index: usize },
    KeepLeft { index: usize },
    Replace { index: usize, ownership: Ownership },
}

impl<'budget> Walk<'budget> {
    /// How `value` is used when `pats` take it apart: a `close` argument its own constructor takes apart retires.
    pub(super) fn destructuring_use(
        &self,
        value: ExprId,
        pats: impl Iterator<Item = wizir::ids::PatId>,
    ) -> Result<driver::Use> {
        let Some(closing) = self.closing else {
            return Ok(driver::Use::Value);
        };
        self.budget.lookup(4)?;
        if !matches!(self.expr_kind(value)?, ExprKind::Name(_))
            || self.tables.name_resolutions.get(&value) != Some(&NameRes::Local(0))
        {
            return Ok(driver::Use::Value);
        }
        let mut pending = owned_vec(self.budget)?;
        let mut capacity = 0;
        for pat in pats {
            push_scalar(self.budget, &mut pending, &mut capacity, || pat)?;
        }
        let mut constructor = true;
        while constructor && let Some(pat) = pending.pop() {
            self.budget.work(1)?;
            if let ast::PatKind::Or(alternatives) = &self.ast.pat(pat).kind {
                for alternative in alternatives {
                    push_scalar(self.budget, &mut pending, &mut capacity, || *alternative)?;
                }
            } else {
                self.budget.lookup(4)?;
                constructor = matches!(
                    self.tables.pattern_resolutions.get(&pat),
                    Some(PatRes::Struct { id, .. }) if *id == closing
                );
            }
        }
        let usage = if constructor {
            driver::Use::Retire
        } else {
            driver::Use::Value
        };
        retire::finish(self.budget, pending, Ok(usage))
    }

    pub(super) fn has_resource_ancestor(&self, mut expr: ExprId) -> Result<bool> {
        loop {
            let base = match self.expr_kind(expr)? {
                ExprKind::Field { base, .. } | ExprKind::Index { base, .. } => *base,
                _ => return Ok(false),
            };
            self.budget.lookup(4)?;
            if let Some(ty) = self.tables.expr_tys.get(&base) {
                self.budget.lookup(4)?;
                if self.world.is_resource(ty) {
                    return Ok(true);
                }
            }
            expr = base;
        }
    }

    pub(super) fn take_path(
        &mut self,
        slot: u32,
        path: Path,
        span: Span,
        resource_ancestor: bool,
        retires: bool,
    ) -> Result<()> {
        self.check_read_loans(0, slot, path.as_slice(), span)?;
        let Some(status) = self.state.get(self.budget, slot)? else {
            return path.finish(self.budget);
        };
        if matches!(status.ownership, Ownership::Held) {
            return path.finish(self.budget);
        }
        if slot == 0
            && path.is_empty()
            && self.closing.is_some()
            && !retires
            && matches!(status.ownership, Ownership::Live { .. })
        {
            self.report_fixit(
                "resource-close-escape",
                span,
                "a resource's own `close` cannot move its argument away: wherever it went, \
                 cleanup would hand it back to this `close`",
                "take it apart with the resource's own constructor pattern in a `match` or `let`",
            )?;
            self.mark_moved(slot, span)?;
            return path.finish(self.budget);
        }
        self.budget.work(1)?;
        let resource_field =
            resource_ancestor || (!path.is_empty() && self.world.is_resource(status.ty));
        let borrowed = matches!(status.ownership, Ownership::Borrowed);
        let read = matches!(status.ownership, Ownership::Read);
        if resource_field {
            self.report_fixit(
                "resource-field",
                span,
                "a declared resource is one linear leaf; its fields cannot be moved out separately",
                "consume the whole resource, usually by pattern matching inside its `close`",
            )?;
            return path.finish(self.budget);
        }
        if borrowed {
            self.report_fixit(
                "resource-moved-out-of-borrow",
                span,
                "an `inout` linear value belongs to the caller and cannot be given away",
                "take it by value if this function is meant to consume it",
            )?;
            return path.finish(self.budget);
        }
        if self.in_guard {
            self.report_fixit(
                "resource-moved-in-guard",
                span,
                "a `match` guard cannot move a linear value: it runs on arms that are not taken",
                "test something that does not consume it, and move it inside the arm",
            )?;
            return path.finish(self.budget);
        }
        if read {
            self.report_fixit(
                "read-param-moved",
                span,
                "a `read` parameter belongs to the caller and cannot be given away",
                "pass it on to another `read` parameter, or take it by value if this function is meant to consume it",
            )?;
            return path.finish(self.budget);
        }
        let conflict = self.move_conflict(slot, path.as_slice())?;
        if let Some((message, at)) = conflict {
            self.move_error(span, at, message)?;
            if let Some(Ownership::Live { moved }) = self
                .state
                .get_mut(self.budget, slot)?
                .map(|status| &mut status.ownership)
                && !path.is_empty()
            {
                return moved.force(self.budget, path, span);
            }
            self.mark_moved(slot, span)?;
            return path.finish(self.budget);
        }
        if path.is_empty() {
            self.mark_moved(slot, span)?;
            path.finish(self.budget)
        } else {
            let status = self
                .state
                .get_mut(self.budget, slot)?
                .expect("known live slot");
            let Ownership::Live { moved } = &mut status.ownership else {
                return Err(self.budget.stop_error(CompilerError::Invalidated));
            };
            moved.insert(self.budget, path, span)
        }
    }

    pub(super) fn read_path(&mut self, slot: u32, path: &[u32], span: Span) -> Result<()> {
        let conflict = match self
            .state
            .get(self.budget, slot)?
            .map(|status| &status.ownership)
        {
            Some(Ownership::Moved { at }) => Some(("this linear value was already moved", *at)),
            Some(Ownership::Maybe { at }) => {
                Some(("this linear value may already have been moved", *at))
            }
            Some(Ownership::Live { moved }) => {
                moved.first_conflict(self.budget, path)?.map(part_moved)
            }
            _ => None,
        };
        if let Some((message, at)) = conflict {
            self.move_error(span, at, message)?;
        }
        Ok(())
    }

    pub(super) fn place(&self, mut expr: ExprId) -> Result<Option<(PlaceRoot, Path)>> {
        let mut path = Path::new(self.budget)?;
        loop {
            match self.expr_kind(expr)? {
                ExprKind::Name(_) => {
                    self.budget.lookup(4)?;
                    let root = match self.tables.name_resolutions.get(&expr) {
                        Some(NameRes::Local(slot)) => PlaceRoot::Local(*slot),
                        Some(NameRes::Capture(index)) => match self.entry_slot(*index)? {
                            Some((slot, _)) => PlaceRoot::Local(slot),
                            None => PlaceRoot::Capture,
                        },
                        _ => {
                            path.finish(self.budget)?;
                            return Ok(None);
                        }
                    };
                    path.reverse(self.budget)?;
                    return Ok(Some((root, path)));
                }
                ExprKind::Field {
                    base,
                    optional: false,
                    ..
                } => {
                    self.budget.lookup(4)?;
                    let Some(field) = self.tables.field_resolutions.get(&expr) else {
                        path.finish(self.budget)?;
                        return Ok(None);
                    };
                    path.push(self.budget, *field)?;
                    expr = *base;
                }
                _ => {
                    path.finish(self.budget)?;
                    return Ok(None);
                }
            }
        }
    }

    pub(super) fn linear_place(&mut self, expr: ExprId) -> Result<Option<(u32, Path)>> {
        if self.linear_ty(expr)?.is_none() {
            return Ok(None);
        }
        match self.place(expr)? {
            Some((PlaceRoot::Local(slot), path)) => Ok(Some((slot, path))),
            Some((PlaceRoot::Capture, path)) => {
                path.finish(self.budget)?;
                Ok(None)
            }
            None => Ok(None),
        }
    }

    pub(super) fn bind_pattern(&mut self, pat: wizir::ids::PatId) -> Result<()> {
        let nodes = collect::pattern_nodes(self.budget, self.ast, pat)?;
        let result = (|| {
            for pat in &nodes {
                self.budget.work(1)?;
                self.budget.lookup(4)?;
                self.budget.lookup(4)?;
                if let Some(ty) = self.linear_pat(*pat)
                    && let Some(PatRes::Binding(slot)) = self.tables.pattern_resolutions.get(pat)
                {
                    self.declare(*slot, self.ast.pat(*pat).span, ty)?;
                } else {
                    self.hold_binding(*pat)?;
                }
            }
            Ok(())
        })();
        retire::finish(self.budget, nodes, result)
    }

    fn hold_binding(&mut self, pat: wizir::ids::PatId) -> Result<()> {
        self.budget.lookup(4)?;
        if !matches!(self.ast.pat(pat).kind, ast::PatKind::Wildcard(_))
            && let Some(PatRes::Binding(slot)) = self.tables.pattern_resolutions.get(&pat)
            && let Some(ty) = self.tables.pat_tys.get(&pat)
            && self.world.cleanup_hold_in(self.budget, ty)? != CleanupHold::None
        {
            self.declare_held(*slot, self.ast.pat(pat).span, ty)?;
        }
        Ok(())
    }

    /// The scrutinee owns its value until an arm takes it, after the arm's guard if it has one.
    pub(super) fn bind_arm(&mut self, scrutinee: ExprId, pat: wizir::ids::PatId) -> Result<()> {
        self.consume_result(scrutinee)?;
        let nodes = collect::pattern_nodes(self.budget, self.ast, pat)?;
        let result = (|| {
            for pat in &nodes {
                self.budget.work(1)?;
                self.budget.lookup(4)?;
                self.budget.lookup(4)?;
                if let Some(ty) = self.linear_pat(*pat)
                    && let Some(PatRes::Binding(slot)) = self.tables.pattern_resolutions.get(pat)
                {
                    if matches!(
                        self.state
                            .get(self.budget, *slot)?
                            .map(|status| &status.ownership),
                        Some(Ownership::Read)
                    ) {
                        let status = Status::new(
                            self.budget,
                            self.ast.pat(*pat).span,
                            ty,
                            Ownership::live(self.budget)?,
                        )?;
                        self.state.remove(self.budget, *slot)?;
                        self.state.insert(self.budget, *slot, status)?;
                    } else {
                        self.declare(*slot, self.ast.pat(*pat).span, ty)?;
                    }
                } else {
                    self.hold_binding(*pat)?;
                }
            }
            Ok(())
        })();
        retire::finish(self.budget, nodes, result)?;
        self.discard_pattern(pat, Site::Pat(pat))
    }

    /// A guard reads the arm's bindings as views of the scrutinee it has not taken yet.
    pub(super) fn bind_guard_views(&mut self, pat: wizir::ids::PatId) -> Result<()> {
        let nodes = collect::pattern_nodes(self.budget, self.ast, pat)?;
        let result = (|| {
            for pat in &nodes {
                self.budget.work(1)?;
                self.budget.lookup(4)?;
                self.budget.lookup(4)?;
                if let Some(ty) = self.linear_pat(*pat)
                    && let Some(PatRes::Binding(slot)) = self.tables.pattern_resolutions.get(pat)
                    && !matches!(self.ast.pat(*pat).kind, ast::PatKind::Wildcard(_))
                {
                    let status = Status::new(
                        self.budget,
                        self.ast.pat(*pat).span,
                        ty,
                        Ownership::read(self.budget)?,
                    )?;
                    self.state.insert(self.budget, *slot, status)?;
                    push_scalar(
                        self.budget,
                        &mut self.block_slots,
                        &mut self.block_slot_capacity,
                        || *slot,
                    )?;
                }
            }
            Ok(())
        })();
        retire::finish(self.budget, nodes, result)
    }

    pub(super) fn rejoin(&mut self, entry: State<'budget>, flow: Flow) -> Result<()> {
        if flow.diverges() {
            return self.set_state(entry);
        }
        let empty = State::new(self.budget)?;
        let taken = std::mem::replace(&mut self.state, empty);
        let joined = merge(self.budget, entry, taken)?;
        self.set_state(joined)
    }

    pub(super) fn join(
        &mut self,
        then_state: State<'budget>,
        then_flow: Flow,
        else_flow: Flow,
    ) -> Result<Flow> {
        match (then_flow.diverges(), else_flow.diverges()) {
            (true, _) => then_state.finish(self.budget)?,
            (false, true) => self.set_state(then_state)?,
            (false, false) => {
                let empty = State::new(self.budget)?;
                let else_state = std::mem::replace(&mut self.state, empty);
                let joined = merge(self.budget, then_state, else_state)?;
                self.set_state(joined)?;
            }
        }
        Ok(then_flow.join(else_flow))
    }

    pub(super) fn record_assign_unwinds(&mut self, target: ExprId) -> Result<()> {
        let mut pending = owned_vec(self.budget)?;
        let mut capacity = 0;
        push_scalar(self.budget, &mut pending, &mut capacity, || target)?;
        while let Some(target) = pop_scalar(self.budget, &mut pending)? {
            self.record_unwind(Site::Expr(target))?;
            if let ExprKind::Tuple(targets) = self.expr_kind(target)? {
                for target in targets.iter().rev() {
                    self.budget.work(1)?;
                    push_scalar(self.budget, &mut pending, &mut capacity, || *target)?;
                }
            }
        }
        retire::finish(self.budget, pending, Ok(()))
    }

    pub(super) fn move_assignment_source(
        &mut self,
        source: Option<(ExprId, Path)>,
        span: Span,
    ) -> Result<()> {
        let Some((value, path)) = source else {
            return Ok(());
        };
        match self.linear_temp(value)? {
            Some(slot) => self.take_path(slot, path, span, false, false),
            None => path.finish(self.budget),
        }
    }

    pub(super) fn restore_path(&mut self, slot: u32, path: &[u32], target: ExprId) -> Result<()> {
        let span = self.expr_span(target)?;
        let Some(status) = self.state.get(self.budget, slot)? else {
            return Ok(());
        };
        match &status.ownership {
            Ownership::Moved { .. } if path.is_empty() => {
                let next = Ownership::live(self.budget)?;
                self.state
                    .get_mut(self.budget, slot)?
                    .expect("known moved slot")
                    .replace_ownership(self.budget, next)?;
                if self.open_loops == 0 {
                    return Ok(());
                }
                push_scalar(
                    self.budget,
                    &mut self.restores,
                    &mut self.restore_capacity,
                    || (slot, span),
                )
            }
            Ownership::Maybe { at } if path.is_empty() => self.move_error(
                span,
                *at,
                "this linear value may still be live on another path, so it cannot be overwritten",
            ),
            Ownership::Moved { at } | Ownership::Maybe { at } => self.move_error(
                span,
                *at,
                "the containing value is not available to assign through",
            ),
            Ownership::Held => Ok(()),
            Ownership::Borrowed | Ownership::Read => self.report(
                "resource-overwritten",
                span,
                "this would overwrite a linear value owned by the caller",
            ),
            Ownership::Live { moved } => {
                if let Some((at, message)) = moved.replacement_conflict(self.budget, path)? {
                    return self.move_error(span, at, message);
                }
                if self.linear_parts_moved(moved, status.ty, path)? {
                    if moved.has_strict_descendant(self.budget, path)? {
                        let residue = self.admit_drop(slot, status)?;
                        let mut drops = empty_drop_list(self.budget)?;
                        push_drop(self.budget, &mut drops, residue)?;
                        self.drops
                            .set(self.budget, (self.owner, Site::Expr(target)), drops)?;
                    }
                    let status = self
                        .state
                        .get_mut(self.budget, slot)?
                        .expect("known live slot");
                    let Ownership::Live { moved } = &mut status.ownership else {
                        return Err(self.budget.stop_error(CompilerError::Invalidated));
                    };
                    moved.remove_below(self.budget, path)?;
                    if self.open_loops == 0 {
                        return Ok(());
                    }
                    return push_scalar(
                        self.budget,
                        &mut self.restores,
                        &mut self.restore_capacity,
                        || (slot, span),
                    );
                }
                let removed = {
                    let status = self
                        .state
                        .get_mut(self.budget, slot)?
                        .expect("known live slot");
                    let Ownership::Live { moved } = &mut status.ownership else {
                        return Err(self.budget.stop_error(CompilerError::Invalidated));
                    };
                    moved.remove(self.budget, path)?
                };
                if removed {
                    Ok(())
                } else {
                    self.report_fixit(
                        "resource-overwritten",
                        span,
                        "this would overwrite a linear value that is still live",
                        "move that part out before assigning its replacement",
                    )
                }
            }
        }
    }

    fn mark_moved(&mut self, slot: u32, span: Span) -> Result<()> {
        let next = Ownership::moved(self.budget, span)?;
        self.state
            .get_mut(self.budget, slot)?
            .expect("known linear slot")
            .replace_ownership(self.budget, next)
    }

    fn move_conflict(&self, slot: u32, path: &[u32]) -> Result<Option<(&'static str, Span)>> {
        Ok(
            match self
                .state
                .get(self.budget, slot)?
                .map(|status| &status.ownership)
            {
                Some(Ownership::Moved { at }) => Some(("this linear value was already moved", *at)),
                Some(Ownership::Maybe { at }) => {
                    Some(("this linear value may already have been moved", *at))
                }
                Some(Ownership::Live { moved }) => {
                    moved.first_conflict(self.budget, path)?.map(part_moved)
                }
                Some(Ownership::Borrowed | Ownership::Read | Ownership::Held) | None => None,
            },
        )
    }

    /// Whether every linear part at or below `path` was moved, so a replacement discards nothing live (spec 12).
    fn linear_parts_moved(&self, moved: &MovedPaths, root: &Ty, path: &[u32]) -> Result<bool> {
        let mut pending: Vec<(Vec<u32>, Ty)> = owned_vec(self.budget)?;
        let mut capacity = 0;
        let result = (|| {
            let root = root.copy_in(self.budget)?;
            self.push_part(&mut pending, &mut capacity, &[], None, root)?;
            while let Some((part, ty)) = pending.pop() {
                self.budget.work(1)?;
                let shared = part.len().min(path.len());
                self.budget
                    .work(u64::try_from(shared).map_err(|_| self.budget.overflow_error())?)?;
                let live_leaf = part[..shared] == path[..shared]
                    && (part.len() < path.len()
                        || (!moved.covers(self.budget, &part)?
                            && self.world.is_linear_in(
                                self.budget,
                                self.module,
                                &ty,
                                self.bounds,
                            )?))
                    && self.queue_parts_unless_leaf(&mut pending, &mut capacity, &part, &ty)?;
                retire::finish(self.budget, (part, ty), Ok(()))?;
                if live_leaf {
                    return Ok(false);
                }
            }
            Ok(true)
        })();
        retire::finish(self.budget, pending, result)
    }

    fn push_part(
        &self,
        pending: &mut Vec<(Vec<u32>, Ty)>,
        capacity: &mut u64,
        parent: &[u32],
        index: Option<usize>,
        ty: Ty,
    ) -> Result<()> {
        let mut part = owned_vec(self.budget)?;
        let mut part_capacity = 0;
        reserve_vec(self.budget, &mut part, &mut part_capacity, parent.len() + 1)?;
        self.budget
            .work(u64::try_from(parent.len()).map_err(|_| self.budget.overflow_error())?)?;
        part.extend_from_slice(parent);
        if let Some(index) = index {
            part.push(u32::try_from(index).map_err(|_| self.budget.overflow_error())?);
        }
        reserve_vec(self.budget, pending, capacity, pending.len() + 1)?;
        pending.push((part, ty));
        Ok(())
    }

    fn queue_parts_unless_leaf(
        &self,
        pending: &mut Vec<(Vec<u32>, Ty)>,
        capacity: &mut u64,
        part: &[u32],
        ty: &Ty,
    ) -> Result<bool> {
        match ty {
            Ty::Struct(id, args) if !self.world.struct_info(*id).resource => {
                for (index, (_, field)) in self.world.struct_info(*id).fields.iter().enumerate() {
                    let field = field.instantiate_in(args, self.budget)?;
                    self.push_part(pending, capacity, part, Some(index), field)?;
                }
                Ok(false)
            }
            Ty::Tuple(elements) => {
                for (index, element) in elements.iter().enumerate() {
                    let element = element.copy_in(self.budget)?;
                    self.push_part(pending, capacity, part, Some(index), element)?;
                }
                Ok(false)
            }
            _ => Ok(true),
        }
    }
}

pub(super) fn merge<'left>(
    budget: &dyn Budget,
    mut left: State<'left>,
    mut right: State<'left>,
) -> Result<State<'left>> {
    let mut actions = owned_vec(budget)?;
    let mut action_capacity = 0;
    let right_slots = u64::try_from(right.len()).map_err(|_| budget.overflow_error())?;
    let mut commit_work = add(budget, 2, right_slots)?;
    for index in 0..right.len() {
        budget.work(1)?;
        let Some(right_status) = right.status_at(index) else {
            continue;
        };
        if let Some(left_status) = left.status_at(index) {
            let replacement = merge_replacement(budget, left_status, right_status)?;
            commit_work = add(budget, commit_work, 1)?;
            commit_work = add(
                budget,
                commit_work,
                right_status.retirement_work_in(budget)?,
            )?;
            if let Some(ownership) = replacement {
                commit_work = add(
                    budget,
                    commit_work,
                    left_status.ownership.retirement_work_in(budget)?,
                )?;
                push_merge_action(budget, &mut actions, &mut action_capacity, || {
                    MergeAction::Replace { index, ownership }
                })?;
            } else {
                push_merge_action(budget, &mut actions, &mut action_capacity, || {
                    MergeAction::KeepLeft { index }
                })?;
            }
        } else {
            commit_work = add(budget, commit_work, 1)?;
            push_merge_action(budget, &mut actions, &mut action_capacity, || {
                MergeAction::TakeRight { index }
            })?;
        }
    }
    if right.len() > left.len() {
        left.ensure(
            budget,
            u32::try_from(right.len() - 1).map_err(|_| budget.overflow_error())?,
        )?;
    }
    budget.work(commit_work)?;
    budget.poll()?;
    for action in actions {
        match action {
            MergeAction::TakeRight { index } => {
                let status = right.take_at(index).expect("prepared right merge slot");
                left.put_at(index, status);
            }
            MergeAction::KeepLeft { index } => {
                drop(right.take_at(index).expect("prepared merged-away slot"));
            }
            MergeAction::Replace { index, ownership } => {
                left.status_mut_at(index)
                    .expect("prepared left merge slot")
                    .replace_ownership_after_poll(ownership);
                drop(right.take_at(index).expect("prepared merged-away slot"));
            }
        }
    }
    drop(right);
    Ok(left)
}

fn merge_replacement(
    budget: &dyn Budget,
    left: &Status<'_>,
    right: &Status<'_>,
) -> Result<Option<Ownership>> {
    match (&left.ownership, &right.ownership) {
        (Ownership::Live { moved: left_paths }, Ownership::Live { moved: right_paths }) => {
            if left_paths.first_difference(budget, right_paths)?.is_none() {
                return Ok(None);
            }
            Ownership::partly_moved(budget, left_paths.join(budget, right_paths)?).map(Some)
        }
        (Ownership::Held, _)
        | (_, Ownership::Held)
        | (Ownership::Moved { .. }, Ownership::Moved { .. }) => Ok(None),
        (Ownership::Moved { at }, _)
        | (_, Ownership::Moved { at })
        | (Ownership::Live { .. }, Ownership::Maybe { at }) => {
            Ok(Some(Ownership::maybe(budget, *at)?))
        }
        (Ownership::Borrowed, _) => Ok(None),
        (_, Ownership::Borrowed) => Ok(Some(Ownership::borrowed(budget)?)),
        (Ownership::Read, _) => Ok(None),
        (_, Ownership::Read) => Ok(Some(Ownership::read(budget)?)),
        (Ownership::Maybe { .. }, _) => Ok(None),
    }
}

fn part_moved(prior: Move) -> (&'static str, Span) {
    let message = if prior.maybe {
        "this part of the value may already have been moved"
    } else {
        "this part of the value was already moved"
    };
    (message, prior.at)
}

fn push_merge_action(
    budget: &dyn Budget,
    actions: &mut Vec<MergeAction>,
    capacity: &mut u64,
    make: impl FnOnce() -> MergeAction,
) -> Result<()> {
    budget.work(1)?;
    budget.nodes(1)?;
    reserve_next(budget, actions, capacity)?;
    let action = admit(budget, 1, make)?;
    budget.poll()?;
    actions.push(action);
    Ok(())
}
