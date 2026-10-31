use crate::ast::{ExprId, ExprKind};
use crate::check::types::ModuleId;
use crate::compiler_control::CompilerError;

use super::driver::{CallableState, Caller, Frame, Traversal};
use super::storage::{
    CallableListId, CallableTarget, CallableValueId, CaptureSnapshot, Segment, UnknownKind,
    ValueListId,
};
use super::{Checker, Site};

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
        if unknown || targets.len == 0 {
            let site = Site::new(work.module, self.ast(work.module).expr(call).span);
            self.note_unknown(UnknownKind::Call, site, work)?;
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
                self.check_root_call_aliasing(state.call, id, state.actuals, work)?;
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
            } => self.enter_closure_call(module, expr, captures, state, site, work),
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
        self.merge_returned(work)?;
        work.restore(caller);
        Ok(())
    }

    fn enter_closure_call(
        &mut self,
        module: ModuleId,
        expr: ExprId,
        captures: CaptureSnapshot,
        state: CallableState,
        site: Site,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let ExprKind::Closure { params, body, .. } = &self.ast(module).expr(expr).kind else {
            work.value = None;
            return Ok(());
        };
        let body = *body;
        let mut env = self.workspace.env_from_captures(self.budget, captures)?;
        for (index, param) in params.iter().enumerate() {
            self.budget.work(1)?;
            let value = self.actual_or_unknown(state.actuals, index)?;
            env = self.bind_pattern(module, param.pattern, value, env, work.state.suspensions)?;
            if self.pattern_is_callable(module, param.pattern)? {
                let callable = self.callable_or_unknown(state.callable_actuals, index)?;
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
        let patterns = params.iter().rev().map(|param| param.pattern);
        self.defer_param_cleanups(module, patterns, work)
    }
}
