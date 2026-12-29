//! A capability crosses into another task only as `delegate(...)` ([ADR-0184], [ADR-0211]).

use crate::ast::{self, ExprKind, StmtKind};
use crate::check::traits::{self, Trait, TraitSet};
use crate::check::transaction::retire;
use crate::check::types::{Row, Ty};
use crate::check::world::{Reach, World};
use crate::check::{CallTarget, CaptureSource, ModuleTables, NameRes, PatRes};
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::u64_len;
use wizir::builtin::{Builtin, CapOp};
use wizir::ids::{ExprId, FnId, ModuleId};

use super::storage::Result;
use super::{Walk, owned_vec, pop_scalar, push_scalar};

/// The clause of `[S-SPAWN]` that refuses a capture.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::check) enum Refusal {
    Capability,
    Bound,
    Function,
}

retire::scalars!(Refusal);

/// Whether a function type's row is written empty: a type written without `uses` outside a top-level parameter.
pub(in crate::check) fn written_empty(row: &Row) -> bool {
    matches!(row, Row::Uses(row) if row.effects().is_empty())
}

/// What judges a closure's own captures by the crossing clauses, where it is spawned and where it takes a function type with no `uses`.
#[derive(Clone, Copy)]
pub(in crate::check) struct Crossing<'budget> {
    pub(in crate::check) budget: &'budget dyn Budget,
    pub(in crate::check) world: &'budget World,
    pub(in crate::check) ast: &'budget ast::Module,
    pub(in crate::check) tables: &'budget ModuleTables,
    /// The walked function's own type parameter bounds.
    pub(in crate::check) bounds: &'budget [TraitSet],
    pub(in crate::check) module: ModuleId,
    pub(in crate::check) function: Option<FnId>,
}

impl Walk<'_> {
    pub(super) fn refuse_bare_capabilities(
        &mut self,
        thunk: ExprId,
        supervised: bool,
    ) -> Result<()> {
        let refusals = self.crossing().refusals(thunk, supervised, false)?;
        for &(name, refusal) in &refusals {
            self.budget.work(1)?;
            let span = self.expr_span(name)?;
            match refusal {
                Refusal::Bound => self.report_fixit(
                    "missing-bound",
                    span,
                    "a value of a type parameter crosses into a spawned task only when the parameter has a `Transfer` bound: it may be a capability",
                    "write `: Transfer` on the type parameter",
                )?,
                Refusal::Capability => self.report_fixit(
                    "capability-crossing",
                    span,
                    "a capability crosses into a spawned task only inside `Delegated`",
                    "write `delegate(...)` around it where the task takes it",
                )?,
                Refusal::Function => self.report_fixit(
                    "capability-crossing",
                    span,
                    "a function value that may hold a capability cannot cross into a spawned task",
                    "pass the capability through `delegate(...)` and let the task build its own closure",
                )?,
            }
        }
        retire::finish(self.budget, refusals, Ok(()))
    }
}

