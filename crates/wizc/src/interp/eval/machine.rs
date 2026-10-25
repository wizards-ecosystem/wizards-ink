//! Explicit continuations keep guest calls off the Rust stack.

use super::*;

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

impl From<Drop> for OwnedDrop {
    fn from(drop: Drop) -> Self {
        Self {
            slot: drop.slot,
            moved: drop.moved,
        }
    }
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

/// What one pattern binding discards: the resources in fields a terminal `..`
/// omits, and, through the drop plan at the pattern's span, its `_` parts.
pub(super) type Bound = (VecDeque<(FnId, Value)>, Span);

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

struct Machine<'i, 'a> {
    interp: &'i mut Interp<'a>,
    frames: Vec<Frame>,
    conts: Vec<Cont>,
}

impl<'i, 'a> Machine<'i, 'a> {
    fn new(interp: &'i mut Interp<'a>, root: Frame) -> Self {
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
    fn ownership(&self) -> crate::check::Ownership<'a> {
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
                Action::Value(self.interp.make_closure(frame, expr))
            }
            ast::ExprKind::Hole => {
                let expected = self.interp.tables(module).expr_tys.get(&expr).cloned();
                Action::Signal(*self.interp.panic_at(
                    module,
                    span,
                    hole_message(self.interp.world(), expected.as_ref()),
                ))
            }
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

