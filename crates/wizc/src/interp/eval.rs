use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};

use crate::ast::{self, BinOp, ExprId, PatId, StrPart, UnOp};
use crate::check::linear::Drop;
use crate::check::types::{
    BuiltinId, ConformanceId, ConstId, EnumId, FnId, ModuleId, StructId, Ty, TypeNames,
};
use crate::check::world::Evidence;
use crate::check::{
    ArgSource, CallRes, CallTarget, CaptureSource, Checked, IndexKind, InoutMode, ModuleTables,
    NameRes, PatRes,
};
use crate::execution::{
    CallDepth, CallOwnership, CallableIdentity, ExecutionProfile, FailureCause, FailureSite,
    TaskKey,
};
use crate::interp::value::{
    Capture, ClosureValue, Heap, MapKey, Value, ValueProjection, WzBytes, WzList, WzMap,
    argument_plan, checked_float, cleanup_plan, cleanup_values, compare_values, float_binary,
    format_value, iter_advance, iter_element, iter_len, numeric_binary, numeric_unary,
    range_slice_bounds, render_display, slice_list, take_iter_element, take_list_slice,
    values_equal,
};
use crate::interp::{CallAdmission, ModuleUnit, Panic, StackEntry};
use crate::numeric::NumOp;
use crate::span::Span;

mod machine;

#[cfg(test)]
mod tests;

#[derive(Debug)]
pub enum Signal {
    Return(Value),
    Break,
    Continue,
    Panic(Panic),
}

pub type Flow<T> = Result<T, Box<Signal>>;

pub struct Interp<'a> {
    checked: &'a Checked,
    units: &'a [ModuleUnit<'a>],
    consts: Vec<Option<Value>>,
    const_failures: Vec<Option<ConstFailure>>,
    driving_const: bool,
    stack: Vec<StackEntry>,
    depth: CallDepth,
    driver: &'a mut dyn crate::runtime::RuntimeDriver,
    _separation_pause: crate::interp::heap::SeparationPause,
}

#[derive(Clone)]
struct ConstFailure {
    message: String,
    module: ModuleId,
    span: Span,
}

struct Frame {
    module: ModuleId,
    bounds_key: Option<ExprId>,
    closing: bool,
    slots: Vec<Slot>,
    temps: Vec<u32>,
    cells: HashSet<u32>,
    captures: Vec<Capture>,
    /// A function's first dictionary slot, after its parameters. A closure
    /// has none: it carries its function's dictionaries as its first captures.
    dictionaries: Option<u32>,
    /// Explicit frame unwind owners before body entry or call transfer.
    entry_drops: Option<Vec<machine::OwnedDrop>>,
    /// The function whose Copy plan this frame runs.
    copy_variant: Option<FnId>,
}

enum Slot {
    Uninit,
    Direct(Value),
    Cell(Heap<RefCell<Value>>),
}

#[derive(Clone)]
enum Proj {
    Field(u32),
    ListIdx(i64),
    Key(MapKey),
    Slice(Value),
}

