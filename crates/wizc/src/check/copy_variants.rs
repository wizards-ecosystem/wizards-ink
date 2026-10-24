//! A generic function's ownership plan again, as if every type parameter had
//! `Copy`: what monomorphizing a Copy instantiation would plan. A direct call
//! whose type arguments are all `Copy` runs it; every other path runs the
//! general plan, which holds for every instantiation.

use crate::ast::{self, ExprId, ExprKind, PatId, StmtKind};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;
use crate::span::Span;

use super::linear::{self, AnalysisResult, Drop};
use super::replacement::{Node, walk, walk_body};
use super::traits::{Trait, TraitSet};
use super::transaction::retire::{self, FixedRetirement, Retirement, Transferred, TransferredVec};
use super::types::{FnId, ModuleId};
use super::world::{FnInfo, STD_MODULES, World};
use super::{ArgSource, CallTarget, ModuleReferences, ModuleTables};

#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, CompilerError>;

const VARIANT_SHELL_RETIREMENT_WORK: u64 = 3;

pub(super) struct Plan {
    variants: Vec<Variant>,
    calls: Vec<Call>,
}

struct Variant {
    function: FnId,
    module: ModuleId,
    bounds: Vec<TraitSet>,
    /// Sorted `linear_exprs` keys this plan treats as `Copy`.
    exprs: Vec<ExprId>,
    pats: Vec<PatId>,
    output: AnalysisResult,
}

/// A direct call that enters its callee's Copy plan, from a general frame or
/// from the caller's own Copy plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Call {
    module: ModuleId,
    call: ExprId,
    from_variant: bool,
}

impl FixedRetirement for Call {
    const RETIREMENT_WORK: u64 = 1;
}

impl Retirement for Call {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        retire::record(budget, [])
    }
}

impl Retirement for Variant {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        retire::record(
            budget,
            [
                &self.function as &dyn Retirement,
                &self.module,
                &self.bounds,
                &self.exprs,
                &self.pats,
                &self.output,
            ],
        )
    }
}

impl Retirement for Plan {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        retire::record(budget, [&self.variants as &dyn Retirement, &self.calls])
    }
}

impl std::fmt::Debug for Plan {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Plan")
            .field(
                "variants",
                &self
                    .variants
                    .iter()
                    .map(|variant| variant.function)
                    .collect::<Vec<_>>(),
            )
            .field("calls", &self.calls)
            .finish()
    }
}

impl Plan {
    fn variant(&self, function: FnId) -> Option<&Variant> {
        self.variants
            .binary_search_by_key(&function, |variant| variant.function)
            .ok()
            .map(|index| &self.variants[index])
    }

    pub(super) fn bounds(&self, function: FnId) -> Option<&[TraitSet]> {
        self.variant(function)
            .map(|variant| variant.bounds.as_slice())
    }

    pub(super) fn copy_call(&self, module: ModuleId, call: ExprId, from_variant: bool) -> bool {
        self.calls
            .binary_search_by_key(&(module.0, call.0, from_variant), |entry| {
                (entry.module.0, entry.call.0, entry.from_variant)
            })
            .is_ok()
    }

    pub(super) fn ownership<'a>(
        &'a self,
        module: ModuleId,
        tables: &'a ModuleTables,
        function: FnId,
    ) -> Ownership<'a> {
        let variant = self
            .variant(function)
            .filter(|variant| variant.module == module)
            .expect("a Copy frame runs a published variant of its own module");
        Ownership {
            tables,
            variant: Some(variant),
        }
    }
}

/// The ownership plan one frame runs: the checker's general tables, or a
/// function's Copy plan over them.
#[derive(Clone, Copy)]
pub(crate) struct Ownership<'a> {
    tables: &'a ModuleTables,
    variant: Option<&'a Variant>,
}

impl<'a> Ownership<'a> {
    pub(super) fn general(tables: &'a ModuleTables) -> Self {
        Self {
            tables,
            variant: None,
        }
    }

