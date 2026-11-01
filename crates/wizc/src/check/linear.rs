//! Structural linearity and cleanup plans for every exit.

mod calls;
mod collect;
mod driver;
mod expressions;
mod loans;
mod loops;
mod moves;
mod observation;
mod publish;
mod scopes;
mod sends;
mod statements;
mod storage;

pub(crate) use observation::{ObservedBinding, ObservedOwnership, observe, retire_observation};
pub(in crate::check) use storage::ModuleOutput as AnalysisResult;

use std::collections::HashMap;

use crate::ast::{self, ExprId, ExprKind};
use crate::check::ModuleTables;
use crate::check::infer::TableStorage;
use crate::check::traits::TraitSet;
use crate::check::transaction::retire::{self, TransferredVec, admit};
use crate::check::types::{FnId, ModuleId, StructId, Ty};
use crate::check::world::World;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{Budget, reserve_vec};
use crate::diagnostics::{Applicability, Diagnostic, Severity};
use crate::span::Span;

use publish::publish;
use storage::{ModuleOutput, PlanMap, Result, State, TempPlan};

/// What every scope exit cleans, keyed by the expression that leaves it.
pub type Drops = HashMap<Span, Vec<Drop>>;

type CallDrops = HashMap<ExprId, Vec<Drop>>;
type WritebackDrops = HashMap<(ExprId, u32), Vec<Drop>>;

/// One live binding a scope exit cleans structurally.
#[derive(Clone, PartialEq, Debug)]
pub struct Drop {
    pub slot: u32,
    pub moved: Vec<Vec<u32>>,
    pub ty: Ty,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Flow {
    Normal,
    /// Nothing follows; a `break` or `continue` left its state with its loop.
    Diverged,
}

impl Flow {
    fn diverges(self) -> bool {
        self == Self::Diverged
    }

    #[must_use]
    fn join(self, other: Self) -> Self {
        if self.diverges() { other } else { self }
    }
}

#[derive(Clone, Copy)]
enum PlaceRoot {
    Local(u32),
    Capture,
}

#[derive(Clone, Copy)]
pub(crate) enum Definition {
    Function(FnId),
    Test(usize),
}

struct AnalysisContext<'world> {
    world: &'world World,
    modules: &'world [(String, &'world ast::Module)],
    tables: &'world [ModuleTables],
    assumed: Option<&'world [TraitSet]>,
}

struct Walk<'budget> {
    budget: &'budget dyn Budget,
    world: &'budget World,
    module: ModuleId,
    ast: &'budget ast::Module,
    tables: &'budget ModuleTables,
    temps: &'budget TempPlan,
    diagnostics: &'budget mut TransferredVec<Diagnostic>,
    drops: &'budget mut PlanMap<Span>,
    unwind_drops: &'budget mut PlanMap<Span>,
    pre_call_drops: &'budget mut PlanMap<ExprId>,
    writeback_drops: &'budget mut PlanMap<(ExprId, u32)>,
    state: State<'budget>,
    block_starts: Vec<usize>,
    block_start_capacity: u64,
    block_slots: Vec<u32>,
    block_slot_capacity: u64,
    closing: Option<StructId>,
    loop_floors: Vec<(usize, usize)>,
    loop_floor_capacity: u64,
    loop_exits: Vec<loops::LoopExits<'budget>>,
    loop_exit_capacity: u64,
    open_loops: usize,
    /// Each place given back after being moved, while a loop is open.
    restores: Vec<(u32, Span)>,
    restore_capacity: u64,
    comparison_loans: Vec<ExprId>,
    comparison_loan_capacity: u64,
    read_loans: Vec<ExprId>,
    read_loan_capacity: u64,
    in_guard: bool,
    in_spawn: bool,
    observe: Option<(u32, Span)>,
    observed: Option<Vec<ObservedBinding>>,
    /// The spawned closure whose body is being walked, and its slot count before linear patches.
    spawned: Option<(ExprId, u32)>,
    /// The body being walked, which bounds where a binding can be used again.
    body: Span,
    /// Bounds that give every type parameter `Copy`, for a specialized plan.
    assumed: Option<&'budget [TraitSet]>,
    /// The walked function's own type parameter bounds.
    bounds: &'budget [TraitSet],
}

