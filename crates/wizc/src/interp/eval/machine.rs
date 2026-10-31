//! Explicit continuations keep guest calls off the Rust stack.

mod calls;
mod cleanup;
mod statements;
mod unwind;

use super::*;

/// What one pattern binding discards: the resources in fields a terminal `..`
/// omits, and, through the drop plan at the pattern's span, its `_` parts.
pub(super) type Bound = (VecDeque<(FnId, Value)>, Span);

enum Action {
    Eval(ExprId),
    EvalBorrow(ExprId),
    EvalPlace(ExprId),
    Value(Value),
    Place(Place),
    Signal(Signal),
}

enum PlaceStep {
    Field(u32),
    Index(IndexKind, ExprId),
}

struct PlaceState {
    root: NameRes,
    steps: Vec<PlaceStep>,
    next: usize,
    projs: Vec<Proj>,
    span: Span,
}

struct ResolvedCall {
    expr: ExprId,
    res: CallRes,
    receiver: Option<ExprId>,
    args: Vec<ast::Arg>,
    optional: bool,
    span: Span,
    receiver_value: Option<Value>,
    receiver_evaluated: bool,
    receiver_place: Option<Place>,
    given_values: Vec<Option<Value>>,
    given_places: Vec<Option<Place>>,
    next_arg: usize,
    params: Vec<Value>,
    writebacks: Vec<(usize, Place)>,
    next_param: usize,
}

impl ResolvedCall {
    fn new(
        expr: ExprId,
        res: CallRes,
        receiver: Option<ExprId>,
        args: Vec<ast::Arg>,
        optional: bool,
        span: Span,
    ) -> Self {
        let len = args.len();
        Self {
            expr,
            res,
            receiver,
            args,
            optional,
            span,
            receiver_value: None,
            receiver_evaluated: false,
            receiver_place: None,
            given_values: (0..len).map(|_| None).collect(),
            given_places: (0..len).map(|_| None).collect(),
            next_arg: 0,
            params: Vec::new(),
            writebacks: Vec::new(),
            next_param: 0,
        }
    }
}

struct ValueCall {
    callee: Value,
    args: Vec<ast::Arg>,
    next: usize,
    values: Vec<Value>,
    wrap: Option<(ModuleId, ExprId)>,
    module: ModuleId,
    span: Span,
}

struct StringState {
    parts: Vec<StrPart>,
    next: usize,
    text: String,
}

struct AggregateState {
    elems: Vec<ExprId>,
    next: usize,
    values: Vec<Value>,
}

struct TupleTarget {
    expr: ExprId,
    path: Vec<u32>,
}

enum AggregateKind {
    List,
    Tuple,
}

struct MapState {
    entries: Vec<(ExprId, ExprId)>,
    next: usize,
    map: WzMap,
    key: Option<Value>,
    displaced: Vec<Value>,
    cleanup_displaced: bool,
    span: Span,
}

pub(super) struct OwnedDrop {
    slot: u32,
    moved: Vec<Vec<u32>>,
}

impl OwnedDrop {
    pub(super) fn parameters(count: u32) -> Vec<Self> {
        (0..count)
            .rev()
            .map(|slot| Self {
                slot,
                moved: Vec::new(),
            })
            .collect()
    }
}

impl From<Drop> for OwnedDrop {
    fn from(drop: Drop) -> Self {
        Self {
            slot: drop.slot,
            moved: drop.moved,
        }
    }
}

enum LoopState {
    InoutItems {
        pat: PatId,
        body: ExprId,
        place: Place,
        binder: u32,
        next: usize,
        len: usize,
    },
    Items {
        pat: PatId,
        body: ExprId,
        span: Span,
        slot: u32,
        next: usize,
        len: usize,
        linear: bool,
    },
    Range {
        pat: PatId,
        body: ExprId,
        next: i64,
        end: i64,
        inclusive: bool,
    },
    While {
        cond: ExprId,
        body: ExprId,
    },
    Infinite {
        body: ExprId,
    },
}

struct Abandon {
    drops: Vec<OwnedDrop>,
    next: usize,
    leaves: VecDeque<(FnId, Value)>,
    tail: VecDeque<(FnId, Value)>,
    module: ModuleId,
    span: Span,
    after: AfterCleanup,
    retire: Option<CallOwnership>,
}

enum AfterCleanup {
    Signal(Signal),
    Value(Value),
}

/// The steps that follow a binding, run in order.
enum Resume {
    Leaves(VecDeque<(FnId, Value)>, Span),
    Cleanup(Span),
    Scoped(ExprId),
    Unit,
}

struct CallBoundary {
    expr: Option<ExprId>,
    writebacks: Vec<(usize, Place)>,
    module: ModuleId,
    span: Span,
    ownership: CallOwnership,
}

