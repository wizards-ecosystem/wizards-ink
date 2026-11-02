mod builtins;
mod callables;
mod calls;
mod cleanup;
mod driver;
mod expressions;
mod maps;
mod outputs;
mod reach;
mod report;
mod retirement;
mod shapes;
mod statements;
mod storage;
mod structure;

use std::cmp::Ordering;

use crate::ast::{self, ExprId, ExprKind, PatId};
use crate::check::definitions::globals::AnalysisPass;
use crate::check::definitions::rebind::{Bindings, Rebinding};
use crate::check::effects::{EffectAnalysis, OrderedSet};
use crate::check::infer::TableStorage;
use crate::check::linear::Definition;
use crate::check::transaction::retire::Retirement;
use crate::check::transaction::{TransferredVec, retire};
use crate::check::types::{EnumId, FnId, ModuleId, Ty};
use crate::check::world::{self, World};
use crate::check::{CaptureSource, ModuleTables, NameRes, PatRes};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::RetirementPermit;
use crate::diagnostics::Diagnostic;
use crate::span::Span;

use outputs::Outputs;
use reach::{deterministic_reach, function_definition};
use storage::{
    BindingBatch, CallableTarget, CallableValueId, ContextId, EnvId, FnStackId, IndexKey, PathId,
    Projection, ReturnStackId, Segment, SiteStackId, TypeStackId, ValueId, ValueListId, Workspace,
    text_cmp,
};

/// Walks of one loop body before its channel facts are widened to unknown.
const LOOP_TURNS: u32 = 8;

/// Walks of functions and closures in one scope or function scan before a further call is an unknown
/// channel, so no valid program depends on the compiler budget to end.
const WALK_LIMIT: u32 = 1 << 14;

/// Repeated functions on one call path before a recursive call with new arguments is an unknown
/// channel. Only these bound the walk, so the count spans the path, not one function.
const RECURSIVE_WALKS: u32 = 8;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
struct Site {
    module: u32,
    start: u32,
    end: u32,
}

impl Site {
    fn new(module: ModuleId, span: Span) -> Self {
        Self {
            module: module.0,
            start: span.start,
            end: span.end,
        }
    }

    fn span(self) -> Span {
        Span::new(self.start, self.end)
    }
}

// [ADR-0088] counts by task, so one spawn site reached by two call paths is two owners.
#[derive(Clone, Copy, Debug)]
enum TaskOwner {
    Scope(Site),
    Spawn {
        site: Site,
        context: ContextId,
    },
    /// One task per turn of `of`, per call of `activation`, or both.
    SpawnMany {
        site: Site,
        of: Option<LoopAt>,
        activation: ContextId,
        context: ContextId,
    },
}

impl TaskOwner {
    fn same_role(self, other: Self) -> bool {
        match (self, other) {
            (Self::Scope(left), Self::Scope(right))
            | (Self::Spawn { site: left, .. }, Self::Spawn { site: right, .. }) => left == right,
            (
                Self::SpawnMany {
                    site: left,
                    of: left_of,
                    ..
                },
                Self::SpawnMany {
                    site: right,
                    of: right_of,
                    ..
                },
            ) => left == right && left_of.map(|of| of.body) == right_of.map(|of| of.body),
            _ => false,
        }
    }
}

/// The part of a loop that repeats, and the call it runs in.
#[derive(Clone, Copy, Debug)]
struct LoopAt {
    body: Site,
    context: ContextId,
}

#[derive(Clone, Copy)]
enum EnvPlace {
    Local(u32),
    Capture(u32),
}

#[derive(Clone, Copy)]
struct ScopeFacts {
    module: ModuleId,
    scope: Site,
    body: ExprId,
    drivers: Segment,
    channels: Segment,
    retirements: Segment,
    unknown: Segment,
    carried: Segment,
}