enum PlaceValue<'a> {
    Value(&'a Value),
    Window(&'a WzList, usize, usize),
    Bytes(&'a WzBytes, usize, usize),
    Byte(u8),
}

impl PlaceValue<'_> {
    fn owned(self) -> Value {
        match self {
            Self::Value(value) => value.clone(),
            Self::Window(items, start, end) => Value::List(items.slice(start, end)),
            Self::Bytes(bytes, start, end) => Value::Bytes(bytes.slice(start, end)),
            Self::Byte(byte) => Value::byte(byte),
        }
    }
}

#[derive(Clone)]
struct Place {
    root: NameRes,
    projs: Vec<Proj>,
    span: Span,
}

impl<'a> Interp<'a> {
    pub(crate) fn with_profile(
        checked: &'a Checked,
        units: &'a [ModuleUnit<'a>],
        driver: &'a mut dyn crate::runtime::RuntimeDriver,
        profile: ExecutionProfile,
    ) -> Result<Self, crate::interp::ExecutionError> {
        driver.begin_execution(profile)?;
        Ok(Interp {
            checked,
            units,
            consts: vec![None; checked.world.consts.len()],
            const_failures: vec![None; checked.world.consts.len()],
            driving_const: false,
            stack: Vec::new(),
            depth: CallDepth::new(profile),
            driver,
            _separation_pause: crate::interp::heap::SeparationPause::new(),
        })
    }

    pub(crate) fn world(&self) -> &'a crate::check::world::World {
        &self.checked.world
    }

    fn ast(&self, module: ModuleId) -> &'a ast::Module {
        self.units[module.0 as usize - crate::check::world::STD_MODULES].ast
    }

    /// The domain the checker gave a numeric literal.
    pub(crate) fn literal_type(&self, module: ModuleId, expr: ExprId) -> Option<&'a Ty> {
        self.tables(module).expr_tys.get(&expr)
    }

    fn tables(&self, module: ModuleId) -> &'a ModuleTables {
        self.checked.tables(module)
    }

    /// The ownership plan a frame runs.
    fn ownership(&self, frame: &Frame) -> crate::check::Ownership<'a> {
        self.checked.ownership(frame.module, frame.copy_variant)
    }

    /// Runs one shared builtin implementation.
    fn run_builtin(
        &mut self,
        kind: crate::check::world::Builtin,
        args: Vec<Value>,
        retain: &[bool],
        module: ModuleId,
        span: Span,
    ) -> crate::interp::builtins::Outcome {
        let host: &mut dyn crate::interp::builtins::Host = self;
        host.builtin(kind, args, retain, module, span)
    }

    pub(crate) fn panic_at(
        &self,
        module: ModuleId,
        span: Span,
        message: impl Into<String>,
    ) -> Box<Signal> {
        Box::new(Signal::Panic(Panic {
            message: message.into(),
            cause: FailureCause::Panic,
            module,
            span,
            stack: self.stack.clone(),
            suppressed: Vec::new(),
            unwind_module: module,
            unwind_span: span,
        }))
    }

    // ---- entry points ----

    pub fn call_named_fn(&mut self, id: FnId) -> Flow<Value> {
        self.call_named_fn_with(id, Vec::new())
    }

    pub(crate) fn call_named_fn_with(&mut self, id: FnId, args: Vec<Value>) -> Flow<Value> {
        let info = self.world().fn_info(id);
        assert!(
            info.witnesses.is_empty(),
            "the host enters no function with an interface bound: no call chooses its conformances"
        );
        let (module, body) = (info.module, info.body);
        let callee = CallableIdentity {
            module,
            span: info.span,
            name: info.name.clone(),
        };
        let patterns = info
            .params
            .iter()
            .map(|param| param.pattern)
            .collect::<Vec<_>>();
        let mut frame = self.new_frame(module, body);
        frame.dictionaries = Some(patterns.len() as u32);
        for (index, value) in args.into_iter().enumerate() {
            self.write_slot(&mut frame, index as u32, value);
        }
        self.eval_entry(&mut frame, body, callee, &patterns)
    }

    pub fn call_test(&mut self, index: usize) -> Flow<()> {
        let test = &self.world().tests[index];
        let (module, body, span) = (test.module, test.body, test.span);
        let mut frame = self.new_frame(module, body);
        let callee = CallableIdentity {
            name: format!("test \"{}\"", test.name),
            module,
            span,
        };
        self.eval_entry(&mut frame, body, callee, &[]).map(|_| ())
    }

    fn eval_entry(
        &mut self,
        frame: &mut Frame,
        body: ExprId,
        callee: CallableIdentity,
        patterns: &[PatId],
    ) -> Flow<Value> {
        self.stack.push(StackEntry {
            name: callee.name.clone(),
            module: callee.module,
            span: callee.span,
        });
        let (ownership, result) = match self.depth.enter(CallAdmission::Guest) {
            Ok(ownership) => {
                let mut bound = Vec::new();
                let mut discards = false;
                for (index, pattern) in patterns.iter().copied().enumerate() {
                    let value = self.read_slot(frame, index as u32);
                    let span = self.ast(frame.module).pat(pattern).span;
                    let leaves = self.pattern_leaves(frame, pattern, &value);
                    discards |= !leaves.is_empty() || self.ownership(frame).drops(span).is_some();
                    bound.push((leaves, span));
                    self.bind_irrefutable(frame, pattern, value);
                }
                let result = if discards {
                    machine::evaluate_after(self, frame, bound, body)
                } else {
                    self.eval_expr(frame, body)
                };
                (ownership, result)
            }
            Err(refusal) => {
                frame.entry_drops = Some(machine::OwnedDrop::parameters(patterns.len() as u32));
                frame.closing = false;
                let body_span = self.ast(frame.module).expr(body).span;
                let panic = Panic::resource_limit(
                    refusal.at(TaskKey::ROOT, FailureSite::HostEntry, callee),
                    frame.module,
                    body_span,
                    self.stack.clone(),
                );
                (CallOwnership::Refused, machine::refuse(self, frame, panic))
            }
        };
        ownership.retire(&mut self.depth);
        self.stack.pop().expect("entry stack frame");
        match result {
            Err(signal) => match *signal {
                Signal::Return(value) => Ok(value),
                other => Err(Box::new(other)),
            },
            value => value,
        }
    }

    // ---- frames ----

    /// A frame for a body the checker walked, sized by what it found there.
    fn new_frame(&self, module: ModuleId, body: ExprId) -> Frame {
        // Every body the checker walks is recorded, so a missing one is not a
        // body. This used to fall back to a frame of no slots, which is the
        // right frame for a compile-time expression (see [Self::const_frame])
        // and quietly the wrong one for anything else: a default argument that
        // read a parameter got an index out of bounds several steps later
        // instead of a diagnostic.
        let info = self
            .tables(module)
            .bodies
            .get(&body)
            .expect("the checker records every body it walks");
        let closing = info
            .slot_tys
            .first()
            .and_then(|ty| self.world().resource_of(ty))
            .and_then(|owner| self.world().struct_info(owner).close)
            .is_some_and(|close| {
                let close = self.world().fn_info(close);
                close.module == module && close.body == body
            });
        Frame {
            module,
            bounds_key: Some(body),
            closing,
            slots: (0..info.slots as usize).map(|_| Slot::Uninit).collect(),
            temps: Vec::new(),
            cells: info.cells.clone(),
            captures: Vec::new(),
            dictionaries: None,
            entry_drops: None,
            copy_variant: None,
        }
    }

    /// A frame for a compile-time expression, which has no locals.
    ///
    /// A constant's value and a default argument are evaluated where the
    /// *caller* stands, outside any body: nothing in one can bind a name, and
    /// [const_mode](crate::check::infer) refuses anything that would read one.
    /// So the empty frame is the answer here rather than a fallback.
    fn const_frame(&self, module: ModuleId) -> Frame {
        Frame {
            module,
            bounds_key: None,
            closing: false,
            slots: Vec::new(),
            temps: Vec::new(),
            cells: HashSet::new(),
            captures: Vec::new(),
            dictionaries: None,
            entry_drops: None,
            copy_variant: None,
        }
    }

    fn write_slot(&self, frame: &mut Frame, slot: u32, value: Value) {
        let entry = &mut frame.slots[slot as usize];
        match entry {
            Slot::Cell(cell) => *cell.borrow_mut() = value,
            _ if frame.cells.contains(&slot) => {
                *entry = Slot::Cell(Heap::new(RefCell::new(value)));
            }
            _ => *entry = Slot::Direct(value),
        }
    }

    fn read_slot(&self, frame: &Frame, slot: u32) -> Value {
        match &frame.slots[slot as usize] {
            Slot::Direct(value) => value.clone(),
            Slot::Cell(cell) => cell.borrow().clone(),
            Slot::Uninit => unreachable!("checker guarantees definite assignment"),
        }
    }

    fn take_slot(&self, frame: &mut Frame, slot: u32) -> Value {
        frame.temps.retain(|temp| *temp != slot);
        match &frame.slots[slot as usize] {
            Slot::Cell(cell) => std::mem::replace(&mut *cell.borrow_mut(), Value::unit()),
            Slot::Direct(_) => {
                let Slot::Direct(value) =
                    std::mem::replace(&mut frame.slots[slot as usize], Slot::Uninit)
                else {
                    unreachable!("just matched")
                };
                value
            }
            Slot::Uninit => unreachable!("checker cleanup plans name initialized owners"),
        }
    }

    // ---- constants ----

    fn const_value(&mut self, id: ConstId) -> Flow<Value> {
        if let Some(value) = &self.consts[id.0 as usize] {
            return Ok(value.clone());
        }
        if let Some(failure) = &self.const_failures[id.0 as usize] {
            return Err(Box::new(Signal::Panic(Panic {
                message: failure.message.clone(),
                cause: FailureCause::Panic,
                module: failure.module,
                span: failure.span,
                stack: if self.driving_const {
                    Vec::new()
                } else {
                    self.stack.clone()
                },
                suppressed: Vec::new(),
                unwind_module: failure.module,
                unwind_span: failure.span,
            })));
        }
        if self.driving_const {
            unreachable!("the constant plan evaluates every dependency first");
        }

        self.driving_const = true;
        let result = self.eval_const_plan(id);
        self.driving_const = false;
        result
    }

    fn eval_const_plan(&mut self, id: ConstId) -> Flow<Value> {
        let plan = self.checked.const_plan(id, |current| {
            self.consts[current.0 as usize].is_some()
                || self.const_failures[current.0 as usize].is_some()
        });
        for current in plan {
            let info = self.world().const_info(current);
            let (module, expr) = (info.module, info.value);
            let mut frame = self.const_frame(module);
            match self.eval_expr(&mut frame, expr) {
                Ok(value) => {
                    self.consts[current.0 as usize] = Some(value);
                }
                Err(signal) => match *signal {
                    Signal::Panic(panic) if panic.cause == FailureCause::Panic => {
                        // Cache the deterministic core; only a surfaced demand
                        // attaches its current stack.
                        let failure = ConstFailure {
                            message: panic.message,
                            module: panic.module,
                            span: panic.span,
                        };
                        if current == id {
                            let surfaced = Panic {
                                message: failure.message.clone(),
                                cause: FailureCause::Panic,
                                module: failure.module,
                                span: failure.span,
                                stack: self.stack.clone(),
                                suppressed: Vec::new(),
                                unwind_module: failure.module,
                                unwind_span: failure.span,
                            };
                            self.const_failures[current.0 as usize] = Some(failure);
                            return Err(Box::new(Signal::Panic(surfaced)));
                        }
                        self.const_failures[current.0 as usize] = Some(failure);
                    }
                    other => return Err(Box::new(other)),
                },
            }
        }
        Ok(self.consts[id.0 as usize]
            .as_ref()
            .expect("the constant plan ends with its target")
            .clone())
    }

    // ---- expressions ----

    fn eval_expr(&mut self, frame: &mut Frame, expr: ExprId) -> Flow<Value> {
        machine::evaluate(self, frame, expr)
    }

    fn eval_resolved_name(&mut self, frame: &mut Frame, expr: ExprId) -> Flow<Value> {
        let module = frame.module;
        let res = self.tables(module).name_res[&expr];
        match res {
            NameRes::Local(slot)
                if matches!(frame.slots.get(slot as usize), Some(Slot::Direct(_)))
                    && frame.bounds_key.is_some_and(|body| {
                        self.checked.replacement_read(module, body, expr, slot)
                    }) =>
            {
                self.place_take(
                    frame,
                    &Place {
                        root: res,
                        projs: Vec::new(),
                        span: self.ast(module).expr(expr).span,
                    },
                )
            }
            NameRes::Local(slot) => Ok(self.read_slot(frame, slot)),
            NameRes::Capture(idx) => Ok(frame.captures[idx as usize].read()),
            NameRes::Const(id) => self.const_value(id),
            NameRes::Fn(id) => {
                let info = self.world().fn_info(id);
                Ok(Value::Fn(crate::interp::value::FnValue {
                    module: info.module,
                    site: info.site,
                }))
            }
            NameRes::Builtin(id) => Ok(Value::Builtin(id)),
            NameRes::StructCtor(id) => Ok(Value::StructCtor(id)),
            NameRes::Variant(enm, idx) => {
                let payload_len = self.world().enum_info(enm).variants[idx as usize].1.len();
                if payload_len == 0 {
                    Ok(Value::Enum {
                        id: enm,
                        variant: idx,
                        payload: Heap::new(Vec::new()),
                    })
                } else {
                    Ok(Value::VariantCtor(enm, idx))
                }
            }
        }
    }

    // ---- calls ----

    /// Calls a function value: closure, named function, constructor, builtin.
    fn make_closure(&mut self, frame: &Frame, expr: ExprId) -> Value {
        let module = frame.module;
        let info = &self.tables(module).closures[&expr];
        let captures = info
            .captures
            .iter()
            .enumerate()
            .map(|(i, source)| {
                let needs_cell = !info.escaping || info.capture_cells.contains(&(i as u32));
                match source {
                    CaptureSource::Local(slot) => {
                        if !info.escaping {
                            match &frame.slots[*slot as usize] {
                                Slot::Cell(cell) => Capture::Cell(cell.clone()),
                                _ => unreachable!("shared capture slots live in cells"),
                            }
                        } else {
                            let value = self.read_slot(frame, *slot);
                            if needs_cell {
                                Capture::Cell(Heap::new(RefCell::new(value)))
                            } else {
                                Capture::Snapshot(value)
                            }
                        }
                    }
                    CaptureSource::Capture(idx) => {
                        let parent = &frame.captures[*idx as usize];
                        if !info.escaping {
                            match parent {
                                Capture::Cell(cell) => Capture::Cell(cell.clone()),
                                Capture::Snapshot(_) => {
                                    unreachable!("shared capture sources live in cells")
                                }
                            }
                        } else {
                            let value = parent.read();
                            if needs_cell {
                                Capture::Cell(Heap::new(RefCell::new(value)))
                            } else {
                                Capture::Snapshot(value)
                            }
                        }
                    }
                }
            })
            .collect();
        Value::Closure(Heap::new(ClosureValue {
            module,
            site: self.ast(module).closure_id(expr),
            captures,
            copy: frame.copy_variant.is_some(),
        }))
    }

    // ---- option plumbing ----

    fn none_value(&self) -> Value {
        Value::Enum {
            id: self.world().option,
            variant: 1,
            payload: Heap::new(Vec::new()),
        }
    }

    pub(crate) fn some_value(&self, inner: Value) -> Value {
        Value::Enum {
            id: self.world().option,
            variant: 0,
            payload: Heap::new(vec![inner]),
        }
    }

    /// Unwraps an Option value: Some(inner) → Some, None → None.
    fn expect_option(&self, value: Value) -> Option<Value> {
        match value {
            Value::Enum {
                id,
                variant,
                payload,
            } if id == self.world().option => {
                if variant == 0 {
                    Some(payload[0].clone())
                } else {
                    None
                }
            }
            _ => unreachable!("?. base type survived checking"),
        }
    }

    fn rewrap_optional(&self, module: ModuleId, expr: ExprId, value: Value) -> Value {
        let flattens = self
            .tables(module)
            .opt_flatten
            .get(&expr)
            .copied()
            .unwrap_or(false);
        if flattens {
            value
        } else {
            self.some_value(value)
        }
    }

    // ---- operators ----

    pub(crate) fn apply_binop(
        &self,
        op: BinOp,
        l: Value,
        r: Value,
        module: ModuleId,
        span: Span,
    ) -> Flow<Value> {
        use BinOp::*;
        Ok(match (op, &l, &r) {
            (Eq, ..) => Value::Bool(values_equal(&l, &r)),
            (Ne, ..) => Value::Bool(!values_equal(&l, &r)),
            (BitAnd | BitOr | BitXor | Shl | Shr, ..)
            | (Add | Sub | Mul | Div | Rem, Value::Fixed(_) | Value::Raw(_), _) => {
                let op = op.numeric().expect("an arithmetic or bit operator");
                numeric_binary(op, &l, &r)
                    .map_err(|message| self.panic_at(module, span, message))?
            }
            (op, Value::Int(a), Value::Int(b)) => {
                let (a, b) = (*a, *b);
                match op {
                    Add => Value::Int(
                        a.checked_add(b)
                            .ok_or_else(|| self.panic_at(module, span, "Int overflow in `+`"))?,
                    ),
                    Sub => Value::Int(
                        a.checked_sub(b)
                            .ok_or_else(|| self.panic_at(module, span, "Int overflow in `-`"))?,
                    ),
                    Mul => Value::Int(
                        a.checked_mul(b)
                            .ok_or_else(|| self.panic_at(module, span, "Int overflow in `*`"))?,
                    ),
                    Div => {
                        if b == 0 {
                            return Err(self.panic_at(module, span, "division by zero"));
                        }
                        Value::Int(
                            a.checked_div(b).ok_or_else(|| {
                                self.panic_at(module, span, "Int overflow in `/`")
                            })?,
                        )
                    }
                    Rem => {
                        if b == 0 {
                            return Err(self.panic_at(module, span, "modulo by zero"));
                        }
                        // `MIN % -1` is 0, and 0 is an `Int`. `checked_rem`
                        // refuses it because the instruction it shares with
                        // division traps on the quotient, which is not this
                        // expression's answer, and
                        // [ADR-0013](../../../../docs/decisions/0013-numeric-semantics.md)
                        // traps on overflow, not on arithmetic that fits.
                        Value::Int(a.wrapping_rem(b))
                    }
                    Lt => Value::Bool(a < b),
                    Le => Value::Bool(a <= b),
                    Gt => Value::Bool(a > b),
                    Ge => Value::Bool(a >= b),
                    _ => unreachable!("Int operator survived checking"),
                }
            }
            // Arithmetic only. Comparison falls through to the derived numeric order.
            (Add | Sub | Mul | Div | Rem, Value::Float(a), Value::Float(b)) => {
                let value = float_binary(op, *a, *b)
                    .map_err(|message| self.panic_at(module, span, message))?;
                Value::Float(value)
            }
            // Every other ordered type uses the one derived order.
            (Lt | Le | Gt | Ge, a, b) => {
                let ordering = compare_values(self.world().desc, a, b);
                Value::Bool(match op {
                    Lt => ordering.is_lt(),
                    Le => ordering.is_le(),
                    Gt => ordering.is_gt(),
                    _ => ordering.is_ge(),
                })
            }
            _ => unreachable!("operand types survived checking"),
        })
    }

    // ---- indexing ----

    fn slice_bounds(
        &self,
        range: &Value,
        len: usize,
        module: ModuleId,
        span: Span,
    ) -> Flow<(usize, usize)> {
        range_slice_bounds(range, self.world().range, len)
            .map_err(|message| self.panic_at(module, span, message))
    }

    // ---- patterns ----

    fn initialize_wildcards(&mut self, frame: &mut Frame, pat: PatId) {
        let module = frame.module;
        match self.ast(module).pat(pat).kind.clone() {
            ast::PatKind::Wildcard(_) => {
                if let Some(PatRes::Binding(slot)) = self.tables(module).pat_res.get(&pat) {
                    self.write_slot(frame, *slot, Value::unit());
                }
            }
            ast::PatKind::Tuple(parts) | ast::PatKind::Or(parts) => {
                for part in parts {
                    self.initialize_wildcards(frame, part);
                }
            }
            ast::PatKind::Path {
                args: Some(args), ..
            } => {
                for arg in args.args {
                    self.initialize_wildcards(frame, arg.pat);
                }
            }
            _ => {}
        }
    }

    fn match_pattern(&mut self, frame: &mut Frame, pat: PatId, value: &Value) -> bool {
        let module = frame.module;
        match self.ast(module).pat(pat).kind.clone() {
            ast::PatKind::Missing(_) => unreachable!("missing pattern survived checking"),
            ast::PatKind::Wildcard(_) => {
                if let Some(PatRes::Binding(slot)) = self.tables(module).pat_res.get(&pat) {
                    self.write_slot(frame, *slot, value.clone());
                }
                true
            }
            ast::PatKind::LitInt(n) => value.as_integer().is_some_and(|v| v.exact() == n),
            ast::PatKind::LitBool(b) => matches!(value, Value::Bool(v) if *v == b),
            ast::PatKind::LitStr(s) => matches!(value, Value::Str(v) if v.as_ref() == s),
            ast::PatKind::Range { lo, hi, inclusive } => match value.as_integer() {
                Some(v) => {
                    let v = v.exact();
                    v >= lo && if inclusive { v <= hi } else { v < hi }
                }
                None => false,
            },
            ast::PatKind::Tuple(elems) => match value {
                Value::Tuple(values) => elems
                    .iter()
                    .zip(values.iter())
                    .all(|(p, v)| self.match_pattern(frame, *p, v)),
                _ => false,
            },
            ast::PatKind::Or(alts) => alts.iter().any(|p| self.match_pattern(frame, *p, value)),
            ast::PatKind::Path { .. } => match self.tables(module).pat_res.get(&pat).cloned() {
                Some(PatRes::Binding(slot)) => {
                    self.write_slot(frame, slot, value.clone());
                    true
                }
                Some(PatRes::Variant {
                    enm,
                    variant,
                    fields,
                }) => match value {
                    Value::Enum {
                        id,
                        variant: v,
                        payload,
                    } if *id == enm && *v == variant => fields
                        .iter()
                        .all(|(idx, p)| self.match_pattern(frame, *p, &payload[*idx as usize])),
                    _ => false,
                },
                Some(PatRes::Struct { fields, .. }) => match value {
                    Value::Struct { fields: values, .. } => fields
                        .iter()
                        .all(|(idx, p)| self.match_pattern(frame, *p, &values[*idx as usize])),
                    _ => false,
                },
                None => true,
            },
        }
    }

    // ---- blocks and statements ----

    /// The resources inside fields a terminal `..` omits: binding transfers
    /// every other part, so these are abandoned when the pattern binds.
    fn pattern_leaves(
        &mut self,
        frame: &mut Frame,
        pat: PatId,
        value: &Value,
    ) -> VecDeque<(FnId, Value)> {
        let module = frame.module;
        let mut leaves = VecDeque::new();
        let mut pending = vec![(pat, value.clone())];
        while let Some((pat, value)) = pending.pop() {
            if !self.ownership(frame).linear_pat(pat) {
                continue;
            }
            match self.ast(module).pat(pat).kind.clone() {
                ast::PatKind::Tuple(elems) => {
                    if let Value::Tuple(values) = &value {
                        for (sub, part) in elems.iter().zip(values.iter()) {
                            pending.push((*sub, part.clone()));
                        }
                    }
                }
                ast::PatKind::Or(alternatives) => {
                    for alternative in alternatives {
                        if self.match_pattern(frame, alternative, &value) {
                            pending.push((alternative, value.clone()));
                            break;
                        }
                    }
                }
                ast::PatKind::Path { .. } => {
                    let (covered, parts) = match (self.tables(module).pat_res.get(&pat), &value) {
                        (
                            Some(PatRes::Struct { fields, .. }),
                            Value::Struct { fields: parts, .. },
                        )
                        | (
                            Some(PatRes::Variant { fields, .. }),
                            Value::Enum { payload: parts, .. },
                        ) => (fields.clone(), parts.clone()),
                        _ => continue,
                    };
                    for index in (0..parts.len()).rev() {
                        if !covered.iter().any(|(field, _)| *field as usize == index) {
                            leaves.extend(cleanup_plan(parts[index].clone(), self.world(), &[]));
                        }
                    }
                    for (field, sub) in covered {
                        pending.push((sub, parts[field as usize].clone()));
                    }
                }
                _ => {}
            }
        }
        leaves
    }

    fn bind_irrefutable(&mut self, frame: &mut Frame, pat: PatId, value: Value) {
        let module = frame.module;
        match self.ast(module).pat(pat).kind.clone() {
            ast::PatKind::Wildcard(_) => {
                if let Some(PatRes::Binding(slot)) = self.tables(module).pat_res.get(&pat) {
                    self.write_slot(frame, *slot, value);
                }
            }
            ast::PatKind::Missing(_) => unreachable!("missing pattern survived checking"),
            ast::PatKind::Tuple(elems) => {
                let Value::Tuple(values) = value else {
                    unreachable!("tuple binding type survived checking")
                };
                for (p, v) in elems.iter().zip(values.iter()) {
                    self.bind_irrefutable(frame, *p, v.clone());
                }
            }
            ast::PatKind::Path { .. } => match self.tables(module).pat_res.get(&pat).cloned() {
                Some(PatRes::Binding(slot)) => self.write_slot(frame, slot, value),
                Some(PatRes::Struct { fields, .. }) => {
                    let Value::Struct { fields: values, .. } = value else {
                        unreachable!("struct binding type survived checking")
                    };
                    for (index, sub) in fields {
                        self.bind_irrefutable(frame, sub, values[index as usize].clone());
                    }
                }
                _ => {}
            },
            _ => {
                if let Some(PatRes::Binding(slot)) = self.tables(module).pat_res.get(&pat) {
                    self.write_slot(frame, *slot, value);
                }
            }
        }
    }

    fn can_move_copy_inout(&self, frame: &Frame, expr: ExprId, place: &Place) -> bool {
        let NameRes::Local(slot) = place.root else {
            return false;
        };
        if (frame.closing && slot == 0)
            || !matches!(frame.slots[slot as usize], Slot::Direct(_))
            || place
                .projs
                .iter()
                .any(|proj| matches!(proj, Proj::Slice(_)))
        {
            return false;
        }
        !self
            .ownership(frame)
            .pre_call_drops(expr)
            .expect("checked call has pre-transfer ownership facts")
            .iter()
            .any(|drop| drop.slot == slot)
    }

    fn place_read(&self, frame: &Frame, place: &Place) -> Flow<Value> {
        self.with_place(frame, place, |value| value.owned())
    }

    fn with_place<T>(
        &self,
        frame: &Frame,
        place: &Place,
        use_value: impl FnOnce(PlaceValue<'_>) -> T,
    ) -> Flow<T> {
        let project = |root| {
            self.project_place(root, &place.projs, frame.module, place.span)
                .map(use_value)
        };
        match place.root {
            NameRes::Local(slot) => match &frame.slots[slot as usize] {
                Slot::Direct(value) => project(value),
                Slot::Cell(cell) => project(&cell.borrow()),
                Slot::Uninit => unreachable!("checker guarantees definite assignment"),
            },
            NameRes::Capture(index) => match &frame.captures[index as usize] {
                Capture::Snapshot(value) => project(value),
                Capture::Cell(cell) => project(&cell.borrow()),
            },
            _ => unreachable!("place root survived checking"),
        }
    }

    fn project_place<'v>(
        &self,
        root: &'v Value,
        projs: &[Proj],
        module: ModuleId,
        span: Span,
    ) -> Flow<PlaceValue<'v>> {
        let mut value = PlaceValue::Value(root);
        for proj in projs {
            value = match (proj, value) {
                (Proj::Field(index), PlaceValue::Value(Value::Struct { fields, .. })) => {
                    PlaceValue::Value(&fields[*index as usize])
                }
                (Proj::Key(key), PlaceValue::Value(Value::Map(map))) => PlaceValue::Value(
                    map.get(key)
                        .ok_or_else(|| self.panic_at(module, span, "no value for this key"))?,
                ),
                (Proj::ListIdx(index), PlaceValue::Value(Value::List(items))) => {
                    self.project_list(items, 0, items.len(), *index, module, span)?
                }
                (Proj::ListIdx(index), PlaceValue::Window(items, start, end)) => {
                    self.project_list(items, start, end, *index, module, span)?
                }
                (Proj::Slice(range), PlaceValue::Value(Value::List(items))) => {
                    let (start, end) = self.slice_bounds(range, items.len(), module, span)?;
                    PlaceValue::Window(items, start, end)
                }
                (Proj::Slice(range), PlaceValue::Window(items, start, end)) => {
                    let (a, b) = self.slice_bounds(range, end - start, module, span)?;
                    PlaceValue::Window(items, start + a, start + b)
                }
                (Proj::ListIdx(index), PlaceValue::Value(Value::Bytes(bytes))) => {
                    self.project_byte(bytes, 0, bytes.len(), *index, module, span)?
                }
                (Proj::ListIdx(index), PlaceValue::Bytes(bytes, start, end)) => {
                    self.project_byte(bytes, start, end, *index, module, span)?
                }
                (Proj::Slice(range), PlaceValue::Value(Value::Bytes(bytes))) => {
                    let (start, end) = self.slice_bounds(range, bytes.len(), module, span)?;
                    PlaceValue::Bytes(bytes, start, end)
                }
                (Proj::Slice(range), PlaceValue::Bytes(bytes, start, end)) => {
                    let (a, b) = self.slice_bounds(range, end - start, module, span)?;
                    PlaceValue::Bytes(bytes, start + a, start + b)
                }
                _ => unreachable!("place projection survived checking"),
            };
        }
        Ok(value)
    }

    fn project_list<'v>(
        &self,
        items: &'v WzList,
        start: usize,
        end: usize,
        index: i64,
        module: ModuleId,
        span: Span,
    ) -> Flow<PlaceValue<'v>> {
        let len = end - start;
        match usize::try_from(index).ok().filter(|&index| index < len) {
            Some(index) => Ok(PlaceValue::Value(&items[start + index])),
            None => Err(self.panic_at(
                module,
                span,
                format!("index {index} is out of bounds (length {len})"),
            )),
        }
    }

    fn project_byte<'v>(
        &self,
        bytes: &WzBytes,
        start: usize,
        end: usize,
        index: i64,
        module: ModuleId,
        span: Span,
    ) -> Flow<PlaceValue<'v>> {
        let len = end - start;
        match usize::try_from(index).ok().filter(|&index| index < len) {
            Some(index) => Ok(PlaceValue::Byte(bytes.as_slice()[start + index])),
            None => Err(self.panic_at(
                module,
                span,
                format!("index {index} is out of bounds (length {len})"),
            )),
        }
    }

    /// Writes through a place, in the place.
    ///
    /// Reading the root out first would make the slot a second owner, and
    /// every COW uniqueness check under it would then copy a collection the program
    /// asked to update in place: `xs.push(x)` in a loop cost the length of
    /// `xs` each time. So the root is *taken* (a cell is borrowed where it
    /// lives, a direct slot is emptied for the duration) and the uniqueness
    /// [ADR-0010](../../../../docs/decisions/0010-memory-optimized-rc.md) counts
    /// on survives the write.
    fn place_write(
        &mut self,
        frame: &mut Frame,
        place: &Place,
        new: Value,
    ) -> Result<(), (Box<Signal>, Value)> {
        let module = frame.module;
        let mut new = Some(new);
        match self.at_root(frame, place.root, |me, root| {
            me.swap_projected(root, &place.projs, &mut new, module, place.span)
        }) {
            Ok(_) => Ok(()),
            Err(signal) => Err((signal, new.expect("a failed place write retains its value"))),
        }
    }

    /// Transfers a checked Move place, leaving a hole until successful writeback.
    fn place_take(&mut self, frame: &mut Frame, place: &Place) -> Flow<Value> {
        let module = frame.module;
        let mut new = None;
        let taken = self.at_root(frame, place.root, |me, root| {
            me.swap_projected(root, &place.projs, &mut new, module, place.span)
        })?;
        Ok(taken.expect("a take moves a value out or panics"))
    }

    fn remove_vacancy(&mut self, frame: &mut Frame, place: &Place, index: usize) -> Flow<()> {
        let module = frame.module;
        self.at_root(frame, place.root, |me, root| {
            let mut resolved = Vec::with_capacity(place.projs.len() + 1);
            for projection in &place.projs {
                resolved.push(match projection {
                    Proj::Field(field) => ValueProjection::Field(*field as usize),
                    Proj::ListIdx(index) => ValueProjection::Index(
                        usize::try_from(*index)
                            .map_err(|_| me.panic_at(module, place.span, "invalid list vacancy"))?,
                    ),
                    Proj::Key(key) => ValueProjection::Key(key.clone()),
                    Proj::Slice(range) => {
                        let len = root.selected_list_len(&resolved).ok_or_else(|| {
                            me.panic_at(module, place.span, "invalid list vacancy")
                        })?;
                        let (start, end) = me.slice_bounds(range, len, module, place.span)?;
                        ValueProjection::Slice(start, end)
                    }
                });
            }
            resolved.push(ValueProjection::Index(index));
            if root.remove_selected_vacancy(&resolved) {
                Ok(())
            } else {
                Err(me.panic_at(module, place.span, "invalid list vacancy"))
            }
        })
    }

    /// Runs `act` on the value a place is rooted in, where it lives.
    ///
    /// Reading the root out first would make the slot a second owner, and
    /// every COW uniqueness check under it would then copy the collection the
    /// program asked to update in place: `xs.push(x)` in a loop cost the
    /// length of `xs` each time. So a cell is borrowed where it sits and a
    /// direct slot is emptied for the duration, and the uniqueness
    /// [ADR-0010](../../../../docs/decisions/0010-memory-optimized-rc.md) counts
    /// on survives.
    fn at_root<T>(
        &mut self,
        frame: &mut Frame,
        root: NameRes,
        act: impl FnOnce(&Self, &mut Value) -> Flow<T>,
    ) -> Flow<T> {
        match root {
            NameRes::Local(slot) => match &frame.slots[slot as usize] {
                Slot::Cell(cell) => {
                    let cell = cell.clone();
                    let mut held = cell.borrow_mut();
                    act(self, &mut held)
                }
                Slot::Uninit => unreachable!("checker guarantees definite assignment"),
                Slot::Direct(_) => {
                    let held = std::mem::replace(&mut frame.slots[slot as usize], Slot::Uninit);
                    let Slot::Direct(mut value) = held else {
                        unreachable!("just matched")
                    };
                    let done = act(self, &mut value);
                    // Back even if it failed: a slot the program can still
                    // name has to hold what it held.
                    self.write_slot(frame, slot, value);
                    done
                }
            },
            NameRes::Capture(idx) => match &frame.captures[idx as usize] {
                Capture::Cell(cell) => {
                    let cell = cell.clone();
                    let mut held = cell.borrow_mut();
                    act(self, &mut held)
                }
                Capture::Snapshot(_) => unreachable!("checker rejects snapshot mutation"),
            },
            _ => unreachable!("place root survived checking"),
        }
    }

    /// Swaps a value into a place and hands back what was there.
    ///
    /// `new` is `None` for a take. Writing and moving out walk a place the
    /// same way and differ only at the leaf, so they are one function: two
    /// would be two chances to disagree about what `m[k]` means.
    fn swap_projected(
        &self,
        target: &mut Value,
        projs: &[Proj],
        new: &mut Option<Value>,
        module: ModuleId,
        span: Span,
    ) -> Flow<Option<Value>> {
        let Some((first, rest)) = projs.split_first() else {
            return Ok(Some(std::mem::replace(
                target,
                new.take().unwrap_or_else(Value::unit),
            )));
        };
        match (first, target) {
            (Proj::Field(idx), Value::Struct { fields, .. }) => self.swap_projected(
                &mut fields.make_mut()[*idx as usize],
                rest,
                new,
                module,
                span,
            ),
            (Proj::ListIdx(i), Value::List(items)) => {
                let len = items.len();
                match usize::try_from(*i).ok().filter(|&i| i < len) {
                    Some(at) => {
                        self.swap_projected(&mut items.as_mut_slice()[at], rest, new, module, span)
                    }
                    None => Err(self.panic_at(
                        module,
                        span,
                        format!("index {i} is out of bounds (length {len})"),
                    )),
                }
            }
            (Proj::Key(key), Value::Map(map)) => {
                let map = map.make_mut();
                if !map.contains(key) {
                    if rest.is_empty()
                        && let Some(value) = new.take()
                    {
                        let _ = map.insert(key.clone(), value);
                        return Ok(None);
                    }
                    return Err(self.panic_at(module, span, "no value for this key"));
                }
                let slot = map.get_mut(key).expect("just checked");
                self.swap_projected(slot, rest, new, module, span)
            }
            (Proj::Slice(range), Value::List(items)) => {
                let (start, end) = self.slice_bounds(range, items.len(), module, span)?;
                self.edit_window(items, (start, end), rest, new, module, span)
            }
            (Proj::ListIdx(_) | Proj::Slice(_), Value::Bytes(bytes)) => {
                let len = bytes.len();
                self.edit_bytes(bytes, (0, len), projs, new, module, span)
            }
            _ => unreachable!("place projection survived checking"),
        }
    }

    /// A write through a byte place changes the bytes in place once shared
    /// storage has separated; a take copies them, since a byte owns nothing.
    fn edit_bytes(
        &self,
        bytes: &mut WzBytes,
        window: (usize, usize),
        projs: &[Proj],
        new: &mut Option<Value>,
        module: ModuleId,
        span: Span,
    ) -> Flow<Option<Value>> {
        let (start, end) = window;
        match projs {
            [] => match new.take() {
                Some(Value::Bytes(segment)) => {
                    bytes.replace_range(start..end, segment.as_slice());
                    Ok(None)
                }
                Some(_) => unreachable!("slice assignment type survived checking"),
                None => Ok(Some(Value::Bytes(bytes.slice(start, end)))),
            },
            [Proj::ListIdx(index)] => {
                let len = end - start;
                let Some(index) = usize::try_from(*index).ok().filter(|&index| index < len) else {
                    return Err(self.panic_at(
                        module,
                        span,
                        format!("index {index} is out of bounds (length {len})"),
                    ));
                };
                let old = bytes.as_slice()[start + index];
                if let Some(value) = new.take() {
                    bytes.as_mut_slice()[start + index] = value.as_byte();
                }
                Ok(Some(Value::byte(old)))
            }
            [Proj::Slice(range), rest @ ..] => {
                let (a, b) = self.slice_bounds(range, end - start, module, span)?;
                self.edit_bytes(bytes, (start + a, start + b), rest, new, module, span)
            }
            _ => unreachable!("a byte has no place below it"),
        }
    }

    fn edit_window(
        &self,
        items: &mut WzList,
        window: (usize, usize),
        projs: &[Proj],
        new: &mut Option<Value>,
        module: ModuleId,
        span: Span,
    ) -> Flow<Option<Value>> {
        let (start, end) = window;
        let Some((first, rest)) = projs.split_first() else {
            return match new.take() {
                Some(Value::List(segment)) => {
                    items.replace_range(start..end, segment);
                    Ok(None)
                }
                Some(value) => {
                    *new = Some(value);
                    unreachable!("slice assignment type survived checking")
                }
                None => Ok(Some(Value::List(items.slice(start, end)))),
            };
        };
        match first {
            Proj::ListIdx(index) => {
                let len = end - start;
                let Some(index) = usize::try_from(*index).ok().filter(|&index| index < len) else {
                    return Err(self.panic_at(
                        module,
                        span,
                        format!("index {index} is out of bounds (length {len})"),
                    ));
                };
                self.swap_projected(
                    &mut items.as_mut_slice()[start + index],
                    rest,
                    new,
                    module,
                    span,
                )
            }
            Proj::Slice(range) => {
                let (a, b) = self.slice_bounds(range, end - start, module, span)?;
                self.edit_window(items, (start + a, start + b), rest, new, module, span)
            }
            _ => unreachable!("slice projection survived checking"),
        }
    }
}

