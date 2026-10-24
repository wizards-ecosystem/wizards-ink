use std::{cmp::Ordering, fmt};

use crate::ast::{self, ExprId, ExprKind, PatId, StmtKind};
use crate::check::effect_check::EffectAnalysis;
use crate::check::infer::{PreparedDiagnosticCapacity, TableStorage};
use crate::check::transaction::retire::Retirement;
use crate::check::transaction::{TransferredVec, retire};
use crate::check::types::{BuiltinId, FnId, ModuleId, Ty};
use crate::check::world::{self, World};
use crate::check::{
    ArgSource, CallTarget, CaptureSource, IndexKind, ModuleTables, NameRes, PatRes,
};
use crate::compiler_control::CompilerError;
use crate::compiler_control::diagnostics as controlled_diagnostics;
use crate::compiler_control::materialize::{self, Budget, RetirementPermit};
use crate::diagnostics::{Applicability, Diagnostic, Severity};
use crate::span::Span;

mod builtins;
mod callables;
mod calls;
mod cleanup;
mod driver;
mod expressions;
mod maps;
mod retirement;
mod shapes;
mod statements;
mod storage;
mod structure;

use shapes::ChannelShapes;
use storage::*;
use structure::{BoundType, bind_type_arg, ty_mentions_any_param};

#[cfg(test)]
mod tests;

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

#[allow(clippy::too_many_arguments)]
pub(in crate::check) fn check_reusing(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &mut [ModuleTables],
    table_storage: &[TableStorage],
    effects: &EffectAnalysis,
    mut pass: Option<&mut crate::check::definitions::globals::ReachPass<'_>>,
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

struct Outputs {
    modules: Vec<ModuleOutput>,
    capacity: u64,
}

struct ModuleOutput {
    diagnostics: TransferredVec<Diagnostic>,
    prepared: PreparedOutput,
}

#[derive(Clone, Copy)]
struct PreparedOutput {
    target_len: usize,
    capacity: PreparedDiagnosticCapacity,
}

impl Retirement for PreparedOutput {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.target_len, &self.capacity])
    }
}

struct OutputsShell;

impl Retirement for OutputsShell {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(2)?;
        Ok(2)
    }
}

const PREPARED_OUTPUT_RETIREMENT: u64 = 5;
const OUTPUTS_SHELL_RETIREMENT: u64 = 2;

impl Outputs {
    fn new(budget: &dyn Budget, count: usize) -> Result<Self, CompilerError> {
        budget.work(1)?;
        budget.nodes(1)?;
        let permit = RetirementPermit::new(budget, OUTPUTS_SHELL_RETIREMENT)?;
        let mut output = permit
            .create(|| Self {
                modules: Vec::new(),
                capacity: 0,
            })
            .into_inner();
        if count != 0
            && let Err(error) =
                materialize::reserve_vec(budget, &mut output.modules, &mut output.capacity, count)
        {
            return Err(output.reject(budget, error));
        }
        for _ in 0..count {
            if let Err(error) = budget.nodes(1) {
                return Err(output.reject(budget, error));
            }
            let prepared = match RetirementPermit::new(budget, PREPARED_OUTPUT_RETIREMENT) {
                Ok(permit) => permit,
                Err(error) => return Err(output.reject(budget, error)),
            };
            let diagnostics = match TransferredVec::new(budget) {
                Ok(diagnostics) => diagnostics,
                Err(error) => return Err(output.reject(budget, error)),
            };
            output.modules.push(
                prepared
                    .create(|| ModuleOutput {
                        diagnostics,
                        prepared: PreparedOutput {
                            target_len: 0,
                            capacity: PreparedDiagnosticCapacity::EMPTY,
                        },
                    })
                    .into_inner(),
            );
        }
        Ok(output)
    }

