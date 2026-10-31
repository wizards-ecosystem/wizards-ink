//! Structural linearity and cleanup plans for every exit.

mod collect;
mod driver;
mod expressions;
mod loops;
mod sends;
mod statements;
mod storage;

pub(in crate::check) use storage::ModuleOutput as AnalysisResult;

use std::collections::{HashMap, HashSet};

use crate::ast::{self, ExprId, ExprKind, StmtKind};
use crate::check::infer::TableStorage;
use crate::check::traits::TraitSet;
use crate::check::transaction::PreparedMapCapacity;
use crate::check::transaction::retire::{
    self, PreparedDiagnosticBatch, Retirement, TransferredVec, add, admit,
};
use crate::check::types::{FnId, ModuleId, StructId, Ty};
use crate::check::world::World;
use crate::check::{CallTarget, ModuleTables, NameRes, PatRes};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{Budget, RetirementPermit, reserve_set, reserve_vec};
use crate::diagnostics::{Applicability, Diagnostic, Severity};
use crate::span::Span;

use driver::ClosureState;
use storage::{
    ModuleOutput, MovedPaths, Ownership, Path, PlanMap, Result, State, Status, TempPlan,
    empty_drop_list, empty_path_list, push_drop, reverse,
};

const MAP_ENTRY_COMMIT_WORK: u64 = 1;
const BODY_PATCH_COMMIT_WORK: u64 = 3;
const MAP_CAPACITY_COMMITS: u64 = 5;
const MAP_BATCH_COMMITS: u64 = 5;
const BODY_BATCH_COMMIT: u64 = 1;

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

/// Ownership of one linear binding, as the walk holds it at an observed position.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ObservedOwnership {
    Live,
    PartiallyMoved,
    Moved,
    MaybeMoved,
    Borrowed,
}

pub(crate) struct ObservedBinding {
    pub(crate) name: Span,
    pub(crate) ty: Ty,
    pub(crate) ownership: ObservedOwnership,
}

impl Retirement for ObservedBinding {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        add(budget, 1, self.ty.retirement_work_in(budget)?)
    }
}

struct AnalysisContext<'world> {
    world: &'world World,
    modules: &'world [(String, &'world ast::Module)],
    tables: &'world [ModuleTables],
    assumed: Option<&'world [TraitSet]>,
}

struct PreparedModule<'diagnostics> {
    diagnostics: PreparedDiagnosticBatch<'diagnostics>,
    temp_capacity: PreparedMapCapacity<'diagnostics>,
    drop_capacity: PreparedMapCapacity<'diagnostics>,
    unwind_capacity: PreparedMapCapacity<'diagnostics>,
    pre_call_capacity: PreparedMapCapacity<'diagnostics>,
    writeback_capacity: PreparedMapCapacity<'diagnostics>,
    target_temps: &'diagnostics mut HashMap<ExprId, u32>,
    target_drops: &'diagnostics mut Drops,
    target_unwind: &'diagnostics mut Drops,
    target_pre_call: &'diagnostics mut CallDrops,
    target_writeback: &'diagnostics mut WritebackDrops,
    target_bodies: &'diagnostics mut HashMap<ExprId, crate::check::BodyInfo>,
    temps: TempPlan,
    drops: PlanMap<Span>,
    unwind: PlanMap<Span>,
    pre_call: PlanMap<ExprId>,
    writeback: PlanMap<(ExprId, u32)>,
}

struct PreparedEntries {
    additional: usize,
    terminal_work: u64,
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
    /// The spawned closure whose body is being walked, and its slot count
    /// before linear patches.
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

    /// A spawned body's entry slot for a capture. A Copy plan reads the general
    /// plan's published slots and keeps those whose capture stays linear.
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

    /// Records the state the first time evaluation reaches the observed offset.
    fn observe_from(&mut self, at: u32) -> Result<()> {
        match self.observe {
            Some((offset, _)) if self.observed.is_none() && at >= offset => self.observe_state(),
            _ => Ok(()),
        }
    }

    /// Records the state on leaving the innermost block around the observed offset.
    fn observe_within(&mut self, block: Span) -> Result<()> {
        match self.observe {
            Some((offset, _))
                if self.observed.is_none() && block.start < offset && offset < block.end =>
            {
                self.observe_state()
            }
            _ => Ok(()),
        }
    }

    fn observe_state(&mut self) -> Result<()> {
        let mut observed = owned_vec(self.budget)?;
        let mut capacity = 0;
        for index in 0..self.state.len() {
            self.budget.work(1)?;
            let Some(status) = self.state.status_at(index) else {
                continue;
            };
            let slot = u32::try_from(index).map_err(|_| self.budget.overflow_error())?;
            if self.is_temp_slot(slot)? {
                continue;
            }
            let ownership = match &status.ownership {
                Ownership::Live { moved } if moved.is_empty() => ObservedOwnership::Live,
                Ownership::Live { .. } => ObservedOwnership::PartiallyMoved,
                Ownership::Moved { .. } => ObservedOwnership::Moved,
                Ownership::Maybe { .. } => ObservedOwnership::MaybeMoved,
                Ownership::Borrowed | Ownership::Read => ObservedOwnership::Borrowed,
            };
            let name = status.name;
            let ty = status.ty.copy_in(self.budget)?;
            let required = observed
                .len()
                .checked_add(1)
                .ok_or_else(|| self.budget.overflow_error())?;
            reserve_vec(self.budget, &mut observed, &mut capacity, required)?;
            self.budget.nodes(1)?;
            observed.push(admit(self.budget, 1, || ObservedBinding {
                name,
                ty,
                ownership,
            })?);
        }
        self.budget.poll()?;
        self.observed = Some(observed);
        Ok(())
    }

