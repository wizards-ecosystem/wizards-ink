//! Explicit continuations keep guest calls off the Rust stack.

mod calls;
mod cleanup;
mod places;
mod statements;
mod unwind;

use std::collections::{HashSet, VecDeque};

use crate::ast::{self, StrPart, UnOp};
use crate::check::linear::Drop;
use crate::check::{ArgSource, CallRes, CallTarget, IndexKind, NameRes};
use crate::interp::eval::{Flow, Frame, Interp, Place, Proj, Signal, Slot, hole_message};
use wizexec::execution::{CallAdmission, CallOwnership};
use wizexec::interp::Panic;
use wizexec::interp::value::{
    Heap, MapKey, Value, WzList, WzMap, checked_float, cleanup_values, format_value, numeric_unary,
    render_display, slice_sequence,
};
use wizir::expr::BinOp;
use wizir::ids::Close;
use wizir::ids::{ExprId, PatId, Site};
use wizir::ids::{FnId, ModuleId};
use wizir::numeric::NumOp;

/// What one pattern binding discards: fields a terminal `..` omits and, through its drop plan, its `_` parts.
type Bound = (VecDeque<(Close, Value)>, Site);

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
    site: Site,
}

struct ResolvedCall {
    expr: ExprId,
    resolution: CallRes,
    receiver: Option<ExprId>,
    args: Vec<ast::Arg>,
    optional: bool,
    site: Site,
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
        resolution: CallRes,
        receiver: Option<ExprId>,
        args: Vec<ast::Arg>,
        optional: bool,
        site: Site,
    ) -> Self {
        let len = args.len();
        Self {
            expr,
            resolution,
            receiver,
            args,
            optional,
            site,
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

    fn param_of(&self, wanted: ArgSource) -> Option<usize> {
        self.resolution
            .args
            .iter()
            .position(|source| *source == wanted)
    }
}

struct NamedCall {
    id: FnId,
    args: Vec<Value>,
    writebacks: Vec<(usize, Place)>,
    expr: Option<ExprId>,
    caller_module: ModuleId,
    site: Site,
    admission: CallAdmission,
}

struct ValueCall {
    callee: Value,
    args: Vec<ast::Arg>,
    next: usize,
    values: Vec<Value>,
    wrap: Option<(ModuleId, ExprId)>,
    module: ModuleId,
    site: Site,
}

impl ValueCall {
    #[inline(always)]
    fn new(
        callee: Value,
        args: Vec<ast::Arg>,
        wrap: Option<(ModuleId, ExprId)>,
        module: ModuleId,
        site: Site,
    ) -> Self {
        Self {
            callee,
            values: Vec::with_capacity(args.len()),
            args,
            next: 0,
            wrap,
            module,
            site,
        }
    }
}

/// The operand at `next` of an ordering chain is being evaluated, and `left` is the one before it.
struct ChainState {
    operands: Vec<ExprId>,
    ops: Vec<BinOp>,
    next: usize,
    left: Option<Value>,
    module: ModuleId,
    site: Site,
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
    site: Site,
}

pub(super) struct OwnedDrop {
    slot: u32,
    moved: Vec<Vec<u32>>,
    holds_resource: bool,
}

impl OwnedDrop {
    pub(super) fn parameters(count: u32) -> Vec<Self> {
        (0..count)
            .rev()
            .map(|slot| Self {
                slot,
                moved: Vec::new(),
                holds_resource: true,
            })
            .collect()
    }
}

impl From<Drop> for OwnedDrop {
    fn from(drop: Drop) -> Self {
        Self {
            slot: drop.slot,
            moved: drop.moved,
            holds_resource: drop.holds_resource,
        }
    }
}

enum LoopState {
    Items {
        pat: PatId,
        body: ExprId,
        site: Site,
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
    Stride {
        pat: PatId,
        body: ExprId,
        next: Option<i64>,
        low: i64,
    },
    While {
        condition: ExprId,
        body: ExprId,
    },
    Infinite {
        body: ExprId,
    },
}

struct Cleanup {
    drops: Vec<OwnedDrop>,
    next: usize,
    leaves: VecDeque<(Close, Value)>,
    tail: VecDeque<(Close, Value)>,
    module: ModuleId,
    site: Site,
    after: AfterCleanup,
    retire: Option<CallOwnership>,
}

impl Cleanup {
    #[inline]
    fn new(module: ModuleId, site: Site, after: AfterCleanup) -> Self {
        Self {
            drops: Vec::new(),
            next: 0,
            leaves: VecDeque::new(),
            tail: VecDeque::new(),
            module,
            site,
            after,
            retire: None,
        }
    }
}

enum AfterCleanup {
    Signal(Signal),
    Value(Value),
}

/// The steps that follow a binding, run in order.
enum Resume {
    Leaves(VecDeque<(Close, Value)>, Site),
    Cleanup(Site),
    Scoped(ExprId),
    Unit,
}

struct CallBoundary {
    expr: Option<ExprId>,
    writebacks: Vec<(usize, Place)>,
    module: ModuleId,
    site: Site,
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
        site: Site,
    },
    ValueCallee {
        args: Vec<ast::Arg>,
        module: ModuleId,
        site: Site,
    },
    ValueArg(ValueCall),
    Unary {
        op: UnOp,
        module: ModuleId,
        site: Site,
    },
    BinaryLhs {
        op: BinOp,
        rhs: ExprId,
        module: ModuleId,
        site: Site,
    },
    BinaryRhs {
        op: BinOp,
        lhs: Value,
        module: ModuleId,
        site: Site,
    },
    Chain(ChainState),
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
        site: Site,
    },
    IndexValue {
        kind: IndexKind,
        base: Value,
        module: ModuleId,
        site: Site,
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
        expr: ExprId,
        block: ast::Block,
        next: usize,
    },
    ScopeEnd(Site),
    Let {
        pattern: PatId,
        value: ExprId,
        site: Site,
    },
    /// An expression statement: it drops its own result.
    Discard {
        site: Site,
        expr: ExprId,
    },
    AssignPlace {
        op: Option<BinOp>,
        value: ExprId,
        module: ModuleId,
        site: Site,
    },
    AssignValue {
        place: Place,
        source: ExprId,
        held: Option<(BinOp, Value)>,
        module: ModuleId,
        site: Site,
    },
    TupleAssignValue {
        targets: Vec<ExprId>,
        source: ExprId,
        site: Site,
    },
    TupleAssignPlace {
        targets: Vec<TupleTarget>,
        value: Option<Value>,
        next: usize,
        source: ExprId,
        site: Site,
    },
    AssertLhs {
        op: BinOp,
        rhs: ExprId,
        module: ModuleId,
        site: Site,
    },
    AssertRhs {
        op: BinOp,
        lhs: Value,
        module: ModuleId,
        site: Site,
    },
    AssertCond {
        message: Option<ExprId>,
        module: ModuleId,
        site: Site,
    },
    AssertMessage {
        module: ModuleId,
        site: Site,
    },
    IterStart {
        pat: PatId,
        body: ExprId,
        site: Site,
        slot: u32,
        linear: bool,
    },
    WhileCond(LoopState),
    LoopBody(LoopState),
    Return {
        site: Site,
        value: ExprId,
    },
    Try {
        expr: ExprId,
        site: Site,
        operand: ExprId,
    },
    /// A converting `try`'s conversion returned the error to propagate.
    Converted {
        site: Site,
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
    ReadDefaults(Vec<Value>, ModuleId, Site),
    Wrap {
        module: ModuleId,
        expr: ExprId,
    },
    Call(CallBoundary),
    Cleanup(Cleanup),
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

    fn frame_tables(&self) -> &'checked crate::check::ModuleTables {
        self.interp.tables(self.module())
    }

    fn frame_drops(&self, at: Site) -> Option<&'checked [Drop]> {
        self.frame_tables().drops(self.frame().body?, at)
    }

    fn frame_unwind_drops(&self, at: Site) -> Option<&'checked [Drop]> {
        self.frame_tables().unwind_drops(self.frame().body?, at)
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
                self.interp.tables(module).name_resolutions.get(&expr),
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

    fn eval(&mut self, expr: ExprId) -> Action {
        let module = self.module();
        let node = self.interp.ast(module).expr(expr).clone();
        let site = Site::Expr(expr);
        match node.kind {
            ast::ExprKind::Missing(_) => unreachable!("missing expression survived checking"),
            ast::ExprKind::Int(value) => {
                Action::Value(int_literal(value, self.interp.literal_type(module, expr)))
            }
            ast::ExprKind::Float(value) => {
                Action::Value(float_literal(value, self.interp.literal_type(module, expr)))
            }
            ast::ExprKind::Bool(value) => Action::Value(Value::Bool(value)),
            ast::ExprKind::Str(parts) => self.next_string(StringState {
                parts,
                next: 0,
                text: String::new(),
            }),
            ast::ExprKind::Name(_) => self.eval_name(expr),
            ast::ExprKind::Field { base, optional, .. } => self.start_field(expr, base, optional),
            ast::ExprKind::MethodCall {
                base,
                args,
                optional,
                ..
            } => self.start_method_call(expr, base, args, optional, site),
            ast::ExprKind::Call { callee, args, .. } => self.start_call(expr, callee, args, site),
            ast::ExprKind::Index { base, index } => self.start_index(expr, base, index, site),
            ast::ExprKind::Range {
                start,
                end,
                inclusive,
            } => {
                self.conts.push(Cont::RangeStart { end, inclusive });
                Action::Eval(start)
            }
            ast::ExprKind::Unary { op, operand } => {
                self.conts.push(Cont::Unary { op, module, site });
                Action::Eval(operand)
            }
            ast::ExprKind::Binary { op, lhs, rhs } => {
                self.conts.push(Cont::BinaryLhs {
                    op,
                    rhs,
                    module,
                    site,
                });
                Action::Eval(lhs)
            }
            ast::ExprKind::Chain { operands, ops } => self.start_chain(operands, ops, site),
            ast::ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                self.conts.push(Cont::If {
                    yes: then_branch,
                    no: else_branch,
                });
                Action::Eval(condition)
            }
            ast::ExprKind::Match {
                scrutinee, arms, ..
            } => {
                self.conts.push(Cont::Match(arms));
                Action::Eval(scrutinee)
            }
            ast::ExprKind::Block(block) => self.next_block(expr, block, 0),
            ast::ExprKind::Closure { .. } => {
                let frame = self.frames.last().expect("active frame");
                Action::Value(self.interp.materialize_closure(frame, expr))
            }
            ast::ExprKind::Hole => self.refuse_hole(expr, site),
            ast::ExprKind::Scope { .. } => self.refuse_scope(expr, site),
            ast::ExprKind::Spawn(_) | ast::ExprKind::Supervise { .. } => {
                Action::Signal(*self.interp.panic_at(module, site, wizexec::interp::VM_ONLY))
            }
            ast::ExprKind::Break => self.start_abandon(site, Signal::Break),
            ast::ExprKind::Continue => self.start_abandon(site, Signal::Continue),
            ast::ExprKind::Return(value) => self.start_return(value, site),
            ast::ExprKind::Try(operand) => {
                self.conts.push(Cont::Try {
                    expr,
                    site,
                    operand,
                });
                Action::Eval(operand)
            }
            ast::ExprKind::List(elems) => self.start_aggregate(elems, AggregateKind::List),
            ast::ExprKind::MapLit(entries) => self.start_map(expr, entries, site),
            ast::ExprKind::Tuple(elems) if elems.is_empty() => Action::Value(Value::unit()),
            ast::ExprKind::Tuple(elems) => self.start_aggregate(elems, AggregateKind::Tuple),
        }
    }

    fn eval_name(&mut self, expr: ExprId) -> Action {
        let frame = self.frames.last_mut().expect("active frame");
        let result = self.interp.eval_resolved_name(frame, expr);
        flow_action(result)
    }

    fn start_chain(&mut self, operands: Vec<ExprId>, ops: Vec<BinOp>, site: Site) -> Action {
        let module = self.module();

        let first = operands[0];
        self.conts.push(Cont::Chain(ChainState {
            operands,
            ops,
            next: 0,
            left: None,
            module,
            site,
        }));
        Action::Eval(first)
    }

    fn refuse_hole(&mut self, expr: ExprId, site: Site) -> Action {
        let module = self.module();
        Action::Signal(*self.interp.panic_at(
            module,
            site,
            hole_message(self.interp.tables(module), expr),
        ))
    }

    fn start_return(&mut self, value: Option<ExprId>, site: Site) -> Action {
        match value {
            Some(value) => {
                self.conts.push(Cont::Return { site, value });
                Action::Eval(value)
            }
            None => self.start_abandon(site, Signal::Return(Value::unit())),
        }
    }

    fn start_map(&mut self, expr: ExprId, entries: Vec<(ExprId, ExprId)>, site: Site) -> Action {
        self.next_map(MapState {
            map: WzMap::default(),
            entries,
            next: 0,
            key: None,
            displaced: Vec::new(),
            cleanup_displaced: self.frame_tables().linear_expr(expr),
            site,
        })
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
                state.site,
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
                AggregateKind::Tuple => Value::new_tuple(state.values),
            });
        }
        let expr = state.elems[state.next];
        state.next += 1;
        self.conts.push(Cont::Aggregate(state, kind));
        Action::Eval(expr)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one arm per continuation on the hot path"
    )]
    fn resume(&mut self, cont: Cont, value: Value) -> Action {
        match cont {
            Cont::FinishExpr { expr, mark, own } => self.finish_expr(expr, mark, own, value),
            Cont::OwnResult(expr) => self.own_result(expr, value),
            Cont::String(state) => self.resume_string(state, &value),
            Cont::Field { expr, optional } => self.resume_field(expr, optional, value),
            Cont::CallableField {
                expr,
                index,
                args,
                optional,
                module,
                site,
            } => {
                let Some(target) = self.optional_target(value, optional) else {
                    return Action::Value(self.interp.none_value());
                };
                let Value::Struct(fields) = target else {
                    unreachable!("callable field on non-struct survived checking")
                };
                self.next_value_arg(ValueCall::new(
                    fields[index as usize].clone(),
                    args,
                    optional.then_some((module, expr)),
                    module,
                    site,
                ))
            }
            Cont::ValueCallee { args, module, site } => {
                self.next_value_arg(ValueCall::new(value, args, None, module, site))
            }
            Cont::ValueArg(mut state) => {
                state.values.push(value);
                self.next_value_arg(state)
            }
            Cont::Unary { op, module, site } => self.resume_unary(op, value, module, site),
            Cont::BinaryLhs {
                op,
                rhs,
                module,
                site,
            } => self.resume_binary_left(op, rhs, value, module, site),
            Cont::BinaryRhs {
                op,
                lhs,
                module,
                site,
            } => flow_action(self.interp.apply_binop(op, &lhs, &value, module, site)),
            Cont::Chain(state) => self.resume_chain(state, value),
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
            Cont::Resume(Resume::Leaves(leaves, site)) => self.resume_leaves(leaves, site),
            Cont::Resume(Resume::Cleanup(site)) => {
                self.start_cleanup(site, AfterCleanup::Value(Value::unit()))
            }
            Cont::Resume(Resume::Scoped(expr)) => self.scoped_expr(expr),
            Cont::Resume(Resume::Unit) => Action::Value(Value::unit()),
            Cont::MatchGuard {
                value: matched,
                arms,
                next,
                body,
            } => self.resume_match_guard(matched, arms, next, body, &value),
            Cont::IndexBase {
                expr,
                index,
                module,
                site,
            } => self.resume_index_base(expr, index, value, module, site),
            Cont::IndexValue {
                kind,
                base,
                module,
                site,
            } => match kind {
                IndexKind::ListIndex => self.index_list(base, &value, module, site),
                IndexKind::MapKey => self.index_map(base, &value),
                IndexKind::ListSlice => self.index_slice(&base, &value, module, site),
                IndexKind::Slot | IndexKind::Node | IndexKind::Link => {
                    unreachable!("a domain index is refused when its base is read")
                }
            },
            Cont::RangeStart { end, inclusive } => {
                let Value::Int(start) = value else {
                    unreachable!("range start survived checking")
                };
                self.conts.push(Cont::RangeEnd { start, inclusive });
                Action::Eval(end)
            }
            Cont::RangeEnd { start, inclusive } => self.resume_range_end(start, inclusive, &value),
            Cont::Block { expr, block, next } => self.next_block(expr, block, next),
            Cont::ScopeEnd(site) => self.start_cleanup(site, AfterCleanup::Value(value)),
            Cont::Let {
                pattern,
                value: initializer,
                site,
            } => self.resume_let(pattern, initializer, site, value),
            Cont::Discard { site, expr } => {
                let result = self.frame_tables().linear_temp(expr);
                let drops = self
                    .frame_drops(site)
                    .into_iter()
                    .flatten()
                    .filter(|drop| Some(drop.slot) == result)
                    .cloned()
                    .map(OwnedDrop::from)
                    .collect();
                self.start_drops(drops, site, AfterCleanup::Value(Value::unit()))
            }
            Cont::AssignValue {
                place,
                source,
                held,
                module,
                site,
            } => self.resume_assign(&place, source, held, value, module, site),
            Cont::TupleAssignValue {
                targets,
                source,
                site,
            } => self.resume_tuple_assign(&targets, source, site, value),
            Cont::AssertLhs {
                op,
                rhs,
                module,
                site,
            } => {
                self.conts.push(Cont::AssertRhs {
                    op,
                    lhs: value,
                    module,
                    site,
                });
                Action::Eval(rhs)
            }
            Cont::AssertRhs {
                op,
                lhs,
                module,
                site,
            } => self.resume_assert_right(op, &lhs, &value, module, site),
            Cont::AssertCond {
                message,
                module,
                site,
            } => self.resume_assert_condition(message, &value, module, site),
            Cont::AssertMessage { module, site } => {
                let Value::Str(message) = value else {
                    unreachable!("assert message type survived checking")
                };
                self.assertion_failed(module, site, message.to_string())
            }
            Cont::IterStart {
                pat,
                body,
                site,
                slot,
                linear,
            } => self.start_iter(value, pat, body, site, slot, linear),
            Cont::WhileCond(state) => self.resume_while(state, &value),
            Cont::LoopBody(state) => self.next_loop(state),
            Cont::Return {
                site,
                value: returned,
            } => {
                self.forget_expr(returned);
                self.start_abandon(site, Signal::Return(value))
            }
            Cont::Try {
                expr,
                site,
                operand,
            } => self.resume_try(expr, site, operand, value),
            Cont::Converted { site } => self.resume_converted(site, value),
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
            Cont::MapValue(state) => self.resume_map_value(state, value),
            Cont::PlaceStep(state, kind) => self.resume_place_step(state, kind, value),
            Cont::ReceiverValue(state) => self.resume_receiver(state, value),
            Cont::ArgValue(mut state) => {
                let index = state.next_arg - 1;
                state.given_values[index] = Some(value);
                self.next_arg(state)
            }
            Cont::DefaultFrame(state) => self.resume_default_frame(state, value),
            Cont::ReadDefaults(values, module, site) => {
                self.resume_read_defaults(values, module, site, value)
            }
            Cont::Wrap { module, expr } => {
                Action::Value(self.interp.rewrap_optional(module, expr, value))
            }
            Cont::Call(call) => self.finish_call(call, value),
            Cont::Cleanup(state) => self.next_cleanup(state),
            Cont::UnwindFrame(_) | Cont::DefaultUnwind(_) => {
                unreachable!("frame unwind received a value")
            }
            Cont::AssignPlace { .. }
            | Cont::TupleAssignPlace { .. }
            | Cont::ReceiverPlace(_)
            | Cont::ReceiverRead(_)
            | Cont::ArgPlace(_)
            | Cont::ArgRead(_) => {
                unreachable!("place continuation received a value")
            }
        }
    }

    #[inline]
    fn resume_index_base(
        &mut self,
        expr: ExprId,
        index: ExprId,
        base: Value,
        module: ModuleId,
        site: Site,
    ) -> Action {
        let kind = self.interp.tables(module).index_kind[&expr];
        if kind.is_domain() {
            return Action::Signal(*self.interp.panic_at(
                module,
                site,
                wizexec::interp::DOMAIN_VM_ONLY,
            ));
        }
        self.conts.push(Cont::IndexValue {
            kind,
            base,
            module,
            site,
        });
        Action::Eval(index)
    }

    #[inline]
    fn resume_range_end(&self, start: i64, inclusive: bool, value: &Value) -> Action {
        let Value::Int(end) = *value else {
            unreachable!("range end survived checking")
        };
        Action::Value(Value::new_struct(
            self.interp.world().range,
            vec![Value::Int(start), Value::Int(end), Value::Bool(inclusive)],
        ))
    }

    #[inline]
    fn resume_let(
        &mut self,
        pattern: PatId,
        initializer: ExprId,
        site: Site,
        value: Value,
    ) -> Action {
        let frame = self.frames.last_mut().expect("active frame");
        let leaves = self.interp.pattern_leaves(frame, pattern, &value);
        self.interp.bind_irrefutable(frame, pattern, value);
        self.forget_expr(initializer);
        self.after_bindings(vec![(leaves, site)], Resume::Unit)
    }

    fn resume_converted(&mut self, site: Site, value: Value) -> Action {
        let error = Value::new_enum(self.interp.world().result, 1, vec![value]);
        self.start_abandon(site, Signal::Return(error))
    }

    #[inline]
    fn resume_map_value(&mut self, mut state: MapState, value: Value) -> Action {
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

    #[inline]
    fn resume_default_frame(&mut self, mut state: ResolvedCall, value: Value) -> Action {
        let ArgSource::Default(default) = state.resolution.args[state.next_param - 1] else {
            unreachable!("a default continuation belongs to a default parameter")
        };
        self.forget_expr(default);
        self.frames.pop().expect("default frame");
        state.params.push(value);
        self.next_param(state)
    }

    fn optional_target(&self, value: Value, optional: bool) -> Option<Value> {
        if optional {
            self.interp.expect_option(value)
        } else {
            Some(value)
        }
    }

    fn start_field(&mut self, expr: ExprId, base: ExprId, optional: bool) -> Action {
        let module = self.module();

        if self
            .interp
            .tables(module)
            .name_resolutions
            .contains_key(&expr)
        {
            let frame = self.frames.last_mut().expect("active frame");
            let result = self.interp.eval_resolved_name(frame, expr);
            return flow_action(result);
        }
        self.conts.push(Cont::Field { expr, optional });
        Action::EvalBorrow(base)
    }

    fn start_method_call(
        &mut self,
        expr: ExprId,
        base: ExprId,
        args: Vec<ast::Arg>,
        optional: bool,
        site: Site,
    ) -> Action {
        let module = self.module();

        if !self
            .interp
            .tables(module)
            .call_resolutions
            .contains_key(&expr)
        {
            return self.unresolved_call(expr);
        }
        let field_call = self
            .interp
            .tables(module)
            .call_resolutions
            .get(&expr)
            .is_some_and(|resolution| matches!(resolution.target, CallTarget::Value));
        if field_call {
            let index = self.interp.tables(module).field_resolutions[&expr];
            self.conts.push(Cont::CallableField {
                expr,
                index,
                args,
                optional,
                module,
                site,
            });
            Action::EvalBorrow(base)
        } else {
            let resolution = self.interp.tables(module).call_resolutions[&expr].clone();
            self.start_resolved(ResolvedCall::new(
                expr,
                resolution,
                Some(base),
                args,
                optional,
                site,
            ))
        }
    }

    fn start_call(
        &mut self,
        expr: ExprId,
        callee: ExprId,
        args: Vec<ast::Arg>,
        site: Site,
    ) -> Action {
        let module = self.module();

        let resolution = self
            .interp
            .tables(module)
            .call_resolutions
            .get(&expr)
            .cloned();
        if resolution.is_none()
            && !self
                .interp
                .tables(module)
                .name_resolutions
                .contains_key(&callee)
        {
            return self.unresolved_call(expr);
        }
        if let Some(resolution) = resolution
            && !matches!(resolution.target, CallTarget::Value)
        {
            self.start_resolved(ResolvedCall::new(expr, resolution, None, args, false, site))
        } else {
            self.conts.push(Cont::ValueCallee { args, module, site });
            Action::EvalBorrow(callee)
        }
    }

    fn start_index(&mut self, expr: ExprId, base: ExprId, index: ExprId, site: Site) -> Action {
        let module = self.module();

        self.conts.push(Cont::IndexBase {
            expr,
            index,
            module,
            site,
        });
        Action::EvalBorrow(base)
    }

    fn refuse_scope(&mut self, expr: ExprId, site: Site) -> Action {
        let module = self.module();

        let drops = self
            .frame_tables()
            .pre_call_drops(expr)
            .expect("a checked scope has its entry ownership")
            .iter()
            .cloned()
            .map(OwnedDrop::from)
            .collect();
        self.frames.last_mut().expect("active frame").entry_drops = Some(drops);
        Action::Signal(*self.interp.panic_at(module, site, wizexec::interp::VM_ONLY))
    }

    fn resume_string(&mut self, mut state: StringState, value: &Value) -> Action {
        let StrPart::Hole { format, .. } = &state.parts[state.next - 1] else {
            unreachable!("a string continuation follows a hole")
        };
        match format {
            Some(spec) => state
                .text
                .push_str(&format_value(value, spec, self.interp.run_world())),
            None => state
                .text
                .push_str(&render_display(value, self.interp.run_world())),
        }
        self.next_string(state)
    }

    fn resume_field(&mut self, expr: ExprId, optional: bool, value: Value) -> Action {
        let module = self.module();
        let Some(target) = self.optional_target(value, optional) else {
            return Action::Value(self.interp.none_value());
        };
        let index = self.interp.tables(module).field_resolutions[&expr];
        let Value::Struct(fields) = target else {
            unreachable!("field access on non-struct survived checking")
        };
        let value = fields[index as usize].clone();
        Action::Value(if optional {
            self.interp.rewrap_optional(module, expr, value)
        } else {
            value
        })
    }

    fn resume_unary(&mut self, op: UnOp, value: Value, module: ModuleId, site: Site) -> Action {
        match (op, value) {
            (UnOp::Not, Value::Bool(value)) => Action::Value(Value::Bool(!value)),
            (UnOp::Neg, Value::Int(value)) => match value.checked_neg() {
                Some(value) => Action::Value(Value::Int(value)),
                None => Action::Signal(*self.interp.panic_at(
                    module,
                    site,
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
                    Err(message) => Action::Signal(*self.interp.panic_at(module, site, message)),
                }
            }
            _ => unreachable!("unary operand type survived checking"),
        }
    }

    fn resume_binary_left(
        &mut self,
        op: BinOp,
        rhs: ExprId,
        value: Value,
        module: ModuleId,
        site: Site,
    ) -> Action {
        match op {
            BinOp::And if matches!(value, Value::Bool(false)) => Action::Value(Value::Bool(false)),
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
                    site,
                });
                Action::Eval(rhs)
            }
        }
    }

    fn resume_chain(&mut self, mut state: ChainState, value: Value) -> Action {
        if let Some(left) = state.left.take() {
            match self.interp.apply_binop(
                state.ops[state.next - 1],
                &left,
                &value,
                state.module,
                state.site,
            ) {
                Ok(Value::Bool(true)) if state.next + 1 < state.operands.len() => {}
                result => return flow_action(result),
            }
        }
        state.next += 1;
        state.left = Some(value);
        let operand = state.operands[state.next];
        self.conts.push(Cont::Chain(state));
        Action::Eval(operand)
    }

    fn resume_leaves(&mut self, leaves: VecDeque<(Close, Value)>, site: Site) -> Action {
        if leaves.is_empty() {
            return Action::Value(Value::unit());
        }
        let module = self.module();
        self.next_cleanup(Cleanup {
            leaves,
            ..Cleanup::new(module, site, AfterCleanup::Value(Value::unit()))
        })
    }

    fn resume_match_guard(
        &mut self,
        matched: Value,
        arms: Vec<ast::MatchArm>,
        next: usize,
        body: ExprId,
        value: &Value,
    ) -> Action {
        if matches!(value, Value::Bool(true)) {
            let pat = arms[next - 1].pat;
            let site = Site::Pat(pat);
            let leaves = {
                let frame = self.frames.last_mut().expect("active frame");
                self.interp.pattern_leaves(frame, pat, &matched)
            };
            self.after_bindings(vec![(leaves, site)], Resume::Scoped(body))
        } else {
            self.next_match(matched, arms, next)
        }
    }

    #[inline(always)]
    fn index_list(&mut self, base: Value, value: &Value, module: ModuleId, site: Site) -> Action {
        let Value::Int(index) = *value else {
            unreachable!("Int index survived checking")
        };
        if let Value::Bytes(bytes) = &base {
            let at = self.interp.checked_index(index, bytes.len(), module, site);
            return flow_action(at.map(|at| Value::byte(bytes.as_slice()[at])));
        }
        let Value::List(items) = base else {
            unreachable!("list index base survived checking")
        };
        let at = self.interp.checked_index(index, items.len(), module, site);
        flow_action(at.map(|at| items.get(at).expect("a checked index").into_owned()))
    }

    fn index_map(&mut self, base: Value, value: &Value) -> Action {
        let key = MapKey::of(value).expect("map key type survived checking");
        let Value::Map(map) = base else {
            unreachable!("map index base survived checking")
        };
        Action::Value(match map.get(&key) {
            Some(value) => self.interp.some_value(value.clone()),
            None => self.interp.none_value(),
        })
    }

    fn index_slice(&self, base: &Value, value: &Value, module: ModuleId, site: Site) -> Action {
        let result = slice_sequence(base, value, self.interp.world().range);
        flow_action(result.map_err(|message| self.interp.panic_at(module, site, message)))
    }

    fn resume_assign(
        &mut self,
        place: &Place,
        source: ExprId,
        held: Option<(BinOp, Value)>,
        value: Value,
        module: ModuleId,
        site: Site,
    ) -> Action {
        let value = match held {
            Some((op, lhs)) => match self.interp.apply_binop(op, &lhs, &value, module, site) {
                Ok(value) => value,
                Err(signal) => return Action::Signal(*signal),
            },
            None => value,
        };
        self.forget_expr(source);
        match self.write_place(place, value) {
            Ok(()) => Action::Value(Value::unit()),
            Err((signal, value)) => {
                self.start_failed_values(vec![value], None, module, site, *signal)
            }
        }
    }

    fn resume_tuple_assign(
        &mut self,
        targets: &[ExprId],
        source: ExprId,
        site: Site,
        value: Value,
    ) -> Action {
        let Value::Tuple(values) = value else {
            unreachable!("tuple assignment value survived checking")
        };
        self.clear_tuple_target_aliases(targets);
        let value = if self.frame_tables().linear_temp(source).is_some() {
            None
        } else {
            Some(Value::Tuple(values))
        };
        let targets = self.flatten_tuple_targets(targets);
        if targets.is_empty() {
            self.start_cleanup(site, AfterCleanup::Value(Value::unit()))
        } else {
            let first = targets[0].expr;
            self.conts.push(Cont::TupleAssignPlace {
                targets,
                value,
                next: 0,
                source,
                site,
            });
            Action::EvalPlace(first)
        }
    }

    fn resume_assert_right(
        &mut self,
        op: BinOp,
        lhs: &Value,
        value: &Value,
        module: ModuleId,
        site: Site,
    ) -> Action {
        let outcome = match self.interp.apply_binop(op, lhs, value, module, site) {
            Ok(value) => value,
            Err(signal) => return Action::Signal(*signal),
        };
        if matches!(outcome, Value::Bool(true)) {
            Action::Value(Value::unit())
        } else {
            self.assertion_failed(
                module,
                site,
                format!(
                    "assertion failed: {} {} {}",
                    render_display(lhs, self.interp.run_world()),
                    op.spelling(),
                    render_display(value, self.interp.run_world())
                ),
            )
        }
    }

    fn resume_assert_condition(
        &mut self,
        message: Option<ExprId>,
        value: &Value,
        module: ModuleId,
        site: Site,
    ) -> Action {
        if matches!(value, Value::Bool(true)) {
            Action::Value(Value::unit())
        } else if let Some(message) = message {
            self.conts.push(Cont::AssertMessage { module, site });
            Action::Eval(message)
        } else {
            self.assertion_failed(module, site, "assertion failed")
        }
    }

    fn resume_while(&mut self, state: LoopState, value: &Value) -> Action {
        if matches!(value, Value::Bool(true)) {
            let LoopState::While { body, .. } = &state else {
                unreachable!("a while condition belongs to a while loop")
            };
            let body = *body;
            self.conts.push(Cont::LoopBody(state));
            self.scoped_expr(body)
        } else {
            Action::Value(Value::unit())
        }
    }

    fn resume_try(&mut self, expr: ExprId, site: Site, operand: ExprId, value: Value) -> Action {
        match value {
            Value::Enum(payload) if payload.id() == self.interp.world().result.0 => {
                self.forget_expr(operand);
                let module = self.module();
                if payload.variant() == 0 {
                    Action::Value(payload[0].clone())
                } else if let Some(resolution) = self
                    .interp
                    .tables(module)
                    .call_resolutions
                    .get(&expr)
                    .cloned()
                {
                    self.conts.push(Cont::Converted { site });
                    let mut call =
                        ResolvedCall::new(expr, resolution, None, Vec::new(), false, site);
                    call.params.push(payload[0].clone());
                    self.dispatch_resolved(call)
                } else {
                    self.start_abandon(site, Signal::Return(Value::Enum(payload)))
                }
            }
            _ => unreachable!("try operand type survived checking"),
        }
    }

    fn resume_place_step(
        &mut self,
        mut state: PlaceState,
        kind: IndexKind,
        value: Value,
    ) -> Action {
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
            IndexKind::Slot | IndexKind::Node | IndexKind::Link => {
                unreachable!("a domain place is refused before its index is read")
            }
        });
        self.next_place(state)
    }

    fn resume_receiver(&mut self, mut state: ResolvedCall, value: Value) -> Action {
        state.receiver_evaluated = true;
        let Some(target) = self.optional_target(value, state.optional) else {
            return Action::Value(self.interp.none_value());
        };
        state.receiver_value = Some(target);
        self.next_arg(state)
    }

    fn resume_read_defaults(
        &mut self,
        values: Vec<Value>,
        module: ModuleId,
        site: Site,
        value: Value,
    ) -> Action {
        let drops = self
            .frame_drops(site)
            .into_iter()
            .flatten()
            .filter(|drop| self.frame().temps.contains(&drop.slot))
            .cloned()
            .map(OwnedDrop::from)
            .collect();
        self.next_cleanup(Cleanup {
            drops,
            leaves: cleanup_values(values, self.interp.run_world()),
            ..Cleanup::new(module, site, AfterCleanup::Value(value))
        })
    }

    fn forget_expr(&mut self, expr: ExprId) {
        let Some(slot) = self.frame_tables().linear_temp(expr) else {
            return;
        };
        if matches!(self.frame().slots[slot as usize], Slot::Uninit) {
            return;
        }
        let frame = self.frames.last_mut().expect("active frame");
        drop(frame.take_slot(slot));
    }

    fn finish_expr(&mut self, expr: ExprId, mark: usize, own: bool, value: Value) -> Action {
        let site = Site::Expr(expr);
        let children = self.frame().temps[mark..].to_vec();
        let drops: Vec<OwnedDrop> = self
            .frame_drops(site)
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
            drop(frame.take_slot(slot));
        }
        if !own || self.frame_tables().linear_temp(expr).is_none() {
            if drops.is_empty() {
                return Action::Value(value);
            }
            return self.start_drops(drops, site, AfterCleanup::Value(value));
        }
        if drops.is_empty() {
            self.own_result(expr, value)
        } else {
            self.conts.push(Cont::OwnResult(expr));
            self.start_drops(drops, site, AfterCleanup::Value(value))
        }
    }

    fn own_result(&mut self, expr: ExprId, value: Value) -> Action {
        let Some(slot) = self.frame_tables().linear_temp(expr) else {
            return Action::Value(value);
        };
        let frame = self.frames.last_mut().expect("active frame");
        frame.write_slot(slot, value.clone());
        frame.temps.push(slot);
        Action::Value(value)
    }
}