impl Crossing<'_> {
    /// Each occurrence in `closure` of one of its own captures that a crossing clause refuses; for a stored closure, at most one.
    pub(in crate::check) fn refusals(
        &self,
        closure: ExprId,
        supervised: bool,
        stored: bool,
    ) -> Result<Vec<(ExprId, Refusal)>> {
        let mut refused: Vec<(ExprId, Refusal)> = owned_vec(self.budget)?;
        self.budget.lookup(4)?;
        let (Some(info), ExprKind::Closure { body, .. }) = (
            self.tables.closures.get(&closure),
            &self.ast.expr(closure).kind,
        ) else {
            return Ok(refused);
        };
        if info.captures.is_empty() {
            return Ok(refused);
        }
        let mut refused_capacity = 0;
        let mut pending: Vec<(ExprId, ExprId)> = owned_vec(self.budget)?;
        let mut capacity = 0;
        let mut parents: Vec<(ExprId, ExprId)> = owned_vec(self.budget)?;
        let mut parent_capacity = 0;
        let mut delegated: Vec<ExprId> = owned_vec(self.budget)?;
        let mut delegated_capacity = 0;
        push_scalar(self.budget, &mut pending, &mut capacity, || {
            (*body, closure)
        })?;
        while let Some((expr, within)) = pop_scalar(self.budget, &mut pending)? {
            self.budget.work(1)?;
            let mut inner = within;
            match &self.ast.expr(expr).kind {
                ExprKind::Call { args, .. } if self.delegates(expr)? => {
                    for arg in args {
                        push_scalar(self.budget, &mut delegated, &mut delegated_capacity, || {
                            arg.value
                        })?;
                    }
                }
                ExprKind::MethodCall { base, .. } if self.delegates(expr)? => {
                    push_scalar(self.budget, &mut delegated, &mut delegated_capacity, || {
                        *base
                    })?;
                }
                ExprKind::Closure { .. } => {
                    push_scalar(self.budget, &mut parents, &mut parent_capacity, || {
                        (expr, within)
                    })?;
                    inner = expr;
                }
                ExprKind::Name(_) => {
                    if let Some(index) = self.own_capture(expr, within, closure, &parents)?
                        && let Some(refusal) =
                            self.refusal(expr, closure, index, within == closure, supervised)?
                    {
                        push_scalar(self.budget, &mut refused, &mut refused_capacity, || {
                            (expr, refusal)
                        })?;
                        if stored {
                            break;
                        }
                    }
                }
                _ => {}
            }
            for child in self.ast.expression_children_in(self.budget, expr)? {
                push_scalar(self.budget, &mut pending, &mut capacity, || (child, inner))?;
            }
        }
        let checks = refused
            .len()
            .saturating_mul(delegated.len().saturating_add(1));
        self.budget
            .work(u64::try_from(checks).map_err(|_| self.budget.overflow_error())?)?;
        // A stored closure's body runs later in whichever task calls it, so a `delegate` it writes exempts nothing.
        if !stored {
            refused.retain(|(name, refusal)| {
                *refusal == Refusal::Function || !delegated.contains(name)
            });
        }
        retire::finish(self.budget, pending, Ok(()))?;
        retire::finish(self.budget, parents, Ok(()))?;
        retire::finish(self.budget, delegated, Ok(()))?;
        Ok(refused)
    }

    /// The index among `root`'s captures that `name`, read inside `within`, reaches by following each capture outward.
    fn own_capture(
        &self,
        name: ExprId,
        within: ExprId,
        root: ExprId,
        parents: &[(ExprId, ExprId)],
    ) -> Result<Option<u32>> {
        self.budget.lookup(4)?;
        let Some(NameRes::Capture(mut index)) = self.tables.name_resolutions.get(&name).copied()
        else {
            return Ok(None);
        };
        let mut at = within;
        while at != root {
            self.budget.lookup(4)?;
            let Some(info) = self.tables.closures.get(&at) else {
                return Ok(None);
            };
            match info.captures.get(index as usize) {
                Some(CaptureSource::Capture(outer)) => index = *outer,
                Some(CaptureSource::Local(_)) | None => return Ok(None),
            }
            let mut parent = None;
            for &(closure, enclosing) in parents {
                self.budget.work(1)?;
                if closure == at {
                    parent = Some(enclosing);
                    break;
                }
            }
            let Some(parent) = parent else {
                return Ok(None);
            };
            at = parent;
        }
        Ok(Some(index))
    }

    fn refusal(
        &self,
        name: ExprId,
        root: ExprId,
        index: u32,
        direct: bool,
        supervised: bool,
    ) -> Result<Option<Refusal>> {
        self.budget.lookup(4)?;
        let Some(ty) = self.tables.expr_tys.get(&name) else {
            return Ok(None);
        };
        if self.reaches(ty, Reach::Capability)? {
            return Ok(Some(if matches!(ty, Ty::Param(_)) {
                Refusal::Bound
            } else {
                Refusal::Capability
            }));
        }
        if self.proven_parameter(name)? {
            return Ok(None);
        }
        // A supervised body runs inside its owner's extent, so a function value it holds never leaves it.
        if supervised
            || !self.reaches(ty, Reach::Function)?
            || (direct && matches!(ty, Ty::Fn(..)) && self.free_closure(name, root, index)?)
        {
            return Ok(None);
        }
        Ok(Some(Refusal::Function))
    }

    fn proven_parameter(&self, name: ExprId) -> Result<bool> {
        self.budget.lookup(4)?;
        let (Some(function), Some(root)) = (self.function, self.tables.storage_roots.get(&name))
        else {
            return Ok(false);
        };
        let info = self.world.fn_info(function);
        Ok(root.body == info.body
            && info
                .params
                .get(root.slot as usize)
                .is_some_and(|param| param.transfer))
    }

    pub(super) fn transferable(&self, value: ExprId) -> Result<Option<ExprId>> {
        let mut pending = owned_vec(self.budget)?;
        let mut pending_capacity = 0;
        let mut seen = owned_vec(self.budget)?;
        let mut seen_capacity = 0;
        push_scalar(self.budget, &mut pending, &mut pending_capacity, || value)?;
        let result = (|| {
            while let Some(value) = pop_scalar(self.budget, &mut pending)? {
                self.budget.work(1)?;
                self.budget.work(u64_len(self.budget, seen.len())?)?;
                if seen.contains(&value) {
                    continue;
                }
                push_scalar(self.budget, &mut seen, &mut seen_capacity, || value)?;
                self.budget.lookup(4)?;
                match &self.ast.expr(value).kind {
                    ExprKind::Closure { body, .. } => {
                        if let Some(unsafe_value) =
                            self.unsafe_capture(value, *body, &mut pending, &mut pending_capacity)?
                        {
                            return Ok(Some(unsafe_value));
                        }
                    }
                    ExprKind::Name(_) | ExprKind::Field { .. } => {
                        if matches!(
                            self.tables.name_resolutions.get(&value),
                            Some(NameRes::Fn(_) | NameRes::Builtin(_))
                        ) || self.proven_parameter(value)?
                        {
                            continue;
                        }
                        let Some(binding) = self.tables.storage_roots.get(&value) else {
                            return Ok(Some(value));
                        };
                        let Some(initializer) =
                            self.immutable_binding(binding.body, binding.slot)?
                        else {
                            return Ok(Some(value));
                        };
                        push_scalar(self.budget, &mut pending, &mut pending_capacity, || {
                            initializer
                        })?;
                    }
                    _ => return Ok(Some(value)),
                }
            }
            Ok(None)
        })();
        let result = retire::finish(self.budget, pending, result);
        retire::finish(self.budget, seen, result)
    }

    fn unsafe_capture(
        &self,
        closure: ExprId,
        body: ExprId,
        values: &mut Vec<ExprId>,
        values_capacity: &mut u64,
    ) -> Result<Option<ExprId>> {
        self.budget.lookup(4)?;
        let Some(info) = self.tables.closures.get(&closure) else {
            return Ok(Some(closure));
        };
        let mut pending = owned_vec(self.budget)?;
        let mut capacity = 0;
        let mut parents = owned_vec(self.budget)?;
        let mut parent_capacity = 0;
        push_scalar(self.budget, &mut pending, &mut capacity, || (body, closure))?;
        let result = (|| {
            while let Some((expr, within)) = pop_scalar(self.budget, &mut pending)? {
                self.budget.work(1)?;
                let mut inner = within;
                match &self.ast.expr(expr).kind {
                    ExprKind::Closure { .. } => {
                        push_scalar(self.budget, &mut parents, &mut parent_capacity, || {
                            (expr, within)
                        })?;
                        inner = expr;
                    }
                    ExprKind::Name(_)
                        if let Some(index) =
                            self.own_capture(expr, within, closure, &parents)? =>
                    {
                        if info.capture_cells.contains(&index) {
                            return Ok(Some(expr));
                        }
                        if self.proven_parameter(expr)? {
                            continue;
                        }
                        let Some(ty) = self.tables.expr_tys.get(&expr) else {
                            return Ok(Some(expr));
                        };
                        if matches!(ty, Ty::Fn(..)) {
                            push_scalar(self.budget, values, values_capacity, || expr)?;
                            continue;
                        }
                        let copy = traits::holds_from_in(
                            self.budget,
                            self.world,
                            self.module,
                            ty,
                            Trait::Copy,
                            self.bounds,
                        )?;
                        let transfer = traits::holds_from_in(
                            self.budget,
                            self.world,
                            self.module,
                            ty,
                            Trait::Transfer,
                            self.bounds,
                        )?;
                        if !copy || !transfer {
                            return Ok(Some(expr));
                        }
                    }
                    _ => {}
                }
                for child in self.ast.expression_children_in(self.budget, expr)? {
                    push_scalar(self.budget, &mut pending, &mut capacity, || (child, inner))?;
                }
            }
            Ok(None)
        })();
        let result = retire::finish(self.budget, pending, result);
        retire::finish(self.budget, parents, result)
    }

    /// Whether capture `index` of `root` is a local of its enclosing body bound once to a closure that captures nothing a clause names.
    fn free_closure(&self, name: ExprId, root: ExprId, index: u32) -> Result<bool> {
        self.budget.lookup(8)?;
        let (Some(info), Some(binding)) = (
            self.tables.closures.get(&root),
            self.tables.storage_roots.get(&name),
        ) else {
            return Ok(false);
        };
        if !matches!(info.captures.get(index as usize), Some(CaptureSource::Local(slot)) if *slot == binding.slot)
        {
            return Ok(false);
        }
        let Some(value) = self.immutable_binding(binding.body, binding.slot)? else {
            return Ok(false);
        };
        if !matches!(self.ast.expr(value).kind, ExprKind::Closure { .. }) {
            return Ok(false);
        }
        self.holds_nothing(value)
    }

    /// The value an immutable `let` of the body `owner` binds to `slot`; the body's own closures bind their own slots.
    fn immutable_binding(&self, owner: ExprId, slot: u32) -> Result<Option<ExprId>> {
        let start = match &self.ast.expr(owner).kind {
            ExprKind::Closure { body, .. } => *body,
            _ => owner,
        };
        let mut pending: Vec<ExprId> = owned_vec(self.budget)?;
        let mut capacity = 0;
        push_scalar(self.budget, &mut pending, &mut capacity, || start)?;
        let mut found = None;
        while let Some(expr) = pop_scalar(self.budget, &mut pending)? {
            self.budget.work(1)?;
            match &self.ast.expr(expr).kind {
                ExprKind::Closure { .. } => continue,
                ExprKind::Block(block) => {
                    for statement in &block.statements {
                        self.budget.lookup(4)?;
                        if let StmtKind::Let {
                            mutable: false,
                            target,
                            value,
                            ..
                        } = &statement.kind
                            && self.tables.pattern_resolutions.get(target)
                                == Some(&PatRes::Binding(slot))
                        {
                            found = Some(*value);
                        }
                    }
                }
                _ => {}
            }
            if found.is_some() {
                break;
            }
            for child in self.ast.expression_children_in(self.budget, expr)? {
                push_scalar(self.budget, &mut pending, &mut capacity, || child)?;
            }
        }
        retire::finish(self.budget, pending, Ok(()))?;
        Ok(found)
    }

    /// Whether none of `closure`'s own captures is read at a type a crossing clause names.
    fn holds_nothing(&self, closure: ExprId) -> Result<bool> {
        let ExprKind::Closure { body, .. } = &self.ast.expr(closure).kind else {
            return Ok(false);
        };
        let mut pending: Vec<(ExprId, ExprId)> = owned_vec(self.budget)?;
        let mut capacity = 0;
        let mut parents: Vec<(ExprId, ExprId)> = owned_vec(self.budget)?;
        let mut parent_capacity = 0;
        push_scalar(self.budget, &mut pending, &mut capacity, || {
            (*body, closure)
        })?;
        let mut holds = false;
        while let Some((expr, within)) = pop_scalar(self.budget, &mut pending)? {
            self.budget.work(1)?;
            let mut inner = within;
            match &self.ast.expr(expr).kind {
                ExprKind::Closure { .. } => {
                    push_scalar(self.budget, &mut parents, &mut parent_capacity, || {
                        (expr, within)
                    })?;
                    inner = expr;
                }
                ExprKind::Name(_)
                    if self.own_capture(expr, within, closure, &parents)?.is_some() =>
                {
                    self.budget.lookup(4)?;
                    if let Some(ty) = self.tables.expr_tys.get(&expr)
                        && (self.reaches(ty, Reach::Capability)?
                            || self.reaches(ty, Reach::Function)?)
                    {
                        holds = true;
                        break;
                    }
                }
                _ => {}
            }
            for child in self.ast.expression_children_in(self.budget, expr)? {
                push_scalar(self.budget, &mut pending, &mut capacity, || (child, inner))?;
            }
        }
        retire::finish(self.budget, pending, Ok(()))?;
        retire::finish(self.budget, parents, Ok(()))?;
        Ok(!holds)
    }

    fn delegates(&self, call: ExprId) -> Result<bool> {
        self.budget.lookup(4)?;
        let Some(resolution) = self.tables.call_resolutions.get(&call) else {
            return Ok(false);
        };
        Ok(match resolution.target {
            CallTarget::Builtin(id) => {
                matches!(
                    self.world.builtin(id).written.kind,
                    Builtin::Cap(CapOp::Delegate)
                )
            }
            _ => false,
        })
    }
}