enum Cont {
    FinishExpr {
        expr: ExprId,
        mark: usize,
        own: bool,
    },
    OwnResult(ExprId),
    String(StringState),
    Field {
        expr: ExprId,
        optional: bool,
    },
    CallableField {
        expr: ExprId,
        index: u32,
        args: Vec<ast::Arg>,
        optional: bool,
        module: ModuleId,
        span: Span,
    },
    ValueCallee {
        args: Vec<ast::Arg>,
        module: ModuleId,
        span: Span,
    },
    ValueArg(ValueCall),
    Unary {
        op: UnOp,
        module: ModuleId,
        span: Span,
    },
    BinaryLhs {
        op: BinOp,
        rhs: ExprId,
        module: ModuleId,
        span: Span,
    },
    BinaryRhs {
        op: BinOp,
        lhs: Value,
        module: ModuleId,
        span: Span,
    },
    /// The operand at `next` of an ordering chain is being evaluated, and
    /// `left` is the one before it.
    Chain {
        operands: Vec<ExprId>,
        ops: Vec<BinOp>,
        next: usize,
        left: Option<Value>,
        module: ModuleId,
        span: Span,
    },
    If {
        yes: ExprId,
        no: Option<ExprId>,
    },
    Match(Vec<ast::MatchArm>),
    Resume(Resume),
    MatchGuard {
        value: Value,
        arms: Vec<ast::MatchArm>,
        next: usize,
        body: ExprId,
    },
    IndexBase {
        expr: ExprId,
        index: ExprId,
        module: ModuleId,
        span: Span,
    },
    IndexValue {
        expr: ExprId,
        kind: IndexKind,
        base: Value,
        module: ModuleId,
        span: Span,
    },
    RangeStart {
        end: ExprId,
        inclusive: bool,
    },
    RangeEnd {
        start: i64,
        inclusive: bool,
    },
    Block {
        block: ast::Block,
        next: usize,
        span: Span,
    },
    ScopeEnd(Span),
    Let {
        pattern: PatId,
        value: ExprId,
        span: Span,
    },
    Discard(Span),
    AssignPlace {
        op: Option<BinOp>,
        value: ExprId,
        module: ModuleId,
        span: Span,
    },
    AssignValue {
        place: Place,
        source: ExprId,
        held: Option<(BinOp, Value)>,
        module: ModuleId,
        span: Span,
    },
    TupleAssignValue {
        targets: Vec<ExprId>,
        source: ExprId,
        span: Span,
    },
    TupleAssignPlace {
        targets: Vec<TupleTarget>,
        value: Option<Value>,
        next: usize,
        source: ExprId,
        span: Span,
    },
    AssertLhs {
        op: BinOp,
        rhs: ExprId,
        module: ModuleId,
        span: Span,
    },
    AssertRhs {
        op: BinOp,
        lhs: Value,
        module: ModuleId,
        span: Span,
    },
    AssertCond {
        message: Option<ExprId>,
        module: ModuleId,
        span: Span,
    },
    AssertMessage {
        module: ModuleId,
        span: Span,
    },
    IterStart {
        pat: PatId,
        body: ExprId,
        span: Span,
        slot: u32,
        linear: bool,
    },
    InoutIterStart {
        pat: PatId,
        body: ExprId,
    },
    WhileCond(LoopState),
    LoopBody(LoopState),
    Return {
        span: Span,
        value: ExprId,
    },
    Try {
        expr: ExprId,
        span: Span,
        operand: ExprId,
    },
    /// A converting `try`'s conversion returned the error to propagate.
    Converted {
        span: Span,
    },
    Aggregate(AggregateState, AggregateKind),
    MapKey(MapState),
    MapValue(MapState),
    PlaceStep(PlaceState, IndexKind),
    ReceiverValue(ResolvedCall),
    ReceiverPlace(ResolvedCall),
    /// A linear receiver a `read` parameter borrows where it stands.
    ReceiverRead(ResolvedCall),
    ArgValue(ResolvedCall),
    ArgPlace(ResolvedCall),
    ArgRead(ResolvedCall),
    DefaultFrame(ResolvedCall),
    DefaultUnwind(ResolvedCall),
    ReadDefaults(Vec<Value>, ModuleId, Span),
    Wrap {
        module: ModuleId,
        expr: ExprId,
    },
    Call(CallBoundary),
    Abandon(Abandon),
    UnwindFrame(Option<CallBoundary>),
}

struct Machine<'interp, 'checked> {
    interp: &'interp mut Interp<'checked>,
    frames: Vec<Frame>,
    conts: Vec<Cont>,
}

impl<'interp, 'checked> Machine<'interp, 'checked> {
    fn new(interp: &'interp mut Interp<'checked>, root: Frame) -> Self {
        Self {
            interp,
            frames: vec![root],
            conts: Vec::new(),
        }
    }

    fn run(mut self, expr: ExprId) -> (Flow<Value>, Frame) {
        let action = self.scoped_expr(expr);
        self.run_action(action)
    }

    fn run_action(mut self, mut action: Action) -> (Flow<Value>, Frame) {
        let result = loop {
            action = match action {
                Action::Eval(expr) => self.begin_expr(expr, true),
                Action::EvalBorrow(expr) => {
                    let own = !self.is_direct_place(expr);
                    self.begin_expr(expr, own)
                }
                Action::EvalPlace(expr) => self.eval_place(expr),
                Action::Value(value) => match self.conts.pop() {
                    Some(cont) => self.resume(cont, value),
                    None => break Ok(value),
                },
                Action::Place(place) => match self.conts.pop() {
                    Some(cont) => self.resume_place(cont, place),
                    None => unreachable!("a place always has a consumer"),
                },
                Action::Signal(signal) => match self.unwind(signal) {
                    Ok(next) => next,
                    Err(signal) => break Err(signal),
                },
            };
        };
        let root = self.frames.into_iter().next().expect("root frame");
        (result, root)
    }

    fn frame(&self) -> &Frame {
        self.frames.last().expect("active frame")
    }

    fn module(&self) -> ModuleId {
        self.frame().module
    }

    /// The ownership plan of the current frame.
    fn ownership(&self) -> crate::check::Ownership<'checked> {
        self.interp.ownership(self.frame())
    }

    fn value(&self, result: Flow<Value>) -> Action {
        match result {
            Ok(value) => Action::Value(value),
            Err(signal) => Action::Signal(*signal),
        }
    }

    fn begin_expr(&mut self, expr: ExprId, own: bool) -> Action {
        let mark = self.frame().temps.len();
        self.conts.push(Cont::FinishExpr { expr, mark, own });
        self.eval(expr)
    }

    fn is_direct_place(&self, expr: ExprId) -> bool {
        let module = self.module();
        match self.interp.ast(module).expr(expr).kind {
            ast::ExprKind::Name(_) => matches!(
                self.interp.tables(module).name_res.get(&expr),
                Some(NameRes::Local(_) | NameRes::Capture(_))
            ),
            ast::ExprKind::Field {
                base,
                optional: false,
                ..
            } => self.is_direct_place(base),
            _ => false,
        }
    }
}