    /// A call the checker could not resolve, because an operand never yields a
    /// value: its operands run up to that one, and the call never does.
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
}

impl Machine<'_, '_> {
    fn resume_place(&mut self, cont: Cont, place: Place) -> Action {
        match cont {
            Cont::AssignPlace {
                op,
                value,
                module,
                span,
            } => {
                let held = match op {
                    Some(op) => match self.read_place(&place) {
                        Ok(value) => Some((op, value)),
                        Err(signal) => return Action::Signal(*signal),
                    },
                    None => None,
                };
                self.conts.push(Cont::AssignValue {
                    place,
                    source: value,
                    held,
                    module,
                    span,
                });
                Action::Eval(value)
            }
            Cont::TupleAssignPlace {
                targets,
                mut value,
                mut next,
                source,
                span,
            } => {
                let transferred =
                    self.swap_tuple_part(source, &mut value, &targets[next].path, Value::unit());
                if let Err((signal, transferred)) = self.write_place(&place, transferred) {
                    let displaced =
                        self.swap_tuple_part(source, &mut value, &targets[next].path, transferred);
                    debug_assert!(matches!(displaced, Value::Unit));
                    return Action::Signal(*signal);
                }
                next += 1;
                if next == targets.len() {
                    self.start_cleanup(span, AfterCleanup::Value(Value::unit()))
                } else {
                    let target = targets[next].expr;
                    self.conts.push(Cont::TupleAssignPlace {
                        targets,
                        value,
                        next,
                        source,
                        span,
                    });
                    Action::EvalPlace(target)
                }
            }
            Cont::ReceiverPlace(mut state) => {
                if let Err(signal) = self.read_place(&place) {
                    return Action::Signal(*signal);
                }
                state.receiver_place = Some(place);
                self.next_arg(state)
            }
            Cont::ArgPlace(mut state) => {
                if let Err(signal) = self.read_place(&place) {
                    return Action::Signal(*signal);
                }
                let index = state.next_arg - 1;
                state.given_places[index] = Some(place);
                self.next_arg(state)
            }
            Cont::ReceiverRead(mut state) => {
                let value = match self.read_place(&place) {
                    Ok(value) => value,
                    Err(signal) => return Action::Signal(*signal),
                };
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
            Cont::ArgRead(mut state) => {
                let value = match self.read_place(&place) {
                    Ok(value) => value,
                    Err(signal) => return Action::Signal(*signal),
                };
                let index = state.next_arg - 1;
                state.given_values[index] = Some(value);
                self.next_arg(state)
            }
            Cont::InoutIterStart { pat, body } => self.start_inout_iter(place, pat, body),
            _ => unreachable!("value continuation received a place"),
        }
    }

    fn unwind(&mut self, mut signal: Signal) -> Flow<Action> {
        loop {
            let Some(cont) = self.conts.pop() else {
                if matches!(signal, Signal::Panic(_)) {
                    self.conts.push(Cont::UnwindFrame(None));
                    return Ok(self.start_unwind_cleanup(signal));
                }
                return Err(Box::new(signal));
            };
            match cont {
                Cont::LoopBody(state) => match &signal {
                    Signal::Break => {
                        return Ok(match self.commit_inout(&state) {
                            Ok(()) => Action::Value(Value::unit()),
                            Err(failure) => self.start_failed_write(failure),
                        });
                    }
                    Signal::Continue => {
                        return Ok(match self.commit_inout(&state) {
                            Ok(()) => self.next_loop(state),
                            Err(failure) => self.start_failed_write(failure),
                        });
                    }
                    Signal::Panic(_) => {
                        if let LoopState::InoutItems { place, next, .. } = &state {
                            let frame = self.frames.last_mut().expect("active frame");
                            if let Err(failure) = self.interp.remove_vacancy(frame, place, next - 1)
                            {
                                let Signal::Panic(primary) = &mut signal else {
                                    unreachable!()
                                };
                                let Signal::Panic(failure) = *failure else {
                                    unreachable!()
                                };
                                primary.suppressed.push(failure);
                            }
                        }
                    }
                    Signal::Return(_) => {
                        if let Err(failure) = self.commit_inout(&state) {
                            return Ok(self.start_failed_write(failure));
                        }
                    }
                },
                Cont::Call(call) => {
                    if matches!(&signal, Signal::Return(_)) {
                        let Signal::Return(value) = signal else {
                            unreachable!()
                        };
                        return Ok(self.finish_call(call, value));
                    }
                    if matches!(signal, Signal::Panic(_)) {
                        self.conts.push(Cont::UnwindFrame(Some(call)));
                        return Ok(self.start_unwind_cleanup(signal));
                    }
                }
                Cont::UnwindFrame(boundary) => {
                    let Signal::Panic(panic) = &mut signal else {
                        unreachable!("only a panic unwinds a frame")
                    };
                    let Some(boundary) = boundary else {
                        return Err(Box::new(signal));
                    };
                    self.frames.pop().expect("panicking frame");
                    self.interp.stack.pop().expect("panicking stack entry");
                    panic.unwind_module = boundary.module;
                    panic.unwind_span = boundary.span;
                    boundary.ownership.retire(&mut self.interp.depth);
                }
                Cont::Abandon(mut state) => {
                    if let Signal::Panic(failure) = signal {
                        match &mut state.after {
                            AfterCleanup::Signal(Signal::Panic(primary)) => {
                                primary.suppressed.push(failure);
                            }
                            AfterCleanup::Value(_) => {
                                let ownership = self.ownership();
                                let frame = self.frames.last_mut().expect("cleanup owner frame");
                                let caller = frame.entry_drops.get_or_insert_with(|| {
                                    ownership
                                        .unwind_drops(state.span)
                                        .into_iter()
                                        .flatten()
                                        .cloned()
                                        .map(OwnedDrop::from)
                                        .collect()
                                });
                                caller.retain(|drop| {
                                    !state.drops.iter().any(|owned| owned.slot == drop.slot)
                                });
                                let after = std::mem::replace(
                                    &mut state.after,
                                    AfterCleanup::Signal(Signal::Panic(failure)),
                                );
                                let AfterCleanup::Value(value) = after else {
                                    unreachable!()
                                };
                                state.tail = cleanup_plan(value, self.interp.world(), &[]);
                            }
                            AfterCleanup::Signal(_) => {
                                state.after = AfterCleanup::Signal(Signal::Panic(failure));
                            }
                        }
                        return Ok(self.next_abandon(state));
                    }
                }
                // The jump's cleanup already closed every live owner, so what
                // an abandoned expression still lists is moved-from.
                Cont::FinishExpr { mark, .. }
                    if matches!(signal, Signal::Break | Signal::Continue) =>
                {
                    let frame = self.frames.last_mut().expect("active frame");
                    let abandoned = frame.temps.split_off(mark.min(frame.temps.len()));
                    for slot in abandoned {
                        if !matches!(frame.slots[slot as usize], Slot::Uninit) {
                            drop(self.interp.take_slot(frame, slot));
                        }
                    }
                }
                Cont::ReadDefaults(values, module, span) => {
                    return Ok(self.start_owned_values(
                        values,
                        module,
                        span,
                        AfterCleanup::Signal(signal),
                    ));
                }
                Cont::DefaultFrame(state) => {
                    self.conts.push(Cont::DefaultUnwind(state));
                    return Ok(self.start_unwind_cleanup(signal));
                }
                Cont::DefaultUnwind(mut state) => {
                    self.frames.pop().expect("default frame");
                    let module = self.module();
                    let Signal::Panic(panic) = &mut signal else {
                        unreachable!("a default expression can only fail with a panic")
                    };
                    panic.unwind_module = module;
                    panic.unwind_span = state.span;
                    let drops = self
                        .ownership()
                        .pre_call_drops(state.expr)
                        .into_iter()
                        .flatten()
                        .cloned()
                        .map(OwnedDrop::from)
                        .collect();
                    self.frames.last_mut().expect("caller frame").entry_drops = Some(drops);
                    let defaults = state
                        .params
                        .iter_mut()
                        .zip(&state.res.args)
                        .filter(|(_, source)| matches!(source, ArgSource::Default(_)))
                        .map(|(value, _)| std::mem::replace(value, Value::unit()))
                        .collect();
                    return Ok(self.start_owned_values(
                        defaults,
                        module,
                        state.span,
                        AfterCleanup::Signal(signal),
                    ));
                }
                _ => {}
            }
        }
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
    fn flatten_tuple_targets(&self, targets: &[ExprId]) -> Vec<TupleTarget> {
        fn collect(
            machine: &Machine<'_, '_>,
            targets: &[ExprId],
            path: &mut Vec<u32>,
            out: &mut Vec<TupleTarget>,
        ) {
            let module = machine.module();
            for (index, target) in targets.iter().enumerate() {
                path.push(index as u32);
                match machine.interp.ast(module).expr(*target).kind.clone() {
                    ast::ExprKind::Tuple(nested) => collect(machine, &nested, path, out),
                    _ => out.push(TupleTarget {
                        expr: *target,
                        path: path.clone(),
                    }),
                }
                path.pop();
            }
        }

        let mut out = Vec::new();
        collect(self, targets, &mut Vec::new(), &mut out);
        out
    }

    fn clear_tuple_target_aliases(&mut self, targets: &[ExprId]) {
        let module = self.module();
        for target in targets {
            if let ast::ExprKind::Tuple(nested) = self.interp.ast(module).expr(*target).kind.clone()
            {
                self.clear_tuple_target_aliases(&nested);
                continue;
            }
            if !self.ownership().linear_expr(*target) {
                continue;
            }
            let place = self
                .static_place(*target)
                .expect("a checked linear assignment target is static");
            let Ok(stale) = self.take_place(&place) else {
                unreachable!("a static assignment target cannot trap")
            };
            drop(stale);
        }
    }

    fn static_place(&self, expr: ExprId) -> Option<Place> {
        let module = self.module();
        let span = self.interp.ast(module).expr(expr).span;
        let mut fields = Vec::new();
        let mut current = expr;
        let root = loop {
            match self.interp.ast(module).expr(current).kind.clone() {
                ast::ExprKind::Name(_) => break self.interp.tables(module).name_res[&current],
                ast::ExprKind::Field { base, .. } => {
                    fields.push(self.interp.tables(module).field_res[&current]);
                    current = base;
                }
                _ => return None,
            }
        };
        fields.reverse();
        Some(Place {
            root,
            projs: fields.into_iter().map(Proj::Field).collect(),
            span,
        })
    }

    fn swap_tuple_part(
        &mut self,
        source: ExprId,
        local: &mut Option<Value>,
        path: &[u32],
        value: Value,
    ) -> Value {
        if let Some(local) = local {
            return Self::swap_tuple_path(local, path, value);
        }
        let slot = self
            .ownership()
            .linear_temp(source)
            .expect("a moved tuple source has a temporary");
        let frame = self.frames.last_mut().expect("active frame");
        let mut tuple = self.interp.take_slot(frame, slot);
        let previous = Self::swap_tuple_path(&mut tuple, path, value);
        self.interp.write_slot(frame, slot, tuple);
        previous
    }

    fn swap_tuple_path(target: &mut Value, path: &[u32], value: Value) -> Value {
        let Some((field, rest)) = path.split_first() else {
            return std::mem::replace(target, value);
        };
        let Value::Tuple(parts) = target else {
            unreachable!("a tuple assignment temporary holds its checked tuple")
        };
        Self::swap_tuple_path(&mut parts.make_mut()[*field as usize], rest, value)
    }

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

    fn start_abandon(&mut self, span: Span, signal: Signal) -> Action {
        if matches!(&signal, Signal::Return(_))
            && let Err((failure, borrowed)) = self.commit_return_inouts()
        {
            let Signal::Return(returned) = signal else {
                unreachable!()
            };
            let Signal::Panic(panic) = &*failure else {
                unreachable!("a place write can only panic")
            };
            return self.start_failed_values(
                vec![borrowed],
                Some(returned),
                panic.unwind_module,
                panic.unwind_span,
                *failure,
            );
        }
        self.start_cleanup(span, AfterCleanup::Signal(signal))
    }

    fn commit_return_inouts(&mut self) -> Result<(), (Box<Signal>, Value)> {
        let floor = self
            .conts
            .iter()
            .rposition(|cont| matches!(cont, Cont::Call(_)))
            .map_or(0, |index| index + 1);
        let commits: Vec<usize> = (floor..self.conts.len())
            .rev()
            .filter(|index| {
                matches!(
                    self.conts[*index],
                    Cont::LoopBody(LoopState::InoutItems { .. })
                )
            })
            .collect();
        for index in commits {
            let Cont::LoopBody(state) = self.conts.remove(index) else {
                unreachable!()
            };
            self.commit_inout(&state)?;
        }
        Ok(())
    }

    fn start_cleanup(&mut self, span: Span, after: AfterCleanup) -> Action {
        let drops = self
            .ownership()
            .drops(span)
            .map(<[_]>::to_vec)
            .unwrap_or_default()
            .into_iter()
            .map(OwnedDrop::from)
            .collect();
        self.start_drops(drops, span, after)
    }

    fn start_drops(&mut self, drops: Vec<OwnedDrop>, span: Span, after: AfterCleanup) -> Action {
        let module = self.module();
        self.next_abandon(Abandon {
            drops,
            next: 0,
            leaves: VecDeque::new(),
            tail: VecDeque::new(),
            module,
            span,
            after,
            retire: None,
        })
    }

    fn start_owned_values(
        &mut self,
        values: Vec<Value>,
        module: ModuleId,
        span: Span,
        after: AfterCleanup,
    ) -> Action {
        self.next_abandon(Abandon {
            drops: Vec::new(),
            next: 0,
            leaves: cleanup_values(values, self.interp.world()),
            tail: VecDeque::new(),
            module,
            span,
            after,
            retire: None,
        })
    }

    fn start_failed_values(
        &mut self,
        values: Vec<Value>,
        pending: Option<Value>,
        module: ModuleId,
        span: Span,
        signal: Signal,
    ) -> Action {
        self.next_abandon(Abandon {
            drops: Vec::new(),
            next: 0,
            leaves: cleanup_values(values, self.interp.world()),
            tail: pending.map_or_else(VecDeque::new, |value| {
                cleanup_plan(value, self.interp.world(), &[])
            }),
            module,
            span,
            after: AfterCleanup::Signal(signal),
            retire: None,
        })
    }

    fn start_failed_write(&mut self, failure: (Box<Signal>, Value)) -> Action {
        let (signal, value) = failure;
        let Signal::Panic(panic) = &*signal else {
            unreachable!("a place write can only panic")
        };
        self.start_failed_values(
            vec![value],
            None,
            panic.unwind_module,
            panic.unwind_span,
            *signal,
        )
    }

    fn start_unwind_cleanup(&mut self, signal: Signal) -> Action {
        let Signal::Panic(panic) = &signal else {
            unreachable!("only panics unwind frames")
        };
        let module = self.module();
        let ownership = self.ownership();
        let drops = self
            .frames
            .last_mut()
            .expect("frame being unwound")
            .entry_drops
            .take()
            .unwrap_or_else(|| {
                ownership
                    .unwind_drops(panic.unwind_span)
                    .map(<[_]>::to_vec)
                    .unwrap_or_default()
                    .into_iter()
                    .map(OwnedDrop::from)
                    .collect()
            });
        self.next_abandon(Abandon {
            drops,
            next: 0,
            leaves: VecDeque::new(),
            tail: VecDeque::new(),
            module,
            span: panic.unwind_span,
            after: AfterCleanup::Signal(signal),
            retire: None,
        })
    }

    fn next_abandon(&mut self, mut state: Abandon) -> Action {
        loop {
            if let Some((close, value)) = state.leaves.pop_front() {
                let module = state.module;
                let span = state.span;
                self.conts.push(Cont::Abandon(state));
                return self.enter_named(
                    close,
                    vec![value],
                    (Vec::new(), None),
                    module,
                    span,
                    CallAdmission::Cleanup,
                    false,
                );
            }
            if state.next == state.drops.len() {
                if let Some((close, value)) = state.tail.pop_front() {
                    let module = state.module;
                    let span = state.span;
                    self.conts.push(Cont::Abandon(state));
                    return self.enter_named(
                        close,
                        vec![value],
                        (Vec::new(), None),
                        module,
                        span,
                        CallAdmission::Cleanup,
                        false,
                    );
                }
                if let Some(ownership) = state.retire {
                    ownership.retire(&mut self.interp.depth);
                }
                return match state.after {
                    AfterCleanup::Signal(signal) => Action::Signal(signal),
                    AfterCleanup::Value(value) => Action::Value(value),
                };
            }
            let drop = &state.drops[state.next];
            state.next += 1;
            let (value, argument) = {
                let frame = self.frames.last_mut().expect("owner frame");
                (
                    self.interp.take_slot(frame, drop.slot),
                    frame.closing && drop.slot == 0,
                )
            };
            state.leaves = if argument {
                argument_plan(value, self.interp.world())
            } else {
                cleanup_plan(value, self.interp.world(), &drop.moved)
            };
        }
    }

    fn next_match(&mut self, value: Value, arms: Vec<ast::MatchArm>, mut next: usize) -> Action {
        while next < arms.len() {
            let arm = arms[next].clone();
            next += 1;
            let matches = {
                let frame = self.frames.last_mut().expect("active frame");
                self.interp.initialize_wildcards(frame, arm.pat);
                self.interp.match_pattern(frame, arm.pat, &value)
            };
            if !matches {
                continue;
            }
            if let Some(guard) = arm.guard {
                self.conts.push(Cont::MatchGuard {
                    value,
                    arms,
                    next,
                    body: arm.body,
                });
                return Action::Eval(guard);
            }
            let span = self.interp.ast(self.module()).pat(arm.pat).span;
            let leaves = {
                let frame = self.frames.last_mut().expect("active frame");
                self.interp.pattern_leaves(frame, arm.pat, &value)
            };
            return self.after_bindings(vec![(leaves, span)], Resume::Scoped(arm.body));
        }
        unreachable!("exhaustiveness was proven at check time")
    }

    /// Closes what each binding discards, binding by binding, then runs `then`.
    fn after_bindings(&mut self, bound: Vec<Bound>, then: Resume) -> Action {
        self.conts.push(Cont::Resume(then));
        for (leaves, span) in bound.into_iter().rev() {
            self.conts.push(Cont::Resume(Resume::Cleanup(span)));
            self.conts.push(Cont::Resume(Resume::Leaves(leaves, span)));
        }
        Action::Value(Value::unit())
    }

    fn scoped_expr(&mut self, expr: ExprId) -> Action {
        if !matches!(
            self.interp.ast(self.module()).expr(expr).kind,
            ast::ExprKind::Block(_)
        ) {
            self.conts.push(Cont::ScopeEnd(
                self.interp.ast(self.module()).expr(expr).span,
            ));
        }
        Action::Eval(expr)
    }

    fn start_iter(
        &mut self,
        value: Value,
        pat: PatId,
        body: ExprId,
        span: Span,
        slot: u32,
        linear: bool,
    ) -> Action {
        if let Value::Struct { id, fields } = &value
            && *id == self.interp.world().range
        {
            let (Value::Int(start), Value::Int(end), Value::Bool(inclusive)) =
                (&fields[0], &fields[1], &fields[2])
            else {
                unreachable!("Range fields survived checking")
            };
            return self.next_loop(LoopState::Range {
                pat,
                body,
                next: *start,
                end: *end,
                inclusive: *inclusive,
            });
        }
        let len = iter_len(&value);
        let frame = self.frames.last_mut().expect("active frame");
        self.interp.write_slot(frame, slot, value);
        self.next_loop(LoopState::Items {
            pat,
            body,
            span,
            slot,
            next: 0,
            len,
            linear,
        })
    }

    fn start_inout_iter(&mut self, place: Place, pat: PatId, body: ExprId) -> Action {
        let len = match self
            .interp
            .with_place(self.frame(), &place, |value| match value {
                PlaceValue::Value(Value::List(items)) => items.len(),
                PlaceValue::Window(_, start, end) => end - start,
                _ => unreachable!("mutating iteration over a non-List survived checking"),
            }) {
            Ok(len) => len,
            Err(signal) => return Action::Signal(*signal),
        };
        let module = self.module();
        let Some(PatRes::Binding(binder)) = self.interp.tables(module).pat_res.get(&pat) else {
            unreachable!("a mutating iteration binder survived checking without one slot")
        };
        self.next_loop(LoopState::InoutItems {
            pat,
            body,
            place,
            binder: *binder,
            next: 0,
            len,
        })
    }

    fn commit_inout(&mut self, state: &LoopState) -> Result<(), (Box<Signal>, Value)> {
        let LoopState::InoutItems {
            place,
            binder,
            next,
            ..
        } = state
        else {
            return Ok(());
        };
        let index = next
            .checked_sub(1)
            .expect("an active mutating iteration has an element");
        let mut element = place.clone();
        element.projs.push(Proj::ListIdx(
            i64::try_from(index).expect("a List index fits in Int"),
        ));
        let binding = Place {
            root: NameRes::Local(*binder),
            projs: Vec::new(),
            span: place.span,
        };
        let value = match self.take_place(&binding) {
            Ok(value) => value,
            Err(_) => unreachable!("a mutating iteration binder is a local place"),
        };
        self.write_place(&element, value)
    }

    fn assertion_failed(&self, module: ModuleId, span: Span, text: impl Into<String>) -> Action {
        Action::Signal(*self.interp.panic_at(module, span, text))
    }
}

impl Machine<'_, '_> {
    fn builtin_retain(&self, id: BuiltinId, expr: ExprId) -> crate::interp::builtins::RetainMask {
        let sig = self.interp.world().builtin(id);
        let copy = self
            .frame()
            .copy_variant
            .and_then(|function| self.interp.checked.copy_bounds(function));
        let bounds = copy.unwrap_or_else(|| {
            self.frame().bounds_key.map_or(&[][..], |key| {
                self.interp.tables(self.module()).bodies[&key]
                    .param_bounds
                    .as_slice()
            })
        });
        let actual = self
            .interp
            .tables(self.module())
            .call_type_args
            .get(&expr)
            .cloned()
            .unwrap_or_default();
        let mut retain = crate::interp::builtins::RetainMask::default();
        for (index, ty) in sig.params.iter().enumerate() {
            let kept = (index == 0 && sig.first_inout)
                || !(index == 0 && sig.first_read)
                    && self
                        .interp
                        .world()
                        .holds_resource_with_bounds(&ty.instantiate(&actual), bounds);
            retain.push(kept);
        }
        retain
    }

    /// Whether a call borrows the linear argument it gives `param`, so the
    /// caller keeps it.
    fn borrows_arg(&self, state: &ResolvedCall, param: usize, arg: ExprId) -> bool {
        self.interp.world().param_is_read(&state.res.target, param)
            && self.ownership().linear_expr(arg)
    }

    /// A binding or a field path through one: the linear places the ownership
    /// checker tracks, which a `read` parameter borrows where they stand.
    fn read_place_expr(&self, mut expr: ExprId) -> bool {
        let module = self.module();
        loop {
            match &self.interp.ast(module).expr(expr).kind {
                ast::ExprKind::Field {
                    base,
                    optional: false,
                    ..
                } if !self.interp.tables(module).name_res.contains_key(&expr) => expr = *base,
                ast::ExprKind::Name(_) | ast::ExprKind::Field { .. } => {
                    return matches!(
                        self.interp.tables(module).name_res.get(&expr),
                        Some(crate::check::NameRes::Local(_) | crate::check::NameRes::Capture(_))
                    );
                }
                _ => return false,
            }
        }
    }

    fn param_of(&self, state: &ResolvedCall, wanted: ArgSource) -> Option<usize> {
        state.res.args.iter().position(|source| *source == wanted)
    }

    fn start_resolved(&mut self, state: ResolvedCall) -> Action {
        let takes_receiver = state
            .res
            .args
            .iter()
            .any(|source| matches!(source, ArgSource::Receiver));
        let Some(receiver) = state.receiver.filter(|_| takes_receiver) else {
            return self.next_arg(state);
        };
        let first_inout = match state.res.target {
            CallTarget::Fn(id) => self
                .interp
                .world()
                .fn_info(id)
                .params
                .first()
                .is_some_and(|param| param.inout),
            CallTarget::Builtin(id) => self.interp.world().builtin(id).first_inout,
            CallTarget::Requirement {
                interface,
                requirement,
                ..
            } => self.interp.world().interface_info(interface).requirements[requirement as usize]
                .params
                .first()
                .is_some_and(|param| param.inout),
            _ => false,
        };
        let borrowed = self
            .param_of(&state, ArgSource::Receiver)
            .is_some_and(|param| self.borrows_arg(&state, param, receiver));
        if first_inout {
            self.conts.push(Cont::ReceiverPlace(state));
            Action::EvalPlace(receiver)
        } else if borrowed && self.read_place_expr(receiver) {
            self.conts.push(Cont::ReceiverRead(state));
            Action::EvalPlace(receiver)
        } else {
            self.conts.push(Cont::ReceiverValue(state));
            Action::Eval(receiver)
        }
    }

    fn next_arg(&mut self, mut state: ResolvedCall) -> Action {
        if state.next_arg == state.args.len() {
            return self.next_param(state);
        }
        let next = state.next_arg;
        state.next_arg += 1;
        let arg = &state.args[next];
        let borrowed = self
            .param_of(&state, ArgSource::Given(next as u32))
            .is_some_and(|param| self.borrows_arg(&state, param, arg.value));
        if arg.is_ref {
            let expr = arg.value;
            self.conts.push(Cont::ArgPlace(state));
            Action::EvalPlace(expr)
        } else if borrowed && self.read_place_expr(arg.value) {
            let expr = arg.value;
            self.conts.push(Cont::ArgRead(state));
            Action::EvalPlace(expr)
        } else {
            let expr = arg.value;
            self.conts.push(Cont::ArgValue(state));
            Action::Eval(expr)
        }
    }

    fn next_param(&mut self, mut state: ResolvedCall) -> Action {
        loop {
            if state.next_param == state.res.args.len() {
                assert_eq!(
                    state.res.inout_sources.len(),
                    state.writebacks.len(),
                    "checked inout source facts match resolved destinations"
                );
                for (source, (param, _)) in state.res.inout_sources.iter().zip(&state.writebacks) {
                    assert_eq!(
                        source.param as usize, *param,
                        "checked inout source facts follow resolved parameter order"
                    );
                }
                for (_, place) in &state.writebacks {
                    if let Err(signal) = self.interp.with_place(self.frame(), place, |_| ()) {
                        let module = self.module();
                        let drops = self
                            .ownership()
                            .pre_call_drops(state.expr)
                            .expect("checked call has a pending caller plan")
                            .iter()
                            .cloned()
                            .map(OwnedDrop::from)
                            .collect();
                        self.frames.last_mut().expect("caller frame").entry_drops = Some(drops);
                        let defaults = state
                            .params
                            .iter_mut()
                            .zip(&state.res.args)
                            .filter(|(_, source)| matches!(source, ArgSource::Default(_)))
                            .map(|(value, _)| std::mem::replace(value, Value::unit()))
                            .collect();
                        return self.start_owned_values(
                            defaults,
                            module,
                            state.span,
                            AfterCleanup::Signal(*signal),
                        );
                    }
                }
                for (source, (param, place)) in
                    state.res.inout_sources.iter().zip(&state.writebacks)
                {
                    let value = match source.mode {
                        InoutMode::Copy
                            if !self.interp.can_move_copy_inout(
                                self.frame(),
                                state.expr,
                                place,
                            ) =>
                        {
                            self.read_place(place)
                        }
                        InoutMode::Copy | InoutMode::Move => self.take_place(place),
                    };
                    match value {
                        Ok(value) => state.params[*param] = value,
                        Err(_) => {
                            unreachable!("validated exclusive places cannot change during seating")
                        }
                    }
                }
                if state.optional {
                    self.conts.push(Cont::Wrap {
                        module: self.module(),
                        expr: state.expr,
                    });
                }
                return self.dispatch_resolved(state);
            }
            let param = state.next_param;
            let source = state.res.args[param];
            state.next_param += 1;
            match source {
                ArgSource::Receiver => match state.receiver_place.take() {
                    Some(place) => {
                        state.writebacks.push((param, place));
                        state.params.push(Value::unit());
                    }
                    None => state
                        .params
                        .push(state.receiver_value.take().expect("receiver evaluated")),
                },
                ArgSource::Given(0) if matches!(state.res.target, CallTarget::StructUpdate(_)) => {
                    state.params.push(Value::unit());
                }
                ArgSource::Given(index) => {
                    let index = index as usize;
                    match state.given_places[index].take() {
                        Some(place) => {
                            state.writebacks.push((param, place));
                            state.params.push(Value::unit());
                        }
                        None => state.params.push(
                            state.given_values[index]
                                .take()
                                .expect("argument evaluated"),
                        ),
                    }
                }
                ArgSource::Default(default) => {
                    let CallTarget::Fn(id) = state.res.target else {
                        unreachable!("only named functions have default parameters")
                    };
                    let copy = self.interp.checked.copy_call(
                        self.module(),
                        state.expr,
                        self.frame().copy_variant.is_some(),
                    );
                    let module = self.interp.world().fn_info(id).module;
                    let mut frame = self.interp.new_frame(module, default);
                    frame.copy_variant = copy.then_some(id);
                    self.frames.push(frame);
                    self.conts.push(Cont::DefaultFrame(state));
                    return Action::Eval(default);
                }
            }
        }
    }

    fn dispatch_resolved(&mut self, state: ResolvedCall) -> Action {
        let module = self.module();
        if state.receiver_evaluated
            && let Some(receiver) = state.receiver
            && !self
                .param_of(&state, ArgSource::Receiver)
                .is_some_and(|param| self.borrows_arg(&state, param, receiver))
        {
            self.forget_expr(receiver);
        }
        for (index, arg) in state.args.iter().enumerate() {
            let borrowed = self
                .param_of(&state, ArgSource::Given(index as u32))
                .is_some_and(|param| self.borrows_arg(&state, param, arg.value));
            if !arg.is_ref && !borrowed {
                self.forget_expr(arg.value);
            }
        }
        let read_defaults = state
            .params
            .iter()
            .zip(&state.res.args)
            .enumerate()
            .filter(|(param, (_, source))| {
                matches!(source, ArgSource::Default(_))
                    && self.interp.world().param_is_read(&state.res.target, *param)
            })
            .map(|(_, (value, _))| value.clone())
            .collect::<Vec<_>>();
        if !read_defaults.is_empty() {
            self.conts
                .push(Cont::ReadDefaults(read_defaults, module, state.span));
        }
        match state.res.target {
            CallTarget::Fn(id) => {
                let mut params = state.params;
                if let Some(steps) = self.interp.tables(module).dictionaries.get(&state.expr) {
                    params.extend(self.dictionaries(steps));
                }
                let copy = self.interp.checked.copy_call(
                    module,
                    state.expr,
                    self.frame().copy_variant.is_some(),
                );
                self.enter_named(
                    id,
                    params,
                    (state.writebacks, Some(state.expr)),
                    module,
                    state.span,
                    CallAdmission::Guest,
                    copy,
                )
            }
            CallTarget::Builtin(id) => {
                let kind = self.interp.world().builtin(id).kind;
                let retain = self.builtin_retain(id, state.expr);
                match self.interp.run_builtin(
                    kind,
                    state.params,
                    retain.as_slice(),
                    module,
                    state.span,
                ) {
                    Ok(mut success) => {
                        if let Some(value) = success.writeback {
                            let (param, place) =
                                state.writebacks.first().expect("inout builtin has a place");
                            if let Err((signal, value)) = self.write_place(place, value) {
                                success.owned.push(crate::interp::builtins::OwnedValue {
                                    param: *param,
                                    value,
                                });
                                success.owned.sort_by_key(|owned| owned.param);
                                self.delivery_drops(state.expr, 0);
                                return self.start_failed_values(
                                    success.owned.into_iter().map(|owned| owned.value).collect(),
                                    Some(success.value),
                                    module,
                                    state.span,
                                    *signal,
                                );
                            }
                        }
                        self.start_owned_values(
                            success.owned.into_iter().map(|owned| owned.value).collect(),
                            module,
                            state.span,
                            AfterCleanup::Value(success.value),
                        )
                    }
                    Err(failure) => self.start_owned_values(
                        failure.owned.into_iter().map(|owned| owned.value).collect(),
                        module,
                        state.span,
                        AfterCleanup::Signal(Signal::Panic(*failure.panic)),
                    ),
                }
            }
            CallTarget::StructCtor(id) => Action::Value(Value::Struct {
                id,
                fields: Heap::new(state.params),
            }),
            CallTarget::StructUpdate(_) => {
                let mut state = state;
                let Some(Value::Struct { id, mut fields }) = state.given_values[0].take() else {
                    unreachable!("a checked update base is a struct")
                };
                let slots = fields.make_mut();
                for (field, (source, value)) in state.res.args.iter().zip(state.params).enumerate()
                {
                    if !matches!(source, ArgSource::Given(0)) {
                        slots[field] = value;
                    }
                }
                Action::Value(Value::Struct { id, fields })
            }
            CallTarget::Variant(id, variant) => Action::Value(Value::Enum {
                id,
                variant,
                payload: Heap::new(state.params),
            }),
            CallTarget::Value => unreachable!("value call is dispatched separately"),
            CallTarget::Requirement {
                requirement, bound, ..
            } => {
                let Value::Tuple(parts) = self.held_dictionary(bound) else {
                    unreachable!("a dictionary is a tuple")
                };
                let Value::Int(index) = parts[0] else {
                    unreachable!("a dictionary starts with its conformance")
                };
                let conformance = self
                    .interp
                    .world()
                    .conformance_info(ConformanceId(index as u32));
                let id = conformance.implementations[requirement as usize]
                    .expect("a conformance in a checked program implements every requirement");
                let mut params = state.params;
                params.extend(parts[1..].iter().cloned());
                self.enter_named(
                    id,
                    params,
                    (state.writebacks, Some(state.expr)),
                    module,
                    state.span,
                    CallAdmission::Guest,
                    false,
                )
            }
        }
    }

    /// The current function's dictionary for its bound `bound`.
    fn held_dictionary(&self, bound: u32) -> Value {
        let frame = self.frame();
        match frame.dictionaries {
            Some(first) => self.interp.read_slot(frame, first + bound),
            None => frame.captures[bound as usize].read(),
        }
    }

    /// The dictionaries a call passes, built from how its types meet its
    /// callee's bounds: each is its conformance's index, then the
    /// dictionaries for that conformance's own bounds.
    fn dictionaries(&self, steps: &[Evidence]) -> Vec<Value> {
        let mut built = Vec::new();
        let mut open: Vec<(Vec<Value>, usize)> = Vec::new();
        for step in steps {
            let mut value = match *step {
                Evidence::Bound(bound) => self.held_dictionary(bound),
                Evidence::Conformance(id) => {
                    let nested = self.interp.world().conformance_info(id).witnesses.len();
                    let parts = vec![Value::Int(i64::from(id.0))];
                    if nested > 0 {
                        open.push((parts, nested));
                        continue;
                    }
                    Value::Tuple(Heap::new(parts))
                }
            };
            loop {
                let Some((parts, remaining)) = open.last_mut() else {
                    built.push(value);
                    break;
                };
                parts.push(value);
                *remaining -= 1;
                if *remaining > 0 {
                    break;
                }
                let (parts, _) = open.pop().expect("an open dictionary");
                value = Value::Tuple(Heap::new(parts));
            }
        }
        built
    }

    fn next_value_arg(&mut self, mut state: ValueCall) -> Action {
        if state.next == state.args.len() {
            for arg in state.args.iter() {
                self.forget_expr(arg.value);
            }
            if let Some((module, expr)) = state.wrap {
                self.conts.push(Cont::Wrap { module, expr });
            }
            return self.enter_value(state.callee, state.values, state.module, state.span);
        }
        let expr = state.args[state.next].value;
        state.next += 1;
        self.conts.push(Cont::ValueArg(state));
        Action::Eval(expr)
    }

    fn enter_value(
        &mut self,
        callee: Value,
        args: Vec<Value>,
        module: ModuleId,
        span: Span,
    ) -> Action {
        match callee {
            Value::Closure(closure) => self.enter_closure(&closure, args, module, span),
            Value::Fn(value) => {
                let id = self.interp.world().fn_id(value.module, value.site);
                self.enter_named(
                    id,
                    args,
                    (Vec::new(), None),
                    module,
                    span,
                    CallAdmission::Guest,
                    false,
                )
            }
            Value::Builtin(id) => {
                let kind = self.interp.world().builtin(id).kind;
                match self.interp.run_builtin(kind, args, &[], module, span) {
                    Ok(success) => {
                        debug_assert!(success.writeback.is_none(), "inout builtins are not values");
                        self.start_owned_values(
                            success.owned.into_iter().map(|owned| owned.value).collect(),
                            module,
                            span,
                            AfterCleanup::Value(success.value),
                        )
                    }
                    Err(failure) => self.start_owned_values(
                        failure.owned.into_iter().map(|owned| owned.value).collect(),
                        module,
                        span,
                        AfterCleanup::Signal(Signal::Panic(*failure.panic)),
                    ),
                }
            }
            Value::StructCtor(id) => Action::Value(Value::Struct {
                id,
                fields: Heap::new(args),
            }),
            Value::VariantCtor(id, variant) => Action::Value(Value::Enum {
                id,
                variant,
                payload: Heap::new(args),
            }),
            _ => unreachable!("non-callable value survived checking"),
        }
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "one named-call entry takes its delivery, site, admission and plan"
    )]
    fn enter_named(
        &mut self,
        id: FnId,
        args: Vec<Value>,
        delivery: (Vec<(usize, Place)>, Option<ExprId>),
        caller_module: ModuleId,
        span: Span,
        admission: CallAdmission,
        copy: bool,
    ) -> Action {
        let (writebacks, expr) = delivery;
        let info = self.interp.world().fn_info(id);
        assert_eq!(
            args.len(),
            info.params.len() + info.witnesses.len(),
            "a named function is entered with its arguments and one dictionary per interface bound"
        );
        let (module, body, callee, patterns) = (
            info.module,
            info.body,
            CallableIdentity {
                module: info.module,
                span: info.span,
                name: info.name.clone(),
            },
            info.params
                .iter()
                .map(|param| param.pattern)
                .collect::<Vec<_>>(),
        );
        self.interp.stack.push(StackEntry {
            name: callee.name.clone(),
            module: caller_module,
            span,
        });
        let params = args.len();
        let mut frame = self.interp.new_frame(module, body);
        frame.dictionaries = Some(patterns.len() as u32);
        frame.copy_variant = copy.then_some(id);
        for (index, value) in args.into_iter().enumerate() {
            self.interp.write_slot(&mut frame, index as u32, value);
        }
        let mut bound = Vec::new();
        let (ownership, refusal) = match self.interp.depth.enter(admission) {
            Ok(ownership) => (ownership, None),
            Err(refusal) => (CallOwnership::Refused, Some(refusal)),
        };
        if refusal.is_some() {
            let read: Vec<bool> = self
                .interp
                .world()
                .fn_info(id)
                .params
                .iter()
                .map(|param| param.read)
                .collect();
            let mut drops = OwnedDrop::parameters(params as u32);
            drops.retain(|drop| !read.get(drop.slot as usize).copied().unwrap_or(false));
            frame.entry_drops = Some(drops);
            frame.closing = false;
        } else {
            for (index, pattern) in patterns.into_iter().enumerate() {
                let value = self.interp.read_slot(&frame, index as u32);
                let span = self.interp.ast(frame.module).pat(pattern).span;
                bound.push((
                    self.interp.pattern_leaves(&mut frame, pattern, &value),
                    span,
                ));
                self.interp.bind_irrefutable(&mut frame, pattern, value);
            }
        }
        self.frames.push(frame);
        self.conts.push(Cont::Call(CallBoundary {
            expr,
            writebacks,
            module: caller_module,
            span,
            ownership,
        }));
        if let Some(refusal) = refusal {
            let mut panic = Panic::resource_limit(
                refusal.at(
                    TaskKey::ROOT,
                    FailureSite::Source {
                        module: caller_module,
                        span,
                    },
                    callee,
                ),
                caller_module,
                span,
                self.interp.stack.clone(),
            );
            panic.unwind_module = module;
            panic.unwind_span = self.interp.ast(module).expr(body).span;
            return Action::Signal(Signal::Panic(panic));
        }
        self.after_bindings(bound, Resume::Scoped(body))
    }

    fn enter_closure(
        &mut self,
        closure: &ClosureValue,
        args: Vec<Value>,
        caller_module: ModuleId,
        span: Span,
    ) -> Action {
        self.interp.stack.push(StackEntry {
            name: "fn(..)".to_string(),
            module: caller_module,
            span,
        });
        let expr = self.interp.ast(closure.module).closure_expr(closure.site);
        let mut frame = self.interp.new_frame(closure.module, expr);
        frame.captures = closure.captures.clone();
        if closure.copy {
            frame.copy_variant = Some(
                self.interp
                    .checked
                    .copy_owner(closure.module, expr)
                    .expect("a Copy closure belongs to a Copy plan"),
            );
        }
        let param_count = args.len() as u32;
        for (index, value) in args.into_iter().enumerate() {
            self.interp.write_slot(&mut frame, index as u32, value);
        }
        let ast::ExprKind::Closure { params, body, .. } =
            self.interp.ast(closure.module).expr(expr).kind.clone()
        else {
            unreachable!("closure value points at a closure expression")
        };
        let mut bound = Vec::new();
        let (ownership, refusal) = match self.interp.depth.enter(CallAdmission::Guest) {
            Ok(ownership) => (ownership, None),
            Err(refusal) => (CallOwnership::Refused, Some(refusal)),
        };
        if refusal.is_some() {
            frame.entry_drops = Some(OwnedDrop::parameters(param_count));
        } else {
            for (index, param) in params.into_iter().enumerate() {
                let value = self.interp.read_slot(&frame, index as u32);
                let span = self.interp.ast(frame.module).pat(param.pattern).span;
                bound.push((
                    self.interp
                        .pattern_leaves(&mut frame, param.pattern, &value),
                    span,
                ));
                self.interp
                    .bind_irrefutable(&mut frame, param.pattern, value);
            }
        }
        self.frames.push(frame);
        self.conts.push(Cont::Call(CallBoundary {
            expr: None,
            writebacks: Vec::new(),
            module: caller_module,
            span,
            ownership,
        }));
        if let Some(refusal) = refusal {
            let mut panic = Panic::resource_limit(
                refusal.at(
                    TaskKey::ROOT,
                    FailureSite::Source {
                        module: caller_module,
                        span,
                    },
                    CallableIdentity {
                        module: closure.module,
                        span: self.interp.ast(closure.module).expr(expr).span,
                        name: "fn(..)".to_string(),
                    },
                ),
                caller_module,
                span,
                self.interp.stack.clone(),
            );
            panic.unwind_module = closure.module;
            panic.unwind_span = self.interp.ast(closure.module).expr(body).span;
            return Action::Signal(Signal::Panic(panic));
        }
        self.after_bindings(bound, Resume::Scoped(body))
    }

    fn delivery_drops(&mut self, call: ExprId, ordinal: u32) {
        let drops = self
            .ownership()
            .writeback_drops(call, ordinal)
            .expect("checked failed-delivery ordinal has a caller plan")
            .iter()
            .cloned()
            .map(OwnedDrop::from)
            .collect();
        self.frames
            .last_mut()
            .expect("delivery caller frame")
            .entry_drops = Some(drops);
    }

    fn finish_call(&mut self, call: CallBoundary, value: Value) -> Action {
        let finals = {
            let frame = self.frames.last_mut().expect("callee frame");
            call.writebacks
                .iter()
                .map(|(param, place)| (place.clone(), self.interp.take_slot(frame, *param as u32)))
                .collect::<Vec<_>>()
        };
        self.frames.pop().expect("callee frame");
        self.interp.stack.pop().expect("callee stack entry");
        let mut finals = finals.into_iter().enumerate();
        while let Some((ordinal, (place, final_value))) = finals.next() {
            if let Err((signal, final_value)) = self.write_place(&place, final_value) {
                let mut owned = vec![final_value];
                owned.extend(finals.map(|(_, (_, value))| value));
                self.delivery_drops(
                    call.expr.expect("named writeback has its checked call"),
                    ordinal as u32,
                );
                return self.next_abandon(Abandon {
                    drops: Vec::new(),
                    next: 0,
                    leaves: cleanup_values(owned, self.interp.world()),
                    tail: cleanup_plan(value, self.interp.world(), &[]),
                    module: call.module,
                    span: call.span,
                    after: AfterCleanup::Signal(*signal),
                    retire: Some(call.ownership),
                });
            }
        }
        call.ownership.retire(&mut self.interp.depth);
        Action::Value(value)
    }
}

impl Machine<'_, '_> {
    fn next_block(&mut self, block: ast::Block, next: usize, span: Span) -> Action {
        if next < block.stmts.len() {
            let stmt = block.stmts[next].clone();
            self.conts.push(Cont::Block {
                block,
                next: next + 1,
                span,
            });
            return self.start_stmt(stmt);
        }
        match block.tail {
            Some(tail) => {
                self.conts.push(Cont::ScopeEnd(span));
                Action::Eval(tail)
            }
            None => self.start_cleanup(span, AfterCleanup::Value(Value::unit())),
        }
    }