    pub(crate) fn linear_expr(self, expr: ExprId) -> bool {
        self.tables.linear_exprs.contains_key(&expr)
            && self.variant.is_none_or(|variant| {
                variant
                    .exprs
                    .binary_search_by_key(&expr.0, |entry| entry.0)
                    .is_err()
            })
    }

    pub(crate) fn linear_pat(self, pat: PatId) -> bool {
        self.tables.linear_pats.contains_key(&pat)
            && self.variant.is_none_or(|variant| {
                variant
                    .pats
                    .binary_search_by_key(&pat.0, |entry| entry.0)
                    .is_err()
            })
    }

    pub(crate) fn linear_temp(self, expr: ExprId) -> Option<u32> {
        match self.variant {
            Some(_) if !self.linear_expr(expr) => None,
            _ => self.tables.linear_temps.get(&expr).copied(),
        }
    }

    pub(crate) fn drops(self, at: Span) -> Option<&'a [Drop]> {
        match self.variant {
            Some(variant) => variant.output.drop_plan(at),
            None => self.tables.drops.get(&at).map(Vec::as_slice),
        }
    }

    pub(crate) fn unwind_drops(self, at: Span) -> Option<&'a [Drop]> {
        match self.variant {
            Some(variant) => variant.output.unwind_plan(at),
            None => self.tables.unwind_drops.get(&at).map(Vec::as_slice),
        }
    }

    pub(crate) fn pre_call_drops(self, call: ExprId) -> Option<&'a [Drop]> {
        match self.variant {
            Some(variant) => variant.output.pre_call_plan(call),
            None => self.tables.pre_call_drops.get(&call).map(Vec::as_slice),
        }
    }

    pub(crate) fn writeback_drops(self, call: ExprId, ordinal: u32) -> Option<&'a [Drop]> {
        match self.variant {
            Some(variant) => variant.output.writeback_plan(call, ordinal),
            None => self
                .tables
                .writeback_drops
                .get(&(call, ordinal))
                .map(Vec::as_slice),
        }
    }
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