impl Machine<'_, '_> {
    fn eval(&mut self, expr: ExprId) -> Action {
        let module = self.module();
        let node = self.interp.ast(module).expr(expr).clone();
        let span = node.span;
        match node.kind {
            ast::ExprKind::Missing(_) => unreachable!("missing expression survived checking"),
            ast::ExprKind::Int(value) => Action::Value(Value::int_literal(
                value,
                self.interp.literal_type(module, expr),
            )),
            ast::ExprKind::Float(value) => Action::Value(Value::float_literal(
                value,
                self.interp.literal_type(module, expr),
            )),
            ast::ExprKind::Bool(value) => Action::Value(Value::Bool(value)),
            ast::ExprKind::Str(parts) => self.next_string(StringState {
                parts,
                next: 0,
                text: String::new(),
            }),
            ast::ExprKind::Name(_) => {
                let frame = self.frames.last_mut().expect("active frame");
                let result = self.interp.eval_resolved_name(frame, expr);
                self.value(result)
            }
            ast::ExprKind::Field { base, optional, .. } => {
                if self.interp.tables(module).name_res.contains_key(&expr) {
                    let frame = self.frames.last_mut().expect("active frame");
                    let result = self.interp.eval_resolved_name(frame, expr);
                    return self.value(result);
                }
                self.conts.push(Cont::Field { expr, optional });
                Action::EvalBorrow(base)
            }
            ast::ExprKind::MethodCall {
                base,
                args,
                optional,
                ..
            } => {
                if !self.interp.tables(module).call_res.contains_key(&expr) {
                    return self.unresolved_call(expr);
                }
                let field_call = self
                    .interp
                    .tables(module)
                    .call_res
                    .get(&expr)
                    .is_some_and(|res| matches!(res.target, CallTarget::Value));
                if field_call {
                    let index = self.interp.tables(module).field_res[&expr];
                    self.conts.push(Cont::CallableField {
                        expr,
                        index,
                        args,
                        optional,
                        module,
                        span,
                    });
                    Action::EvalBorrow(base)
                } else {
                    let res = self.interp.tables(module).call_res[&expr].clone();
                    self.start_resolved(ResolvedCall::new(
                        expr,
                        res,
                        Some(base),
                        args,
                        optional,
                        span,
                    ))
                }
            }
            ast::ExprKind::Call { callee, args, .. } => {
                let res = self.interp.tables(module).call_res.get(&expr).cloned();
                if res.is_none() && !self.interp.tables(module).name_res.contains_key(&callee) {
                    return self.unresolved_call(expr);
                }
                if let Some(res) = res
                    && !matches!(res.target, CallTarget::Value)
                {
                    self.start_resolved(ResolvedCall::new(expr, res, None, args, false, span))
                } else {
                    self.conts.push(Cont::ValueCallee { args, module, span });
                    Action::EvalBorrow(callee)
                }
            }
            ast::ExprKind::Index { base, index } => {
                self.conts.push(Cont::IndexBase {
                    expr,
                    index,
                    module,
                    span,
                });
                if matches!(
                    self.interp.tables(module).index_kind.get(&expr),
                    Some(IndexKind::ListSlice)
                ) {
                    Action::Eval(base)
                } else {
                    Action::EvalBorrow(base)
                }
            }
            ast::ExprKind::Range {
                start,
                end,
                inclusive,
            } => {
                self.conts.push(Cont::RangeStart { end, inclusive });
                Action::Eval(start)
            }
            ast::ExprKind::Unary { op, operand } => {
                self.conts.push(Cont::Unary { op, module, span });
                Action::Eval(operand)
            }
            ast::ExprKind::Binary { op, lhs, rhs } => {
                self.conts.push(Cont::BinaryLhs {
                    op,
                    rhs,
                    module,
                    span,
                });
                Action::Eval(lhs)
            }
            ast::ExprKind::Chain { operands, ops } => {
                let first = operands[0];
                self.conts.push(Cont::Chain {
                    operands,
                    ops,
                    next: 0,
                    left: None,
                    module,
                    span,
                });
                Action::Eval(first)
            }
            ast::ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                self.conts.push(Cont::If {
                    yes: then_branch,
                    no: else_branch,
                });
                Action::Eval(cond)
            }
            ast::ExprKind::Match {
                scrutinee, arms, ..
            } => {
                self.conts.push(Cont::Match(arms));
                Action::Eval(scrutinee)
            }
            ast::ExprKind::Block(block) => self.next_block(block, 0, span),
            ast::ExprKind::Closure { .. } => {
                let frame = self.frames.last().expect("active frame");
                Action::Value(self.interp.materialize_closure(frame, expr))
            }
            ast::ExprKind::Hole => Action::Signal(*self.interp.panic_at(
                module,
                span,
                hole_message(self.interp.tables(module), expr),
            )),
            ast::ExprKind::Scope { .. } => {
                let drops = self
                    .ownership()
                    .pre_call_drops(expr)
                    .expect("a checked scope has its entry ownership")
                    .iter()
                    .cloned()
                    .map(OwnedDrop::from)
                    .collect();
                self.frames.last_mut().expect("active frame").entry_drops = Some(drops);
                Action::Signal(*self.interp.panic_at(module, span, crate::interp::VM_ONLY))
            }
            ast::ExprKind::Spawn(_) => {
                Action::Signal(*self.interp.panic_at(module, span, crate::interp::VM_ONLY))
            }
            ast::ExprKind::Break => self.start_abandon(span, Signal::Break),
            ast::ExprKind::Continue => self.start_abandon(span, Signal::Continue),
            ast::ExprKind::Return(value) => match value {
                Some(value) => {
                    self.conts.push(Cont::Return { span, value });
                    Action::Eval(value)
                }
                None => self.start_abandon(span, Signal::Return(Value::unit())),
            },
            ast::ExprKind::Try(operand) => {
                self.conts.push(Cont::Try {
                    expr,
                    span,
                    operand,
                });
                Action::Eval(operand)
            }
            ast::ExprKind::List(elems) => self.start_aggregate(elems, AggregateKind::List),
            ast::ExprKind::MapLit(entries) => self.next_map(MapState {
                map: WzMap::default(),
                entries,
                next: 0,
                key: None,
                displaced: Vec::new(),
                cleanup_displaced: self.ownership().linear_expr(expr),
                span,
            }),
            ast::ExprKind::Tuple(elems) if elems.is_empty() => Action::Value(Value::unit()),
            ast::ExprKind::Tuple(elems) => self.start_aggregate(elems, AggregateKind::Tuple),
        }
    }

    fn next_string(&mut self, mut state: StringState) -> Action {
        while state.next < state.parts.len() {
            let part = state.parts[state.next].clone();
            state.next += 1;
            match part {
                StrPart::Text(text) => state.text.push_str(&text),
                StrPart::Hole { expr, .. } => {
                    self.conts.push(Cont::String(state));
                    return Action::Eval(expr);
                }
            }
        }
        Action::Value(Value::str(state.text))
    }

    /// A call left unresolved because an operand never yields.
    fn unresolved_call(&mut self, expr: ExprId) -> Action {
        let module = self.module();
        let operands = crate::check::diverging_operands(
            self.interp.tables(module),
            self.interp.ast(module),
            expr,
        )
        .expect("a checked call is resolved unless an operand diverges");
        self.start_aggregate(operands, AggregateKind::Tuple)
    }

    fn start_aggregate(&mut self, elems: Vec<ExprId>, kind: AggregateKind) -> Action {
        let capacity = elems.len();
        self.next_aggregate(
            AggregateState {
                elems,
                next: 0,
                values: Vec::with_capacity(capacity),
            },
            kind,
        )
    }

    fn next_map(&mut self, mut state: MapState) -> Action {
        if state.next == state.entries.len() {
            for (key, value) in state.entries.iter().copied() {
                self.forget_expr(key);
                self.forget_expr(value);
            }
            let result = Value::Map(Heap::new(state.map));
            return self.start_owned_values(
                std::mem::take(&mut state.displaced),
                self.module(),
                state.span,
                AfterCleanup::Value(result),
            );
        }
        let key = state.entries[state.next].0;
        self.conts.push(Cont::MapKey(state));
        Action::Eval(key)
    }

    fn next_aggregate(&mut self, mut state: AggregateState, kind: AggregateKind) -> Action {
        if state.next == state.elems.len() {
            for expr in state.elems.iter().copied() {
                self.forget_expr(expr);
            }
            return Action::Value(match kind {
                AggregateKind::List => Value::List(WzList::new(state.values)),
                AggregateKind::Tuple => Value::Tuple(Heap::new(state.values)),
            });
        }
        let expr = state.elems[state.next];
        state.next += 1;
        self.conts.push(Cont::Aggregate(state, kind));
        Action::Eval(expr)
    }
}