    fn push(
        &mut self,
        budget: &dyn Budget,
        module: ModuleId,
        diagnostic: retire::Transferred<Diagnostic>,
    ) -> Result<(), CompilerError> {
        let Some(index) = (module.0 as usize).checked_sub(world::STD_MODULES) else {
            return diagnostic
                .finish_in(budget, Err(budget.stop_error(CompilerError::Invalidated)));
        };
        let Some(output) = self.modules.get_mut(index) else {
            return diagnostic
                .finish_in(budget, Err(budget.stop_error(CompilerError::Invalidated)));
        };
        output.diagnostics.push(budget, diagnostic)
    }

    fn pop(&mut self, budget: &dyn Budget, module: ModuleId) -> Result<(), CompilerError> {
        let output = (module.0 as usize)
            .checked_sub(world::STD_MODULES)
            .and_then(|index| self.modules.get_mut(index))
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        output.diagnostics.pop_retired_scratch(budget)?.into_inner();
        Ok(())
    }

    fn extend(
        &mut self,
        budget: &dyn Budget,
        result: BodyDiagnostics,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        budget.poll()?;
        let BodyDiagnostics { diagnostics, reads } = result;
        retire::finish(budget, reads, Ok(()))?;
        budget.work(1)?;
        for (module, diagnostic) in diagnostics.finish().into_inner() {
            budget.work(3)?;
            self.push(budget, module, retire::Transferred::from_owned(diagnostic))?;
        }
        Ok(())
    }

    fn reject(self, budget: &dyn Budget, mut error: CompilerError) -> CompilerError {
        error = retire::reject_owner(budget, OutputsShell, error);
        for output in self.modules {
            error = output.diagnostics.finish().reject_in(budget, error);
            error = retire::reject_owner(budget, output.prepared, error);
        }
        error
    }

    fn publish(
        mut self,
        budget: &dyn Budget,
        tables: &mut [ModuleTables],
        storage: &[TableStorage],
    ) -> Result<(), CompilerError> {
        let prepared = (|| {
            if self.modules.len() != tables.len() || tables.len() != storage.len() {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
            let mut diagnostic_count = 0_u64;
            for index in 0..self.modules.len() {
                budget.work(1)?;
                let output = &mut self.modules[index];
                let table = &mut tables[index];
                let additional = output.diagnostics.as_slice().len();
                diagnostic_count = diagnostic_count
                    .checked_add(u64::try_from(additional).map_err(|_| budget.overflow_error())?)
                    .ok_or_else(|| budget.overflow_error())?;
                let target_len = table.diagnostics.len();
                let capacity = storage[index].prepare_diagnostic_capacity(
                    budget,
                    &mut table.diagnostics,
                    additional,
                )?;
                output.prepared = PreparedOutput {
                    target_len,
                    capacity,
                };
            }
            let modules = u64::try_from(self.modules.len()).map_err(|_| budget.overflow_error())?;
            let retirement = modules
                .checked_mul(PREPARED_OUTPUT_RETIREMENT + 1)
                .and_then(|work| work.checked_add(OUTPUTS_SHELL_RETIREMENT))
                .ok_or_else(|| budget.overflow_error())?;
            budget.work(
                retirement
                    .checked_add(diagnostic_count)
                    .ok_or_else(|| budget.overflow_error())?,
            )?;
            budget.poll()
        })();
        if let Err(error) = prepared {
            return Err(self.reject(budget, error));
        }

        for (index, output) in self.modules.into_iter().enumerate() {
            let table = &mut tables[index];
            assert_eq!(
                table.diagnostics.len(),
                output.prepared.target_len,
                "changed prepared determinism diagnostic target",
            );
            storage[index].commit_diagnostic_capacity(output.prepared.capacity);
            let diagnostics = output.diagnostics.finish().into_inner();
            debug_assert!(
                table.diagnostics.capacity() - table.diagnostics.len() >= diagnostics.len()
            );
            table.diagnostics.extend(diagnostics);
        }
        Ok(())
    }
}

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

/// Walks of one loop body before its channel facts are widened to unknown.
const LOOP_TURNS: u32 = 8;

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

struct Checker<'a, 'work> {
    budget: &'a dyn Budget,
    world: &'a World,
    modules: &'a [(String, &'a ast::Module)],
    tables: &'a [ModuleTables],
    effects: &'a EffectAnalysis,
    workspace: &'work mut Workspace<'a>,
    outputs: &'work mut Outputs,
    reads: Option<DeterminismReads>,
    recorded: Option<TransferredVec<(ModuleId, Diagnostic)>>,
    bindings: Option<&'a crate::check::definitions::rebind::Bindings>,
}

