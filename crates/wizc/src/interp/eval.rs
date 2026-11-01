mod machine;

use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::fmt;

use crate::ast::{self, BinOp, ExprId, PatId};
use crate::check::types::{ConstId, FnId, ModuleId, Ty};
use crate::check::{CaptureSource, Checked, ModuleTables, NameRes, PatRes};
use crate::execution::{
    CallDepth, CallOwnership, CallableIdentity, ExecutionProfile, FailureCause, FailureSite,
    TaskKey,
};
use crate::interp::value::{
    Capture, ClosureValue, Heap, MapKey, Value, ValueProjection, WzBytes, WzList, cleanup_plan,
    compare_values, float_binary, numeric_binary, range_slice_bounds, values_equal,
};
use crate::interp::{CallAdmission, ModuleUnit, Panic, StackEntry};
use crate::span::Span;

/// The seed a test runs on ([ADR-0030](../../../../docs/decisions/0030-deterministic-simulation.md)).
pub const TEST_SEED: u64 = 0x5EED_0000_0000_0001;

pub type Flow<T> = Result<T, Box<Signal>>;

type CoveredParts = (Vec<(u32, PatId)>, Heap<Vec<Value>>);

#[derive(Debug)]
pub enum Signal {
    Return(Value),
    Break,
    Continue,
    Panic(Panic),
}

pub struct Interp<'checked> {
    checked: &'checked Checked,
    units: &'checked [ModuleUnit<'checked>],
    consts: Vec<Option<Value>>,
    const_failures: Vec<Option<ConstFailure>>,
    driving_const: bool,
    stack: Vec<StackEntry>,
    depth: CallDepth,
    driver: &'checked mut dyn crate::runtime::RuntimeDriver,
    _separation_pause: crate::interp::heap::SeparationPause,
}