impl Machine<'_, '_> {
    fn resume(&mut self, cont: Cont, value: Value) -> Action {
        match cont {
            Cont::FinishExpr { expr, mark, own } => self.finish_expr(expr, mark, own, value),
            Cont::OwnResult(expr) => self.own_result(expr, value),
            Cont::String(mut state) => {
                let StrPart::Hole { format, .. } = &state.parts[state.next - 1] else {
                    unreachable!("a string continuation follows a hole")
                };
                match format {
                    Some(spec) => {
                        state
                            .text
                            .push_str(&format_value(&value, spec, self.interp.world()))
                    }
                    None => state
                        .text
                        .push_str(&render_display(&value, self.interp.world())),
                }
                self.next_string(state)
            }
            Cont::Field { expr, optional } => {
                let module = self.module();
                let target = if optional {
                    match self.interp.expect_option(value) {
                        Some(value) => value,
                        None => return Action::Value(self.interp.none_value()),
                    }
                } else {
                    value
                };
                let index = self.interp.tables(module).field_res[&expr];
                let Value::Struct { fields, .. } = target else {
                    unreachable!("field access on non-struct survived checking")
                };
                let value = fields[index as usize].clone();
                Action::Value(if optional {
                    self.interp.rewrap_optional(module, expr, value)
                } else {
                    value
                })
            }
            Cont::CallableField {
                expr,
                index,
                args,
                optional,
                module,
                span,
            } => {
                let target = if optional {
                    match self.interp.expect_option(value) {
                        Some(value) => value,
                        None => return Action::Value(self.interp.none_value()),
                    }
                } else {
                    value
                };
                let Value::Struct { fields, .. } = target else {
                    unreachable!("callable field on non-struct survived checking")
                };
                self.next_value_arg(ValueCall {
                    callee: fields[index as usize].clone(),
                    values: Vec::with_capacity(args.len()),
                    args,
                    next: 0,
                    wrap: optional.then_some((module, expr)),
                    module,
                    span,
                })
            }
            Cont::ValueCallee { args, module, span } => self.next_value_arg(ValueCall {
                callee: value,
                values: Vec::with_capacity(args.len()),
                args,
                next: 0,
                wrap: None,
                module,
                span,
            }),
            Cont::ValueArg(mut state) => {
                state.values.push(value);
                self.next_value_arg(state)
            }
            Cont::Unary { op, module, span } => match (op, value) {
                (UnOp::Not, Value::Bool(value)) => Action::Value(Value::Bool(!value)),
                (UnOp::Neg, Value::Int(value)) => match value.checked_neg() {
                    Some(value) => Action::Value(Value::Int(value)),
                    None => Action::Signal(*self.interp.panic_at(
                        module,
                        span,
                        "Int overflow in negation",
                    )),
                },
                (UnOp::Neg, Value::Float(value)) => Action::Value(Value::Float(
                    checked_float(-value).expect("negation stays finite"),
                )),
                (UnOp::Neg | UnOp::BitNot, value) => {
                    let op = if op == UnOp::Neg {
                        NumOp::Neg
                    } else {
                        NumOp::BitNot
                    };
                    match numeric_unary(op, &value) {
                        Ok(value) => Action::Value(value),
                        Err(message) => {
                            Action::Signal(*self.interp.panic_at(module, span, message))
                        }
                    }
                }
                _ => unreachable!("unary operand type survived checking"),
            },
            Cont::BinaryLhs {
                op,
                rhs,
                module,
                span,
            } => match op {
                BinOp::And if matches!(value, Value::Bool(false)) => {
                    Action::Value(Value::Bool(false))
                }
                BinOp::Or if matches!(value, Value::Bool(true)) => Action::Value(Value::Bool(true)),
                BinOp::And | BinOp::Or => Action::Eval(rhs),
                BinOp::OrElse => match self.interp.expect_option(value) {
                    Some(value) => Action::Value(value),
                    None => Action::Eval(rhs),
                },
                _ => {
                    self.conts.push(Cont::BinaryRhs {
                        op,
                        lhs: value,
                        module,
                        span,
                    });
                    Action::Eval(rhs)
                }
            },
            Cont::BinaryRhs {
                op,
                lhs,
                module,
                span,
            } => self.value(self.interp.apply_binop(op, lhs, value, module, span)),
            Cont::Chain {
                operands,
                ops,
                next,
                left,
                module,
                span,
            } => {
                if let Some(left) = left {
                    match self
                        .interp
                        .apply_binop(ops[next - 1], left, value.clone(), module, span)
                    {
                        Ok(Value::Bool(true)) if next + 1 < operands.len() => {}
                        result => return self.value(result),
                    }
                }
                let operand = operands[next + 1];
                self.conts.push(Cont::Chain {
                    operands,
                    ops,
                    next: next + 1,
                    left: Some(value),
                    module,
                    span,
                });
                Action::Eval(operand)
            }
            Cont::If { yes, no } => {
                if matches!(value, Value::Bool(true)) {
                    Action::Eval(yes)
                } else {
                    match no {
                        Some(no) => Action::Eval(no),
                        None => Action::Value(Value::unit()),
                    }
                }
            }
            Cont::Match(arms) => self.next_match(value, arms, 0),
            Cont::Resume(Resume::Leaves(leaves, span)) => {
                if leaves.is_empty() {
                    return Action::Value(Value::unit());
                }
                let module = self.module();
                self.next_abandon(Abandon {
                    drops: Vec::new(),
                    next: 0,
                    leaves,
                    tail: VecDeque::new(),
                    module,
                    span,
                    after: AfterCleanup::Value(Value::unit()),
                    retire: None,
                })
            }
            Cont::Resume(Resume::Cleanup(span)) => {
                self.start_cleanup(span, AfterCleanup::Value(Value::unit()))
            }
            Cont::Resume(Resume::Scoped(expr)) => self.scoped_expr(expr),
            Cont::Resume(Resume::Unit) => Action::Value(Value::unit()),
            Cont::MatchGuard {
                value: matched,
                arms,
                next,
                body,
            } => {
                if matches!(value, Value::Bool(true)) {
                    let pat = arms[next - 1].pat;
                    let span = self.interp.ast(self.module()).pat(pat).span;
                    let leaves = {
                        let frame = self.frames.last_mut().expect("active frame");
                        self.interp.pattern_leaves(frame, pat, &matched)
                    };
                    self.after_bindings(vec![(leaves, span)], Resume::Scoped(body))
                } else {
                    self.next_match(matched, arms, next)
                }
            }
            Cont::IndexBase {
                expr,
                index,
                module,
                span,
            } => {
                let kind = self.interp.tables(module).index_kind[&expr];
                self.conts.push(Cont::IndexValue {
                    expr,
                    kind,
                    base: value,
                    module,
                    span,
                });
                Action::Eval(index)
            }
            Cont::IndexValue {
                expr,
                kind,
                base,
                module,
                span,
            } => match kind {
                IndexKind::ListIndex => {
                    let Value::Int(index) = value else {
                        unreachable!("Int index survived checking")
                    };
                    if let Value::Bytes(bytes) = &base {
                        return match usize::try_from(index).ok().filter(|&at| at < bytes.len()) {
                            Some(at) => Action::Value(Value::byte(bytes.as_slice()[at])),
                            None => Action::Signal(*self.interp.panic_at(
                                module,
                                span,
                                format!("index {index} is out of bounds (length {})", bytes.len()),
                            )),
                        };
                    }
                    let Value::List(items) = base else {
                        unreachable!("list index base survived checking")
                    };
                    match usize::try_from(index).ok().filter(|&at| at < items.len()) {
                        Some(at) => Action::Value(items[at].clone()),
                        None => Action::Signal(*self.interp.panic_at(
                            module,
                            span,
                            format!("index {index} is out of bounds (length {})", items.len()),
                        )),
                    }
                }
                IndexKind::MapKey => {
                    let key = MapKey::of(&value).expect("map key type survived checking");
                    let Value::Map(map) = base else {
                        unreachable!("map index base survived checking")
                    };
                    Action::Value(match map.get(&key) {
                        Some(value) => self.interp.some_value(value.clone()),
                        None => self.interp.none_value(),
                    })
                }
                IndexKind::ListSlice => {
                    let result = if self.ownership().linear_temp(expr).is_some() {
                        let ast::ExprKind::Index { base: source, .. } =
                            self.interp.ast(module).expr(expr).kind
                        else {
                            unreachable!("slice continuation belongs to index expression")
                        };
                        let slot = self
                            .ownership()
                            .linear_temp(source)
                            .expect("a moved slice source has a temporary");
                        drop(base);
                        let frame = self.frames.last_mut().expect("slice owner frame");
                        let range = self.interp.world().range;
                        match &mut frame.slots[slot as usize] {
                            Slot::Direct(source) => take_list_slice(source, &value, range),
                            Slot::Cell(cell) => {
                                take_list_slice(&mut cell.borrow_mut(), &value, range)
                            }
                            Slot::Uninit => unreachable!("slice base temporary is initialized"),
                        }
                    } else {
                        slice_list(&base, &value, self.interp.world().range)
                    };
                    self.value(
                        result.map_err(|message| self.interp.panic_at(module, span, message)),
                    )
                }
            },
            Cont::RangeStart { end, inclusive } => {
                let Value::Int(start) = value else {
                    unreachable!("range start survived checking")
                };
                self.conts.push(Cont::RangeEnd { start, inclusive });
                Action::Eval(end)
            }
            Cont::RangeEnd { start, inclusive } => {
                let Value::Int(end) = value else {
                    unreachable!("range end survived checking")
                };
                Action::Value(Value::Struct {
                    id: self.interp.world().range,
                    fields: Heap::new(vec![
                        Value::Int(start),
                        Value::Int(end),
                        Value::Bool(inclusive),
                    ]),
                })
            }
            Cont::Block { block, next, span } => self.next_block(block, next, span),
            Cont::ScopeEnd(span) => self.start_cleanup(span, AfterCleanup::Value(value)),
            Cont::Let {
                pattern,
                value: initializer,
                span,
            } => {
                let frame = self.frames.last_mut().expect("active frame");
                let leaves = self.interp.pattern_leaves(frame, pattern, &value);
                self.interp.bind_irrefutable(frame, pattern, value);
                self.forget_expr(initializer);
                self.after_bindings(vec![(leaves, span)], Resume::Unit)
            }
            Cont::Discard(span) => self.start_cleanup(span, AfterCleanup::Value(Value::unit())),
            Cont::AssignValue {
                place,
                source,
                held,
                module,
                span,
            } => {
                let value = match held {
                    Some((op, lhs)) => {
                        match self.interp.apply_binop(op, lhs, value, module, span) {
                            Ok(value) => value,
                            Err(signal) => return Action::Signal(*signal),
                        }
                    }
                    None => value,
                };
                self.forget_expr(source);
                match self.write_place(&place, value) {
                    Ok(()) => Action::Value(Value::unit()),
                    Err((signal, value)) => {
                        self.start_failed_values(vec![value], None, module, span, *signal)
                    }
                }
            }
            Cont::TupleAssignValue {
                targets,
                source,
                span,
            } => {
                let Value::Tuple(values) = value else {
                    unreachable!("tuple assignment value survived checking")
                };
                self.clear_tuple_target_aliases(&targets);
                let value = if self.ownership().linear_temp(source).is_some() {
                    None
                } else {
                    Some(Value::Tuple(values))
                };
                let targets = self.flatten_tuple_targets(&targets);
                if targets.is_empty() {
                    self.start_cleanup(span, AfterCleanup::Value(Value::unit()))
                } else {
                    let first = targets[0].expr;
                    self.conts.push(Cont::TupleAssignPlace {
                        targets,
                        value,
                        next: 0,
                        source,
                        span,
                    });
                    Action::EvalPlace(first)
                }
            }
            Cont::AssertLhs {
                op,
                rhs,
                module,
                span,
            } => {
                self.conts.push(Cont::AssertRhs {
                    op,
                    lhs: value,
                    module,
                    span,
                });
                Action::Eval(rhs)
            }
            Cont::AssertRhs {
                op,
                lhs,
                module,
                span,
            } => {
                let outcome =
                    match self
                        .interp
                        .apply_binop(op, lhs.clone(), value.clone(), module, span)
                    {
                        Ok(value) => value,
                        Err(signal) => return Action::Signal(*signal),
                    };
                if matches!(outcome, Value::Bool(true)) {
                    Action::Value(Value::unit())
                } else {
                    self.assertion_failed(
                        module,
                        span,
                        format!(
                            "assertion failed: {} {} {}",
                            render_display(&lhs, self.interp.world()),
                            op.spelling(),
                            render_display(&value, self.interp.world())
                        ),
                    )
                }
            }
            Cont::AssertCond {
                message,
                module,
                span,
            } => {
                if matches!(value, Value::Bool(true)) {
                    Action::Value(Value::unit())
                } else if let Some(message) = message {
                    self.conts.push(Cont::AssertMessage { module, span });
                    Action::Eval(message)
                } else {
                    self.assertion_failed(module, span, "assertion failed")
                }
            }
            Cont::AssertMessage { module, span } => {
                let Value::Str(message) = value else {
                    unreachable!("assert message type survived checking")
                };
                self.assertion_failed(module, span, message.to_string())
            }
            Cont::IterStart {
                pat,
                body,
                span,
                slot,
                linear,
            } => self.start_iter(value, pat, body, span, slot, linear),
            Cont::WhileCond(state) => {
                if matches!(value, Value::Bool(true)) {
                    let LoopState::While { body, .. } = &state else {
                        unreachable!()
                    };
                    let body = *body;
                    self.conts.push(Cont::LoopBody(state));
                    self.scoped_expr(body)
                } else {
                    Action::Value(Value::unit())
                }
            }
            Cont::LoopBody(state) => match self.commit_inout(&state) {
                Ok(()) => self.next_loop(state),
                Err(failure) => self.start_failed_write(failure),
            },
            Cont::Return {
                span,
                value: returned,
            } => {
                self.forget_expr(returned);
                self.start_abandon(span, Signal::Return(value))
            }
            Cont::Try {
                expr,
                span,
                operand,
            } => match value {
                Value::Enum {
                    id,
                    variant,
                    payload,
                } if id == self.interp.world().result => {
                    self.forget_expr(operand);
                    let module = self.module();
                    if variant == 0 {
                        Action::Value(payload[0].clone())
                    } else if let Some(res) =
                        self.interp.tables(module).call_res.get(&expr).cloned()
                    {
                        self.conts.push(Cont::Converted { span });
                        let mut call = ResolvedCall::new(expr, res, None, Vec::new(), false, span);
                        call.params.push(payload[0].clone());
                        self.dispatch_resolved(call)
                    } else {
                        self.start_abandon(
                            span,
                            Signal::Return(Value::Enum {
                                id,
                                variant,
                                payload,
                            }),
                        )
                    }
                }
                _ => unreachable!("try operand type survived checking"),
            },
            Cont::Converted { span } => {
                let error = Value::Enum {
                    id: self.interp.world().result,
                    variant: 1,
                    payload: Heap::new(vec![value]),
                };
                self.start_abandon(span, Signal::Return(error))
            }
            Cont::Aggregate(mut state, kind) => {
                state.values.push(value);
                self.next_aggregate(state, kind)
            }
            Cont::MapKey(mut state) => {
                let value_expr = state.entries[state.next].1;
                state.key = Some(value);
                self.conts.push(Cont::MapValue(state));
                Action::Eval(value_expr)
            }
            Cont::MapValue(mut state) => {
                let key = MapKey::of(&state.key.take().expect("map key evaluated"))
                    .expect("map key type survived checking");
                if let Some(previous) = state.map.insert(key, value)
                    && state.cleanup_displaced
                {
                    state.displaced.push(previous);
                }
                state.next += 1;
                self.next_map(state)
            }
            Cont::PlaceStep(mut state, kind) => {
                state.projs.push(match kind {
                    IndexKind::ListIndex => {
                        let Value::Int(value) = value else {
                            unreachable!("Int index survived checking")
                        };
                        Proj::ListIdx(value)
                    }
                    IndexKind::MapKey => {
                        Proj::Key(MapKey::of(&value).expect("map key type survived checking"))
                    }
                    IndexKind::ListSlice => Proj::Slice(value),
                });
                self.next_place(state)
            }
            Cont::ReceiverValue(mut state) => {
                state.receiver_evaluated = true;
                state.receiver_value = Some(if state.optional {
                    match self.interp.expect_option(value) {
                        Some(value) => value,
                        None => return Action::Value(self.interp.none_value()),
                    }
                } else {
                    value
                });
                self.next_arg(state)
            }
            Cont::ArgValue(mut state) => {
                let index = state.next_arg - 1;
                state.given_values[index] = Some(value);
                self.next_arg(state)
            }
            Cont::DefaultFrame(mut state) => {
                let ArgSource::Default(default) = state.res.args[state.next_param - 1] else {
                    unreachable!("a default continuation belongs to a default parameter")
                };
                self.forget_expr(default);
                self.frames.pop().expect("default frame");
                state.params.push(value);
                self.next_param(state)
            }
            Cont::ReadDefaults(values, module, span) => {
                let drops = self
                    .ownership()
                    .drops(span)
                    .into_iter()
                    .flatten()
                    .filter(|drop| self.frame().temps.contains(&drop.slot))
                    .cloned()
                    .map(OwnedDrop::from)
                    .collect();
                self.next_abandon(Abandon {
                    drops,
                    next: 0,
                    leaves: cleanup_values(values, self.interp.world()),
                    tail: VecDeque::new(),
                    module,
                    span,
                    after: AfterCleanup::Value(value),
                    retire: None,
                })
            }
            Cont::Wrap { module, expr } => {
                Action::Value(self.interp.rewrap_optional(module, expr, value))
            }
            Cont::Call(call) => self.finish_call(call, value),
            Cont::Abandon(state) => self.next_abandon(state),
            Cont::UnwindFrame(_) | Cont::DefaultUnwind(_) => {
                unreachable!("frame unwind received a value")
            }
            Cont::AssignPlace { .. }
            | Cont::TupleAssignPlace { .. }
            | Cont::ReceiverPlace(_)
            | Cont::ReceiverRead(_)
            | Cont::ArgPlace(_)
            | Cont::ArgRead(_)
            | Cont::InoutIterStart { .. } => {
                unreachable!("place continuation received a value")
            }
        }
    }
}