    /// Temporaries share the body's slot space with its bindings.
    fn is_temp_slot(&self, slot: u32) -> Result<bool> {
        let Some((_, body)) = self.observe else {
            return Ok(false);
        };
        for (expr, temp) in self.tables.linear_temps.iter().chain(&self.temps.values) {
            self.budget.work(1)?;
            let span = self.expr_span(*expr)?;
            if *temp == slot && body.start <= span.start && span.end <= body.end {
                return Ok(true);
            }
        }
        Ok(false)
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

    fn admit_drop(&self, slot: u32, status: &Status<'budget>) -> Result<Drop> {
        let moved = match &status.ownership {
            Ownership::Live { moved } => moved.copied_paths(self.budget)?,
            Ownership::Borrowed => empty_path_list(self.budget)?,
            _ => return Err(self.budget.stop_error(CompilerError::Invalidated)),
        };
        let ty = status.ty.copy_in(self.budget)?;
        admit(self.budget, 1, || Drop { slot, moved, ty })
    }

    fn open_block(&mut self) -> Result<()> {
        let start = self.block_slots.len();
        push_scalar(
            self.budget,
            &mut self.block_starts,
            &mut self.block_start_capacity,
            || start,
        )
    }

    fn declare(&mut self, slot: u32, name: Span, ty: &'budget Ty) -> Result<()> {
        if self.state.contains(self.budget, slot)? {
            return Ok(());
        }
        let status = Status::new(self.budget, name, ty, Ownership::live(self.budget)?)?;
        self.state.insert(self.budget, slot, status)?;
        push_scalar(
            self.budget,
            &mut self.block_slots,
            &mut self.block_slot_capacity,
            || slot,
        )
    }

    fn enter_fn(&mut self, id: FnId) -> Result<()> {
        self.open_block()?;
        self.budget.work(1)?;
        let info = self.world.fn_info(id);
        if self.world.is_own_close(id) {
            self.closing = self.world.resource_of(&info.params[0].ty);
        }
        for (slot, param) in info.params.iter().enumerate() {
            self.budget.work(1)?;
            if (param.inout || param.read)
                && self.world.is_linear_in(
                    self.budget,
                    info.module,
                    &param.ty,
                    self.assumed.unwrap_or(&info.bounds),
                )?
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
                self.discard_pattern(param.pattern, self.ast.pat(param.pattern).span)?;
            }
        }
        Ok(())
    }

    fn set_state(&mut self, state: State<'budget>) -> Result<()> {
        let old = std::mem::replace(&mut self.state, state);
        old.finish(self.budget)
    }

    fn restore_outer(&mut self, outer: ClosureState<'budget>) -> Result<()> {
        let mut outer = outer;
        std::mem::swap(&mut self.comparison_loans, &mut outer.comparison_loans);
        retire::finish(self.budget, outer.comparison_loans, Ok(()))?;
        self.comparison_loan_capacity = outer.comparison_loan_capacity;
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
        self.body = outer.body;
        Ok(())
    }

    fn own_result(&mut self, expr: ExprId, flow: Flow) -> Result<()> {
        if flow.diverges() {
            return Ok(());
        }
        let Some(slot) = self.linear_temp(expr)? else {
            return Ok(());
        };
        let ty = self
            .linear_ty(expr)?
            .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
        self.declare(slot, self.expr_span(expr)?, ty)
    }

    fn consume_result(&mut self, expr: ExprId) -> Result<()> {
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

    fn discard_result(&mut self, expr: ExprId, at: Span) -> Result<()> {
        let Some(slot) = self.linear_temp(expr)? else {
            return Ok(());
        };
        self.discard_slots(&[slot], at)
    }

    fn pattern_wildcards(&self, pat: ast::PatId) -> Result<Vec<u32>> {
        let nodes = collect::pattern_nodes(self.budget, self.ast, pat)?;
        let mut slots = owned_vec(self.budget)?;
        let mut capacity = 0;
        for pat in &nodes {
            self.budget.work(1)?;
            self.budget.lookup(4)?;
            self.budget.lookup(4)?;
            if matches!(self.ast.pat(*pat).kind, ast::PatKind::Wildcard(_))
                && self.linear_pat(*pat)?.is_some()
                && let Some(PatRes::Binding(slot)) = self.tables.pat_res.get(pat)
            {
                push_scalar(self.budget, &mut slots, &mut capacity, || *slot)?;
            }
        }
        retire::finish(self.budget, nodes, Ok(()))?;
        Ok(slots)
    }

    fn discard_pattern(&mut self, pat: ast::PatId, at: Span) -> Result<()> {
        let slots = self.pattern_wildcards(pat)?;
        let result = self.discard_slots(&slots, at);
        retire::finish(self.budget, slots, result)
    }

    fn discard_slots(&mut self, slots: &[u32], at: Span) -> Result<()> {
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
        if !drops.is_empty() {
            self.drops.append(self.budget, at, drops)?;
        } else {
            retire::finish(self.budget, drops, Ok(()))?;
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
                let next = Ownership::moved(self.budget, at)?;
                self.state
                    .get_mut(self.budget, *slot)?
                    .expect("known linear slot")
                    .replace_ownership(self.budget, next)?;
            }
        }
        Ok(())
    }

    fn record_drops(&mut self, at: Span, floor: usize) -> Result<()> {
        let covered = self.record_drops_except(at, floor, &[])?;
        retire::finish(self.budget, covered, Ok(()))
    }

    fn record_drops_except(
        &mut self,
        at: Span,
        floor: usize,
        excluded: &[u32],
    ) -> Result<Vec<u32>> {
        self.budget.work(1)?;
        let start = *self
            .block_starts
            .get(floor)
            .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
        let slots = &self.block_slots[start..];
        let mut live = empty_drop_list(self.budget)?;
        let mut covered = owned_vec(self.budget)?;
        let mut covered_capacity = 0;
        let mut own_argument = false;
        for slot in slots {
            self.budget.work(1)?;
            if excluded.binary_search(slot).is_ok() {
                continue;
            }
            match self
                .state
                .get(self.budget, *slot)?
                .map(|status| &status.ownership)
            {
                Some(Ownership::Live { .. }) => {
                    own_argument |= *slot == 0 && self.closing.is_some();
                    let status = self
                        .state
                        .get(self.budget, *slot)?
                        .expect("known live slot");
                    push_drop(self.budget, &mut live, self.admit_drop(*slot, status)?)?;
                    push_scalar(self.budget, &mut covered, &mut covered_capacity, || *slot)?;
                }
                Some(Ownership::Maybe { at }) => {
                    let at = *at;
                    retire::finish(self.budget, live, Ok(()))?;
                    retire::finish(self.budget, covered, Ok(()))?;
                    if *slot == 0 && self.closing.is_some() {
                        self.report_fixit(
                            "resource-close-escape",
                            at,
                            "a resource's own `close` takes its argument apart on some paths only; \
                             on the others cleanup would hand it back to this `close`",
                            "take it apart with the resource's own constructor pattern on every path",
                        )?;
                        return owned_vec(self.budget);
                    }
                    self.report_fixit(
                        "resource-not-consumed",
                        at,
                        "a linear value is moved on some paths and not others",
                        "move it on every path, or move the consuming operation outside the branch",
                    )?;
                    return owned_vec(self.budget);
                }
                _ => {}
            }
        }
        if own_argument {
            retire::finish(self.budget, live, Ok(()))?;
            retire::finish(self.budget, covered, Ok(()))?;
            self.report_fixit(
                "resource-close-escape",
                at,
                "a resource's own `close` leaves its argument live here, and cleanup would hand it back to this `close`",
                "take it apart with the resource's own constructor pattern on every path",
            )?;
            return owned_vec(self.budget);
        }
        reverse(self.budget, &mut live)?;
        if !live.is_empty() {
            self.drops.append(self.budget, at, live)?;
        } else {
            retire::finish(self.budget, live, Ok(()))?;
        }
        self.budget.sort(
            u64::try_from(covered.len()).map_err(|_| self.budget.overflow_error())?,
            4,
        )?;
        self.budget.poll()?;
        covered.sort_unstable();
        Ok(covered)
    }

