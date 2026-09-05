use super::driver::Traversal;
use super::*;

impl Checker<'_> {
    pub(super) fn enter_builtin(
        &mut self,
        expr: ExprId,
        id: BuiltinId,
        actuals: Vec<ChannelValue>,
        actual_keys: Vec<Option<IndexKey>>,
        type_args: Vec<Ty>,
        work: &mut Traversal,
    ) {
        let module = work.module;
        let owner = work.owner;
        let kind = self.world.builtin(id).kind;
        let behavior = world::builtin_behavior(kind);
        if behavior.suspend || behavior.terminate {
            work.state.suspensions += 1;
        }
        let operation = Site::new(module, self.ast(module).expr(expr).span);
        if let Some(facts) = work.state.facts.as_mut() {
            if world::builtin_crosses_driver(kind) {
                facts.driver(owner, operation);
            }
            match world::builtin_determinism(kind) {
                world::DeterminismRequirement::OneChannelSender => facts.channel(
                    actuals.first().unwrap_or(&ChannelValue::unknown()),
                    owner,
                    operation,
                    true,
                ),
                world::DeterminismRequirement::OneChannelReceiver => facts.channel(
                    actuals.first().unwrap_or(&ChannelValue::unknown()),
                    owner,
                    operation,
                    false,
                ),
                _ => {}
            }
        }
        let cleanup_params = world::builtin_normal_cleanup_params(kind);
        let values = if cleanup_params.is_empty() {
            Vec::new()
        } else {
            self.world
                .builtin(id)
                .params
                .iter()
                .zip(&actuals)
                .filter(|(template, _)| ty_mentions_any_param(template, cleanup_params))
                .map(|(template, value)| (template.instantiate(&type_args), value.clone()))
                .collect::<Vec<_>>()
        };
        work.defer(move |checker, work| {
            work.value =
                checker.builtin_value(module, expr, id, &actuals, &actual_keys, &work.state);
        });
        for (ty, value) in values {
            work.defer(move |checker, work| {
                checker.enter_value_cleanup(operation, ty, value, Vec::new(), work)
            });
        }
    }

    fn builtin_value(
        &self,
        module: ModuleId,
        expr: ExprId,
        id: BuiltinId,
        actuals: &[ChannelValue],
        actual_keys: &[Option<IndexKey>],
        state: &WalkState,
    ) -> ChannelValue {
        use world::Builtin as B;
        let kind = self.world.builtin(id).kind;
        let operation = Site::new(module, self.ast(module).expr(expr).span);
        match kind {
            B::ChanNew => ChannelValue::created(operation, &state.call_context),
            B::TaskJoin => actuals
                .first()
                .cloned()
                .unwrap_or_else(ChannelValue::unknown)
                .projected(&Projection::TaskResult),
            B::ListGet => self.wrap_option(
                actuals
                    .first()
                    .cloned()
                    .unwrap_or_else(ChannelValue::unknown)
                    .projected(&Projection::Element(
                        actual_keys
                            .get(1)
                            .cloned()
                            .flatten()
                            .unwrap_or(IndexKey::Any),
                    )),
            ),
            B::ListPop | B::DequePopFront | B::DequePopBack | B::DequeFront | B::DequeBack => self
                .wrap_option(
                    actuals
                        .first()
                        .cloned()
                        .unwrap_or_else(ChannelValue::unknown)
                        .projected(&Projection::Element(IndexKey::Any)),
                ),
            B::MapRemove => self.wrap_option(
                actuals
                    .first()
                    .cloned()
                    .unwrap_or_else(ChannelValue::unknown)
                    .projected(&Projection::Element(
                        actual_keys
                            .get(1)
                            .cloned()
                            .flatten()
                            .unwrap_or(IndexKey::Any),
                    )),
            ),
            B::MapKeys => actuals
                .first()
                .cloned()
                .unwrap_or_else(ChannelValue::unknown)
                .projected(&Projection::MapKey(IndexKey::Any))
                .prefixed(Projection::Element(IndexKey::Any)),
            B::MapValues => actuals
                .first()
                .cloned()
                .unwrap_or_else(ChannelValue::unknown)
                .projected(&Projection::Element(IndexKey::Any))
                .prefixed(Projection::Element(IndexKey::Any)),
            B::SetUnion | B::SetIntersect | B::SetDifference => {
                let mut value = actuals.first().cloned().unwrap_or_default();
                if kind != B::SetDifference {
                    value.merge(&actuals.get(1).cloned().unwrap_or_default());
                }
                value
            }
            B::OptUnwrap => actuals
                .first()
                .cloned()
                .unwrap_or_else(ChannelValue::unknown)
                .projected(&self.option_variant("Some"))
                .projected(&Projection::Field(0)),
            B::ResUnwrap => actuals
                .first()
                .cloned()
                .unwrap_or_else(ChannelValue::unknown)
                .projected(&self.result_variant("Ok"))
                .projected(&Projection::Field(0)),
            B::OptUnwrapOr => {
                let mut value = actuals
                    .first()
                    .cloned()
                    .unwrap_or_else(ChannelValue::unknown)
                    .projected(&self.option_variant("Some"))
                    .projected(&Projection::Field(0));
                value.merge(&actuals.get(1).cloned().unwrap_or_default());
                value
            }
            B::ResUnwrapOr => {
                let mut value = actuals
                    .first()
                    .cloned()
                    .unwrap_or_else(ChannelValue::unknown)
                    .projected(&self.result_variant("Ok"))
                    .projected(&Projection::Field(0));
                value.merge(&actuals.get(1).cloned().unwrap_or_default());
                value
            }
            _ => self.channel_result_or_default(module, expr),
        }
    }
}