pub(super) fn evaluate(interp: &mut Interp<'_>, frame: &mut Frame, expr: ExprId) -> Flow<Value> {
    run_on_root(interp, frame, |machine| machine.scoped_expr(expr))
}

/// The body's value, once what the parameter patterns left unbound is abandoned.
pub(super) fn evaluate_after(
    interp: &mut Interp<'_>,
    frame: &mut Frame,
    bound: Vec<Bound>,
    expr: ExprId,
) -> Flow<Value> {
    run_on_root(interp, frame, |machine| {
        machine.after_bindings(bound, Resume::Scoped(expr))
    })
}

pub(super) fn evaluate_refused(
    interp: &mut Interp<'_>,
    frame: &mut Frame,
    panic: Panic,
) -> Flow<Value> {
    run_on_root(interp, frame, |_| Action::Signal(Signal::Panic(panic)))
}

#[inline]
fn flow_action(result: Flow<Value>) -> Action {
    match result {
        Ok(value) => Action::Value(value),
        Err(signal) => Action::Signal(*signal),
    }
}

fn run_on_root<'checked>(
    interp: &mut Interp<'checked>,
    frame: &mut Frame,
    start: impl FnOnce(&mut Machine<'_, 'checked>) -> Action,
) -> Flow<Value> {
    let placeholder = Frame::for_constant(frame.module);
    let root = std::mem::replace(frame, placeholder);
    let mut machine = Machine::new(interp, root);
    let action = start(&mut machine);
    let (result, root) = machine.run_action(action);
    *frame = root;
    result
}

fn int_literal(value: wizir::numeric::Exact, ty: Option<&crate::check::types::Ty>) -> Value {
    let kind = ty
        .and_then(crate::check::types::Ty::int_kind)
        .unwrap_or(wizir::numeric::IntKind::I64);
    Value::integer(
        wizir::numeric::FixedInt::from_exact(kind, value)
            .expect("the checker admits only literals that fit"),
    )
}

fn float_literal(value: ast::FloatLit, ty: Option<&crate::check::types::Ty>) -> Value {
    use crate::check::types::Ty;
    use wizir::numeric::{FloatKind, RawFloat};

    match ty {
        Some(Ty::Raw(FloatKind::F32)) => Value::Raw(RawFloat::from_f32(
            value
                .single
                .expect("the checker admits only binary32 literals that fit"),
        )),
        Some(Ty::Raw(FloatKind::F64)) => Value::Raw(RawFloat::from_f64(value.double)),
        _ => Value::Float(
            wizexec::interp::value::checked_float(value.double)
                .expect("lowering admits only finite Float literals"),
        ),
    }
}
