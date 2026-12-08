use crate::ast::{self, ExprKind, StmtKind};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::project::ModuleData;
use wizir::ids::{ExprId, Site};

use super::plan_walk::{Node, admits_plans, pop, push, user_module_id, walk_body};
use super::traits::{Trait, TraitSet};
use super::transaction::retire::{self, Retirement, Transferred, TransferredVec};
use super::types::Ty;
use super::world::World;
use super::{
    ArgSource, BodyInfo, CallTarget, CaptureSource, ModuleTables, NameRes, PatRes, StorageRoot,
};
use wizir::ids::ModuleId;

#[derive(Debug)]
pub(super) struct Plan {
    transfers: Vec<Transfer>,
}

impl Plan {
    pub(super) fn contains(&self, module: ModuleId, body: ExprId, read: ExprId, slot: u32) -> bool {
        self.transfers
            .binary_search_by_key(&(module.0, body.0, read.0), |entry| {
                (entry.module.0, entry.body.0, entry.read.0)
            })
            .is_ok_and(|index| self.transfers[index].slot == slot)
    }
}

impl Retirement for Plan {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.transfers])
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Transfer {
    module: ModuleId,
    body: ExprId,
    read: ExprId,
    replacement: ExprId,
    slot: u32,
}

#[derive(Clone, Copy)]
struct Membership {
    body: Option<ExprId>,
    invalid_body: bool,
}

#[derive(Clone, Copy, Default)]
struct Slot {
    declared: bool,
    blocked: bool,
}

#[derive(Clone, Copy)]
struct Candidate {
    target: ExprId,
    value: ExprId,
}

#[derive(Clone, Copy)]
struct BodyProof<'proof> {
    world: &'proof World,
    module: ModuleId,
    ast: &'proof ast::Module,
    tables: &'proof ModuleTables,
    body: ExprId,
    info: &'proof BodyInfo,
}