impl<'a> Checker<'a, '_> {
    fn ast(&self, module: ModuleId) -> &'a ast::Module {
        self.modules[module.0 as usize - world::STD_MODULES].1
    }

    fn tables(&self, module: ModuleId) -> &'a ModuleTables {
        &self.tables[module.0 as usize - world::STD_MODULES]
    }

    #[cfg(test)]
    fn scan(&mut self) -> Result<(), CompilerError> {
        self.scan_reusing(None)
    }

    fn scan_reusing(
        &mut self,
        mut pass: Option<&mut crate::check::definitions::globals::ReachPass<'_>>,
    ) -> Result<(), CompilerError> {
        for index in 0..self.world.fns.len() {
            self.budget.work(1)?;
            self.budget.poll()?;
            let id = FnId(u32::try_from(index).map_err(|_| self.budget.overflow_error())?);
            self.scan_definition(crate::check::linear::Definition::Function(id), &mut pass)?;
        }
        for index in 0..self.world.tests.len() {
            self.budget.work(1)?;
            self.budget.poll()?;
            self.scan_definition(crate::check::linear::Definition::Test(index), &mut pass)?;
        }
        self.budget.poll()
    }

    fn scan_definition(
        &mut self,
        definition: crate::check::linear::Definition,
        pass: &mut Option<&mut crate::check::definitions::globals::ReachPass<'_>>,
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
            crate::check::linear::Definition::Function(id) => self.scan_function(id)?,
            crate::check::linear::Definition::Test(index) => self.scan_test(index)?,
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
            let rebind = crate::check::definitions::rebind::Rebinding {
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

    fn add_label(
        &self,
        diagnostic: retire::Transferred<Diagnostic>,
        module: ModuleId,
        site: Site,
        message: fmt::Arguments<'_>,
    ) -> Result<retire::Transferred<Diagnostic>, CompilerError> {
        if site.module != module.0 {
            self.budget.work(1)?;
            self.budget.poll()?;
            return Ok(diagnostic);
        }
        let mut capacity = 0;
        diagnostic.try_continue(self.budget, |diagnostic| {
            controlled_diagnostics::push_label(
                self.budget,
                diagnostic,
                &mut capacity,
                site.span(),
                message,
            )
        })
    }

    fn report(&mut self, mut facts: ScopeFacts) -> Result<(), CompilerError> {
        self.workspace.canonicalize_facts(self.budget, &mut facts)?;
        let mut plural = None;
        for index in 0..facts.drivers.len {
            self.budget.work(1)?;
            let fact = self.workspace.driver_fact(facts, index);
            if matches!(fact.owner, Owner::SpawnMany { .. }) {
                plural = Some(fact);
                break;
            }
        }
        if let Some(fact) = plural {
            let owner = OwnerName {
                world: self.world,
                owner: fact.owner,
            };
            let diagnostic = retire::diagnostic(
                self.budget,
                Severity::Error,
                "nondeterministic-driver",
                facts.scope.span(),
                format_args!("runtime-driver operations belong to {owner}, one task per turn"),
            )?;
            let diagnostic = self.add_label(
                diagnostic,
                facts.module,
                fact.operation,
                format_args!("each turn's task crosses the runtime driver here"),
            )?;
            self.push_diagnostic(facts.module, diagnostic)?;
        } else if facts.drivers.len > 1 {
            let first = self.workspace.driver_fact(facts, 0);
            let second = self.workspace.driver_fact(facts, 1);
            let first_owner = OwnerName {
                world: self.world,
                owner: first.owner,
            };
            let second_owner = OwnerName {
                world: self.world,
                owner: second.owner,
            };
            let diagnostic = retire::diagnostic(
                self.budget,
                Severity::Error,
                "nondeterministic-driver",
                facts.scope.span(),
                format_args!(
                    "runtime-driver operations belong to both {first_owner} and {second_owner}"
                ),
            )?;
            let diagnostic = self.add_label(
                diagnostic,
                facts.module,
                first.operation,
                format_args!("the first task owner crosses the runtime driver here"),
            )?;
            let diagnostic = self.add_label(
                diagnostic,
                facts.module,
                second.operation,
                format_args!("the second task owner crosses the runtime driver here"),
            )?;
            self.push_diagnostic(facts.module, diagnostic)?;
        }

        let mut index = 0;
        while index < facts.channels.len {
            self.budget.work(1)?;
            let first = self.workspace.channel_fact(facts, index);
            let mut end = index
                .checked_add(1)
                .ok_or_else(|| self.budget.overflow_error())?;
            while end < facts.channels.len {
                self.budget.work(1)?;
                let next = self.workspace.channel_fact(facts, end);
                if self
                    .workspace
                    .channel_cmp(self.budget, first.channel, next.channel)?
                    != std::cmp::Ordering::Equal
                    || first.send != next.send
                {
                    break;
                }
                end += 1;
            }
            self.report_channel_role(facts, first.channel, first.send, index, end)?;
            index = end;
        }
        self.report_retirements(facts)?;

        for (kind, code, message, label) in [
            (
                UnknownKind::Channel,
                "deterministic-channel-unknown",
                "the checker cannot prove which channel identity this operation uses",
                "the channel identity becomes unknown here",
            ),
            (
                UnknownKind::Call,
                "deterministic-owner-unknown",
                "a call through a structural function value hides its task ownership",
                "the unknown call is here",
            ),
            (
                UnknownKind::Cleanup,
                "deterministic-cleanup-unknown",
                "the checker cannot resolve this generic value's implicit cleanup",
                "the unresolved cleanup leaves this scope here",
            ),
        ] {
            self.budget.work(1)?;
            let mut found = None;
            for index in 0..facts.unknown.len {
                self.budget.work(1)?;
                let fact = self.workspace.unknown_fact(facts, index);
                if fact.kind == kind {
                    found = Some(fact.site);
                    break;
                }
            }
            if let Some(site) = found {
                let diagnostic = retire::diagnostic(
                    self.budget,
                    Severity::Error,
                    code,
                    facts.scope.span(),
                    format_args!("{message}"),
                )?;
                let diagnostic =
                    self.add_label(diagnostic, facts.module, site, format_args!("{label}"))?;
                self.push_diagnostic(facts.module, diagnostic)?;
            }
        }
        self.budget.poll()
    }

    fn report_channel_role(
        &mut self,
        facts: ScopeFacts,
        channel: ChannelId,
        send: bool,
        start: usize,
        end: usize,
    ) -> Result<(), CompilerError> {
        let role = if send { "send or close" } else { "receive" };
        let mut plural = None;
        for index in start..end {
            self.budget.work(1)?;
            let fact = self.workspace.channel_fact(facts, index);
            if let Owner::SpawnMany { of, .. } = fact.owner
                && !self.workspace.loop_fresh(self.budget, channel, of)?
            {
                plural = Some(fact);
                break;
            }
        }
        if let Some(fact) = plural {
            let channel_name = ChannelName {
                world: self.world,
                channel,
            };
            let owner = OwnerName {
                world: self.world,
                owner: fact.owner,
            };
            let diagnostic = retire::diagnostic(
                self.budget,
                Severity::Error,
                "nondeterministic-channel",
                facts.scope.span(),
                format_args!(
                    "{channel_name} has {role} operations from {owner}, one task per turn"
                ),
            )?;
            let diagnostic = self.add_label(
                diagnostic,
                facts.module,
                fact.operation,
                format_args!("each turn's task performs the {role} here"),
            )?;
            self.push_diagnostic(facts.module, diagnostic)?;
            return Ok(());
        }
        if end
            .checked_sub(start)
            .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?
            < 2
        {
            return Ok(());
        }
        let first = self.workspace.channel_fact(facts, start);
        let second = self.workspace.channel_fact(facts, start + 1);
        let channel_name = ChannelName {
            world: self.world,
            channel,
        };
        let first_owner = OwnerName {
            world: self.world,
            owner: first.owner,
        };
        let second_owner = OwnerName {
            world: self.world,
            owner: second.owner,
        };
        let diagnostic = retire::diagnostic(
            self.budget,
            Severity::Error,
            "nondeterministic-channel",
            facts.scope.span(),
            format_args!(
                "{channel_name} has two {role} task owners: {first_owner} and {second_owner}"
            ),
        )?;
        let diagnostic = self.add_label(
            diagnostic,
            facts.module,
            first.operation,
            format_args!("the first {role} owner operates here"),
        )?;
        let diagnostic = self.add_label(
            diagnostic,
            facts.module,
            second.operation,
            format_args!("the second {role} owner operates here"),
        )?;
        self.push_diagnostic(facts.module, diagnostic)
    }

    fn check_channel_aliasing(
        &mut self,
        module: ModuleId,
        call: ExprId,
        callee: FnId,
        actuals: ValueListId,
    ) -> Result<(), CompilerError> {
        let count = self.workspace.value_list_len(actuals);
        let mut aliased = false;
        'outer: for left_index in 0..count {
            self.budget.work(1)?;
            let left = self
                .workspace
                .value_list_get(self.budget, actuals, left_index)?
                .flatten();
            for (left_path, left_id) in self.workspace.value_known_entries(left) {
                for right_index in left_index..count {
                    self.budget.work(1)?;
                    let right = self
                        .workspace
                        .value_list_get(self.budget, actuals, right_index)?
                        .flatten();
                    for (right_path, right_id) in self.workspace.value_known_entries(right) {
                        self.budget.work(1)?;
                        if self.workspace.channel_cmp(self.budget, left_id, right_id)?
                            != std::cmp::Ordering::Equal
                        {
                            continue;
                        }
                        if left_index != right_index
                            || (!self.workspace.path_starts_with(
                                self.budget,
                                left_path,
                                right_path,
                            )? && !self.workspace.path_starts_with(
                                self.budget,
                                right_path,
                                left_path,
                            )?)
                        {
                            aliased = true;
                            break 'outer;
                        }
                    }
                }
            }
        }
        if !aliased {
            return Ok(());
        }
        let span = self.ast(module).expr(call).span;
        let name = &self.world.fn_info(callee).name;
        let diagnostic = retire::diagnostic(
            self.budget,
            Severity::Error,
            "deterministic-channel-aliased",
            span,
            format_args!(
                "this call gives `{name}` one channel identity through two of its parameter paths, and its deterministic scope needs them distinct"
            ),
        )?;
        let edits = controlled_diagnostics::new_edits(self.budget)?;
        let mut capacity = 0;
        let diagnostic = diagnostic.try_continue(self.budget, |diagnostic| {
            controlled_diagnostics::push_fixit(
                self.budget,
                diagnostic,
                &mut capacity,
                format_args!(
                    "pass distinct channels, or restructure so one parameter carries the channel"
                ),
                edits,
                Applicability::MaybeIncorrect,
            )
        })?;
        self.push_diagnostic(module, diagnostic)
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
                    .map(|expr| self.index_key(module, expr))
                    .unwrap_or(IndexKey::Any);
                let right = self
                    .resolved_arg_expr(module, call, 2, receiver)?
                    .map(|expr| self.index_key(module, expr))
                    .unwrap_or(IndexKey::Any);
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
                    .map(|expr| self.index_key(module, expr))
                    .unwrap_or(IndexKey::Any);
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

    fn index_key(&self, module: ModuleId, expr: ExprId) -> IndexKey<'a> {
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
    ) -> Result<Projection<'a>, CompilerError> {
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

    fn option_variant(&self, name: &str) -> Result<Projection<'a>, CompilerError> {
        self.variant_projection(self.world.option, name)
    }

    fn result_variant(&self, name: &str) -> Result<Projection<'a>, CompilerError> {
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

