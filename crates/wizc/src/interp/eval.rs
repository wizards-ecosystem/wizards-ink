use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::io::Write;
use std::rc::Rc;

use crate::ast::{self, BinOp, ExprId, PatId, StrPart, UnOp};
use crate::check::types::{ConstId, FnId, ModuleId, Ty};
use crate::check::{
    ArgSource, CallRes, CallTarget, CaptureSource, Checked, IndexKind, ModuleTables, NameRes,
    PatRes,
};
use crate::interp::value::{
    Capture, ClosureValue, MapKey, Value, WzMap, WzSet, checked_float, compare_values,
    float_binary, format_value, render_display, values_equal,
};
use crate::interp::{ModuleUnit, Panic, StackEntry};
use crate::span::Span;

pub enum Signal {
    Return(Value),
    Break,
    Continue,
    Panic(Panic),
}

pub type Flow<T> = Result<T, Box<Signal>>;

pub(crate) const MAX_CALL_DEPTH: usize = 4000;

pub struct Interp<'a> {
    checked: &'a Checked,
    units: &'a [ModuleUnit<'a>],
    args: Vec<String>,
    consts: Vec<Option<Value>>,
    stack: Vec<StackEntry>,
    rng: u64,
    pub(crate) out: &'a mut dyn Write,
}

struct Frame {
    module: ModuleId,
    slots: Vec<Slot>,
    cells: HashSet<u32>,
    captures: Vec<Capture>,
}

enum Slot {
    Uninit,
    Direct(Value),
    Cell(Rc<RefCell<Value>>),
}

#[derive(Clone)]
enum Proj {
    Field(u32),
    ListIdx(i64),
    Key(MapKey),
    Slice(i64, i64),
}

struct Place {
    root: NameRes,
    projs: Vec<Proj>,
    span: Span,
}