/// The `random` effect's state. Seeded from the clock; `wzi test` will pin it
/// once capability-value mocking lands.
/// A seed nobody chose.
///
/// Every run has a seed; this is what a run gets when the caller did not pick
/// one. It is reported when a program fails, because a failure you cannot
/// reproduce is a failure you cannot fix
/// ([ADR-0030](../../../../docs/decisions/0030-deterministic-simulation.md)).
pub fn fresh_seed() -> u64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E3779B97F4A7C15);
    nanos | 1
}

/// The tree-walker as a builtin host, so both backends share one `print`.
impl<'a> crate::interp::builtins::Host for Interp<'a> {
    fn world(&self) -> &crate::check::world::World {
        &self.checked.world
    }

    fn driver(&mut self) -> &mut dyn crate::runtime::RuntimeDriver {
        self.driver
    }

    fn raise(&self, module: ModuleId, span: Span, message: String) -> Box<Panic> {
        Box::new(Panic {
            message,
            cause: FailureCause::Panic,
            module,
            span,
            stack: self.stack.clone(),
            suppressed: Vec::new(),
            unwind_module: module,
            unwind_span: span,
        })
    }
}

/// What a hole says when a program actually reaches one. The type is the whole
/// point: a hole is not "unimplemented", it is "this is what belongs here".
pub fn hole_message(world: &crate::check::world::World, expected: Option<&Ty>) -> String {
    match expected {
        // A marked type is not what belongs here, it is the compiler saying
        // it already complained. Printing it as `{error}` at run time tells
        // the reader nothing they were not told at compile time.
        Some(Ty::Error) => "reached a hole".to_string(),
        Some(ty) => format!(
            "reached a hole: `???` here has to be {}",
            crate::check::types::display(ty, &HoleNames(world))
        ),
        None => "reached a hole".to_string(),
    }
}

/// What a hole's warning wrote as `_` is marked in its published type.
struct HoleNames<'a>(&'a crate::check::world::World);

impl TypeNames for HoleNames<'_> {
    fn struct_name(&self, id: StructId) -> &str {
        self.0.struct_name(id)
    }

    fn enum_name(&self, id: EnumId) -> &str {
        self.0.enum_name(id)
    }

    fn effect_path(&self, id: crate::check::effects::EffectId) -> &str {
        self.0.effect_path(id)
    }

    fn unsettled(&self) -> &str {
        "_"
    }
}

/// The seed a test runs on.
///
/// A test suite that draws differently on every run is a test suite that
/// cannot be trusted, so tests fix the seed rather than sample one
/// ([ADR-0030](../../../../docs/decisions/0030-deterministic-simulation.md)).
pub const TEST_SEED: u64 = 0x5EED_0000_0000_0001;
