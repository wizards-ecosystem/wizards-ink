use crate::ast::{ExprId, ExprKind, PatId};
use crate::check::types::{BuiltinId, FnId, ModuleId, Ty};
use crate::check::world;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;
use crate::span::Span;

use super::storage::{
    AggregateKind, CallSummary, CallableListId, CallableValueId, CaptureSnapshot, ContextId, EnvId,
    IndexKey, MapListId, Segment, Stack, ValueId, ValueListId,
};
use super::{Checker, ScopeFacts, Site, TaskOwner, WalkState};

#[derive(Clone, Copy)]
pub(super) struct Caller {
    pub(super) module: ModuleId,
    pub(super) owner: TaskOwner,
    pub(super) env: EnvId,
    pub(super) diverged: bool,
}

#[derive(Clone, Copy)]
pub(super) struct MatchState {
    pub(super) expr: ExprId,
    pub(super) arm: usize,
    pub(super) scrutinee: ValueId,
    pub(super) original: EnvId,
    pub(super) entry_diverged: bool,
    pub(super) merged: Option<EnvId>,
    pub(super) values: ValueListId,
}

#[derive(Clone, Copy)]
pub(super) struct ElementState {
    pub(super) expr: ExprId,
    pub(super) index: usize,
    pub(super) kind: AggregateKind,
    pub(super) values: ValueListId,
}

#[derive(Clone, Copy)]
pub(super) struct IterLoop {
    pub(super) site: Site,
    pub(super) pat: PatId,
    pub(super) iterable: ExprId,
    pub(super) body: ExprId,
    pub(super) inout: bool,
}

#[derive(Clone, Copy)]
pub(super) struct CallArgs {
    pub(super) call: ExprId,
    pub(super) index: usize,
    pub(super) receiver_value: ValueId,
    pub(super) arg_values: ValueListId,
}

/// One walk of a loop body, with the lengths its facts and diagnostics had when it began.
#[derive(Clone, Copy)]
pub(super) struct LoopTurn {
    pub(super) entry: EnvId,
    pub(super) entry_diverged: bool,
    pub(super) number: u32,
    pub(super) facts: Option<ScopeFacts>,
    pub(super) diagnostics: usize,
}

#[derive(Clone, Copy)]
pub(super) struct NamedCall {
    pub(super) id: FnId,
    pub(super) actuals: ValueListId,
    pub(super) callable_actuals: CallableListId,
    pub(super) type_args: Segment,
    pub(super) call_site: Site,
}

/// One walk of a named function, with the state it replaced and may need to walk again.
#[derive(Clone, Copy)]
pub(super) struct NamedWalk {
    pub(super) summary: CallSummary,
    pub(super) plural: bool,
    pub(super) spawns: u64,
    pub(super) recursive: ContextId,
    pub(super) turn: LoopTurn,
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
    pub(super) built: ValueId,
    pub(super) entries: MapListId,
}