impl<'a> Interp<'a> {
    pub fn new(
        checked: &'a Checked,
        units: &'a [ModuleUnit<'a>],
        args: Vec<String>,
        seed: u64,
        out: &'a mut dyn Write,
    ) -> Self {
        Interp {
            checked,
            units,
            args,
            consts: vec![None; checked.world.consts.len()],
            stack: Vec::new(),
            rng: seed,
            out,
        }
    }

    pub(crate) fn world(&self) -> &'a crate::check::world::World {
        &self.checked.world
    }

    /// splitmix64 — small, fast, and good enough for `std.random`.
    pub(crate) fn next_random(&mut self) -> u64 {
        self.rng = self.rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn ast(&self, module: ModuleId) -> &'a ast::Module {
        self.units[module.0 as usize - crate::check::world::STD_MODULES].ast
    }

    fn tables(&self, module: ModuleId) -> &'a ModuleTables {
        self.checked.tables(module)
    }

    /// One builtin, wrapping its panic back into a signal.
    fn run_builtin(
        &mut self,
        kind: crate::check::world::Builtin,
        args: Vec<Value>,
        module: ModuleId,
        span: Span,
    ) -> Flow<(Value, Option<Value>)> {
        let host: &mut dyn crate::interp::builtins::Host = self;
        host.builtin(kind, args, module, span)
            .map_err(|panic| Box::new(Signal::Panic(*panic)))
    }

    pub(crate) fn panic_at(
        &self,
        module: ModuleId,
        span: Span,
        message: impl Into<String>,
    ) -> Box<Signal> {
        Box::new(Signal::Panic(Panic {
            message: message.into(),
            module,
            span,
            stack: self.stack.clone(),
        }))
    }

    // ---- entry points ----

    pub fn call_named_fn(&mut self, id: FnId) -> Flow<Value> {
        let info = self.world().fn_info(id);
        let span = info.span;
        let module = info.module;
        self.call_fn(id, Vec::new(), module, span)
    }

    pub fn call_test(&mut self, index: usize) -> Flow<()> {
        let test = &self.world().tests[index];
        let (module, body, span) = (test.module, test.body, test.span);
        let mut frame = self.new_frame(module, body);
        self.stack.push(StackEntry {
            name: format!("test \"{}\"", self.world().tests[index].name),
            module,
            span,
        });
        self.eval_expr(&mut frame, body)?;
        self.stack.pop();
        Ok(())
    }

    // ---- frames ----

    /// A frame for a body the checker walked, sized by what it found there.
    fn new_frame(&self, module: ModuleId, body: ExprId) -> Frame {
        // Every body the checker walks is recorded, so a missing one is not a
        // body. This used to fall back to a frame of no slots, which is the
        // right frame for a compile-time expression — see [Self::const_frame] —
        // and quietly the wrong one for anything else: a default argument that
        // read a parameter got an index out of bounds several steps later
        // instead of a diagnostic.
        let info = self
            .tables(module)
            .bodies
            .get(&body)
            .expect("the checker records every body it walks");
        Frame {
            module,
            slots: (0..info.slots as usize).map(|_| Slot::Uninit).collect(),
            cells: info.cells.clone(),
            captures: Vec::new(),
        }
    }

    /// A frame for a compile-time expression, which has no locals.
    ///
    /// A constant's value and a default argument are evaluated where the
    /// *caller* stands, outside any body — nothing in one can bind a name, and
    /// [const_mode](crate::check::infer) refuses anything that would read one.
    /// So the empty frame is the answer here rather than a fallback.
    fn const_frame(&self, module: ModuleId) -> Frame {
        Frame {
            module,
            slots: Vec::new(),
            cells: HashSet::new(),
            captures: Vec::new(),
        }
    }

    fn write_slot(&self, frame: &mut Frame, slot: u32, value: Value) {
        let entry = &mut frame.slots[slot as usize];
        match entry {
            Slot::Cell(cell) => *cell.borrow_mut() = value,
            _ if frame.cells.contains(&slot) => {
                *entry = Slot::Cell(Rc::new(RefCell::new(value)));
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

    /// Closes the resources a path leaves behind, newest first. The checker
    /// worked out exactly which ones are live here ([crate::check::linear]).
    fn abandon(&mut self, frame: &Frame, at: Span) -> Flow<()> {
        let Some(drops) = self.tables(frame.module).drops.get(&at) else {
            return Ok(());
        };
        for (slot, close) in drops.clone() {
            let value = self.read_slot(frame, slot);
            self.call_fn(close, vec![value], frame.module, at)?;
        }
        Ok(())
    }

    // ---- constants ----

    fn const_value(&mut self, id: ConstId) -> Flow<Value> {
        if let Some(value) = &self.consts[id.0 as usize] {
            return Ok(value.clone());
        }
        let info = self.world().const_info(id);
        let (module, expr) = (info.module, info.value);
        let mut frame = self.const_frame(module);
        let value = self.eval_expr(&mut frame, expr)?;
        self.consts[id.0 as usize] = Some(value.clone());
        Ok(value)
    }

    // ---- expressions ----

    fn eval_expr(&mut self, frame: &mut Frame, expr: ExprId) -> Flow<Value> {
        let module = frame.module;
        let span = self.ast(module).expr(expr).span;
        let kind = self.ast(module).expr(expr).kind.clone();
        match kind {
            ast::ExprKind::Missing => {
                unreachable!("missing expressions never survive checking")
            }
            ast::ExprKind::Int(n) => Ok(Value::Int(n)),
            ast::ExprKind::Float(f) => Ok(Value::Float(
                checked_float(f).expect("lowering admits only finite Float literals"),
            )),
            ast::ExprKind::Bool(b) => Ok(Value::Bool(b)),
            ast::ExprKind::Str(parts) => {
                let mut text = String::new();
                for part in &parts {
                    match part {
                        StrPart::Text(t) => text.push_str(t),
                        StrPart::Hole { expr, format, .. } => {
                            let value = self.eval_expr(frame, *expr)?;
                            match format {
                                Some(spec) => {
                                    text.push_str(&format_value(&value, spec, self.world()));
                                }
                                None => text.push_str(&render_display(&value, self.world())),
                            }
                        }
                    }
                }
                Ok(Value::str(text))
            }
            ast::ExprKind::Name(_) => self.eval_resolved_name(frame, expr),
            ast::ExprKind::Field {
                base,
                name: _,
                optional,
            } => {
                if self.tables(module).name_res.contains_key(&expr) {
                    return self.eval_resolved_name(frame, expr);
                }
                let base_value = self.eval_expr(frame, base)?;
                let target = if optional {
                    match self.expect_option(base_value) {
                        Some(inner) => inner,
                        None => return Ok(self.none_value()),
                    }
                } else {
                    base_value
                };
                let idx = self.tables(module).field_res[&expr];
                let field = match &target {
                    Value::Struct { fields, .. } => fields[idx as usize].clone(),
                    _ => unreachable!("field access on non-struct survived checking"),
                };
                if optional {
                    Ok(self.rewrap_optional(module, expr, field))
                } else {
                    Ok(field)
                }
            }
            ast::ExprKind::MethodCall {
                base,
                args,
                optional,
                ..
            } => {
                let module = frame.module;
                let field_call = self
                    .tables(module)
                    .call_res
                    .get(&expr)
                    .is_some_and(|res| matches!(res.target, CallTarget::Value));
                if !field_call {
                    return self.eval_call(frame, expr, Some(base), &args, optional, span);
                }
                let index = self.tables(module).field_res[&expr];
                let base = self.eval_expr(frame, base)?;
                let target = if optional {
                    match self.expect_option(base) {
                        Some(inner) => inner,
                        None => return Ok(self.none_value()),
                    }
                } else {
                    base
                };
                let callee = match target {
                    Value::Struct { fields, .. } => fields[index as usize].clone(),
                    _ => unreachable!("callable field on non-struct survived checking"),
                };
                let mut values = Vec::with_capacity(args.len());
                for arg in args {
                    values.push(self.eval_expr(frame, arg.value)?);
                }
                let value = self.call_value(callee, values, module, span)?;
                if optional {
                    Ok(self.rewrap_optional(module, expr, value))
                } else {
                    Ok(value)
                }
            }
            ast::ExprKind::Call { callee, args } => {
                if self
                    .tables(module)
                    .call_res
                    .get(&expr)
                    .is_some_and(|r| !matches!(r.target, CallTarget::Value))
                {
                    self.eval_call(frame, expr, None, &args, false, span)
                } else {
                    let callee_value = self.eval_expr(frame, callee)?;
                    let mut arg_values = Vec::with_capacity(args.len());
                    for arg in &args {
                        arg_values.push(self.eval_expr(frame, arg.value)?);
                    }
                    self.call_value(callee_value, arg_values, module, span)
                }
            }
            ast::ExprKind::Index { base, index } => {
                let base_value = self.eval_expr(frame, base)?;
                self.eval_index(frame, expr, base_value, index, span)
            }
            ast::ExprKind::Range { .. } => {
                let (start, end, inclusive) = self.eval_range(frame, expr)?;
                Ok(Value::Struct {
                    id: self.world().range,
                    fields: Rc::new(vec![
                        Value::Int(start),
                        Value::Int(end),
                        Value::Bool(inclusive),
                    ]),
                })
            }
            ast::ExprKind::Unary { op, operand } => {
                let value = self.eval_expr(frame, operand)?;
                match (op, value) {
                    (UnOp::Not, Value::Bool(b)) => Ok(Value::Bool(!b)),
                    (UnOp::Neg, Value::Int(n)) => n
                        .checked_neg()
                        .map(Value::Int)
                        .ok_or_else(|| self.panic_at(module, span, "Int overflow in negation")),
                    (UnOp::Neg, Value::Float(f)) => Ok(Value::Float(
                        checked_float(-f).expect("negation stays finite"),
                    )),
                    _ => unreachable!("unary operand type survived checking"),
                }
            }
            ast::ExprKind::Binary { op, lhs, rhs } => self.eval_binary(frame, op, lhs, rhs, span),
            ast::ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                let c = self.eval_expr(frame, cond)?;
                if matches!(c, Value::Bool(true)) {
                    self.eval_expr(frame, then_branch)
                } else {
                    match else_branch {
                        Some(e) => self.eval_expr(frame, e),
                        None => Ok(Value::unit()),
                    }
                }
            }
            ast::ExprKind::Match { scrutinee, arms } => {
                let value = self.eval_expr(frame, scrutinee)?;
                for arm in &arms {
                    if self.match_pattern(frame, arm.pat, &value) {
                        if let Some(guard) = arm.guard {
                            let g = self.eval_expr(frame, guard)?;
                            if !matches!(g, Value::Bool(true)) {
                                continue;
                            }
                        }
                        return self.eval_expr(frame, arm.body);
                    }
                }
                unreachable!("exhaustiveness was proven at check time")
            }
            ast::ExprKind::Block(block) => self.eval_block(frame, &block),
            ast::ExprKind::Closure { .. } => Ok(self.make_closure(frame, expr)),
            ast::ExprKind::Hole => {
                let expected = self.tables(module).expr_tys.get(&expr).cloned();
                Err(self.panic_at(module, span, hole_message(self.world(), expected.as_ref())))
            }
            ast::ExprKind::Spawn(_) | ast::ExprKind::Scope(_) => {
                Err(self.panic_at(module, span, crate::interp::VM_ONLY))
            }
            ast::ExprKind::Break => {
                self.abandon(frame, span)?;
                Err(Box::new(Signal::Break))
            }
            ast::ExprKind::Continue => {
                self.abandon(frame, span)?;
                Err(Box::new(Signal::Continue))
            }
            ast::ExprKind::Return(value) => {
                let value = match value {
                    Some(value) => self.eval_expr(frame, value)?,
                    None => Value::unit(),
                };
                self.abandon(frame, span)?;
                Err(Box::new(Signal::Return(value)))
            }
            ast::ExprKind::Try(operand) => {
                let value = self.eval_expr(frame, operand)?;
                match value {
                    Value::Enum {
                        id,
                        variant,
                        payload,
                    } if id == self.world().result => {
                        if variant == 0 {
                            Ok(payload[0].clone())
                        } else {
                            self.abandon(frame, span)?;
                            Err(Box::new(Signal::Return(Value::Enum {
                                id,
                                variant,
                                payload,
                            })))
                        }
                    }
                    _ => unreachable!("try operand type survived checking"),
                }
            }
            ast::ExprKind::List(elems) => {
                let mut values = Vec::with_capacity(elems.len());
                for e in elems {
                    values.push(self.eval_expr(frame, e)?);
                }
                Ok(Value::List(Rc::new(values)))
            }
            ast::ExprKind::EmptyCollection { kind, .. } => match kind {
                ast::CollectionKind::List => Ok(Value::List(Rc::new(Vec::new()))),
                ast::CollectionKind::Map => Ok(Value::Map(Rc::new(WzMap::default()))),
                ast::CollectionKind::Set => Ok(Value::Set(Rc::new(WzSet::default()))),
                ast::CollectionKind::Deque => Ok(Value::Deque(Rc::new(VecDeque::new()))),
            },
            ast::ExprKind::MapLit(entries) => {
                let mut map = WzMap::default();
                for (k, v) in entries {
                    let key = self.eval_expr(frame, k)?;
                    let value = self.eval_expr(frame, v)?;
                    let key = MapKey::of(&key).expect("map key type survived checking");
                    map.insert(key, value);
                }
                Ok(Value::Map(Rc::new(map)))
            }
            ast::ExprKind::Tuple(elems) => {
                let mut values = Vec::with_capacity(elems.len());
                for e in elems {
                    values.push(self.eval_expr(frame, e)?);
                }
                Ok(Value::Tuple(Rc::new(values)))
            }
        }
    }

    fn eval_resolved_name(&mut self, frame: &mut Frame, expr: ExprId) -> Flow<Value> {
        let module = frame.module;
        let res = self.tables(module).name_res[&expr];
        match res {
            NameRes::Local(slot) => Ok(self.read_slot(frame, slot)),
            NameRes::Capture(idx) => Ok(frame.captures[idx as usize].read()),
            NameRes::Const(id) => self.const_value(id),
            NameRes::Fn(id) => Ok(Value::Fn(id)),
            NameRes::Builtin(id) => Ok(Value::Builtin(id)),
            NameRes::StructCtor(id) => Ok(Value::StructCtor(id)),
            NameRes::Variant(enm, idx) => {
                let payload_len = self.world().enum_info(enm).variants[idx as usize].1.len();
                if payload_len == 0 {
                    Ok(Value::Enum {
                        id: enm,
                        variant: idx,
                        payload: Rc::new(Vec::new()),
                    })
                } else {
                    Ok(Value::VariantCtor(enm, idx))
                }
            }
        }
    }

    // ---- calls ----

    fn eval_call(
        &mut self,
        frame: &mut Frame,
        expr: ExprId,
        receiver: Option<ExprId>,
        args: &[ast::Arg],
        optional: bool,
        span: Span,
    ) -> Flow<Value> {
        let module = frame.module;
        let res: CallRes = self.tables(module).call_res[&expr].clone();

        // Receiver first (leftmost in source). `?.` short-circuits on None
        // before any argument is evaluated. A base that names a type or module
        // (`Shape.Circle(..)`, `fs.read_text(..)`) is not a receiver at all.
        let takes_receiver = res.args.iter().any(|s| matches!(s, ArgSource::Receiver));
        let mut receiver_value: Option<Value> = None;
        let mut receiver_place: Option<Place> = None;
        if let Some(base) = receiver.filter(|_| takes_receiver) {
            let first_inout = match res.target {
                CallTarget::Fn(id) => self
                    .world()
                    .fn_info(id)
                    .params
                    .first()
                    .is_some_and(|p| p.inout),
                CallTarget::Builtin(id) => self.world().builtin(id).first_inout,
                _ => false,
            };
            if first_inout {
                let place = self.eval_place(frame, base)?;
                // Read to check it — an index or a key is out of bounds here,
                // where the reader wrote it — and throw the reading away. The
                // value itself moves out below, once every other argument has
                // been evaluated and nothing else can look.
                self.place_read(frame, &place)?;
                receiver_place = Some(place);
            } else {
                let value = self.eval_expr(frame, base)?;
                receiver_value = Some(if optional {
                    match self.expect_option(value) {
                        Some(inner) => inner,
                        None => return Ok(self.none_value()),
                    }
                } else {
                    value
                });
            }
        }

        // Given arguments in source order; inout arguments become places.
        let mut given_values: Vec<Option<Value>> = vec![None; args.len()];
        let mut given_places: Vec<Option<Place>> = (0..args.len()).map(|_| None).collect();
        for (i, arg) in args.iter().enumerate() {
            if arg.is_ref {
                let place = self.eval_place(frame, arg.value)?;
                self.place_read(frame, &place)?;
                given_places[i] = Some(place);
            } else {
                given_values[i] = Some(self.eval_expr(frame, arg.value)?);
            }
        }

        // Assemble parameter values in parameter order.
        let mut param_values = Vec::with_capacity(res.args.len());
        let mut writebacks: Vec<(usize, Place)> = Vec::new();
        for (param_idx, source) in res.args.iter().enumerate() {
            match source {
                ArgSource::Receiver => match receiver_place.take() {
                    Some(place) => {
                        writebacks.push((param_idx, place));
                        param_values.push(Value::unit());
                    }
                    None => param_values.push(receiver_value.clone().expect("receiver present")),
                },
                ArgSource::Given(i) => {
                    let i = *i as usize;
                    match given_places[i].take() {
                        Some(place) => {
                            writebacks.push((param_idx, place));
                            param_values.push(Value::unit());
                        }
                        None => {
                            param_values.push(given_values[i].clone().expect("argument evaluated"))
                        }
                    }
                }
                ArgSource::Default(default) => {
                    let callee_module = match res.target {
                        CallTarget::Fn(id) => self.world().fn_info(id).module,
                        _ => module,
                    };
                    let mut const_frame = self.const_frame(callee_module);
                    let value = self.eval_expr(&mut const_frame, *default)?;
                    param_values.push(value);
                }
            }
        }

        // `f(&x)` is `x = f(x_owned)`, so the argument is a move and not a
        // copy. It happens here rather than where the argument was written:
        // by now every other argument has its value, so nothing can read a
        // place between the check above and the move.
        for (param_idx, place) in &writebacks {
            param_values[*param_idx] = self.place_take(frame, place)?;
        }

        let result = match res.target {
            CallTarget::Fn(id) => {
                self.stack.push(StackEntry {
                    name: self.world().fn_info(id).name.clone(),
                    module,
                    span,
                });
                let (result, finals) = self.call_fn_with_writeback(id, param_values)?;
                self.stack.pop();
                for (param_idx, place) in &writebacks {
                    self.place_write(frame, place, finals[*param_idx].clone())?;
                }
                result
            }
            CallTarget::Builtin(id) => {
                let kind = self.world().builtin(id).kind;
                let (result, writeback) = self.run_builtin(kind, param_values, module, span)?;
                if let Some(new_first) = writeback {
                    let (_, place) = writebacks.first().expect("inout builtin has a place");
                    self.place_write(frame, place, new_first)?;
                }
                result
            }
            CallTarget::StructCtor(id) => Value::Struct {
                id,
                fields: Rc::new(param_values),
            },
            CallTarget::Variant(enm, idx) => Value::Enum {
                id: enm,
                variant: idx,
                payload: Rc::new(param_values),
            },
            CallTarget::Value => unreachable!("value calls are dispatched separately"),
        };

        if optional {
            Ok(self.rewrap_optional(module, expr, result))
        } else {
            Ok(result)
        }
    }

    /// Runs a user function; returns its value and the final parameter slots
    /// (for inout copy-out).
    fn call_fn_with_writeback(
        &mut self,
        id: FnId,
        params: Vec<Value>,
    ) -> Flow<(Value, Vec<Value>)> {
        let info = self.world().fn_info(id);
        let (module, body) = (info.module, info.body);
        if self.stack.len() > MAX_CALL_DEPTH {
            let entry = self.stack.last().expect("the call that overflowed");
            let (at, site) = (entry.module, entry.span);
            return Err(self.panic_at(at, site, "call depth limit reached"));
        }
        let param_count = params.len();
        let mut frame = self.new_frame(module, body);
        for (i, value) in params.into_iter().enumerate() {
            self.write_slot(&mut frame, i as u32, value);
        }
        let result = match self.eval_expr(&mut frame, body) {
            Ok(value) => value,
            Err(signal) => match *signal {
                Signal::Return(value) => value,
                other => return Err(Box::new(other)),
            },
        };
        let finals = (0..param_count)
            .map(|i| self.read_slot(&frame, i as u32))
            .collect();
        Ok((result, finals))
    }

    fn call_fn(
        &mut self,
        id: FnId,
        params: Vec<Value>,
        caller_module: ModuleId,
        call_span: Span,
    ) -> Flow<Value> {
        self.stack.push(StackEntry {
            name: self.world().fn_info(id).name.clone(),
            module: caller_module,
            span: call_span,
        });
        let (result, _) = self.call_fn_with_writeback(id, params)?;
        self.stack.pop();
        Ok(result)
    }

    /// Calls a function value: closure, named function, constructor, builtin.
    pub(crate) fn call_value(
        &mut self,
        callee: Value,
        args: Vec<Value>,
        module: ModuleId,
        span: Span,
    ) -> Flow<Value> {
        match callee {
            Value::Closure(closure) => self.call_closure(&closure, args, module, span),
            Value::Fn(id) => self.call_fn(id, args, module, span),
            Value::Builtin(id) => {
                let kind = self.world().builtin(id).kind;
                let (result, writeback) = self.run_builtin(kind, args, module, span)?;
                debug_assert!(writeback.is_none(), "inout builtins are not values");
                Ok(result)
            }
            Value::StructCtor(id) => Ok(Value::Struct {
                id,
                fields: Rc::new(args),
            }),
            Value::VariantCtor(enm, idx) => Ok(Value::Enum {
                id: enm,
                variant: idx,
                payload: Rc::new(args),
            }),
            _ => unreachable!("non-callable value survived checking"),
        }
    }

    fn call_closure(
        &mut self,
        closure: &ClosureValue,
        args: Vec<Value>,
        caller_module: ModuleId,
        call_span: Span,
    ) -> Flow<Value> {
        if self.stack.len() > MAX_CALL_DEPTH {
            return Err(self.panic_at(caller_module, call_span, "call depth limit reached"));
        }
        self.stack.push(StackEntry {
            name: "fn(..)".to_string(),
            module: caller_module,
            span: call_span,
        });
        let mut frame = self.new_frame(closure.module, closure.expr);
        frame.captures = closure.captures.clone();
        for (i, value) in args.into_iter().enumerate() {
            self.write_slot(&mut frame, i as u32, value);
        }
        let ast::ExprKind::Closure { body, .. } =
            self.ast(closure.module).expr(closure.expr).kind.clone()
        else {
            unreachable!("closure value points at a closure expression");
        };
        let result = match self.eval_expr(&mut frame, body) {
            Ok(value) => value,
            Err(signal) => match *signal {
                Signal::Return(value) => value,
                other => return Err(Box::new(other)),
            },
        };
        self.stack.pop();
        Ok(result)
    }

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
                                Slot::Cell(cell) => Capture::Cell(Rc::clone(cell)),
                                _ => unreachable!("shared capture slots live in cells"),
                            }
                        } else {
                            let value = self.read_slot(frame, *slot);
                            if needs_cell {
                                Capture::Cell(Rc::new(RefCell::new(value)))
                            } else {
                                Capture::Snapshot(value)
                            }
                        }
                    }
                    CaptureSource::Capture(idx) => {
                        let parent = &frame.captures[*idx as usize];
                        if !info.escaping {
                            match parent {
                                Capture::Cell(cell) => Capture::Cell(Rc::clone(cell)),
                                Capture::Snapshot(_) => {
                                    unreachable!("shared capture sources live in cells")
                                }
                            }
                        } else {
                            let value = parent.read();
                            if needs_cell {
                                Capture::Cell(Rc::new(RefCell::new(value)))
                            } else {
                                Capture::Snapshot(value)
                            }
                        }
                    }
                }
            })
            .collect();
        Value::Closure(Rc::new(ClosureValue {
            module,
            expr,
            captures,
        }))
    }

    // ---- option plumbing ----

    fn none_value(&self) -> Value {
        Value::Enum {
            id: self.world().option,
            variant: 1,
            payload: Rc::new(Vec::new()),
        }
    }

    pub(crate) fn some_value(&self, inner: Value) -> Value {
        Value::Enum {
            id: self.world().option,
            variant: 0,
            payload: Rc::new(vec![inner]),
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

    fn eval_binary(
        &mut self,
        frame: &mut Frame,
        op: BinOp,
        lhs: ExprId,
        rhs: ExprId,
        span: Span,
    ) -> Flow<Value> {
        let module = frame.module;
        match op {
            BinOp::And => {
                let l = self.eval_expr(frame, lhs)?;
                if matches!(l, Value::Bool(false)) {
                    return Ok(Value::Bool(false));
                }
                return self.eval_expr(frame, rhs);
            }
            BinOp::Or => {
                let l = self.eval_expr(frame, lhs)?;
                if matches!(l, Value::Bool(true)) {
                    return Ok(Value::Bool(true));
                }
                return self.eval_expr(frame, rhs);
            }
            BinOp::OrElse => {
                let l = self.eval_expr(frame, lhs)?;
                return match self.expect_option(l) {
                    Some(inner) => Ok(inner),
                    None => self.eval_expr(frame, rhs),
                };
            }
            _ => {}
        }
        let l = self.eval_expr(frame, lhs)?;
        let r = self.eval_expr(frame, rhs)?;
        self.apply_binop(op, l, r, module, span)
    }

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
                        // division traps on the quotient — which is not this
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
            // Arithmetic only. Comparison falls through to the derived IEEE
            // totalOrder below, including its distinction between signed zeros.
            (Add | Sub | Mul | Div | Rem, Value::Float(a), Value::Float(b)) => {
                let value = float_binary(op, *a, *b)
                    .map_err(|message| self.panic_at(module, span, message))?;
                Value::Float(value)
            }
            // Every other ordered type uses the one derived order.
            (Lt | Le | Gt | Ge, a, b) => {
                let ordering = compare_values(a, b);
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

    fn eval_index(
        &mut self,
        frame: &mut Frame,
        expr: ExprId,
        base: Value,
        index: ExprId,
        span: Span,
    ) -> Flow<Value> {
        let module = frame.module;
        match self.tables(module).index_kind[&expr] {
            IndexKind::ListIndex => {
                let i = self.eval_int(frame, index)?;
                let Value::List(items) = &base else {
                    unreachable!()
                };
                let idx = usize::try_from(i).ok().filter(|&i| i < items.len());
                match idx {
                    Some(i) => Ok(items[i].clone()),
                    None => Err(self.panic_at(
                        module,
                        span,
                        format!("index {i} is out of bounds (length {})", items.len()),
                    )),
                }
            }
            IndexKind::MapKey => {
                let key = self.eval_expr(frame, index)?;
                let key = MapKey::of(&key).expect("map key type survived checking");
                let Value::Map(map) = &base else {
                    unreachable!()
                };
                Ok(match map.get(&key) {
                    Some(value) => self.some_value(value.clone()),
                    None => self.none_value(),
                })
            }
            IndexKind::ListSlice => {
                let (start, end) = self.eval_slice_range(frame, index)?;
                let Value::List(items) = &base else {
                    unreachable!()
                };
                let (a, b) = self.slice_bounds(start, end, items.len(), module, span)?;
                Ok(Value::List(Rc::new(items[a..b].to_vec())))
            }
            IndexKind::StrSlice => {
                let (start, end) = self.eval_slice_range(frame, index)?;
                let Value::Str(s) = &base else { unreachable!() };
                let (a, b) = self.slice_bounds(start, end, s.len(), module, span)?;
                if !s.is_char_boundary(a) || !s.is_char_boundary(b) {
                    return Err(self.panic_at(
                        module,
                        span,
                        "string slice does not fall on character boundaries",
                    ));
                }
                Ok(Value::str(&s[a..b]))
            }
        }
    }

    fn slice_bounds(
        &self,
        start: i64,
        end: i64,
        len: usize,
        module: ModuleId,
        span: Span,
    ) -> Flow<(usize, usize)> {
        let ok = start >= 0 && end >= start && (end as usize) <= len;
        if !ok {
            return Err(self.panic_at(
                module,
                span,
                format!("slice {start}..{end} is out of bounds (length {len})"),
            ));
        }
        Ok((start as usize, end as usize))
    }

    fn eval_int(&mut self, frame: &mut Frame, expr: ExprId) -> Flow<i64> {
        match self.eval_expr(frame, expr)? {
            Value::Int(n) => Ok(n),
            _ => unreachable!("Int type survived checking"),
        }
    }

    /// Evaluates a range expression to `(start, end, inclusive)`.
    ///
    /// Inclusivity is carried rather than folded into `end + 1`, because
    /// `end` can be `Int.MAX`: every inclusive range touching it — including a
    /// one-element one — trapped with "Int overflow in `..=`" on a range that
    /// is perfectly well defined.
    fn eval_range(&mut self, frame: &mut Frame, expr: ExprId) -> Flow<(i64, i64, bool)> {
        let module = frame.module;
        let ast::ExprKind::Range {
            start,
            end,
            inclusive,
        } = self.ast(module).expr(expr).kind.clone()
        else {
            unreachable!("range position survived checking");
        };
        let s = self.eval_int(frame, start)?;
        let e = self.eval_int(frame, end)?;
        Ok((s, e, inclusive))
    }

    /// Half-open `(start, end)` for a range used as a slice.
    ///
    /// An index is bounded by the length of what it indexes, so `end + 1` here
    /// cannot overflow on any range that was going to succeed; one that would
    /// is out of bounds, and saturating leaves the existing bounds check to say
    /// so in those terms.
    fn eval_slice_range(&mut self, frame: &mut Frame, expr: ExprId) -> Flow<(i64, i64)> {
        let (start, end, inclusive) = self.eval_range(frame, expr)?;
        Ok((
            start,
            if inclusive {
                end.saturating_add(1)
            } else {
                end
            },
        ))
    }

    // ---- patterns ----

    fn match_pattern(&mut self, frame: &mut Frame, pat: PatId, value: &Value) -> bool {
        let module = frame.module;
        match self.ast(module).pat(pat).kind.clone() {
            ast::PatKind::Missing | ast::PatKind::Wildcard(_) => true,
            ast::PatKind::LitInt(n) => matches!(value, Value::Int(v) if *v == n),
            ast::PatKind::LitBool(b) => matches!(value, Value::Bool(v) if *v == b),
            ast::PatKind::LitStr(s) => matches!(value, Value::Str(v) if v.as_ref() == s),
            ast::PatKind::Range { lo, hi, inclusive } => match value {
                Value::Int(v) => *v >= lo && if inclusive { *v <= hi } else { *v < hi },
                _ => false,
            },
            ast::PatKind::Tuple(elems) => match value {
                Value::Tuple(values) => elems
                    .iter()
                    .zip(values.iter())
                    .all(|(p, v)| self.match_pattern(frame, *p, v)),
                _ => false,
            },
            ast::PatKind::Or(alts) => alts.iter().any(|p| self.match_pattern(frame, *p, value)),
            ast::PatKind::Path { args, .. } => {
                match self.tables(module).pat_res.get(&pat).cloned() {
                    Some(PatRes::Binding(slot)) => {
                        self.write_slot(frame, slot, value.clone());
                        true
                    }
                    Some(PatRes::Variant { enm, variant }) => match value {
                        Value::Enum {
                            id,
                            variant: v,
                            payload,
                        } if *id == enm && *v == variant => match args {
                            Some(pat_args) => pat_args
                                .args
                                .iter()
                                .zip(payload.iter())
                                .all(|(a, v)| self.match_pattern(frame, a.pat, v)),
                            None => true,
                        },
                        _ => false,
                    },
                    Some(PatRes::Struct { fields, .. }) => match value {
                        Value::Struct { fields: values, .. } => fields
                            .iter()
                            .all(|(idx, p)| self.match_pattern(frame, *p, &values[*idx as usize])),
                        _ => false,
                    },
                    None => true,
                }
            }
        }
    }

    // ---- blocks and statements ----

    fn eval_block(&mut self, frame: &mut Frame, block: &ast::Block) -> Flow<Value> {
        for stmt in &block.stmts {
            self.exec_stmt(frame, stmt)?;
        }
        match block.tail {
            Some(tail) => self.eval_expr(frame, tail),
            None => Ok(Value::unit()),
        }
    }

    fn exec_stmt(&mut self, frame: &mut Frame, stmt: &ast::Stmt) -> Flow<()> {
        let module = frame.module;
        match &stmt.kind {
            ast::StmtKind::Let { target, value, .. } => {
                let v = self.eval_expr(frame, *value)?;
                self.bind_irrefutable(frame, *target, v);
                Ok(())
            }
            ast::StmtKind::Assign { target, op, value } => {
                self.exec_assign(frame, *target, *op, *value, stmt.span)
            }
            ast::StmtKind::Expr(expr) => {
                self.eval_expr(frame, *expr)?;
                Ok(())
            }
            ast::StmtKind::For(for_loop) => self.exec_for(frame, for_loop),
            ast::StmtKind::Assert { cond, message } => {
                // A comparison with no message of its own keeps its two sides,
                // so a failure can say what they were. "assertion failed" is
                // the least useful sentence in a test suite: the caret already
                // says which assert, and the values are the part nobody has.
                //
                // Both sides are evaluated exactly once, left then right, which
                // is what comparing them did anyway.
                let compared = match &self.ast(module).expr(*cond).kind {
                    ast::ExprKind::Binary { op, lhs, rhs }
                        if message.is_none() && op.is_comparison() =>
                    {
                        Some((*op, *lhs, *rhs))
                    }
                    _ => None,
                };
                let (held, c) = match compared {
                    Some((op, lhs, rhs)) => {
                        let a = self.eval_expr(frame, lhs)?;
                        let b = self.eval_expr(frame, rhs)?;
                        let outcome =
                            self.apply_binop(op, a.clone(), b.clone(), module, stmt.span)?;
                        (Some((op, a, b)), outcome)
                    }
                    None => (None, self.eval_expr(frame, *cond)?),
                };
                if matches!(c, Value::Bool(true)) {
                    return Ok(());
                }
                let text = match (message, held) {
                    (Some(m), _) => match self.eval_expr(frame, *m)? {
                        Value::Str(s) => s.to_string(),
                        _ => unreachable!("assert message type survived checking"),
                    },
                    (None, Some((op, a, b))) => format!(
                        "assertion failed: {} {} {}",
                        render_display(&a, self.world()),
                        op.spelling(),
                        render_display(&b, self.world())
                    ),
                    (None, None) => "assertion failed".to_string(),
                };
                Err(self.panic_at(module, stmt.span, text))
            }
        }
    }

    fn bind_irrefutable(&mut self, frame: &mut Frame, pat: PatId, value: Value) {
        let module = frame.module;
        match self.ast(module).pat(pat).kind.clone() {
            ast::PatKind::Wildcard(_) | ast::PatKind::Missing => {}
            ast::PatKind::Tuple(elems) => {
                let Value::Tuple(values) = value else {
                    unreachable!("tuple binding type survived checking")
                };
                for (p, v) in elems.iter().zip(values.iter()) {
                    self.bind_irrefutable(frame, *p, v.clone());
                }
            }
            _ => {
                if let Some(PatRes::Binding(slot)) = self.tables(module).pat_res.get(&pat) {
                    self.write_slot(frame, *slot, value);
                }
            }
        }
    }

    fn exec_for(&mut self, frame: &mut Frame, for_loop: &ast::ForLoop) -> Flow<()> {
        match for_loop {
            ast::ForLoop::Iter {
                pat,
                iterable,
                body,
            } => {
                if matches!(
                    self.ast(frame.module).expr(*iterable).kind,
                    ast::ExprKind::Range { .. }
                ) {
                    let (start, end, inclusive) = self.eval_range(frame, *iterable)?;
                    return self.exec_range_loop(frame, *pat, *body, start, end, inclusive);
                }
                let value = self.eval_expr(frame, *iterable)?;
                if let Value::Struct { id, fields } = &value
                    && *id == self.world().range
                {
                    let (Value::Int(start), Value::Int(end), Value::Bool(inclusive)) =
                        (&fields[0], &fields[1], &fields[2])
                    else {
                        unreachable!("Range fields survived checking")
                    };
                    return self.exec_range_loop(frame, *pat, *body, *start, *end, *inclusive);
                }
                let items: Vec<Value> = match value {
                    Value::List(items) => items.to_vec(),
                    Value::Map(map) => map
                        .iter()
                        .map(|(k, v)| Value::Tuple(Rc::new(vec![k.to_value(), v.clone()])))
                        .collect(),
                    Value::Set(set) => set.iter().map(MapKey::to_value).collect(),
                    Value::Deque(deque) => deque.iter().cloned().collect(),
                    _ => unreachable!("iterable type survived checking"),
                };
                for item in items {
                    self.bind_irrefutable(frame, *pat, item);
                    match self.run_loop_body(frame, *body)? {
                        LoopFlow::Continue => {}
                        LoopFlow::Break => break,
                    }
                }
                Ok(())
            }
            ast::ForLoop::While { cond, body } => {
                loop {
                    let c = self.eval_expr(frame, *cond)?;
                    if !matches!(c, Value::Bool(true)) {
                        break;
                    }
                    match self.run_loop_body(frame, *body)? {
                        LoopFlow::Continue => {}
                        LoopFlow::Break => break,
                    }
                }
                Ok(())
            }
            ast::ForLoop::Infinite { body } => {
                while let LoopFlow::Continue = self.run_loop_body(frame, *body)? {}
                Ok(())
            }
        }
    }

    fn exec_range_loop(
        &mut self,
        frame: &mut Frame,
        pat: PatId,
        body: ExprId,
        mut index: i64,
        end: i64,
        inclusive: bool,
    ) -> Flow<()> {
        while if inclusive { index <= end } else { index < end } {
            self.bind_irrefutable(frame, pat, Value::Int(index));
            match self.run_loop_body(frame, body)? {
                LoopFlow::Continue => {}
                LoopFlow::Break => break,
            }
            let Some(next) = index.checked_add(1) else {
                break;
            };
            index = next;
        }
        Ok(())
    }

    fn run_loop_body(&mut self, frame: &mut Frame, body: ExprId) -> Flow<LoopFlow> {
        match self.eval_expr(frame, body) {
            Ok(_) => Ok(LoopFlow::Continue),
            Err(signal) => match *signal {
                Signal::Break => Ok(LoopFlow::Break),
                Signal::Continue => Ok(LoopFlow::Continue),
                other => Err(Box::new(other)),
            },
        }
    }

    // ---- assignment and places ----

    fn exec_assign(
        &mut self,
        frame: &mut Frame,
        target: ExprId,
        op: Option<BinOp>,
        value: ExprId,
        span: Span,
    ) -> Flow<()> {
        let module = frame.module;
        if let ast::ExprKind::Tuple(targets) = self.ast(module).expr(target).kind.clone() {
            let Value::Tuple(values) = self.eval_expr(frame, value)? else {
                unreachable!("tuple assignment type survived checking")
            };
            for (t, v) in targets.iter().zip(values.iter()) {
                let place = self.eval_place(frame, *t)?;
                self.place_write(frame, &place, v.clone())?;
            }
            return Ok(());
        }
        let place = self.eval_place(frame, target)?;
        let new = match op {
            None => self.eval_expr(frame, value)?,
            Some(op) => {
                let current = self.place_read(frame, &place)?;
                let rhs = self.eval_expr(frame, value)?;
                self.apply_binop(op, current, rhs, module, span)?
            }
        };
        self.place_write(frame, &place, new)
    }

    fn eval_place(&mut self, frame: &mut Frame, expr: ExprId) -> Flow<Place> {
        let module = frame.module;
        let span = self.ast(module).expr(expr).span;
        // The chain is read innermost-out, but its index expressions run in
        // source order: `g[a][b]` evaluates `a` before `b`, like everything
        // else in the language.
        let mut chain = Vec::new();
        let mut current = expr;
        let root = loop {
            match self.ast(module).expr(current).kind.clone() {
                ast::ExprKind::Name(_) => break self.tables(module).name_res[&current],
                ast::ExprKind::Field { base, .. } | ast::ExprKind::Index { base, .. } => {
                    chain.push(current);
                    current = base;
                }
                _ => unreachable!("place shape survived checking"),
            }
        };
        chain.reverse();

        let mut projs = Vec::new();
        for step in chain {
            match self.ast(module).expr(step).kind.clone() {
                ast::ExprKind::Field { .. } => {
                    projs.push(Proj::Field(self.tables(module).field_res[&step]));
                }
                ast::ExprKind::Index { index, .. } => match self.tables(module).index_kind[&step] {
                    IndexKind::ListIndex => {
                        let i = self.eval_int(frame, index)?;
                        projs.push(Proj::ListIdx(i));
                    }
                    IndexKind::MapKey => {
                        let key = self.eval_expr(frame, index)?;
                        projs.push(Proj::Key(
                            MapKey::of(&key).expect("map key type survived checking"),
                        ));
                    }
                    IndexKind::ListSlice => {
                        let (start, end) = self.eval_slice_range(frame, index)?;
                        projs.push(Proj::Slice(start, end));
                    }
                    IndexKind::StrSlice => unreachable!("string slices are not places"),
                },
                _ => unreachable!("place shape survived checking"),
            }
        }
        Ok(Place { root, projs, span })
    }

    fn place_read(&mut self, frame: &Frame, place: &Place) -> Flow<Value> {
        let module = frame.module;
        let mut value = match place.root {
            NameRes::Local(slot) => self.read_slot(frame, slot),
            NameRes::Capture(idx) => frame.captures[idx as usize].read(),
            _ => unreachable!("place root survived checking"),
        };
        for proj in &place.projs {
            value = match (proj, &value) {
                (Proj::Field(idx), Value::Struct { fields, .. }) => fields[*idx as usize].clone(),
                (Proj::ListIdx(i), Value::List(items)) => {
                    let idx = usize::try_from(*i).ok().filter(|&i| i < items.len());
                    match idx {
                        Some(i) => items[i].clone(),
                        None => {
                            return Err(self.panic_at(
                                module,
                                place.span,
                                format!("index {i} is out of bounds (length {})", items.len()),
                            ));
                        }
                    }
                }
                (Proj::Key(key), Value::Map(map)) => match map.get(key) {
                    Some(v) => v.clone(),
                    None => {
                        return Err(self.panic_at(module, place.span, "no value for this key"));
                    }
                },
                (Proj::Slice(start, end), Value::List(items)) => {
                    let (a, b) =
                        self.slice_bounds(*start, *end, items.len(), module, place.span)?;
                    Value::List(Rc::new(items[a..b].to_vec()))
                }
                _ => unreachable!("place projection survived checking"),
            };
        }
        Ok(value)
    }

    /// Writes through a place, in the place.
    ///
    /// Reading the root out first would make the slot a second owner, and
    /// every `Rc::make_mut` under it would then copy a collection the program
    /// asked to update in place: `xs.push(x)` in a loop cost the length of
    /// `xs` each time. So the root is *taken* — a cell is borrowed where it
    /// lives, a direct slot is emptied for the duration — and the uniqueness
    /// [ADR-0010](../../../../docs/decisions/0010-memory-optimized-rc.md) counts
    /// on survives the write.
    fn place_write(&mut self, frame: &mut Frame, place: &Place, new: Value) -> Flow<()> {
        let module = frame.module;
        self.at_root(frame, place.root, |me, root| {
            me.swap_projected(root, &place.projs, Some(new), module, place.span)
        })
        .map(|_| ())
    }

    /// Moves a place's value out, leaving `()` behind.
    ///
    /// The gap lasts until the call returns and the writeback fills it, and
    /// nothing can look into it: exclusivity forbids reading a place the same
    /// call passes inout, and the only exit that skips the writeback is a
    /// panic, which ends the program.
    fn place_take(&mut self, frame: &mut Frame, place: &Place) -> Flow<Value> {
        let module = frame.module;
        let taken = self.at_root(frame, place.root, |me, root| {
            me.swap_projected(root, &place.projs, None, module, place.span)
        })?;
        Ok(taken.expect("a take moves a value out or panics"))
    }

    /// Runs `act` on the value a place is rooted in, where it lives.
    ///
    /// Reading the root out first would make the slot a second owner, and
    /// every `Rc::make_mut` under it would then copy the collection the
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
                    let cell = Rc::clone(cell);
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
                    let cell = Rc::clone(cell);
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
        new: Option<Value>,
        module: ModuleId,
        span: Span,
    ) -> Flow<Option<Value>> {
        let Some((first, rest)) = projs.split_first() else {
            return Ok(Some(std::mem::replace(
                target,
                new.unwrap_or_else(Value::unit),
            )));
        };
        match (first, target) {
            (Proj::Field(idx), Value::Struct { fields, .. }) => {
                let fields = Rc::make_mut(fields);
                self.swap_projected(&mut fields[*idx as usize], rest, new, module, span)
            }
            (Proj::ListIdx(i), Value::List(items)) => {
                let len = items.len();
                match usize::try_from(*i).ok().filter(|&i| i < len) {
                    Some(at) => {
                        let items = Rc::make_mut(items);
                        self.swap_projected(&mut items[at], rest, new, module, span)
                    }
                    None => Err(self.panic_at(
                        module,
                        span,
                        format!("index {i} is out of bounds (length {len})"),
                    )),
                }
            }
            (Proj::Key(key), Value::Map(map)) => {
                let map = Rc::make_mut(map);
                if !map.contains(key) {
                    // Writing to a key a map does not have is how it gains
                    // one; moving out of one is the missing key a read
                    // reports.
                    return match new {
                        Some(value) if rest.is_empty() => {
                            map.insert(key.clone(), value);
                            Ok(None)
                        }
                        _ => Err(self.panic_at(module, span, "no value for this key")),
                    };
                }
                let slot = map.get_mut(key).expect("just checked");
                if rest.is_empty() {
                    let previous = std::mem::replace(slot, new.unwrap_or_else(Value::unit));
                    return Ok(Some(previous));
                }
                // Out and back rather than through, so the entry keeps its
                // place in the map and nothing else owns it meanwhile.
                let mut inner = std::mem::replace(slot, Value::unit());
                let swapped = self.swap_projected(&mut inner, rest, new, module, span);
                if let Some(slot) = map.get_mut(key) {
                    *slot = inner;
                }
                swapped
            }
            // A slice is where ownership threading stops: `xs[a..b]` is a
            // fresh list either way, so there is nothing to move out of the
            // original and the writeback splices the result back in.
            (Proj::Slice(start, end), Value::List(items)) => {
                let len = items.len();
                let (a, b) = self.slice_bounds(*start, *end, len, module, span)?;
                if rest.is_empty() {
                    return match new {
                        Some(Value::List(seg)) => {
                            let items = Rc::make_mut(items);
                            items.splice(a..b, seg.iter().cloned());
                            Ok(None)
                        }
                        Some(_) => unreachable!("slice assignment type survived checking"),
                        None => Ok(Some(Value::List(Rc::new(items[a..b].to_vec())))),
                    };
                }
                let mut inner = Value::List(Rc::new(items[a..b].to_vec()));
                let swapped = self.swap_projected(&mut inner, rest, new, module, span)?;
                let Value::List(seg) = inner else {
                    unreachable!()
                };
                let items = Rc::make_mut(items);
                items.splice(a..b, seg.iter().cloned());
                Ok(swapped)
            }
            _ => unreachable!("place projection survived checking"),
        }
    }
}

enum LoopFlow {
    Continue,
    Break,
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

    fn out(&mut self) -> &mut dyn Write {
        self.out
    }

    fn cli_args(&self) -> &[String] {
        &self.args
    }

    fn next_random(&mut self) -> u64 {
        Interp::next_random(self)
    }

    fn call_value(
        &mut self,
        f: Value,
        args: Vec<Value>,
        module: ModuleId,
        span: Span,
    ) -> Result<Value, Box<Panic>> {
        match Interp::call_value(self, f, args, module, span) {
            Ok(value) => Ok(value),
            Err(signal) => match *signal {
                Signal::Panic(panic) => Err(Box::new(panic)),
                _ => unreachable!("only panics escape a called value"),
            },
        }
    }

    fn raise(&self, module: ModuleId, span: Span, message: String) -> Box<Panic> {
        Box::new(Panic {
            message,
            module,
            span,
            stack: self.stack.clone(),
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
            crate::check::types::display(ty, world)
        ),
        None => "reached a hole".to_string(),
    }
}

/// The seed a test runs on.
///
/// A test suite that draws differently on every run is a test suite that
/// cannot be trusted, so tests fix the seed rather than sample one
/// ([ADR-0030](../../../../docs/decisions/0030-deterministic-simulation.md)).
pub const TEST_SEED: u64 = 0x5EED_0000_0000_0001;
