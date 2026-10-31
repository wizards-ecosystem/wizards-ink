//! A generic function's ownership plan again, as if every type parameter had
//! `Copy`: what monomorphizing a Copy instantiation would plan. A direct call or
//! `try` conversion whose type arguments are all `Copy` runs it, and so do the
//! parameter defaults it evaluates and the closures and tasks its frames create.
//! Every other path runs the general plan, which holds for every instantiation.

use std::fmt;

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
use super::{CallTarget, ModuleReferences, ModuleTables};

#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, CompilerError>;

const VARIANT_SHELL_RETIREMENT_WORK: u64 = 3;

pub(super) struct Plan {
    variants: Vec<Variant>,
    owners: Vec<Owner>,
    calls: Vec<Call>,
    declined: Vec<Declined>,
}

struct Variant {
    function: FnId,
    module: ModuleId,
    bounds: Vec<TraitSet>,
    /// Sorted `linear_exprs` keys this plan treats as `Copy`.
    exprs: Vec<ExprId>,
    pats: Vec<PatId>,
    /// The function body, its parameter defaults and its closures, sorted.
    bodies: Vec<ExprId>,
    output: AnalysisResult,
}

/// A direct call that enters its callee's Copy plan, from a general frame or
/// from the caller's own Copy plan.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Call {
    module: ModuleId,
    call: ExprId,
    from_variant: bool,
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
                &self.bodies,
                &self.output,
            ],
        )
    }
}

impl Retirement for Plan {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        retire::record(
            budget,
            [
                &self.variants as &dyn Retirement,
                &self.owners,
                &self.calls,
                &self.declined,
            ],
        )
    }
}

impl fmt::Debug for Plan {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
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
            .field("declined", &self.declined)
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

    /// The function whose Copy plan covers this body: its own, a default's or a closure's.
    pub(super) fn owner(&self, module: ModuleId, body: ExprId) -> Option<FnId> {
        owner(&self.owners, module, body)
            .map(|owner| self.variants[owner.variant as usize].function)
    }

    pub(super) fn declined(&self) -> impl Iterator<Item = (ModuleId, ExprId, Decline)> + '_ {
        self.declined
            .iter()
            .map(|declined| (declined.module, declined.at, declined.reason))
    }

    pub(super) fn copy_call(&self, module: ModuleId, call: ExprId, from_variant: bool) -> bool {
        self.calls
            .binary_search_by_key(&(module.0, call.0, from_variant), |entry| {
                (entry.module.0, entry.call.0, entry.from_variant)
            })
            .is_ok()
    }

    pub(super) fn ownership<'plan>(
        &'plan self,
        module: ModuleId,
        tables: &'plan ModuleTables,
        function: FnId,
    ) -> Ownership<'plan> {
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
pub(crate) struct Ownership<'tables> {
    tables: &'tables ModuleTables,
    variant: Option<&'tables Variant>,
}

impl<'tables> Ownership<'tables> {
    pub(super) fn general(tables: &'tables ModuleTables) -> Self {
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

    pub(crate) fn drops(self, at: Span) -> Option<&'tables [Drop]> {
        match self.variant {
            Some(variant) => variant.output.drop_plan(at),
            None => self.tables.drops.get(&at).map(Vec::as_slice),
        }
    }