#[derive(Clone, Copy)]
struct WalkState {
    facts: Option<ScopeFacts>,
    discover_scopes: bool,
    active_calls: FnStackId,
    call_context: ContextId,
    returns: ReturnStackId,
    type_args: TypeStackId,
    loops: SiteStackId,
    suspensions: u64,
    spawns: u64,
    walks: u32,
    /// A scope's recursive call already gave up: the scope is rejected, so none walks further.
    recursion_spent: bool,
    /// The recursive activation whose every call repeats the spawns under it.
    recursive: ContextId,
}

impl WalkState {
    fn scan(type_args: TypeStackId) -> Self {
        Self {
            facts: None,
            discover_scopes: true,
            active_calls: None,
            call_context: None,
            returns: None,
            type_args,
            loops: None,
            suspensions: 0,
            spawns: 0,
            walks: 0,
            recursion_spent: false,
            recursive: None,
        }
    }

    fn scope(facts: ScopeFacts, type_args: TypeStackId) -> Self {
        Self {
            facts: Some(facts),
            discover_scopes: false,
            active_calls: None,
            call_context: None,
            returns: None,
            type_args,
            loops: None,
            suspensions: 0,
            spawns: 0,
            walks: 0,
            recursion_spent: false,
            recursive: None,
        }
    }
}

struct Checker<'budget, 'work> {
    budget: &'budget dyn Budget,
    world: &'budget World,
    modules: &'budget [(String, &'budget ast::Module)],
    tables: &'budget [ModuleTables],
    effects: &'budget EffectAnalysis,
    workspace: &'work mut Workspace<'budget>,
    outputs: &'work mut Outputs,
    reads: Option<DeterminismReads>,
    recorded: Option<TransferredVec<(ModuleId, Diagnostic)>>,
    bindings: Option<&'budget Bindings>,
}

