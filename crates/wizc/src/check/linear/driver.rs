use crate::ast::{self, ExprKind};
use crate::check::transaction::retire::admit;
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::reserve_vec;
use wizir::ids::StructId;
use wizir::ids::{ExprId, Site};
use wizir::span::Span;

use super::calls::ReceiverPassing;
use super::moves::merge;
use super::storage::{Path, Result, State};
use super::{Flow, Walk, loops, pop_scalar, push_scalar};

#[derive(Clone, Copy)]
pub(super) enum Use {
    Value,
    Borrow,
    /// An `inout` place: its storage is checked when exclusive access begins, so evaluation only walks its operands.
    Place,
    Walk,
    /// A `close`'s argument that its own constructor pattern takes apart.
    Retire,
}

pub(super) struct ClosureState<'state> {
    pub(super) state: State<'state>,
    pub(super) read_loans: Vec<ExprId>,
    pub(super) read_loan_capacity: u64,
    pub(super) block_starts: Vec<usize>,
    pub(super) block_start_capacity: u64,
    pub(super) block_slots: Vec<u32>,
    pub(super) block_slot_capacity: u64,
    pub(super) loop_floors: Vec<(usize, usize)>,
    pub(super) loop_floor_capacity: u64,
    pub(super) loop_exits: Vec<loops::LoopExits<'state>>,
    pub(super) loop_exit_capacity: u64,
    pub(super) open_loops: usize,
    pub(super) restores: Vec<(u32, Span)>,
    pub(super) restore_capacity: u64,
    pub(super) closing: Option<StructId>,
    pub(super) spawned: Option<(ExprId, u32)>,
    pub(super) owner: ExprId,
}

pub(super) struct MatchState<'arms> {
    scrutinee: ExprId,
    arms: &'arms [ast::MatchArm],
    next: usize,
    entry: State<'arms>,
    merged: Option<State<'arms>>,
    flow: Flow,
    entry_flow: Flow,
}

pub(super) struct BlockState<'statements> {
    pub(super) block: ExprId,
    pub(super) statements: &'statements [ast::Stmt],
    pub(super) next: usize,
    pub(super) tail: Option<ExprId>,
}