pub(super) fn build(
    budget: &dyn Budget,
    world: &World,
    modules: &[crate::project::ModuleData],
    fallback: Option<&crate::project::ModuleData>,
    tables: &[ModuleTables],
) -> Result<Transferred<Plan>> {
    budget.work(1)?;
    budget.nodes(1)?;
    let mut variants = TransferredVec::new(budget)?;
    let mut calls = match TransferredVec::new(budget) {
        Ok(calls) => calls,
        Err(error) => return Err(variants.finish().reject_in(budget, error)),
    };
    let result = (|| {
        if !super::replacement::admits_plans(budget, modules, fallback, tables)? {
            return Ok(());
        }
        let mut references = ModuleReferences::new(budget)?;
        let collected = (|| {
            for module in modules.iter().chain(fallback) {
                references.push(budget, &module.name, &module.lowered.module)?;
            }
            if references.as_slice().len() != tables.len() {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
            collect_variants(budget, world, references.as_slice(), tables, &mut variants)?;
            collect_calls(
                budget,
                world,
                references.as_slice(),
                tables,
                variants.as_slice(),
                &mut calls,
            )
        })();
        references.finish(budget, collected)?;
        budget.sort(
            u64::try_from(calls.as_slice().len()).map_err(|_| budget.overflow_error())?,
            0,
        )?;
        calls
            .as_mut_slice()
            .sort_unstable_by_key(|entry| (entry.module.0, entry.call.0, entry.from_variant));
        budget.poll()
    })();
    if let Err(error) = result {
        let error = calls.finish().reject_in(budget, error);
        return Err(variants.finish().reject_in(budget, error));
    }
    let (variants, calls) = (variants.finish(), calls.finish());
    let producer = match retire::prepare_transfer_with::<Plan>(budget, 1) {
        Ok(producer) => producer,
        Err(error) => {
            let error = calls.reject_in(budget, error);
            return Err(variants.reject_in(budget, error));
        }
    };
    producer.create(|| Plan {
        variants: variants.into_inner(),
        calls: calls.into_inner(),
    })
}

fn table_index(budget: &dyn Budget, module: ModuleId, tables: usize) -> Result<Option<usize>> {
    budget.work(1)?;
    Ok((module.0 as usize)
        .checked_sub(STD_MODULES)
        .filter(|index| *index < tables))
}

fn collect_variants(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &[ModuleTables],
    variants: &mut TransferredVec<Variant>,
) -> Result<()> {
    for (id, info) in world.fns.iter().enumerate() {
        budget.work(1)?;
        let Some(index) = table_index(budget, info.module, tables.len())? else {
            continue;
        };
        let mut unbounded = false;
        for bound in &info.bounds {
            budget.work(1)?;
            unbounded |= !bound.contains(&Trait::Copy);
        }
        if !unbounded {
            continue;
        }
        let function = FnId(u32::try_from(id).map_err(|_| budget.overflow_error())?);
        if let Some(variant) = variant(budget, world, modules, tables, index, function, info)? {
            variants.push(budget, variant)?;
        }
    }
    Ok(())
}

fn assumed_bounds(budget: &dyn Budget, bounds: &[TraitSet]) -> Result<Transferred<Vec<TraitSet>>> {
    let mut assumed = TransferredVec::new(budget)?;
    let result = (|| {
        for bound in bounds {
            assumed.try_push_with(budget, || {
                retire::prepare_transfer_with(budget, 0)?.try_create(|| {
                    let mut bound = bound.copy_in(budget)?;
                    bound.insert_in(budget, Trait::Copy)?;
                    Ok(bound)
                })
            })?;
        }
        Ok(())
    })();
    match result {
        Ok(()) => Ok(assumed.finish()),
        Err(error) => Err(assumed.finish().reject_in(budget, error)),
    }
}

fn variant(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &[ModuleTables],
    index: usize,
    function: FnId,
    info: &FnInfo,
) -> Result<Option<Transferred<Variant>>> {
    let bounds = assumed_bounds(budget, &info.bounds)?;
    let mut exprs = match TransferredVec::new(budget) {
        Ok(exprs) => exprs,
        Err(error) => return Err(bounds.reject_in(budget, error)),
    };
    let mut pats = match TransferredVec::new(budget) {
        Ok(pats) => pats,
        Err(error) => {
            let error = exprs.finish().reject_in(budget, error);
            return Err(bounds.reject_in(budget, error));
        }
    };
    let specialized = (|| {
        let complete = copied_entries(
            budget,
            world,
            modules[index].1,
            &tables[index],
            info,
            bounds.as_ref(),
            &mut exprs,
            &mut pats,
        )?;
        if !complete || (exprs.as_slice().is_empty() && pats.as_slice().is_empty()) {
            return Ok(None);
        }
        for entries in [exprs.as_slice().len(), pats.as_slice().len()] {
            budget.sort(
                u64::try_from(entries).map_err(|_| budget.overflow_error())?,
                4,
            )?;
        }
        budget.poll()?;
        exprs.as_mut_slice().sort_unstable_by_key(|expr| expr.0);
        pats.as_mut_slice().sort_unstable_by_key(|pat| pat.0);
        let output = linear::analyze_assuming_copy(
            budget,
            world,
            modules,
            tables,
            function,
            bounds.as_ref(),
        )?;
        if output.is_clean() {
            Ok(Some(output))
        } else {
            retire::finish(budget, output, Ok(()))?;
            Ok(None)
        }
    })();
    let (exprs, pats) = (exprs.finish(), pats.finish());
    let output = match specialized {
        Ok(Some(output)) => output,
        Ok(None) => {
            let result = pats.finish_in(budget, Ok(()));
            let result = exprs.finish_in(budget, result);
            bounds.finish_in(budget, result)?;
            return Ok(None);
        }
        Err(error) => {
            let error = pats.reject_in(budget, error);
            let error = exprs.reject_in(budget, error);
            return Err(bounds.reject_in(budget, error));
        }
    };
    let producer =
        match retire::prepare_transfer_with::<Variant>(budget, VARIANT_SHELL_RETIREMENT_WORK) {
            Ok(producer) => producer,
            Err(error) => {
                let error = retire::reject_owner(budget, output, error);
                let error = pats.reject_in(budget, error);
                let error = exprs.reject_in(budget, error);
                return Err(bounds.reject_in(budget, error));
            }
        };
    producer
        .create(|| Variant {
            function,
            module: info.module,
            bounds: bounds.into_inner(),
            exprs: exprs.into_inner(),
            pats: pats.into_inner(),
            output,
        })
        .map(Some)
}

/// Records the linear entries of a function's body and parameters that the
/// Copy bounds make non-linear, and whether every node is one this plan can
/// specialize: a closure, a task or a rejected node keeps the general plan.
#[allow(
    clippy::too_many_arguments,
    reason = "one definition's walk reads its checked tables and fills both entry lists"
)]
fn copied_entries(
    budget: &dyn Budget,
    world: &World,
    ast: &ast::Module,
    tables: &ModuleTables,
    info: &FnInfo,
    bounds: &[TraitSet],
    exprs: &mut TransferredVec<ExprId>,
    pats: &mut TransferredVec<PatId>,
) -> Result<bool> {
    let mut complete = true;
    let mut visit = |node: Node<'_>| {
        match node {
            Node::Expr(expr) => {
                let Some(value) = ast.exprs.get(expr.0 as usize) else {
                    complete = false;
                    return Ok(false);
                };
                if matches!(
                    value.kind,
                    ExprKind::Closure { .. }
                        | ExprKind::Spawn(_)
                        | ExprKind::Scope { .. }
                        | ExprKind::Missing(_)
                ) {
                    complete = false;
                    return Ok(false);
                }
                budget.lookup(4)?;
                if let Some(ty) = tables.linear_exprs.get(&expr)
                    && !world.is_linear_in(budget, info.module, ty, bounds)?
                {
                    push(budget, exprs, expr)?;
                }
            }
            Node::Pat(pat) => {
                let Some(pattern) = ast.pats.get(pat.0 as usize) else {
                    complete = false;
                    return Ok(false);
                };
                if matches!(pattern.kind, ast::PatKind::Missing(_)) {
                    complete = false;
                    return Ok(false);
                }
                budget.lookup(4)?;
                if let Some(ty) = tables.linear_pats.get(&pat)
                    && !world.is_linear_in(budget, info.module, ty, bounds)?
                {
                    push(budget, pats, pat)?;
                }
            }
            Node::Stmt(stmt) => {
                if let StmtKind::RejectedFunction(_) = stmt.kind {
                    complete = false;
                    return Ok(false);
                }
            }
        }
        Ok(true)
    };
    walk_body(budget, ast, info.body, &mut visit)?;
    for param in &info.params {
        budget.work(1)?;
        walk(budget, ast, Node::Pat(param.pattern), &mut visit)?;
    }
    Ok(complete)
}