impl<'budget> Checker<'budget, '_> {
    fn ast(&self, module: ModuleId) -> &'budget ast::Module {
        self.modules[module.0 as usize - world::STD_MODULES].1
    }

    fn tables(&self, module: ModuleId) -> &'budget ModuleTables {
        &self.tables[module.0 as usize - world::STD_MODULES]
    }

    #[cfg(test)]
    fn scan(&mut self) -> Result<(), CompilerError> {
        self.scan_reusing(None)
    }

    fn scan_reusing(
        &mut self,
        mut pass: Option<&mut AnalysisPass<'_>>,
    ) -> Result<(), CompilerError> {
        for index in 0..self.world.fns.len() {
            self.budget.work(1)?;
            self.budget.poll()?;
            self.scan_definition(function_definition(self.budget, index)?, &mut pass)?;
        }
        for index in 0..self.world.tests.len() {
            self.budget.work(1)?;
            self.budget.poll()?;
            self.scan_definition(Definition::Test(index), &mut pass)?;
        }
        self.budget.poll()
    }

    fn scan_definition(
        &mut self,
        definition: Definition,
        pass: &mut Option<&mut AnalysisPass<'_>>,
    ) -> Result<(), CompilerError> {
        if let Some(pass) = pass.as_deref_mut() {
            if let Some(result) =
                pass.diagnostics_load(self.budget, definition, self.effects, |id| {
                    self.workspace.reaches(id)
                })?
            {
                return self.outputs.extend(self.budget, result);
            }
            pass.diagnostics_execute();
            self.reads = Some(DeterminismReads::new(self.budget)?);
            self.recorded = Some(TransferredVec::new(self.budget)?);
        }

        match definition {
            Definition::Function(id) => self.scan_function(id)?,
            Definition::Test(index) => self.scan_test(index)?,
        }
        if let Some(pass) = pass.as_deref_mut() {
            let reads = self
                .reads
                .take()
                .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
            let diagnostics = self
                .recorded
                .take()
                .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
            let body = BodyDiagnostics::new(self.budget, diagnostics, reads)?;
            let stored = pass.diagnostics_store(self.budget, definition, self.effects, body)?;
            retire::finish(self.budget, stored, Ok(()))?;
        }
        Ok(())
    }

    fn scan_function(&mut self, id: FnId) -> Result<(), CompilerError> {
        let info = self.world.fn_info(id);
        let mut env = None;
        for param in &info.params {
            self.budget.work(1)?;
            let site = Site::new(info.module, self.ast(info.module).pat(param.pattern).span);
            let value = self.external_value(&param.ty, site)?;
            env = self.bind_pattern(info.module, param.pattern, value, env, 0)?;
        }
        let start = self.workspace.begin_types();
        for generic in 0..info.generics {
            self.budget.work(1)?;
            let permit = RetirementPermit::new(self.budget, 1)?;
            let ty = permit.create(|| Ty::Param(generic)).into_inner();
            self.workspace.push_type(self.budget, ty)?;
        }
        let args = self.workspace.finish_types(self.budget, start)?;
        let type_args = self.workspace.type_stack_push(self.budget, None, args)?;
        let mut state = WalkState::scan(type_args);
        let owner = TaskOwner::Scope(Site::new(info.module, info.span));
        self.walk_expr(info.module, info.body, &mut env, owner, &mut state)?;
        Ok(())
    }

    fn scan_test(&mut self, index: usize) -> Result<(), CompilerError> {
        let info = &self.world.tests[index];
        let type_args = self
            .workspace
            .type_stack_push(self.budget, None, Segment::EMPTY)?;
        let mut env = None;
        let mut state = WalkState::scan(type_args);
        let owner = TaskOwner::Scope(Site::new(info.module, info.span));
        self.walk_expr(info.module, info.body, &mut env, owner, &mut state)?;
        Ok(())
    }

    fn read_body(&mut self, id: FnId) -> Result<(), CompilerError> {
        if let Some(reads) = &mut self.reads {
            reads.bodies.insert_in(self.budget, id)?;
        }
        Ok(())
    }

    fn read_site_names(&mut self) {
        if let Some(reads) = &mut self.reads {
            reads.names_sites = true;
        }
    }

    fn read_summary(&mut self, id: FnId) -> Result<(), CompilerError> {
        if let Some(reads) = &mut self.reads {
            reads.effects.insert_in(self.budget, id)?;
        }
        Ok(())
    }

    fn read_reach(&mut self, id: FnId) -> Result<bool, CompilerError> {
        let value = self.workspace.reaches(id);
        if let Some(reads) = &mut self.reads {
            if value {
                reads.reach_true.insert_in(self.budget, id)?;
            } else {
                reads.reach_false.insert_in(self.budget, id)?;
            }
        }
        Ok(value)
    }

    fn push_diagnostic(
        &mut self,
        module: ModuleId,
        diagnostic: retire::Transferred<Diagnostic>,
    ) -> Result<(), CompilerError> {
        if let Some(recorded) = &mut self.recorded {
            let bindings = self
                .bindings
                .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
            let rebind = Rebinding {
                budget: self.budget,
                bindings,
                module: module.0 as usize,
                observer: None,
            };
            self.budget.nodes(2)?;
            let record = retire::prepare_transfer_with(self.budget, 2)?;
            let copied = rebind.diagnostic_transferred(diagnostic.as_ref())?;
            recorded.push(
                self.budget,
                record.create(|| (module, copied.into_inner()))?,
            )?;
        }
        self.outputs.push(self.budget, module, diagnostic)?;
        self.workspace.diagnostic_logged(self.budget, module)
    }

    fn discard_diagnostics(&mut self, mark: usize) -> Result<(), CompilerError> {
        while self.workspace.diagnostic_log_len() > mark {
            let Some(module) = self.workspace.diagnostic_log_pop(self.budget)? else {
                return Err(self.budget.stop_error(CompilerError::Invalidated));
            };
            self.outputs.pop(self.budget, module)?;
            if let Some(recorded) = &mut self.recorded {
                recorded.pop_retired_scratch(self.budget)?.into_inner();
            }
        }
        Ok(())
    }

    fn name_value(
        &mut self,
        module: ModuleId,
        expr: ExprId,
        env: EnvId,
    ) -> Result<ValueId, CompilerError> {
        self.budget.lookup(4)?;
        match self.tables(module).name_resolutions.get(&expr) {
            Some(NameRes::Local(slot)) => {
                match self.workspace.env_local(self.budget, env, *slot)? {
                    Some(value) => Ok(value),
                    None => self.channel_result_or_default(module, expr),
                }
            }
            Some(NameRes::Capture(index)) => {
                match self.workspace.env_capture(self.budget, env, *index)? {
                    Some(value) => Ok(value),
                    None => self.channel_result_or_default(module, expr),
                }
            }
            _ => self.channel_result_or_default(module, expr),
        }
    }

    fn assign_place(
        &mut self,
        module: ModuleId,
        expr: ExprId,
        value: ValueId,
        env: &mut EnvId,
    ) -> Result<bool, CompilerError> {
        self.assign_place_at(module, expr, None, value, env)
    }

    fn assign_place_at(
        &mut self,
        module: ModuleId,
        expr: ExprId,
        path: PathId,
        mut value: ValueId,
        env: &mut EnvId,
    ) -> Result<bool, CompilerError> {
        let Some((root, path)) = self.assignment_place(module, expr, path, &mut value)? else {
            return Ok(false);
        };
        let base = match root {
            EnvPlace::Local(slot) => self.workspace.env_local(self.budget, *env, slot)?.flatten(),
            EnvPlace::Capture(index) => self
                .workspace
                .env_capture(self.budget, *env, index)?
                .flatten(),
        };
        let updated = self
            .workspace
            .value_replace(self.budget, base, path, value)?;
        *env = match root {
            EnvPlace::Local(slot) => {
                self.workspace
                    .env_set_local_value(self.budget, *env, slot, updated)?
            }
            EnvPlace::Capture(index) => {
                self.workspace
                    .env_set_capture_value(self.budget, *env, index, updated)?
            }
        };
        Ok(true)
    }

    fn index_key(&self, module: ModuleId, expr: ExprId) -> IndexKey<'budget> {
        match &self.ast(module).expr(expr).kind {
            ExprKind::Int(value) => IndexKey::Int(*value),
            ExprKind::Bool(value) => IndexKey::Bool(*value),
            ExprKind::Str(parts) if parts.len() == 1 => match &parts[0] {
                ast::StrPart::Text(value) => IndexKey::Str(value),
                ast::StrPart::Hole { .. } => IndexKey::Any,
            },
            _ => IndexKey::Any,
        }
    }

    fn variant_projection(
        &self,
        enum_id: EnumId,
        name: &str,
    ) -> Result<Projection<'budget>, CompilerError> {
        for (index, (candidate, _)) in self.world.enum_info(enum_id).variants.iter().enumerate() {
            self.budget.work(1)?;
            if text_cmp(self.budget, candidate, name)? == Ordering::Equal {
                let index = u32::try_from(index).map_err(|_| self.budget.overflow_error())?;
                self.budget.poll()?;
                return Ok(Projection::Variant(index));
            }
        }
        Err(self.budget.stop_error(CompilerError::Invalidated))
    }

    fn option_variant(&self, name: &str) -> Result<Projection<'budget>, CompilerError> {
        self.variant_projection(self.world.option, name)
    }

    fn result_variant(&self, name: &str) -> Result<Projection<'budget>, CompilerError> {
        self.variant_projection(self.world.result, name)
    }

    fn variant_payload(
        &mut self,
        value: ValueId,
        variant: Projection<'budget>,
    ) -> Result<ValueId, CompilerError> {
        let value = self
            .workspace
            .value_projected(self.budget, value, variant)?;
        self.workspace
            .value_projected(self.budget, value, Projection::Field(0))
    }

    fn wrap_err(&mut self, value: ValueId) -> Result<ValueId, CompilerError> {
        let value = self
            .workspace
            .value_prefixed(self.budget, value, Projection::Field(0))?;
        let projection = self.result_variant("Err")?;
        self.workspace
            .value_prefixed(self.budget, value, projection)
    }

    fn actual_or_unknown(
        &mut self,
        actuals: ValueListId,
        index: usize,
    ) -> Result<ValueId, CompilerError> {
        match self.workspace.value_list_get(self.budget, actuals, index)? {
            Some(value) => Ok(value),
            None => self.workspace.value_unknown(self.budget),
        }
    }

    fn actual_or_none(&self, actuals: ValueListId, index: usize) -> Result<ValueId, CompilerError> {
        Ok(self
            .workspace
            .value_list_get(self.budget, actuals, index)?
            .flatten())
    }

    fn wrap_option(&mut self, value: ValueId) -> Result<ValueId, CompilerError> {
        let value = self
            .workspace
            .value_prefixed(self.budget, value, Projection::Field(0))?;
        let projection = self.option_variant("Some")?;
        self.workspace
            .value_prefixed(self.budget, value, projection)
    }

    fn closure_captures(
        &mut self,
        module: ModuleId,
        closure: ExprId,
        parent: EnvId,
    ) -> Result<BindingBatch, CompilerError> {
        let mut captures = BindingBatch::new(self.budget)?;
        let built = (|| {
            self.budget.lookup(4)?;
            if let Some(info) = self.tables(module).closures.get(&closure) {
                for source in &info.captures {
                    self.budget.work(1)?;
                    let (value, callable) = match source {
                        CaptureSource::Local(slot) => {
                            self.workspace.env_local_parts(self.budget, parent, *slot)?
                        }
                        CaptureSource::Capture(index) => self
                            .workspace
                            .env_capture_parts(self.budget, parent, *index)?
                            .unwrap_or((None, None)),
                    };
                    captures.push_capture(self.budget, value, callable)?;
                }
            }
            Ok(())
        })();
        match built {
            Ok(()) => Ok(captures),
            Err(error) => Err(retire::reject_owner(self.budget, captures, error)),
        }
    }

    fn closure_env(
        &mut self,
        module: ModuleId,
        closure: ExprId,
        parent: EnvId,
    ) -> Result<EnvId, CompilerError> {
        let captures = self.closure_captures(module, closure, parent)?;
        self.workspace.env_from_capture_build(self.budget, captures)
    }

    fn callable_value(
        &mut self,
        module: ModuleId,
        expr: ExprId,
        env: EnvId,
    ) -> Result<CallableValueId, CompilerError> {
        if !self.expr_is_callable(module, expr)? {
            self.budget.work(1)?;
            self.budget.poll()?;
            return Ok(None);
        }
        match &self.ast(module).expr(expr).kind {
            ExprKind::Closure { .. } => {
                let captures = self.closure_captures(module, expr, env)?;
                self.workspace
                    .callable_closure(self.budget, module, expr, captures)
            }
            ExprKind::Name(_) => {
                self.budget.lookup(4)?;
                match self.tables(module).name_resolutions.get(&expr) {
                    Some(NameRes::Fn(id)) => self
                        .workspace
                        .callable_single(self.budget, CallableTarget::Named(*id)),
                    Some(NameRes::Builtin(id)) => self
                        .workspace
                        .callable_single(self.budget, CallableTarget::Builtin(*id)),
                    Some(NameRes::Local(slot)) => {
                        match self.workspace.env_local_callable(self.budget, env, *slot)? {
                            Some(value) => Ok(value),
                            None => self.workspace.callable_unknown(self.budget),
                        }
                    }
                    Some(NameRes::Capture(index)) => {
                        match self
                            .workspace
                            .env_capture_callable(self.budget, env, *index)?
                        {
                            Some(value) => Ok(value),
                            None => self.workspace.callable_unknown(self.budget),
                        }
                    }
                    _ => self.workspace.callable_unknown(self.budget),
                }
            }
            _ => self.workspace.callable_unknown(self.budget),
        }
    }

    fn bind_callable_pattern(
        &mut self,
        module: ModuleId,
        pat: PatId,
        value: CallableValueId,
        env: EnvId,
    ) -> Result<EnvId, CompilerError> {
        self.budget.lookup(4)?;
        if let Some(PatRes::Binding(slot)) = self.tables(module).pattern_resolutions.get(&pat)
            && self.pattern_is_callable(module, pat)?
        {
            return self
                .workspace
                .env_set_local_callable(self.budget, env, *slot, value);
        }
        self.budget.work(1)?;
        self.budget.poll()?;
        Ok(env)
    }

    fn expr_may_hold_channel(
        &mut self,
        module: ModuleId,
        expr: ExprId,
    ) -> Result<bool, CompilerError> {
        self.budget.lookup(4)?;
        match self.tables(module).expr_tys.get(&expr) {
            Some(ty) => self.ty_may_hold_channel(ty),
            None => Ok(false),
        }
    }

    fn ty_may_hold_channel(&mut self, ty: &Ty) -> Result<bool, CompilerError> {
        shapes::may_hold(self.budget, self.workspace, ty)
    }

    fn expr_is_callable(&self, module: ModuleId, expr: ExprId) -> Result<bool, CompilerError> {
        self.budget.lookup(4)?;
        Ok(matches!(
            self.tables(module).expr_tys.get(&expr),
            Some(Ty::Fn(..))
        ))
    }

    fn pattern_is_callable(&self, module: ModuleId, pat: PatId) -> Result<bool, CompilerError> {
        self.budget.lookup(4)?;
        Ok(matches!(
            self.tables(module).pat_tys.get(&pat),
            Some(Ty::Fn(..))
        ))
    }

    fn channel_result_or_default(
        &mut self,
        module: ModuleId,
        expr: ExprId,
    ) -> Result<ValueId, CompilerError> {
        if self.expr_may_hold_channel(module, expr)? {
            self.workspace.value_unknown(self.budget)
        } else {
            Ok(None)
        }
    }
}

