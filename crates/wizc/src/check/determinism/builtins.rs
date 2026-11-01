use crate::ast::ExprId;
use crate::check::types::{BuiltinId, ModuleId};
use crate::check::world::{self, Builtin};
use crate::compiler_control::CompilerError;

use super::driver::{Frame, Traversal};
use super::storage::{ChannelRole, EnvId, IndexKey, Projection, Segment, ValueId, ValueListId};
use super::structure::ty_mentions_any_param;
use super::{Checker, Site, WalkState};

impl<'budget> Checker<'budget, '_> {
    pub(super) fn enter_builtin(
        &mut self,
        expr: ExprId,
        id: BuiltinId,
        actuals: ValueListId,
        type_args: Segment,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let module = work.module;
        let kind = self.world.builtin(id).kind;
        let behavior = world::builtin_behavior(kind);
        if behavior.suspend || behavior.terminate {
            work.cross_suspension(self.budget)?;
        }
        let operation = Site::new(module, self.ast(module).expr(expr).span);
        self.record_builtin_facts(kind, operation, actuals, type_args, work)?;
        work.defer(
            self.budget,
            Frame::BuiltinResult {
                call: expr,
                builtin: id,
                actuals,
            },
        )?;
        self.enter_builtin_cleanups(id, kind, operation, actuals, type_args, work)
    }

    pub(super) fn apply_builtin_mutation(
        &mut self,
        module: ModuleId,
        kind: Builtin,
        call: ExprId,
        receiver: Option<ExprId>,
        actuals: ValueListId,
        env: &mut EnvId,
    ) -> Result<(), CompilerError> {
        let Some(target) = self.resolved_arg_expr(module, call, 0, receiver)? else {
            return Ok(());
        };
        let mut updated = self.actual_or_none(actuals, 0)?;
        match kind {
            Builtin::ListPush
            | Builtin::DequePushFront
            | Builtin::DequePushBack
            | Builtin::SetAdd => {
                let added = self.actual_or_none(actuals, 1)?;
                let added =
                    self.workspace
                        .value_prefixed(self.budget, added, Projection::ANY_ELEMENT)?;
                updated = self.workspace.value_merge(self.budget, updated, added)?;
            }
            Builtin::ListSwap => {
                let left = self.actual_key(module, call, 1)?;
                let right = self.actual_key(module, call, 2)?;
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
            Builtin::ListSort => {
                let all = self.workspace.value_projected(
                    self.budget,
                    updated,
                    Projection::ANY_ELEMENT,
                )?;
                let all =
                    self.workspace
                        .value_prefixed(self.budget, all, Projection::ANY_ELEMENT)?;
                updated = self.workspace.value_merge(self.budget, updated, all)?;
            }
            Builtin::MapRemove => {
                let key = self.actual_key(module, call, 1)?;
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

    pub(super) fn finish_builtin(
        &mut self,
        expr: ExprId,
        id: BuiltinId,
        actuals: ValueListId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        work.value = self.builtin_value(work.module, expr, id, actuals, &work.state)?;
        Ok(())
    }

    fn record_builtin_facts(
        &mut self,
        kind: Builtin,
        operation: Site,
        actuals: ValueListId,
        type_args: Segment,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let owner = work.owner;
        if let Some(mut facts) = work.state.facts {
            if world::builtin_crosses_driver(kind) {
                self.workspace
                    .fact_driver(self.budget, &mut facts, owner, operation)?;
            }
            match world::builtin_determinism(kind) {
                world::DeterminismRequirement::OneChannelSender => {
                    let value = self.actual_or_unknown(actuals, 0)?;
                    self.workspace.fact_channel(
                        self.budget,
                        &mut facts,
                        value,
                        owner,
                        operation,
                        ChannelRole::Send,
                    )?;
                    work.state.facts = Some(facts);
                    if kind == Builtin::ChanSend
                        && let Some(payload) = self.workspace.type_slice(type_args).first()
                    {
                        let payload = payload.copy_in(self.budget)?;
                        self.record_sent(operation, payload, value, work)?;
                    }
                    facts = work.state.facts.unwrap_or(facts);
                }
                world::DeterminismRequirement::OneChannelReceiver => {
                    let value = self.actual_or_unknown(actuals, 0)?;
                    self.workspace.fact_channel(
                        self.budget,
                        &mut facts,
                        value,
                        owner,
                        operation,
                        ChannelRole::Receive,
                    )?;
                }
                _ => {}
            }
            work.state.facts = Some(facts);
        }
        Ok(())
    }

    fn enter_builtin_cleanups(
        &mut self,
        id: BuiltinId,
        kind: Builtin,
        operation: Site,
        actuals: ValueListId,
        type_args: Segment,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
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
                let value = self.actual_or_none(actuals, index)?;
                self.enter_value_cleanup(operation, ty, value, &[], work)?;
            }
            let returned = &self.world.builtin(id).return_type;
            if ty_mentions_any_param(self.budget, returned, cleanup_params)? {
                // The delivery a cancelled receive or join holds and closes.
                let ty =
                    returned.instantiate_in(self.workspace.type_slice(type_args), self.budget)?;
                self.enter_value_cleanup(operation, ty, None, &[], work)?;
            }
        }
        Ok(())
    }

    fn actual_key(
        &self,
        module: ModuleId,
        call: ExprId,
        index: usize,
    ) -> Result<IndexKey<'budget>, CompilerError> {
        let receiver = self.call_callee_and_receiver(module, call).receiver;
        Ok(self
            .resolved_arg_expr(module, call, index, receiver)?
            .map_or(IndexKey::Any, |expr| self.index_key(module, expr)))
    }

    fn builtin_value(
        &mut self,
        module: ModuleId,
        expr: ExprId,
        id: BuiltinId,
        actuals: ValueListId,
        state: &WalkState,
    ) -> Result<ValueId, CompilerError> {
        let kind = self.world.builtin(id).kind;
        let operation = Site::new(module, self.ast(module).expr(expr).span);
        match kind {
            Builtin::ChanNew => {
                self.workspace
                    .value_created(self.budget, operation, state.call_context)
            }
            Builtin::TaskJoin => {
                let value = self.actual_or_unknown(actuals, 0)?;
                self.workspace
                    .value_projected(self.budget, value, Projection::TaskResult)
            }
            Builtin::ListGet | Builtin::MapRemove => {
                let value = self.actual_or_unknown(actuals, 0)?;
                let key = self.actual_key(module, expr, 1)?;
                let value =
                    self.workspace
                        .value_projected(self.budget, value, Projection::Element(key))?;
                self.wrap_option(value)
            }
            Builtin::ListPop
            | Builtin::DequePopFront
            | Builtin::DequePopBack
            | Builtin::DequeFront
            | Builtin::DequeBack => {
                let value = self.actual_or_unknown(actuals, 0)?;
                let value =
                    self.workspace
                        .value_projected(self.budget, value, Projection::ANY_ELEMENT)?;
                self.wrap_option(value)
            }
            Builtin::MapKeys => {
                let value = self.actual_or_unknown(actuals, 0)?;
                let value = self.workspace.value_projected(
                    self.budget,
                    value,
                    Projection::MapKey(IndexKey::Any),
                )?;
                self.workspace
                    .value_prefixed(self.budget, value, Projection::ANY_ELEMENT)
            }
            Builtin::MapValues => {
                let value = self.actual_or_unknown(actuals, 0)?;
                let value =
                    self.workspace
                        .value_projected(self.budget, value, Projection::ANY_ELEMENT)?;
                self.workspace
                    .value_prefixed(self.budget, value, Projection::ANY_ELEMENT)
            }
            Builtin::SetUnion | Builtin::SetIntersect | Builtin::SetDifference => {
                let left = self.actual_or_none(actuals, 0)?;
                if kind == Builtin::SetDifference {
                    Ok(left)
                } else {
                    let right = self.actual_or_none(actuals, 1)?;
                    self.workspace.value_merge(self.budget, left, right)
                }
            }
            Builtin::OptUnwrap => {
                let value = self.actual_or_unknown(actuals, 0)?;
                self.variant_payload(value, self.option_variant("Some")?)
            }
            Builtin::ResUnwrap => {
                let value = self.actual_or_unknown(actuals, 0)?;
                self.variant_payload(value, self.result_variant("Ok")?)
            }
            Builtin::OptUnwrapOr => {
                let value = self.actual_or_unknown(actuals, 0)?;
                let value = self.variant_payload(value, self.option_variant("Some")?)?;
                self.merge_fallback(value, actuals)
            }
            Builtin::ResUnwrapOr => {
                let value = self.actual_or_unknown(actuals, 0)?;
                let value = self.variant_payload(value, self.result_variant("Ok")?)?;
                self.merge_fallback(value, actuals)
            }
            _ => self.channel_result_or_default(module, expr),
        }
    }

    fn merge_fallback(
        &mut self,
        value: ValueId,
        actuals: ValueListId,
    ) -> Result<ValueId, CompilerError> {
        let fallback = self.actual_or_none(actuals, 1)?;
        self.workspace.value_merge(self.budget, value, fallback)
    }
}