impl Machine<'_, '_> {
    fn forget_expr(&mut self, expr: ExprId) {
        let Some(slot) = self.ownership().linear_temp(expr) else {
            return;
        };
        if matches!(self.frame().slots[slot as usize], Slot::Uninit) {
            return;
        }
        let frame = self.frames.last_mut().expect("active frame");
        drop(self.interp.take_slot(frame, slot));
    }

    fn finish_expr(&mut self, expr: ExprId, mark: usize, own: bool, value: Value) -> Action {
        let module = self.module();
        let span = self.interp.ast(module).expr(expr).span;
        let children = self.frame().temps[mark..].to_vec();
        let drops: Vec<OwnedDrop> = self
            .ownership()
            .drops(span)
            .into_iter()
            .flatten()
            .filter(|drop| children.contains(&drop.slot))
            .cloned()
            .map(OwnedDrop::from)
            .collect();
        let dropped: HashSet<u32> = drops.iter().map(|drop| drop.slot).collect();
        for slot in children.into_iter().rev() {
            if dropped.contains(&slot) {
                continue;
            }
            let frame = self.frames.last_mut().expect("active frame");
            drop(self.interp.take_slot(frame, slot));
        }
        if !own || self.ownership().linear_temp(expr).is_none() {
            if drops.is_empty() {
                return Action::Value(value);
            }
            return self.start_drops(drops, span, AfterCleanup::Value(value));
        }
        if drops.is_empty() {
            self.own_result(expr, value)
        } else {
            self.conts.push(Cont::OwnResult(expr));
            self.start_drops(drops, span, AfterCleanup::Value(value))
        }
    }