impl BodyProof<'_> {
    fn scan(
        self,
        budget: &dyn Budget,
        slots: &mut TransferredVec<Slot>,
        candidates: &mut TransferredVec<Candidate>,
    ) -> Result<bool, CompilerError> {
        let tables = self.tables;
        let mut complete = true;
        walk_body(budget, self.ast, self.body, |node| {
            let site = match node {
                Node::Expr(expr) => {
                    let Some(value) = self.ast.exprs.get(expr.0 as usize) else {
                        complete = false;
                        return Ok(false);
                    };
                    complete &= self.scan_expr(budget, slots, expr, value)?;
                    Site::Expr(expr)
                }
                Node::Stmt(site, statement) => {
                    complete &= self.scan_statement(budget, slots, candidates, statement)?;
                    site
                }
                Node::Pat(pat) => {
                    let Some(pattern) = self.ast.pats.get(pat.0 as usize) else {
                        complete = false;
                        return Ok(false);
                    };
                    if matches!(pattern.kind, ast::PatKind::Missing(_)) {
                        complete = false;
                    }
                    Site::Pat(pat)
                }
            };
            budget.lookup(12)?;
            budget.lookup(12)?;
            for drops in [
                tables.drops.get(&(self.body, site)),
                tables.unwind_drops.get(&(self.body, site)),
            ]
            .into_iter()
            .flatten()
            {
                block_drops(budget, slots, drops)?;
            }
            Ok(true)
        })?;
        Ok(complete)
    }

    fn scan_expr(
        self,
        budget: &dyn Budget,
        slots: &mut TransferredVec<Slot>,
        expr: ExprId,
        value: &ast::Expr,
    ) -> Result<bool, CompilerError> {
        let tables = self.tables;
        let mut complete = true;
        budget.lookup(4)?;
        if let Some(slot) = tables.linear_temps.get(&expr) {
            block_slot(budget, slots, *slot)?;
        }
        if let ExprKind::Closure { .. } = value.kind {
            budget.lookup(4)?;
            if let Some(closure) = tables.closures.get(&expr) {
                for capture in &closure.captures {
                    budget.work(1)?;
                    if let CaptureSource::Local(slot) = *capture {
                        block_slot(budget, slots, slot)?;
                    }
                }
            } else {
                complete = false;
            }
        }
        budget.lookup(4)?;
        if let Some(drops) = tables.pre_call_drops.get(&expr) {
            block_drops(budget, slots, drops)?;
        }
        budget.lookup(4)?;
        if let Some(call) = tables.call_resolutions.get(&expr) {
            for param in &call.inout_sources {
                budget.lookup(8)?;
                if let Some(drops) = tables.writeback_drops.get(&(expr, param.param)) {
                    block_drops(budget, slots, drops)?;
                }
            }
        }
        Ok(complete)
    }

    fn scan_statement(
        self,
        budget: &dyn Budget,
        slots: &mut TransferredVec<Slot>,
        candidates: &mut TransferredVec<Candidate>,
        statement: &ast::Stmt,
    ) -> Result<bool, CompilerError> {
        match statement.kind {
            StmtKind::Let {
                mutable: true,
                target,
                ..
            } => {
                budget.lookup(4)?;
                if matches!(self.ast.pats.get(target.0 as usize).map(|pat| &pat.kind), Some(ast::PatKind::Path { segments, args: None }) if segments.len() == 1)
                    && let Some(PatRes::Binding(slot)) =
                        self.tables.pattern_resolutions.get(&target)
                    && let Some(state) = slots.as_mut_slice().get_mut(*slot as usize)
                {
                    if state.declared {
                        state.blocked = true;
                    }
                    state.declared = true;
                }
            }
            StmtKind::Assign {
                target,
                op: None,
                value,
            } => {
                push(budget, candidates, Candidate { target, value })?;
            }
            StmtKind::RejectedFunction(_) => return Ok(false),
            _ => {}
        }
        Ok(true)
    }

    fn transfer(
        self,
        budget: &dyn Budget,
        slots: &[Slot],
        candidate: Candidate,
    ) -> Result<Option<Transfer>, CompilerError> {
        let Self {
            world,
            module,
            ast,
            tables,
            body,
            info,
        } = self;
        budget.lookup(4)?;
        let Some(StorageRoot { body: owner, slot }) =
            tables.storage_roots.get(&candidate.target).copied()
        else {
            return Ok(None);
        };
        budget.lookup(4)?;
        if owner != body
            || !matches!(
                ast.exprs
                    .get(candidate.target.0 as usize)
                    .map(|expr| &expr.kind),
                Some(ExprKind::Name(_))
            )
            || tables.name_resolutions.get(&candidate.target) != Some(&NameRes::Local(slot))
        {
            return Ok(None);
        }
        let Some(state) = slots.get(slot as usize) else {
            return Ok(None);
        };
        if !state.declared || state.blocked {
            return Ok(None);
        }
        let Some(ty) = info.slot_tys.get(slot as usize) else {
            return Ok(None);
        };
        let Some(read) = strict_read(budget, self, slot, candidate.value)? else {
            return Ok(None);
        };
        budget.lookup(4)?;
        budget.lookup(4)?;
        let (Some(target_ty), Some(read_ty)) = (
            tables.expr_tys.get(&candidate.target),
            tables.expr_tys.get(&read),
        ) else {
            return Ok(None);
        };
        let meter = super::types::materialize::Controlled(budget);
        if !ty.equal_with(target_ty, &meter)?
            || !ty.equal_with(read_ty, &meter)?
            || !is_data_type(budget, world, module, ty, &info.param_bounds)?
        {
            return Ok(None);
        }
        Ok(Some(Transfer {
            module,
            body,
            read,
            replacement: candidate.value,
            slot,
        }))
    }
}

retire::scalars!(Transfer, Membership, Slot, Candidate);

pub(super) fn plan(
    budget: &dyn Budget,
    world: &World,
    modules: &[ModuleData],
    fallback: Option<&ModuleData>,
    tables: &[ModuleTables],
) -> Result<Transferred<Plan>, CompilerError> {
    budget.work(1)?;
    budget.nodes(1)?;
    let mut transfers = TransferredVec::new(budget)?;
    let result = (|| {
        if !admits_plans(budget, modules, fallback, tables)? {
            return Ok(());
        }
        for (index, module) in modules.iter().chain(fallback).enumerate() {
            budget.work(1)?;
            let table = tables
                .get(index)
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            let id = user_module_id(budget, index)?;
            collect_module(
                budget,
                world,
                id,
                &module.lowered.module,
                table,
                &mut transfers,
            )?;
        }
        budget.sort(
            u64::try_from(transfers.as_slice().len()).map_err(|_| budget.overflow_error())?,
            0,
        )?;
        transfers.as_mut_slice().sort_unstable_by_key(|entry| {
            (
                entry.module.0,
                entry.body.0,
                entry.read.0,
                entry.replacement.0,
                entry.slot,
            )
        });
        budget.poll()
    })();
    if let Err(error) = result {
        return Err(transfers.finish().reject_in(budget, error));
    }
    retire::remap(budget, transfers.finish(), 1, |transfers| Plan {
        transfers,
    })
}

fn block_drops(
    budget: &dyn Budget,
    slots: &mut TransferredVec<Slot>,
    drops: &[super::linear::Drop],
) -> Result<(), CompilerError> {
    for drop in drops {
        block_slot(budget, slots, drop.slot)?;
    }
    Ok(())
}

