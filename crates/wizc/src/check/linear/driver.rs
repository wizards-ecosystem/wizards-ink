use super::*;

#[derive(Clone, Copy)]
pub(super) enum Use {
    Value,
    Borrow,
    Walk,
}

pub(super) struct ClosureState {
    pub(super) state: HashMap<u32, Status>,
    pub(super) blocks: Vec<Vec<u32>>,
    pub(super) floors: Vec<(usize, usize)>,
    pub(super) breaks: Vec<Vec<HashMap<u32, Status>>>,
    pub(super) closing: Option<StructId>,
}

pub(super) struct MatchState {
    arms: std::vec::IntoIter<ast::MatchArm>,
    entry: HashMap<u32, Status>,
    merged: Option<HashMap<u32, Status>>,
    flow: Flow,
}

pub(super) struct BlockState {
    pub(super) span: Span,
    pub(super) stmts: std::vec::IntoIter<ast::Stmt>,
    pub(super) tail: Option<ExprId>,
}

pub(super) enum Frame {
    Expr(ExprId, Use),
    AfterExpr(ExprId, bool),
    Flow(Flow),
    Consume(ExprId),
    Discard(ExprId, Span),
    Unwind(Span),
    Drops(Span),
    Maybe(ExprId),
    Rejoin(HashMap<u32, Status>),
    Arguments(ExprId, Vec<ast::Arg>),
    PreCall(ExprId),
    Method {
        expr: ExprId,
        base: ExprId,
        args: Vec<ast::Arg>,
        optional: bool,
    },
    IfThen {
        then_branch: ExprId,
        else_branch: Option<ExprId>,
    },
    IfElse {
        entry: HashMap<u32, Status>,
        else_branch: Option<ExprId>,
    },
    IfJoin {
        then_state: HashMap<u32, Status>,
        then_flow: Flow,
    },
    Match(Vec<ast::MatchArm>),
    MatchNext(Box<MatchState>),
    MatchAfter(Box<MatchState>),
    Guard(bool),
    BlockNext(Box<BlockState>),
    LeaveBlock(Span),
    Closure {
        body: ExprId,
        outer: Box<ClosureState>,
    },
    Spawn(bool),
    Statement(ast::Stmt),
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
    },
    Loop {
        kind: ast::LoopKind,
        span: Span,
    },
    LoopBody {
        kind: ast::LoopKind,
        span: Span,
    },
    LoopFinish(Box<loops::LoopState>),
}

pub(super) struct Work {
    pub(super) steps: Vec<Frame>,
    pub(super) flow: Flow,
}

impl Work {
    pub(super) fn push(&mut self, frame: Frame) {
        self.steps.push(frame);
    }

    pub(super) fn schedule<const N: usize>(&mut self, steps: [Frame; N]) {
        self.steps.extend(steps.into_iter().rev());
    }

    pub(super) fn aggregate(&mut self, values: &[ExprId]) {
        self.push(Frame::Flow(Flow::Normal));
        self.steps
            .extend(values.iter().rev().copied().map(Frame::Consume));
        self.steps.extend(
            values
                .iter()
                .rev()
                .copied()
                .map(|expr| Frame::Expr(expr, Use::Value)),
        );
    }
}