    pub(crate) fn unwind_drops(self, at: Span) -> Option<&'tables [Drop]> {
        match self.variant {
            Some(variant) => variant.output.unwind_plan(at),
            None => self.tables.unwind_drops.get(&at).map(Vec::as_slice),
        }
    }

    pub(crate) fn pre_call_drops(self, call: ExprId) -> Option<&'tables [Drop]> {
        match self.variant {
            Some(variant) => variant.output.pre_call_plan(call),
            None => self.tables.pre_call_drops.get(&call).map(Vec::as_slice),
        }
    }

    pub(crate) fn writeback_drops(self, call: ExprId, ordinal: u32) -> Option<&'tables [Drop]> {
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
    let mut parts = Parts::new(budget)?;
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
            let Parts {
                variants,
                owners,
                calls,
                declined,
            } = &mut parts;
            collect_variants(
                budget,
                world,
                references.as_slice(),
                tables,
                variants,
                declined,
            )?;
            sort_declined(budget, declined)?;
            collect_owners(budget, variants.as_slice(), owners)?;
            collect_calls(
                budget,
                world,
                references.as_slice(),
                tables,
                variants.as_slice(),
                owners.as_slice(),
                calls,
                declined,
            )
        })();
        references.finish(budget, collected)?;
        budget.sort(
            u64::try_from(parts.calls.as_slice().len()).map_err(|_| budget.overflow_error())?,
            0,
        )?;
        budget.poll()?;
        parts
            .calls
            .as_mut_slice()
            .sort_unstable_by_key(|entry| (entry.module.0, entry.call.0, entry.from_variant));
        sort_declined(budget, &mut parts.declined)
    })();
    if let Err(error) = result {
        return Err(parts.reject(budget, error));
    }
    let producer = match retire::prepare_transfer_with::<Plan>(budget, 1) {
        Ok(producer) => producer,
        Err(error) => return Err(parts.reject(budget, error)),
    };
    let Parts {
        variants,
        owners,
        calls,
        declined,
    } = parts;
    producer.create(|| Plan {
        variants: variants.finish().into_inner(),
        owners: owners.finish().into_inner(),
        calls: calls.finish().into_inner(),
        declined: declined.finish().into_inner(),
    })
}

/// The lists a plan is built in, retired together when construction stops.
struct Parts {
    variants: TransferredVec<Variant>,
    owners: TransferredVec<Owner>,
    calls: TransferredVec<Call>,
    declined: TransferredVec<Declined>,
}

impl Parts {
    fn new(budget: &dyn Budget) -> Result<Self> {
        let variants = TransferredVec::new(budget)?;
        let owners = match TransferredVec::new(budget) {
            Ok(owners) => owners,
            Err(error) => return Err(variants.finish().reject_in(budget, error)),
        };
        let calls = match TransferredVec::new(budget) {
            Ok(calls) => calls,
            Err(error) => {
                let error = owners.finish().reject_in(budget, error);
                return Err(variants.finish().reject_in(budget, error));
            }
        };
        let declined = match TransferredVec::new(budget) {
            Ok(declined) => declined,
            Err(error) => {
                let error = calls.finish().reject_in(budget, error);
                let error = owners.finish().reject_in(budget, error);
                return Err(variants.finish().reject_in(budget, error));
            }
        };
        Ok(Self {
            variants,
            owners,
            calls,
            declined,
        })
    }

    fn reject(self, budget: &dyn Budget, error: CompilerError) -> CompilerError {
        let error = self.declined.finish().reject_in(budget, error);
        let error = self.calls.finish().reject_in(budget, error);
        let error = self.owners.finish().reject_in(budget, error);
        self.variants.finish().reject_in(budget, error)
    }
}

