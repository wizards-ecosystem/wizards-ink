use super::driver::{Frame, Traversal};
use super::*;

impl<'a> Checker<'a, '_> {
    pub(super) fn enter_builtin(
        &mut self,
        expr: ExprId,
        id: BuiltinId,
        actuals: ValueListId,
        type_args: Segment,
        work: &mut Traversal<'a>,
    ) -> Result<(), CompilerError> {
        let module = work.module;
        let owner = work.owner;
        let kind = self.world.builtin(id).kind;
        let behavior = world::builtin_behavior(kind);
        if behavior.suspend || behavior.terminate {
            work.state.suspensions = work
                .state
                .suspensions
                .checked_add(1)
                .ok_or_else(|| self.budget.overflow_error())?;
        }
        let operation = Site::new(module, self.ast(module).expr(expr).span);
        if let Some(mut facts) = work.state.facts {
            if world::builtin_crosses_driver(kind) {
                self.workspace
                    .fact_driver(self.budget, &mut facts, owner, operation)?;
            }
            match world::builtin_determinism(kind) {
                world::DeterminismRequirement::OneChannelSender => {
                    let value = match self.workspace.value_list_get(self.budget, actuals, 0)? {
                        Some(value) => value,
                        None => self.workspace.value_unknown(self.budget)?,
                    };
                    self.workspace.fact_channel(
                        self.budget,
                        &mut facts,
                        value,
                        owner,
                        operation,
                        true,
                    )?;
                    work.state.facts = Some(facts);
                    if kind == world::Builtin::ChanSend
                        && let Some(payload) = self.workspace.type_slice(type_args).first()
                    {
                        let payload = payload.copy_in(self.budget)?;
                        self.record_sent(operation, payload, value, work)?;
                    }
                    facts = work.state.facts.unwrap_or(facts);
                }
                world::DeterminismRequirement::OneChannelReceiver => {
                    let value = match self.workspace.value_list_get(self.budget, actuals, 0)? {
                        Some(value) => value,
                        None => self.workspace.value_unknown(self.budget)?,
                    };
                    self.workspace.fact_channel(
                        self.budget,
                        &mut facts,
                        value,
                        owner,
                        operation,
                        false,
                    )?;
                }
                _ => {}
            }
            work.state.facts = Some(facts);
        }

        work.defer(
            self.budget,
            Frame::BuiltinResult {
                call: expr,
                builtin: id,
                actuals,
            },
        )?;

        let cleanup_params = world::builtin_normal_cleanup_params(kind);
        if !cleanup_params.is_empty() {
            let parameter_count = self.world.builtin(id).params.len();
            for index in 0..parameter_count {
                self.budget.work(1)?;
                let template = &self.world.builtin(id).params[index];
                if !ty_mentions_any_param(self.budget, template, cleanup_params)? {
                    continue;
                }
                let ty =
                    template.instantiate_in(self.workspace.type_slice(type_args), self.budget)?;
                let value = self
                    .workspace
                    .value_list_get(self.budget, actuals, index)?
                    .flatten();
                self.enter_value_cleanup(operation, ty, value, &[], behavior.suspend, work)?;
            }
            let ret = &self.world.builtin(id).ret;
            if ty_mentions_any_param(self.budget, ret, cleanup_params)? {
                // The delivery a cancelled receive or join holds and closes.
                let ty = ret.instantiate_in(self.workspace.type_slice(type_args), self.budget)?;
                self.enter_value_cleanup(operation, ty, None, &[], true, work)?;
            }
        }
        Ok(())
    }

    pub(super) fn finish_builtin(
        &mut self,
        expr: ExprId,
        id: BuiltinId,
        actuals: ValueListId,
        work: &mut Traversal<'a>,
    ) -> Result<(), CompilerError> {
        work.value = self.builtin_value(work.module, expr, id, actuals, &work.state)?;
        Ok(())
    }

    fn actual_key(
        &self,
        module: ModuleId,
        call: ExprId,
        index: usize,
    ) -> Result<IndexKey<'a>, CompilerError> {
        let receiver = self.call_ends(module, call).1;
        Ok(self
            .resolved_arg_expr(module, call, index, receiver)?
            .map(|expr| self.index_key(module, expr))
            .unwrap_or(IndexKey::Any))
    }

    fn actual_value(
        &mut self,
        actuals: ValueListId,
        index: usize,
    ) -> Result<ValueId, CompilerError> {
        match self.workspace.value_list_get(self.budget, actuals, index)? {
            Some(value) => Ok(value),
            None => self.workspace.value_unknown(self.budget),
        }
    }

    fn builtin_value(
        &mut self,
        module: ModuleId,
        expr: ExprId,
        id: BuiltinId,
        actuals: ValueListId,
        state: &WalkState,
    ) -> Result<ValueId, CompilerError> {
        use world::Builtin as B;
        let kind = self.world.builtin(id).kind;
        let operation = Site::new(module, self.ast(module).expr(expr).span);
        match kind {
            B::ChanNew => self
                .workspace
                .value_created(self.budget, operation, state.call_context),
            B::TaskJoin => {
                let value = self.actual_value(actuals, 0)?;
                self.workspace
                    .value_projected(self.budget, value, Projection::TaskResult)
            }
            B::ListGet => {
                let value = self.actual_value(actuals, 0)?;
                let key = self.actual_key(module, expr, 1)?;
                let value =
                    self.workspace
                        .value_projected(self.budget, value, Projection::Element(key))?;
                self.wrap_option(value)
            }
            B::ListPop | B::DequePopFront | B::DequePopBack | B::DequeFront | B::DequeBack => {
                let value = self.actual_value(actuals, 0)?;
                let value = self.workspace.value_projected(
                    self.budget,
                    value,
                    Projection::Element(IndexKey::Any),
                )?;
                self.wrap_option(value)
            }
            B::MapRemove => {
                let value = self.actual_value(actuals, 0)?;
                let key = self.actual_key(module, expr, 1)?;
                let value =
                    self.workspace
                        .value_projected(self.budget, value, Projection::Element(key))?;
                self.wrap_option(value)
            }
            B::MapKeys => {
                let value = self.actual_value(actuals, 0)?;
                let value = self.workspace.value_projected(
                    self.budget,
                    value,
                    Projection::MapKey(IndexKey::Any),
                )?;
                self.workspace.value_prefixed(
                    self.budget,
                    value,
                    Projection::Element(IndexKey::Any),
                )
            }
            B::MapValues => {
                let value = self.actual_value(actuals, 0)?;
                let value = self.workspace.value_projected(
                    self.budget,
                    value,
                    Projection::Element(IndexKey::Any),
                )?;
                self.workspace.value_prefixed(
                    self.budget,
                    value,
                    Projection::Element(IndexKey::Any),
                )
            }
            B::SetUnion | B::SetIntersect | B::SetDifference => {
                let left = self
                    .workspace
                    .value_list_get(self.budget, actuals, 0)?
                    .flatten();
                if kind == B::SetDifference {
                    Ok(left)
                } else {
                    let right = self
                        .workspace
                        .value_list_get(self.budget, actuals, 1)?
                        .flatten();
                    self.workspace.value_merge(self.budget, left, right)
                }
            }
            B::OptUnwrap => {
                let value = self.actual_value(actuals, 0)?;
                let value = self.workspace.value_projected(
                    self.budget,
                    value,
                    self.option_variant("Some")?,
                )?;
                self.workspace
                    .value_projected(self.budget, value, Projection::Field(0))
            }
            B::ResUnwrap => {
                let value = self.actual_value(actuals, 0)?;
                let value = self.workspace.value_projected(
                    self.budget,
                    value,
                    self.result_variant("Ok")?,
                )?;
                self.workspace
                    .value_projected(self.budget, value, Projection::Field(0))
            }
            B::OptUnwrapOr => {
                let value = self.actual_value(actuals, 0)?;
                let value = self.workspace.value_projected(
                    self.budget,
                    value,
                    self.option_variant("Some")?,
                )?;
                let value =
                    self.workspace
                        .value_projected(self.budget, value, Projection::Field(0))?;
                let fallback = self
                    .workspace
                    .value_list_get(self.budget, actuals, 1)?
                    .flatten();
                self.workspace.value_merge(self.budget, value, fallback)
            }
            B::ResUnwrapOr => {
                let value = self.actual_value(actuals, 0)?;
                let value = self.workspace.value_projected(
                    self.budget,
                    value,
                    self.result_variant("Ok")?,
                )?;
                let value =
                    self.workspace
                        .value_projected(self.budget, value, Projection::Field(0))?;
                let fallback = self
                    .workspace
                    .value_list_get(self.budget, actuals, 1)?
                    .flatten();
                self.workspace.value_merge(self.budget, value, fallback)
            }
            _ => self.channel_result_or_default(module, expr),
        }
    }
}