impl<'budget> Walk<'budget> {
    fn new(
        budget: &'budget dyn Budget,
        world: &'budget World,
        module: ModuleId,
        ast: &'budget ast::Module,
        tables: &'budget ModuleTables,
        output: &'budget mut ModuleOutput,
    ) -> Result<Self> {
        let ModuleOutput {
            temps,
            diagnostics,
            drops,
            unwind_drops,
            pre_call_drops,
            writeback_drops,
        } = output;
        Ok(Self {
            budget,
            world,
            module,
            ast,
            tables,
            temps,
            diagnostics,
            drops,
            unwind_drops,
            pre_call_drops,
            writeback_drops,
            state: State::new(budget)?,
            block_starts: owned_vec(budget)?,
            block_start_capacity: 0,
            block_slots: owned_vec(budget)?,
            block_slot_capacity: 0,
            closing: None,
            loop_floors: owned_vec(budget)?,
            loop_floor_capacity: 0,
            loop_exits: owned_vec(budget)?,
            loop_exit_capacity: 0,
            open_loops: 0,
            restores: owned_vec(budget)?,
            restore_capacity: 0,
            comparison_loans: owned_vec(budget)?,
            comparison_loan_capacity: 0,
            read_loans: owned_vec(budget)?,
            read_loan_capacity: 0,
            in_guard: false,
            in_spawn: false,
            observe: None,
            observed: None,
            spawned: None,
            body: Span::new(0, 0),
            assumed: None,
            bounds: &[],
        })
    }

    /// The slot a spawned body moved one of its linear captures into.
    fn entry_slot(&self, capture: u32) -> Result<Option<(u32, &'budget Ty)>> {
        match self.spawned {
            Some((body, base)) => self.entry_capture(body, base, capture),
            None => Ok(None),
        }
    }

    /// A spawned body's entry slot for a capture; a Copy plan reads the general plan's published slots.
    fn entry_capture(
        &self,
        body: ExprId,
        base: u32,
        capture: u32,
    ) -> Result<Option<(u32, &'budget Ty)>> {
        if self.assumed.is_none() {
            return self.temps.entry_capture(self.budget, body, base, capture);
        }
        self.budget.lookup(4)?;
        let info = self
            .tables
            .bodies
            .get(&body)
            .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
        for (index, slot) in &info.entry_captures {
            self.budget.work(1)?;
            if *index == capture {
                let ty = info
                    .slot_tys
                    .get(*slot as usize)
                    .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
                return Ok(self.still_linear(Some(ty))?.map(|ty| (*slot, ty)));
            }
        }
        Ok(None)
    }

    fn report_task_bound(&mut self, closure: ExprId, span: Span, ty: &Ty) -> Result<()> {
        self.budget.lookup(4)?;
        let bounds = &self
            .tables
            .bodies
            .get(&closure)
            .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?
            .param_bounds;
        let Some(blamed) = crate::check::traits::blame_from_in(
            self.budget,
            self.world,
            self.module,
            ty,
            crate::check::traits::Trait::Transfer,
            bounds,
        )?
        else {
            return Ok(());
        };
        let diagnostic = crate::check::types::with_display_in(
            &blamed,
            self.world,
            self.budget,
            |shown| {
                retire::prepare_diagnostic(self.budget, Severity::Error, "resource-captured", span)?
                    .create(format_args!(
                        "a spawned task cannot take this linear value: `{shown}` cannot cross between tasks"
                    ))
            },
        );
        match diagnostic {
            Ok(diagnostic) => {
                retire::finish(self.budget, blamed, Ok(()))?;
                self.diagnostics.push(self.budget, diagnostic)
            }
            Err(error) => retire::finish(self.budget, blamed, Err(error)),
        }
    }

    fn finish(mut self) -> Result<Option<Vec<ObservedBinding>>> {
        let observed = self.observed.take();
        assert!(self.block_starts.is_empty(), "settled linear blocks");
        assert!(self.block_slots.is_empty(), "settled linear block slots");
        assert!(self.loop_floors.is_empty(), "settled linear loops");
        assert!(self.loop_exits.is_empty(), "settled linear loop exits");
        assert!(self.restores.is_empty(), "settled linear loop restores");
        retire::finish(self.budget, self.restores, Ok(()))?;
        assert!(self.comparison_loans.is_empty(), "settled comparison loans");
        retire::finish(self.budget, self.comparison_loans, Ok(()))?;
        assert!(self.read_loans.is_empty(), "settled read loans");
        retire::finish(self.budget, self.read_loans, Ok(()))?;
        self.state.finish(self.budget)?;
        retire::finish(self.budget, self.block_starts, Ok(()))?;
        retire::finish(self.budget, self.block_slots, Ok(()))?;
        retire::finish(self.budget, self.loop_floors, Ok(()))?;
        retire::finish(self.budget, self.loop_exits, Ok(()))?;
        Ok(observed)
    }

