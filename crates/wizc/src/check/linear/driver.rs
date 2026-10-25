use super::storage::{Result, State};
use super::*;
use crate::check::transaction::retire::admit;
use crate::compiler_control::materialize::reserve_vec;

#[derive(Clone, Copy)]
pub(super) enum Use {
    Value,
    Borrow,
    /// An `inout` place: its storage is checked when exclusive access begins,
    /// after every argument, so evaluation only walks its operands.
    Place,
    Walk,
    /// A `close`'s argument that its own constructor pattern takes apart.
    Retire,
}

pub(super) struct ClosureState<'a> {
    pub(super) state: State<'a>,
    pub(super) comparison_loans: Vec<ExprId>,
    pub(super) comparison_loan_capacity: u64,
    pub(super) read_loans: Vec<ExprId>,
    pub(super) read_loan_capacity: u64,
    pub(super) block_starts: Vec<usize>,
    pub(super) block_start_capacity: u64,
    pub(super) block_slots: Vec<u32>,
    pub(super) block_slot_capacity: u64,
    pub(super) loop_floors: Vec<(usize, usize)>,
    pub(super) loop_floor_capacity: u64,
    pub(super) loop_exits: Vec<loops::LoopExits<'a>>,
    pub(super) loop_exit_capacity: u64,
    pub(super) open_loops: usize,
    pub(super) restores: Vec<(u32, Span)>,
    pub(super) restore_capacity: u64,
    pub(super) closing: Option<StructId>,
    pub(super) spawned: Option<(ExprId, u32)>,
    pub(super) body: Span,
}

pub(super) struct MatchState<'a> {
    scrutinee: ExprId,
    arms: &'a [ast::MatchArm],
    next: usize,
    entry: State<'a>,
    merged: Option<State<'a>>,
    flow: Flow,
    entry_flow: Flow,
}

pub(super) struct BlockState<'a> {
    pub(super) span: Span,
    pub(super) stmts: &'a [ast::Stmt],
    pub(super) next: usize,
    pub(super) tail: Option<ExprId>,
}

