use super::*;

#[derive(Clone, Copy)]
pub(super) struct Caller {
    pub(super) module: ModuleId,
    pub(super) owner: Owner,
    pub(super) env: EnvId,
}

#[derive(Clone, Copy)]
pub(super) struct MatchState {
    pub(super) expr: ExprId,
    pub(super) arm: usize,
    pub(super) scrutinee: ValueId,
    pub(super) original: EnvId,
    pub(super) merged: EnvId,
    pub(super) values: ValueListId,
}

/// One walk of a loop body, from `entry`, with the lengths its facts and
/// diagnostics had when it began.
#[derive(Clone, Copy)]
pub(super) struct LoopTurn {
    pub(super) entry: EnvId,
    pub(super) number: u32,
    pub(super) facts: Option<ScopeFacts>,
    pub(super) diagnostics: usize,
}

#[derive(Clone, Copy)]
pub(super) struct CallableState {
    pub(super) call: ExprId,
    pub(super) targets: Segment,
    pub(super) index: usize,
    pub(super) actuals: ValueListId,
    pub(super) callable_actuals: CallableListId,
    pub(super) results: ValueListId,
}

#[derive(Clone, Copy)]
pub(super) struct MapState {
    pub(super) expr: ExprId,
    pub(super) index: usize,
    pub(super) found: ValueId,
    pub(super) entries: MapListId,
}

#[derive(Clone, Copy)]
pub(super) enum Frame<'key> {
    Expr(ExprId),
    SetUnit,
    SetUnknown,
    FinishExpr(ExprId),
    RestoreFinished {
        expr: ExprId,
        value: ValueId,
    },
    ReturnMerge,
    FieldDone {
        expr: ExprId,
        optional: bool,
    },
    IndexBaseDone {
        expr: ExprId,
        index: ExprId,
    },
    IndexDone {
        expr: ExprId,
        index: ExprId,
        base: ValueId,
    },
    IfConditionDone {
        then_branch: ExprId,
        else_branch: Option<ExprId>,
    },
    IfThenDone {
        else_branch: Option<ExprId>,
        original: EnvId,
    },
    IfElseDone {
        then_value: ValueId,
        then_env: EnvId,
    },
    MatchNext(MatchState),
    MatchArmDone(MatchState),
    DrainDone {
        receiver: ExprId,
    },
    ClosureDone {
        caller: Caller,
    },
    TryDone(ExprId),
    /// A converting `try` whose conversion returned; `ok` is the operand's
    /// `Ok` payload, the `try`'s value.
    TryConverted {
        ok: ValueId,
    },
    SpawnDone {
        caller: Caller,
    },
    ScopeSuspend,
    ScopeDone {
        caller: Caller,
        original: WalkState,
    },
    ElementNext {
        expr: ExprId,
        index: usize,
        tuple: bool,
        values: ValueListId,
    },
    ElementDone {
        expr: ExprId,
        index: usize,
        tuple: bool,
        values: ValueListId,
    },
    Stmt {
        block: ExprId,
        index: usize,
    },
    LetDone {
        target: PatId,
        value: ExprId,
    },
    AssignDone {
        target: ExprId,
        value: ExprId,
    },
    Cleanup(Span),
    LoopPop,
    IterValueDone {
        pat: PatId,
        iterable: ExprId,
        body: ExprId,
        inout: bool,
    },
    IterBodyDone {
        pat: PatId,
        iterable: ExprId,
        body: ExprId,
        inout: bool,
        iterable_value: ValueId,
        turn: LoopTurn,
    },
    WhileConditionDone {
        condition: ExprId,
        body: ExprId,
        turn: LoopTurn,
    },
    WhileBodyDone {
        condition: ExprId,
        body: ExprId,
        turn: LoopTurn,
        after_condition: EnvId,
    },
    LoopBodyDone {
        body: ExprId,
        turn: LoopTurn,
    },
    CallableNext(CallableState),
    CallableDone(CallableState),
    ClosureCallDone {
        caller: Caller,
    },
    CallReceiverDone {
        call: ExprId,
        receiver: ExprId,
        optional: bool,
    },
    CallNextArg {
        call: ExprId,
        index: usize,
        receiver_value: ValueId,
        arg_values: ValueListId,
        optional: bool,
    },
    CallArgDone {
        call: ExprId,
        next: usize,
        receiver_value: ValueId,
        arg_values: ValueListId,
        optional: bool,
    },
    OptionalWrap,
    ApplyBuiltinMutation {
        call: ExprId,
        actuals: ValueListId,
        kind: world::Builtin,
    },
    ApplyNamedMutations {
        call: ExprId,
        actuals: ValueListId,
        function: FnId,
    },
    UnknownCallResult {
        call: ExprId,
    },
    NamedDone {
        function: FnId,
        actuals: ValueListId,
        discover: bool,
        caller: Caller,
    },
    BuiltinResult {
        call: ExprId,
        builtin: BuiltinId,
        actuals: ValueListId,
    },
    MapNext(MapState),
    MapKeyDone {
        state: MapState,
        key: ExprId,
        value: ExprId,
    },
    MapValueDone {
        state: MapState,
        key: IndexKey<'key>,
        value: ExprId,
    },
    MapCleanupNext {
        entries: MapListId,
        current: MapListId,
        at: Site,
        found: ValueId,
    },
}