    fn expr_span(&self, expr: ExprId) -> Result<Span> {
        self.budget.work(1)?;
        Ok(self.ast.expr(expr).span)
    }

    fn expr_kind(&self, expr: ExprId) -> Result<&'budget ExprKind> {
        self.budget.work(1)?;
        Ok(&self.ast.expr(expr).kind)
    }

    /// Whether `expr` leaves by control flow: compound forms merge their own paths, and a read never leaves.
    fn exits(&self, expr: ExprId) -> Result<bool> {
        if matches!(
            self.expr_kind(expr)?,
            ExprKind::Name(_) | ExprKind::Block(_) | ExprKind::If { .. } | ExprKind::Match { .. }
        ) || !matches!(self.tables.expr_tys.get(&expr), Some(Ty::Never))
        {
            return Ok(false);
        }
        self.budget.lookup(4)?;
        Ok(!self.tables.hole_owed.contains(&expr))
    }

    fn linear_temp(&self, expr: ExprId) -> Result<Option<u32>> {
        if self.assumed.is_some() && self.linear_ty(expr)?.is_none() {
            return Ok(None);
        }
        self.budget.lookup(4)?;
        if let Some(slot) = self.tables.linear_temps.get(&expr) {
            return Ok(Some(*slot));
        }
        self.temps.get(self.budget, expr)
    }

    fn linear_ty(&self, expr: ExprId) -> Result<Option<&'budget Ty>> {
        self.budget.lookup(4)?;
        self.linear_entry(expr)
    }

    fn linear_entry(&self, expr: ExprId) -> Result<Option<&'budget Ty>> {
        self.still_linear(self.tables.linear_exprs.get(&expr))
    }

    fn linear_pat(&self, pat: ast::PatId) -> Result<Option<&'budget Ty>> {
        self.still_linear(self.tables.linear_pats.get(&pat))
    }

    fn still_linear(&self, ty: Option<&'budget Ty>) -> Result<Option<&'budget Ty>> {
        match (ty, self.assumed) {
            (Some(ty), Some(bounds))
                if !self
                    .world
                    .is_linear_in(self.budget, self.module, ty, bounds)? =>
            {
                Ok(None)
            }
            _ => Ok(ty),
        }
    }

    fn report(&mut self, code: &'static str, span: Span, message: &'static str) -> Result<()> {
        let diagnostic = retire::prepare_diagnostic(self.budget, Severity::Error, code, span)?
            .create(format_args!("{message}"))?;
        self.diagnostics.push(self.budget, diagnostic)
    }

    fn report_fixit(
        &mut self,
        code: &'static str,
        span: Span,
        message: &'static str,
        help: &'static str,
    ) -> Result<()> {
        let mut diagnostic = retire::prepare_diagnostic(self.budget, Severity::Error, code, span)?
            .create(format_args!("{message}"))?;
        let edits = crate::compiler_control::diagnostics::new_edits(self.budget)?;
        let mut capacity = 0;
        retire::push_diagnostic_fixit(
            self.budget,
            &mut diagnostic,
            &mut capacity,
            format_args!("{help}"),
            edits,
            Applicability::MaybeIncorrect,
        )?;
        self.diagnostics.push(self.budget, diagnostic)
    }

    fn move_error(&mut self, span: Span, at: Span, message: &'static str) -> Result<()> {
        let mut diagnostic =
            retire::prepare_diagnostic(self.budget, Severity::Error, "use-after-move", span)?
                .create(format_args!("{message}"))?;
        let mut label_capacity = 0;
        crate::compiler_control::diagnostics::push_label(
            self.budget,
            diagnostic.as_mut(),
            &mut label_capacity,
            at,
            format_args!("moved here"),
        )?;
        let edits = crate::compiler_control::diagnostics::new_edits(self.budget)?;
        let mut fixit_capacity = 0;
        retire::push_diagnostic_fixit(
            self.budget,
            &mut diagnostic,
            &mut fixit_capacity,
            format_args!(
                "a linear value is not copyable: use it before the move, or have the callee give it back"
            ),
            edits,
            Applicability::MaybeIncorrect,
        )?;
        self.diagnostics.push(self.budget, diagnostic)
    }
}