struct SiteName<'a> {
    world: &'a World,
    site: Site,
}

impl fmt::Display for SiteName<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}@{}",
            self.world.module(ModuleId(self.site.module)).name,
            self.site.start,
        )
    }
}

struct OwnerName<'a> {
    world: &'a World,
    owner: Owner,
}

impl fmt::Display for OwnerName<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.owner {
            Owner::Scope(_) => formatter.write_str("the scope body"),
            Owner::Spawn(site) => write!(
                formatter,
                "spawn `{}`",
                SiteName {
                    world: self.world,
                    site,
                },
            ),
            Owner::SpawnMany { site, .. } => write!(
                formatter,
                "every loop turn's spawn `{}`",
                SiteName {
                    world: self.world,
                    site,
                },
            ),
        }
    }
}

struct ChannelName<'a> {
    world: &'a World,
    channel: ChannelId,
}

impl fmt::Display for ChannelName<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.channel {
            ChannelId::Created { site, .. } => write!(
                formatter,
                "channel `{}`",
                SiteName {
                    world: self.world,
                    site,
                },
            ),
            ChannelId::External { site, .. } => write!(
                formatter,
                "channel parameter `{}`",
                SiteName {
                    world: self.world,
                    site,
                },
            ),
        }
    }
}

pub(in crate::check) struct DeterminismReads {
    pub(in crate::check) bodies: crate::check::effect_check::OrderedSet<FnId>,
    pub(in crate::check) effects: crate::check::effect_check::OrderedSet<FnId>,
    pub(in crate::check) reach_true: crate::check::effect_check::OrderedSet<FnId>,
    pub(in crate::check) reach_false: crate::check::effect_check::OrderedSet<FnId>,
}

