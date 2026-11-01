//! A generic function's ownership plan again, as if every type parameter had `Copy`.
//! A direct call or `try` conversion with all `Copy` type arguments runs it; others run the general plan.

use std::fmt;

use crate::ast::{self, ExprId, ExprKind, PatId, StmtKind};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;
use crate::project::ModuleData;
use crate::span::Span;

use super::linear::{self, AnalysisResult, Drop};
use super::plan_walk::{
    Node, admits_plans, pop, push, user_module_id, user_module_index, walk, walk_body,
};
use super::traits::{Trait, TraitSet};
use super::transaction::retire::{self, Retirement, Transferred, TransferredVec};
use super::types::{FnId, ModuleId, Ty};
use super::world::{FnInfo, World};
use super::{CallTarget, ModuleReferences, ModuleTables};

const VARIANT_SHELL_RETIREMENT_WORK: u64 = 3;

type Result<T> = std::result::Result<T, CompilerError>;

/// A function's Copy plan, or why it has none.
enum Planned<T> {
    Variant(T),
    NotNeeded,
    Declined(Decline),
}

pub(super) struct Plan {
    variants: Vec<Variant>,
    covered_bodies: Vec<CoveredBody>,
    calls: Vec<Call>,
    declined: Vec<Declined>,
}

impl Plan {
    pub(super) fn bounds(&self, function: FnId) -> Option<&[TraitSet]> {
        self.variant(function)
            .map(|variant| variant.bounds.as_slice())
    }

    /// The function whose Copy plan covers this body: its own, a default's or a closure's.
    pub(super) fn owner(&self, module: ModuleId, body: ExprId) -> Option<FnId> {
        covered_body(&self.covered_bodies, module, body)
            .map(|covered| self.variants[covered.variant as usize].function)
    }

    pub(super) fn declined(&self) -> impl Iterator<Item = (ModuleId, ExprId, Decline)> + '_ {
        self.declined
            .iter()
            .map(|declined| (declined.module, declined.at, declined.reason))
    }

    pub(super) fn copy_call(&self, module: ModuleId, call: ExprId, from_variant: bool) -> bool {
        self.calls
            .binary_search_by_key(&(module.0, call.0, from_variant), |entry| {
                (entry.module.0, entry.expr.0, entry.from_variant)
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

    fn variant(&self, function: FnId) -> Option<&Variant> {
        self.variants
            .binary_search_by_key(&function, |variant| variant.function)
            .ok()
            .map(|index| &self.variants[index])
    }
}

impl Retirement for Plan {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        retire::record(
            budget,
            [
                &self.variants as &dyn Retirement,
                &self.covered_bodies,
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
            .finish_non_exhaustive()
    }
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
    analysis: AnalysisResult,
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
                &self.analysis,
            ],
        )
    }
}

/// A direct call that enters its callee's Copy plan, from either kind of frame.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Call {
    module: ModuleId,
    expr: ExprId,
    from_variant: bool,
}

/// The ownership plan one frame runs: the general tables, or a Copy plan over them.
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
            Some(variant) => variant.analysis.drop_plan(at),
            None => self.tables.drops.get(&at).map(Vec::as_slice),
        }
    }

    pub(crate) fn unwind_drops(self, at: Span) -> Option<&'tables [Drop]> {
        match self.variant {
            Some(variant) => variant.analysis.unwind_plan(at),
            None => self.tables.unwind_drops.get(&at).map(Vec::as_slice),
        }
    }

    pub(crate) fn pre_call_drops(self, call: ExprId) -> Option<&'tables [Drop]> {
        match self.variant {
            Some(variant) => variant.analysis.pre_call_plan(call),
            None => self.tables.pre_call_drops.get(&call).map(Vec::as_slice),
        }
    }

    pub(crate) fn writeback_drops(self, call: ExprId, ordinal: u32) -> Option<&'tables [Drop]> {
        match self.variant {
            Some(variant) => variant.analysis.writeback_plan(call, ordinal),
            None => self
                .tables
                .writeback_drops
                .get(&(call, ordinal))
                .map(Vec::as_slice),
        }
    }
}