    fn own_result(&mut self, expr: ExprId, value: Value) -> Action {
        let Some(slot) = self.ownership().linear_temp(expr) else {
            return Action::Value(value);
        };
        let frame = self.frames.last_mut().expect("active frame");
        self.interp.write_slot(frame, slot, value.clone());
        frame.temps.push(slot);
        Action::Value(value)
    }
}

pub(super) fn evaluate(interp: &mut Interp<'_>, frame: &mut Frame, expr: ExprId) -> Flow<Value> {
    let placeholder = interp.const_frame(frame.module);
    let root = std::mem::replace(frame, placeholder);
    let (result, root) = Machine::new(interp, root).run(expr);
    *frame = root;
    result
}

/// Abandons what the parameter patterns left unbound, then evaluates the body.
pub(super) fn evaluate_after(
    interp: &mut Interp<'_>,
    frame: &mut Frame,
    bound: Vec<Bound>,
    expr: ExprId,
) -> Flow<Value> {
    let placeholder = interp.const_frame(frame.module);
    let root = std::mem::replace(frame, placeholder);
    let mut machine = Machine::new(interp, root);
    let action = machine.after_bindings(bound, Resume::Scoped(expr));
    let (result, root) = machine.run_action(action);
    *frame = root;
    result
}

pub(super) fn refuse(interp: &mut Interp<'_>, frame: &mut Frame, panic: Panic) -> Flow<Value> {
    let placeholder = interp.const_frame(frame.module);
    let root = std::mem::replace(frame, placeholder);
    let (result, root) =
        Machine::new(interp, root).run_action(Action::Signal(Signal::Panic(panic)));
    *frame = root;
    result
}