/// Plans a function's body and parameter defaults as if every type parameter had `Copy`.
pub(in crate::check) fn analyze_assuming_copy(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &[ModuleTables],
    function: FnId,
    bounds: &[TraitSet],
) -> Result<AnalysisResult> {
    let definition = Definition::Function(function);
    let (output, _) = analyze_observing(
        budget,
        world,
        modules,
        tables,
        definition,
        None,
        Some(bounds),
    )?;
    Ok(output)
}

/// The check of every function and test body, which exposes no partial table update.
pub(in crate::check) fn check(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &mut [ModuleTables],
    table_storage: &[TableStorage],
) -> Result<()> {
    check_reusing(budget, world, modules, tables, table_storage, None)
}

pub(in crate::check) fn check_reusing(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &mut [ModuleTables],
    table_storage: &[TableStorage],
    mut pass: Option<&mut crate::check::definitions::globals::LinearityPass<'_>>,
) -> Result<()> {
    budget.work(1)?;
    if tables.len() != modules.len() || tables.len() != table_storage.len() {
        return Err(budget.stop_error(CompilerError::Invalidated));
    }
    let mut output = owned_vec(budget)?;
    let mut output_capacity = 0;
    reserve_vec(budget, &mut output, &mut output_capacity, tables.len())?;
    for _ in tables.iter() {
        budget.work(1)?;
        budget.nodes(1)?;
        output.push(ModuleOutput::new(budget)?);
    }

    for index in 0..world.fns.len() {
        budget.work(1)?;
        let info = &world.fns[index];
        let module = table_index(budget, info.module, tables.len())?;
        let id = FnId(u32::try_from(index).map_err(|_| budget.overflow_error())?);
        let definition = Definition::Function(id);
        let check = || analyze_definition(budget, world, modules, tables, definition);
        let result = match &mut pass {
            Some(pass) => pass.body(budget, definition, check)?,
            None => check()?,
        };
        output[module].append(budget, result)?;
    }
    for (index, info) in world.tests.iter().enumerate() {
        budget.work(1)?;
        let module = table_index(budget, info.module, tables.len())?;
        let definition = Definition::Test(index);
        let check = || analyze_definition(budget, world, modules, tables, definition);
        let result = match &mut pass {
            Some(pass) => pass.body(budget, definition, check)?,
            None => check()?,
        };
        output[module].append(budget, result)?;
    }
    publish(budget, tables, table_storage, output)
}

pub(in crate::check) fn analyze_definition(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &[ModuleTables],
    definition: Definition,
) -> Result<AnalysisResult> {
    let (output, _) = analyze_observing(budget, world, modules, tables, definition, None, None)?;
    Ok(output)
}

fn owned_vec<T>(budget: &dyn Budget) -> Result<Vec<T>> {
    budget.nodes(1)?;
    admit(budget, 1, Vec::new)
}

fn analyze_observing(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &[ModuleTables],
    definition: Definition,
    observe: Option<u32>,
    assumed: Option<&[TraitSet]>,
) -> Result<(AnalysisResult, Option<Vec<ObservedBinding>>)> {
    let context = AnalysisContext {
        world,
        modules,
        tables,
        assumed,
    };
    budget.nodes(1)?;
    let mut output = ModuleOutput::new(budget)?;
    let mut observed = None;
    if let Definition::Function(id) = definition {
        budget.lookup(4)?;
        let info = world
            .fns
            .get(id.0 as usize)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let index = table_index(budget, info.module, tables.len())?;
        let ast = module_ast(budget, modules, info.module)?;
        if assumed.is_none() {
            collect::allocate_temps(
                budget,
                world,
                ast,
                &tables[index],
                info.module,
                std::iter::once(info.body)
                    .chain(info.params.iter().filter_map(|param| param.default)),
                &mut output,
            )?;
        }
        observed = analyze_body(
            budget,
            &context,
            &mut output,
            info.module,
            Some(id),
            info.body,
            observe,
        )?;
        for param in &info.params {
            budget.work(1)?;
            if let Some(default) = param.default {
                analyze_body(
                    budget,
                    &context,
                    &mut output,
                    info.module,
                    None,
                    default,
                    None,
                )?;
            }
        }
    } else if let Definition::Test(index) = definition {
        budget.lookup(4)?;
        let info = world
            .tests
            .get(index)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let index = table_index(budget, info.module, tables.len())?;
        let ast = module_ast(budget, modules, info.module)?;
        collect::allocate_temps(
            budget,
            world,
            ast,
            &tables[index],
            info.module,
            std::iter::once(info.body),
            &mut output,
        )?;
        observed = analyze_body(
            budget,
            &context,
            &mut output,
            info.module,
            None,
            info.body,
            observe,
        )?;
    }
    budget.poll()?;
    Ok((output, observed))
}