/// The lists a plan is built in, retired together when construction stops.
struct Parts {
    variants: TransferredVec<Variant>,
    covered_bodies: TransferredVec<CoveredBody>,
    calls: TransferredVec<Call>,
    declined: TransferredVec<Declined>,
}

impl Parts {
    fn new(budget: &dyn Budget) -> Result<Self> {
        let variants = TransferredVec::new(budget)?;
        let covered_bodies = match TransferredVec::new(budget) {
            Ok(covered_bodies) => covered_bodies,
            Err(error) => return Err(variants.finish().reject_in(budget, error)),
        };
        let calls = match TransferredVec::new(budget) {
            Ok(calls) => calls,
            Err(error) => {
                let error = covered_bodies.finish().reject_in(budget, error);
                return Err(variants.finish().reject_in(budget, error));
            }
        };
        let declined = match TransferredVec::new(budget) {
            Ok(declined) => declined,
            Err(error) => {
                let error = calls.finish().reject_in(budget, error);
                let error = covered_bodies.finish().reject_in(budget, error);
                return Err(variants.finish().reject_in(budget, error));
            }
        };
        Ok(Self {
            variants,
            covered_bodies,
            calls,
            declined,
        })
    }

    fn reject(self, budget: &dyn Budget, error: CompilerError) -> CompilerError {
        let error = self.declined.finish().reject_in(budget, error);
        let error = self.calls.finish().reject_in(budget, error);
        let error = self.covered_bodies.finish().reject_in(budget, error);
        self.variants.finish().reject_in(budget, error)
    }
}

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
        for count in [
            self.exprs.as_slice().len(),
            self.pats.as_slice().len(),
            self.bodies.as_slice().len(),
        ] {
            budget.sort(
                u64::try_from(count).map_err(|_| budget.overflow_error())?,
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
            Node::Stmt(statement) => {
                if let StmtKind::RejectedFunction(_) = statement.kind {
                    self.rejected = true;
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
}

/// A body a Copy plan covers, by module and body expression.
#[derive(Clone, Copy, Debug)]
struct CoveredBody {
    module: ModuleId,
    body: ExprId,
    variant: u32,
}

/// Why a function, or a call, runs the general plan for every instantiation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Decline {
    /// The function holds a node the checker rejected or could not read.
    Unchecked,
    /// Planning for `Copy` reported a diagnostic or needed a temporary the general plan lacks.
    Unplanned,
    /// A requirement call runs the implementation its dictionary names, unknown at the site.
    Requirement,
    /// A direct call with all `Copy` type arguments names a function that declined its plan.
    Callee,
}

/// A function body or a call that declined its Copy plan, and why.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Declined {
    module: ModuleId,
    at: ExprId,
    reason: Decline,
}

/// The scan for calls that enter a Copy plan and requirement or declined-callee calls that cannot.
struct CallScan<'scan> {
    budget: &'scan dyn Budget,
    world: &'scan World,
    variants: &'scan [Variant],
    declined_functions: usize,
    calls: &'scan mut TransferredVec<Call>,
    declined: &'scan mut TransferredVec<Declined>,
}