impl DeterminismReads {
    fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.nodes(1)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let bodies = crate::check::effect_check::OrderedSet::new_in(budget)?;
        let effects = crate::check::effect_check::OrderedSet::new_in(budget)?;
        let reach_true = crate::check::effect_check::OrderedSet::new_in(budget)?;
        let reach_false = crate::check::effect_check::OrderedSet::new_in(budget)?;
        Ok(owner
            .create(|| Self {
                bodies,
                effects,
                reach_true,
                reach_false,
            })
            .into_inner())
    }

    fn rebound(
        &self,
        rebind: &crate::check::definitions::rebind::Rebinding<'_>,
    ) -> Result<Self, CompilerError> {
        let mut copied = Self::new(rebind.budget)?;
        for (source, target) in [
            (&self.bodies, &mut copied.bodies),
            (&self.effects, &mut copied.effects),
            (&self.reach_true, &mut copied.reach_true),
            (&self.reach_false, &mut copied.reach_false),
        ] {
            for id in source.iter() {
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
    pub(in crate::check) fn rebound(
        &self,
        rebind: &crate::check::definitions::rebind::Rebinding<'_>,
    ) -> Result<Self, CompilerError> {
        let reads = self.reads.rebound(rebind)?;
        let mut diagnostics = TransferredVec::new(rebind.budget)?;
        for (module, diagnostic) in self.diagnostics.as_slice() {
            rebind.budget.work(1)?;
            rebind.budget.nodes(2)?;
            let record = retire::prepare_transfer_with(rebind.budget, 2)?;
            let local = crate::check::definitions::rebind::Rebinding {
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
}

impl Retirement for BodyDiagnostics {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.diagnostics as &dyn Retirement, &self.reads])
    }
}

pub(in crate::check) struct ReachResult {
    pub(in crate::check) local: bool,
    pub(in crate::check) calls: crate::check::effect_check::OrderedSet<FnId>,
}

impl ReachResult {
    pub(in crate::check) fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.nodes(2)?;
        let owner = RetirementPermit::new(budget, 2)?;
        let calls = crate::check::effect_check::OrderedSet::new_in(budget)?;
        Ok(owner
            .create(|| Self {
                local: false,
                calls,
            })
            .into_inner())
    }

    pub(in crate::check) fn rebound(
        &self,
        rebind: &crate::check::definitions::rebind::Rebinding<'_>,
    ) -> Result<Self, CompilerError> {
        let mut result = Self::new(rebind.budget)?;
        result.local = self.local;
        for callee in self.calls.iter() {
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

fn deterministic_reach(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &[ModuleTables],
    workspace: &mut Workspace<'_>,
    mut pass: Option<&mut crate::check::definitions::globals::ReachPass<'_>>,
) -> Result<(), CompilerError> {
    workspace.reach_init(budget, world.fns.len())?;
    for (caller, info) in world.fns.iter().enumerate() {
        budget.work(1)?;
        let mut collect =
            || collect_reach(budget, modules, tables, workspace, info.module, info.body);
        let result = match &mut pass {
            Some(pass) => pass.body(budget, linear_definition(caller, budget)?, collect)?,
            None => collect()?,
        };
        if result.local {
            workspace.reach_mark(budget, caller)?;
        }
        for callee in result.calls.iter() {
            budget.work(1)?;
            workspace.reach_edge(budget, caller, *callee)?;
        }
        retire::finish(budget, result, Ok(()))?;
    }
    workspace.propagate_reach(budget)
}

fn linear_definition(
    index: usize,
    budget: &dyn Budget,
) -> Result<crate::check::linear::Definition, CompilerError> {
    Ok(crate::check::linear::Definition::Function(FnId(
        u32::try_from(index).map_err(|_| budget.overflow_error())?,
    )))
}

fn collect_reach(
    budget: &dyn Budget,
    modules: &[(String, &ast::Module)],
    tables: &[ModuleTables],
    workspace: &mut Workspace<'_>,
    module: ModuleId,
    body: ExprId,
) -> Result<ReachResult, CompilerError> {
    let mut result = ReachResult::new(budget)?;
    workspace.reach_push(budget, module, body)?;
    while let Some((module, expr)) = workspace.reach_pop(budget)? {
        budget.work(1)?;
        let module_index = (module.0 as usize)
            .checked_sub(world::STD_MODULES)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let ast = modules
            .get(module_index)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?
            .1;
        let found = tables
            .get(module_index)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        match &ast.expr(expr).kind {
            ExprKind::Closure { body, .. } => {
                workspace.reach_push(budget, module, *body)?;
            }
            ExprKind::Block(block) => {
                if let Some(tail) = block.tail {
                    workspace.reach_push(budget, module, tail)?;
                }
                for stmt in block.stmts.iter().rev() {
                    budget.work(1)?;
                    match &stmt.kind {
                        StmtKind::RejectedFunction(_) => {}
                        StmtKind::Let { value, .. } | StmtKind::Assign { value, .. } => {
                            workspace.reach_push(budget, module, *value)?;
                        }
                        StmtKind::Expr(expr) => {
                            workspace.reach_push(budget, module, *expr)?;
                        }
                        StmtKind::Loop(loop_) => match loop_ {
                            ast::LoopKind::Iter { iterable, body, .. } => {
                                workspace.reach_push(budget, module, *body)?;
                                workspace.reach_push(budget, module, *iterable)?;
                            }
                            ast::LoopKind::While { condition, body } => {
                                workspace.reach_push(budget, module, *body)?;
                                workspace.reach_push(budget, module, *condition)?;
                            }
                            ast::LoopKind::Infinite { body } => {
                                workspace.reach_push(budget, module, *body)?;
                            }
                        },
                        StmtKind::Assert { cond, message } => {
                            if let Some(message) = message {
                                workspace.reach_push(budget, module, *message)?;
                            }
                            workspace.reach_push(budget, module, *cond)?;
                        }
                    }
                }
            }
            ExprKind::Str(parts) => {
                for part in parts.iter().rev() {
                    budget.work(1)?;
                    if let ast::StrPart::Hole { expr, .. } = part {
                        workspace.reach_push(budget, module, *expr)?;
                    }
                }
            }
            ExprKind::Try(base) => {
                budget.lookup(4)?;
                if let Some(call) = found.call_res.get(&expr)
                    && let CallTarget::Fn(id) = call.target
                {
                    result.calls.insert_in(budget, id)?;
                }
                workspace.reach_push(budget, module, *base)?;
            }
            ExprKind::Field { base, .. }
            | ExprKind::Unary { operand: base, .. }
            | ExprKind::Spawn(base) => {
                workspace.reach_push(budget, module, *base)?;
            }
            ExprKind::Scope {
                body,
                deterministic,
            } => {
                if *deterministic {
                    budget.work(1)?;
                    result.local = true;
                }
                workspace.reach_push(budget, module, *body)?;
            }
            ExprKind::Return(value) => {
                if let Some(value) = value {
                    workspace.reach_push(budget, module, *value)?;
                }
            }
            ExprKind::MethodCall { base, args, .. } => {
                budget.lookup(4)?;
                if let Some(call) = found.call_res.get(&expr)
                    && let CallTarget::Fn(id) = call.target
                {
                    result.calls.insert_in(budget, id)?;
                }
                for arg in args.iter().rev() {
                    budget.work(1)?;
                    workspace.reach_push(budget, module, arg.value)?;
                }
                workspace.reach_push(budget, module, *base)?;
            }
            ExprKind::Call { callee, args, .. } => {
                budget.lookup(4)?;
                if let Some(call) = found.call_res.get(&expr)
                    && let CallTarget::Fn(id) = call.target
                {
                    result.calls.insert_in(budget, id)?;
                }
                for arg in args.iter().rev() {
                    budget.work(1)?;
                    workspace.reach_push(budget, module, arg.value)?;
                }
                workspace.reach_push(budget, module, *callee)?;
            }
            ExprKind::Index { base, index } => {
                workspace.reach_push(budget, module, *index)?;
                workspace.reach_push(budget, module, *base)?;
            }
            ExprKind::Range { start, end, .. }
            | ExprKind::Binary {
                lhs: start,
                rhs: end,
                ..
            } => {
                workspace.reach_push(budget, module, *end)?;
                workspace.reach_push(budget, module, *start)?;
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                if let Some(other) = else_branch {
                    workspace.reach_push(budget, module, *other)?;
                }
                workspace.reach_push(budget, module, *then_branch)?;
                workspace.reach_push(budget, module, *cond)?;
            }
            ExprKind::Match {
                scrutinee, arms, ..
            } => {
                for arm in arms.iter().rev() {
                    budget.work(1)?;
                    workspace.reach_push(budget, module, arm.body)?;
                    if let Some(guard) = arm.guard {
                        workspace.reach_push(budget, module, guard)?;
                    }
                }
                workspace.reach_push(budget, module, *scrutinee)?;
            }
            ExprKind::Missing(items)
            | ExprKind::List(items)
            | ExprKind::Tuple(items)
            | ExprKind::Chain {
                operands: items, ..
            } => {
                for item in items.iter().rev() {
                    budget.work(1)?;
                    workspace.reach_push(budget, module, *item)?;
                }
            }
            ExprKind::MapLit(entries) => {
                for (key, value) in entries.iter().rev() {
                    budget.work(1)?;
                    workspace.reach_push(budget, module, *value)?;
                    workspace.reach_push(budget, module, *key)?;
                }
            }
            ExprKind::Hole
            | ExprKind::Break
            | ExprKind::Continue
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Name(_) => {}
        }
    }
    budget.poll()?;
    Ok(result)
}