/// The direct calls that enter their callee's Copy plan. A call that fills a parameter
/// from its default keeps the general plan: the default runs in a general frame of its own.
fn collect_calls(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &[ModuleTables],
    variants: &[Variant],
    calls: &mut TransferredVec<Call>,
) -> Result<()> {
    if variants.is_empty() {
        return Ok(());
    }
    let mut owners = TransferredVec::new(budget)?;
    let result = (|| {
        for (index, variant) in variants.iter().enumerate() {
            budget.work(1)?;
            let function = world
                .fns
                .get(variant.function.0 as usize)
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            push(
                budget,
                &mut owners,
                Owner {
                    module: variant.module,
                    body: function.body,
                    variant: u32::try_from(index).map_err(|_| budget.overflow_error())?,
                },
            )?;
        }
        budget.sort(
            u64::try_from(owners.as_slice().len()).map_err(|_| budget.overflow_error())?,
            8,
        )?;
        budget.poll()?;
        owners
            .as_mut_slice()
            .sort_unstable_by_key(|owner| (owner.module.0, owner.body.0));
        collect_module_calls(
            budget,
            world,
            modules,
            tables,
            variants,
            owners.as_slice(),
            calls,
        )
    })();
    owners.finish().finish_in(budget, result)
}

/// A Copy plan's body, by module and body expression.
#[derive(Clone, Copy)]
struct Owner {
    module: ModuleId,
    body: ExprId,
    variant: u32,
}