#[derive(Clone, Copy)]
pub(super) enum Frame<'key> {
    Expr(ExprId),
    /// An operand that may not run: what it assigns joins the state before it.
    Maybe(ExprId),
    MaybeDone {
        before: EnvId,
        diverged: bool,
    },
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
        diverged: bool,
    },
    IfElseDone {
        then_value: ValueId,
        then_env: EnvId,
        then_diverged: bool,
    },
    MatchNext(MatchState),
    MatchGuardDone {
        state: MatchState,
        pat: PatId,
        body: ExprId,
    },
    MatchArmDone(MatchState),
    DrainDone {
        receiver: ExprId,
    },
    ClosureDone {
        caller: Caller,
    },
    TryDone(ExprId),
    /// `ok` is the operand's `Ok` payload, the value of the `try`.
    TryConverted {
        ok: ValueId,
    },
    SpawnDone {
        caller: Caller,
        suspensions: u64,
    },
    ScopeSuspend,
    ScopeDone {
        caller: Caller,
        original: WalkState,
    },
    ElementNext(ElementState),
    ElementDone(ElementState),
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
    AssignPlace {
        target: ExprId,
        value: ValueId,
        callable: Option<CallableValueId>,
    },
    Cleanup(Span),
    /// The unwind half of a `spawn`'s span: the starting task's live slots.
    StarterCleanup(Span),
    /// A spawned task's end: the normal half of the span holds what the task captured.
    FinishTask(ExprId),
    TaskCleanup(Span),
    DropCleanup {
        at: Span,
        unwind: bool,
        index: usize,
    },
    LeafCleanup {
        site: Site,
        leaves: Segment,
        index: usize,
        stored: ValueId,
    },
    LoopPop,
    IterValueDone(IterLoop),
    IterBodyDone {
        iter: IterLoop,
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
        module: ModuleId,
        closure: ExprId,
        captures: CaptureSnapshot,
    },
    CaptureWritesDone {
        args: CallArgs,
        turn: LoopTurn,
    },
    CallReceiverDone {
        call: ExprId,
    },
    OptionalCall {
        call: ExprId,
    },
    CallNextArg(CallArgs),
    CallArgDone(CallArgs),
    OptionalWrap,
    ApplyBuiltinMutation {
        call: ExprId,
        actuals: ValueListId,
        kind: world::Builtin,
    },
    ApplyNamedMutations {
        call: ExprId,
        function: FnId,
    },
    UnknownCallResult {
        call: ExprId,
    },
    NamedDone {
        call: NamedCall,
        summary: CallSummary,
        plural: bool,
        spawns: u64,
        recursive: ContextId,
        turn: LoopTurn,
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
        built: ValueId,
    },
}

pub(super) struct Traversal<'pending> {
    pending: Stack<Frame<'pending>>,
    pub(super) module: ModuleId,
    pub(super) owner: TaskOwner,
    pub(super) env: EnvId,
    pub(super) diverged: bool,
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

    pub(super) fn cross_suspension(&mut self, budget: &dyn Budget) -> Result<(), CompilerError> {
        self.state.suspensions = self
            .state
            .suspensions
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        Ok(())
    }

    pub(super) fn enter(&mut self, module: ModuleId, owner: TaskOwner, env: EnvId) -> Caller {
        Caller {
            module: std::mem::replace(&mut self.module, module),
            owner: std::mem::replace(&mut self.owner, owner),
            env: std::mem::replace(&mut self.env, env),
            diverged: std::mem::replace(&mut self.diverged, false),
        }
    }

    pub(super) fn restore(&mut self, caller: Caller) {
        self.module = caller.module;
        self.owner = caller.owner;
        self.env = caller.env;
        self.diverged = caller.diverged;
    }
}