    fn start_stmt(&mut self, stmt: ast::Stmt) -> Action {
        let module = self.module();
        match stmt.kind {
            ast::StmtKind::RejectedFunction(_) => {
                unreachable!("rejected declaration survived checking")
            }
            ast::StmtKind::Let { target, value, .. } => {
                self.conts.push(Cont::Let {
                    pattern: target,
                    value,
                    span: stmt.span,
                });
                Action::Eval(value)
            }
            ast::StmtKind::Assign { target, op, value } => {
                if let ast::ExprKind::Tuple(targets) =
                    self.interp.ast(module).expr(target).kind.clone()
                {
                    self.conts.push(Cont::TupleAssignValue {
                        targets,
                        source: value,
                        span: stmt.span,
                    });
                    Action::Eval(value)
                } else {
                    self.conts.push(Cont::AssignPlace {
                        op,
                        value,
                        module,
                        span: stmt.span,
                    });
                    Action::EvalPlace(target)
                }
            }
            ast::StmtKind::Expr(expr) => {
                self.conts.push(Cont::Discard(stmt.span));
                Action::Eval(expr)
            }
            ast::StmtKind::Loop(loop_) => match loop_ {
                ast::LoopKind::Iter {
                    inout,
                    pat,
                    iterable,
                    body,
                } => {
                    if inout {
                        self.conts.push(Cont::InoutIterStart { pat, body });
                        return Action::EvalPlace(iterable);
                    }
                    let slot = self.interp.tables(module).iter_slots[&iterable];
                    let linear = self.ownership().linear_expr(iterable);
                    self.conts.push(Cont::IterStart {
                        pat,
                        body,
                        span: stmt.span,
                        slot,
                        linear,
                    });
                    Action::Eval(iterable)
                }
                ast::LoopKind::While {
                    condition: cond,
                    body,
                } => self.next_loop(LoopState::While { cond, body }),
                ast::LoopKind::Infinite { body } => self.next_loop(LoopState::Infinite { body }),
            },
            ast::StmtKind::Assert { cond, message } => {
                let compared = match &self.interp.ast(module).expr(cond).kind {
                    ast::ExprKind::Binary { op, lhs, rhs }
                        if message.is_none() && op.is_comparison() =>
                    {
                        Some((*op, *lhs, *rhs))
                    }
                    _ => None,
                };
                if let Some((op, lhs, rhs)) = compared {
                    self.conts.push(Cont::AssertLhs {
                        op,
                        rhs,
                        module,
                        span: stmt.span,
                    });
                    Action::Eval(lhs)
                } else {
                    self.conts.push(Cont::AssertCond {
                        message,
                        module,
                        span: stmt.span,
                    });
                    Action::Eval(cond)
                }
            }
        }
    }