fn sort_declined(budget: &dyn Budget, declined: &mut TransferredVec<Declined>) -> Result<()> {
    budget.sort(
        u64::try_from(declined.as_slice().len()).map_err(|_| budget.overflow_error())?,
        0,
    )?;
    budget.poll()?;
    declined
        .as_mut_slice()
        .sort_unstable_by_key(|entry| (entry.module.0, entry.at.0));
    Ok(())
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
    declined: &mut TransferredVec<Declined>,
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
        match variant(budget, world, modules, tables, index, function, info)? {
            Ok(variant) => variants.push(budget, variant)?,
            Err(Some(reason)) => push(
                budget,
                declined,
                Declined {
                    module: info.module,
                    at: info.body,
                    reason,
                },
            )?,
            Err(None) => {}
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

/// A function's Copy plan, or why it has none: declined, or not needed because no
/// entry of the function is linear only through a type parameter.
type Planned = std::result::Result<Transferred<Variant>, Option<Decline>>;

/// The scratch one function's Copy plan is built in.
struct Entries {
    exprs: TransferredVec<ExprId>,
    pats: TransferredVec<PatId>,
    bodies: TransferredVec<ExprId>,
}

impl Entries {
    fn new(budget: &dyn Budget) -> Result<Self> {
        let exprs = TransferredVec::new(budget)?;
        let pats = match TransferredVec::new(budget) {
            Ok(pats) => pats,
            Err(error) => return Err(exprs.finish().reject_in(budget, error)),
        };
        let bodies = match TransferredVec::new(budget) {
            Ok(bodies) => bodies,
            Err(error) => {
                let error = pats.finish().reject_in(budget, error);
                return Err(exprs.finish().reject_in(budget, error));
            }
        };
        Ok(Self {
            exprs,
            pats,
            bodies,
        })
    }

    fn sort(&mut self, budget: &dyn Budget) -> Result<()> {
        for entries in [
            self.exprs.as_slice().len(),
            self.pats.as_slice().len(),
            self.bodies.as_slice().len(),
        ] {
            budget.sort(
                u64::try_from(entries).map_err(|_| budget.overflow_error())?,
                4,
            )?;
        }
        budget.poll()?;
        self.exprs
            .as_mut_slice()
            .sort_unstable_by_key(|expr| expr.0);
        self.pats.as_mut_slice().sort_unstable_by_key(|pat| pat.0);
        self.bodies
            .as_mut_slice()
            .sort_unstable_by_key(|body| body.0);
        Ok(())
    }

    fn reject(self, budget: &dyn Budget, error: CompilerError) -> CompilerError {
        let error = self.bodies.finish().reject_in(budget, error);
        let error = self.pats.finish().reject_in(budget, error);
        self.exprs.finish().reject_in(budget, error)
    }

    fn retire(self, budget: &dyn Budget) -> Result<()> {
        let result = self.bodies.finish().finish_in(budget, Ok(()));
        let result = self.pats.finish().finish_in(budget, result);
        self.exprs.finish().finish_in(budget, result)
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
) -> Result<Planned> {
    let bounds = assumed_bounds(budget, &info.bounds)?;
    let mut entries = match Entries::new(budget) {
        Ok(entries) => entries,
        Err(error) => return Err(bounds.reject_in(budget, error)),
    };
    let specialized = (|| {
        if let Some(reason) = copied_entries(
            budget,
            world,
            modules[index].1,
            &tables[index],
            info,
            bounds.as_ref(),
            &mut entries,
        )? {
            return Ok(Err(reason));
        }
        if entries.exprs.as_slice().is_empty() && entries.pats.as_slice().is_empty() {
            return Ok(Ok(None));
        }
        entries.sort(budget)?;
        let output = linear::analyze_assuming_copy(
            budget,
            world,
            modules,
            tables,
            function,
            bounds.as_ref(),
        )?;
        if output.is_clean() {
            Ok(Ok(Some(output)))
        } else {
            retire::finish(budget, output, Ok(()))?;
            Ok(Err(Decline::Unplanned))
        }
    })();
    let output = match specialized {
        Ok(Ok(Some(output))) => output,
        Ok(declined) => {
            let result = entries.retire(budget);
            bounds.finish_in(budget, result)?;
            return Ok(match declined {
                Err(reason) => Err(Some(reason)),
                Ok(_) => Err(None),
            });
        }
        Err(error) => {
            let error = entries.reject(budget, error);
            return Err(bounds.reject_in(budget, error));
        }
    };
    let producer =
        match retire::prepare_transfer_with::<Variant>(budget, VARIANT_SHELL_RETIREMENT_WORK) {
            Ok(producer) => producer,
            Err(error) => {
                let error = retire::reject_owner(budget, output, error);
                let error = entries.reject(budget, error);
                return Err(bounds.reject_in(budget, error));
            }
        };
    let Entries {
        exprs,
        pats,
        bodies,
    } = entries;
    producer
        .create(|| Variant {
            function,
            module: info.module,
            bounds: bounds.into_inner(),
            exprs: exprs.finish().into_inner(),
            pats: pats.finish().into_inner(),
            bodies: bodies.finish().into_inner(),
            output,
        })
        .map(Ok)
}

/// Records the bodies a function's Copy plan covers (its own, its parameter
/// defaults' and every closure's they create), the linear entries the Copy
/// bounds make non-linear there, and why the plan is declined if a node is one
/// the checker rejected.
fn copied_entries(
    budget: &dyn Budget,
    world: &World,
    ast: &ast::Module,
    tables: &ModuleTables,
    info: &FnInfo,
    bounds: &[TraitSet],
    entries: &mut Entries,
) -> Result<Option<Decline>> {
    let mut visitor = Visitor {
        budget,
        world,
        ast,
        tables,
        module: info.module,
        bounds,
        entries,
        closures: TransferredVec::new(budget)?,
        rejected: false,
    };
    let result = (|| {
        push(budget, &mut visitor.entries.bodies, info.body)?;
        walk_body(budget, ast, info.body, |node| visitor.visit(node))?;
        for param in &info.params {
            budget.work(1)?;
            walk(budget, ast, Node::Pat(param.pattern), |node| {
                visitor.visit(node)
            })?;
            if let Some(default) = param.default {
                push(budget, &mut visitor.entries.bodies, default)?;
                walk(budget, ast, Node::Expr(default), |node| visitor.visit(node))?;
            }
        }
        while let Some(closure) = super::replacement::pop(budget, &mut visitor.closures)? {
            push(budget, &mut visitor.entries.bodies, closure)?;
            walk_body(budget, ast, closure, |node| visitor.visit(node))?;
            if let Some(ExprKind::Closure { params, .. }) =
                ast.exprs.get(closure.0 as usize).map(|expr| &expr.kind)
            {
                for param in params {
                    budget.work(1)?;
                    walk(budget, ast, Node::Pat(param.pattern), |node| {
                        visitor.visit(node)
                    })?;
                }
            }
        }
        Ok(())
    })();
    let rejected = visitor.rejected;
    visitor.closures.finish().finish_in(budget, result)?;
    Ok(rejected.then_some(Decline::Unchecked))
}

struct Visitor<'budget> {
    budget: &'budget dyn Budget,
    world: &'budget World,
    ast: &'budget ast::Module,
    tables: &'budget ModuleTables,
    module: ModuleId,
    bounds: &'budget [TraitSet],
    entries: &'budget mut Entries,
    closures: TransferredVec<ExprId>,
    rejected: bool,
}

impl Visitor<'_> {
    fn visit(&mut self, node: Node<'_>) -> Result<bool> {
        let budget = self.budget;
        match node {
            Node::Expr(expr) => {
                let Some(value) = self.ast.exprs.get(expr.0 as usize) else {
                    self.rejected = true;
                    return Ok(false);
                };
                match value.kind {
                    ExprKind::Missing(_) => {
                        self.rejected = true;
                        return Ok(false);
                    }
                    ExprKind::Closure { .. } => push(budget, &mut self.closures, expr)?,
                    _ => {}
                }
                budget.lookup(4)?;
                if let Some(ty) = self.tables.linear_exprs.get(&expr)
                    && !self
                        .world
                        .is_linear_in(budget, self.module, ty, self.bounds)?
                {
                    push(budget, &mut self.entries.exprs, expr)?;
                }
            }
            Node::Pat(pat) => {
                let Some(pattern) = self.ast.pats.get(pat.0 as usize) else {
                    self.rejected = true;
                    return Ok(false);
                };
                if matches!(pattern.kind, ast::PatKind::Missing(_)) {
                    self.rejected = true;
                    return Ok(false);
                }
                budget.lookup(4)?;
                if let Some(ty) = self.tables.linear_pats.get(&pat)
                    && !self
                        .world
                        .is_linear_in(budget, self.module, ty, self.bounds)?
                {
                    push(budget, &mut self.entries.pats, pat)?;
                }
            }
            Node::Stmt(stmt) => {
                if let StmtKind::RejectedFunction(_) = stmt.kind {
                    self.rejected = true;
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
}

/// The direct calls and `try` conversions that enter their callee's Copy plan,
/// the ones with `Copy` type arguments whose callee declined it, and the
/// requirement calls, which run whichever implementation their dictionary
/// names and so never do.
#[expect(
    clippy::too_many_arguments,
    reason = "one pass over every body reads the plan's variants and owners and fills both lists"
)]
fn collect_calls(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &[ModuleTables],
    variants: &[Variant],
    owners: &[Owner],
    calls: &mut TransferredVec<Call>,
    declined: &mut TransferredVec<Declined>,
) -> Result<()> {
    let functions = declined.as_slice().len();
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
            let own = owner(owners, module, body)
                .map(|owner| variants[owner.variant as usize].bounds.as_slice());
            walk_body(budget, ast, body, |node| {
                let Node::Expr(expr) = node else {
                    return Ok(true);
                };
                if !matches!(
                    ast.exprs.get(expr.0 as usize).map(|value| &value.kind),
                    Some(ExprKind::Call { .. } | ExprKind::MethodCall { .. } | ExprKind::Try(_))
                ) {
                    return Ok(true);
                }
                budget.lookup(4)?;
                let Some(res) = table.call_res.get(&expr) else {
                    return Ok(true);
                };
                let callee = match res.target {
                    CallTarget::Fn(callee) => callee,
                    CallTarget::Requirement { .. } => {
                        push(
                            budget,
                            declined,
                            Declined {
                                module,
                                at: expr,
                                reason: Decline::Requirement,
                            },
                        )?;
                        return Ok(true);
                    }
                    _ => return Ok(true),
                };
                budget.work(1)?;
                let planned = variants
                    .binary_search_by_key(&callee, |variant| variant.function)
                    .is_ok();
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
                if !planned {
                    budget.work(1)?;
                    if declined.as_slice()[..functions]
                        .binary_search_by_key(&(callee.module.0, callee.body.0), |entry| {
                            (entry.module.0, entry.at.0)
                        })
                        .is_err()
                    {
                        return Ok(true);
                    }
                }
                let mut general = false;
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
                    general |= copied && !planned;
                    if copied && planned {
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
                if general {
                    push(
                        budget,
                        declined,
                        Declined {
                            module,
                            at: expr,
                            reason: Decline::Callee,
                        },
                    )?;
                }
                Ok(true)
            })?;
        }
    }
    Ok(())
}

fn owner(owners: &[Owner], module: ModuleId, body: ExprId) -> Option<&Owner> {
    owners
        .binary_search_by_key(&(module.0, body.0), |owner| (owner.module.0, owner.body.0))
        .ok()
        .map(|found| &owners[found])
}

/// The bodies each Copy plan covers, sorted by module and body expression.
fn collect_owners(
    budget: &dyn Budget,
    variants: &[Variant],
    owners: &mut TransferredVec<Owner>,
) -> Result<()> {
    for (index, variant) in variants.iter().enumerate() {
        for body in &variant.bodies {
            budget.work(1)?;
            push(
                budget,
                owners,
                Owner {
                    module: variant.module,
                    body: *body,
                    variant: u32::try_from(index).map_err(|_| budget.overflow_error())?,
                },
            )?;
        }
    }
    budget.sort(
        u64::try_from(owners.as_slice().len()).map_err(|_| budget.overflow_error())?,
        8,
    )?;
    budget.poll()?;
    owners
        .as_mut_slice()
        .sort_unstable_by_key(|owner| (owner.module.0, owner.body.0));
    Ok(())
}

/// A body a Copy plan covers, by module and body expression.
#[derive(Clone, Copy, Debug)]
struct Owner {
    module: ModuleId,
    body: ExprId,
    variant: u32,
}

/// Why a function, or a call, runs the general plan for every instantiation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Decline {
    /// The function holds a node the checker rejected or could not read.
    Unchecked,
    /// Planning the function for `Copy` reported a diagnostic or needed a temporary
    /// the general plan does not have.
    Unplanned,
    /// A requirement call runs the implementation its dictionary names, which
    /// the call site does not know.
    Requirement,
    /// A direct call whose type arguments are all `Copy` names a function
    /// that declined its Copy plan.
    Callee,
}

/// A function body or a call that declined its Copy plan, and why.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Declined {
    module: ModuleId,
    at: ExprId,
    reason: Decline,
}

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

fixed_retirement!(Call, Owner, Declined);
