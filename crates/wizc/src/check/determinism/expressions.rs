use super::driver::{Caller, Frame, MatchState, Traversal};
use super::*;

impl<'budget> Checker<'budget, '_> {
    pub(super) fn enter_expr(
        &mut self,
        expr: ExprId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let module = work.module;
        work.defer(self.budget, Frame::FinishExpr(expr))?;
        match &self.ast(module).expr(expr).kind {
            ExprKind::Missing(children) => {
                if children.is_empty() {
                    work.value = self.workspace.value_unknown(self.budget)?;
                } else {
                    work.defer(self.budget, Frame::SetUnknown)?;
                }
                for &child in children.iter().rev() {
                    self.budget.work(1)?;
                    work.expr(self.budget, child)?;
                }
            }
            ExprKind::Hole => {
                work.value = self.workspace.value_unknown(self.budget)?;
            }
            ExprKind::Break
            | ExprKind::Continue
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_) => work.value = None,
            ExprKind::Name(_) => work.value = self.name_value(module, expr, work.env)?,
            ExprKind::Return(value) => {
                let value = *value;
                work.defer(self.budget, Frame::ReturnMerge)?;
                match value {
                    Some(value) => work.expr(self.budget, value)?,
                    None => work.defer(self.budget, Frame::SetUnit)?,
                }
            }
            ExprKind::Str(parts) => {
                work.defer(self.budget, Frame::SetUnit)?;
                for part in parts.iter().rev() {
                    self.budget.work(1)?;
                    if let ast::StrPart::Hole { expr, .. } = part {
                        work.expr(self.budget, *expr)?;
                    }
                }
            }
            ExprKind::Field { base, optional, .. } => {
                let (base, optional) = (*base, *optional);
                work.defer(self.budget, Frame::FieldDone { expr, optional })?;
                work.expr(self.budget, base)?;
            }
            ExprKind::Index { base, index } => {
                let (base, index) = (*base, *index);
                work.defer(self.budget, Frame::IndexBaseDone { expr, index })?;
                work.expr(self.budget, base)?;
            }
            ExprKind::Range { start, end, .. }
            | ExprKind::Binary {
                lhs: start,
                rhs: end,
                ..
            } => {
                let (start, end) = (*start, *end);
                work.defer(self.budget, Frame::SetUnit)?;
                work.expr(self.budget, end)?;
                work.expr(self.budget, start)?;
            }
            ExprKind::Chain { operands, .. } => {
                work.defer(self.budget, Frame::SetUnit)?;
                for operand in operands.iter().rev() {
                    self.budget.work(1)?;
                    work.expr(self.budget, *operand)?;
                }
            }
            ExprKind::Unary { operand, .. } => {
                let operand = *operand;
                work.defer(self.budget, Frame::SetUnit)?;
                work.expr(self.budget, operand)?;
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                let (cond, then_branch, else_branch) = (*cond, *then_branch, *else_branch);
                work.defer(
                    self.budget,
                    Frame::IfConditionDone {
                        then_branch,
                        else_branch,
                    },
                )?;
                work.expr(self.budget, cond)?;
            }
            ExprKind::Match {
                scrutinee, source, ..
            } => {
                let scrutinee = *scrutinee;
                if *source == ast::MatchSource::WhileLet {
                    self.enter_drain_loop(expr, work)?;
                }
                work.defer(
                    self.budget,
                    Frame::MatchNext(MatchState {
                        expr,
                        arm: 0,
                        scrutinee: None,
                        original: None,
                        merged: None,
                        values: ValueListId::EMPTY,
                    }),
                )?;
                work.expr(self.budget, scrutinee)?;
            }
            ExprKind::Block(block) => {
                match block.tail {
                    Some(tail) => work.expr(self.budget, tail)?,
                    None => work.defer(self.budget, Frame::SetUnit)?,
                }
                for index in (0..block.stmts.len()).rev() {
                    self.budget.work(1)?;
                    work.defer(self.budget, Frame::Stmt { block: expr, index })?;
                }
            }
            ExprKind::Closure { params, body, .. } => {
                let body = *body;
                work.defer(self.budget, Frame::SetUnit)?;
                if work.state.discover_scopes {
                    let mut env = self.closure_env(module, expr, work.env)?;
                    for param in params {
                        self.budget.work(1)?;
                        let site = Site::new(module, self.ast(module).pat(param.pattern).span);
                        self.budget.lookup(4)?;
                        let value = match self.tables(module).pat_tys.get(&param.pattern) {
                            Some(ty) => self.external_value(ty, site)?,
                            None => None,
                        };
                        env = self.bind_pattern(
                            module,
                            param.pattern,
                            value,
                            env,
                            work.state.suspensions,
                        )?;
                    }
                    let caller = work.enter(module, work.owner, env);
                    work.state.returns = self
                        .workspace
                        .return_frame_push(self.budget, work.state.returns)?;
                    work.defer(self.budget, Frame::ClosureDone { caller })?;
                    work.expr(self.budget, body)?;
                    for param in params.iter().rev() {
                        self.budget.work(1)?;
                        let span = self.ast(module).pat(param.pattern).span;
                        work.defer(self.budget, Frame::Cleanup(span))?;
                    }
                }
            }
            ExprKind::Try(inner) => {
                let inner = *inner;
                work.defer(self.budget, Frame::TryDone(expr))?;
                work.expr(self.budget, inner)?;
            }
            ExprKind::Spawn(thunk) => {
                let thunk = *thunk;
                let ExprKind::Closure { body, .. } = &self.ast(module).expr(thunk).kind else {
                    return Err(self.budget.stop_error(CompilerError::Invalidated));
                };
                let body = *body;
                let site = Site::new(module, self.ast(module).expr(expr).span);
                let owner = match self.workspace.site_stack_top(work.state.loops) {
                    Some(of) => Owner::SpawnMany { site, of },
                    None => Owner::Spawn(site),
                };
                let env = self.closure_env(module, thunk, work.env)?;
                let caller = work.enter(module, owner, env);
                work.state.returns = self
                    .workspace
                    .return_frame_push(self.budget, work.state.returns)?;
                work.defer(self.budget, Frame::SpawnDone { caller })?;
                work.expr(self.budget, body)?;
            }
            ExprKind::Scope {
                body,
                deterministic,
            } => {
                let (body, deterministic) = (*body, *deterministic);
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
                        Owner::Scope(Site::new(module, self.ast(module).expr(expr).span)),
                        work.env,
                    );
                    work.defer(self.budget, Frame::ScopeDone { caller, original })?;
                    work.expr(self.budget, body)?;
                }
            }
            ExprKind::List(_) => work.defer(
                self.budget,
                Frame::ElementNext {
                    expr,
                    index: 0,
                    tuple: false,
                    values: ValueListId::EMPTY,
                },
            )?,
            ExprKind::Tuple(_) => work.defer(
                self.budget,
                Frame::ElementNext {
                    expr,
                    index: 0,
                    tuple: true,
                    values: ValueListId::EMPTY,
                },
            )?,
            ExprKind::MapLit(_) => self.start_map(expr, work)?,
            ExprKind::Call { callee, .. } => {
                self.enter_call(expr, Some(*callee), None, false, work)?;
            }
            ExprKind::MethodCall { base, optional, .. } => {
                self.enter_call(expr, None, Some(*base), *optional, work)?;
            }
        }
        Ok(())
    }

    pub(super) fn finish_return(
        &mut self,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        if work.state.returns.is_none() {
            return self.budget.poll();
        }
        self.workspace
            .return_frame_add(self.budget, work.state.returns, work.value)?;
        self.budget.poll()
    }

    pub(super) fn finish_field(
        &mut self,
        expr: ExprId,
        optional: bool,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        self.budget.lookup(4)?;
        work.value = match self.tables(work.module).field_res.get(&expr).copied() {
            Some(field) if optional => {
                let value = self.workspace.value_projected(
                    self.budget,
                    work.value,
                    self.option_variant("Some")?,
                )?;
                let value =
                    self.workspace
                        .value_projected(self.budget, value, Projection::Field(0))?;
                let value =
                    self.workspace
                        .value_projected(self.budget, value, Projection::Field(field))?;
                let value =
                    self.workspace
                        .value_prefixed(self.budget, value, Projection::Field(0))?;
                self.workspace
                    .value_prefixed(self.budget, value, self.option_variant("Some")?)?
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
                let value = self.workspace.value_projected(
                    self.budget,
                    base,
                    Projection::Element(IndexKey::Any),
                )?;
                self.workspace.value_prefixed(
                    self.budget,
                    value,
                    Projection::Element(IndexKey::Any),
                )?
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
        work.defer(
            self.budget,
            Frame::IfThenDone {
                else_branch,
                original,
            },
        )?;
        work.expr(self.budget, then_branch)
    }

    pub(super) fn finish_if_then(
        &mut self,
        else_branch: Option<ExprId>,
        original: EnvId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let then_value = work.value;
        let then_env = work.env;
        work.env = original;
        work.defer(
            self.budget,
            Frame::IfElseDone {
                then_value,
                then_env,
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
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        work.value = self
            .workspace
            .value_merge(self.budget, then_value, work.value)?;
        work.env = self.workspace.env_merge(self.budget, then_env, work.env)?;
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
            state.merged = work.env;
        }
        let ExprKind::Match { arms, .. } = &self.ast(work.module).expr(state.expr).kind else {
            return Err(self.budget.stop_error(CompilerError::Invalidated));
        };
        let Some(next) = arms.get(state.arm) else {
            work.env = state.merged;
            work.value = self.workspace.value_join_list(self.budget, state.values)?;
            return Ok(());
        };
        let (pat, guard, body) = (next.pat, next.guard, next.body);
        work.env = state.original;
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
        work.defer(self.budget, Frame::MatchArmDone(state))?;
        work.expr(self.budget, body)?;
        let span = self.ast(work.module).pat(pat).span;
        work.defer(self.budget, Frame::Cleanup(span))?;
        if let Some(guard) = guard {
            work.expr(self.budget, guard)?;
        }
        Ok(())
    }

    pub(super) fn finish_match_arm(
        &mut self,
        mut state: MatchState,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        state.values = self
            .workspace
            .value_list_push(self.budget, state.values, work.value)?;
        state.merged = self
            .workspace
            .env_merge(self.budget, state.merged, work.env)?;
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
            .call_res
            .get(&expr)
            .map(|call| call.target)
        {
            return self.enter_try_conversion(expr, target, work);
        }
        let returned =
            self.workspace
                .value_projected(self.budget, work.value, self.result_variant("Err")?)?;
        let returned =
            self.workspace
                .value_projected(self.budget, returned, Projection::Field(0))?;
        let returned =
            self.workspace
                .value_prefixed(self.budget, returned, Projection::Field(0))?;
        let returned =
            self.workspace
                .value_prefixed(self.budget, returned, self.result_variant("Err")?)?;
        if work.state.returns.is_some() {
            self.workspace
                .return_frame_add(self.budget, work.state.returns, returned)?;
        }
        let value =
            self.workspace
                .value_projected(self.budget, work.value, self.result_variant("Ok")?)?;
        work.value = self
            .workspace
            .value_projected(self.budget, value, Projection::Field(0))?;
        Ok(())
    }

    pub(super) fn finish_try_conversion(
        &mut self,
        ok: ValueId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let returned =
            self.workspace
                .value_prefixed(self.budget, work.value, Projection::Field(0))?;
        let returned =
            self.workspace
                .value_prefixed(self.budget, returned, self.result_variant("Err")?)?;
        if work.state.returns.is_some() {
            self.workspace
                .return_frame_add(self.budget, work.state.returns, returned)?;
        }
        work.value = ok;
        Ok(())
    }

    pub(super) fn finish_spawn(
        &mut self,
        caller: Caller,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let (returned, parent) = self
            .workspace
            .return_frame_pop(self.budget, work.state.returns)?;
        work.state.returns = parent;
        work.value = self
            .workspace
            .value_merge(self.budget, work.value, returned)?;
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
        work.state.suspensions = work
            .state
            .suspensions
            .checked_add(1)
            .ok_or_else(|| self.budget.overflow_error())?;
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
        expr: ExprId,
        index: usize,
        tuple: bool,
        values: ValueListId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let (ExprKind::Tuple(items) | ExprKind::List(items)) =
            &self.ast(work.module).expr(expr).kind
        else {
            return Err(self.budget.stop_error(CompilerError::Invalidated));
        };
        let Some(item) = items.get(index).copied() else {
            let kind = if tuple {
                AggregateKind::Fields
            } else {
                AggregateKind::Elements
            };
            work.value = self.workspace.value_from_list(self.budget, values, kind)?;
            return Ok(());
        };
        work.defer(
            self.budget,
            Frame::ElementDone {
                expr,
                index,
                tuple,
                values,
            },
        )?;
        work.expr(self.budget, item)
    }

    pub(super) fn finish_element(
        &mut self,
        expr: ExprId,
        index: usize,
        tuple: bool,
        values: ValueListId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let values = self
            .workspace
            .value_list_push(self.budget, values, work.value)?;
        let next = index
            .checked_add(1)
            .ok_or_else(|| self.budget.overflow_error())?;
        work.defer(
            self.budget,
            Frame::ElementNext {
                expr,
                index: next,
                tuple,
                values,
            },
        )
    }

    /// A converting `try` returns `Err(convert(error))`: the conversion is an
    /// ordinary call of the operand's `Err` payload.
    fn enter_try_conversion(
        &mut self,
        expr: ExprId,
        target: CallTarget,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let module = work.module;
        let payload =
            self.workspace
                .value_projected(self.budget, work.value, self.result_variant("Err")?)?;
        let payload = self
            .workspace
            .value_projected(self.budget, payload, Projection::Field(0))?;
        let ok =
            self.workspace
                .value_projected(self.budget, work.value, self.result_variant("Ok")?)?;
        let ok = self
            .workspace
            .value_projected(self.budget, ok, Projection::Field(0))?;
        work.defer(self.budget, Frame::TryConverted { ok })?;
        let site = Site::new(module, self.ast(module).expr(expr).span);
        let CallTarget::Fn(id) = target else {
            // A conversion through a bound reaches whichever implementation
            // the caller's type argument selects.
            work.state.suspensions = work
                .state
                .suspensions
                .checked_add(1)
                .ok_or_else(|| self.budget.overflow_error())?;
            if let Some(mut facts) = work.state.facts {
                self.workspace
                    .fact_unknown(self.budget, &mut facts, UnknownKind::Call, site)?;
                work.state.facts = Some(facts);
            }
            work.value = self.workspace.value_unknown(self.budget)?;
            return Ok(());
        };
        if self.call_crosses(id)? {
            work.state.suspensions = work
                .state
                .suspensions
                .checked_add(1)
                .ok_or_else(|| self.budget.overflow_error())?;
        }
        let actuals = self
            .workspace
            .value_list_push(self.budget, ValueListId::EMPTY, payload)?;
        if work.state.discover_scopes && work.state.call_context.is_none() && self.read_reach(id)? {
            self.check_channel_aliasing(module, expr, id, actuals)?;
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
        if work.state.facts.is_some() || self.ty_may_hold_channel(&self.world.fn_info(id).ret)? {
            self.enter_named(id, actuals, CallableListId::EMPTY, type_args, site, work)
        } else {
            work.value = None;
            Ok(())
        }
    }
}
