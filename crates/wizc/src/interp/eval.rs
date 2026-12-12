mod machine;

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::fmt;

use crate::ast;
use crate::check::types::Ty;
use crate::check::{CaptureSource, Checked, ModuleTables, NameRes, PatRes};
use crate::interp::ModuleUnit;
use wizexec::execution::{
    CallAdmission, CallDepth, CallOwnership, CallableIdentity, ExecutionProfile, FailureCause,
    FailureSite, TaskKey,
};
use wizexec::interp::value::{
    Block, Capture, ClosureValue, Heap, MapKey, Value, WzBytes, WzList, cleanup_plan,
    compare_values, float_binary, numeric_binary, range_slice_bounds, values_equal,
};
use wizexec::interp::{Panic, StackEntry};
use wizir::expr::BinOp;
use wizir::ids::Close;
use wizir::ids::{ConstId, FnId, ModuleId};
use wizir::ids::{ExprId, PatId, Site};
use wizir::span::Span;

/// The seed a test runs on ([ADR-0030]).
pub const TEST_SEED: u64 = 0x5EED_0000_0000_0001;

pub type Flow<T> = Result<T, Box<Signal>>;

type CoveredParts = (Vec<(u32, PatId)>, Block);

#[derive(Debug)]
pub enum Signal {
    Return(Value),
    Break,
    Continue,
    Panic(Panic),
}

pub struct Interp<'checked> {
    checked: &'checked Checked,
    run_world: wizir::run_world::RunWorld,
    units: &'checked [ModuleUnit<'checked>],
    consts: Vec<Option<Value>>,
    const_failures: Vec<Option<ConstFailure>>,
    driving_const: bool,
    stack: Vec<StackEntry>,
    depth: CallDepth,
    driver: &'checked mut dyn wizexec::runtime::RuntimeDriver,
    capability_state: wizexec::interp::builtins::CapabilityState,
    root: Option<Value>,
    _separation_pause: wizexec::interp::heap::SeparationPause,
}

