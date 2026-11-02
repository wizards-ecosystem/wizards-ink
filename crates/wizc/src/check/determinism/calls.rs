use std::cmp::Ordering;

use crate::ast::{ExprId, ExprKind, PatId};
use crate::check::effects::BehaviorFacet;
use crate::check::types::{FnId, ModuleId, Ty};
use crate::check::{ArgSource, CallTarget, PatRes, world};
use crate::compiler_control::CompilerError;

use super::driver::{CallArgs, Caller, Frame, LoopTurn, NamedCall, Traversal};
use super::storage::{
    Activation, AggregateKind, CallSummary, CallableListId, CallableValueId, EnvId, FinishedWalk,
    NamedWalk, Projection, Recursion, Segment, TypeStackId, UnknownKind, ValueId, ValueListId,
};
use super::{Checker, LOOP_TURNS, Site, WALK_LIMIT};

pub(super) struct CallParts {
    callee: Option<ExprId>,
    pub(super) receiver: Option<ExprId>,
}

#[derive(Clone, Copy)]
struct GivenArgs {
    receiver_value: ValueId,
    receiver_callable: CallableValueId,
    values: ValueListId,
    callables: CallableListId,
}

#[derive(Clone, Copy)]
struct GivenActuals {
    actuals: ValueListId,
    callable_actuals: CallableListId,
    type_args: Segment,
}

enum FirstTurn {
    Answered,
    Seeded(CallSummary, bool),
    Walk,
}

