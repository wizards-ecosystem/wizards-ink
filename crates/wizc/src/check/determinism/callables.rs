use super::driver::{CallableState, Caller, Frame, Traversal};
use super::*;

impl<'budget> Checker<'budget, '_> {
    pub(super) fn enter_callable(
        &mut self,
        call: ExprId,
        callable: CallableValueId,
        actuals: ValueListId,
        callable_actuals: CallableListId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let (targets, unknown) = self.workspace.callable_info(callable);
        if (unknown || targets.len == 0)
            && let Some(mut facts) = work.state.facts
        {
            self.workspace.fact_unknown(
                self.budget,
                &mut facts,
                UnknownKind::Call,
                Site::new(work.module, self.ast(work.module).expr(call).span),
            )?;
            work.state.facts = Some(facts);
        }
        work.defer(
            self.budget,
            Frame::CallableNext(CallableState {
                call,
                targets,
                index: 0,
                actuals,
                callable_actuals,
                results: ValueListId::EMPTY,
            }),
        )
    }

    pub(super) fn next_callable(
        &mut self,
        state: CallableState,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        if state.index == state.targets.len {
            work.value = self.workspace.value_join_list(self.budget, state.results)?;
            return Ok(());
        }
        let target = self.workspace.callable_target(state.targets, state.index);
        let next = state
            .index
            .checked_add(1)
            .ok_or_else(|| self.budget.overflow_error())?;
        work.defer(
            self.budget,
            Frame::CallableDone(CallableState {
                index: next,
                ..state
            }),
        )?;
        let module = work.module;
        let site = Site::new(module, self.ast(module).expr(state.call).span);
        match target {
            CallableTarget::Named(id) => {
                if work.state.discover_scopes
                    && work.state.call_context.is_none()
                    && self.read_reach(id)?
                {
                    self.check_channel_aliasing(module, state.call, id, state.actuals)?;
                }
                self.enter_named(
                    id,
                    state.actuals,
                    state.callable_actuals,
                    Segment::EMPTY,
                    site,
                    work,
                )
            }
            CallableTarget::Builtin(id) => {
                self.enter_builtin(state.call, id, state.actuals, Segment::EMPTY, work)
            }
            CallableTarget::Closure {
                module,
                expr,
                captures,
            } => {
                let ExprKind::Closure { params, body, .. } = &self.ast(module).expr(expr).kind
                else {
                    work.value = None;
                    return Ok(());
                };
                let body = *body;
                let mut env = self.workspace.env_from_captures(self.budget, captures)?;
                for (index, param) in params.iter().enumerate() {
                    self.budget.work(1)?;
                    let value =
                        match self
                            .workspace
                            .value_list_get(self.budget, state.actuals, index)?
                        {
                            Some(value) => value,
                            None => self.workspace.value_unknown(self.budget)?,
                        };
                    env = self.bind_pattern(
                        module,
                        param.pattern,
                        value,
                        env,
                        work.state.suspensions,
                    )?;
                    if self.pattern_is_callable(module, param.pattern)? {
                        let callable = match self.workspace.callable_list_get(
                            self.budget,
                            state.callable_actuals,
                            index,
                        )? {
                            Some(callable) => callable,
                            None => self.workspace.callable_unknown(self.budget)?,
                        };
                        env = self.bind_callable_pattern(module, param.pattern, callable, env)?;
                    }
                }
                let caller = work.enter(module, work.owner, env);
                work.state.returns = self
                    .workspace
                    .return_frame_push(self.budget, work.state.returns)?;
                work.state.call_context =
                    self.workspace
                        .context_push(self.budget, work.state.call_context, site)?;
                work.defer(self.budget, Frame::ClosureCallDone { caller })?;
                work.expr(self.budget, body)?;
                for param in params.iter().rev() {
                    self.budget.work(1)?;
                    let span = self.ast(module).pat(param.pattern).span;
                    work.defer(self.budget, Frame::Cleanup(span))?;
                }
                Ok(())
            }
        }
    }

    pub(super) fn finish_callable(
        &mut self,
        state: CallableState,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let results = self
            .workspace
            .value_list_push(self.budget, state.results, work.value)?;
        work.defer(
            self.budget,
            Frame::CallableNext(CallableState { results, ..state }),
        )
    }

    pub(super) fn finish_closure_call(
        &mut self,
        caller: Caller,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        work.state.call_context = self.workspace.context_parent(work.state.call_context);
        let (returned, parent) = self
            .workspace
            .return_frame_pop(self.budget, work.state.returns)?;
        work.state.returns = parent;
        work.value = self
            .workspace
            .value_merge(self.budget, work.value, returned)?;
        work.restore(caller);
        Ok(())
    }
}