#[cfg(test)]
mod delivery_tests {
    use super::super::tests::{failure, load, named, profile};
    use super::*;
    use crate::project::ModuleData;

    #[test]
    fn failed_delivery_cleans_remaining_finals_result_and_restored_caller_in_order() {
        let source = r#"
resource Marker { name: String }
fn helper() uses io { print("helper") }
fn close(value: Marker) uses io {
    match value { Marker(name: name) => {
        print("closed {name}")
        if name == "third" { helper() }
    } }
}
fn transfer(first: inout Marker, second: inout Marker, third: inout Marker) -> Marker uses io {
    Marker(name: "result")
}
fn main() uses io {
    var first = Marker(name: "first")
    var values = [Marker(name: "second")]
    var third = Marker(name: "third")
    let guard = Marker(name: "guard")
    let result = transfer(&first, &values[0], &third)
}
"#;
        let (modules, checked) = load(source);
        let module = checked.entry;
        let main = named(&checked, "main");
        let transfer = named(&checked, "transfer");
        let tables = checked.tables(module);
        let ast = modules[0].ast();
        let call = *tables
            .call_res
            .iter()
            .find(|(_, res)| res.target == CallTarget::Fn(transfer))
            .unwrap()
            .0;
        let slot = |name: &str| {
            tables
                .name_res
                .iter()
                .find_map(|(expr, res)| {
                    let span = ast.expr(*expr).span;
                    match res {
                        NameRes::Local(slot)
                            if &source[span.start as usize..span.end as usize] == name =>
                        {
                            Some(*slot)
                        }
                        _ => None,
                    }
                })
                .or_else(|| {
                    tables.pat_res.iter().find_map(|(pat, res)| {
                        let span = ast.pat(*pat).span;
                        match res {
                            PatRes::Binding(slot)
                                if &source[span.start as usize..span.end as usize] == name =>
                            {
                                Some(*slot)
                            }
                            _ => None,
                        }
                    })
                })
                .unwrap()
        };
        let marker = checked
            .world
            .structs
            .iter()
            .position(|info| info.name == "Marker")
            .unwrap();
        let value = |name: &str| Value::Struct {
            id: crate::check::types::StructId(marker as u32),
            fields: Heap::new(vec![Value::str(name)]),
        };
        let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
        for limit in [1, 4] {
            let mut output = Vec::new();
            let mut stderr = Vec::new();
            let result = {
                let mut driver = crate::runtime::ProductionDriver::new(
                    Vec::new(),
                    TEST_SEED,
                    &mut output,
                    &mut stderr,
                );
                let mut interp =
                    Interp::with_profile(&checked, &units, &mut driver, profile(limit)).unwrap();
                let mut root = interp.new_frame(module, checked.world.fn_info(main).body);
                interp.write_slot(&mut root, slot("first"), Value::unit());
                interp.write_slot(
                    &mut root,
                    slot("values"),
                    Value::List(WzList::new(Vec::new())),
                );
                interp.write_slot(&mut root, slot("third"), Value::unit());
                interp.write_slot(&mut root, slot("guard"), value("guard"));
                let mut callee = interp.new_frame(module, checked.world.fn_info(transfer).body);
                for (param, name) in ["first", "second", "third"].into_iter().enumerate() {
                    interp.write_slot(&mut callee, param as u32, value(name));
                }
                interp.stack.push(StackEntry {
                    name: "transfer".into(),
                    module,
                    span: ast.expr(call).span,
                });
                let ownership = interp.depth.enter(CallAdmission::Guest).unwrap();
                let mut machine = Machine::new(&mut interp, root);
                machine.frames.push(callee);
                let writebacks = ["first", "values", "third"]
                    .into_iter()
                    .enumerate()
                    .map(|(param, name)| {
                        (
                            param,
                            Place {
                                root: NameRes::Local(slot(name)),
                                projs: if param == 1 {
                                    vec![Proj::ListIdx(0)]
                                } else {
                                    Vec::new()
                                },
                                span: ast.expr(call).span,
                            },
                        )
                    })
                    .collect();
                let action = machine.finish_call(
                    CallBoundary {
                        expr: Some(call),
                        writebacks,
                        module,
                        span: ast.expr(call).span,
                        ownership,
                    },
                    value("result"),
                );
                let (result, _) = machine.run_action(action);
                assert_eq!(interp.depth.active(), 0);
                assert!(interp.stack.is_empty());
                result
            };
            let panic = failure(result);
            assert!(panic.message.contains("out of bounds"));
            assert_eq!(panic.suppressed.len(), usize::from(limit == 1));
            if limit == 1 {
                assert!(matches!(
                    panic.suppressed[0].cause,
                    FailureCause::ResourceLimit(_)
                ));
            }
            assert_eq!(
                String::from_utf8(output).unwrap(),
                if limit == 1 {
                    "closed third\nclosed second\nclosed result\nclosed guard\nclosed first\n"
                } else {
                    "closed third\nhelper\nclosed second\nclosed result\nclosed guard\nclosed first\n"
                }
            );
            assert!(stderr.is_empty());
        }
    }