impl<'budget> Checker<'budget, '_> {
    pub(super) fn walk_expr(
        &mut self,
        module: ModuleId,
        expr: ExprId,
        env: &mut EnvId,
        owner: TaskOwner,
        state: &mut WalkState,
    ) -> Result<ValueId, CompilerError> {
        let pending = Stack::new(self.budget)?;
        let mut work = Traversal {
            pending,
            module,
            owner,
            env: *env,
            diverged: false,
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
            Frame::Maybe(expr) => {
                let (before, diverged) = (work.env, work.diverged);
                work.defer(self.budget, Frame::MaybeDone { before, diverged })?;
                work.expr(self.budget, expr)
            }
            Frame::MaybeDone { before, diverged } => {
                work.env = if work.diverged && !diverged {
                    before
                } else {
                    self.workspace.env_merge(self.budget, before, work.env)?
                };
                work.diverged = diverged;
                Ok(())
            }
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
                diverged,
            } => self.finish_if_then(else_branch, original, diverged, work),
            Frame::IfElseDone {
                then_value,
                then_env,
                then_diverged,
            } => self.finish_if_else(then_value, then_env, then_diverged, work),
            Frame::MatchNext(state) => self.next_match_arm(state, work),
            Frame::MatchGuardDone { state, pat, body } => {
                self.finish_match_guard(state, pat, body, work)
            }
            Frame::MatchArmDone(state) => self.finish_match_arm(state, work),
            Frame::DrainDone { receiver } => self.finish_drain(receiver, work),
            Frame::ClosureDone { caller } => self.finish_closure(caller, work),
            Frame::TryDone(expr) => self.finish_try(expr, work),
            Frame::TryConverted { ok } => self.finish_try_conversion(ok, work),
            Frame::SpawnDone {
                caller,
                suspensions,
            } => self.finish_spawn(caller, suspensions, work),
            Frame::ScopeSuspend => self.finish_scope_suspend(work),
            Frame::ScopeDone { caller, original } => self.finish_scope(caller, original, work),
            Frame::ElementNext(state) => self.next_element(state, work),
            Frame::ElementDone(state) => self.finish_element(state, work),
            Frame::Stmt { block, index } => self.enter_statement(block, index, work),
            Frame::LetDone { target, value } => self.finish_let(target, value, work),
            Frame::AssignDone { target, value } => self.finish_assign(target, value, work),
            Frame::AssignPlace {
                target,
                value,
                callable,
            } => self.assign_target(target, value, callable, work),
            Frame::Cleanup(span) => self.enter_cleanup(span, work),
            Frame::StarterCleanup(span) => self.defer_unwind_drops(span, false, work),
            Frame::FinishTask(block) => self.finish_task(block, work),
            Frame::TaskCleanup(span) => self.defer_normal_drops(span, work),
            Frame::DropCleanup { at, unwind, index } => {
                self.enter_drop_cleanup(at, unwind, index, work)
            }
            Frame::LeafCleanup {
                site,
                leaves,
                index,
                stored,
            } => self.enter_leaf_cleanup(site, leaves, index, stored, work),
            Frame::LoopPop => self.finish_loop(work),
            Frame::IterValueDone(iter) => self.finish_iter_value(iter, work),
            Frame::IterBodyDone {
                iter,
                iterable_value,
                turn,
            } => self.finish_iter_body(iter, iterable_value, turn, work),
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
            Frame::ClosureCallDone {
                caller,
                module,
                closure,
                captures,
            } => self.finish_closure_call(caller, module, closure, captures, work),
            Frame::CaptureWritesDone { args, turn } => self.finish_capture_writes(args, turn, work),
            Frame::CallReceiverDone { call } => self.finish_call_receiver(call, work),
            Frame::OptionalCall { call } => self.enter_optional_call(call, work),
            Frame::CallNextArg(args) => self.next_call_arg(args, work),
            Frame::CallArgDone(args) => self.finish_call_arg(args, work),
            Frame::OptionalWrap => self.finish_optional_call(work),
            Frame::ApplyBuiltinMutation {
                call,
                actuals,
                kind,
            } => self.finish_builtin_mutation(call, actuals, kind, work),
            Frame::ApplyNamedMutations { call, function } => {
                self.finish_named_mutations(call, function, work)
            }
            Frame::UnknownCallResult { call } => self.finish_unknown_call(call, work),
            Frame::NamedDone {
                call,
                summary,
                plural,
                spawns,
                recursive,
                turn,
                discover,
                caller,
            } => self.finish_named(
                call,
                NamedWalk {
                    summary,
                    plural,
                    spawns,
                    recursive,
                    turn,
                },
                discover,
                caller,
                work,
            ),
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
                built,
            } => self.next_map_cleanup(entries, current, at, built, work),
        }
    }

    fn finish_expr(
        &mut self,
        expr: ExprId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let value = work.value;
        work.defer(self.budget, Frame::RestoreFinished { expr, value })?;
        let found = self.ast(work.module).expr(expr);
        if matches!(
            found.kind,
            ExprKind::Call { .. } | ExprKind::MethodCall { .. }
        ) {
            self.budget.lookup(4)?;
            if matches!(
                self.tables(work.module).expr_tys.get(&expr),
                Some(Ty::Never)
            ) {
                work.diverged = true;
            }
        }
        if matches!(found.kind, ExprKind::Spawn(_)) {
            return work.defer(self.budget, Frame::StarterCleanup(found.span));
        }
        work.defer(self.budget, Frame::Cleanup(found.span))
    }

    fn finish_task(
        &mut self,
        block: ExprId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let value = work.value;
        work.defer(self.budget, Frame::RestoreFinished { expr: block, value })?;
        let span = self.ast(work.module).expr(block).span;
        work.defer(self.budget, Frame::TaskCleanup(span))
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