pub(super) struct Traversal<'pending> {
    pending: Stack<Frame<'pending>>,
    pub(super) module: ModuleId,
    pub(super) owner: Owner,
    pub(super) env: EnvId,
    pub(super) state: WalkState,
    pub(super) value: ValueId,
    pub(super) actuals: ValueListId,
}

impl<'pending> Traversal<'pending> {
    pub(super) fn defer(
        &mut self,
        budget: &dyn Budget,
        frame: Frame<'pending>,
    ) -> Result<(), CompilerError> {
        self.pending.push(budget, frame)
    }

    pub(super) fn expr(&mut self, budget: &dyn Budget, expr: ExprId) -> Result<(), CompilerError> {
        self.defer(budget, Frame::Expr(expr))
    }

    pub(super) fn enter(&mut self, module: ModuleId, owner: Owner, env: EnvId) -> Caller {
        Caller {
            module: std::mem::replace(&mut self.module, module),
            owner: std::mem::replace(&mut self.owner, owner),
            env: std::mem::replace(&mut self.env, env),
        }
    }

    pub(super) fn restore(&mut self, caller: Caller) {
        self.module = caller.module;
        self.owner = caller.owner;
        self.env = caller.env;
    }
}

impl<'budget> Checker<'budget, '_> {
    pub(super) fn walk_expr(
        &mut self,
        module: ModuleId,
        expr: ExprId,
        env: &mut EnvId,
        owner: Owner,
        state: &mut WalkState,
    ) -> Result<ValueId, CompilerError> {
        let pending = Stack::new(self.budget)?;
        let mut work = Traversal {
            pending,
            module,
            owner,
            env: *env,
            state: *state,
            value: None,
            actuals: ValueListId::EMPTY,
        };
        if let Err(error) = work.expr(self.budget, expr) {
            return work.pending.finish(self.budget, Err(error));
        }
        let result = (|| {
            while let Some(frame) = work.pending.pop(self.budget)? {
                self.resume(frame, &mut work)?;
            }
            self.budget.poll()
        })();
        let final_state = work.state;
        let final_env = work.env;
        let value = work.value;
        let result = work.pending.finish(
            self.budget,
            result.map(|()| (final_env, final_state, value)),
        )?;
        *env = result.0;
        *state = result.1;
        Ok(result.2)
    }

    fn resume(
        &mut self,
        frame: Frame<'budget>,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        self.budget.work(1)?;
        match frame {
            Frame::Expr(expr) => self.enter_expr(expr, work),
            Frame::SetUnit => {
                work.value = None;
                self.budget.poll()
            }
            Frame::SetUnknown => {
                work.value = self.workspace.value_unknown(self.budget)?;
                Ok(())
            }
            Frame::FinishExpr(expr) => self.finish_expr(expr, work),
            Frame::RestoreFinished { expr, value } => self.restore_finished(expr, value, work),
            Frame::ReturnMerge => self.finish_return(work),
            Frame::FieldDone { expr, optional } => self.finish_field(expr, optional, work),
            Frame::IndexBaseDone { expr, index } => self.finish_index_base(expr, index, work),
            Frame::IndexDone { expr, index, base } => self.finish_index(expr, index, base, work),
            Frame::IfConditionDone {
                then_branch,
                else_branch,
            } => self.finish_if_condition(then_branch, else_branch, work),
            Frame::IfThenDone {
                else_branch,
                original,
            } => self.finish_if_then(else_branch, original, work),
            Frame::IfElseDone {
                then_value,
                then_env,
            } => self.finish_if_else(then_value, then_env, work),
            Frame::MatchNext(state) => self.next_match_arm(state, work),
            Frame::MatchArmDone(state) => self.finish_match_arm(state, work),
            Frame::DrainDone { receiver } => self.finish_drain(receiver, work),
            Frame::ClosureDone { caller } => self.finish_closure(caller, work),
            Frame::TryDone(expr) => self.finish_try(expr, work),
            Frame::TryConverted { ok } => self.finish_try_conversion(ok, work),
            Frame::SpawnDone { caller } => self.finish_spawn(caller, work),
            Frame::ScopeSuspend => self.finish_scope_suspend(work),
            Frame::ScopeDone { caller, original } => self.finish_scope(caller, original, work),
            Frame::ElementNext {
                expr,
                index,
                tuple,
                values,
            } => self.next_element(expr, index, tuple, values, work),
            Frame::ElementDone {
                expr,
                index,
                tuple,
                values,
            } => self.finish_element(expr, index, tuple, values, work),
            Frame::Stmt { block, index } => self.enter_stmt(block, index, work),
            Frame::LetDone { target, value } => self.finish_let(target, value, work),
            Frame::AssignDone { target, value } => self.finish_assign(target, value, work),
            Frame::Cleanup(span) => self.enter_cleanup(span, work),
            Frame::LoopPop => self.finish_loop(work),
            Frame::IterValueDone {
                pat,
                iterable,
                body,
                inout,
            } => self.finish_iter_value(pat, iterable, body, inout, work),
            Frame::IterBodyDone {
                pat,
                iterable,
                body,
                inout,
                iterable_value,
                turn,
            } => self.finish_iter_body(pat, iterable, body, inout, iterable_value, turn, work),
            Frame::WhileConditionDone {
                condition,
                body,
                turn,
            } => self.finish_while_condition(condition, body, turn, work),
            Frame::WhileBodyDone {
                condition,
                body,
                turn,
                after_condition,
            } => self.finish_while_body(condition, body, turn, after_condition, work),
            Frame::LoopBodyDone { body, turn } => self.finish_loop_body(body, turn, work),
            Frame::CallableNext(state) => self.next_callable(state, work),
            Frame::CallableDone(state) => self.finish_callable(state, work),
            Frame::ClosureCallDone { caller } => self.finish_closure_call(caller, work),
            Frame::CallReceiverDone {
                call,
                receiver,
                optional,
            } => self.finish_call_receiver(call, receiver, optional, work),
            Frame::CallNextArg {
                call,
                index,
                receiver_value,
                arg_values,
                optional,
            } => self.next_call_arg(call, index, receiver_value, arg_values, optional, work),
            Frame::CallArgDone {
                call,
                next,
                receiver_value,
                arg_values,
                optional,
            } => self.finish_call_arg(call, next, receiver_value, arg_values, optional, work),
            Frame::OptionalWrap => self.finish_optional_call(work),
            Frame::ApplyBuiltinMutation {
                call,
                actuals,
                kind,
            } => self.finish_builtin_mutation(call, actuals, kind, work),
            Frame::ApplyNamedMutations {
                call,
                actuals,
                function,
            } => self.finish_named_mutations(call, actuals, function, work),
            Frame::UnknownCallResult { call } => self.finish_unknown_call(call, work),
            Frame::NamedDone {
                function,
                actuals,
                discover,
                caller,
            } => self.finish_named(function, actuals, discover, caller, work),
            Frame::BuiltinResult {
                call,
                builtin,
                actuals,
            } => self.finish_builtin(call, builtin, actuals, work),
            Frame::MapNext(state) => self.next_map_entry(state, work),
            Frame::MapKeyDone { state, key, value } => self.finish_map_key(state, key, value, work),
            Frame::MapValueDone { state, key, value } => {
                self.finish_map_value(state, key, value, work)
            }
            Frame::MapCleanupNext {
                entries,
                current,
                at,
                found,
            } => self.next_map_cleanup(entries, current, at, found, work),
        }
    }

    fn finish_expr(
        &mut self,
        expr: ExprId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let value = work.value;
        work.defer(self.budget, Frame::RestoreFinished { expr, value })?;
        let span = self.ast(work.module).expr(expr).span;
        work.defer(self.budget, Frame::Cleanup(span))
    }

    fn restore_finished(
        &mut self,
        expr: ExprId,
        value: ValueId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        self.budget.lookup(4)?;
        if let Some(slot) = self.tables(work.module).linear_temps.get(&expr) {
            work.env = self.workspace.env_bind_local(
                self.budget,
                work.env,
                *slot,
                value,
                work.state.suspensions,
            )?;
        }
        work.value = value;
        self.budget.poll()
    }
}