    #[test]
    fn preflight_failure_keeps_move_sources_and_retires_completed_defaults() {
        let source = r#"
resource Marker { name: String }
fn close(value: Marker) uses io {
    match value { Marker(name: name) => print("closed {name}") }
}
fn take(first: inout Marker, number: inout Int, supplied: Marker, made: Marker = Marker(name: "default")) uses io {
    number += 1
}
fn main() uses io {
    var first = Marker(name: "first")
    var values = [1]
    let guard = Marker(name: "guard")
    take(&first, &values[0], Marker(name: "supplied"))
}
"#;
        let (modules, checked) = load(source);
        let module = checked.entry;
        let main = named(&checked, "main");
        let take = named(&checked, "take");
        let tables = checked.tables(module);
        let ast = modules[0].ast();
        let (call, res) = tables
            .call_res
            .iter()
            .find(|(_, res)| res.target == CallTarget::Fn(take))
            .unwrap();
        let call = *call;
        let ast::ExprKind::Call { args, .. } = ast.expr(call).kind.clone() else {
            panic!("named fixture call")
        };
        let slot = |name: &str| {
            tables
                .pat_res
                .iter()
                .find_map(|(pat, res)| {
                    let span = ast.pat(*pat).span;
                    match res {
                        PatRes::Binding(slot)
                            if &source[span.start as usize..span.end as usize] == name =>
                        {
                            Some(*slot)
                        }
                        _ => None,
                    }
                })
                .unwrap()
        };
        let marker = checked
            .world
            .structs
            .iter()
            .position(|info| info.name == "Marker")
            .unwrap();
        let value = |name: &str| Value::Struct {
            id: crate::check::types::StructId(marker as u32),
            fields: Heap::new(vec![Value::str(name)]),
        };
        let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
        for invalidated in [false, true] {
            let mut output = Vec::new();
            let mut stderr = Vec::new();
            let result = {
                let mut driver = crate::runtime::ProductionDriver::new(
                    Vec::new(),
                    TEST_SEED,
                    &mut output,
                    &mut stderr,
                );
                let mut interp =
                    Interp::with_profile(&checked, &units, &mut driver, profile(4)).unwrap();
                let mut root = interp.new_frame(module, checked.world.fn_info(main).body);
                interp.write_slot(&mut root, slot("first"), value("first"));
                interp.write_slot(
                    &mut root,
                    slot("values"),
                    Value::List(WzList::new(if invalidated {
                        Vec::new()
                    } else {
                        vec![Value::Int(1)]
                    })),
                );
                interp.write_slot(&mut root, slot("guard"), value("guard"));
                let supplied = tables.linear_temps[&args[2].value];
                interp.write_slot(&mut root, supplied, value("supplied"));
                let mut state = ResolvedCall::new(
                    call,
                    res.clone(),
                    None,
                    args.clone(),
                    false,
                    ast.expr(call).span,
                );
                state.next_param = res.args.len();
                state.params = vec![
                    Value::unit(),
                    Value::unit(),
                    value("supplied"),
                    value("default"),
                ];
                state.writebacks = vec![
                    (
                        0,
                        Place {
                            root: NameRes::Local(slot("first")),
                            projs: Vec::new(),
                            span: ast.expr(args[0].value).span,
                        },
                    ),
                    (
                        1,
                        Place {
                            root: NameRes::Local(slot("values")),
                            projs: vec![Proj::ListIdx(0)],
                            span: ast.expr(args[1].value).span,
                        },
                    ),
                ];
                let mut machine = Machine::new(&mut interp, root);
                let action = machine.next_param(state);
                let (result, _) = machine.run_action(action);
                assert_eq!(interp.depth.active(), 0);
                assert!(interp.stack.is_empty());
                result
            };
            if invalidated {
                let panic = failure(result);
                assert!(panic.message.contains("out of bounds"));
                assert_eq!(panic.span, ast.expr(args[1].value).span);
                assert_eq!(
                    String::from_utf8(output).unwrap(),
                    "closed default\nclosed supplied\nclosed guard\nclosed first\n"
                );
            } else {
                assert!(result.is_ok());
                assert_eq!(
                    String::from_utf8(output).unwrap(),
                    "closed default\nclosed supplied\n"
                );
            }
            assert!(stderr.is_empty());
        }
    }

    #[test]
    fn failed_builtin_delivery_uses_its_canonical_caller_plan() {
        let source = r#"
resource Marker { name: String }
fn close(value: Marker) uses io {
    match value { Marker(name: name) => print("closed {name}") }
}
fn main() uses io {
    var rows = [[Marker(name: "first")]]
    let guard = Marker(name: "guard")
    push(&rows[0], Marker(name: "new"))
}
"#;
        let (modules, checked) = load(source);
        let module = checked.entry;
        let main = named(&checked, "main");
        let tables = checked.tables(module);
        let ast = modules[0].ast();
        let (call, res) = tables
            .call_res
            .iter()
            .find(|(_, res)| match res.target {
                CallTarget::Builtin(id) => {
                    checked.world.builtin(id).kind == crate::check::world::Builtin::ListPush
                }
                _ => false,
            })
            .unwrap();
        let call = *call;
        let ast::ExprKind::Call { args, .. } = ast.expr(call).kind.clone() else {
            panic!("builtin fixture call")
        };
        let receiver = args[0].value;
        let slot = |name: &str| {
            tables
                .pat_res
                .iter()
                .find_map(|(pat, res)| {
                    let span = ast.pat(*pat).span;
                    match res {
                        PatRes::Binding(slot)
                            if &source[span.start as usize..span.end as usize] == name =>
                        {
                            Some(*slot)
                        }
                        _ => None,
                    }
                })
                .unwrap()
        };
        let marker = checked
            .world
            .structs
            .iter()
            .position(|info| info.name == "Marker")
            .unwrap();
        let value = |name: &str| Value::Struct {
            id: crate::check::types::StructId(marker as u32),
            fields: Heap::new(vec![Value::str(name)]),
        };
        let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
        let mut output = Vec::new();
        let mut stderr = Vec::new();
        let result = {
            let mut driver = crate::runtime::ProductionDriver::new(
                Vec::new(),
                TEST_SEED,
                &mut output,
                &mut stderr,
            );
            let mut interp =
                Interp::with_profile(&checked, &units, &mut driver, profile(4)).unwrap();
            let mut root = interp.new_frame(module, checked.world.fn_info(main).body);
            interp.write_slot(
                &mut root,
                slot("rows"),
                Value::List(WzList::new(Vec::new())),
            );
            interp.write_slot(&mut root, slot("guard"), value("guard"));
            let mut state =
                ResolvedCall::new(call, res.clone(), None, args, false, ast.expr(call).span);
            state.params = vec![Value::List(WzList::new(vec![value("first")])), value("new")];
            state.writebacks = vec![(
                0,
                Place {
                    root: NameRes::Local(slot("rows")),
                    projs: vec![Proj::ListIdx(0)],
                    span: ast.expr(receiver).span,
                },
            )];
            let mut machine = Machine::new(&mut interp, root);
            let action = machine.dispatch_resolved(state);
            let (result, _) = machine.run_action(action);
            assert_eq!(interp.depth.active(), 0);
            assert!(interp.stack.is_empty());
            result
        };
        let panic = failure(result);
        assert!(panic.message.contains("out of bounds"));
        assert_eq!(panic.span, ast.expr(receiver).span);
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "closed new\nclosed first\nclosed guard\n"
        );
        assert!(stderr.is_empty());
    }
}
