use crate::ast::{self, ExprId, ExprKind, StmtKind};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

use super::traits::{Trait, TraitSet};
use super::transaction::retire::{self, FixedRetirement, Retirement, Transferred, TransferredVec};
use super::types::{ModuleId, Ty};
use super::{
    ArgSource, BodyInfo, CallTarget, CaptureSource, ModuleTables, NameRes, PatRes, StorageRoot,
    world::World,
};

macro_rules! fixed_retirement {
    ($($ty:ty),* $(,)?) => {$(
        impl FixedRetirement for $ty {
            const RETIREMENT_WORK: u64 = 1;
        }
        impl Retirement for $ty {
            fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
                retire::record(budget, [])
            }
        }
    )*};
}

type Result<T> = std::result::Result<T, CompilerError>;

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
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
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
pub(super) enum Node<'statement> {
    Expr(ExprId),
    Pat(ast::PatId),
    Stmt(&'statement ast::Stmt),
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
    ) -> Result<bool> {
        let tables = self.tables;
        let mut complete = true;
        walk_body(budget, self.ast, self.body, |node| {
            let span = match node {
                Node::Expr(expr) => {
                    let Some(value) = self.ast.exprs.get(expr.0 as usize) else {
                        return Ok(false);
                    };
                    complete &= self.scan_expr(budget, slots, expr, value)?;
                    value.span
                }
                Node::Stmt(statement) => {
                    complete &= self.scan_statement(budget, slots, candidates, statement)?;
                    statement.span
                }
                Node::Pat(pat) => {
                    let Some(pattern) = self.ast.pats.get(pat.0 as usize) else {
                        complete = false;
                        return Ok(false);
                    };
                    if matches!(pattern.kind, ast::PatKind::Missing(_)) {
                        complete = false;
                    }
                    pattern.span
                }
            };
            budget.lookup(8)?;
            budget.lookup(8)?;
            for drops in [tables.drops.get(&span), tables.unwind_drops.get(&span)]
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
    ) -> Result<bool> {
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
    ) -> Result<bool> {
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
    ) -> Result<Option<Transfer>> {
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
        if !ty.equal_for(target_ty, &meter)?
            || !ty.equal_for(read_ty, &meter)?
            || !data_type(budget, world, module, ty, &info.param_bounds)?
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

fixed_retirement!(Transfer, Node<'_>, Membership, Slot, Candidate);

pub(super) fn build(
    budget: &dyn Budget,
    world: &World,
    modules: &[crate::project::ModuleData],
    fallback: Option<&crate::project::ModuleData>,
    tables: &[ModuleTables],
) -> Result<Transferred<Plan>> {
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
            let id = index
                .checked_add(super::world::STD_MODULES)
                .and_then(|id| u32::try_from(id).ok())
                .ok_or_else(|| budget.overflow_error())?;
            collect_module(
                budget,
                world,
                ModuleId(id),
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

/// Whether the program checked without errors or marked names, so plans can read its tables.
pub(super) fn admits_plans(
    budget: &dyn Budget,
    modules: &[crate::project::ModuleData],
    fallback: Option<&crate::project::ModuleData>,
    tables: &[ModuleTables],
) -> Result<bool> {
    for module in modules.iter().chain(fallback) {
        let mut rejected = false;
        module.visit_frontend_diagnostics_with_budget(budget, |diagnostic| {
            budget.work(1)?;
            rejected |= diagnostic.severity == crate::diagnostics::Severity::Error;
            Ok(())
        })?;
        if rejected {
            return Ok(false);
        }
    }
    for table in tables {
        budget.work(1)?;
        if !table.marked_names.is_empty() {
            return Ok(false);
        }
        for diagnostic in &table.diagnostics {
            budget.work(1)?;
            if diagnostic.severity == crate::diagnostics::Severity::Error {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

pub(super) fn walk_body<'ast>(
    budget: &dyn Budget,
    ast: &'ast ast::Module,
    body: ExprId,
    visit: impl FnMut(Node<'ast>) -> Result<bool>,
) -> Result<()> {
    let root = match ast.exprs.get(body.0 as usize).map(|expr| &expr.kind) {
        Some(ExprKind::Closure { body, .. }) => *body,
        _ => body,
    };
    walk(budget, ast, Node::Expr(root), visit)
}

/// A walk of a node and, while `visit` says so, its contents, stopping at nested closures.
pub(super) fn walk<'ast>(
    budget: &dyn Budget,
    ast: &'ast ast::Module,
    root: Node<'ast>,
    mut visit: impl FnMut(Node<'ast>) -> Result<bool>,
) -> Result<()> {
    let mut pending = TransferredVec::new(budget)?;
    let result = (|| {
        push(budget, &mut pending, root)?;
        while let Some(node) = pop(budget, &mut pending)? {
            budget.work(1)?;
            if !visit(node)? {
                continue;
            }
            match node {
                Node::Stmt(statement) => push_statement_children(budget, &mut pending, statement)?,
                Node::Pat(pat) => push_pat_children(budget, ast, &mut pending, pat)?,
                Node::Expr(expr) => push_expr_children(budget, ast, &mut pending, expr)?,
            }
        }
        Ok(())
    })();
    pending.finish().finish_in(budget, result)
}

pub(super) fn pop<T: Retirement + Copy>(
    budget: &dyn Budget,
    values: &mut TransferredVec<T>,
) -> Result<Option<T>> {
    let next = values.pop_retired_scratch(budget)?;
    let value = *next.as_ref();
    next.finish_in(budget, Ok(value))
}

fn block_drops(
    budget: &dyn Budget,
    slots: &mut TransferredVec<Slot>,
    drops: &[super::linear::Drop],
) -> Result<()> {
    for drop in drops {
        block_slot(budget, slots, drop.slot)?;
    }
    Ok(())
}

fn block_slot(budget: &dyn Budget, slots: &mut TransferredVec<Slot>, slot: u32) -> Result<()> {
    budget.work(1)?;
    if let Some(slot) = slots.as_mut_slice().get_mut(slot as usize) {
        slot.blocked = true;
    }
    Ok(())
}

fn push<T: FixedRetirement + Retirement + Copy>(
    budget: &dyn Budget,
    values: &mut TransferredVec<T>,
    value: T,
) -> Result<()> {
    values.try_push_with(budget, || {
        retire::prepare_transfer_with(budget, T::RETIREMENT_WORK)?.create(|| value)
    })
}

fn strict_read(
    budget: &dyn Budget,
    proof: BodyProof<'_>,
    slot: u32,
    root: ExprId,
) -> Result<Option<ExprId>> {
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
                    if tables.storage_roots.get(&expr) == Some(&StorageRoot { body, slot }) {
                        if tables.name_resolutions.get(&expr) != Some(&NameRes::Local(slot))
                            || read.replace(expr).is_some()
                        {
                            return Ok(None);
                        }
                    } else if tables.name_resolutions.get(&expr) == Some(&NameRes::Local(slot)) {
                        return Ok(None);
                    }
                }
                ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) => {}
                ExprKind::Str(parts) => {
                    for part in parts {
                        budget.work(1)?;
                        if !matches!(part, ast::StrPart::Text(_)) {
                            return Ok(None);
                        }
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
                    ) || !by_value_call(budget, world, tables, expr, args)?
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
                    if !by_value_call(budget, world, tables, expr, args)? {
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

fn data_type(
    budget: &dyn Budget,
    world: &World,
    module: ModuleId,
    ty: &Ty,
    bounds: &[TraitSet],
) -> Result<bool> {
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
        super::traits::holds_from_in(budget, world, module, ty, Trait::Data, bounds)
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
) -> Result<()> {
    let mut membership = TransferredVec::new(budget)?;
    let mut patterns = TransferredVec::new(budget)?;
    let result = (|| {
        for _ in &ast.exprs {
            push(
                budget,
                &mut membership,
                Membership {
                    body: None,
                    invalid_body: false,
                },
            )?;
        }
        for _ in &ast.pats {
            push(
                budget,
                &mut patterns,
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
                        Node::Expr(expr) => (&mut membership, expr.0 as usize),
                        Node::Pat(pat) => (&mut patterns, pat.0 as usize),
                        Node::Stmt(_) => return Ok(true),
                    };
                    let Some(entry) = entries.as_mut_slice().get_mut(node_index) else {
                        membership.as_mut_slice()[index].invalid_body = true;
                        return Ok(false);
                    };
                    if let Some(previous) = entry.body {
                        membership.as_mut_slice()[index].invalid_body = true;
                        membership.as_mut_slice()[previous.0 as usize].invalid_body = true;
                        return Ok(false);
                    }
                    entry.body = Some(body);
                    Ok(true)
                })?;
            }
        }
        for (index, entry) in membership.as_slice().iter().enumerate() {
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
    let result = patterns.finish().finish_in(budget, result);
    membership.finish().finish_in(budget, result)
}

fn push_statement_children<'ast>(
    budget: &dyn Budget,
    pending: &mut TransferredVec<Node<'ast>>,
    statement: &'ast ast::Stmt,
) -> Result<()> {
    match &statement.kind {
        StmtKind::Expr(value) => push(budget, pending, Node::Expr(*value))?,
        StmtKind::Let { value, target, .. } => {
            push(budget, pending, Node::Expr(*value))?;
            push(budget, pending, Node::Pat(*target))?;
        }
        StmtKind::Assign { target, value, .. } => {
            push(budget, pending, Node::Expr(*value))?;
            push(budget, pending, Node::Expr(*target))?;
        }
        StmtKind::Assert { condition, message } => {
            if let Some(message) = message {
                push(budget, pending, Node::Expr(*message))?;
            }
            push(budget, pending, Node::Expr(*condition))?;
        }
        StmtKind::Loop(kind) => match kind {
            ast::LoopKind::Iter {
                iterable,
                pat,
                body,
                ..
            } => {
                push(budget, pending, Node::Expr(*body))?;
                push(budget, pending, Node::Pat(*pat))?;
                push(budget, pending, Node::Expr(*iterable))?;
            }
            ast::LoopKind::While { condition, body } => {
                push(budget, pending, Node::Expr(*body))?;
                push(budget, pending, Node::Expr(*condition))?;
            }
            ast::LoopKind::Infinite { body } => push(budget, pending, Node::Expr(*body))?,
        },
        StmtKind::RejectedFunction(function) => {
            push(budget, pending, Node::Expr(function.body))?;
            for parameter in function.params.iter().rev() {
                if let Some(default) = parameter.default {
                    push(budget, pending, Node::Expr(default))?;
                }
                push(budget, pending, Node::Pat(parameter.pattern))?;
            }
        }
    }
    Ok(())
}

fn push_pat_children<'ast>(
    budget: &dyn Budget,
    ast: &'ast ast::Module,
    pending: &mut TransferredVec<Node<'ast>>,
    pat: ast::PatId,
) -> Result<()> {
    let Some(pattern) = ast.pats.get(pat.0 as usize) else {
        return Ok(());
    };
    match &pattern.kind {
        ast::PatKind::Missing(children) => {
            for child in children.iter().rev() {
                push(budget, pending, Node::Expr(*child))?;
            }
        }
        ast::PatKind::Wildcard(children)
        | ast::PatKind::Tuple(children)
        | ast::PatKind::Or(children) => {
            for child in children.iter().rev() {
                push(budget, pending, Node::Pat(*child))?;
            }
        }
        ast::PatKind::Path {
            args: Some(args), ..
        } => {
            for argument in args.args.iter().rev() {
                push(budget, pending, Node::Pat(argument.pat))?;
            }
        }
        ast::PatKind::Path { args: None, .. }
        | ast::PatKind::LitInt(_)
        | ast::PatKind::LitBool(_)
        | ast::PatKind::LitStr(_)
        | ast::PatKind::Range { .. } => {}
    }
    Ok(())
}

fn push_expr_children<'ast>(
    budget: &dyn Budget,
    ast: &'ast ast::Module,
    pending: &mut TransferredVec<Node<'ast>>,
    expr: ExprId,
) -> Result<()> {
    let Some(expr) = ast.exprs.get(expr.0 as usize) else {
        return Ok(());
    };
    match &expr.kind {
        ExprKind::Missing(items)
        | ExprKind::List(items)
        | ExprKind::Tuple(items)
        | ExprKind::Chain {
            operands: items, ..
        } => {
            for item in items.iter().rev() {
                push(budget, pending, Node::Expr(*item))?;
            }
        }
        ExprKind::Hole
        | ExprKind::Break
        | ExprKind::Continue
        | ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Name(_)
        | ExprKind::Closure { .. } => {}
        ExprKind::Return(value) => {
            if let Some(value) = value {
                push(budget, pending, Node::Expr(*value))?;
            }
        }
        ExprKind::Str(parts) => {
            for part in parts.iter().rev() {
                budget.work(1)?;
                if let ast::StrPart::Hole { expr, .. } = part {
                    push(budget, pending, Node::Expr(*expr))?;
                }
            }
        }
        ExprKind::Field { base, .. }
        | ExprKind::Unary { operand: base, .. }
        | ExprKind::Try(base)
        | ExprKind::Spawn(base)
        | ExprKind::Scope { body: base, .. } => push(budget, pending, Node::Expr(*base))?,
        ExprKind::MethodCall { base, args, .. }
        | ExprKind::Call {
            callee: base, args, ..
        } => {
            for arg in args.iter().rev() {
                push(budget, pending, Node::Expr(arg.value))?;
            }
            push(budget, pending, Node::Expr(*base))?;
        }
        ExprKind::Index { base, index }
        | ExprKind::Range {
            start: base,
            end: index,
            ..
        }
        | ExprKind::Binary {
            lhs: base,
            rhs: index,
            ..
        } => {
            push(budget, pending, Node::Expr(*index))?;
            push(budget, pending, Node::Expr(*base))?;
        }
        ExprKind::If {
            condition,
            then_branch,
            else_branch,
        } => {
            if let Some(other) = else_branch {
                push(budget, pending, Node::Expr(*other))?;
            }
            push(budget, pending, Node::Expr(*then_branch))?;
            push(budget, pending, Node::Expr(*condition))?;
        }
        ExprKind::Match {
            scrutinee, arms, ..
        } => push_match_children(budget, pending, *scrutinee, arms)?,
        ExprKind::Block(block) => {
            if let Some(tail) = block.tail {
                push(budget, pending, Node::Expr(tail))?;
            }
            for statement in block.statements.iter().rev() {
                push(budget, pending, Node::Stmt(statement))?;
            }
        }
        ExprKind::MapLit(items) => {
            for (key, value) in items.iter().rev() {
                push(budget, pending, Node::Expr(*value))?;
                push(budget, pending, Node::Expr(*key))?;
            }
        }
    }
    Ok(())
}

// Every parameter by value: the callee owns its arguments and cannot reach the caller's slot.
fn by_value_call(
    budget: &dyn Budget,
    world: &World,
    tables: &ModuleTables,
    expr: ExprId,
    args: &[ast::Arg],
) -> Result<bool> {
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
) -> Result<()> {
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

fn push_match_children(
    budget: &dyn Budget,
    pending: &mut TransferredVec<Node<'_>>,
    scrutinee: ExprId,
    arms: &[ast::MatchArm],
) -> Result<()> {
    for arm in arms.iter().rev() {
        push(budget, pending, Node::Expr(arm.body))?;
        if let Some(guard) = arm.guard {
            push(budget, pending, Node::Expr(guard))?;
        }
        push(budget, pending, Node::Pat(arm.pat))?;
    }
    push(budget, pending, Node::Expr(scrutinee))
}

#[cfg(test)]
mod tests;