pub(super) struct DeterminismReads {
    pub(super) bodies: OrderedSet<FnId>,
    pub(super) effects: OrderedSet<FnId>,
    pub(super) reach_true: OrderedSet<FnId>,
    pub(super) reach_false: OrderedSet<FnId>,
    pub(super) names_sites: bool,
}

impl DeterminismReads {
    fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.nodes(1)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let bodies = OrderedSet::new_in(budget)?;
        let effects = OrderedSet::new_in(budget)?;
        let reach_true = OrderedSet::new_in(budget)?;
        let reach_false = OrderedSet::new_in(budget)?;
        Ok(owner
            .create(|| Self {
                bodies,
                effects,
                reach_true,
                reach_false,
                names_sites: false,
            })
            .into_inner())
    }

    fn rebound(&self, rebind: &Rebinding<'_>) -> Result<Self, CompilerError> {
        let mut copied = Self::new(rebind.budget)?;
        copied.names_sites = self.names_sites;
        for (source, target) in [
            (&self.bodies, &mut copied.bodies),
            (&self.effects, &mut copied.effects),
            (&self.reach_true, &mut copied.reach_true),
            (&self.reach_false, &mut copied.reach_false),
        ] {
            for id in source {
                rebind.budget.work(1)?;
                target.insert_in(rebind.budget, rebind.function_id(*id)?)?;
            }
        }
        rebind.budget.poll()?;
        Ok(copied)
    }
}