impl<'checked> Interp<'checked> {
    pub(super) fn with_profile(
        checked: &'checked Checked,
        units: &'checked [ModuleUnit<'checked>],
        driver: &'checked mut dyn crate::runtime::RuntimeDriver,
        profile: ExecutionProfile,
    ) -> Result<Self, crate::interp::ExecutionError> {
        driver.begin_execution(profile)?;
        Ok(Self {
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

    pub(crate) fn world(&self) -> &'checked crate::check::world::World {
        &self.checked.world
    }

    /// The domain the checker gave a numeric literal.
    pub(super) fn literal_type(&self, module: ModuleId, expr: ExprId) -> Option<&'checked Ty> {
        self.tables(module).expr_tys.get(&expr)
    }

    pub(super) fn panic_at(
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

    pub fn call_named_fn(&mut self, id: FnId) -> Flow<Value> {
        self.call_named_fn_with(id, Vec::new())
    }

    pub(super) fn call_named_fn_with(&mut self, id: FnId, args: Vec<Value>) -> Flow<Value> {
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
            frame.write_slot(index as u32, value);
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

    pub(super) fn some_value(&self, inner: Value) -> Value {
        Value::Enum {
            id: self.world().option,
            variant: 0,
            payload: Heap::new(vec![inner]),
        }
    }

    pub(super) fn apply_binop(
        &self,
        op: BinOp,
        l: Value,
        r: Value,
        module: ModuleId,
        span: Span,
    ) -> Flow<Value> {
        use BinOp::{
            Add, BitAnd, BitOr, BitXor, Div, Eq, Ge, Gt, Le, Lt, Mul, Ne, Rem, Shl, Shr, Sub,
        };
        Ok(match (op, &l, &r) {
            (Eq, ..) => Value::Bool(values_equal(&l, &r)),
            (Ne, ..) => Value::Bool(!values_equal(&l, &r)),
            (BitAnd | BitOr | BitXor | Shl | Shr, ..)
            | (Add | Sub | Mul | Div | Rem, Value::Fixed(_) | Value::Raw(_), _) => {
                let op = op.numeric().expect("an arithmetic or bit operator");
                numeric_binary(op, &l, &r)
                    .map_err(|message| self.panic_at(module, span, message))?
            }
            (op, Value::Int(a), Value::Int(b)) => self.int_binary(op, *a, *b, module, span)?,
            (Add | Sub | Mul | Div | Rem, Value::Float(a), Value::Float(b)) => {
                let value = float_binary(op, *a, *b)
                    .map_err(|message| self.panic_at(module, span, message))?;
                Value::Float(value)
            }
            // Comparison falls through to the derived numeric order.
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

    fn tables(&self, module: ModuleId) -> &'checked ModuleTables {
        self.checked.tables(module)
    }

    /// A frame for a body the checker walked, sized by what it found there.
    fn new_frame(&self, module: ModuleId, body: ExprId) -> Frame {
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
            body: Some(body),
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
                    let value = frame.read_slot(index as u32);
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

    #[inline]
    fn int_binary(&self, op: BinOp, a: i64, b: i64, module: ModuleId, span: Span) -> Flow<Value> {
        use BinOp::{Add, Div, Ge, Gt, Le, Lt, Mul, Rem, Sub};
        Ok(match op {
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
                    a.checked_div(b)
                        .ok_or_else(|| self.panic_at(module, span, "Int overflow in `/`"))?,
                )
            }
            Rem => {
                if b == 0 {
                    return Err(self.panic_at(module, span, "modulo by zero"));
                }
                // `MIN % -1` is 0, which fits
                // ([ADR-0013](../../../../docs/decisions/0013-numeric-semantics.md)).
                Value::Int(a.wrapping_rem(b))
            }
            Lt => Value::Bool(a < b),
            Le => Value::Bool(a <= b),
            Gt => Value::Bool(a > b),
            Ge => Value::Bool(a >= b),
            _ => unreachable!("Int operator survived checking"),
        })
    }

    /// The ownership plan a frame runs.
    fn ownership(&self, frame: &Frame) -> crate::check::Ownership<'checked> {
        self.checked.ownership(frame.module, frame.copy_variant)
    }

    fn ast(&self, module: ModuleId) -> &'checked ast::Module {
        self.units[module.0 as usize - crate::check::world::STD_MODULES].ast
    }

    /// The resources inside fields a terminal `..` omits, abandoned when the pattern binds.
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
                        pending.extend(
                            elems
                                .iter()
                                .zip(values.iter())
                                .map(|(sub, part)| (*sub, part.clone())),
                        );
                    }
                }
                ast::PatKind::Or(alternatives) => {
                    if let Some(alternative) = alternatives
                        .into_iter()
                        .find(|alternative| self.match_pattern(frame, *alternative, &value))
                    {
                        pending.push((alternative, value.clone()));
                    }
                }
                ast::PatKind::Path { .. } => {
                    let Some((covered, parts)) = self.covered_parts(module, pat, &value) else {
                        continue;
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
            ast::PatKind::Missing(_) => unreachable!("missing pattern survived checking"),
            ast::PatKind::Tuple(elems) => match value {
                Value::Unit => {}
                Value::Tuple(values) => {
                    for (pattern, part) in elems.iter().zip(values.iter()) {
                        self.bind_irrefutable(frame, *pattern, part.clone());
                    }
                }
                _ => unreachable!("tuple binding type survived checking"),
            },
            ast::PatKind::Path { .. } => {
                match self.tables(module).pattern_resolutions.get(&pat).cloned() {
                    Some(PatRes::Binding(slot)) => frame.write_slot(slot, value),
                    Some(PatRes::Struct { fields, .. }) => {
                        let Value::Struct { fields: values, .. } = value else {
                            unreachable!("struct binding type survived checking")
                        };
                        for (index, sub) in fields {
                            self.bind_irrefutable(frame, sub, values[index as usize].clone());
                        }
                    }
                    _ => {}
                }
            }
            _ => {
                if let Some(PatRes::Binding(slot)) =
                    self.tables(module).pattern_resolutions.get(&pat)
                {
                    frame.write_slot(*slot, value);
                }
            }
        }
    }

    fn eval_expr(&mut self, frame: &mut Frame, expr: ExprId) -> Flow<Value> {
        machine::evaluate(self, frame, expr)
    }

    fn match_pattern(&mut self, frame: &mut Frame, pat: PatId, value: &Value) -> bool {
        let module = frame.module;
        match self.ast(module).pat(pat).kind.clone() {
            ast::PatKind::Missing(_) => unreachable!("missing pattern survived checking"),
            ast::PatKind::Wildcard(_) => {
                if let Some(PatRes::Binding(slot)) =
                    self.tables(module).pattern_resolutions.get(&pat)
                {
                    frame.write_slot(*slot, value.clone());
                }
                true
            }
            ast::PatKind::LitInt(literal) => value
                .as_integer()
                .is_some_and(|integer| integer.exact() == literal),
            ast::PatKind::LitBool(literal) => {
                matches!(value, Value::Bool(held) if *held == literal)
            }
            ast::PatKind::LitStr(literal) => {
                matches!(value, Value::Str(held) if held.as_ref() == literal)
            }
            ast::PatKind::Range { lo, hi, inclusive } => match value.as_integer() {
                Some(integer) => {
                    let exact = integer.exact();
                    exact >= lo && if inclusive { exact <= hi } else { exact < hi }
                }
                None => false,
            },
            ast::PatKind::Tuple(elems) => match value {
                Value::Unit => elems.is_empty(),
                Value::Tuple(values) => elems
                    .iter()
                    .zip(values.iter())
                    .all(|(pattern, part)| self.match_pattern(frame, *pattern, part)),
                _ => false,
            },
            ast::PatKind::Or(alternatives) => alternatives
                .iter()
                .any(|alternative| self.match_pattern(frame, *alternative, value)),
            ast::PatKind::Path { .. } => self.match_path_pattern(frame, pat, value),
        }
    }

    fn covered_parts(&self, module: ModuleId, pat: PatId, value: &Value) -> Option<CoveredParts> {
        match (self.tables(module).pattern_resolutions.get(&pat), value) {
            (Some(PatRes::Struct { fields, .. }), Value::Struct { fields: parts, .. })
            | (Some(PatRes::Variant { fields, .. }), Value::Enum { payload: parts, .. }) => {
                Some((fields.clone(), parts.clone()))
            }
            _ => None,
        }
    }

    fn match_path_pattern(&mut self, frame: &mut Frame, pat: PatId, value: &Value) -> bool {
        let module = frame.module;
        match self.tables(module).pattern_resolutions.get(&pat).cloned() {
            Some(PatRes::Binding(slot)) => {
                frame.write_slot(slot, value.clone());
                true
            }
            Some(PatRes::Variant {
                enumeration,
                variant,
                fields,
            }) => match value {
                Value::Enum {
                    id,
                    variant: v,
                    payload,
                } if *id == enumeration && *v == variant => {
                    fields.iter().all(|(index, pattern)| {
                        self.match_pattern(frame, *pattern, &payload[*index as usize])
                    })
                }
                _ => false,
            },
            Some(PatRes::Struct { fields, .. }) => match value {
                Value::Struct { fields: values, .. } => fields.iter().all(|(index, pattern)| {
                    self.match_pattern(frame, *pattern, &values[*index as usize])
                }),
                _ => false,
            },
            None => true,
        }
    }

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

    fn const_value(&mut self, id: ConstId) -> Flow<Value> {
        if let Some(value) = &self.consts[id.0 as usize] {
            return Ok(value.clone());
        }
        if let Some(failure) = &self.const_failures[id.0 as usize] {
            let stack = if self.driving_const {
                Vec::new()
            } else {
                self.stack.clone()
            };
            return Err(Box::new(Signal::Panic(failure.panic(stack))));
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
            let mut frame = Frame::for_constant(module);
            let signal = match self.eval_expr(&mut frame, expr) {
                Ok(value) => {
                    self.consts[current.0 as usize] = Some(value);
                    continue;
                }
                Err(signal) => signal,
            };
            let panic = match *signal {
                Signal::Panic(panic) if panic.cause == FailureCause::Panic => panic,
                other => return Err(Box::new(other)),
            };
            // Cache the deterministic core; only a surfaced demand attaches its stack.
            let failure = ConstFailure {
                message: panic.message,
                module: panic.module,
                span: panic.span,
            };
            if current == id {
                let surfaced = failure.panic(self.stack.clone());
                self.const_failures[current.0 as usize] = Some(failure);
                return Err(Box::new(Signal::Panic(surfaced)));
            }
            self.const_failures[current.0 as usize] = Some(failure);
        }
        Ok(self.consts[id.0 as usize]
            .as_ref()
            .expect("the constant plan ends with its target")
            .clone())
    }

    fn eval_resolved_name(&mut self, frame: &mut Frame, expr: ExprId) -> Flow<Value> {
        let module = frame.module;
        let resolution = self.tables(module).name_resolutions[&expr];
        match resolution {
            NameRes::Local(slot)
                if matches!(frame.slots.get(slot as usize), Some(Slot::Direct(_)))
                    && frame.body.is_some_and(|body| {
                        self.checked.replacement_read(module, body, expr, slot)
                    }) =>
            {
                self.take_place(
                    frame,
                    &Place {
                        root: resolution,
                        projs: Vec::new(),
                        span: self.ast(module).expr(expr).span,
                    },
                )
            }
            NameRes::Local(slot) => Ok(frame.read_slot(slot)),
            NameRes::Capture(index) => Ok(frame.captures[index as usize].read()),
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
            NameRes::Variant(enumeration, index) => {
                let payload_len = self.world().enum_info(enumeration).variants[index as usize]
                    .1
                    .len();
                if payload_len == 0 {
                    Ok(Value::Enum {
                        id: enumeration,
                        variant: index,
                        payload: Heap::new(Vec::new()),
                    })
                } else {
                    Ok(Value::VariantCtor(enumeration, index))
                }
            }
        }
    }

    /// The closure value of a closure expression, with its captures taken from `frame`.
    fn materialize_closure(&mut self, frame: &Frame, expr: ExprId) -> Value {
        let module = frame.module;
        let info = &self.tables(module).closures[&expr];
        let captures = info
            .captures
            .iter()
            .enumerate()
            .map(|(index, source)| {
                let needs_cell = !info.escaping || info.capture_cells.contains(&(index as u32));
                match source {
                    CaptureSource::Local(slot) if info.escaping => {
                        escaping_capture(frame.read_slot(*slot), needs_cell)
                    }
                    CaptureSource::Local(slot) => match &frame.slots[*slot as usize] {
                        Slot::Cell(cell) => Capture::Cell(cell.clone()),
                        _ => unreachable!("shared capture slots live in cells"),
                    },
                    CaptureSource::Capture(index) if info.escaping => {
                        escaping_capture(frame.captures[*index as usize].read(), needs_cell)
                    }
                    CaptureSource::Capture(index) => match &frame.captures[*index as usize] {
                        Capture::Cell(cell) => Capture::Cell(cell.clone()),
                        Capture::Snapshot(_) => {
                            unreachable!("shared capture sources live in cells")
                        }
                    },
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

    fn none_value(&self) -> Value {
        Value::Enum {
            id: self.world().option,
            variant: 1,
            payload: Heap::new(Vec::new()),
        }
    }

    /// The payload of an Option value.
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

    fn initialize_wildcards(&mut self, frame: &mut Frame, pat: PatId) {
        let module = frame.module;
        match self.ast(module).pat(pat).kind.clone() {
            ast::PatKind::Wildcard(_) => {
                if let Some(PatRes::Binding(slot)) =
                    self.tables(module).pattern_resolutions.get(&pat)
                {
                    frame.write_slot(*slot, Value::unit());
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

    fn read_place(&self, frame: &Frame, place: &Place) -> Flow<Value> {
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

    fn project_place<'root>(
        &self,
        root: &'root Value,
        projs: &[Proj],
        module: ModuleId,
        span: Span,
    ) -> Flow<PlaceValue<'root>> {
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

    #[inline(always)]
    fn checked_index(&self, index: i64, len: usize, module: ModuleId, span: Span) -> Flow<usize> {
        usize::try_from(index)
            .ok()
            .filter(|&at| at < len)
            .ok_or_else(|| {
                self.panic_at(
                    module,
                    span,
                    format!("index {index} is out of bounds (length {len})"),
                )
            })
    }

    fn project_list<'items>(
        &self,
        items: &'items WzList,
        start: usize,
        end: usize,
        index: i64,
        module: ModuleId,
        span: Span,
    ) -> Flow<PlaceValue<'items>> {
        let at = self.checked_index(index, end - start, module, span)?;
        Ok(PlaceValue::Value(&items[start + at]))
    }

    fn project_byte<'place>(
        &self,
        bytes: &WzBytes,
        start: usize,
        end: usize,
        index: i64,
        module: ModuleId,
        span: Span,
    ) -> Flow<PlaceValue<'place>> {
        let at = self.checked_index(index, end - start, module, span)?;
        Ok(PlaceValue::Byte(bytes.as_slice()[start + at]))
    }

    fn write_place(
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
    fn take_place(&mut self, frame: &mut Frame, place: &Place) -> Flow<Value> {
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
                        let len = root.selected_len(&resolved).ok_or_else(|| {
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

    /// `act` on a place's root where it lives, since reading it out first would make the slot a
    /// second owner and every uniqueness check under it copy ([ADR-0010](../../../../docs/decisions/0010-memory-optimized-rc.md)).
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
                    // Back even if it failed: a slot the program can still name holds what it held.
                    frame.write_slot(slot, value);
                    done
                }
            },
            NameRes::Capture(index) => match &frame.captures[index as usize] {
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

    /// Swaps a value into a place and hands back what was there; `new` is `None` for a take.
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
            (Proj::Field(index), Value::Struct { fields, .. }) => self.swap_projected(
                &mut fields.make_mut()[*index as usize],
                rest,
                new,
                module,
                span,
            ),
            (Proj::ListIdx(i), Value::List(items)) => {
                let len = items.len();
                match usize::try_from(*i).ok().filter(|&index| index < len) {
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
                if rest.is_empty()
                    && let Some(value) = new.take()
                {
                    return Ok(map.insert(key.clone(), value));
                }
                let writing = new.is_some();
                let Some((stored, slot)) = map.entry_mut(key) else {
                    return Err(self.panic_at(module, span, "no value for this key"));
                };
                let swapped = self.swap_projected(slot, rest, new, module, span)?;
                if writing {
                    *stored = key.clone();
                }
                Ok(swapped)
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

    /// A write through a byte place edits once shared storage has separated; a take copies.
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

impl fmt::Debug for Interp<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Interp").finish_non_exhaustive()
    }
}

impl crate::interp::builtins::Host for Interp<'_> {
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

#[derive(Clone)]
struct ConstFailure {
    message: String,
    module: ModuleId,
    span: Span,
}

impl ConstFailure {
    fn panic(&self, stack: Vec<StackEntry>) -> Panic {
        Panic {
            message: self.message.clone(),
            cause: FailureCause::Panic,
            module: self.module,
            span: self.span,
            stack,
            suppressed: Vec::new(),
            unwind_module: self.module,
            unwind_span: self.span,
        }
    }
}

struct Frame {
    module: ModuleId,
    body: Option<ExprId>,
    closing: bool,
    slots: Vec<Slot>,
    temps: Vec<u32>,
    cells: HashSet<u32>,
    captures: Vec<Capture>,
    /// A function's first dictionary slot; a closure carries its dictionaries as its first captures.
    dictionaries: Option<u32>,
    /// Explicit frame unwind owners before body entry or call transfer.
    entry_drops: Option<Vec<machine::OwnedDrop>>,
    /// The function whose Copy plan this frame runs.
    copy_variant: Option<FnId>,
}

impl Frame {
    /// A frame for a compile-time expression, which [`const_mode`](crate::check::infer) keeps free of locals.
    fn for_constant(module: ModuleId) -> Self {
        Self {
            module,
            body: None,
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

    fn write_slot(&mut self, slot: u32, value: Value) {
        let entry = &mut self.slots[slot as usize];
        match entry {
            Slot::Cell(cell) => *cell.borrow_mut() = value,
            _ if self.cells.contains(&slot) => {
                *entry = Slot::Cell(Heap::new(RefCell::new(value)));
            }
            _ => *entry = Slot::Direct(value),
        }
    }

    fn read_slot(&self, slot: u32) -> Value {
        match &self.slots[slot as usize] {
            Slot::Direct(value) => value.clone(),
            Slot::Cell(cell) => cell.borrow().clone(),
            Slot::Uninit => unreachable!("checker guarantees definite assignment"),
        }
    }

    fn take_slot(&mut self, slot: u32) -> Value {
        self.temps.retain(|temp| *temp != slot);
        match &self.slots[slot as usize] {
            Slot::Cell(cell) => std::mem::replace(&mut *cell.borrow_mut(), Value::unit()),
            Slot::Direct(_) => {
                let Slot::Direct(value) =
                    std::mem::replace(&mut self.slots[slot as usize], Slot::Uninit)
                else {
                    unreachable!("just matched")
                };
                value
            }
            Slot::Uninit => unreachable!("checker cleanup plans name initialized owners"),
        }
    }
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

enum PlaceValue<'value> {
    Value(&'value Value),
    Window(&'value WzList, usize, usize),
    Bytes(&'value WzBytes, usize, usize),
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

/// A seed nobody chose, reported when a program fails ([ADR-0030](../../../../docs/decisions/0030-deterministic-simulation.md)).
pub fn fresh_seed() -> u64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0x9E37_79B9_7F4A_7C15, |elapsed| elapsed.as_nanos() as u64);
    nanos | 1
}

/// What a hole says when a program reaches one: the type its warning named.
pub fn hole_message(tables: &crate::check::ModuleTables, expr: ExprId) -> String {
    let hole = tables
        .holes
        .iter()
        .find(|hole| hole.expr == expr)
        .expect("every checked hole is recorded");
    match &hole.expected {
        Some(text) => format!("reached a hole: `???` here has to be {text}"),
        None => "reached a hole".to_string(),
    }
}

#[inline]
fn escaping_capture(value: Value, needs_cell: bool) -> Capture {
    if needs_cell {
        Capture::Cell(Heap::new(RefCell::new(value)))
    } else {
        Capture::Snapshot(value)
    }
}

#[cfg(test)]
mod tests;