impl CallScan<'_> {
    fn collect(
        &mut self,
        modules: &[(String, &ast::Module)],
        tables: &[ModuleTables],
        covered_bodies: &[CoveredBody],
    ) -> Result<()> {
        let budget = self.budget;
        for (index, table) in tables.iter().enumerate() {
            budget.work(1)?;
            let module = user_module_id(budget, index)?;
            let ast = modules[index].1;
            for expr_index in 0..ast.exprs.len() {
                budget.lookup(4)?;
                let body = ExprId(u32::try_from(expr_index).map_err(|_| budget.overflow_error())?);
                let Some(info) = table.bodies.get(&body) else {
                    continue;
                };
                budget.lookup(8)?;
                let variant_bounds = covered_body(covered_bodies, module, body)
                    .map(|covered| self.variants[covered.variant as usize].bounds.as_slice());
                self.scan_body(ast, body, module, table, &info.param_bounds, variant_bounds)?;
            }
        }
        Ok(())
    }

    fn scan_body(
        &mut self,
        ast: &ast::Module,
        body: ExprId,
        module: ModuleId,
        table: &ModuleTables,
        param_bounds: &[TraitSet],
        variant_bounds: Option<&[TraitSet]>,
    ) -> Result<()> {
        walk_body(self.budget, ast, body, |node| {
            if let Node::Expr(expr) = node
                && matches!(
                    ast.exprs.get(expr.0 as usize).map(|value| &value.kind),
                    Some(ExprKind::Call { .. } | ExprKind::MethodCall { .. } | ExprKind::Try(_))
                )
            {
                self.call(module, table, expr, param_bounds, variant_bounds)?;
            }
            Ok(true)
        })
    }

    fn call(
        &mut self,
        module: ModuleId,
        table: &ModuleTables,
        expr: ExprId,
        param_bounds: &[TraitSet],
        variant_bounds: Option<&[TraitSet]>,
    ) -> Result<()> {
        let budget = self.budget;
        budget.lookup(4)?;
        let Some(resolution) = table.call_resolutions.get(&expr) else {
            return Ok(());
        };
        let callee = match resolution.target {
            CallTarget::Fn(callee) => callee,
            CallTarget::Requirement { .. } => {
                return push(
                    budget,
                    self.declined,
                    Declined {
                        module,
                        at: expr,
                        reason: Decline::Requirement,
                    },
                );
            }
            _ => return Ok(()),
        };
        budget.work(1)?;
        let planned = self
            .variants
            .binary_search_by_key(&callee, |variant| variant.function)
            .is_ok();
        budget.lookup(4)?;
        let (Some(args), Some(callee)) = (
            table.call_type_args.get(&expr),
            self.world.fns.get(callee.0 as usize),
        ) else {
            return Ok(());
        };
        if args.len() != callee.bounds.len() {
            return Ok(());
        }
        if !planned {
            budget.work(1)?;
            if self.declined.as_slice()[..self.declined_functions]
                .binary_search_by_key(&(callee.module.0, callee.body.0), |entry| {
                    (entry.module.0, entry.at.0)
                })
                .is_err()
            {
                return Ok(());
            }
        }
        let mut general = false;
        for (bounds, from_variant) in [(Some(param_bounds), false), (variant_bounds, true)] {
            let Some(bounds) = bounds else {
                continue;
            };
            let copied = self.all_copied(module, args, bounds)?;
            general |= copied && !planned;
            if copied && planned {
                push(
                    budget,
                    self.calls,
                    Call {
                        module,
                        expr,
                        from_variant,
                    },
                )?;
            }
        }
        if general {
            push(
                budget,
                self.declined,
                Declined {
                    module,
                    at: expr,
                    reason: Decline::Callee,
                },
            )?;
        }
        Ok(())
    }

    fn all_copied(&self, module: ModuleId, args: &[Ty], bounds: &[TraitSet]) -> Result<bool> {
        for arg in args {
            self.budget.work(1)?;
            if self.world.is_linear_in(self.budget, module, arg, bounds)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

retire::scalars!(Call, CoveredBody, Declined);

pub(super) fn plan(
    budget: &dyn Budget,
    world: &World,
    modules: &[ModuleData],
    fallback: Option<&ModuleData>,
    tables: &[ModuleTables],
) -> Result<Transferred<Plan>> {
    budget.work(1)?;
    budget.nodes(1)?;
    let mut parts = Parts::new(budget)?;
    let result = (|| {
        if !admits_plans(budget, modules, fallback, tables)? {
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
                covered_bodies,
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
            collect_covered_bodies(budget, variants.as_slice(), covered_bodies)?;
            let declined_functions = declined.as_slice().len();
            CallScan {
                budget,
                world,
                variants: variants.as_slice(),
                declined_functions,
                calls,
                declined,
            }
            .collect(references.as_slice(), tables, covered_bodies.as_slice())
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
            .sort_unstable_by_key(|entry| (entry.module.0, entry.expr.0, entry.from_variant));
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
        covered_bodies,
        calls,
        declined,
    } = parts;
    producer.create(|| Plan {
        variants: variants.finish().into_inner(),
        covered_bodies: covered_bodies.finish().into_inner(),
        calls: calls.finish().into_inner(),
        declined: declined.finish().into_inner(),
    })
}

fn variant(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &[ModuleTables],
    index: usize,
    function: FnId,
    info: &FnInfo,
) -> Result<Planned<Transferred<Variant>>> {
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
            return Ok(Planned::Declined(reason));
        }
        if entries.exprs.as_slice().is_empty() && entries.pats.as_slice().is_empty() {
            return Ok(Planned::NotNeeded);
        }
        entries.sort(budget)?;
        let analysis = linear::analyze_assuming_copy(
            budget,
            world,
            modules,
            tables,
            function,
            bounds.as_ref(),
        )?;
        if analysis.is_clean() {
            Ok(Planned::Variant(analysis))
        } else {
            retire::finish(budget, analysis, Ok(()))?;
            Ok(Planned::Declined(Decline::Unplanned))
        }
    })();
    let analysis = match specialized {
        Ok(Planned::Variant(analysis)) => analysis,
        Ok(unplanned) => {
            let result = entries.retire(budget);
            bounds.finish_in(budget, result)?;
            return Ok(match unplanned {
                Planned::Declined(reason) => Planned::Declined(reason),
                _ => Planned::NotNeeded,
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
                let error = retire::reject_owner(budget, analysis, error);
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
            analysis,
        })
        .map(Planned::Variant)
}

fn covered_body(
    covered_bodies: &[CoveredBody],
    module: ModuleId,
    body: ExprId,
) -> Option<&CoveredBody> {
    covered_bodies
        .binary_search_by_key(&(module.0, body.0), |covered| {
            (covered.module.0, covered.body.0)
        })
        .ok()
        .map(|found| &covered_bodies[found])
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
        let Some(index) = user_module_index(budget, info.module, tables.len())? else {
            continue;
        };
        let mut lacks_copy = false;
        for bound in &info.bounds {
            budget.work(1)?;
            lacks_copy |= !bound.contains(&Trait::Copy);
        }
        if !lacks_copy {
            continue;
        }
        let function = FnId(u32::try_from(id).map_err(|_| budget.overflow_error())?);
        match variant(budget, world, modules, tables, index, function, info)? {
            Planned::Variant(variant) => variants.push(budget, variant)?,
            Planned::Declined(reason) => push(
                budget,
                declined,
                Declined {
                    module: info.module,
                    at: info.body,
                    reason,
                },
            )?,
            Planned::NotNeeded => {}
        }
    }
    Ok(())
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

/// The bodies each Copy plan covers, sorted by module and body expression.
fn collect_covered_bodies(
    budget: &dyn Budget,
    variants: &[Variant],
    covered_bodies: &mut TransferredVec<CoveredBody>,
) -> Result<()> {
    for (index, variant) in variants.iter().enumerate() {
        for body in &variant.bodies {
            budget.work(1)?;
            push(
                budget,
                covered_bodies,
                CoveredBody {
                    module: variant.module,
                    body: *body,
                    variant: u32::try_from(index).map_err(|_| budget.overflow_error())?,
                },
            )?;
        }
    }
    budget.sort(
        u64::try_from(covered_bodies.as_slice().len()).map_err(|_| budget.overflow_error())?,
        8,
    )?;
    budget.poll()?;
    covered_bodies
        .as_mut_slice()
        .sort_unstable_by_key(|covered| (covered.module.0, covered.body.0));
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

/// The bodies a function's Copy plan covers and the linear entries its bounds make non-linear.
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
        while let Some(closure) = pop(budget, &mut visitor.closures)? {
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

#[cfg(test)]
mod tests;
