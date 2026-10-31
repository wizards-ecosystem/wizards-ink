use super::driver::{Caller, Frame, Traversal};
use super::*;

impl<'budget> Checker<'budget, '_> {
    pub(super) fn enter_call(
        &mut self,
        call: ExprId,
        callee: Option<ExprId>,
        receiver: Option<ExprId>,
        optional: bool,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        if let Some(receiver) = receiver {
            work.defer(
                self.budget,
                Frame::CallReceiverDone {
                    call,
                    receiver,
                    optional,
                },
            )?;
            work.expr(self.budget, receiver)
        } else {
            let _ = callee;
            work.defer(
                self.budget,
                Frame::CallNextArg {
                    call,
                    index: 0,
                    receiver_value: None,
                    arg_values: ValueListId::EMPTY,
                    optional,
                },
            )
        }
    }

    pub(super) fn finish_call_receiver(
        &mut self,
        call: ExprId,
        _receiver: ExprId,
        optional: bool,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let mut receiver_value = work.value;
        if optional {
            receiver_value = self.workspace.value_projected(
                self.budget,
                receiver_value,
                self.option_variant("Some")?,
            )?;
            receiver_value = self.workspace.value_projected(
                self.budget,
                receiver_value,
                Projection::Field(0),
            )?;
        }
        work.defer(
            self.budget,
            Frame::CallNextArg {
                call,
                index: 0,
                receiver_value,
                arg_values: ValueListId::EMPTY,
                optional,
            },
        )
    }

    pub(super) fn call_ends(
        &self,
        module: ModuleId,
        call: ExprId,
    ) -> (Option<ExprId>, Option<ExprId>) {
        match &self.ast(module).expr(call).kind {
            ExprKind::Call { callee, .. } => (Some(*callee), None),
            ExprKind::MethodCall { base, .. } => (None, Some(*base)),
            _ => (None, None),
        }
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
        call: ExprId,
        index: usize,
        receiver_value: ValueId,
        arg_values: ValueListId,
        optional: bool,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        if let Some(expr) = self.call_arg(work.module, call, index) {
            let next = index
                .checked_add(1)
                .ok_or_else(|| self.budget.overflow_error())?;
            work.defer(
                self.budget,
                Frame::CallArgDone {
                    call,
                    next,
                    receiver_value,
                    arg_values,
                    optional,
                },
            )?;
            work.expr(self.budget, expr)
        } else {
            self.resolve_call(call, receiver_value, arg_values, optional, work)
        }
    }

    pub(super) fn finish_call_arg(
        &mut self,
        call: ExprId,
        next: usize,
        receiver_value: ValueId,
        arg_values: ValueListId,
        optional: bool,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let arg_values = self
            .workspace
            .value_list_push(self.budget, arg_values, work.value)?;
        work.defer(
            self.budget,
            Frame::CallNextArg {
                call,
                index: next,
                receiver_value,
                arg_values,
                optional,
            },
        )
    }

    /// Whether a call of `id` may suspend or end the task, so what follows it
    /// in a scope crosses a suspension.
    pub(super) fn call_crosses(&mut self, id: FnId) -> Result<bool, CompilerError> {
        self.read_summary(id)?;
        let found = &self.effects.fns[id.0 as usize];
        Ok(if found.unknown {
            true
        } else {
            self.budget.lookup(1)?;
            if found
                .facets
                .contains(&crate::check::effect_check::BehaviorFacet::Suspend)
            {
                true
            } else {
                self.budget.lookup(1)?;
                found
                    .facets
                    .contains(&crate::check::effect_check::BehaviorFacet::Terminate)
            }
        })
    }

    pub(super) fn finish_optional_call(
        &mut self,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        work.value =
            self.workspace
                .value_prefixed(self.budget, work.value, Projection::Field(0))?;
        work.value =
            self.workspace
                .value_prefixed(self.budget, work.value, self.option_variant("Some")?)?;
        Ok(())
    }

    pub(super) fn finish_builtin_mutation(
        &mut self,
        call: ExprId,
        actuals: ValueListId,
        kind: world::Builtin,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let (_, receiver) = self.call_ends(work.module, call);
        self.budget.lookup(4)?;
        if self.tables(work.module).call_res.contains_key(&call) {
            self.apply_builtin_mutation(work.module, kind, call, receiver, actuals, &mut work.env)?;
        }
        Ok(())
    }

    pub(super) fn finish_named_mutations(
        &mut self,
        call: ExprId,
        actuals: ValueListId,
        function: FnId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let (_, receiver) = self.call_ends(work.module, call);
        self.budget.lookup(4)?;
        if self.tables(work.module).call_res.contains_key(&call) {
            self.apply_named_mutations(
                work.module,
                function,
                call,
                receiver,
                actuals,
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
        self.read_body(id)?;
        let info = self.world.fn_info(id);
        if self
            .workspace
            .fn_stack_contains(self.budget, work.state.active_calls, id)?
        {
            let mut post_actuals = ValueListId::EMPTY;
            for (index, param) in info.params.iter().enumerate() {
                self.budget.work(1)?;
                let mut value = self
                    .workspace
                    .value_list_get(self.budget, actuals, index)?
                    .flatten();
                if param.inout && self.ty_may_hold_channel(&param.ty)? {
                    value = self.workspace.value_unknown(self.budget)?;
                }
                post_actuals = self
                    .workspace
                    .value_list_push(self.budget, post_actuals, value)?;
            }
            work.actuals = post_actuals;
            work.value = self.workspace.value_unknown(self.budget)?;
            return Ok(());
        }

        work.state.active_calls =
            self.workspace
                .fn_stack_push(self.budget, work.state.active_calls, id)?;
        let mut env = None;
        for (index, param) in info.params.iter().enumerate() {
            self.budget.work(1)?;
            let value = match self.workspace.value_list_get(self.budget, actuals, index)? {
                Some(value) => value,
                None => self.workspace.value_unknown(self.budget)?,
            };
            env = self.bind_pattern(
                info.module,
                param.pattern,
                value,
                env,
                work.state.suspensions,
            )?;
            if matches!(param.ty, Ty::Fn(..)) {
                let callable =
                    match self
                        .workspace
                        .callable_list_get(self.budget, callable_actuals, index)?
                    {
                        Some(callable) => callable,
                        None => self.workspace.callable_unknown(self.budget)?,
                    };
                env = self.bind_callable_pattern(info.module, param.pattern, callable, env)?;
            }
        }
        work.state.returns = self
            .workspace
            .return_frame_push(self.budget, work.state.returns)?;
        work.state.type_args =
            self.workspace
                .type_stack_push(self.budget, work.state.type_args, type_args)?;
        work.state.call_context =
            self.workspace
                .context_push(self.budget, work.state.call_context, call_site)?;
        let discover = std::mem::replace(&mut work.state.discover_scopes, false);
        let caller = work.enter(info.module, work.owner, env);
        work.defer(
            self.budget,
            Frame::NamedDone {
                function: id,
                actuals,
                discover,
                caller,
            },
        )?;
        work.expr(self.budget, info.body)?;
        for param in info.params.iter().rev() {
            self.budget.work(1)?;
            let span = self.ast(info.module).pat(param.pattern).span;
            work.defer(self.budget, Frame::Cleanup(span))?;
        }
        Ok(())
    }

    pub(super) fn finish_named(
        &mut self,
        id: FnId,
        actuals: ValueListId,
        discover: bool,
        caller: Caller,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        work.state.discover_scopes = discover;
        let (returned, parent) = self
            .workspace
            .return_frame_pop(self.budget, work.state.returns)?;
        work.state.returns = parent;
        work.value = self
            .workspace
            .value_merge(self.budget, work.value, returned)?;

        let info = self.world.fn_info(id);
        let mut post_actuals = ValueListId::EMPTY;
        for (index, param) in info.params.iter().enumerate() {
            self.budget.work(1)?;
            let value = if param.inout {
                self.budget.lookup(4)?;
                let bound = match self.tables(info.module).pat_res.get(&param.pattern) {
                    Some(PatRes::Binding(slot)) => self
                        .workspace
                        .env_local(self.budget, work.env, *slot)?
                        .flatten(),
                    _ => None,
                };
                match bound {
                    Some(_) => bound,
                    None if self.ty_may_hold_channel(&param.ty)? => {
                        self.workspace.value_unknown(self.budget)?
                    }
                    None => None,
                }
            } else {
                self.workspace
                    .value_list_get(self.budget, actuals, index)?
                    .flatten()
            };
            post_actuals = self
                .workspace
                .value_list_push(self.budget, post_actuals, value)?;
        }

        work.state.call_context = self.workspace.context_parent(work.state.call_context);
        work.state.type_args = self.workspace.type_stack_pop(work.state.type_args);
        work.state.active_calls = self.workspace.fn_stack_pop(work.state.active_calls);
        work.actuals = post_actuals;
        work.restore(caller);
        Ok(())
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
            .call_res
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
        expr: ExprId,
        receiver_value: ValueId,
        arg_values: ValueListId,
        optional: bool,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let module = work.module;
        let (callee, receiver) = self.call_ends(module, expr);
        let receiver_callable = match receiver {
            Some(receiver) => self.callable_value(module, receiver, work.env)?,
            None => None,
        };
        let mut arg_callables = CallableListId::EMPTY;
        for index in 0..self.call_arg_count(module, expr) {
            self.budget.work(1)?;
            let arg = self
                .call_arg(module, expr, index)
                .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
            let callable = self.callable_value(module, arg, work.env)?;
            arg_callables =
                self.workspace
                    .callable_list_push(self.budget, arg_callables, callable)?;
        }

        let mut actuals = ValueListId::EMPTY;
        let mut callable_actuals = CallableListId::EMPTY;
        let resolved_args = self.resolved_arg_count(module, expr)?;
        for index in 0..resolved_args {
            self.budget.work(1)?;
            let source = self
                .resolved_arg(module, expr, index)?
                .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
            let value = match source {
                ArgSource::Receiver => receiver_value,
                ArgSource::Given(index) => self
                    .workspace
                    .value_list_get(self.budget, arg_values, index as usize)?
                    .flatten(),
                ArgSource::Default(_) => None,
            };
            actuals = self
                .workspace
                .value_list_push(self.budget, actuals, value)?;

            let callable = match source {
                ArgSource::Receiver => receiver_callable,
                ArgSource::Given(index) => self
                    .workspace
                    .callable_list_get(self.budget, arg_callables, index as usize)?
                    .flatten(),
                ArgSource::Default(_) => self.workspace.callable_unknown(self.budget)?,
            };
            callable_actuals =
                self.workspace
                    .callable_list_push(self.budget, callable_actuals, callable)?;
        }

        let outer = self.workspace.type_stack_top(work.state.type_args);
        let type_start = self.workspace.begin_types();
        self.budget.lookup(4)?;
        let type_count = self
            .tables(module)
            .call_type_args
            .get(&expr)
            .map_or(0, Vec::len);
        for index in 0..type_count {
            self.budget.lookup(4)?;
            if let Some(ty) = self
                .tables(module)
                .call_type_args
                .get(&expr)
                .and_then(|types| types.get(index))
            {
                self.budget.work(1)?;
                let ty = ty.instantiate_in(self.workspace.type_slice(outer), self.budget)?;
                self.workspace.push_type(self.budget, ty)?;
            }
        }
        let type_args = self.workspace.finish_types(self.budget, type_start)?;

        let callable_count = resolved_args;
        for index in 0..callable_count {
            self.budget.work(1)?;
            let callable = self
                .workspace
                .callable_list_get(self.budget, callable_actuals, index)?
                .flatten();
            let (targets, unknown) = self.workspace.callable_info(callable);
            if unknown || targets.len != 0 {
                work.state.suspensions = work
                    .state
                    .suspensions
                    .checked_add(1)
                    .ok_or_else(|| self.budget.overflow_error())?;
                break;
            }
        }

        if optional {
            work.defer(self.budget, Frame::OptionalWrap)?;
        }

        self.budget.lookup(4)?;
        let target = self
            .tables(module)
            .call_res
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
            Some(CallTarget::Fn(id)) => {
                if self.call_crosses(id)? {
                    work.state.suspensions = work
                        .state
                        .suspensions
                        .checked_add(1)
                        .ok_or_else(|| self.budget.overflow_error())?;
                }
                if work.state.discover_scopes
                    && work.state.call_context.is_none()
                    && self.read_reach(id)?
                {
                    self.check_channel_aliasing(module, expr, id, actuals)?;
                }
                let mut mutates_channels = false;
                for param in &self.world.fn_info(id).params {
                    self.budget.work(1)?;
                    if param.inout && self.ty_may_hold_channel(&param.ty)? {
                        mutates_channels = true;
                        break;
                    }
                }
                if work.state.facts.is_some()
                    || self.expr_may_hold_channel(module, expr)?
                    || mutates_channels
                {
                    work.defer(
                        self.budget,
                        Frame::ApplyNamedMutations {
                            call: expr,
                            actuals,
                            function: id,
                        },
                    )?;
                    self.enter_named(
                        id,
                        actuals,
                        callable_actuals,
                        type_args,
                        Site::new(module, self.ast(module).expr(expr).span),
                        work,
                    )
                } else {
                    work.value = None;
                    Ok(())
                }
            }
            Some(CallTarget::Value) => {
                work.state.suspensions = work
                    .state
                    .suspensions
                    .checked_add(1)
                    .ok_or_else(|| self.budget.overflow_error())?;
                let callable = match callee {
                    Some(callee) => self.callable_value(module, callee, work.env)?,
                    None => self.workspace.callable_unknown(self.budget)?,
                };
                self.enter_callable(expr, callable, actuals, callable_actuals, work)
            }
            // A call through a bound reaches whichever implementation the
            // caller's type argument selects, which this pass cannot see.
            Some(CallTarget::Requirement { .. }) | None => {
                work.state.suspensions = work
                    .state
                    .suspensions
                    .checked_add(1)
                    .ok_or_else(|| self.budget.overflow_error())?;
                if let Some(mut facts) = work.state.facts {
                    self.workspace.fact_unknown(
                        self.budget,
                        &mut facts,
                        UnknownKind::Call,
                        Site::new(module, self.ast(module).expr(expr).span),
                    )?;
                    work.state.facts = Some(facts);
                }
                work.defer(self.budget, Frame::UnknownCallResult { call: expr })?;
                if target.is_none()
                    && let Some(callee) = callee
                {
                    work.expr(self.budget, callee)?;
                }
                Ok(())
            }
            Some(CallTarget::StructUpdate(_)) => {
                let mut value = self
                    .workspace
                    .value_list_get(self.budget, arg_values, 0)?
                    .flatten();
                for index in 0..resolved_args {
                    self.budget.work(1)?;
                    let Some(ArgSource::Given(given)) = self.resolved_arg(module, expr, index)?
                    else {
                        continue;
                    };
                    if given == 0 {
                        continue;
                    }
                    let replacement = self
                        .workspace
                        .value_list_get(self.budget, arg_values, given as usize)?
                        .flatten();
                    let field = u32::try_from(index).map_err(|_| self.budget.overflow_error())?;
                    let path =
                        self.workspace
                            .path_prepend(self.budget, Projection::Field(field), None)?;
                    value = self
                        .workspace
                        .value_replace(self.budget, value, path, replacement)?;
                }
                work.value = value;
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

    fn call_arg_count(&self, module: ModuleId, call: ExprId) -> usize {
        match &self.ast(module).expr(call).kind {
            ExprKind::Call { args, .. } | ExprKind::MethodCall { args, .. } => args.len(),
            _ => 0,
        }
    }

    fn resolved_arg_count(&self, module: ModuleId, call: ExprId) -> Result<usize, CompilerError> {
        self.budget.lookup(4)?;
        Ok(self
            .tables(module)
            .call_res
            .get(&call)
            .map_or(0, |resolved| resolved.args.len()))
    }
}
