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

use crate::ast::{self, ExprId, ExprKind, PatId, StmtKind};
use crate::check::definitions::globals::ReachPass;
use crate::check::definitions::rebind::{Bindings, Rebinding};
use crate::check::effects::{EffectAnalysis, OrderedSet};
use crate::check::infer::TableStorage;
use crate::check::linear::Definition;
use crate::check::transaction::retire::Retirement;
use crate::check::transaction::{TransferredVec, retire};
use crate::check::types::{BuiltinId, FnId, ModuleId, Ty};
use crate::check::world::{self, World};
use crate::check::{
    ArgSource, CallTarget, CaptureSource, IndexKind, ModuleTables, NameRes, PatRes,
};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{Budget, RetirementPermit};
use crate::diagnostics::{Diagnostic, Severity};
use crate::span::Span;

use outputs::Outputs;
use reach::{deterministic_reach, function_definition};
use shapes::ChannelShapes;
use storage::*;
use structure::{BoundType, bind_type_arg, ty_mentions_any_param};

/// Walks of one loop body before its channel facts are widened to unknown.
const LOOP_TURNS: u32 = 8;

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

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
enum Owner {
    Scope(Site),
    Spawn(Site),
    SpawnMany { site: Site, of: Site },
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

    fn scan_reusing(&mut self, mut pass: Option<&mut ReachPass<'_>>) -> Result<(), CompilerError> {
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
        pass: &mut Option<&mut ReachPass<'_>>,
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
            let result = BodyDiagnostics::new(self.budget, diagnostics, reads)?;
            let result = pass.diagnostics_store(self.budget, definition, self.effects, result)?;
            retire::finish(self.budget, result, Ok(()))?;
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
        let owner = Owner::Scope(Site::new(info.module, info.span));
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
        let owner = Owner::Scope(Site::new(info.module, info.span));
        self.walk_expr(info.module, info.body, &mut env, owner, &mut state)?;
        Ok(())
    }