fn block_slot(
    budget: &dyn Budget,
    slots: &mut TransferredVec<Slot>,
    slot: u32,
) -> Result<(), CompilerError> {
    budget.work(1)?;
    if let Some(slot) = slots.as_mut_slice().get_mut(slot as usize) {
        slot.blocked = true;
    }
    Ok(())
}

fn strict_read(
    budget: &dyn Budget,
    proof: BodyProof<'_>,
    slot: u32,
    root: ExprId,
) -> Result<Option<ExprId>, CompilerError> {
    let BodyProof {
        world,
        ast,
        tables,
        body,
        ..
    } = proof;
    let mut pending = TransferredVec::new(budget)?;
    let result = (|| {
        push(budget, &mut pending, root)?;
        let mut read = None;
        while let Some(expr) = pop(budget, &mut pending)? {
            budget.work(1)?;
            let Some(value) = ast.exprs.get(expr.0 as usize) else {
                return Ok(None);
            };
            match &value.kind {
                ExprKind::Name(_) => {
                    budget.lookup(4)?;
                    budget.lookup(4)?;
                    let rooted_here =
                        tables.storage_roots.get(&expr) == Some(&StorageRoot { body, slot });
                    let local = tables.name_resolutions.get(&expr) == Some(&NameRes::Local(slot));
                    if rooted_here != local || (rooted_here && read.replace(expr).is_some()) {
                        return Ok(None);
                    }
                }
                ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) => {}
                ExprKind::Str(parts) => {
                    if !only_text(budget, parts)? {
                        return Ok(None);
                    }
                }
                ExprKind::List(items) | ExprKind::Tuple(items) => {
                    for item in items.iter().rev() {
                        push(budget, &mut pending, *item)?;
                    }
                }
                ExprKind::MapLit(items) => {
                    for (key, value) in items.iter().rev() {
                        push(budget, &mut pending, *value)?;
                        push(budget, &mut pending, *key)?;
                    }
                }
                ExprKind::Unary { operand, .. } => push(budget, &mut pending, *operand)?,
                ExprKind::Binary { lhs, rhs, op }
                    if op.numeric().is_some() && !op.is_comparison() =>
                {
                    push(budget, &mut pending, *rhs)?;
                    push(budget, &mut pending, *lhs)?;
                }
                ExprKind::Call { callee, args, .. } => {
                    if !matches!(
                        ast.exprs.get(callee.0 as usize).map(|callee| &callee.kind),
                        Some(ExprKind::Name(_))
                    ) || !is_by_value_call(budget, world, tables, expr, args)?
                    {
                        return Ok(None);
                    }
                    for arg in args.iter().rev() {
                        push(budget, &mut pending, arg.value)?;
                    }
                    push(budget, &mut pending, *callee)?;
                }
                ExprKind::MethodCall {
                    base,
                    args,
                    optional: false,
                    ..
                } => {
                    if !is_by_value_call(budget, world, tables, expr, args)? {
                        return Ok(None);
                    }
                    for arg in args.iter().rev() {
                        push(budget, &mut pending, arg.value)?;
                    }
                    push(budget, &mut pending, *base)?;
                }
                _ => return Ok(None),
            }
        }
        Ok(read)
    })();
    pending.finish().finish_in(budget, result)
}

/// Identity-free: a resource is not `Copy`, and a handle, function or foreign opaque type is not `Transfer`.
fn is_data_type(
    budget: &dyn Budget,
    world: &World,
    module: ModuleId,
    ty: &Ty,
    bounds: &[TraitSet],
) -> Result<bool, CompilerError> {
    let mut pending = TransferredVec::new(budget)?;
    let result = (|| {
        push(budget, &mut pending, ty)?;
        while let Some(ty) = pop(budget, &mut pending)? {
            budget.work(1)?;
            match ty {
                Ty::Error | Ty::Var(_) | Ty::Never | Ty::Fn(..) | Ty::Task(_) | Ty::Chan(_) => {
                    return Ok(false);
                }
                Ty::Param(index) if (*index as usize) >= bounds.len() => return Ok(false),
                Ty::Struct(id, args)
                    if world
                        .structs
                        .get(id.0 as usize)
                        .is_none_or(|info| info.generics as usize != args.len()) =>
                {
                    return Ok(false);
                }
                Ty::Enum(id, args)
                    if world
                        .enums
                        .get(id.0 as usize)
                        .is_none_or(|info| info.generics as usize != args.len()) =>
                {
                    return Ok(false);
                }
                _ => {}
            }
            for child in ty.children().rev() {
                push(budget, &mut pending, child)?;
            }
        }
        let holds =
            |wanted| super::traits::holds_from_in(budget, world, module, ty, wanted, bounds);
        Ok(holds(Trait::Copy)? && holds(Trait::Transfer)?)
    })();
    pending.finish().finish_in(budget, result)
}