pub(super) enum Frame<'a> {
    Expr(ExprId, Use),
    AfterExpr(ExprId, bool),
    Flow(Flow),
    Consume(ExprId),
    ComparisonLoan(ExprId),
    EndComparisonLoan,
    ReadLoan(ExprId),
    EndReadLoan,
    Discard(ExprId, Span),
    Unwind(Span),
    Drops(Span),
    Maybe(ExprId, Use),
    Rejoin(State<'a>, Flow),
    Arguments(ExprId, &'a [ast::Arg]),
    PreCall(ExprId),
    Writebacks(ExprId),
    Method {
        expr: ExprId,
        base: ExprId,
        args: &'a [ast::Arg],
        optional: bool,
    },
    IfThen {
        then_branch: ExprId,
        else_branch: Option<ExprId>,
    },
    IfElse {
        entry: State<'a>,
        else_branch: Option<ExprId>,
        flow: Flow,
    },
    IfJoin {
        then_state: State<'a>,
        then_flow: Flow,
    },
    Match(ExprId, &'a [ast::MatchArm]),
    MatchNext(MatchState<'a>),
    MatchAfter(MatchState<'a>),
    Guard {
        outer: bool,
        scrutinee: ExprId,
        pat: ast::PatId,
    },
    BlockNext(BlockState<'a>),
    LeaveBlock(Span),
    Closure {
        body: ExprId,
        outer: Box<ClosureState<'a>>,
        flow: Flow,
    },
    Spawn(bool),
    Statement(&'a ast::Stmt),
    Let {
        target: ast::PatId,
        value: ExprId,
        span: Span,
    },
    Assignment {
        target: ExprId,
        value: ExprId,
        span: Span,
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
        kind: &'a ast::LoopKind,
        span: Span,
    },
    LoopBody {
        kind: &'a ast::LoopKind,
        span: Span,
        entry: Option<State<'a>>,
        restores: usize,
    },
    LoopFinish(loops::LoopState<'a>),
}

pub(super) struct Work<'a> {
    budget: &'a dyn Budget,
    steps: Vec<Frame<'a>>,
    capacity: u64,
    pub(super) flow: Flow,
}

impl<'a> Work<'a> {
    fn new(budget: &'a dyn Budget) -> Result<Self> {
        budget.nodes(1)?;
        Ok(Self {
            budget,
            steps: admit(budget, 1, Vec::new)?,
            capacity: 0,
            flow: Flow::Normal,
        })
    }

    pub(super) fn push(&mut self, make: impl FnOnce() -> Frame<'a>) -> Result<()> {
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

    fn pop(&mut self) -> Result<Option<Frame<'a>>> {
        self.budget.work(1)?;
        if !self.steps.is_empty() {
            self.budget.work(1)?;
        }
        self.budget.poll()?;
        Ok(self.steps.pop())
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

    fn finish(self) -> Result<()> {
        assert!(self.steps.is_empty(), "settled structural-linearity work");
        self.budget.work(1)?;
        self.budget.poll()?;
        drop(self.steps);
        Ok(())
    }
}

impl<'a> Walk<'a> {
    pub(super) fn expr(&mut self, expr: ExprId) -> Result<Flow> {
        let mut work = Work::new(self.budget)?;
        work.push(|| Frame::Expr(expr, Use::Value))?;
        while let Some(frame) = work.pop()? {
            self.budget.work(1)?;
            match frame {
                Frame::Expr(expr, usage) => {
                    self.observe_from(self.expr_span(expr)?.start)?;
                    self.start_expr(expr, usage, &mut work)?
                }
                Frame::AfterExpr(expr, own) => {
                    let span = self.expr_span(expr)?;
                    self.record_unwind(span)?;
                    if let ExprKind::Index { base, .. } = self.expr_kind(expr)? {
                        let base = *base;
                        self.budget.lookup(4)?;
                        if self.linear_ty(expr)?.is_some()
                            && self.tables.index_kind.get(&expr)
                                == Some(&crate::check::IndexKind::ListSlice)
                        {
                            self.discard_result(base, span)?;
                        }
                    }
                    if own {
                        self.own_result(expr, work.flow)?;
                    }
                    self.budget.lookup(4)?;
                    if !work.flow.diverges()
                        && crate::check::never_yields(self.tables, self.ast, expr)
                        && !crate::check::unreached_by_hole(self.tables, self.ast, expr)
                    {
                        work.flow = Flow::Diverged;
                    }
                }
                Frame::Flow(flow) => work.flow = flow,
                Frame::Consume(expr) => self.consume_result(expr)?,
                Frame::ComparisonLoan(expr) => push_scalar(
                    self.budget,
                    &mut self.comparison_loans,
                    &mut self.comparison_loan_capacity,
                    || expr,
                )?,
                Frame::EndComparisonLoan => {
                    pop_scalar(self.budget, &mut self.comparison_loans)?
                        .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
                }
                Frame::ReadLoan(expr) => push_scalar(
                    self.budget,
                    &mut self.read_loans,
                    &mut self.read_loan_capacity,
                    || expr,
                )?,
                Frame::EndReadLoan => {
                    pop_scalar(self.budget, &mut self.read_loans)?
                        .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
                }
                Frame::Discard(expr, span) => self.discard_result(expr, span)?,
                Frame::Unwind(span) => self.record_unwind(span)?,
                Frame::Drops(span) => self.record_drops(span, 0)?,
                Frame::Maybe(expr, usage) => {
                    let entry = self.state.copy_in(self.budget)?;
                    let flow = work.flow;
                    work.push(|| Frame::Rejoin(entry, flow))?;
                    work.push(|| Frame::Expr(expr, usage))?;
                }
                Frame::Rejoin(entry, flow) => {
                    self.rejoin(entry, work.flow)?;
                    work.flow = flow;
                }
                Frame::PreCall(expr) => {
                    self.check_access(expr)?;
                    self.check_update(expr)?;
                    let drops = self.live_drops(&[])?;
                    self.pre_call_drops.set(self.budget, expr, drops)?;
                }
                Frame::Writebacks(expr) => self.record_writebacks(expr)?,
                Frame::Arguments(expr, args) => {
                    let span = self.expr_span(expr)?;
                    for (index, arg) in args.iter().enumerate() {
                        self.budget.work(1)?;
                        if self.argument_reads(expr, index)? {
                            if self.read_loan(arg.value)? {
                                work.push(|| Frame::EndReadLoan)?;
                            } else {
                                work.push(|| Frame::Discard(arg.value, span))?;
                            }
                        }
                    }
                    for (index, arg) in args.iter().enumerate().rev() {
                        self.budget.work(1)?;
                        if !arg.is_ref && !self.argument_reads(expr, index)? {
                            work.push(|| Frame::Consume(arg.value))?;
                        }
                    }
                    work.push(|| Frame::PreCall(expr))?;
                    for (index, arg) in args.iter().enumerate().rev() {
                        self.budget.work(1)?;
                        if arg.is_ref {
                            self.check_comparison_mutation(arg.value)?;
                        }
                        let usage = if arg.is_ref {
                            Use::Place
                        } else if self.argument_reads(expr, index)? {
                            if self.read_loan(arg.value)? {
                                work.push(|| Frame::ReadLoan(arg.value))?;
                            }
                            Use::Borrow
                        } else {
                            Use::Value
                        };
                        work.push(|| Frame::Expr(arg.value, usage))?;
                    }
                }
                Frame::Method {
                    expr,
                    base,
                    args,
                    optional,
                } => {
                    work.push(|| Frame::Writebacks(expr))?;
                    if self.receiver_reads(expr)? && self.read_loan(base)? {
                        work.push(|| Frame::EndReadLoan)?;
                    } else if self.receiver_borrows(expr)? || self.receiver_reads(expr)? {
                        let span = self.expr_span(expr)?;
                        work.push(|| Frame::Discard(base, span))?;
                    } else {
                        work.push(|| Frame::Consume(base))?;
                    }
                    if optional {
                        let state = self.state.copy_in(self.budget)?;
                        let flow = work.flow;
                        work.push(|| Frame::Rejoin(state, flow))?;
                    }
                    work.push(|| Frame::Arguments(expr, args))?;
                }
                Frame::IfThen {
                    then_branch,
                    else_branch,
                } => {
                    let entry = self.state.copy_in(self.budget)?;
                    let flow = work.flow;
                    work.push(|| Frame::IfElse {
                        entry,
                        else_branch,
                        flow,
                    })?;
                    work.push(|| Frame::Consume(then_branch))?;
                    work.push(|| Frame::Expr(then_branch, Use::Value))?;
                }
                Frame::IfElse {
                    entry,
                    else_branch,
                    flow,
                } => {
                    let then_state = std::mem::replace(&mut self.state, entry);
                    let then_flow = std::mem::replace(&mut work.flow, flow);
                    work.push(|| Frame::IfJoin {
                        then_state,
                        then_flow,
                    })?;
                    if let Some(branch) = else_branch {
                        work.push(|| Frame::Consume(branch))?;
                        work.push(|| Frame::Expr(branch, Use::Value))?;
                    }
                }
                Frame::IfJoin {
                    then_state,
                    then_flow,
                } => work.flow = self.join(then_state, then_flow, work.flow)?,
                Frame::Match(scrutinee, arms) => {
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
                }
                Frame::MatchNext(mut state) => {
                    if let Some(arm) = state.arms.get(state.next) {
                        state.next += 1;
                        work.flow = state.entry_flow;
                        self.set_state(state.entry.copy_in(self.budget)?)?;
                        self.open_block()?;
                        let scrutinee = state.scrutinee;
                        let body_span = self.expr_span(arm.body)?;
                        work.push(|| Frame::MatchAfter(state))?;
                        work.push(|| Frame::LeaveBlock(body_span))?;
                        work.push(|| Frame::Consume(arm.body))?;
                        work.push(|| Frame::Expr(arm.body, Use::Value))?;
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
                    } else {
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
                    }
                }
                Frame::MatchAfter(mut state) => {
                    state.flow = state.flow.join(work.flow);
                    if !work.flow.diverges() {
                        let taken = self.state.copy_in(self.budget)?;
                        state.merged = Some(match state.merged.take() {
                            Some(other) => merge(self.budget, other, taken)?,
                            None => taken,
                        });
                    }
                    work.push(|| Frame::MatchNext(state))?;
                }
                Frame::Guard {
                    outer,
                    scrutinee,
                    pat,
                } => {
                    self.in_guard = outer;
                    self.bind_arm(scrutinee, pat)?;
                }
                Frame::BlockNext(mut state) => {
                    if work.flow.diverges() {
                        self.leave_block(work.flow, state.span, None)?;
                    } else if let Some(stmt) = state.stmts.get(state.next) {
                        state.next += 1;
                        work.push(|| Frame::BlockNext(state))?;
                        work.push(|| Frame::Statement(stmt))?;
                    } else {
                        work.push(|| Frame::LeaveBlock(state.span))?;
                        if let Some(tail) = state.tail {
                            work.push(|| Frame::Consume(tail))?;
                            work.push(|| Frame::Expr(tail, Use::Value))?;
                        }
                    }
                }
                Frame::LeaveBlock(span) => self.leave_block(work.flow, span, None)?,
                Frame::Closure { body, outer, flow } => {
                    self.consume_result(body)?;
                    self.leave_block(work.flow, self.expr_span(body)?, None)?;
                    self.restore_outer(*outer)?;
                    work.flow = flow;
                }
                Frame::Spawn(outer) => self.in_spawn = outer,
                Frame::Statement(stmt) => self.start_stmt(stmt, &mut work)?,
                Frame::Let {
                    target,
                    value,
                    span,
                } => {
                    self.bind_pattern(target)?;
                    self.consume_result(value)?;
                    self.discard_pattern(target, span)?;
                }
                Frame::Assignment {
                    target,
                    value,
                    span,
                } => {
                    let tuple = matches!(self.expr_kind(target)?, ExprKind::Tuple(_));
                    if tuple && work.flow.diverges() {
                        continue;
                    }
                    if tuple {
                        self.record_unwind(span)?;
                        self.discard_result(value, span)?;
                    } else {
                        self.consume_result(value)?;
                        self.record_unwind(span)?;
                        self.record_assign_unwinds(target)?;
                    }
                }
                Frame::AssignTarget {
                    target,
                    gives_linear,
                    source,
                } => match source {
                    Some((_, path)) if work.flow.diverges() => path.finish(self.budget)?,
                    source => {
                        self.start_assignment(target, gives_linear, source, &mut work)?;
                    }
                },
                Frame::AssignDelivered {
                    target,
                    value,
                    path,
                } => {
                    if work.flow.diverges() {
                        path.finish(self.budget)?;
                    } else {
                        self.record_unwind(self.expr_span(target)?)?;
                        self.move_assignment_source(Some((value, path)), self.expr_span(target)?)?;
                    }
                }
                Frame::Loop { kind, span } => self.start_loop(kind, span, &mut work)?,
                Frame::LoopBody {
                    kind,
                    span,
                    entry,
                    restores,
                } => self.start_loop_body(kind, span, entry, restores, &mut work)?,
                Frame::LoopFinish(state) => {
                    work.flow = self.finish_loop(state, work.flow)?;
                }
            }
        }
        let flow = work.flow;
        work.finish()?;
        Ok(flow)
    }
}