    fn read_body(&mut self, id: FnId) -> Result<(), CompilerError> {
        if let Some(reads) = &mut self.reads {
            reads.bodies.insert_in(self.budget, id)?;
        }
        Ok(())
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

    fn apply_builtin_mutation(
        &mut self,
        module: ModuleId,
        kind: world::Builtin,
        call: ExprId,
        receiver: Option<ExprId>,
        actuals: ValueListId,
        env: &mut EnvId,
    ) -> Result<(), CompilerError> {
        use world::Builtin as B;
        let Some(target) = self.resolved_arg_expr(module, call, 0, receiver)? else {
            return Ok(());
        };
        let mut updated = self
            .workspace
            .value_list_get(self.budget, actuals, 0)?
            .flatten();
        match kind {
            B::ListPush | B::DequePushFront | B::DequePushBack | B::SetAdd => {
                let added = self
                    .workspace
                    .value_list_get(self.budget, actuals, 1)?
                    .flatten();
                let added = self.workspace.value_prefixed(
                    self.budget,
                    added,
                    Projection::Element(IndexKey::Any),
                )?;
                updated = self.workspace.value_merge(self.budget, updated, added)?;
            }
            B::ListSwap => {
                let left = self
                    .resolved_arg_expr(module, call, 1, receiver)?
                    .map_or(IndexKey::Any, |expr| self.index_key(module, expr));
                let right = self
                    .resolved_arg_expr(module, call, 2, receiver)?
                    .map_or(IndexKey::Any, |expr| self.index_key(module, expr));
                let left_value = self.workspace.value_projected(
                    self.budget,
                    updated,
                    Projection::Element(left),
                )?;
                let right_value = self.workspace.value_projected(
                    self.budget,
                    updated,
                    Projection::Element(right),
                )?;
                let left_path =
                    self.workspace
                        .path_prepend(self.budget, Projection::Element(left), None)?;
                let right_path =
                    self.workspace
                        .path_prepend(self.budget, Projection::Element(right), None)?;
                updated =
                    self.workspace
                        .value_replace(self.budget, updated, left_path, right_value)?;
                updated =
                    self.workspace
                        .value_replace(self.budget, updated, right_path, left_value)?;
            }
            B::ListSort => {
                let all = self.workspace.value_projected(
                    self.budget,
                    updated,
                    Projection::Element(IndexKey::Any),
                )?;
                let all = self.workspace.value_prefixed(
                    self.budget,
                    all,
                    Projection::Element(IndexKey::Any),
                )?;
                updated = self.workspace.value_merge(self.budget, updated, all)?;
            }
            B::MapRemove => {
                let key = self
                    .resolved_arg_expr(module, call, 1, receiver)?
                    .map_or(IndexKey::Any, |expr| self.index_key(module, expr));
                let path =
                    self.workspace
                        .path_prepend(self.budget, Projection::Element(key), None)?;
                updated = self
                    .workspace
                    .value_replace(self.budget, updated, path, None)?;
            }
            _ => return Ok(()),
        }
        self.assign_place(module, target, updated, env)?;
        Ok(())
    }

    fn apply_named_mutations(
        &mut self,
        module: ModuleId,
        id: FnId,
        call: ExprId,
        receiver: Option<ExprId>,
        actuals: ValueListId,
        env: &mut EnvId,
    ) -> Result<(), CompilerError> {
        for (index, param) in self.world.fn_info(id).params.iter().enumerate() {
            self.budget.work(1)?;
            if !param.inout {
                continue;
            }
            let Some(target) = self.resolved_arg_expr(module, call, index, receiver)? else {
                continue;
            };
            let value = match self.workspace.value_list_get(self.budget, actuals, index)? {
                Some(value) => value,
                None if self.ty_may_hold_channel(&param.ty)? => {
                    self.workspace.value_unknown(self.budget)?
                }
                None => None,
            };
            self.assign_place(module, target, value, env)?;
        }
        self.budget.poll()
    }

    fn name_value(
        &mut self,
        module: ModuleId,
        expr: ExprId,
        env: EnvId,
    ) -> Result<ValueId, CompilerError> {
        self.budget.lookup(4)?;
        match self.tables(module).name_res.get(&expr) {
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
        mut value: ValueId,
        env: &mut EnvId,
    ) -> Result<bool, CompilerError> {
        let Some((root, path)) = self.assignment_place(module, expr, &mut value)? else {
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
        enum_id: crate::check::types::EnumId,
        name: &str,
    ) -> Result<Projection<'budget>, CompilerError> {
        for (index, (candidate, _)) in self.world.enum_info(enum_id).variants.iter().enumerate() {
            self.budget.work(1)?;
            if self.workspace.text_cmp(self.budget, candidate, name)? == Ordering::Equal {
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
        let mut captures = self.workspace.begin_captures(self.budget)?;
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
                    self.workspace
                        .push_capture(self.budget, &mut captures, value, callable)?;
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
                match self.tables(module).name_res.get(&expr) {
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
        if let Some(PatRes::Binding(slot)) = self.tables(module).pat_res.get(&pat)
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
        ChannelShapes::may_hold(self.budget, self.workspace, ty)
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

pub(in crate::check) struct DeterminismReads {
    pub(in crate::check) bodies: OrderedSet<FnId>,
    pub(in crate::check) effects: OrderedSet<FnId>,
    pub(in crate::check) reach_true: OrderedSet<FnId>,
    pub(in crate::check) reach_false: OrderedSet<FnId>,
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
            })
            .into_inner())
    }

    fn rebound(&self, rebind: &Rebinding<'_>) -> Result<Self, CompilerError> {
        let mut copied = Self::new(rebind.budget)?;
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

pub(in crate::check) struct BodyDiagnostics {
    pub(in crate::check) diagnostics: TransferredVec<(ModuleId, Diagnostic)>,
    pub(in crate::check) reads: DeterminismReads,
}

impl BodyDiagnostics {
    pub(in crate::check) fn rebound(&self, rebind: &Rebinding<'_>) -> Result<Self, CompilerError> {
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

pub(in crate::check) struct ReachResult {
    pub(in crate::check) local: bool,
    pub(in crate::check) calls: OrderedSet<FnId>,
}

impl ReachResult {
    pub(in crate::check) fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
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

    pub(in crate::check) fn rebound(&self, rebind: &Rebinding<'_>) -> Result<Self, CompilerError> {
        let mut result = Self::new(rebind.budget)?;
        result.local = self.local;
        for callee in &self.calls {
            rebind.budget.work(1)?;
            result
                .calls
                .insert_in(rebind.budget, rebind.function_id(*callee)?)?;
        }
        rebind.budget.poll()?;
        Ok(result)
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
) -> Result<(), CompilerError> {
    check_reusing(budget, world, modules, tables, table_storage, effects, None)
}

pub(in crate::check) fn check_reusing(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &mut [ModuleTables],
    table_storage: &[TableStorage],
    effects: &EffectAnalysis,
    mut pass: Option<&mut ReachPass<'_>>,
) -> Result<(), CompilerError> {
    let outputs = Outputs::new(budget, tables.len())?;
    let mut workspace = match Workspace::new(budget) {
        Ok(workspace) => workspace,
        Err(error) => return Err(outputs.reject(budget, error)),
    };
    let mut outputs = outputs;
    let result = (|| {
        ChannelShapes::solve(budget, world, &mut workspace, pass.as_deref_mut())?;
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
            bindings: pass.as_deref().map(|pass| pass.bindings),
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