fn table_index(budget: &dyn Budget, id: ModuleId, tables: usize) -> Result<usize> {
    budget.work(1)?;
    let id = usize::try_from(id.0).map_err(|_| budget.overflow_error())?;
    let index = id
        .checked_sub(crate::check::world::STD_MODULES)
        .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
    if index >= tables {
        return Err(budget.stop_error(CompilerError::Invalidated));
    }
    Ok(index)
}

fn module_ast<'modules>(
    budget: &dyn Budget,
    modules: &[(String, &'modules ast::Module)],
    id: ModuleId,
) -> Result<&'modules ast::Module> {
    let index = table_index(budget, id, modules.len())?;
    budget.work(1)?;
    Ok(modules[index].1)
}

fn analyze_body(
    budget: &dyn Budget,
    context: &AnalysisContext<'_>,
    output: &mut ModuleOutput,
    module: ModuleId,
    function: Option<FnId>,
    body: ExprId,
    observe: Option<u32>,
) -> Result<Option<Vec<ObservedBinding>>> {
    let index = table_index(budget, module, context.tables.len())?;
    let ast = module_ast(budget, context.modules, module)?;
    let mut walk = Walk::new(
        budget,
        context.world,
        module,
        ast,
        &context.tables[index],
        output,
    )?;
    walk.assumed = context.assumed;
    walk.body = walk.expr_span(body)?;
    if let Some(offset) = observe {
        walk.observe = Some((offset, walk.body));
    }
    if let Some(function) = function {
        walk.bounds = &context.world.fn_info(function).bounds;
        walk.enter_fn(function)?;
    } else {
        walk.open_block()?;
    }
    let flow = walk.expr(body)?;
    walk.leave_block(flow, walk.expr_span(body)?, Some(body))?;
    let observed = walk.finish()?;
    crate::check::escape::check_task_handles(
        budget,
        context.world,
        module,
        ast,
        &context.tables[index],
        body,
        &mut output.diagnostics,
    )?;
    Ok(observed)
}

fn push_scalar<T: retire::FixedRetirement>(
    budget: &dyn Budget,
    values: &mut Vec<T>,
    capacity: &mut u64,
    make: impl FnOnce() -> T,
) -> Result<()> {
    budget.work(1)?;
    budget.nodes(1)?;
    let required = values
        .len()
        .checked_add(1)
        .ok_or_else(|| budget.overflow_error())?;
    reserve_vec(budget, values, capacity, required)?;
    let value = retire::admit_fixed(budget, make)?;
    budget.poll()?;
    values.push(value);
    Ok(())
}

fn budgeted_truncate<T>(
    budget: &dyn Budget,
    values: &mut Vec<T>,
    length: usize,
    retirement: u64,
) -> Result<()> {
    budget.work(retirement)?;
    budget.poll()?;
    values.truncate(length);
    Ok(())
}

fn pop_scalar<T: retire::FixedRetirement>(
    budget: &dyn Budget,
    values: &mut Vec<T>,
) -> Result<Option<T>> {
    budget.work(1)?;
    if !values.is_empty() {
        budget.work(T::RETIREMENT_WORK)?;
    }
    budget.poll()?;
    Ok(values.pop())
}

fn published_closure_body(
    budget: &dyn Budget,
    tables: &ModuleTables,
    expr: ExprId,
) -> Result<bool> {
    budget.lookup(4)?;
    let has_body = tables.bodies.contains_key(&expr);
    budget.lookup(4)?;
    let has_closure = tables.closures.contains_key(&expr);
    if has_body != has_closure {
        return Err(budget.stop_error(CompilerError::Invalidated));
    }
    Ok(has_body)
}

#[cfg(test)]
mod tests;