    fn next_loop(&mut self, mut state: LoopState) -> Action {
        match &mut state {
            LoopState::InoutItems {
                pat,
                body,
                place,
                next,
                len,
                ..
            } => {
                if *next == *len {
                    return Action::Value(Value::unit());
                }
                let mut element = place.clone();
                element.projs.push(Proj::ListIdx(
                    i64::try_from(*next).expect("a List index fits in Int"),
                ));
                let value = match self.take_place(&element) {
                    Ok(value) => value,
                    Err(signal) => return Action::Signal(*signal),
                };
                let (pat, body) = (*pat, *body);
                *next += 1;
                let frame = self.frames.last_mut().expect("active frame");
                self.interp.bind_irrefutable(frame, pat, value);
                self.conts.push(Cont::LoopBody(state));
                self.scoped_expr(body)
            }
            LoopState::Items {
                pat,
                body,
                span,
                slot,
                next,
                len,
                linear,
            } => {
                if *next == *len {
                    return self.start_cleanup(*span, AfterCleanup::Value(Value::unit()));
                }
                let frame = self.frames.last_mut().expect("active frame");
                // A map's positions are physical, so the cursor steps past the
                // tombstones a removal left ([ADR-0095]).
                let at = match &frame.slots[*slot as usize] {
                    Slot::Direct(value) => iter_advance(value, *next),
                    Slot::Cell(cell) => iter_advance(&cell.borrow(), *next),
                    Slot::Uninit => unreachable!("the iterator binding is initialized"),
                };
                if at >= *len {
                    return self.start_cleanup(*span, AfterCleanup::Value(Value::unit()));
                }
                let (pat, body, slot, linear) = (*pat, *body, *slot, *linear);
                *next = at + 1;
                let frame = self.frames.last_mut().expect("active frame");
                let value = match &mut frame.slots[slot as usize] {
                    Slot::Direct(value) if linear => take_iter_element(value, at),
                    Slot::Direct(value) => iter_element(value, at),
                    Slot::Cell(cell) if linear => take_iter_element(&mut cell.borrow_mut(), at),
                    Slot::Cell(cell) => iter_element(&cell.borrow(), at),
                    Slot::Uninit => unreachable!("the iterator binding is initialized"),
                };
                let leaves = self.interp.pattern_leaves(frame, pat, &value);
                self.interp.bind_irrefutable(frame, pat, value);
                self.conts.push(Cont::LoopBody(state));
                let span = self.interp.ast(self.module()).pat(pat).span;
                self.after_bindings(vec![(leaves, span)], Resume::Scoped(body))
            }
            LoopState::Range {
                pat,
                body,
                next,
                end,
                inclusive,
            } => {
                let runs = if *inclusive {
                    *next <= *end
                } else {
                    *next < *end
                };
                if !runs {
                    return Action::Value(Value::unit());
                }
                let (pat, body, value) = (*pat, *body, *next);
                *next = match next.checked_add(1) {
                    Some(value) => value,
                    None => *end,
                };
                if value == i64::MAX {
                    *inclusive = false;
                    *end = i64::MAX;
                }
                let frame = self.frames.last_mut().expect("active frame");
                self.interp.bind_irrefutable(frame, pat, Value::Int(value));
                self.conts.push(Cont::LoopBody(state));
                self.scoped_expr(body)
            }
            LoopState::While { cond, .. } => {
                let cond = *cond;
                self.conts.push(Cont::WhileCond(state));
                Action::Eval(cond)
            }
            LoopState::Infinite { body } => {
                let body = *body;
                self.conts.push(Cont::LoopBody(state));
                self.scoped_expr(body)
            }
        }
    }