impl FixedRetirement for Owner {
    const RETIREMENT_WORK: u64 = 1;
}

impl Retirement for Owner {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        retire::record(budget, [])
    }
}

fn collect_module_calls(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &[ModuleTables],
    variants: &[Variant],
    owners: &[Owner],
    calls: &mut TransferredVec<Call>,
) -> Result<()> {
    for (index, table) in tables.iter().enumerate() {
        budget.work(1)?;
        let module = ModuleId(
            index
                .checked_add(STD_MODULES)
                .and_then(|id| u32::try_from(id).ok())
                .ok_or_else(|| budget.overflow_error())?,
        );
        let ast = modules[index].1;
        for expr in 0..ast.exprs.len() {
            budget.lookup(4)?;
            let body = ExprId(u32::try_from(expr).map_err(|_| budget.overflow_error())?);
            let Some(info) = table.bodies.get(&body) else {
                continue;
            };
            budget.lookup(8)?;
            let own = owners
                .binary_search_by_key(&(module.0, body.0), |owner| (owner.module.0, owner.body.0))
                .ok()
                .map(|found| variants[owners[found].variant as usize].bounds.as_slice());
            walk_body(budget, ast, body, |node| {
                let Node::Expr(expr) = node else {
                    return Ok(true);
                };
                if !matches!(
                    ast.exprs.get(expr.0 as usize).map(|value| &value.kind),
                    Some(ExprKind::Call { .. } | ExprKind::MethodCall { .. })
                ) {
                    return Ok(true);
                }
                budget.lookup(4)?;
                let Some(res) = table.call_res.get(&expr) else {
                    return Ok(true);
                };
                let CallTarget::Fn(callee) = res.target else {
                    return Ok(true);
                };
                for source in &res.args {
                    budget.work(1)?;
                    if matches!(source, ArgSource::Default(_)) {
                        return Ok(true);
                    }
                }
                budget.work(1)?;
                if variants
                    .binary_search_by_key(&callee, |variant| variant.function)
                    .is_err()
                {
                    return Ok(true);
                }
                budget.lookup(4)?;
                let (Some(args), Some(callee)) = (
                    table.call_type_args.get(&expr),
                    world.fns.get(callee.0 as usize),
                ) else {
                    return Ok(true);
                };
                if args.len() != callee.bounds.len() {
                    return Ok(true);
                }
                for (bounds, from_variant) in [(Some(&info.param_bounds[..]), false), (own, true)] {
                    let Some(bounds) = bounds else {
                        continue;
                    };
                    let mut copied = true;
                    for arg in args {
                        budget.work(1)?;
                        if world.is_linear_in(budget, module, arg, bounds)? {
                            copied = false;
                            break;
                        }
                    }
                    if copied {
                        push(
                            budget,
                            calls,
                            Call {
                                module,
                                call: expr,
                                from_variant,
                            },
                        )?;
                    }
                }
                Ok(true)
            })?;
        }
    }
    Ok(())
}
