use crate::ast::{self, ExprId, ExprKind};
use crate::check::{CallTarget, IndexKind};
use crate::compiler_control::CompilerError;

use super::driver::{Caller, ElementState, Frame, MatchState, Traversal};
use super::storage::{AggregateKind, CallableListId, EnvId, Projection, ValueId, ValueListId};
use super::{Checker, Site, TaskOwner, WalkState};

impl<'budget> Checker<'budget, '_> {
    pub(super) fn enter_expr(
        &mut self,
        expr: ExprId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let module = work.module;
        work.defer(self.budget, Frame::FinishExpr(expr))?;
        match &self.ast(module).expr(expr).kind {
            ExprKind::Missing(children) => self.enter_missing(children, work)?,
            ExprKind::Hole => {
                work.value = self.workspace.value_unknown(self.budget)?;
            }
            ExprKind::Break => {
                if !work.diverged {
                    self.workspace
                        .loop_add_break(self.budget, work.state.loops, work.env)?;
                }
                work.diverged = true;
                work.value = None;
            }
            ExprKind::Continue => {
                if !work.diverged {
                    self.workspace
                        .loop_add_continue(self.budget, work.state.loops, work.env)?;
                }
                work.diverged = true;
                work.value = None;
            }
            ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) => work.value = None,
            ExprKind::Name(_) => work.value = self.name_value(module, expr, work.env)?,
            ExprKind::Return(value) => {
                work.defer(self.budget, Frame::ReturnMerge)?;
                match value {
                    Some(value) => work.expr(self.budget, *value)?,
                    None => work.defer(self.budget, Frame::SetUnit)?,
                }
            }
            ExprKind::Str(parts) => self.enter_string(parts, work)?,
            ExprKind::Field { base, optional, .. } => {
                let optional = *optional;
                work.defer(self.budget, Frame::FieldDone { expr, optional })?;
                work.expr(self.budget, *base)?;
            }
            ExprKind::Index { base, index } => {
                let index = *index;
                work.defer(self.budget, Frame::IndexBaseDone { expr, index })?;
                work.expr(self.budget, *base)?;
            }
            ExprKind::Binary {
                op: ast::BinOp::And | ast::BinOp::Or | ast::BinOp::OrElse,
                lhs,
                rhs,
            } => {
                work.defer(self.budget, Frame::SetUnit)?;
                work.defer(self.budget, Frame::Maybe(*rhs))?;
                work.expr(self.budget, *lhs)?;
            }
            ExprKind::Range { start, end, .. }
            | ExprKind::Binary {
                lhs: start,
                rhs: end,
                ..
            } => {
                work.defer(self.budget, Frame::SetUnit)?;
                work.expr(self.budget, *end)?;
                work.expr(self.budget, *start)?;
            }
            ExprKind::Chain { operands, .. } => {
                work.defer(self.budget, Frame::SetUnit)?;
                for (index, operand) in operands.iter().enumerate().rev() {
                    self.budget.work(1)?;
                    if index < 2 {
                        work.expr(self.budget, *operand)?;
                    } else {
                        work.defer(self.budget, Frame::Maybe(*operand))?;
                    }
                }
            }
            ExprKind::Unary { operand, .. } => {
                work.defer(self.budget, Frame::SetUnit)?;
                work.expr(self.budget, *operand)?;
            }
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                work.defer(
                    self.budget,
                    Frame::IfConditionDone {
                        then_branch: *then_branch,
                        else_branch: *else_branch,
                    },
                )?;
                work.expr(self.budget, *condition)?;
            }
            ExprKind::Match {
                scrutinee, source, ..
            } => self.enter_match(expr, *scrutinee, *source, work)?,
            ExprKind::Block(block) => self.enter_block(expr, block, work)?,
            ExprKind::Closure { params, body, .. } => {
                work.defer(self.budget, Frame::SetUnit)?;
                if work.state.discover_scopes {
                    self.enter_closure_body(expr, params, *body, work)?;
                }
            }
            ExprKind::Try(inner) => {
                work.defer(self.budget, Frame::TryDone(expr))?;
                work.expr(self.budget, *inner)?;
            }
            ExprKind::Spawn(thunk) => self.enter_spawn(expr, *thunk, work)?,
            ExprKind::Scope {
                body,
                deterministic,
            } => self.enter_scope(expr, *body, *deterministic, work)?,
            ExprKind::List(_) => self.enter_elements(expr, AggregateKind::Elements, work)?,
            ExprKind::Tuple(_) => self.enter_elements(expr, AggregateKind::Fields, work)?,
            ExprKind::MapLit(_) => self.start_map(expr, work)?,
            ExprKind::Call { .. } => self.enter_call(expr, None, work)?,
            ExprKind::MethodCall { base, optional, .. } => {
                if *optional {
                    work.defer(self.budget, Frame::OptionalCall { call: expr })?;
                    work.expr(self.budget, *base)?;
                } else {
                    self.enter_call(expr, Some(*base), work)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn finish_return(
        &mut self,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let reached = !std::mem::replace(&mut work.diverged, true);
        if work.state.returns.is_none() {
            return self.budget.poll();
        }
        if reached {
            self.workspace
                .return_frame_add(self.budget, work.state.returns, work.value)?;
            self.workspace
                .return_frame_add_env(self.budget, work.state.returns, work.env)?;
        }
        self.budget.poll()
    }

    pub(super) fn finish_field(
        &mut self,
        expr: ExprId,
        optional: bool,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        self.budget.lookup(4)?;
        work.value = match self
            .tables(work.module)
            .field_resolutions
            .get(&expr)
            .copied()
        {
            Some(field) if optional => {
                let value = self.variant_payload(work.value, self.option_variant("Some")?)?;
                let value =
                    self.workspace
                        .value_projected(self.budget, value, Projection::Field(field))?;
                self.wrap_option(value)?
            }
            Some(field) => {
                self.workspace
                    .value_projected(self.budget, work.value, Projection::Field(field))?
            }
            None => self.channel_result_or_default(work.module, expr)?,
        };
        Ok(())
    }

    pub(super) fn finish_index_base(
        &mut self,
        expr: ExprId,
        index: ExprId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let base = work.value;
        work.defer(self.budget, Frame::IndexDone { expr, index, base })?;
        work.expr(self.budget, index)
    }

    pub(super) fn finish_index(
        &mut self,
        expr: ExprId,
        index: ExprId,
        base: ValueId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let element = Projection::Element(self.index_key(work.module, index));
        self.budget.lookup(4)?;
        work.value = match self.tables(work.module).index_kind.get(&expr) {
            Some(IndexKind::ListSlice) => {
                let value =
                    self.workspace
                        .value_projected(self.budget, base, Projection::ANY_ELEMENT)?;
                self.workspace
                    .value_prefixed(self.budget, value, Projection::ANY_ELEMENT)?
            }
            Some(IndexKind::ListIndex | IndexKind::MapKey) => {
                self.workspace.value_projected(self.budget, base, element)?
            }
            None => self.channel_result_or_default(work.module, expr)?,
        };
        Ok(())
    }

    pub(super) fn finish_if_condition(
        &mut self,
        then_branch: ExprId,
        else_branch: Option<ExprId>,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let original = work.env;
        let diverged = work.diverged;
        work.defer(
            self.budget,
            Frame::IfThenDone {
                else_branch,
                original,
                diverged,
            },
        )?;
        work.expr(self.budget, then_branch)
    }

    pub(super) fn finish_if_then(
        &mut self,
        else_branch: Option<ExprId>,
        original: EnvId,
        diverged: bool,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let then_value = work.value;
        let then_env = work.env;
        let then_diverged = std::mem::replace(&mut work.diverged, diverged);
        work.env = original;
        work.defer(
            self.budget,
            Frame::IfElseDone {
                then_value,
                then_env,
                then_diverged,
            },
        )?;
        match else_branch {
            Some(other) => work.expr(self.budget, other),
            None => work.defer(self.budget, Frame::SetUnit),
        }
    }

    pub(super) fn finish_if_else(
        &mut self,
        then_value: ValueId,
        then_env: EnvId,
        then_diverged: bool,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        if work.diverged && !then_diverged {
            work.value = then_value;
            work.env = then_env;
            work.diverged = false;
        } else if !then_diverged || work.diverged {
            work.value = self
                .workspace
                .value_merge(self.budget, then_value, work.value)?;
            work.env = self.workspace.env_merge(self.budget, then_env, work.env)?;
        }
        Ok(())
    }

    pub(super) fn next_match_arm(
        &mut self,
        mut state: MatchState,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        if state.arm == 0 {
            state.scrutinee = work.value;
            state.original = work.env;
            state.entry_diverged = work.diverged;
        }
        let ExprKind::Match { arms, .. } = &self.ast(work.module).expr(state.expr).kind else {
            return Err(self.budget.stop_error(CompilerError::Invalidated));
        };
        let Some(next) = arms.get(state.arm) else {
            match state.merged {
                Some(merged) => {
                    work.env = merged;
                    work.diverged = false;
                }
                None => {
                    work.env = state.original;
                    work.diverged = true;
                }
            }
            work.value = self.workspace.value_join_list(self.budget, state.values)?;
            return Ok(());
        };
        let (pat, guard, body) = (next.pat, next.guard, next.body);
        work.env = state.original;
        work.diverged = state.entry_diverged;
        work.env = self.bind_pattern(
            work.module,
            pat,
            state.scrutinee,
            work.env,
            work.state.suspensions,
        )?;
        state.arm = state
            .arm
            .checked_add(1)
            .ok_or_else(|| self.budget.overflow_error())?;
        if let Some(guard) = guard {
            work.defer(self.budget, Frame::MatchGuardDone { state, pat, body })?;
            return work.expr(self.budget, guard);
        }
        self.enter_match_body(state, pat, body, work)
    }

    /// A later arm starts from what this guard may have assigned before it failed.
    pub(super) fn finish_match_guard(
        &mut self,
        mut state: MatchState,
        pat: ast::PatId,
        body: ExprId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        if !work.diverged {
            state.original = self
                .workspace
                .env_merge(self.budget, state.original, work.env)?;
        }
        self.enter_match_body(state, pat, body, work)
    }

    pub(super) fn finish_match_arm(
        &mut self,
        mut state: MatchState,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        if !work.diverged {
            state.values = self
                .workspace
                .value_list_push(self.budget, state.values, work.value)?;
            state.merged = Some(match state.merged {
                Some(merged) => self.workspace.env_merge(self.budget, merged, work.env)?,
                None => work.env,
            });
        }
        work.defer(self.budget, Frame::MatchNext(state))
    }

    pub(super) fn finish_closure(
        &mut self,
        caller: Caller,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        work.state.returns = self
            .workspace
            .return_frame_discard(self.budget, work.state.returns)?;
        work.restore(caller);
        Ok(())
    }

    pub(super) fn finish_try(
        &mut self,
        expr: ExprId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        self.budget.lookup(4)?;
        if let Some(target) = self
            .tables(work.module)
            .call_resolutions
            .get(&expr)
            .map(|call| call.target)
        {
            return self.enter_try_conversion(expr, target, work);
        }
        let returned = self.variant_payload(work.value, self.result_variant("Err")?)?;
        self.add_try_return(returned, work)?;
        work.value = self.variant_payload(work.value, self.result_variant("Ok")?)?;
        Ok(())
    }

    pub(super) fn finish_try_conversion(
        &mut self,
        ok: ValueId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        self.add_try_return(work.value, work)?;
        work.value = ok;
        Ok(())
    }

    pub(super) fn finish_spawn(
        &mut self,
        caller: Caller,
        suspensions: u64,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        work.state.suspensions = suspensions;
        self.merge_returned(work)?;
        work.value =
            self.workspace
                .value_prefixed(self.budget, work.value, Projection::TaskResult)?;
        work.restore(caller);
        Ok(())
    }

    pub(super) fn finish_scope_suspend(
        &mut self,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        self.budget.work(1)?;
        work.cross_suspension(self.budget)?;
        self.budget.poll()
    }

    pub(super) fn finish_scope(
        &mut self,
        caller: Caller,
        original: WalkState,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let facts = work
            .state
            .facts
            .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
        self.report(facts)?;
        work.state = original;
        work.restore(caller);
        Ok(())
    }

    pub(super) fn next_element(
        &mut self,
        state: ElementState,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let (ExprKind::Tuple(items) | ExprKind::List(items)) =
            &self.ast(work.module).expr(state.expr).kind
        else {
            return Err(self.budget.stop_error(CompilerError::Invalidated));
        };
        let Some(item) = items.get(state.index).copied() else {
            work.value = self
                .workspace
                .value_from_list(self.budget, state.values, state.kind)?;
            return Ok(());
        };
        work.defer(self.budget, Frame::ElementDone(state))?;
        work.expr(self.budget, item)
    }

    pub(super) fn finish_element(
        &mut self,
        state: ElementState,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let values = self
            .workspace
            .value_list_push(self.budget, state.values, work.value)?;
        let index = state
            .index
            .checked_add(1)
            .ok_or_else(|| self.budget.overflow_error())?;
        work.defer(
            self.budget,
            Frame::ElementNext(ElementState {
                index,
                values,
                ..state
            }),
        )
    }

    fn enter_match_body(
        &mut self,
        state: MatchState,
        pat: ast::PatId,
        body: ExprId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        work.defer(self.budget, Frame::MatchArmDone(state))?;
        work.expr(self.budget, body)?;
        let span = self.ast(work.module).pat(pat).span;
        work.defer(self.budget, Frame::Cleanup(span))
    }

    fn enter_missing(
        &mut self,
        children: &[ExprId],
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        if children.is_empty() {
            work.value = self.workspace.value_unknown(self.budget)?;
        } else {
            work.defer(self.budget, Frame::SetUnknown)?;
        }
        for &child in children.iter().rev() {
            self.budget.work(1)?;
            work.expr(self.budget, child)?;
        }
        Ok(())
    }

    fn enter_string(
        &mut self,
        parts: &[ast::StrPart],
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        work.defer(self.budget, Frame::SetUnit)?;
        for part in parts.iter().rev() {
            self.budget.work(1)?;
            if let ast::StrPart::Hole { expr, .. } = part {
                work.expr(self.budget, *expr)?;
            }
        }
        Ok(())
    }

    fn enter_match(
        &mut self,
        expr: ExprId,
        scrutinee: ExprId,
        source: ast::MatchSource,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        if source == ast::MatchSource::WhileLet {
            self.enter_drain_loop(expr, work)?;
        }
        work.defer(
            self.budget,
            Frame::MatchNext(MatchState {
                expr,
                arm: 0,
                scrutinee: None,
                original: None,
                entry_diverged: false,
                merged: None,
                values: ValueListId::EMPTY,
            }),
        )?;
        work.expr(self.budget, scrutinee)
    }

    fn enter_block(
        &mut self,
        expr: ExprId,
        block: &ast::Block,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        match block.tail {
            Some(tail) => work.expr(self.budget, tail)?,
            None => work.defer(self.budget, Frame::SetUnit)?,
        }
        for index in (0..block.statements.len()).rev() {
            self.budget.work(1)?;
            work.defer(self.budget, Frame::Stmt { block: expr, index })?;
        }
        Ok(())
    }

    fn enter_closure_body(
        &mut self,
        expr: ExprId,
        params: &[ast::ClosureParam],
        body: ExprId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let module = work.module;
        let mut env = self.closure_env(module, expr, work.env)?;
        for param in params {
            self.budget.work(1)?;
            let site = Site::new(module, self.ast(module).pat(param.pattern).span);
            self.budget.lookup(4)?;
            let value = match self.tables(module).pat_tys.get(&param.pattern) {
                Some(ty) => self.external_value(ty, site)?,
                None => None,
            };
            env = self.bind_pattern(module, param.pattern, value, env, work.state.suspensions)?;
        }
        let caller = work.enter(module, work.owner, env);
        work.state.returns = self
            .workspace
            .return_frame_push(self.budget, work.state.returns)?;
        work.defer(self.budget, Frame::ClosureDone { caller })?;
        work.expr(self.budget, body)?;
        let patterns = params.iter().rev().map(|param| param.pattern);
        self.defer_param_cleanups(module, patterns, work)
    }

    fn enter_spawn(
        &mut self,
        expr: ExprId,
        thunk: ExprId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let module = work.module;
        let ExprKind::Closure { body: block, .. } = &self.ast(module).expr(thunk).kind else {
            return Err(self.budget.stop_error(CompilerError::Invalidated));
        };
        let block = *block;
        let ExprKind::Block(ast::Block {
            tail: Some(body), ..
        }) = &self.ast(module).expr(block).kind
        else {
            return Err(self.budget.stop_error(CompilerError::Invalidated));
        };
        let body = *body;
        let site = Site::new(module, self.ast(module).expr(expr).span);
        let owner = match self.workspace.site_stack_top(work.state.loops) {
            Some(of) => TaskOwner::SpawnMany {
                site,
                of,
                context: work.state.call_context,
            },
            None if work.state.recursive.is_some() => TaskOwner::SpawnRecursive {
                site,
                activation: work.state.recursive,
                context: work.state.call_context,
            },
            None => TaskOwner::Spawn {
                site,
                context: work.state.call_context,
            },
        };
        work.state.spawns = work
            .state
            .spawns
            .checked_add(1)
            .ok_or_else(|| self.budget.overflow_error())?;
        let env = self.closure_env(module, thunk, work.env)?;
        let suspensions = work.state.suspensions;
        let caller = work.enter(module, owner, env);
        work.state.returns = self
            .workspace
            .return_frame_push(self.budget, work.state.returns)?;
        work.defer(
            self.budget,
            Frame::SpawnDone {
                caller,
                suspensions,
            },
        )?;
        work.defer(self.budget, Frame::FinishTask(block))?;
        work.expr(self.budget, body)
    }

    fn enter_scope(
        &mut self,
        expr: ExprId,
        body: ExprId,
        deterministic: bool,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let module = work.module;
        work.defer(self.budget, Frame::ScopeSuspend)?;
        work.expr(self.budget, body)?;
        if deterministic && work.state.discover_scopes {
            let args = self.workspace.type_stack_top(work.state.type_args);
            let type_args = self.workspace.type_stack_push(self.budget, None, args)?;
            let facts = self.workspace.facts_start(
                module,
                Site::new(module, self.ast(module).expr(expr).span),
                body,
            );
            let original = work.state;
            work.state = WalkState::scope(facts, type_args);
            let caller = work.enter(
                module,
                TaskOwner::Scope(Site::new(module, self.ast(module).expr(expr).span)),
                work.env,
            );
            work.defer(self.budget, Frame::ScopeDone { caller, original })?;
            work.expr(self.budget, body)?;
        }
        Ok(())
    }

    fn enter_elements(
        &mut self,
        expr: ExprId,
        kind: AggregateKind,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        work.defer(
            self.budget,
            Frame::ElementNext(ElementState {
                expr,
                index: 0,
                kind,
                values: ValueListId::EMPTY,
            }),
        )
    }

    /// A converting `try` returns `Err(convert(error))`, an ordinary call of the `Err` payload.
    fn enter_try_conversion(
        &mut self,
        expr: ExprId,
        target: CallTarget,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let module = work.module;
        let payload = self.variant_payload(work.value, self.result_variant("Err")?)?;
        let ok = self.variant_payload(work.value, self.result_variant("Ok")?)?;
        work.defer(self.budget, Frame::TryConverted { ok })?;
        let site = Site::new(module, self.ast(module).expr(expr).span);
        let CallTarget::Fn(id) = target else {
            self.note_unresolved_call(site, work)?;
            work.value = self.workspace.value_unknown(self.budget)?;
            return Ok(());
        };
        self.note_call_crossing(id, work)?;
        let actuals = self
            .workspace
            .value_list_push(self.budget, ValueListId::EMPTY, payload)?;
        self.check_root_call_aliasing(expr, id, actuals, work)?;
        let type_args = self.call_type_args(module, expr, work.state.type_args)?;
        if work.state.facts.is_some()
            || self.ty_may_hold_channel(&self.world.fn_info(id).return_type)?
        {
            self.enter_named(id, actuals, CallableListId::EMPTY, type_args, site, work)
        } else {
            work.value = None;
            Ok(())
        }
    }

    fn add_try_return(
        &mut self,
        error: ValueId,
        work: &Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let returned = self.wrap_err(error)?;
        if work.state.returns.is_some() {
            self.workspace
                .return_frame_add(self.budget, work.state.returns, returned)?;
            self.workspace
                .return_frame_add_env(self.budget, work.state.returns, work.env)?;
        }
        Ok(())
    }
}