pub(super) enum Frame<'state> {
    Expr(ExprId, Use),
    AfterExpr(ExprId, bool),
    Flow(Flow),
    Consume(ExprId),
    ReadLoan(ExprId),
    EndReadLoan,
    Discard(ExprId, Site),
    Unwind(Site),
    Drops(Site),
    Maybe(ExprId, Use),
    Rejoin(State<'state>, Flow),
    Arguments(ExprId, &'state [ast::Arg]),
    PreCall(ExprId),
    Writebacks(ExprId),
    Method {
        expr: ExprId,
        base: ExprId,
        args: &'state [ast::Arg],
        optional: bool,
    },
    CallableField {
        expr: ExprId,
        base: ExprId,
        callee: Span,
        optional: bool,
    },
    IfThen {
        then_branch: ExprId,
        else_branch: Option<ExprId>,
    },
    IfElse {
        entry: State<'state>,
        else_branch: Option<ExprId>,
        flow: Flow,
    },
    IfJoin {
        then_state: State<'state>,
        then_flow: Flow,
    },
    Match(ExprId, &'state [ast::MatchArm]),
    MatchNext(MatchState<'state>),
    MatchAfter(MatchState<'state>),
    Guard {
        outer: bool,
        scrutinee: ExprId,
        pat: wizir::ids::PatId,
    },
    BlockNext(BlockState<'state>),
    LeaveBlock(ExprId),
    Closure {
        body: ExprId,
        outer: Box<ClosureState<'state>>,
        flow: Flow,
    },
    Spawn(bool, bool),
    SuperviseBody(ExprId, bool),
    Statement(Site, &'state ast::Stmt),
    Let {
        target: wizir::ids::PatId,
        value: ExprId,
        site: Site,
    },
    Assignment {
        target: ExprId,
        value: ExprId,
        site: Site,
    },
    AssignTarget {
        target: ExprId,
        gives_linear: bool,
        source: Option<(ExprId, Path)>,
    },
    AssignDelivered {
        target: ExprId,
        value: ExprId,
        path: Path,
    },
    Loop {
        kind: &'state ast::LoopKind,
        site: Site,
    },
    LoopBody {
        kind: &'state ast::LoopKind,
        site: Site,
        entry: Option<State<'state>>,
        restores: usize,
    },
    LoopFinish(loops::LoopState<'state>),
}

pub(super) struct Work<'budget> {
    budget: &'budget dyn Budget,
    steps: Vec<Frame<'budget>>,
    capacity: u64,
    pub(super) flow: Flow,
}

impl<'budget> Work<'budget> {
    pub(super) fn push(&mut self, make: impl FnOnce() -> Frame<'budget>) -> Result<()> {
        self.budget.work(1)?;
        self.budget.nodes(1)?;
        let required = self
            .steps
            .len()
            .checked_add(1)
            .ok_or_else(|| self.budget.overflow_error())?;
        reserve_vec(self.budget, &mut self.steps, &mut self.capacity, required)?;
        let frame = admit(self.budget, 1, make)?;
        self.budget.poll()?;
        self.steps.push(frame);
        Ok(())
    }

    pub(super) fn consumed(&mut self, expr: ExprId) -> Result<()> {
        self.push(|| Frame::Consume(expr))?;
        self.push(|| Frame::Expr(expr, Use::Value))
    }

    pub(super) fn aggregate(&mut self, values: &[ExprId]) -> Result<()> {
        for expr in values.iter().rev() {
            self.push(|| Frame::Consume(*expr))?;
        }
        for expr in values.iter().rev() {
            self.push(|| Frame::Expr(*expr, Use::Value))?;
        }
        Ok(())
    }

    fn new(budget: &'budget dyn Budget) -> Result<Self> {
        budget.nodes(1)?;
        Ok(Self {
            budget,
            steps: admit(budget, 1, Vec::new)?,
            capacity: 0,
            flow: Flow::Normal,
        })
    }

    fn pop(&mut self) -> Result<Option<Frame<'budget>>> {
        self.budget.work(1)?;
        if !self.steps.is_empty() {
            self.budget.work(1)?;
        }
        self.budget.poll()?;
        Ok(self.steps.pop())
    }

    fn finish(self) -> Result<()> {
        assert!(self.steps.is_empty(), "settled structural-linearity work");
        self.budget.work(1)?;
        self.budget.poll()?;
        drop(self.steps);
        Ok(())
    }
}

impl<'budget> Walk<'budget> {
    pub(super) fn expr(&mut self, expr: ExprId) -> Result<Flow> {
        let mut work = Work::new(self.budget)?;
        work.push(|| Frame::Expr(expr, Use::Value))?;
        while let Some(frame) = work.pop()? {
            self.budget.work(1)?;
            match frame {
                Frame::Expr(expr, usage) => self.observe_and_start(expr, usage, &mut work)?,
                Frame::AfterExpr(expr, own) => self.finish_expr(expr, own, &mut work)?,
                Frame::Flow(flow) => work.flow = flow,
                Frame::Consume(expr) => self.consume_result(expr)?,
                Frame::ReadLoan(expr) => self.open_read_loan(expr)?,
                Frame::EndReadLoan => self.end_read_loan()?,
                Frame::Discard(expr, site) => self.discard_result(expr, site)?,
                Frame::Unwind(site) => self.record_unwind(site)?,
                Frame::Drops(site) => self.record_drops(site, 0)?,
                Frame::Maybe(expr, usage) => self.start_maybe(expr, usage, &mut work)?,
                Frame::Rejoin(entry, flow) => {
                    self.rejoin(entry, work.flow)?;
                    work.flow = flow;
                }
                Frame::PreCall(expr) => self.before_call(expr)?,
                Frame::Writebacks(expr) => self.record_writebacks(expr)?,
                Frame::Arguments(expr, args) => self.start_arguments(expr, args, &mut work)?,
                Frame::Method {
                    expr,
                    base,
                    args,
                    optional,
                } => self.start_method_arguments(expr, base, args, optional, &mut work)?,
                Frame::CallableField {
                    expr,
                    base,
                    callee,
                    optional,
                } => self.read_callable_field(expr, base, callee, optional)?,
                Frame::IfThen {
                    then_branch,
                    else_branch,
                } => self.start_then(then_branch, else_branch, &mut work)?,
                Frame::IfElse {
                    entry,
                    else_branch,
                    flow,
                } => self.start_else(entry, else_branch, flow, &mut work)?,
                Frame::IfJoin {
                    then_state,
                    then_flow,
                } => work.flow = self.join(then_state, then_flow, work.flow)?,
                Frame::Match(scrutinee, arms) => self.start_match(scrutinee, arms, &mut work)?,
                Frame::MatchNext(state) => self.next_arm(state, &mut work)?,
                Frame::MatchAfter(state) => self.after_arm(state, &mut work)?,
                Frame::Guard {
                    outer,
                    scrutinee,
                    pat,
                } => self.finish_guard(outer, scrutinee, pat)?,
                Frame::BlockNext(state) => self.next_statement(state, &mut work)?,
                Frame::LeaveBlock(body) => self.leave_block(work.flow, Site::Expr(body), None)?,
                Frame::Closure { body, outer, flow } => {
                    self.finish_closure(body, *outer, work.flow)?;
                    work.flow = flow;
                }
                Frame::Spawn(spawned, restarted) => {
                    self.in_spawn = spawned;
                    self.in_restart = restarted;
                }
                Frame::SuperviseBody(thunk, restart) => {
                    self.start_supervise_body(thunk, restart, &mut work)?;
                }
                Frame::Statement(site, statement) => {
                    self.start_statement(site, statement, &mut work)?;
                }
                Frame::Let {
                    target,
                    value,
                    site,
                } => self.finish_let(target, value, site)?,
                Frame::Assignment {
                    target,
                    value,
                    site,
                } => self.finish_assignment(target, value, site, work.flow)?,
                Frame::AssignTarget {
                    target,
                    gives_linear,
                    source,
                } => self.start_assign_target(target, gives_linear, source, &mut work)?,
                Frame::AssignDelivered {
                    target,
                    value,
                    path,
                } => self.deliver_assignment(target, value, path, work.flow)?,
                Frame::Loop { kind, site } => self.start_loop(kind, site, &mut work)?,
                Frame::LoopBody {
                    kind,
                    site,
                    entry,
                    restores,
                } => self.start_loop_body(kind, site, entry, restores, &mut work)?,
                Frame::LoopFinish(state) => work.flow = self.finish_loop(state, work.flow)?,
            }
        }
        let flow = work.flow;
        work.finish()?;
        Ok(flow)
    }

    fn start_supervise_body(
        &mut self,
        thunk: ExprId,
        restart: bool,
        work: &mut Work<'budget>,
    ) -> Result<()> {
        self.supervised = Some(thunk);
        let spawned = std::mem::replace(&mut self.in_spawn, true);
        let restarted = std::mem::replace(&mut self.in_restart, restart);
        work.push(|| Frame::Spawn(spawned, restarted))?;
        work.push(|| Frame::Expr(thunk, Use::Walk))
    }

    fn observe_and_start(
        &mut self,
        expr: ExprId,
        usage: Use,
        work: &mut Work<'budget>,
    ) -> Result<()> {
        self.observe_from(self.expr_span(expr)?.start)?;
        self.start_expr(expr, usage, work)
    }

    fn finish_expr(&mut self, expr: ExprId, own: bool, work: &mut Work<'budget>) -> Result<()> {
        self.record_unwind(Site::Expr(expr))?;
        if own {
            self.own_result(expr, work.flow)?;
        }
        self.budget.lookup(4)?;
        if !work.flow.diverges() && self.exits(expr)? {
            work.flow = Flow::Diverged;
        }
        Ok(())
    }

    fn open_read_loan(&mut self, expr: ExprId) -> Result<()> {
        push_scalar(
            self.budget,
            &mut self.read_loans,
            &mut self.read_loan_capacity,
            || expr,
        )
    }

    fn end_read_loan(&mut self) -> Result<()> {
        pop_scalar(self.budget, &mut self.read_loans)?
            .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
        Ok(())
    }

    fn start_maybe(&mut self, expr: ExprId, usage: Use, work: &mut Work<'budget>) -> Result<()> {
        let entry = self.state.copy_in(self.budget)?;
        let flow = work.flow;
        work.push(|| Frame::Rejoin(entry, flow))?;
        work.push(|| Frame::Expr(expr, usage))
    }

    fn before_call(&mut self, expr: ExprId) -> Result<()> {
        self.check_access(expr)?;
        self.check_update(expr)?;
        let drops = self.live_drops(&[])?;
        self.pre_call_drops.set(self.budget, expr, drops)
    }

    fn start_arguments(
        &mut self,
        expr: ExprId,
        args: &'budget [ast::Arg],
        work: &mut Work<'budget>,
    ) -> Result<()> {
        for (index, arg) in args.iter().enumerate() {
            self.budget.work(1)?;
            if self.argument_reads(expr, index)? {
                if self.is_read_loan(arg.value)? {
                    work.push(|| Frame::EndReadLoan)?;
                } else {
                    work.push(|| Frame::Discard(arg.value, Site::Expr(expr)))?;
                }
            }
        }
        for (index, arg) in args.iter().enumerate().rev() {
            self.budget.work(1)?;
            if !arg.by_ref && !self.argument_reads(expr, index)? {
                work.push(|| Frame::Consume(arg.value))?;
            }
        }
        work.push(|| Frame::PreCall(expr))?;
        for (index, arg) in args.iter().enumerate().rev() {
            self.budget.work(1)?;
            if arg.by_ref {
                self.check_mutation(arg.value)?;
            }
            let usage = if arg.by_ref {
                Use::Place
            } else if self.argument_reads(expr, index)? {
                if self.is_read_loan(arg.value)? {
                    work.push(|| Frame::ReadLoan(arg.value))?;
                }
                Use::Borrow
            } else {
                Use::Value
            };
            work.push(|| Frame::Expr(arg.value, usage))?;
        }
        Ok(())
    }

    fn start_method_arguments(
        &mut self,
        expr: ExprId,
        base: ExprId,
        args: &'budget [ast::Arg],
        optional: bool,
        work: &mut Work<'budget>,
    ) -> Result<()> {
        work.push(|| Frame::Writebacks(expr))?;
        let reads = self.receiver_reads(expr)?;
        if reads && self.is_read_loan(base)? {
            work.push(|| Frame::EndReadLoan)?;
        } else if reads || !matches!(self.receiver_passing(expr)?, ReceiverPassing::Value) {
            work.push(|| Frame::Discard(base, Site::Expr(expr)))?;
        } else {
            work.push(|| Frame::Consume(base))?;
        }
        if optional {
            let state = self.state.copy_in(self.budget)?;
            let flow = work.flow;
            work.push(|| Frame::Rejoin(state, flow))?;
        }
        work.push(|| Frame::Arguments(expr, args))?;
        Ok(())
    }

    fn start_then(
        &mut self,
        then_branch: ExprId,
        else_branch: Option<ExprId>,
        work: &mut Work<'budget>,
    ) -> Result<()> {
        let entry = self.state.copy_in(self.budget)?;
        let flow = work.flow;
        work.push(|| Frame::IfElse {
            entry,
            else_branch,
            flow,
        })?;
        work.consumed(then_branch)?;
        Ok(())
    }

    fn start_else(
        &mut self,
        entry: State<'budget>,
        else_branch: Option<ExprId>,
        flow: Flow,
        work: &mut Work<'budget>,
    ) -> Result<()> {
        let then_state = std::mem::replace(&mut self.state, entry);
        let then_flow = std::mem::replace(&mut work.flow, flow);
        work.push(|| Frame::IfJoin {
            then_state,
            then_flow,
        })?;
        if let Some(branch) = else_branch {
            work.consumed(branch)?;
        }
        Ok(())
    }

    fn start_match(
        &mut self,
        scrutinee: ExprId,
        arms: &'budget [ast::MatchArm],
        work: &mut Work<'budget>,
    ) -> Result<()> {
        let entry = self.state.copy_in(self.budget)?;
        let entry_flow = work.flow;
        work.push(|| {
            Frame::MatchNext(MatchState {
                scrutinee,
                arms,
                next: 0,
                entry,
                merged: None,
                flow: Flow::Diverged,
                entry_flow,
            })
        })?;
        Ok(())
    }

    fn next_arm(&mut self, mut state: MatchState<'budget>, work: &mut Work<'budget>) -> Result<()> {
        let Some(arm) = state.arms.get(state.next) else {
            return self.finish_match(state, work);
        };
        state.next += 1;
        work.flow = state.entry_flow;
        self.set_state(state.entry.copy_in(self.budget)?)?;
        self.open_block()?;
        let scrutinee = state.scrutinee;
        let body = arm.body;
        work.push(|| Frame::MatchAfter(state))?;
        work.push(|| Frame::LeaveBlock(body))?;
        work.consumed(arm.body)?;
        if let Some(guard) = arm.guard {
            self.bind_guard_views(arm.pat)?;
            let outer = std::mem::replace(&mut self.in_guard, true);
            work.push(|| Frame::Guard {
                outer,
                scrutinee,
                pat: arm.pat,
            })?;
            work.push(|| Frame::Expr(guard, Use::Value))?;
        } else {
            self.bind_arm(scrutinee, arm.pat)?;
        }
        Ok(())
    }

    fn after_arm(
        &mut self,
        mut state: MatchState<'budget>,
        work: &mut Work<'budget>,
    ) -> Result<()> {
        state.flow = state.flow.join(work.flow);
        if !work.flow.diverges() {
            let taken = self.state.copy_in(self.budget)?;
            state.merged = Some(match state.merged.take() {
                Some(other) => merge(self.budget, other, taken)?,
                None => taken,
            });
        }
        work.push(|| Frame::MatchNext(state))?;
        Ok(())
    }

    fn finish_guard(
        &mut self,
        outer: bool,
        scrutinee: ExprId,
        pat: wizir::ids::PatId,
    ) -> Result<()> {
        self.in_guard = outer;
        self.bind_arm(scrutinee, pat)
    }

    fn next_statement(
        &mut self,
        mut state: BlockState<'budget>,
        work: &mut Work<'budget>,
    ) -> Result<()> {
        if work.flow.diverges() {
            self.leave_block(work.flow, Site::Expr(state.block), None)?;
        } else if let Some(statement) = state.statements.get(state.next) {
            let site = Site::Stmt(
                state.block,
                u32::try_from(state.next).map_err(|_| self.budget.overflow_error())?,
            );
            state.next += 1;
            work.push(|| Frame::BlockNext(state))?;
            work.push(|| Frame::Statement(site, statement))?;
        } else {
            let block = state.block;
            work.push(|| Frame::LeaveBlock(block))?;
            if let Some(tail) = state.tail {
                work.consumed(tail)?;
            }
        }
        Ok(())
    }

    fn finish_closure(
        &mut self,
        body: ExprId,
        outer: ClosureState<'budget>,
        flow: Flow,
    ) -> Result<()> {
        self.consume_result(body)?;
        self.leave_block(flow, Site::Expr(body), None)?;
        self.restore_outer(outer)
    }

    fn finish_let(&mut self, target: wizir::ids::PatId, value: ExprId, site: Site) -> Result<()> {
        self.bind_pattern(target)?;
        self.consume_result(value)?;
        self.discard_pattern(target, Site::Pat(target))?;
        self.record_unwind(site)
    }

    fn finish_assignment(
        &mut self,
        target: ExprId,
        value: ExprId,
        site: Site,
        flow: Flow,
    ) -> Result<()> {
        let tuple = matches!(self.expr_kind(target)?, ExprKind::Tuple(_));
        if tuple && flow.diverges() {
            return Ok(());
        }
        if tuple {
            self.record_unwind(site)?;
            self.discard_result(value, site)?;
        } else {
            self.consume_result(value)?;
            self.record_unwind(site)?;
            self.record_assign_unwinds(target)?;
        }
        Ok(())
    }

    fn start_assign_target(
        &mut self,
        target: ExprId,
        gives_linear: bool,
        source: Option<(ExprId, Path)>,
        work: &mut Work<'budget>,
    ) -> Result<()> {
        match source {
            Some((_, path)) if work.flow.diverges() => path.finish(self.budget),
            source => self.start_assignment(target, gives_linear, source, work),
        }
    }

    fn deliver_assignment(
        &mut self,
        target: ExprId,
        value: ExprId,
        path: Path,
        flow: Flow,
    ) -> Result<()> {
        if flow.diverges() {
            return path.finish(self.budget);
        }
        self.record_unwind(Site::Expr(target))?;
        self.move_assignment_source(Some((value, path)), self.expr_span(target)?)
    }

    fn finish_match(
        &mut self,
        mut state: MatchState<'budget>,
        work: &mut Work<'budget>,
    ) -> Result<()> {
        let chosen = match state.merged.take() {
            Some(merged) => {
                state.entry.finish(self.budget)?;
                merged
            }
            None => state.entry,
        };
        self.set_state(chosen)?;
        self.consume_result(state.scrutinee)?;
        work.flow = state.flow;
        Ok(())
    }
}