    fn eval_place(&mut self, expr: ExprId) -> Action {
        let module = self.module();
        let span = self.interp.ast(module).expr(expr).span;
        let mut chain = Vec::new();
        let mut current = expr;
        let root = loop {
            match self.interp.ast(module).expr(current).kind.clone() {
                ast::ExprKind::Name(_) => {
                    break self.interp.tables(module).name_res[&current];
                }
                ast::ExprKind::Field { base, .. } | ast::ExprKind::Index { base, .. } => {
                    chain.push(current);
                    current = base;
                }
                _ => unreachable!("place shape survived checking"),
            }
        };
        chain.reverse();
        let steps = chain
            .into_iter()
            .map(
                |step| match self.interp.ast(module).expr(step).kind.clone() {
                    ast::ExprKind::Field { .. } => {
                        PlaceStep::Field(self.interp.tables(module).field_res[&step])
                    }
                    ast::ExprKind::Index { index, .. } => {
                        PlaceStep::Index(self.interp.tables(module).index_kind[&step], index)
                    }
                    _ => unreachable!("place shape survived checking"),
                },
            )
            .collect();
        self.next_place(PlaceState {
            root,
            steps,
            next: 0,
            projs: Vec::new(),
            span,
        })
    }

    fn next_place(&mut self, mut state: PlaceState) -> Action {
        loop {
            if state.next == state.steps.len() {
                return Action::Place(Place {
                    root: state.root,
                    projs: state.projs,
                    span: state.span,
                });
            }
            let step = &state.steps[state.next];
            state.next += 1;
            match step {
                PlaceStep::Field(field) => state.projs.push(Proj::Field(*field)),
                PlaceStep::Index(kind, expr) => {
                    let (kind, expr) = (*kind, *expr);
                    self.conts.push(Cont::PlaceStep(state, kind));
                    return Action::Eval(expr);
                }
            }
        }
    }

    fn read_place(&mut self, place: &Place) -> Flow<Value> {
        let frame = self.frames.last().expect("active frame");
        self.interp.place_read(frame, place)
    }

    fn write_place(&mut self, place: &Place, value: Value) -> Result<(), (Box<Signal>, Value)> {
        let frame = self.frames.last_mut().expect("active frame");
        self.interp.place_write(frame, place, value)
    }

    fn take_place(&mut self, place: &Place) -> Flow<Value> {
        let frame = self.frames.last_mut().expect("active frame");
        self.interp.place_take(frame, place)
    }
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