impl<'budget> Checker<'budget, '_> {
    pub(super) fn enter_call(
        &mut self,
        call: ExprId,
        receiver: Option<ExprId>,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        if let Some(receiver) = receiver {
            work.defer(self.budget, Frame::CallReceiverDone { call })?;
            work.expr(self.budget, receiver)
        } else {
            work.defer(
                self.budget,
                Frame::CallNextArg(CallArgs {
                    call,
                    index: 0,
                    receiver_value: None,
                    arg_values: ValueListId::EMPTY,
                }),
            )
        }
    }

    pub(super) fn finish_call_receiver(
        &mut self,
        call: ExprId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        work.defer(
            self.budget,
            Frame::CallNextArg(CallArgs {
                call,
                index: 0,
                receiver_value: work.value,
                arg_values: ValueListId::EMPTY,
            }),
        )
    }

    /// `base?.method(args)` runs its arguments and the call only on `Some`.
    pub(super) fn enter_optional_call(
        &mut self,
        call: ExprId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let receiver_value = self.variant_payload(work.value, self.option_variant("Some")?)?;
        let (before, diverged) = (work.env, work.diverged);
        work.defer(self.budget, Frame::MaybeDone { before, diverged })?;
        work.defer(self.budget, Frame::OptionalWrap)?;
        work.defer(
            self.budget,
            Frame::CallNextArg(CallArgs {
                call,
                index: 0,
                receiver_value,
                arg_values: ValueListId::EMPTY,
            }),
        )
    }

    pub(super) fn call_callee_and_receiver(&self, module: ModuleId, call: ExprId) -> CallParts {
        let (callee, receiver) = match &self.ast(module).expr(call).kind {
            ExprKind::Call { callee, .. } => (Some(*callee), None),
            ExprKind::MethodCall { base, .. } => (None, Some(*base)),
            _ => (None, None),
        };
        CallParts { callee, receiver }
    }

    pub(super) fn resolved_arg_expr(
        &self,
        module: ModuleId,
        call: ExprId,
        index: usize,
        receiver: Option<ExprId>,
    ) -> Result<Option<ExprId>, CompilerError> {
        Ok(match self.resolved_arg(module, call, index)? {
            Some(ArgSource::Receiver) => receiver,
            Some(ArgSource::Given(index)) => self.call_arg(module, call, index as usize),
            Some(ArgSource::Default(_)) | None => None,
        })
    }

    pub(super) fn next_call_arg(
        &mut self,
        args: CallArgs,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        if let Some(expr) = self.call_arg(work.module, args.call, args.index) {
            let index = args
                .index
                .checked_add(1)
                .ok_or_else(|| self.budget.overflow_error())?;
            work.defer(self.budget, Frame::CallArgDone(CallArgs { index, ..args }))?;
            work.expr(self.budget, expr)
        } else {
            self.resolve_call(args, 0, work)
        }
    }

    pub(super) fn finish_call_arg(
        &mut self,
        args: CallArgs,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let arg_values =
            self.workspace
                .value_list_push(self.budget, args.arg_values, work.value)?;
        work.defer(
            self.budget,
            Frame::CallNextArg(CallArgs { arg_values, ..args }),
        )
    }

    pub(super) fn finish_optional_call(
        &mut self,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        work.value = self.wrap_option(work.value)?;
        Ok(())
    }

    pub(super) fn finish_builtin_mutation(
        &mut self,
        call: ExprId,
        actuals: ValueListId,
        kind: world::Builtin,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let receiver = self.call_callee_and_receiver(work.module, call).receiver;
        self.budget.lookup(4)?;
        if self
            .tables(work.module)
            .call_resolutions
            .contains_key(&call)
        {
            self.apply_builtin_mutation(work.module, kind, call, receiver, actuals, &mut work.env)?;
        }
        Ok(())
    }

    pub(super) fn finish_named_mutations(
        &mut self,
        call: ExprId,
        function: FnId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let receiver = self.call_callee_and_receiver(work.module, call).receiver;
        self.budget.lookup(4)?;
        if self
            .tables(work.module)
            .call_resolutions
            .contains_key(&call)
        {
            self.apply_named_mutations(
                work.module,
                function,
                call,
                receiver,
                work.actuals,
                &mut work.env,
            )?;
        }
        Ok(())
    }

    pub(super) fn finish_unknown_call(
        &mut self,
        call: ExprId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        work.value = self.channel_result_or_default(work.module, call)?;
        Ok(())
    }

    pub(super) fn enter_named(
        &mut self,
        id: FnId,
        actuals: ValueListId,
        callable_actuals: CallableListId,
        type_args: Segment,
        call_site: Site,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let call = NamedCall {
            id,
            actuals,
            callable_actuals,
            type_args,
            call_site,
        };
        self.enter_named_turn(call, CallSummary::EMPTY, false, 0, work)
    }

    pub(super) fn finish_named(
        &mut self,
        call: NamedCall,
        discover: bool,
        caller: Caller,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let NamedCall { id, actuals, .. } = call;
        work.state.discover_scopes = discover;
        self.merge_returned(work)?;

        let info = self.world.fn_info(id);
        let mut post_actuals = ValueListId::EMPTY;
        for (index, param) in info.params.iter().enumerate() {
            self.budget.work(1)?;
            let value = if param.inout {
                self.inout_result(info.module, param.pattern, &param.ty, work.env)?
            } else {
                self.actual_or_none(actuals, index)?
            };
            post_actuals = self
                .workspace
                .value_list_push(self.budget, post_actuals, value)?;
        }

        let walk = self
            .workspace
            .fn_stack_walk(self.budget, work.state.active_calls)?;
        let reentered = self.workspace.fn_stack_reentered(work.state.active_calls);
        let through_covered = self
            .workspace
            .fn_stack_through_covered(work.state.active_calls);
        work.state.call_context = self.workspace.context_parent(work.state.call_context);
        work.state.type_args = self.workspace.type_stack_pop(work.state.type_args);
        work.state.active_calls = self.workspace.fn_stack_pop(work.state.active_calls);
        work.state.recursive = walk.recursive;
        work.actuals = post_actuals;
        work.restore(caller);
        let spawned = work.state.spawns != walk.spawns;
        if reentered {
            let number = walk.turn.number;
            let grown = self.grown_summary(id, walk.summary, post_actuals, number, work)?;
            if grown.is_some() || (spawned && !walk.plural) {
                self.discard_turn(walk.turn, work)?;
                let summary = grown.unwrap_or(walk.summary);
                let plural = walk.plural || spawned;
                return self.enter_named_turn(call, summary, plural, number + 1, work);
            }
        }
        self.record_finished_walk(call, walk, spawned || through_covered, work)
    }

    pub(super) fn call_type_args(
        &mut self,
        module: ModuleId,
        call: ExprId,
        type_args: TypeStackId,
    ) -> Result<Segment, CompilerError> {
        let outer = self.workspace.type_stack_top(type_args);
        let type_start = self.workspace.begin_types();
        self.budget.lookup(4)?;
        let type_count = self
            .tables(module)
            .call_type_args
            .get(&call)
            .map_or(0, Vec::len);
        for index in 0..type_count {
            self.budget.lookup(4)?;
            if let Some(ty) = self
                .tables(module)
                .call_type_args
                .get(&call)
                .and_then(|types| types.get(index))
            {
                self.budget.work(1)?;
                let ty = ty.instantiate_in(self.workspace.type_slice(outer), self.budget)?;
                self.workspace.push_type(self.budget, ty)?;
            }
        }
        self.workspace.finish_types(self.budget, type_start)
    }

    pub(super) fn note_call_crossing(
        &mut self,
        id: FnId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        if self.call_crosses(id)? {
            work.cross_suspension(self.budget)?;
        }
        Ok(())
    }

    pub(super) fn check_root_call_aliasing(
        &mut self,
        call: ExprId,
        id: FnId,
        actuals: ValueListId,
        work: &Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        if work.state.discover_scopes && work.state.call_context.is_none() && self.read_reach(id)? {
            self.check_channel_aliasing(work.module, call, id, actuals)?;
        }
        Ok(())
    }

    // A call with no known target may reach any implementation.
    pub(super) fn note_unresolved_call(
        &mut self,
        site: Site,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        work.cross_suspension(self.budget)?;
        self.note_unknown(UnknownKind::Call, site, work)
    }

    pub(super) fn note_unknown(
        &mut self,
        kind: UnknownKind,
        site: Site,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        if let Some(mut facts) = work.state.facts {
            self.workspace
                .fact_unknown(self.budget, &mut facts, kind, site)?;
            work.state.facts = Some(facts);
        }
        Ok(())
    }

    pub(super) fn defer_param_cleanups(
        &mut self,
        module: ModuleId,
        patterns: impl Iterator<Item = PatId>,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        for pattern in patterns {
            self.budget.work(1)?;
            let span = self.ast(module).pat(pattern).span;
            work.defer(self.budget, Frame::Cleanup(span))?;
        }
        Ok(())
    }

    pub(super) fn merge_returned(
        &mut self,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let returned_env = self.workspace.return_frame_env(work.state.returns);
        let (returned, parent) = self
            .workspace
            .return_frame_pop(self.budget, work.state.returns)?;
        work.state.returns = parent;
        if work.diverged {
            work.value = returned;
            if returned_env.is_some() {
                work.env = returned_env;
            }
            return Ok(());
        }
        if returned_env.is_some() {
            work.env = self
                .workspace
                .env_merge(self.budget, work.env, returned_env)?;
        }
        work.value = self
            .workspace
            .value_merge(self.budget, work.value, returned)?;
        Ok(())
    }

    pub(super) fn callable_or_unknown(
        &mut self,
        callables: CallableListId,
        index: usize,
    ) -> Result<CallableValueId, CompilerError> {
        match self
            .workspace
            .callable_list_get(self.budget, callables, index)?
        {
            Some(callable) => Ok(callable),
            None => self.workspace.callable_unknown(self.budget),
        }
    }

    /// Each closure's walk starts from its captures, so a write repeats the call until they settle.
    pub(super) fn finish_capture_writes(
        &mut self,
        args: CallArgs,
        turn: LoopTurn,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let module = work.module;
        let mut head = turn.entry;
        let mut after = work.env;
        let mut wrote = false;
        for index in 0..self.call_arg_count(module, args.call) {
            self.budget.work(1)?;
            let Some(closure) = self.call_arg(module, args.call, index) else {
                continue;
            };
            if !self.closure_may_write(module, closure)? {
                continue;
            }
            let Some(written) = self
                .workspace
                .capture_write_take(self.budget, module, closure)?
            else {
                continue;
            };
            head = self.join_capture_writes(module, closure, written, head)?;
            after = self.join_capture_writes(module, closure, written, after)?;
            wrote = true;
        }
        if !wrote {
            return Ok(());
        }
        if self.loop_settled(turn, head, work)? {
            work.env = after;
            return Ok(());
        }
        self.resolve_call(args, turn.number + 1, work)
    }

    fn resolved_arg(
        &self,
        module: ModuleId,
        call: ExprId,
        index: usize,
    ) -> Result<Option<ArgSource>, CompilerError> {
        self.budget.lookup(4)?;
        Ok(self
            .tables(module)
            .call_resolutions
            .get(&call)
            .and_then(|resolved| resolved.args.get(index))
            .copied())
    }

    fn call_arg(&self, module: ModuleId, call: ExprId, index: usize) -> Option<ExprId> {
        match &self.ast(module).expr(call).kind {
            ExprKind::Call { args, .. } | ExprKind::MethodCall { args, .. } => {
                args.get(index).map(|arg| arg.value)
            }
            _ => None,
        }
    }

    fn resolve_call(
        &mut self,
        args: CallArgs,
        turn: u32,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let module = work.module;
        let expr = args.call;
        let CallParts { callee, receiver } = self.call_callee_and_receiver(module, expr);
        let closure_writes = self.call_closure_may_write(module, expr)?;
        if closure_writes {
            let turn = self.flow_mark(turn, work);
            work.defer(self.budget, Frame::CaptureWritesDone { args, turn })?;
        }
        let given = GivenArgs {
            receiver_value: args.receiver_value,
            receiver_callable: match receiver {
                Some(receiver) => self.callable_value(module, receiver, work.env)?,
                None => None,
            },
            values: args.arg_values,
            callables: self.arg_callables(module, expr, work.env)?,
        };
        let resolved_args = self.resolved_arg_count(module, expr)?;
        let (actuals, callable_actuals) =
            self.resolved_actuals(module, expr, resolved_args, given)?;
        let type_args = self.call_type_args(module, expr, work.state.type_args)?;
        self.cross_for_callable_actuals(callable_actuals, resolved_args, work)?;

        self.budget.lookup(4)?;
        let target = self
            .tables(module)
            .call_resolutions
            .get(&expr)
            .map(|call| call.target);
        match target {
            Some(CallTarget::Builtin(id)) => {
                let kind = self.world.builtin(id).kind;
                work.defer(
                    self.budget,
                    Frame::ApplyBuiltinMutation {
                        call: expr,
                        actuals,
                        kind,
                    },
                )?;
                self.enter_builtin(expr, id, actuals, type_args, work)
            }
            Some(CallTarget::Fn(id)) => self.enter_named_call(
                expr,
                id,
                GivenActuals {
                    actuals,
                    callable_actuals,
                    type_args,
                },
                closure_writes,
                work,
            ),
            Some(CallTarget::Value) => {
                work.cross_suspension(self.budget)?;
                let callable = match callee {
                    Some(callee) => self.callable_value(module, callee, work.env)?,
                    None => self.workspace.callable_unknown(self.budget)?,
                };
                self.enter_callable(expr, callable, actuals, callable_actuals, work)
            }
            Some(CallTarget::Requirement { .. }) | None => {
                let site = Site::new(module, self.ast(module).expr(expr).span);
                self.note_unresolved_call(site, work)?;
                work.defer(self.budget, Frame::UnknownCallResult { call: expr })?;
                if target.is_none()
                    && let Some(callee) = callee
                {
                    work.expr(self.budget, callee)?;
                }
                Ok(())
            }
            Some(CallTarget::StructUpdate(_)) => {
                work.value =
                    self.struct_update_value(module, expr, args.arg_values, resolved_args)?;
                Ok(())
            }
            Some(CallTarget::StructCtor(_) | CallTarget::Variant(_, _)) => {
                let mut value =
                    self.workspace
                        .value_from_list(self.budget, actuals, AggregateKind::Fields)?;
                if let Some(CallTarget::Variant(_, variant)) = target {
                    value = self.workspace.value_prefixed(
                        self.budget,
                        value,
                        Projection::Variant(variant),
                    )?;
                }
                work.value = value;
                Ok(())
            }
        }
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

    fn enter_named_turn(
        &mut self,
        call: NamedCall,
        mut summary: CallSummary,
        mut plural: bool,
        number: u32,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let NamedCall {
            id,
            actuals,
            callable_actuals,
            type_args,
            call_site,
        } = call;
        self.read_body(id)?;
        let info = self.world.fn_info(id);
        let activation = Activation {
            owner: work.owner,
            innermost_loop: self.workspace.site_stack_top(work.state.loops),
            actuals,
            callables: callable_actuals,
            type_args,
        };
        if number == 0 {
            match self.first_turn_gate(call, activation, work)? {
                FirstTurn::Answered => return Ok(()),
                FirstTurn::Seeded(seed, seed_plural) => {
                    summary = seed;
                    plural = seed_plural;
                }
                FirstTurn::Walk => {}
            }
        }
        work.state.walks = work.state.walks.saturating_add(1);
        let turn = self.flow_mark(number, work);
        let suspensions = work.state.suspensions;
        let spawns = work.state.spawns;
        let recursive = work.state.recursive;

        work.state.call_context =
            self.workspace
                .context_push(self.budget, work.state.call_context, call_site)?;
        work.state.active_calls = self.workspace.fn_stack_push(
            self.budget,
            work.state.active_calls,
            id,
            NamedWalk {
                context: work.state.call_context,
                activation,
                suspensions,
                summary,
                plural,
                spawns,
                recursive,
                turn,
            },
        )?;
        let env = self.bind_params(id, actuals, callable_actuals, work.state.suspensions)?;
        work.state.returns = self
            .workspace
            .return_frame_push(self.budget, work.state.returns)?;
        work.state.type_args =
            self.workspace
                .type_stack_push(self.budget, work.state.type_args, type_args)?;
        if plural {
            work.state.recursive = work.state.call_context;
        }
        let discover = std::mem::replace(&mut work.state.discover_scopes, false);
        let caller = work.enter(info.module, work.owner, env);
        work.defer(
            self.budget,
            Frame::NamedDone {
                call,
                discover,
                caller,
            },
        )?;
        work.expr(self.budget, info.body)?;
        let patterns = info.params.iter().rev().map(|param| param.pattern);
        self.defer_param_cleanups(info.module, patterns, work)
    }

    fn inout_result(
        &mut self,
        module: ModuleId,
        pattern: PatId,
        ty: &Ty,
        env: EnvId,
    ) -> Result<ValueId, CompilerError> {
        self.budget.lookup(4)?;
        let bound = match self.tables(module).pattern_resolutions.get(&pattern) {
            Some(PatRes::Binding(slot)) => self.workspace.env_local(self.budget, env, *slot)?,
            _ => None,
        };
        match bound {
            Some(value) => Ok(value),
            None if self.ty_may_hold_channel(ty)? => self.workspace.value_unknown(self.budget),
            None => Ok(None),
        }
    }

    /// The summary with this walk's results joined in, if they added to it; what still grows
    /// after the last turn is unknown.
    fn grown_summary(
        &mut self,
        id: FnId,
        summary: CallSummary,
        post_actuals: ValueListId,
        number: u32,
        work: &Traversal<'budget>,
    ) -> Result<Option<CallSummary>, CompilerError> {
        let last = number + 1 >= LOOP_TURNS;
        let mut returned = self
            .workspace
            .value_merge(self.budget, summary.returned, work.value)?;
        let mut grew = !self
            .workspace
            .value_covers(self.budget, summary.returned, returned)?;
        if grew && last {
            returned = self.workspace.value_unknown(self.budget)?;
        }
        let mut inout = ValueListId::EMPTY;
        for (index, param) in self.world.fn_info(id).params.iter().enumerate() {
            self.budget.work(1)?;
            let held = self
                .workspace
                .value_list_get(self.budget, summary.inout, index)?
                .flatten();
            let mut value = held;
            if param.inout {
                let given = self.actual_or_none(post_actuals, index)?;
                value = self.workspace.value_merge(self.budget, held, given)?;
                if !self.workspace.value_covers(self.budget, held, value)? {
                    grew = true;
                    if last {
                        value = self.workspace.value_unknown(self.budget)?;
                    }
                }
            }
            inout = self.workspace.value_list_push(self.budget, inout, value)?;
        }
        Ok(grew.then_some(CallSummary { returned, inout }))
    }

    /// A walk is skipped only when the skip loses nothing: a repeat of a spawn is another task, a
    /// returned allocation is another channel, also through a covered call, and a closure writes
    /// to its creator.
    fn record_finished_walk(
        &mut self,
        call: NamedCall,
        walk: NamedWalk,
        repeats_differ: bool,
        work: &Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let result = CallSummary {
            returned: work.value,
            inout: work.actuals,
        };
        let fresh = self
            .workspace
            .summary_fresh_in(self.budget, result, walk.context)?
            || self
                .workspace
                .summary_fresh_in(self.budget, walk.summary, walk.context)?;
        let closure = self
            .workspace
            .callables_hold_closure(self.budget, call.callable_actuals)?;
        let crossings = work
            .state
            .suspensions
            .checked_sub(walk.suspensions)
            .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
        self.workspace.finished_add(
            self.budget,
            FinishedWalk {
                function: call.id,
                activation: walk.activation,
                result,
                summary: walk.summary,
                plural: walk.plural,
                crossings,
                memo: !repeats_differ && !fresh && !closure,
                seed: !fresh,
                previous: None,
            },
        )
    }

    /// Whether a call of `id` may suspend or end the task.
    fn call_crosses(&mut self, id: FnId) -> Result<bool, CompilerError> {
        self.read_summary(id)?;
        let found = &self.effects.fns[id.0 as usize];
        if found.unknown {
            return Ok(true);
        }
        self.budget.lookup(1)?;
        if found.facets.contains(BehaviorFacet::Suspend) {
            return Ok(true);
        }
        self.budget.lookup(1)?;
        Ok(found.facets.contains(BehaviorFacet::Terminate))
    }

    fn call_arg_count(&self, module: ModuleId, call: ExprId) -> usize {
        match &self.ast(module).expr(call).kind {
            ExprKind::Call { args, .. } | ExprKind::MethodCall { args, .. } => args.len(),
            _ => 0,
        }
    }

    fn call_closure_may_write(
        &mut self,
        module: ModuleId,
        call: ExprId,
    ) -> Result<bool, CompilerError> {
        for index in 0..self.call_arg_count(module, call) {
            self.budget.work(1)?;
            if let Some(arg) = self.call_arg(module, call, index)
                && self.closure_may_write(module, arg)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn arg_callables(
        &mut self,
        module: ModuleId,
        call: ExprId,
        env: EnvId,
    ) -> Result<CallableListId, CompilerError> {
        let mut arg_callables = CallableListId::EMPTY;
        for index in 0..self.call_arg_count(module, call) {
            self.budget.work(1)?;
            let arg = self
                .call_arg(module, call, index)
                .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
            let callable = self.callable_value(module, arg, env)?;
            arg_callables =
                self.workspace
                    .callable_list_push(self.budget, arg_callables, callable)?;
        }
        Ok(arg_callables)
    }

    fn resolved_arg_count(&self, module: ModuleId, call: ExprId) -> Result<usize, CompilerError> {
        self.budget.lookup(4)?;
        Ok(self
            .tables(module)
            .call_resolutions
            .get(&call)
            .map_or(0, |resolved| resolved.args.len()))
    }

    fn resolved_actuals(
        &mut self,
        module: ModuleId,
        call: ExprId,
        count: usize,
        given: GivenArgs,
    ) -> Result<(ValueListId, CallableListId), CompilerError> {
        let mut actuals = ValueListId::EMPTY;
        let mut callable_actuals = CallableListId::EMPTY;
        for index in 0..count {
            self.budget.work(1)?;
            let source = self
                .resolved_arg(module, call, index)?
                .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
            let value = match source {
                ArgSource::Receiver => given.receiver_value,
                ArgSource::Given(index) => self.actual_or_none(given.values, index as usize)?,
                ArgSource::Default(_) => None,
            };
            actuals = self
                .workspace
                .value_list_push(self.budget, actuals, value)?;

            let callable = match source {
                ArgSource::Receiver => given.receiver_callable,
                ArgSource::Given(index) => self
                    .workspace
                    .callable_list_get(self.budget, given.callables, index as usize)?
                    .flatten(),
                ArgSource::Default(_) => self.workspace.callable_unknown(self.budget)?,
            };
            callable_actuals =
                self.workspace
                    .callable_list_push(self.budget, callable_actuals, callable)?;
        }
        Ok((actuals, callable_actuals))
    }

    fn cross_for_callable_actuals(
        &mut self,
        callable_actuals: CallableListId,
        count: usize,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        for index in 0..count {
            self.budget.work(1)?;
            let callable = self
                .workspace
                .callable_list_get(self.budget, callable_actuals, index)?
                .flatten();
            let (targets, unknown) = self.workspace.callable_info(callable);
            if unknown || targets.len != 0 {
                return work.cross_suspension(self.budget);
            }
        }
        Ok(())
    }

    fn enter_named_call(
        &mut self,
        call: ExprId,
        id: FnId,
        given: GivenActuals,
        closure_writes: bool,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let module = work.module;
        let GivenActuals {
            actuals,
            callable_actuals,
            type_args,
        } = given;
        self.note_call_crossing(id, work)?;
        self.check_root_call_aliasing(call, id, actuals, work)?;
        let mutates_channels = self.mutates_channels(id)?;
        if work.state.facts.is_some()
            || closure_writes
            || self.expr_may_hold_channel(module, call)?
            || mutates_channels
        {
            work.defer(
                self.budget,
                Frame::ApplyNamedMutations { call, function: id },
            )?;
            self.enter_named(
                id,
                actuals,
                callable_actuals,
                type_args,
                Site::new(module, self.ast(module).expr(call).span),
                work,
            )
        } else {
            work.value = None;
            Ok(())
        }
    }

    fn struct_update_value(
        &mut self,
        module: ModuleId,
        call: ExprId,
        arg_values: ValueListId,
        resolved_args: usize,
    ) -> Result<ValueId, CompilerError> {
        let mut value = self.actual_or_none(arg_values, 0)?;
        for index in 0..resolved_args {
            self.budget.work(1)?;
            let Some(ArgSource::Given(given)) = self.resolved_arg(module, call, index)? else {
                continue;
            };
            if given == 0 {
                continue;
            }
            let replacement = self.actual_or_none(arg_values, given as usize)?;
            let field = u32::try_from(index).map_err(|_| self.budget.overflow_error())?;
            let path = self
                .workspace
                .path_prepend(self.budget, Projection::Field(field), None)?;
            value = self
                .workspace
                .value_replace(self.budget, value, path, replacement)?;
        }
        Ok(value)
    }

    /// What a first walk of `call` starts from, unless recursion or a finished walk answers it.
    fn first_turn_gate(
        &mut self,
        call: NamedCall,
        activation: Activation,
        work: &mut Traversal<'budget>,
    ) -> Result<FirstTurn, CompilerError> {
        let NamedCall {
            id,
            actuals,
            call_site,
            ..
        } = call;
        if self
            .workspace
            .fn_stack_contains(self.budget, work.state.active_calls, id)?
        {
            match self.workspace.fn_stack_recursion(
                self.budget,
                work.state.active_calls,
                id,
                activation,
                work.state.recursion_spent,
            )? {
                Recursion::Covered(summary) => {
                    work.actuals = self.recursive_post_actuals(id, actuals, Some(summary))?;
                    work.value = summary.returned;
                    return Ok(FirstTurn::Answered);
                }
                Recursion::Exhausted => {
                    self.give_up_call(id, actuals, call_site, work)?;
                    return Ok(FirstTurn::Answered);
                }
                Recursion::New => {}
            }
        }
        let mut start = FirstTurn::Walk;
        if let Some((_, found)) = self.workspace.finished_walk(self.budget, id, activation)? {
            if found.memo
                && self.workspace.owner_cmp(
                    self.budget,
                    found.activation.owner,
                    activation.owner,
                )? == Ordering::Equal
            {
                work.value = found.result.returned;
                work.actuals = found.result.inout;
                work.state.suspensions = work
                    .state
                    .suspensions
                    .checked_add(found.crossings)
                    .ok_or_else(|| self.budget.overflow_error())?;
                return Ok(FirstTurn::Answered);
            }
            if found.seed {
                start = FirstTurn::Seeded(found.summary, found.plural);
            }
        }
        if work.state.walks >= WALK_LIMIT {
            self.give_up_call(id, actuals, call_site, work)?;
            return Ok(FirstTurn::Answered);
        }
        Ok(start)
    }

    fn bind_params(
        &mut self,
        id: FnId,
        actuals: ValueListId,
        callable_actuals: CallableListId,
        suspensions: u64,
    ) -> Result<EnvId, CompilerError> {
        let info = self.world.fn_info(id);
        let mut env = None;
        for (index, param) in info.params.iter().enumerate() {
            self.budget.work(1)?;
            let value = self.actual_or_unknown(actuals, index)?;
            env = self.bind_pattern(info.module, param.pattern, value, env, suspensions)?;
            if matches!(param.ty, Ty::Fn(..)) {
                let callable = self.callable_or_unknown(callable_actuals, index)?;
                env = self.bind_callable_pattern(info.module, param.pattern, callable, env)?;
            }
        }
        Ok(env)
    }

    fn mutates_channels(&mut self, id: FnId) -> Result<bool, CompilerError> {
        for param in &self.world.fn_info(id).params {
            self.budget.work(1)?;
            if param.inout && self.ty_may_hold_channel(&param.ty)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn recursive_post_actuals(
        &mut self,
        id: FnId,
        actuals: ValueListId,
        summary: Option<CallSummary>,
    ) -> Result<ValueListId, CompilerError> {
        let mut post_actuals = ValueListId::EMPTY;
        for (index, param) in self.world.fn_info(id).params.iter().enumerate() {
            self.budget.work(1)?;
            let mut value = self.actual_or_none(actuals, index)?;
            if param.inout && self.ty_may_hold_channel(&param.ty)? {
                value = match summary {
                    Some(summary) => {
                        let held = self
                            .workspace
                            .value_list_get(self.budget, summary.inout, index)?
                            .flatten();
                        self.workspace.value_merge(self.budget, value, held)?
                    }
                    None => self.workspace.value_unknown(self.budget)?,
                };
            }
            post_actuals = self
                .workspace
                .value_list_push(self.budget, post_actuals, value)?;
        }
        Ok(post_actuals)
    }

    /// Past the bound a call is an unknown channel; only a scope's facts make that a rejection.
    fn give_up_call(
        &mut self,
        id: FnId,
        actuals: ValueListId,
        call_site: Site,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        if work.state.facts.is_some() {
            work.state.recursion_spent = true;
        }
        self.note_unknown(UnknownKind::Channel, call_site, work)?;
        work.actuals = self.recursive_post_actuals(id, actuals, None)?;
        work.value = self.workspace.value_unknown(self.budget)?;
        Ok(())
    }
}