impl Retirement for DeterminismReads {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(
            budget,
            [
                &self.bodies,
                &self.effects,
                &self.reach_true,
                &self.reach_false,
            ],
        )
    }
}

pub(super) struct BodyDiagnostics {
    diagnostics: TransferredVec<(ModuleId, Diagnostic)>,
    pub(super) reads: DeterminismReads,
}

impl BodyDiagnostics {
    pub(super) fn rebound(&self, rebind: &Rebinding<'_>) -> Result<Self, CompilerError> {
        let reads = self.reads.rebound(rebind)?;
        let mut diagnostics = TransferredVec::new(rebind.budget)?;
        for (module, diagnostic) in self.diagnostics.as_slice() {
            rebind.budget.work(1)?;
            rebind.budget.nodes(2)?;
            let record = retire::prepare_transfer_with(rebind.budget, 2)?;
            let local = Rebinding {
                budget: rebind.budget,
                bindings: rebind.bindings,
                module: module.0 as usize,
                observer: rebind.observer,
            };
            let copied = local.diagnostic_transferred(diagnostic)?;
            let module = local.module_id(*module)?;
            diagnostics.push(
                rebind.budget,
                record.create(|| (module, copied.into_inner()))?,
            )?;
        }
        Self::new(rebind.budget, diagnostics, reads)
    }