    fn live_drops(&self, excluded: &[u32]) -> Result<storage::DropList> {
        let mut live = empty_drop_list(self.budget)?;
        for slot in &self.block_slots {
            self.budget.work(1)?;
            if excluded.binary_search(slot).is_ok() {
                continue;
            }
            let Some(status) = self.state.get(self.budget, *slot)? else {
                continue;
            };
            if matches!(
                status.ownership,
                Ownership::Live { .. } | Ownership::Borrowed
            ) {
                push_drop(self.budget, &mut live, self.admit_drop(*slot, status)?)?;
            }
        }
        reverse(self.budget, &mut live)?;
        Ok(live)
    }

    fn record_unwind(&mut self, at: Span) -> Result<()> {
        self.record_unwind_except(at, &[])
    }

    fn record_unwind_except(&mut self, at: Span, excluded: &[u32]) -> Result<()> {
        let live = self.live_drops(excluded)?;
        if live.is_empty() {
            retire::finish(self.budget, live, Ok(()))?;
            self.unwind_drops.remove(self.budget, at)
        } else {
            self.unwind_drops.set(self.budget, at, live)
        }
    }

    fn leave_block(&mut self, flow: Flow, at: Span, outgoing: Option<ExprId>) -> Result<()> {
        self.observe_within(at)?;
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

    /// How `value` is used when `pats` take it apart: a `close`'s argument
    /// that only its own constructor takes apart retires instead of moving.
    fn destructuring_use(
        &self,
        value: ExprId,
        pats: impl Iterator<Item = ast::PatId>,
    ) -> Result<driver::Use> {
        let Some(closing) = self.closing else {
            return Ok(driver::Use::Value);
        };
        self.budget.lookup(4)?;
        if !matches!(self.expr_kind(value)?, ExprKind::Name(_))
            || self.tables.name_res.get(&value) != Some(&NameRes::Local(0))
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
                    self.tables.pat_res.get(&pat),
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

    fn has_resource_ancestor(&self, mut expr: ExprId) -> Result<bool> {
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

    fn take_path(
        &mut self,
        slot: u32,
        path: Path,
        span: Span,
        resource_ancestor: bool,
        retires: bool,
    ) -> Result<()> {
        self.check_comparison_path(slot, path.as_slice(), span)?;
        let Some(status) = self.state.get(self.budget, slot)? else {
            return path.finish(self.budget);
        };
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
            let next = Ownership::moved(self.budget, span)?;
            self.state
                .get_mut(self.budget, slot)?
                .expect("known linear slot")
                .replace_ownership(self.budget, next)?;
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
        let conflict = match self
            .state
            .get(self.budget, slot)?
            .map(|status| &status.ownership)
        {
            Some(Ownership::Moved { at }) => Some(("this linear value was already moved", *at)),
            Some(Ownership::Maybe { at }) => {
                Some(("this linear value may already have been moved", *at))
            }
            Some(Ownership::Live { moved }) => moved
                .first_conflict(self.budget, path.as_slice())?
                .map(|at| ("this part of the value was already moved", at)),
            Some(Ownership::Borrowed | Ownership::Read) | None => None,
        };
        if let Some((message, at)) = conflict {
            self.move_error(span, at, message)?;
            let next = Ownership::moved(self.budget, span)?;
            self.state
                .get_mut(self.budget, slot)?
                .expect("known linear slot")
                .replace_ownership(self.budget, next)?;
            return path.finish(self.budget);
        }
        if path.is_empty() {
            let next = Ownership::moved(self.budget, span)?;
            self.state
                .get_mut(self.budget, slot)?
                .expect("known live slot")
                .replace_ownership(self.budget, next)?;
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

    fn check_comparison_path(&mut self, slot: u32, path: &[u32], span: Span) -> Result<()> {
        for index in 0..self.comparison_loans.len() {
            self.budget.work(1)?;
            let loan = self.comparison_loans[index];
            if self.linear_ty(loan)?.is_none() {
                continue;
            }
            if self.loan_overlaps(loan, slot, path)? {
                return self.report(
                    "resource-borrow-conflict",
                    span,
                    "this place is borrowed by the left operand until its comparison finishes",
                );
            }
        }
        self.check_read_loans(0, slot, path, span)
    }

    /// A `read` argument stays borrowed until its call returns.
    fn check_read_loans(&mut self, from: usize, slot: u32, path: &[u32], span: Span) -> Result<()> {
        for index in from..self.read_loans.len() {
            self.budget.work(1)?;
            if self.loan_overlaps(self.read_loans[index], slot, path)? {
                return self.report(
                    "resource-borrow-conflict",
                    span,
                    "this place is read by an argument until its call returns",
                );
            }
        }
        Ok(())
    }

    fn loan_overlaps(&self, loan: ExprId, slot: u32, path: &[u32]) -> Result<bool> {
        let Some((root, borrowed)) = self.place(loan)? else {
            return Ok(false);
        };
        let overlaps = matches!(root, PlaceRoot::Local(owner) if owner == slot)
            && storage::paths_overlap(self.budget, path, borrowed.as_slice())?;
        borrowed.finish(self.budget)?;
        Ok(overlaps)
    }

    /// Whether a `read` argument is a linear place, which the call borrows
    /// where it stands.
    fn read_loan(&mut self, expr: ExprId) -> Result<bool> {
        Ok(match self.linear_place(expr)? {
            Some((_, path)) => {
                path.finish(self.budget)?;
                true
            }
            None => false,
        })
    }

    fn check_comparison_mutation(&mut self, mut expr: ExprId) -> Result<()> {
        let span = self.expr_span(expr)?;
        loop {
            if let Some((root, path)) = self.place(expr)? {
                let result = match root {
                    PlaceRoot::Local(slot) => {
                        self.check_comparison_path(slot, path.as_slice(), span)
                    }
                    PlaceRoot::Capture => Ok(()),
                };
                return path.finish(self.budget).and(result);
            }
            match self.expr_kind(expr)? {
                ExprKind::Index { base, .. } | ExprKind::Field { base, .. } => expr = *base,
                _ => return Ok(()),
            }
        }
    }

    fn read_path(&mut self, slot: u32, path: &[u32], span: Span) -> Result<()> {
        let conflict = match self
            .state
            .get(self.budget, slot)?
            .map(|status| &status.ownership)
        {
            Some(Ownership::Moved { at }) => Some(("this linear value was already moved", *at)),
            Some(Ownership::Maybe { at }) => {
                Some(("this linear value may already have been moved", *at))
            }
            Some(Ownership::Live { moved }) => moved
                .first_conflict(self.budget, path)?
                .map(|at| ("this part of the value was already moved", at)),
            _ => None,
        };
        if let Some((message, at)) = conflict {
            self.move_error(span, at, message)?;
        }
        Ok(())
    }

    fn place(&self, mut expr: ExprId) -> Result<Option<(PlaceRoot, Path)>> {
        let mut path = Path::new(self.budget)?;
        loop {
            match self.expr_kind(expr)? {
                ExprKind::Name(_) => {
                    self.budget.lookup(4)?;
                    let root = match self.tables.name_res.get(&expr) {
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
                    let Some(field) = self.tables.field_res.get(&expr) else {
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

    fn linear_place(&mut self, expr: ExprId) -> Result<Option<(u32, Path)>> {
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

    fn bind_pattern(&mut self, pat: ast::PatId) -> Result<()> {
        let nodes = collect::pattern_nodes(self.budget, self.ast, pat)?;
        let result = (|| {
            for pat in &nodes {
                self.budget.work(1)?;
                self.budget.lookup(4)?;
                self.budget.lookup(4)?;
                if let Some(ty) = self.linear_pat(*pat)?
                    && let Some(PatRes::Binding(slot)) = self.tables.pat_res.get(pat)
                {
                    self.declare(*slot, self.ast.pat(*pat).span, ty)?;
                }
            }
            Ok(())
        })();
        retire::finish(self.budget, nodes, result)
    }

    /// The scrutinee owns its value until an arm takes it: after the arm's
    /// guard, if it has one.
    fn bind_arm(&mut self, scrutinee: ExprId, pat: ast::PatId) -> Result<()> {
        self.consume_result(scrutinee)?;
        let nodes = collect::pattern_nodes(self.budget, self.ast, pat)?;
        let result = (|| {
            for pat in &nodes {
                self.budget.work(1)?;
                self.budget.lookup(4)?;
                self.budget.lookup(4)?;
                if let Some(ty) = self.linear_pat(*pat)?
                    && let Some(PatRes::Binding(slot)) = self.tables.pat_res.get(pat)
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
                }
            }
            Ok(())
        })();
        retire::finish(self.budget, nodes, result)?;
        self.discard_pattern(pat, self.ast.pat(pat).span)
    }

    /// A guard reads the arm's bindings as views of the scrutinee it has not
    /// taken yet.
    fn bind_guard_views(&mut self, pat: ast::PatId) -> Result<()> {
        let nodes = collect::pattern_nodes(self.budget, self.ast, pat)?;
        let result = (|| {
            for pat in &nodes {
                self.budget.work(1)?;
                self.budget.lookup(4)?;
                self.budget.lookup(4)?;
                if let Some(ty) = self.linear_pat(*pat)?
                    && let Some(PatRes::Binding(slot)) = self.tables.pat_res.get(pat)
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

    fn bind_borrowed(&mut self, pat: ast::PatId) -> Result<()> {
        self.budget.lookup(4)?;
        let Some(ty) = self.linear_pat(pat)? else {
            return Ok(());
        };
        self.budget.lookup(4)?;
        let Some(PatRes::Binding(slot)) = self.tables.pat_res.get(&pat) else {
            return Ok(());
        };
        let slot = *slot;
        let status = Status::new(
            self.budget,
            self.ast.pat(pat).span,
            ty,
            Ownership::borrowed(self.budget)?,
        )?;
        self.state.insert(self.budget, slot, status)?;
        push_scalar(
            self.budget,
            &mut self.block_slots,
            &mut self.block_slot_capacity,
            || slot,
        )
    }

    fn rejoin(&mut self, entry: State<'budget>, flow: Flow) -> Result<()> {
        if flow.diverges() {
            return self.set_state(entry);
        }
        let empty = State::new(self.budget)?;
        let taken = std::mem::replace(&mut self.state, empty);
        let joined = merge(self.budget, entry, taken)?;
        self.set_state(joined)
    }

    fn writeback_argument(
        &self,
        call: ExprId,
        source: crate::check::ArgSource,
    ) -> Result<Option<ExprId>> {
        let (receiver, args) = match self.expr_kind(call)? {
            ExprKind::Call { args, .. } => (None, args),
            ExprKind::MethodCall { base, args, .. } => (Some(*base), args),
            _ => return Err(self.budget.stop_error(CompilerError::Invalidated)),
        };
        match source {
            crate::check::ArgSource::Receiver if self.receiver_borrows(call)? => Ok(receiver),
            crate::check::ArgSource::Given(index) => {
                self.budget.lookup(4)?;
                let arg = args
                    .get(index as usize)
                    .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
                Ok(arg.is_ref.then_some(arg.value))
            }
            _ => Ok(None),
        }
    }

    /// Exclusive access begins after every argument, so a place an argument
    /// moved is no longer there to take.
    fn check_access(&mut self, call: ExprId) -> Result<()> {
        self.budget.lookup(4)?;
        let Some(resolution) = self.tables.call_res.get(&call) else {
            return Ok(());
        };
        let own_loans = self.read_loans.len() - self.call_read_loans(call)?;
        for source in &resolution.args {
            self.budget.work(1)?;
            let Some(mut place) = self.writeback_argument(call, *source)? else {
                continue;
            };
            let span = self.expr_span(place)?;
            loop {
                if let Some((root, path)) = self.place(place)? {
                    let result = match root {
                        PlaceRoot::Local(slot) => {
                            self.read_path(slot, path.as_slice(), span).and_then(|()| {
                                self.check_read_loans(own_loans, slot, path.as_slice(), span)
                            })
                        }
                        PlaceRoot::Capture => Ok(()),
                    };
                    path.finish(self.budget)?;
                    result?;
                    break;
                }
                match self.expr_kind(place)? {
                    ExprKind::Index { base, .. } | ExprKind::Field { base, .. } => place = *base,
                    _ => break,
                }
            }
        }
        Ok(())
    }

    /// An update moves its base whole, so replacing a linear field would drop
    /// the base's live value of it.
    fn check_update(&mut self, call: ExprId) -> Result<()> {
        self.budget.lookup(4)?;
        if !self
            .tables
            .call_res
            .get(&call)
            .is_some_and(|resolution| matches!(resolution.target, CallTarget::StructUpdate(_)))
        {
            return Ok(());
        }
        let (ExprKind::Call { args, .. } | ExprKind::MethodCall { args, .. }) =
            self.expr_kind(call)?
        else {
            return Ok(());
        };
        for arg in args.iter().skip(1) {
            self.budget.work(1)?;
            if self.linear_ty(arg.value)?.is_some() {
                let span = self.expr_span(arg.value)?;
                self.report_fixit(
                    "resource-overwritten",
                    span,
                    "this update would replace a linear field of its base, which is still live",
                    "construct the value with every field, or update only fields that are not linear",
                )?;
            }
        }
        Ok(())
    }

    fn owned_writeback_place(&self, expr: ExprId) -> Result<Option<(u32, Path)>> {
        let Some((root, path)) = self.place(expr)? else {
            return Ok(None);
        };
        if let PlaceRoot::Local(slot) = root
            && self.state.get(self.budget, slot)?.is_some_and(|status| {
                !matches!(status.ownership, Ownership::Borrowed | Ownership::Read)
            })
        {
            return Ok(Some((slot, path)));
        }
        path.finish(self.budget)?;
        Ok(None)
    }

    /// A field place whose root a later argument moved is not taken or written
    /// back; `check_access` already refused it.
    fn record_writebacks(&mut self, call: ExprId) -> Result<()> {
        self.budget.lookup(4)?;
        let Some(resolution) = self.tables.call_res.get(&call) else {
            return Ok(());
        };
        let mut has_writebacks = false;
        let mut count = 0usize;
        for (param, source) in resolution.args.iter().enumerate() {
            self.budget.work(1)?;
            if self.writeback_argument(call, *source)?.is_some() {
                let fact = resolution
                    .inout_sources
                    .get(count)
                    .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
                if fact.param as usize != param {
                    return Err(self.budget.stop_error(CompilerError::Invalidated));
                }
                count += 1;
                has_writebacks = true;
            }
        }
        if count != resolution.inout_sources.len() {
            return Err(self.budget.stop_error(CompilerError::Invalidated));
        }
        if !has_writebacks {
            return Ok(());
        }
        let original = self.state.copy_in(self.budget)?;
        let mut taken = owned_vec(self.budget)?;
        let mut taken_capacity = 0;
        let result = (|| {
            for slot in &self.block_slots {
                self.budget.work(1)?;
                if self
                    .state
                    .get(self.budget, *slot)?
                    .is_some_and(|status| matches!(status.ownership, Ownership::Borrowed))
                {
                    let live = Ownership::live(self.budget)?;
                    self.state
                        .get_mut(self.budget, *slot)?
                        .expect("frame parameter")
                        .replace_ownership(self.budget, live)?;
                }
            }
            for fact in &resolution.inout_sources {
                self.budget.work(1)?;
                let mut took = false;
                if fact.mode != crate::check::InoutMode::Copy
                    && let Some(expr) =
                        self.writeback_argument(call, resolution.args[fact.param as usize])?
                    && let Some((slot, path)) = self.owned_writeback_place(expr)?
                {
                    let span = self.expr_span(expr)?;
                    let status = self
                        .state
                        .get_mut(self.budget, slot)?
                        .expect("owned writeback");
                    if path.is_empty() {
                        let next = Ownership::moved(self.budget, span)?;
                        status.replace_ownership(self.budget, next)?;
                        path.finish(self.budget)?;
                        took = true;
                    } else if let Ownership::Live { moved } = &mut status.ownership {
                        moved.insert(self.budget, path, span)?;
                        took = true;
                    } else {
                        path.finish(self.budget)?;
                    }
                }
                push_scalar(self.budget, &mut taken, &mut taken_capacity, || took)?;
            }
            let mut ordinal = 0u32;
            for source in &resolution.args {
                self.budget.work(1)?;
                let Some(expr) = self.writeback_argument(call, *source)? else {
                    continue;
                };
                let drops = self.live_drops(&[])?;
                self.writeback_drops
                    .set(self.budget, (call, ordinal), drops)?;
                ordinal = ordinal
                    .checked_add(1)
                    .ok_or_else(|| self.budget.overflow_error())?;
                if resolution.inout_sources[(ordinal - 1) as usize].mode
                    == crate::check::InoutMode::Move
                    && taken[(ordinal - 1) as usize]
                    && let Some((slot, path)) = self.owned_writeback_place(expr)?
                {
                    let result = self.restore_path(slot, path.as_slice(), self.expr_span(expr)?);
                    path.finish(self.budget)?;
                    result?;
                }
            }
            Ok(())
        })();
        let result = retire::finish(self.budget, taken, result);
        match result {
            Ok(()) => self.set_state(original),
            Err(error) => retire::finish(self.budget, original, Err(error)),
        }
    }

    fn receiver_mutates(&self, expr: ExprId) -> Result<bool> {
        self.budget.lookup(4)?;
        let Some(resolution) = self.tables.call_res.get(&expr) else {
            return Ok(false);
        };
        for source in &resolution.inout_sources {
            self.budget.work(1)?;
            self.budget.lookup(4)?;
            if matches!(
                resolution.args.get(source.param as usize),
                Some(crate::check::ArgSource::Receiver)
            ) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// How many read loans this call holds: its own linear `read` places.
    fn call_read_loans(&mut self, call: ExprId) -> Result<usize> {
        let (receiver, args) = match self.expr_kind(call)? {
            ExprKind::Call { args, .. } => (None, args),
            ExprKind::MethodCall { base, args, .. } => (Some(*base), args),
            _ => return Ok(0),
        };
        let mut count = 0;
        if let Some(base) = receiver
            && self.receiver_reads(call)?
            && self.read_loan(base)?
        {
            count += 1;
        }
        for (index, arg) in args.iter().enumerate() {
            self.budget.work(1)?;
            if self.argument_reads(call, index)? && self.read_loan(arg.value)? {
                count += 1;
            }
        }
        Ok(count)
    }

    fn receiver_reads(&self, expr: ExprId) -> Result<bool> {
        self.budget.lookup(4)?;
        let Some(resolution) = self.tables.call_res.get(&expr) else {
            return Ok(false);
        };
        for (param, source) in resolution.args.iter().enumerate() {
            self.budget.work(1)?;
            if matches!(source, crate::check::ArgSource::Receiver) {
                return Ok(self.world.param_is_read(&resolution.target, param));
            }
        }
        Ok(false)
    }

    /// Whether the call's written argument `index` is passed to a `read`
    /// parameter.
    fn argument_reads(&self, expr: ExprId, index: usize) -> Result<bool> {
        self.budget.lookup(4)?;
        let Some(resolution) = self.tables.call_res.get(&expr) else {
            return Ok(false);
        };
        for (param, source) in resolution.args.iter().enumerate() {
            self.budget.work(1)?;
            if matches!(source, crate::check::ArgSource::Given(given) if *given as usize == index) {
                return Ok(self.world.param_is_read(&resolution.target, param));
            }
        }
        Ok(false)
    }

    fn receiver_borrows(&self, expr: ExprId) -> Result<bool> {
        self.budget.lookup(4)?;
        let Some(resolution) = self.tables.call_res.get(&expr) else {
            return Ok(false);
        };
        let borrows = match &resolution.target {
            CallTarget::Fn(id) => {
                self.budget.lookup(4)?;
                self.world
                    .fn_info(*id)
                    .params
                    .first()
                    .is_some_and(|parameter| parameter.inout)
            }
            CallTarget::Builtin(id) => {
                self.budget.lookup(4)?;
                self.world.builtin(*id).first_inout
            }
            CallTarget::Requirement {
                interface,
                requirement,
                ..
            } => {
                self.budget.lookup(4)?;
                self.world.interface_info(*interface).requirements[*requirement as usize]
                    .params
                    .first()
                    .is_some_and(|parameter| parameter.inout)
            }
            CallTarget::Value => true,
            CallTarget::StructCtor(_) | CallTarget::StructUpdate(_) | CallTarget::Variant(..) => {
                false
            }
        };
        Ok(borrows)
    }

    fn join(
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

    fn record_assign_unwinds(&mut self, target: ExprId) -> Result<()> {
        let mut pending = owned_vec(self.budget)?;
        let mut capacity = 0;
        push_scalar(self.budget, &mut pending, &mut capacity, || target)?;
        while let Some(target) = pop_scalar(self.budget, &mut pending)? {
            self.record_unwind(self.expr_span(target)?)?;
            if let ExprKind::Tuple(targets) = self.expr_kind(target)? {
                for target in targets.iter().rev() {
                    self.budget.work(1)?;
                    push_scalar(self.budget, &mut pending, &mut capacity, || *target)?;
                }
            }
        }
        retire::finish(self.budget, pending, Ok(()))
    }

    fn move_assignment_source(&mut self, source: Option<(ExprId, Path)>, span: Span) -> Result<()> {
        let Some((value, path)) = source else {
            return Ok(());
        };
        match self.linear_temp(value)? {
            Some(slot) => self.take_path(slot, path, span, false, false),
            None => path.finish(self.budget),
        }
    }

    /// Whether every linear part at or below `path` in a slot of type `root`
    /// was moved, so a replacement there discards nothing live (spec 12).
    fn linear_parts_moved(&self, moved: &MovedPaths, root: &Ty, path: &[u32]) -> Result<bool> {
        let bounds = self.assumed.unwrap_or(self.bounds);
        let mut pending: Vec<(Vec<u32>, Ty)> = owned_vec(self.budget)?;
        let mut capacity = 0;
        let mut push = |pending: &mut Vec<(Vec<u32>, Ty)>,
                        parent: &[u32],
                        index: Option<usize>,
                        ty: Ty|
         -> Result<()> {
            let mut part = owned_vec(self.budget)?;
            let mut part_capacity = 0;
            reserve_vec(self.budget, &mut part, &mut part_capacity, parent.len() + 1)?;
            self.budget
                .work(u64::try_from(parent.len()).map_err(|_| self.budget.overflow_error())?)?;
            part.extend_from_slice(parent);
            if let Some(index) = index {
                part.push(u32::try_from(index).map_err(|_| self.budget.overflow_error())?);
            }
            reserve_vec(self.budget, pending, &mut capacity, pending.len() + 1)?;
            pending.push((part, ty));
            Ok(())
        };
        let result = (|| {
            push(&mut pending, &[], None, root.copy_in(self.budget)?)?;
            while let Some((part, ty)) = pending.pop() {
                self.budget.work(1)?;
                let shared = part.len().min(path.len());
                self.budget
                    .work(u64::try_from(shared).map_err(|_| self.budget.overflow_error())?)?;
                let live_leaf = if part[..shared] != path[..shared] {
                    false
                } else if part.len() < path.len()
                    || !(moved.covers(self.budget, &part)?
                        || !self
                            .world
                            .is_linear_in(self.budget, self.module, &ty, bounds)?)
                {
                    match &ty {
                        Ty::Struct(id, args) if !self.world.struct_info(*id).is_resource => {
                            for (index, (_, field)) in
                                self.world.struct_info(*id).fields.iter().enumerate()
                            {
                                let field = field.instantiate_in(args, self.budget)?;
                                push(&mut pending, &part, Some(index), field)?;
                            }
                            false
                        }
                        Ty::Tuple(elems) => {
                            for (index, elem) in elems.iter().enumerate() {
                                push(&mut pending, &part, Some(index), elem.copy_in(self.budget)?)?;
                            }
                            false
                        }
                        _ => true,
                    }
                } else {
                    false
                };
                retire::finish(self.budget, (part, ty), Ok(()))?;
                if live_leaf {
                    return Ok(false);
                }
            }
            Ok(true)
        })();
        retire::finish(self.budget, pending, result)
    }

    fn restore_path(&mut self, slot: u32, path: &[u32], span: Span) -> Result<()> {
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
            Ownership::Borrowed | Ownership::Read => self.report(
                "resource-overwritten",
                span,
                "this would overwrite a linear value owned by the caller",
            ),
            Ownership::Live { moved } => {
                if let Some(at) = moved.has_strict_prefix_of(self.budget, path)? {
                    return self.move_error(span, at, "the containing part was already moved");
                }
                if self.linear_parts_moved(moved, status.ty, path)? {
                    if moved.has_strict_descendant(self.budget, path)? {
                        let residue = self.admit_drop(slot, status)?;
                        let mut drops = empty_drop_list(self.budget)?;
                        push_drop(self.budget, &mut drops, residue)?;
                        self.drops.set(self.budget, span, drops)?;
                    }
                    let status = self
                        .state
                        .get_mut(self.budget, slot)?
                        .expect("known live slot");
                    let Ownership::Live { moved } = &mut status.ownership else {
                        return Err(self.budget.stop_error(CompilerError::Invalidated));
                    };
                    return moved.remove_below(self.budget, path);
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
}

enum MergeAction {
    TakeRight { index: usize },
    KeepLeft { index: usize },
    Replace { index: usize, ownership: Ownership },
}

/// The linear bindings of a definition's walk when it first reaches `offset`,
/// or `None` when the walk never reaches it.
pub(crate) fn observe<'modules>(
    budget: &dyn Budget,
    checked: &crate::check::Checked,
    modules: impl Iterator<Item = (&'modules str, &'modules ast::Module)>,
    definition: Definition,
    offset: u32,
) -> Result<Option<Vec<ObservedBinding>>> {
    let mut references = crate::check::ModuleReferences::new(budget)?;
    let observed = (|| {
        for (name, module) in modules {
            references.push(budget, name, module)?;
        }
        let (output, observed) = analyze_observing(
            budget,
            &checked.world,
            references.as_slice(),
            &checked.module_tables,
            definition,
            Some(offset),
            None,
        )?;
        retire::finish(budget, output, Ok(()))?;
        Ok(observed)
    })();
    references.finish(budget, observed)
}

pub(crate) fn retire_observation(
    budget: &dyn Budget,
    observed: Vec<ObservedBinding>,
) -> Result<()> {
    retire::finish(budget, observed, Ok(()))
}

/// Plans a function's body and parameter defaults as if every type parameter had
/// `Copy`, over the published tables, temporaries and task entry slots.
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

/// Checks every function and test body without exposing a partial table update.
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

fn merge<'left>(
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

fn publish(
    budget: &dyn Budget,
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
    output: Vec<ModuleOutput>,
) -> Result<()> {
    budget.work(1)?;
    if tables.len() != storage.len() || tables.len() != output.len() {
        return Err(budget.stop_error(CompilerError::Invalidated));
    }
    let mut prepared = owned_vec(budget)?;
    let mut prepared_capacity = 0;
    reserve_vec(budget, &mut prepared, &mut prepared_capacity, output.len())?;
    let mut output = output.into_iter();
    for (table, storage) in tables.iter_mut().zip(storage) {
        budget.work(1)?;
        let ModuleOutput {
            temps,
            diagnostics,
            drops,
            unwind_drops,
            pre_call_drops,
            writeback_drops,
        } = output
            .next()
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let ModuleTables {
            diagnostics: target_diagnostics,
            linear_temps: target_temps,
            drops: target_drops,
            unwind_drops: target_unwind,
            pre_call_drops: target_pre_call,
            writeback_drops: target_writeback,
            bodies: target_bodies,
            ..
        } = table;
        validate_body_patch_keys(budget, &temps.bodies)?;
        let temp_entries = prepare_entries(budget, &temps.values, target_temps, 4)?;
        let drop_entries = prepare_entries(budget, &drops.values, target_drops, 8)?;
        let unwind_entries = prepare_entries(budget, &unwind_drops.values, target_unwind, 8)?;
        let pre_call_entries = prepare_entries(budget, &pre_call_drops.values, target_pre_call, 4)?;
        let writeback_entries =
            prepare_entries(budget, &writeback_drops.values, target_writeback, 8)?;
        let writeback_capacity = storage.writeback_drops.prepare_reserve_insertions(
            budget,
            target_writeback,
            writeback_entries.additional,
        )?;
        let temp_capacity = storage.linear_temps.prepare_reserve_insertions(
            budget,
            target_temps,
            temp_entries.additional,
        )?;
        let drop_capacity = storage.drops.prepare_reserve_insertions(
            budget,
            target_drops,
            drop_entries.additional,
        )?;
        let unwind_capacity = storage.unwind_drops.prepare_reserve_insertions(
            budget,
            target_unwind,
            unwind_entries.additional,
        )?;
        let pre_call_capacity = storage.pre_call_drops.prepare_reserve_insertions(
            budget,
            target_pre_call,
            pre_call_entries.additional,
        )?;
        let body_work = prepare_body_capacity(budget, target_bodies, &temps.bodies)?;
        let mut terminal_work = fixed_terminal_work(budget)?;
        for entries in [
            &temp_entries,
            &drop_entries,
            &unwind_entries,
            &pre_call_entries,
            &writeback_entries,
        ] {
            terminal_work = add(budget, terminal_work, entries.terminal_work)?;
        }
        terminal_work = add(budget, terminal_work, body_work)?;
        let diagnostic_permit = RetirementPermit::new(budget, 1)?;
        let diagnostics =
            storage.prepare_diagnostic_batch(budget, target_diagnostics, diagnostics.finish())?;
        budget.work(1)?;
        budget.nodes(1)?;
        let module = diagnostic_permit
            .create(|| PreparedModule {
                diagnostics,
                temp_capacity,
                drop_capacity,
                unwind_capacity,
                pre_call_capacity,
                writeback_capacity,
                target_temps,
                target_drops,
                target_unwind,
                target_pre_call,
                target_writeback,
                target_bodies,
                temps,
                drops,
                unwind: unwind_drops,
                pre_call: pre_call_drops,
                writeback: writeback_drops,
            })
            .into_inner();
        budget.work(terminal_work)?;
        budget.poll()?;
        prepared.push(module);
    }
    budget.work(2)?;
    budget.poll()?;
    drop(output);
    budget.poll()?;
    for mut module in prepared {
        module.diagnostics.commit_after_poll();
        module.temp_capacity.commit();
        module.drop_capacity.commit();
        module.unwind_capacity.commit();
        module.pre_call_capacity.commit();
        module.writeback_capacity.commit();
        module.target_temps.extend(module.temps.values.drain());
        for (key, drops) in module.drops.values.drain() {
            module.target_drops.insert(key, drops.into_values());
        }
        for (key, drops) in module.unwind.values.drain() {
            module.target_unwind.insert(key, drops.into_values());
        }
        for (key, drops) in module.pre_call.values.drain() {
            module.target_pre_call.insert(key, drops.into_values());
        }
        for (key, drops) in module.writeback.values.drain() {
            module.target_writeback.insert(key, drops.into_values());
        }
        for mut patch in module.temps.bodies.drain(..) {
            let body = module
                .target_bodies
                .get_mut(&patch.key)
                .expect("prepared linear body");
            body.slots += patch.slots.len() as u32;
            body.slot_tys.append(&mut patch.slots);
            body.entry_captures.append(&mut patch.captures);
        }
    }
    Ok(())
}

fn merge_replacement(
    budget: &dyn Budget,
    left: &Status<'_>,
    right: &Status<'_>,
) -> Result<Option<Ownership>> {
    match (&left.ownership, &right.ownership) {
        (Ownership::Live { moved: left_paths }, Ownership::Live { moved: right_paths }) => {
            left_paths
                .first_difference(budget, right_paths, left.name)?
                .map(|at| Ownership::maybe(budget, at))
                .transpose()
        }
        (Ownership::Moved { .. }, Ownership::Moved { .. }) => Ok(None),
        (Ownership::Moved { at }, _) | (_, Ownership::Moved { at }) => {
            Ok(Some(Ownership::maybe(budget, *at)?))
        }
        (Ownership::Borrowed, _) => Ok(None),
        (_, Ownership::Borrowed) => Ok(Some(Ownership::borrowed(budget)?)),
        (Ownership::Read, _) => Ok(None),
        (_, Ownership::Read) => Ok(Some(Ownership::read(budget)?)),
        (Ownership::Maybe { .. }, _) => Ok(None),
        (Ownership::Live { .. }, Ownership::Maybe { at }) => {
            Ok(Some(Ownership::maybe(budget, *at)?))
        }
    }
}

fn push_merge_action(
    budget: &dyn Budget,
    actions: &mut Vec<MergeAction>,
    capacity: &mut u64,
    make: impl FnOnce() -> MergeAction,
) -> Result<()> {
    budget.work(1)?;
    budget.nodes(1)?;
    let required = actions
        .len()
        .checked_add(1)
        .ok_or_else(|| budget.overflow_error())?;
    reserve_vec(budget, actions, capacity, required)?;
    let action = admit(budget, 1, make)?;
    budget.poll()?;
    actions.push(action);
    Ok(())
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

fn validate_body_patch_keys(budget: &dyn Budget, patches: &[storage::BodyPatch]) -> Result<()> {
    budget.nodes(1)?;
    let mut seen = admit(budget, 1, HashSet::new)?;
    let mut capacity = 0;
    let result = (|| {
        reserve_set(budget, &mut seen, &mut capacity, patches.len())?;
        for patch in patches {
            budget.work(1)?;
            budget.lookup(4)?;
            if seen.contains(&patch.key) {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
            budget.nodes(1)?;
            let key = retire::admit_fixed(budget, || patch.key)?;
            budget.lookup(4)?;
            budget.poll()?;
            assert!(seen.insert(key), "validated unique linear body key");
        }
        Ok(())
    })();
    retire::finish(budget, seen, result)
}

fn prepare_entries<K: Eq + std::hash::Hash, Staged, Target>(
    budget: &dyn Budget,
    staged: &HashMap<K, Staged>,
    target: &HashMap<K, Target>,
    key_bytes: u64,
) -> Result<PreparedEntries> {
    let mut terminal_work = 0;
    for key in staged.keys() {
        budget.work(1)?;
        budget.lookup(key_bytes)?;
        if target.contains_key(key) {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        budget.lookup(key_bytes)?;
        terminal_work = add(budget, terminal_work, MAP_ENTRY_COMMIT_WORK)?;
    }
    Ok(PreparedEntries {
        additional: staged.len(),
        terminal_work,
    })
}

fn prepare_body_capacity(
    budget: &dyn Budget,
    bodies: &mut HashMap<ExprId, crate::check::BodyInfo>,
    patches: &[storage::BodyPatch],
) -> Result<u64> {
    let mut terminal_work = 0;
    for patch in patches {
        budget.work(1)?;
        budget.lookup(4)?;
        let body = bodies
            .get_mut(&patch.key)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let added = u32::try_from(patch.slots.len()).map_err(|_| budget.overflow_error())?;
        body.slots
            .checked_add(added)
            .ok_or_else(|| budget.overflow_error())?;
        let required = body
            .slot_tys
            .len()
            .checked_add(patch.slots.len())
            .ok_or_else(|| budget.overflow_error())?;
        let current = u64::try_from(body.slot_tys.len()).map_err(|_| budget.overflow_error())?;
        let mut logical = crate::compiler_control::logical_capacity_growth(0, current)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut body.slot_tys, &mut logical, required)?;
        if !patch.captures.is_empty() {
            let required = body
                .entry_captures
                .len()
                .checked_add(patch.captures.len())
                .ok_or_else(|| budget.overflow_error())?;
            let current =
                u64::try_from(body.entry_captures.len()).map_err(|_| budget.overflow_error())?;
            let mut logical = crate::compiler_control::logical_capacity_growth(0, current)
                .ok_or_else(|| budget.overflow_error())?;
            reserve_vec(budget, &mut body.entry_captures, &mut logical, required)?;
        }
        budget.lookup(4)?;
        let slots = u64::try_from(patch.slots.len()).map_err(|_| budget.overflow_error())?;
        terminal_work = add(
            budget,
            terminal_work,
            add(budget, BODY_PATCH_COMMIT_WORK, slots)?,
        )?;
    }
    Ok(terminal_work)
}

fn fixed_terminal_work(budget: &dyn Budget) -> Result<u64> {
    let work = add(budget, MAP_CAPACITY_COMMITS, MAP_BATCH_COMMITS)?;
    add(budget, work, BODY_BATCH_COMMIT)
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