impl<'checked> Interp<'checked> {
    pub(super) fn with_profile(
        checked: &'checked Checked,
        units: &'checked [ModuleUnit<'checked>],
        driver: &'checked mut dyn wizexec::runtime::RuntimeDriver,
        profile: ExecutionProfile,
    ) -> Result<Self, wizexec::interp::ExecutionError> {
        driver.begin_execution(profile)?;
        Ok(Self {
            checked,
            run_world: crate::interp::run_world(&checked.world),
            units,
            consts: vec![None; checked.world.consts.len()],
            const_failures: vec![None; checked.world.consts.len()],
            driving_const: false,
            stack: Vec::new(),
            depth: CallDepth::new(profile),
            driver,
            capability_state: wizexec::interp::builtins::CapabilityState::default(),
            root: None,
            _separation_pause: wizexec::interp::heap::SeparationPause::new(),
        })
    }

    pub(crate) fn world(&self) -> &'checked crate::check::world::World {
        &self.checked.world
    }

    pub(crate) fn run_world(&self) -> &wizir::run_world::RunWorld {
        &self.run_world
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
            .is_some_and(|close| match close {
                Close::Fn(close) => {
                    let close = self.world().fn_info(close);
                    close.module == module && close.body == body
                }
                Close::Builtin(_) => false,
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
            name: callee.name.as_str().into(),
            module: callee.module,
            span: callee.span,
        });
        let (ownership, result) = match self.depth.enter(CallAdmission::Guest) {
            Ok(ownership) => {
                let mut bound = Vec::new();
                let mut discards = false;
                for (index, pattern) in patterns.iter().copied().enumerate() {
                    let value = frame.read_slot(index as u32);
                    let site = Site::Pat(pattern);
                    let leaves = self.pattern_leaves(frame, pattern, &value);
                    discards |= !leaves.is_empty()
                        || frame.body.is_some_and(|body| {
                            self.tables(frame.module).drops(body, site).is_some()
                        });
                    bound.push((leaves, site));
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
                let mut panic = Panic::resource_limit(
                    refusal.at(TaskKey::ROOT, FailureSite::HostEntry, callee),
                    frame.module,
                    body_span,
                    self.stack.clone(),
                );
                panic.unwind_site = Some(Site::Expr(body));
                (
                    CallOwnership::Refused,
                    machine::evaluate_refused(self, frame, panic),
                )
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

    fn tables(&self, module: ModuleId) -> &'checked ModuleTables {
        self.checked.tables(module)
    }

    fn ast(&self, module: ModuleId) -> &'checked ast::Module {
        self.units[module.0 as usize - wizir::language::std_modules()].ast
    }

    /// The resources inside fields a terminal `..` omits, abandoned when the pattern binds.
    fn pattern_leaves(
        &mut self,
        frame: &mut Frame,
        pat: PatId,
        value: &Value,
    ) -> VecDeque<(Close, Value)> {
        let module = frame.module;
        let mut leaves = VecDeque::new();
        let mut pending = vec![(pat, value.clone())];
        while let Some((pat, value)) = pending.pop() {
            if !self.tables(frame.module).linear_pat(pat) {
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
                            leaves.extend(cleanup_plan(parts[index].clone(), &self.run_world, &[]));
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
                        let Value::Struct(values) = value else {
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

    fn match_pattern(&self, frame: &mut Frame, pat: PatId, value: &Value) -> bool {
        let mut bindings = Vec::new();
        if !self.test_pattern(frame.module, pat, value, &mut bindings) {
            return false;
        }
        for (slot, value) in bindings {
            frame.write_slot(slot, value.clone());
        }
        true
    }

    fn test_pattern<'value>(
        &self,
        module: ModuleId,
        pat: PatId,
        value: &'value Value,
        bindings: &mut Vec<(u32, &'value Value)>,
    ) -> bool {
        match self.ast(module).pat(pat).kind.clone() {
            ast::PatKind::Missing(_) => unreachable!("missing pattern survived checking"),
            ast::PatKind::Wildcard(_) => {
                if let Some(PatRes::Binding(slot)) =
                    self.tables(module).pattern_resolutions.get(&pat)
                {
                    bindings.push((*slot, value));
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
                    .all(|(pattern, part)| self.test_pattern(module, *pattern, part, bindings)),
                _ => false,
            },
            ast::PatKind::Or(alternatives) => {
                let mark = bindings.len();
                alternatives.iter().any(|alternative| {
                    if self.test_pattern(module, *alternative, value, bindings) {
                        true
                    } else {
                        bindings.truncate(mark);
                        false
                    }
                })
            }
            ast::PatKind::Path { .. } => self.test_path_pattern(module, pat, value, bindings),
        }
    }

    fn covered_parts(&self, module: ModuleId, pat: PatId, value: &Value) -> Option<CoveredParts> {
        match (self.tables(module).pattern_resolutions.get(&pat), value) {
            (Some(PatRes::Struct { fields, .. }), Value::Struct(parts))
            | (Some(PatRes::Variant { fields, .. }), Value::Enum(parts)) => {
                Some((fields.clone(), parts.clone()))
            }
            _ => None,
        }
    }

    fn test_path_pattern<'value>(
        &self,
        module: ModuleId,
        pat: PatId,
        value: &'value Value,
        bindings: &mut Vec<(u32, &'value Value)>,
    ) -> bool {
        match self.tables(module).pattern_resolutions.get(&pat).cloned() {
            Some(PatRes::Binding(slot)) => {
                bindings.push((slot, value));
                true
            }
            Some(PatRes::Variant {
                enumeration,
                variant,
                fields,
            }) => match value {
                Value::Enum(payload)
                    if payload.id() == enumeration.0 && payload.variant() == variant =>
                {
                    fields.iter().all(|(index, pattern)| {
                        self.test_pattern(module, *pattern, &payload[*index as usize], bindings)
                    })
                }
                _ => false,
            },
            Some(PatRes::Struct { fields, .. }) => match value {
                Value::Struct(values) => fields.iter().all(|(index, pattern)| {
                    self.test_pattern(module, *pattern, &values[*index as usize], bindings)
                }),
                _ => false,
            },
            None => true,
        }
    }

    /// The domain the checker gave a numeric literal.
    fn literal_type(&self, module: ModuleId, expr: ExprId) -> Option<&'checked Ty> {
        self.tables(module).expr_tys.get(&expr)
    }

    fn panic_at(&self, module: ModuleId, site: Site, message: impl Into<String>) -> Box<Signal> {
        let mut panic = Panic::new(
            message.into(),
            FailureCause::Panic,
            module,
            self.ast(module).site_span(site),
            self.stack.clone(),
        );
        panic.unwind_site = Some(site);
        Box::new(Signal::Panic(panic))
    }

    fn some_value(&self, inner: Value) -> Value {
        Value::new_enum(self.world().option, 0, [inner])
    }

    fn apply_binop(
        &self,
        op: BinOp,
        l: &Value,
        r: &Value,
        module: ModuleId,
        site: Site,
    ) -> Flow<Value> {
        use BinOp::{
            Add, BitAnd, BitOr, BitXor, Div, Eq, Ge, Gt, Le, Lt, Mul, Ne, Rem, Shl, Shr, Sub,
        };
        Ok(match (op, l, r) {
            (Eq, ..) => Value::Bool(values_equal(l, r)),
            (Ne, ..) => Value::Bool(!values_equal(l, r)),
            (BitAnd | BitOr | BitXor | Shl | Shr, ..)
            | (Add | Sub | Mul | Div | Rem, Value::Fixed(_) | Value::Raw(_), _) => {
                let op = op.numeric().expect("an arithmetic or bit operator");
                numeric_binary(op, l, r).map_err(|message| self.panic_at(module, site, message))?
            }
            (op, Value::Int(a), Value::Int(b)) => self.int_binary(op, *a, *b, module, site)?,
            (Add | Sub | Mul | Div | Rem, Value::Float(a), Value::Float(b)) => {
                let value = float_binary(op, *a, *b)
                    .map_err(|message| self.panic_at(module, site, message))?;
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

    #[inline]
    fn int_binary(&self, op: BinOp, a: i64, b: i64, module: ModuleId, site: Site) -> Flow<Value> {
        use BinOp::{Add, Div, Ge, Gt, Le, Lt, Mul, Rem, Sub};
        Ok(match op {
            Add => Value::Int(
                a.checked_add(b)
                    .ok_or_else(|| self.panic_at(module, site, "Int overflow in `+`"))?,
            ),
            Sub => Value::Int(
                a.checked_sub(b)
                    .ok_or_else(|| self.panic_at(module, site, "Int overflow in `-`"))?,
            ),
            Mul => Value::Int(
                a.checked_mul(b)
                    .ok_or_else(|| self.panic_at(module, site, "Int overflow in `*`"))?,
            ),
            Div => {
                if b == 0 {
                    return Err(self.panic_at(module, site, "division by zero"));
                }
                Value::Int(
                    a.checked_div(b)
                        .ok_or_else(|| self.panic_at(module, site, "Int overflow in `/`"))?,
                )
            }
            Rem => {
                if b == 0 {
                    return Err(self.panic_at(module, site, "modulo by zero"));
                }
                // `MIN % -1` is 0, which fits
                // ([ADR-0013]).
                Value::Int(a.wrapping_rem(b))
            }
            Lt => Value::Bool(a < b),
            Le => Value::Bool(a <= b),
            Gt => Value::Bool(a > b),
            Ge => Value::Bool(a >= b),
            _ => unreachable!("Int operator survived checking"),
        })
    }

    fn run_builtin(
        &mut self,
        kind: wizir::builtin::Builtin,
        mut args: Vec<Value>,
        retain: &[bool],
        module: ModuleId,
        span: Span,
    ) -> wizexec::interp::builtins::Outcome {
        let host: &mut dyn wizexec::interp::builtins::Host = self;
        host.builtin(kind, &mut args, retain, module, span)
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
                        site: Site::Expr(expr),
                    },
                )
            }
            NameRes::Local(slot) => Ok(frame.read_slot(slot)),
            NameRes::Capture(index) => Ok(frame.captures[index as usize].read()),
            NameRes::Const(id) => self.const_value(id).map_err(|mut signal| {
                if let Signal::Panic(panic) = signal.as_mut() {
                    panic.unwind_site = Some(Site::Expr(expr));
                }
                signal
            }),
            NameRes::Fn(id) => {
                let info = self.world().fn_info(id);
                Ok(Value::Fn(wizexec::interp::value::FnValue {
                    module: info.module,
                    site: info.site,
                    instance: 0,
                }))
            }
            NameRes::Builtin(id) => Ok(Value::Builtin(id)),
            NameRes::StructCtor(id) => Ok(Value::StructCtor(id)),
            NameRes::Variant(enumeration, index) => {
                let payload_len = self.world().enum_info(enumeration).variants[index as usize]
                    .1
                    .len();
                if payload_len == 0 {
                    Ok(Value::new_enum(enumeration, index, []))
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
            instance: 0,
            captures,
        }))
    }

    fn none_value(&self) -> Value {
        Value::new_enum(self.world().option, 1, [])
    }

    /// The payload of an Option value.
    fn expect_option(&self, value: Value) -> Option<Value> {
        match value {
            Value::Enum(payload) if payload.id() == self.world().option.0 => {
                if payload.variant() == 0 {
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
        site: Site,
    ) -> Flow<(usize, usize)> {
        range_slice_bounds(range, self.world().range, len)
            .map_err(|message| self.panic_at(module, site, message))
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
            .tables(frame.module)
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
            self.project_place(root, &place.projs, frame.module, place.site)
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
        site: Site,
    ) -> Flow<PlaceValue<'root>> {
        let mut value = PlaceValue::Value(root);
        for proj in projs {
            value = match (proj, value) {
                (Proj::Field(index), PlaceValue::Value(Value::Struct(fields))) => {
                    PlaceValue::Value(&fields[*index as usize])
                }
                (Proj::Key(key), PlaceValue::Value(Value::Map(map))) => PlaceValue::Value(
                    map.get(key)
                        .ok_or_else(|| self.panic_at(module, site, "no value for this key"))?,
                ),
                (Proj::ListIdx(index), PlaceValue::Value(Value::List(items))) => {
                    self.project_list(items, 0, items.len(), *index, module, site)?
                }
                (Proj::ListIdx(index), PlaceValue::Window(items, start, end)) => {
                    self.project_list(items, start, end, *index, module, site)?
                }
                (Proj::Slice(range), PlaceValue::Value(Value::List(items))) => {
                    let (start, end) = self.slice_bounds(range, items.len(), module, site)?;
                    PlaceValue::Window(items, start, end)
                }
                (Proj::Slice(range), PlaceValue::Window(items, start, end)) => {
                    let (a, b) = self.slice_bounds(range, end - start, module, site)?;
                    PlaceValue::Window(items, start + a, start + b)
                }
                (Proj::ListIdx(index), PlaceValue::Value(Value::Bytes(bytes))) => {
                    self.project_byte(bytes, 0, bytes.len(), *index, module, site)?
                }
                (Proj::ListIdx(index), PlaceValue::Bytes(bytes, start, end)) => {
                    self.project_byte(bytes, start, end, *index, module, site)?
                }
                (Proj::Slice(range), PlaceValue::Value(Value::Bytes(bytes))) => {
                    let (start, end) = self.slice_bounds(range, bytes.len(), module, site)?;
                    PlaceValue::Bytes(bytes, start, end)
                }
                (Proj::Slice(range), PlaceValue::Bytes(bytes, start, end)) => {
                    let (a, b) = self.slice_bounds(range, end - start, module, site)?;
                    PlaceValue::Bytes(bytes, start + a, start + b)
                }
                _ => unreachable!("place projection survived checking"),
            };
        }
        Ok(value)
    }

    #[inline(always)]
    fn checked_index(&self, index: i64, len: usize, module: ModuleId, site: Site) -> Flow<usize> {
        usize::try_from(index)
            .ok()
            .filter(|&at| at < len)
            .ok_or_else(|| {
                self.panic_at(
                    module,
                    site,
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
        site: Site,
    ) -> Flow<PlaceValue<'items>> {
        let at = self.checked_index(index, end - start, module, site)?;
        Ok(match items.get(start + at).expect("a checked index") {
            Cow::Borrowed(item) => PlaceValue::Value(item),
            Cow::Owned(item) => PlaceValue::Scalar(item),
        })
    }

    fn project_byte<'place>(
        &self,
        bytes: &WzBytes,
        start: usize,
        end: usize,
        index: i64,
        module: ModuleId,
        site: Site,
    ) -> Flow<PlaceValue<'place>> {
        let at = self.checked_index(index, end - start, module, site)?;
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
            me.swap_projected(root, &place.projs, &mut new, module, place.site)
        }) {
            Ok(_) => Ok(()),
            Err(signal) => Err((signal, new.expect("a failed place write retains its value"))),
        }
    }

    /// The value a checked Move place held, leaving a hole until successful writeback.
    fn take_place(&mut self, frame: &mut Frame, place: &Place) -> Flow<Value> {
        let module = frame.module;
        let mut new = None;
        let taken = self.at_root(frame, place.root, |me, root| {
            me.swap_projected(root, &place.projs, &mut new, module, place.site)
        })?;
        Ok(taken.expect("a take moves a value out or panics"))
    }

    /// `act` on a place's root where it lives, since reading it out first would make the slot a
    /// second owner and every uniqueness check under it copy ([ADR-0010]).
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

    /// What a place held before `new` went into it; `new` is `None` for a take.
    fn swap_projected(
        &self,
        target: &mut Value,
        projs: &[Proj],
        new: &mut Option<Value>,
        module: ModuleId,
        site: Site,
    ) -> Flow<Option<Value>> {
        let Some((first, rest)) = projs.split_first() else {
            return Ok(Some(std::mem::replace(
                target,
                new.take().unwrap_or_else(Value::unit),
            )));
        };
        match (first, target) {
            (Proj::Field(index), Value::Struct(fields)) => self.swap_projected(
                &mut fields.make_mut()[*index as usize],
                rest,
                new,
                module,
                site,
            ),
            (Proj::ListIdx(index), Value::List(items)) => {
                let at = self.checked_index(*index, items.len(), module, site)?;
                self.swap_element(items, at, rest, new, module, site)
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
                    return Err(self.panic_at(module, site, "no value for this key"));
                };
                let swapped = self.swap_projected(slot, rest, new, module, site)?;
                if writing {
                    *stored = key.clone();
                }
                Ok(swapped)
            }
            (Proj::Slice(range), Value::List(items)) => {
                let (start, end) = self.slice_bounds(range, items.len(), module, site)?;
                self.edit_window(items, (start, end), rest, new, module, site)
            }
            (Proj::ListIdx(_) | Proj::Slice(_), Value::Bytes(bytes)) => {
                let len = bytes.len();
                self.edit_bytes(bytes, (0, len), projs, new, module, site)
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
        site: Site,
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
                let at = self.checked_index(*index, end - start, module, site)?;
                let old = bytes.as_slice()[start + at];
                if let Some(value) = new.take() {
                    bytes.as_mut_slice()[start + at] = value.as_byte();
                }
                Ok(Some(Value::byte(old)))
            }
            [Proj::Slice(range), rest @ ..] => {
                let (a, b) = self.slice_bounds(range, end - start, module, site)?;
                self.edit_bytes(bytes, (start + a, start + b), rest, new, module, site)
            }
            _ => unreachable!("a byte has no place below it"),
        }
    }

    /// A swap at element `at`; an element of a flat list is a scalar, which ends its path.
    fn swap_element(
        &self,
        items: &mut WzList,
        at: usize,
        rest: &[Proj],
        new: &mut Option<Value>,
        module: ModuleId,
        site: Site,
    ) -> Flow<Option<Value>> {
        if let Some(slot) = items.get_mut(at) {
            return self.swap_projected(slot, rest, new, module, site);
        }
        debug_assert!(rest.is_empty(), "a scalar element ends its path");
        let old = items.take(at);
        if let Some(value) = new.take() {
            items.set(at, value);
        }
        Ok(Some(old))
    }

    fn edit_window(
        &self,
        items: &mut WzList,
        window: (usize, usize),
        projs: &[Proj],
        new: &mut Option<Value>,
        module: ModuleId,
        site: Site,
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
                None => {
                    let taken: Vec<Value> = (start..end).map(|at| items.take(at)).collect();
                    Ok(Some(Value::List(WzList::new(taken))))
                }
            };
        };
        match first {
            Proj::ListIdx(index) => {
                let at = self.checked_index(*index, end - start, module, site)?;
                self.swap_element(items, start + at, rest, new, module, site)
            }
            Proj::Slice(range) => {
                let (a, b) = self.slice_bounds(range, end - start, module, site)?;
                self.edit_window(items, (start + a, start + b), rest, new, module, site)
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

impl wizexec::interp::builtins::Host for Interp<'_> {
    fn world(&self) -> &wizir::run_world::RunWorld {
        &self.run_world
    }

    fn driver(&mut self) -> &mut dyn wizexec::runtime::RuntimeDriver {
        self.driver
    }

    fn capability_state(&mut self) -> &mut wizexec::interp::builtins::CapabilityState {
        &mut self.capability_state
    }

    fn root(&self) -> Value {
        self.root.clone().expect("a test run mints its root first")
    }

    fn raise(&self, module: ModuleId, span: Span, message: String) -> Box<Panic> {
        Box::new(Panic::new(
            self.capability_state.redact(message),
            FailureCause::Panic,
            module,
            span,
            self.stack.clone(),
        ))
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
        Panic::new(
            self.message.clone(),
            FailureCause::Panic,
            self.module,
            self.span,
            stack,
        )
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
    /// An element of a flat list, which has no place of its own.
    Scalar(Value),
    Window(&'value WzList, usize, usize),
    Bytes(&'value WzBytes, usize, usize),
    Byte(u8),
}

impl PlaceValue<'_> {
    fn owned(self) -> Value {
        match self {
            Self::Value(value) => value.clone(),
            Self::Scalar(value) => value,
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
    site: Site,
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