    fn new(
        budget: &dyn Budget,
        diagnostics: TransferredVec<(ModuleId, Diagnostic)>,
        reads: DeterminismReads,
    ) -> Result<Self, CompilerError> {
        budget.nodes(1)?;
        Ok(RetirementPermit::new(budget, 1)?
            .create(|| Self { diagnostics, reads })
            .into_inner())
    }
}

impl Retirement for BodyDiagnostics {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.diagnostics as &dyn Retirement, &self.reads])
    }
}

pub(super) struct ReachResult {
    local: bool,
    calls: OrderedSet<FnId>,
}

impl ReachResult {
    pub(super) fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.nodes(2)?;
        let owner = RetirementPermit::new(budget, 2)?;
        let calls = OrderedSet::new_in(budget)?;
        Ok(owner
            .create(|| Self {
                local: false,
                calls,
            })
            .into_inner())
    }

    pub(super) fn rebound(&self, rebind: &Rebinding<'_>) -> Result<Self, CompilerError> {
        let mut rebound = Self::new(rebind.budget)?;
        rebound.local = self.local;
        for callee in &self.calls {
            rebind.budget.work(1)?;
            rebound
                .calls
                .insert_in(rebind.budget, rebind.function_id(*callee)?)?;
        }
        rebind.budget.poll()?;
        Ok(rebound)
    }
}