fn collect_module(
    budget: &dyn Budget,
    world: &World,
    module: ModuleId,
    ast: &ast::Module,
    tables: &ModuleTables,
    transfers: &mut TransferredVec<Transfer>,
) -> Result<(), CompilerError> {
    let mut expr_membership = TransferredVec::new(budget)?;
    let mut pat_membership = TransferredVec::new(budget)?;
    let result = (|| {
        for _ in &ast.exprs {
            push(
                budget,
                &mut expr_membership,
                Membership {
                    body: None,
                    invalid_body: false,
                },
            )?;
        }
        for _ in &ast.pats {
            push(
                budget,
                &mut pat_membership,
                Membership {
                    body: None,
                    invalid_body: false,
                },
            )?;
        }
        for index in 0..ast.exprs.len() {
            budget.lookup(4)?;
            let body = ExprId(u32::try_from(index).map_err(|_| budget.overflow_error())?);
            if tables.bodies.contains_key(&body) {
                walk_body(budget, ast, body, |node| {
                    let (entries, node_index) = match node {
                        Node::Expr(expr) => (&mut expr_membership, expr.0 as usize),
                        Node::Pat(pat) => (&mut pat_membership, pat.0 as usize),
                        Node::Stmt(..) => return Ok(true),
                    };
                    let Some(entry) = entries.as_mut_slice().get_mut(node_index) else {
                        expr_membership.as_mut_slice()[index].invalid_body = true;
                        return Ok(false);
                    };
                    if let Some(previous) = entry.body {
                        expr_membership.as_mut_slice()[index].invalid_body = true;
                        expr_membership.as_mut_slice()[previous.0 as usize].invalid_body = true;
                        return Ok(false);
                    }
                    entry.body = Some(body);
                    Ok(true)
                })?;
            }
        }
        for (index, entry) in expr_membership.as_slice().iter().enumerate() {
            budget.lookup(4)?;
            let body = ExprId(u32::try_from(index).map_err(|_| budget.overflow_error())?);
            if !entry.invalid_body
                && let Some(info) = tables.bodies.get(&body)
            {
                let proof = BodyProof {
                    world,
                    module,
                    ast,
                    tables,
                    body,
                    info,
                };
                collect_body(budget, proof, transfers)?;
            }
        }
        Ok(())
    })();
    let result = pat_membership.finish().finish_in(budget, result);
    expr_membership.finish().finish_in(budget, result)
}

fn only_text(budget: &dyn Budget, parts: &[ast::StrPart]) -> Result<bool, CompilerError> {
    for part in parts {
        budget.work(1)?;
        if !matches!(part, ast::StrPart::Text(_)) {
            return Ok(false);
        }
    }
    Ok(true)
}

// Every parameter by value: the callee owns its arguments and cannot reach the caller's slot.
fn is_by_value_call(
    budget: &dyn Budget,
    world: &World,
    tables: &ModuleTables,
    expr: ExprId,
    args: &[ast::Arg],
) -> Result<bool, CompilerError> {
    budget.lookup(4)?;
    let Some(call) = tables.call_resolutions.get(&expr) else {
        return Ok(false);
    };
    if !matches!(call.target, CallTarget::Fn(_) | CallTarget::Builtin(_))
        || !call.inout_sources.is_empty()
    {
        return Ok(false);
    }
    for arg in args {
        budget.work(1)?;
        if arg.by_ref || arg.base {
            return Ok(false);
        }
    }
    for (param, source) in call.args.iter().enumerate() {
        budget.work(1)?;
        if matches!(source, ArgSource::Default(_)) || world.param_is_read(&call.target, param) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn collect_body(
    budget: &dyn Budget,
    proof: BodyProof<'_>,
    transfers: &mut TransferredVec<Transfer>,
) -> Result<(), CompilerError> {
    let mut slots = TransferredVec::new(budget)?;
    let mut candidates = TransferredVec::new(budget)?;
    let result = (|| {
        for _ in 0..proof.info.slots {
            push(budget, &mut slots, Slot::default())?;
        }
        for &slot in &proof.info.cells {
            block_slot(budget, &mut slots, slot)?;
        }
        for &(_, slot) in &proof.info.entry_captures {
            block_slot(budget, &mut slots, slot)?;
        }
        if !proof.scan(budget, &mut slots, &mut candidates)? {
            return Ok(());
        }
        for candidate in candidates.as_slice() {
            if let Some(transfer) = proof.transfer(budget, slots.as_slice(), *candidate)? {
                push(budget, transfers, transfer)?;
            }
        }
        Ok(())
    })();
    let result = candidates.finish().finish_in(budget, result);
    slots.finish().finish_in(budget, result)
}