impl Walk<'_> {
    pub(super) fn expr(&mut self, expr: ExprId) -> Flow {
        let mut work = Work {
            steps: vec![Frame::Expr(expr, Use::Value)],
            flow: Flow::Normal,
        };
        while let Some(frame) = work.steps.pop() {
            match frame {
                Frame::Expr(expr, usage) => self.start_expr(expr, usage, &mut work),
                Frame::AfterExpr(expr, own) => {
                    self.record_unwind(self.ast.expr(expr).span);
                    if own {
                        self.own_result(expr, work.flow);
                    }
                }
                Frame::Flow(flow) => work.flow = flow,
                Frame::Consume(expr) => self.consume_result(expr),
                Frame::Discard(expr, span) => self.discard_result(expr, span),
                Frame::Unwind(span) => self.record_unwind(span),
                Frame::Drops(span) => self.record_drops(span, 0),
                Frame::Maybe(expr) => work.schedule([
                    Frame::Expr(expr, Use::Value),
                    Frame::Rejoin(self.state.clone()),
                ]),
                Frame::Rejoin(entry) => self.rejoin(entry),
                Frame::PreCall(expr) => {
                    self.pre_call_drops
                        .insert(expr, self.live_drops(&HashSet::new()));
                }
                Frame::Arguments(expr, args) => {
                    for arg in args.iter().rev() {
                        if !arg.is_ref {
                            work.push(Frame::Consume(arg.value));
                        }
                    }
                    work.push(Frame::PreCall(expr));
                    for arg in args.into_iter().rev() {
                        work.push(Frame::Expr(
                            arg.value,
                            if arg.is_ref { Use::Borrow } else { Use::Value },
                        ));
                    }
                }
                Frame::Method {
                    expr,
                    base,
                    args,
                    optional,
                } => {
                    work.push(Frame::Flow(Flow::Normal));
                    if self.receiver_borrows(expr) {
                        work.push(Frame::Discard(base, self.ast.expr(expr).span));
                    } else {
                        work.push(Frame::Consume(base));
                    }
                    if optional {
                        work.push(Frame::Rejoin(self.state.clone()));
                    }
                    work.push(Frame::Arguments(expr, args));
                }
                Frame::IfThen {
                    then_branch,
                    else_branch,
                } => work.schedule([
                    Frame::Expr(then_branch, Use::Value),
                    Frame::Consume(then_branch),
                    Frame::IfElse {
                        entry: self.state.clone(),
                        else_branch,
                    },
                ]),
                Frame::IfElse { entry, else_branch } => {
                    let then_state = std::mem::replace(&mut self.state, entry);
                    work.push(Frame::IfJoin {
                        then_state,
                        then_flow: work.flow,
                    });
                    if let Some(branch) = else_branch {
                        work.schedule([Frame::Expr(branch, Use::Value), Frame::Consume(branch)]);
                    } else {
                        work.push(Frame::Flow(Flow::Normal));
                    }
                }
                Frame::IfJoin {
                    then_state,
                    then_flow,
                } => work.flow = self.join(then_state, then_flow, work.flow),
                Frame::Match(arms) => work.push(Frame::MatchNext(Box::new(MatchState {
                    arms: arms.into_iter(),
                    entry: self.state.clone(),
                    merged: None,
                    flow: Flow::Return,
                }))),
                Frame::MatchNext(mut state) => {
                    if let Some(arm) = state.arms.next() {
                        self.state = state.entry.clone();
                        self.open_block();
                        self.bind_pattern(arm.pat);
                        work.schedule([
                            Frame::Expr(arm.body, Use::Value),
                            Frame::Consume(arm.body),
                            Frame::LeaveBlock(self.ast.expr(arm.body).span),
                            Frame::MatchAfter(state),
                        ]);
                        if let Some(guard) = arm.guard {
                            let outer = std::mem::replace(&mut self.in_guard, true);
                            work.schedule([Frame::Expr(guard, Use::Value), Frame::Guard(outer)]);
                        }
                    } else {
                        self.state = state.merged.unwrap_or(state.entry);
                        work.flow = state.flow;
                    }
                }
                Frame::MatchAfter(mut state) => {
                    state.flow = state.flow.join(work.flow);
                    if !work.flow.diverges() {
                        let taken = self.state.clone();
                        state.merged = Some(match state.merged.take() {
                            Some(other) => merge(other, taken),
                            None => taken,
                        });
                    }
                    work.push(Frame::MatchNext(state));
                }
                Frame::Guard(outer) => self.in_guard = outer,
                Frame::BlockNext(mut state) => {
                    if work.flow.diverges() {
                        self.leave_block(work.flow, state.span, None);
                    } else if let Some(stmt) = state.stmts.next() {
                        work.schedule([Frame::Statement(stmt), Frame::BlockNext(state)]);
                    } else {
                        work.push(Frame::LeaveBlock(state.span));
                        if let Some(tail) = state.tail {
                            work.schedule([Frame::Expr(tail, Use::Value), Frame::Consume(tail)]);
                        }
                    }
                }
                Frame::LeaveBlock(span) => self.leave_block(work.flow, span, None),
                Frame::Closure { body, outer } => {
                    self.consume_result(body);
                    self.leave_block(work.flow, self.ast.expr(body).span, None);
                    self.state = outer.state;
                    self.blocks = outer.blocks;
                    self.loop_floors = outer.floors;
                    self.break_states = outer.breaks;
                    self.closing = outer.closing;
                    work.flow = Flow::Normal;
                }
                Frame::Spawn(outer) => self.in_spawn = outer,
                Frame::Statement(stmt) => self.start_stmt(stmt, &mut work),
                Frame::Let {
                    target,
                    value,
                    span,
                } => {
                    self.bind_pattern(target);
                    self.consume_result(value);
                    self.discard_pattern(target, span);
                    work.flow = Flow::Normal;
                }
                Frame::Assignment {
                    target,
                    value,
                    span,
                } => {
                    let tuple = matches!(self.ast.expr(target).kind, ExprKind::Tuple(_));
                    if tuple {
                        self.record_unwind(span);
                        self.record_assign_unwinds(target);
                    }
                    self.consume_result(value);
                    if !tuple {
                        self.record_unwind(span);
                        self.record_assign_unwinds(target);
                    }
                    work.flow = Flow::Normal;
                }
                Frame::AssignTarget {
                    target,
                    gives_linear,
                } => self.start_assignment(target, gives_linear, &mut work),
                Frame::Loop { kind, span } => self.start_loop(kind, span, &mut work),
                Frame::LoopBody { kind, span } => self.start_loop_body(kind, span, &mut work),
                Frame::LoopFinish(state) => {
                    self.finish_loop(*state, work.flow);
                    work.flow = Flow::Normal;
                }
            }
        }
        work.flow
    }
}