impl Retirement for ReachResult {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.local as &dyn Retirement, &self.calls])
    }
}

pub(super) fn check(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &mut [ModuleTables],
    table_storage: &[TableStorage],
    effects: &EffectAnalysis,
    mut pass: Option<&mut AnalysisPass<'_>>,
) -> Result<(), CompilerError> {
    let mut outputs = Outputs::new(budget, tables.len())?;
    let mut workspace = match Workspace::new(budget) {
        Ok(workspace) => workspace,
        Err(error) => return Err(outputs.reject(budget, error)),
    };
    let result = (|| {
        shapes::solve(budget, world, &mut workspace, pass.as_deref_mut())?;
        deterministic_reach(
            budget,
            world,
            modules,
            tables,
            &mut workspace,
            pass.as_deref_mut(),
        )?;
        let mut checker = Checker {
            budget,
            world,
            modules,
            tables,
            effects,
            workspace: &mut workspace,
            outputs: &mut outputs,
            reads: None,
            recorded: None,
            bindings: pass.as_deref().map(|pass| pass.context.bindings),
        };
        checker.scan_reusing(pass)
    })();
    match retire::finish(budget, workspace, result) {
        Ok(()) => outputs.publish(budget, tables, table_storage),
        Err(error) => Err(outputs.reject(budget, error)),
    }
}

#[cfg(test)]
mod tests;
